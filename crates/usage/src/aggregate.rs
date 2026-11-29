//! Buckets priced usage records by day (or hour), provider, model, and transcript directory,
//! counting each billed message once across every file in the scan.

use std::collections::{HashMap, HashSet};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use kingscode_protocol::{
    UsageBucket, UsageCategoryCost, UsageCostSource, UsageModelFilter, UsageModelSelector,
    UsageProviderKind, UsageTokenTotals,
};

use crate::pricing::{ModelRate, RateTable, price_record};
use crate::records::{Speed, UsageRecord};

const HOUR_MS: i64 = 3_600_000;

/// Formats the `YYYY-MM-DD` day of an instant in one time zone, cached per hour since every
/// IANA offset is a whole number of quarter hours and most hours fall on one day.
pub(crate) struct DayFormatter {
    zone: TimeZone,
    by_hour: HashMap<i64, Option<String>>,
}

impl DayFormatter {
    /// Unknown zones fall back to UTC.
    pub(crate) fn new(time_zone: &str) -> Self {
        let zone = match TimeZone::get(time_zone) {
            Ok(zone) => zone,
            Err(_) => TimeZone::UTC,
        };
        Self {
            zone,
            by_hour: HashMap::new(),
        }
    }

    fn format_exact(&self, timestamp_ms: i64) -> String {
        match Timestamp::from_millisecond(timestamp_ms) {
            Ok(timestamp) => timestamp.to_zoned(self.zone.clone()).date().to_string(),
            Err(_) => String::new(),
        }
    }

    pub(crate) fn day(&mut self, timestamp_ms: i64) -> String {
        let slot = timestamp_ms.div_euclid(HOUR_MS);
        if let Some(Some(day)) = self.by_hour.get(&slot) {
            return day.clone();
        }
        if self.by_hour.contains_key(&slot) {
            return self.format_exact(timestamp_ms);
        }
        let first = self.format_exact(slot * HOUR_MS);
        let last = self.format_exact((slot + 1) * HOUR_MS - 1);
        let whole_hour = if first == last { Some(first) } else { None };
        self.by_hour.insert(slot, whole_hour.clone());
        match whole_hour {
            Some(day) => day,
            None => self.format_exact(timestamp_ms),
        }
    }
}

/// An instant formatted like JavaScript's `Date.toISOString()`, which clients key hours by.
pub(crate) fn iso_millis(timestamp_ms: i64) -> String {
    match Timestamp::from_millisecond(timestamp_ms) {
        Ok(timestamp) => format!(
            "{}.{:03}Z",
            timestamp.strftime("%Y-%m-%dT%H:%M:%S"),
            timestamp_ms.rem_euclid(1000)
        ),
        Err(_) => String::new(),
    }
}

fn selector_matches(selector: &UsageModelSelector, record: &UsageRecord, model: &str) -> bool {
    selector.model == model
        && match selector.provider.as_deref() {
            Some(provider) => provider == record.provider.as_str(),
            None => true,
        }
}

/// Matches original model IDs, so an alias cannot pull excluded usage into a kept model.
fn keeps_record(filter: Option<&UsageModelFilter>, record: &UsageRecord) -> bool {
    let Some(filter) = filter else {
        return true;
    };
    let model = record.model.trim();
    let included = match filter.include.as_ref() {
        Some(include) => include
            .iter()
            .any(|selector| selector_matches(selector, record, model)),
        None => true,
    };
    let excluded = match filter.exclude.as_ref() {
        Some(exclude) => exclude
            .iter()
            .any(|selector| selector_matches(selector, record, model)),
        None => false,
    };
    included && !excluded
}

