//! Buckets priced usage records by day (or hour), provider, model, and transcript directory,
//! counting each billed message once across every file in the scan.

use std::collections::{HashMap, HashSet};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use kingscode_protocol::{
    UsageBucket, UsageCategoryCost, UsageCostSource, UsageModelFilter, UsageModelSelector,
    UsageProviderKind, UsageTokenTotals,
};

use crate::pricing::{ModelRate, PricedRecord, RateTable, price_record, price_rollup};
use crate::records::{Speed, UsageRecord, UsageRollup, merge_usage_copies, slot_start_ms};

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

fn selector_matches(
    selector: &UsageModelSelector,
    provider: UsageProviderKind,
    model: &str,
) -> bool {
    selector.model == model
        && match selector.provider.as_deref() {
            Some(expected) => expected == provider.as_str(),
            None => true,
        }
}

/// Matches original model IDs, so an alias cannot pull excluded usage into a kept model.
fn keeps_model(
    filter: Option<&UsageModelFilter>,
    provider: UsageProviderKind,
    raw_model: &str,
) -> bool {
    let Some(filter) = filter else {
        return true;
    };
    let model = raw_model.trim();
    let included = match filter.include.as_ref() {
        Some(include) => include
            .iter()
            .any(|selector| selector_matches(selector, provider, model)),
        None => true,
    };
    let excluded = match filter.exclude.as_ref() {
        Some(exclude) => exclude
            .iter()
            .any(|selector| selector_matches(selector, provider, model)),
        None => false,
    };
    included && !excluded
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
        if !keeps_model(self.options.model_filter, input.provider, &input.model) {
            return false;
        }
        let mut record = input.clone();
        if let Some(alias) = self.options.model_aliases.get(&record.model) {
            record.model = alias.clone();
        }
        if let Some(key) = record.dedupe_key.clone() {
            if let Some((held, bucket)) = self.seen.get_mut(&key) {
                if bucket.is_some() {
                    merge_usage_copies(held, &record);
                }
                return false;
            }
            let bucket = self.place_in_window_at(
                record.timestamp_ms,
                record.provider,
                &record.model,
                source,
            );
            let counted = bucket.is_some();
            if let Some(bucket_key) = bucket.as_ref() {
                self.note_session(bucket_key, &record.session_id);
            }
            self.seen.insert(key, (record, bucket));
            return counted;
        }
        let Some(bucket_key) =
            self.place_in_window_at(record.timestamp_ms, record.provider, &record.model, source)
        else {
            return false;
        };
        self.note_session(&bucket_key, &record.session_id);
        self.accumulate(&bucket_key, &record);
        true
    }

    /// Accumulates a compact pre-aggregated [`UsageRollup`] into the matching bucket; returns
    /// `true` when the rollup falls inside the requested window and passes the model filter.
    pub(crate) fn add_rollup(&mut self, input: &UsageRollup, source: &str) -> bool {
        if !keeps_model(self.options.model_filter, input.provider, &input.model) {
            return false;
        }
        let mut rollup = input.clone();
        if let Some(alias) = self.options.model_aliases.get(&rollup.model) {
            rollup.model = alias.clone();
        }
        let timestamp_ms = slot_start_ms(rollup.quarter_hour_slot);
        let Some(bucket_key) =
            self.place_in_window_at(timestamp_ms, rollup.provider, &rollup.model, source)
        else {
            return false;
        };
        for session_id in &rollup.session_ids {
            self.note_session(&bucket_key, session_id);
        }
        let priced = price_rollup(self.options.rates, self.options.overrides, &rollup);
        self.accumulate_priced(
            &bucket_key,
            &rollup.totals,
            rollup.speed,
            rollup.record_count,
            priced,
        );
        true
    }

    fn note_session(&mut self, key: &BucketKey, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let bucket = self.buckets.entry(key.clone()).or_default();
        bucket.sessions.insert(session_id.to_string());
    }

    fn place_in_window_at(
        &mut self,
        timestamp_ms: i64,
        provider: UsageProviderKind,
        model: &str,
        source: &str,
    ) -> Option<BucketKey> {
        if let Some((since_ms, until_ms)) = self.options.hourly_window
            && (timestamp_ms < since_ms || timestamp_ms >= until_ms)
        {
            return None;
        }
        let day = self.days.day(timestamp_ms);
        let hour_index = match self.options.hourly_window {
            Some((since_ms, _)) => (timestamp_ms - since_ms).div_euclid(HOUR_MS),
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
            provider,
            model: model.to_string(),
            source: source.to_string(),
        })
    }

    fn accumulate(&mut self, key: &BucketKey, record: &UsageRecord) {
        let priced = price_record(self.options.rates, self.options.overrides, record);
        self.accumulate_priced(key, &record.totals, record.speed, 1, priced);
    }

    fn accumulate_priced(
        &mut self,
        key: &BucketKey,
        record_totals: &UsageTokenTotals,
        speed: Speed,
        record_count: u64,
        priced: PricedRecord,
    ) {
        let bucket = self.buckets.entry(key.clone()).or_default();
        let totals = &mut bucket.totals;
        totals.uncached_input_tokens += record_totals.uncached_input_tokens;
        totals.cached_input_tokens += record_totals.cached_input_tokens;
        totals.cache_creation_tokens += record_totals.cache_creation_tokens;
        totals.output_tokens += record_totals.output_tokens;
        totals.reasoning_tokens += record_totals.reasoning_tokens;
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
        match speed {
            Speed::Fast => bucket.fast_cost_usd += priced.cost_usd,
            Speed::Ultrafast => bucket.ultrafast_cost_usd += priced.cost_usd,
            Speed::Standard => {}
        }
        bucket.speed_premium_usd += priced.speed_premium_usd;
        bucket.cache_savings_usd += priced.cache_savings_usd;
        bucket.records += record_count;
        match priced.cost_source {
            UsageCostSource::Unpriced => {
                bucket.unpriced_records += record_count;
                bucket.unpriced_tokens += record_totals.uncached_input_tokens
                    + record_totals.cached_input_tokens
                    + record_totals.cache_creation_tokens
                    + record_totals.output_tokens;
            }
            UsageCostSource::ProviderReported => bucket.provider_reported_records += record_count,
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

    #[test]
    fn rollup_aggregation_matches_raw_record_aggregation() {
        use crate::records::RollupBuilder;
        use kingscode_protocol::{UsageModelFilter, UsageModelSelector};

        let rates = parse_rate_table(&json!({
            "claude-opus-4-5": {
                "input_cost_per_token": 0.000003,
                "output_cost_per_token": 0.000015,
                "cache_read_input_token_cost": 0.0000003,
                "cache_creation_input_token_cost": 0.00000375,
                "cache_creation_input_token_cost_above_1hr": 0.000006,
                "input_cost_per_token_above_200k_tokens": 0.000006,
                "output_cost_per_token_above_200k_tokens": 0.0000225,
                "provider_specific_entry": { "fast": 2.0 }
            },
            "gpt-5": {
                "input_cost_per_token": 0.000001,
                "output_cost_per_token": 0.000004
            }
        }));
        let overrides = HashMap::new();
        let mut aliases = HashMap::new();
        aliases.insert("gpt-5-old".to_string(), "gpt-5".to_string());
        let filter = UsageModelFilter {
            include: None,
            exclude: Some(vec![UsageModelSelector {
                provider: Some("claude".to_string()),
                model: "excluded-model".to_string(),
            }]),
        };

        // Mix of:
        // - base-tier records whose combined prompt exceeds 200k (must stay base tier!),
        // - a genuine >200k long-context record,
        // - fast-speed record,
        // - duplicate keyed copies (max-merged),
        // - 1h cache creation tokens,
        // - provider-reported cost record,
        // - aliased model, excluded model, and timezone boundary (UTC+05:30).
        let raw_records = vec![
            UsageRecord {
                provider: UsageProviderKind::Claude,
                timestamp_ms: 1_793_500_200_000, // 2026-11-01T02:30:00Z
                model: "claude-opus-4-5".to_string(),
                session_id: "s1".to_string(),
                totals: UsageTokenTotals {
                    uncached_input_tokens: 120_000,
                    cached_input_tokens: 20_000,
                    cache_creation_tokens: 10_000,
                    output_tokens: 500,
                    reasoning_tokens: 0,
                },
                cache_creation_1h_tokens: 4_000,
                reported_cost_usd: None,
                speed: Speed::Standard,
                dedupe_key: Some("m1:r1".to_string()),
            },
            // Partial duplicate of m1:r1 with higher output -> must merge to max(500, 900) = 900.
            UsageRecord {
                provider: UsageProviderKind::Claude,
                timestamp_ms: 1_793_500_205_000,
                model: "claude-opus-4-5".to_string(),
                session_id: "s1".to_string(),
                totals: UsageTokenTotals {
                    uncached_input_tokens: 120_000,
                    cached_input_tokens: 20_000,
                    cache_creation_tokens: 10_000,
                    output_tokens: 900,
                    reasoning_tokens: 0,
                },
                cache_creation_1h_tokens: 4_000,
                reported_cost_usd: None,
                speed: Speed::Standard,
                dedupe_key: Some("m1:r1".to_string()),
            },
            // Second base-tier call in same 15-min slot: 150k + 150k = 300k > 200k, must NOT
            // trigger the 200k long-context tier when rolled up!
            UsageRecord {
                provider: UsageProviderKind::Claude,
                timestamp_ms: 1_793_500_300_000,
                model: "claude-opus-4-5".to_string(),
                session_id: "s2".to_string(),
                totals: UsageTokenTotals {
                    uncached_input_tokens: 150_000,
                    cached_input_tokens: 0,
                    cache_creation_tokens: 0,
                    output_tokens: 300,
                    reasoning_tokens: 0,
                },
                cache_creation_1h_tokens: 0,
                reported_cost_usd: None,
                speed: Speed::Standard,
                dedupe_key: Some("m2:r2".to_string()),
            },
            // Genuine long-context (>200k prompt) fast-speed call.
            UsageRecord {
                provider: UsageProviderKind::Claude,
                timestamp_ms: 1_793_500_400_000,
                model: "claude-opus-4-5".to_string(),
                session_id: "s2".to_string(),
                totals: UsageTokenTotals {
                    uncached_input_tokens: 250_000,
                    cached_input_tokens: 10_000,
                    cache_creation_tokens: 0,
                    output_tokens: 200,
                    reasoning_tokens: 0,
                },
                cache_creation_1h_tokens: 0,
                reported_cost_usd: None,
                speed: Speed::Fast,
                dedupe_key: Some("m3:r3".to_string()),
            },
            // Aliased model with provider-reported cost.
            UsageRecord {
                provider: UsageProviderKind::OpenCode,
                timestamp_ms: 1_793_500_500_000,
                model: "gpt-5-old".to_string(),
                session_id: "s3".to_string(),
                totals: UsageTokenTotals {
                    uncached_input_tokens: 1_000,
                    cached_input_tokens: 0,
                    cache_creation_tokens: 0,
                    output_tokens: 100,
                    reasoning_tokens: 0,
                },
                cache_creation_1h_tokens: 0,
                reported_cost_usd: Some(0.05),
                speed: Speed::Standard,
                dedupe_key: None,
            },
            // Excluded model (filtered out on both paths).
            UsageRecord {
                provider: UsageProviderKind::Claude,
                timestamp_ms: 1_793_500_600_000,
                model: "excluded-model".to_string(),
                session_id: "s4".to_string(),
                totals: UsageTokenTotals {
                    uncached_input_tokens: 500,
                    ..UsageTokenTotals::default()
                },
                cache_creation_1h_tokens: 0,
                reported_cost_usd: None,
                speed: Speed::Standard,
                dedupe_key: None,
            },
        ];

        // Check both daily (half-hour timezone) and hourly windows.
        for (time_zone, hourly_window) in [
            ("Asia/Kolkata", None),
            ("America/New_York", None),
            ("UTC", Some((1_793_498_400_000_i64, 1_793_512_800_000_i64))),
        ] {
            let mut raw_agg = UsageAggregator::new(AggregatorOptions {
                time_zone,
                since_day: "2026-10-31",
                until_day: "2026-11-02",
                hourly_window,
                rates: &rates,
                overrides: &overrides,
                model_aliases: &aliases,
                model_filter: Some(&filter),
            });
            for record in &raw_records {
                raw_agg.add(record, "/src");
            }
            let raw_buckets = raw_agg.finish();

            let mut builder = RollupBuilder::default();
            for record in &raw_records {
                builder.add_record(record.clone());
            }
            let rollups = builder.finish();
            assert!(
                rollups.len() < raw_records.len(),
                "rollups should compact duplicate and matching records"
            );

            let mut rollup_agg = UsageAggregator::new(AggregatorOptions {
                time_zone,
                since_day: "2026-10-31",
                until_day: "2026-11-02",
                hourly_window,
                rates: &rates,
                overrides: &overrides,
                model_aliases: &aliases,
                model_filter: Some(&filter),
            });
            for rollup in &rollups {
                rollup_agg.add_rollup(rollup, "/src");
            }
            let rollup_buckets = rollup_agg.finish();

            assert_eq!(raw_buckets.len(), rollup_buckets.len());
            for (raw_bucket, rollup_bucket) in raw_buckets.iter().zip(rollup_buckets.iter()) {
                assert_eq!(raw_bucket.day, rollup_bucket.day);
                assert_eq!(raw_bucket.hour_start, rollup_bucket.hour_start);
                assert_eq!(raw_bucket.provider, rollup_bucket.provider);
                assert_eq!(raw_bucket.model, rollup_bucket.model);
                assert_eq!(raw_bucket.source_path, rollup_bucket.source_path);
                assert_eq!(raw_bucket.totals, rollup_bucket.totals);
                assert_eq!(raw_bucket.cost_source, rollup_bucket.cost_source);
                assert_eq!(raw_bucket.records, rollup_bucket.records);
                assert_eq!(raw_bucket.unpriced_records, rollup_bucket.unpriced_records);
                assert_eq!(raw_bucket.unpriced_tokens, rollup_bucket.unpriced_tokens);
                assert_eq!(raw_bucket.sessions, rollup_bucket.sessions);
                assert!((raw_bucket.cost_usd - rollup_bucket.cost_usd).abs() < 1e-10);
                assert!(
                    (raw_bucket.cache_savings_usd - rollup_bucket.cache_savings_usd).abs() < 1e-10
                );
                assert_eq!(
                    raw_bucket.category_cost_usd,
                    rollup_bucket.category_cost_usd
                );
                assert_eq!(raw_bucket.fast_cost_usd, rollup_bucket.fast_cost_usd);
                assert_eq!(
                    raw_bucket.ultrafast_cost_usd,
                    rollup_bucket.ultrafast_cost_usd
                );
                assert_eq!(
                    raw_bucket.speed_premium_usd,
                    rollup_bucket.speed_premium_usd
                );
            }
        }
    }
}