/// Partial copies share a billed message's key: keep each token channel's maximum and the
/// larger reported cost, and the first copy's time, model, session and speed.
fn merge_copies(held: &mut UsageRecord, copy: &UsageRecord) {
    let a = &mut held.totals;
    let b = &copy.totals;
    a.uncached_input_tokens = a.uncached_input_tokens.max(b.uncached_input_tokens);
    a.cached_input_tokens = a.cached_input_tokens.max(b.cached_input_tokens);
    a.cache_creation_tokens = a.cache_creation_tokens.max(b.cache_creation_tokens);
    a.output_tokens = a.output_tokens.max(b.output_tokens);
    a.reasoning_tokens = a.reasoning_tokens.max(b.reasoning_tokens);
    held.cache_creation_1h_tokens = held
        .cache_creation_1h_tokens
        .max(copy.cache_creation_1h_tokens);
    held.reported_cost_usd = match (held.reported_cost_usd, copy.reported_cost_usd) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(cost), None) | (None, Some(cost)) => Some(cost),
        (None, None) => None,
    };
}

#[derive(Default)]
struct BucketTotals {
    totals: UsageTokenTotals,
    cost_usd: f64,
    cache_savings_usd: f64,
    category_cost_usd: Option<UsageCategoryCost>,
    fast_cost_usd: f64,
    ultrafast_cost_usd: f64,
    speed_premium_usd: f64,
    records: u64,
    unpriced_records: u64,
    unpriced_tokens: u64,
    provider_reported_records: u64,
    sessions: HashSet<String>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct BucketKey {
    day: String,
    /// -1 for daily windows.
    hour_index: i64,
    provider: UsageProviderKind,
    model: String,
    source: String,
}

pub(crate) struct AggregatorOptions<'a> {
    pub(crate) time_zone: &'a str,
    pub(crate) since_day: &'a str,
    pub(crate) until_day: &'a str,
    /// Exact bounds for hourly windows; days are ignored when present.
    pub(crate) hourly_window: Option<(i64, i64)>,
    pub(crate) rates: &'a RateTable,
    pub(crate) overrides: &'a HashMap<String, ModelRate>,
    pub(crate) model_aliases: &'a HashMap<String, String>,
    pub(crate) model_filter: Option<&'a UsageModelFilter>,
}

/// Deduplicates across the whole scan: Claude Code copies records into resumed and forked
/// transcripts, so the first copy decides the bucket and later copies only raise its counts.
pub(crate) struct UsageAggregator<'a> {
    options: AggregatorOptions<'a>,
    days: DayFormatter,
    buckets: HashMap<BucketKey, BucketTotals>,
    /// Keyed records wait here until `finish`, so every copy is merged before pricing.
    seen: HashMap<String, (UsageRecord, Option<BucketKey>)>,
}

impl<'a> UsageAggregator<'a> {
    pub(crate) fn new(options: AggregatorOptions<'a>) -> Self {
        let days = DayFormatter::new(options.time_zone);
        Self {
            options,
            days,
            buckets: HashMap::new(),
            seen: HashMap::new(),
        }
    }

    /// True when the record counts toward a bucket in the window.
    pub(crate) fn add(&mut self, input: &UsageRecord, source: &str) -> bool {
        if !keeps_record(self.options.model_filter, input) {
            return false;
        }
        let mut record = input.clone();
        if let Some(alias) = self.options.model_aliases.get(&record.model) {
            record.model = alias.clone();
        }
        if let Some(key) = record.dedupe_key.clone() {
            if let Some((held, bucket)) = self.seen.get_mut(&key) {
                if bucket.is_some() {
                    merge_copies(held, &record);
                }
                return false;
            }
            let bucket = self.place_in_window(&record, source);
            let counted = bucket.is_some();
            if let Some(bucket_key) = bucket.as_ref() {
                self.note_session(bucket_key, &record);
            }
            self.seen.insert(key, (record, bucket));
            return counted;
        }
        let Some(bucket_key) = self.place_in_window(&record, source) else {
            return false;
        };
        self.note_session(&bucket_key, &record);
        self.accumulate(&bucket_key, &record);
        true
    }

    fn note_session(&mut self, key: &BucketKey, record: &UsageRecord) {
        if record.session_id.is_empty() {
            return;
        }
        let bucket = self.buckets.entry(key.clone()).or_default();
        bucket.sessions.insert(record.session_id.clone());
    }

    fn place_in_window(&mut self, record: &UsageRecord, source: &str) -> Option<BucketKey> {
        if let Some((since_ms, until_ms)) = self.options.hourly_window
            && (record.timestamp_ms < since_ms || record.timestamp_ms >= until_ms)
        {
            return None;
        }
        let day = self.days.day(record.timestamp_ms);
        let hour_index = match self.options.hourly_window {
            Some((since_ms, _)) => (record.timestamp_ms - since_ms).div_euclid(HOUR_MS),
            None => {
                if day.as_str() < self.options.since_day || day.as_str() > self.options.until_day {
                    return None;
                }
                -1
            }
        };
        Some(BucketKey {
            day,
            hour_index,
            provider: record.provider,
            model: record.model.clone(),
            source: source.to_string(),
        })
    }

    fn accumulate(&mut self, key: &BucketKey, record: &UsageRecord) {
        let priced = price_record(self.options.rates, self.options.overrides, record);
        let bucket = self.buckets.entry(key.clone()).or_default();
        let totals = &mut bucket.totals;
        totals.uncached_input_tokens += record.totals.uncached_input_tokens;
        totals.cached_input_tokens += record.totals.cached_input_tokens;
        totals.cache_creation_tokens += record.totals.cache_creation_tokens;
        totals.output_tokens += record.totals.output_tokens;
        totals.reasoning_tokens += record.totals.reasoning_tokens;
        bucket.cost_usd += priced.cost_usd;
        if let Some(add) = priced.category_cost_usd {
            bucket.category_cost_usd = Some(match bucket.category_cost_usd.take() {
                Some(sum) => UsageCategoryCost {
                    input: sum.input + add.input,
                    cache_read: sum.cache_read + add.cache_read,
                    cache_write: sum.cache_write + add.cache_write,
                    output: sum.output + add.output,
                },
                None => add,
            });
        }
        match record.speed {
            Speed::Fast => bucket.fast_cost_usd += priced.cost_usd,
            Speed::Ultrafast => bucket.ultrafast_cost_usd += priced.cost_usd,
            Speed::Standard => {}
        }
        bucket.speed_premium_usd += priced.speed_premium_usd;
        bucket.cache_savings_usd += priced.cache_savings_usd;
        bucket.records += 1;
        match priced.cost_source {
            UsageCostSource::Unpriced => {
                bucket.unpriced_records += 1;
                bucket.unpriced_tokens += record.totals.uncached_input_tokens
                    + record.totals.cached_input_tokens
                    + record.totals.cache_creation_tokens
                    + record.totals.output_tokens;
            }
            UsageCostSource::ProviderReported => bucket.provider_reported_records += 1,
            UsageCostSource::ModelPriced => {}
        }
    }

    pub(crate) fn finish(mut self) -> Vec<UsageBucket> {
        let held: Vec<(UsageRecord, Option<BucketKey>)> =
            self.seen.drain().map(|(_, entry)| entry).collect();
        for (record, bucket) in held {
            if let Some(key) = bucket {
                self.accumulate(&key, &record);
            }
        }
        let hourly_since = self.options.hourly_window.map(|(since_ms, _)| since_ms);
        let mut buckets: Vec<UsageBucket> = self
            .buckets
            .into_iter()
            .map(|(key, bucket)| {
                let optional = |value: f64| {
                    let rounded = round_usd(value);
                    if rounded == 0.0 { None } else { Some(rounded) }
                };
                UsageBucket {
                    day: key.day,
                    hour_start: hourly_since
                        .map(|since_ms| iso_millis(since_ms + key.hour_index * HOUR_MS)),
                    provider: key.provider,
                    model: key.model,
                    source_path: if key.source.is_empty() {
                        None
                    } else {
                        Some(key.source)
                    },
                    cost_source: resolve_cost_source(&bucket),
                    totals: bucket.totals,
                    cost_usd: bucket.cost_usd,
                    cache_savings_usd: bucket.cache_savings_usd,
                    category_cost_usd: bucket.category_cost_usd.map(|cost| UsageCategoryCost {
                        input: round_usd(cost.input),
                        cache_read: round_usd(cost.cache_read),
                        cache_write: round_usd(cost.cache_write),
                        output: round_usd(cost.output),
                    }),
                    fast_cost_usd: optional(bucket.fast_cost_usd),
                    ultrafast_cost_usd: optional(bucket.ultrafast_cost_usd),
                    speed_premium_usd: optional(bucket.speed_premium_usd),
                    records: bucket.records,
                    unpriced_records: bucket.unpriced_records,
                    unpriced_tokens: bucket.unpriced_tokens,
                    sessions: bucket.sessions.len() as u64,
                }
            })
            .collect();
        buckets.sort_by(|a, b| {
            a.day
                .cmp(&b.day)
                .then_with(|| a.hour_start.cmp(&b.hour_start))
                .then_with(|| a.provider.cmp(&b.provider))
                .then_with(|| a.model.cmp(&b.model))
                .then_with(|| a.source_path.cmp(&b.source_path))
        });
        buckets
    }
}

fn round_usd(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

fn resolve_cost_source(bucket: &BucketTotals) -> UsageCostSource {
    if bucket.unpriced_records == bucket.records {
        UsageCostSource::Unpriced
    } else if bucket.provider_reported_records == bucket.records {
        UsageCostSource::ProviderReported
    } else {
        UsageCostSource::ModelPriced
    }
}

#[cfg(test)]
mod tests {
    use super::{AggregatorOptions, DayFormatter, UsageAggregator, iso_millis};
    use crate::pricing::parse_rate_table;
    use crate::records::{Speed, UsageRecord};
    use kingscode_protocol::{UsageProviderKind, UsageTokenTotals};
    use serde_json::json;
    use std::collections::HashMap;

    fn record(timestamp_ms: i64, output: u64, key: Option<&str>) -> UsageRecord {
        UsageRecord {
            provider: UsageProviderKind::Claude,
            timestamp_ms,
            model: "m".to_string(),
            session_id: "s".to_string(),
            totals: UsageTokenTotals {
                output_tokens: output,
                ..UsageTokenTotals::default()
            },
            cache_creation_1h_tokens: 0,
            reported_cost_usd: None,
            speed: Speed::Standard,
            dedupe_key: key.map(str::to_string),
        }
    }

    #[test]
    fn days_follow_the_time_zone() {
        // 2026-11-01T02:30:00Z is still Oct 31 in New York.
        let mut days = DayFormatter::new("America/New_York");
        assert_eq!(days.day(1_793_500_200_000), "2026-10-31");
        let mut utc = DayFormatter::new("Not/AZone");
        assert_eq!(utc.day(1_793_500_200_000), "2026-11-01");
        assert_eq!(iso_millis(1_793_500_200_000), "2026-11-01T02:30:00.000Z");
    }

    #[test]
    fn copies_count_once_with_their_largest_counts() {
        let rates = parse_rate_table(&json!({
            "m": { "input_cost_per_token": 0.000001, "output_cost_per_token": 0.000002 }
        }));
        let overrides = HashMap::new();
        let aliases = HashMap::new();
        let mut aggregator = UsageAggregator::new(AggregatorOptions {
            time_zone: "UTC",
            since_day: "2026-11-01",
            until_day: "2026-11-01",
            hourly_window: None,
            rates: &rates,
            overrides: &overrides,
            model_aliases: &aliases,
            model_filter: None,
        });
        let in_window = 1_793_500_200_000;
        assert!(aggregator.add(&record(in_window, 10, Some("a")), "/dir"));
        assert!(!aggregator.add(&record(in_window, 30, Some("a")), "/dir"));
        assert!(aggregator.add(&record(in_window, 5, None), "/dir"));
        assert!(!aggregator.add(&record(0, 5, None), "/dir"));
        let buckets = aggregator.finish();
        assert_eq!(buckets.len(), 1);
        let Some(bucket) = buckets.first() else {
            panic!("expected a bucket");
        };
        assert_eq!(bucket.totals.output_tokens, 35);
        assert_eq!(bucket.records, 2);
        assert_eq!(bucket.sessions, 1);
        assert!((bucket.cost_usd - 0.00007).abs() < 1e-12);
    }
}
