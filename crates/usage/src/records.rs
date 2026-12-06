//! One billed model call read from a transcript, plus compact pre-aggregated rollups kept in
//! memory and on disk in place of raw historical records.

use std::collections::{BTreeMap, HashMap};

use kingscode_protocol::{UsageProviderKind, UsageTokenTotals};
use serde::{Deserialize, Serialize};

/// 15 minutes in milliseconds. Every IANA timezone offset is a multiple of 15 minutes, so all
/// timestamps in one 15-minute UTC slot map to the same local calendar day in every timezone and
/// the same hour in any 15-minute-aligned hourly window.
pub(crate) const ROLLUP_SLOT_MS: i64 = 15 * 60 * 1000;

/// Service tier a call was billed at; fast and ultrafast cost more per token.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Speed {
    #[default]
    Standard,
    Fast,
    Ultrafast,
}

fn is_standard(speed: &Speed) -> bool {
    *speed == Speed::Standard
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Field names are short because every record of every recent transcript is kept in the
/// on-disk scan cache.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct UsageRecord {
    #[serde(rename = "p")]
    pub(crate) provider: UsageProviderKind,
    #[serde(rename = "t")]
    pub(crate) timestamp_ms: i64,
    #[serde(rename = "m")]
    pub(crate) model: String,
    #[serde(rename = "s", default)]
    pub(crate) session_id: String,
    #[serde(rename = "u")]
    pub(crate) totals: UsageTokenTotals,
    /// Part of `cache_creation_tokens` written to the 1-hour cache, which costs more.
    #[serde(rename = "h", default, skip_serializing_if = "is_zero")]
    pub(crate) cache_creation_1h_tokens: u64,
    #[serde(rename = "c", default, skip_serializing_if = "Option::is_none")]
    pub(crate) reported_cost_usd: Option<f64>,
    #[serde(rename = "f", default, skip_serializing_if = "is_standard")]
    pub(crate) speed: Speed,
    /// Copies of one billed message share this key and are counted once.
    #[serde(rename = "k", default, skip_serializing_if = "Option::is_none")]
    pub(crate) dedupe_key: Option<String>,
}

/// Copies of one billed message share a key: keep each token channel's maximum and the larger
/// reported cost, preserving the first copy's time, model, session, and speed.
pub(crate) fn merge_usage_copies(held: &mut UsageRecord, copy: &UsageRecord) {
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

/// Maps a Unix millisecond timestamp to its 15-minute UTC slot index.
pub(crate) fn quarter_hour_slot(timestamp_ms: i64) -> i64 {
    timestamp_ms.div_euclid(ROLLUP_SLOT_MS)
}

/// Start instant (UTC milliseconds) of a 15-minute slot.
pub(crate) fn slot_start_ms(slot: i64) -> i64 {
    slot.saturating_mul(ROLLUP_SLOT_MS)
}

/// Groups single-call prompt sizes along known LiteLLM long-context pricing boundaries so
/// summing multiple calls into one rollup never promotes them into a higher context tier.
pub(crate) fn prompt_tier_band(prompt: u64) -> u8 {
    if prompt <= 32_000 {
        0
    } else if prompt <= 64_000 {
        1
    } else if prompt <= 100_000 {
        2
    } else if prompt <= 128_000 {
        3
    } else if prompt <= 200_000 {
        4
    } else if prompt <= 256_000 {
        5
    } else if prompt <= 272_000 {
        6
    } else if prompt <= 500_000 {
        7
    } else if prompt <= 1_000_000 {
        8
    } else {
        9
    }
}

/// Compact pre-aggregated usage for one (15-min UTC slot, provider, model, speed, prompt tier,
/// cost shape) slice within a single source file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct UsageRollup {
    #[serde(rename = "q")]
    pub(crate) quarter_hour_slot: i64,
    #[serde(rename = "p")]
    pub(crate) provider: UsageProviderKind,
    #[serde(rename = "m")]
    pub(crate) model: String,
    #[serde(rename = "u")]
    pub(crate) totals: UsageTokenTotals,
    /// Sum of per-record clamped 1-hour cache creation tokens (`<= totals.cache_creation_tokens`).
    #[serde(rename = "h", default, skip_serializing_if = "is_zero")]
    pub(crate) cache_creation_1h_tokens: u64,
    /// Sum of provider-reported USD costs when every record in this rollup reported a cost.
    /// `cost_usd` stays exact across merged rollups, while proportional `category_cost_usd` /
    /// `speed_premium_usd` breakdowns scale by the merged slot ratio when records with differing
    /// reported-vs-list ratios share a slot, model, and prompt tier.
    #[serde(rename = "c", default, skip_serializing_if = "Option::is_none")]
    pub(crate) reported_cost_usd: Option<f64>,
    #[serde(rename = "f", default, skip_serializing_if = "is_standard")]
    pub(crate) speed: Speed,
    /// Representative single-call prompt size for context-tier pricing lookup.
    #[serde(rename = "pt", default, skip_serializing_if = "is_zero")]
    pub(crate) representative_prompt_tokens: u64,
    /// Number of billed model calls merged into this rollup.
    #[serde(rename = "n")]
    pub(crate) record_count: u64,
    /// Distinct non-empty session IDs that contributed to this rollup.
    #[serde(rename = "s", default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) session_ids: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct RollupKey {
    quarter_hour_slot: i64,
    provider: UsageProviderKind,
    model: String,
    speed: Speed,
    prompt_band: u8,
    has_reported_cost: bool,
    has_nonzero_tokens: bool,
}

fn has_nonzero_tokens(totals: &UsageTokenTotals) -> bool {
    totals.uncached_input_tokens > 0
        || totals.cached_input_tokens > 0
        || totals.cache_creation_tokens > 0
        || totals.output_tokens > 0
}

fn insert_session_id(sessions: &mut Vec<String>, session_id: &str) {
    if session_id.is_empty() {
        return;
    }
    if !sessions.iter().any(|existing| existing == session_id) {
        sessions.push(session_id.to_string());
    }
}

/// Deduplicates intra-file keyed records and folds records or existing rollups into compact
/// [`UsageRollup`] entries.
#[derive(Default)]
pub(crate) struct RollupBuilder {
    keyed_records: HashMap<String, UsageRecord>,
    keyed_order: Vec<String>,
    rollups: HashMap<RollupKey, UsageRollup>,
}

impl RollupBuilder {
    /// Adds one raw record, merging duplicate copies that share a `dedupe_key` before rolling up.
    pub(crate) fn add_record(&mut self, record: UsageRecord) {
        if let Some(key) = record.dedupe_key.clone() {
            if let Some(held) = self.keyed_records.get_mut(&key) {
                merge_usage_copies(held, &record);
            } else {
                self.keyed_order.push(key.clone());
                self.keyed_records.insert(key, record);
            }
            return;
        }
        self.fold_record(record);
    }

    /// Merges an already-aggregated rollup into the builder.
    pub(crate) fn add_rollup(&mut self, rollup: UsageRollup) {
        let reported_cost = rollup.reported_cost_usd.filter(|cost| cost.is_finite());
        let key = RollupKey {
            quarter_hour_slot: rollup.quarter_hour_slot,
            provider: rollup.provider,
            model: rollup.model.clone(),
            speed: rollup.speed,
            prompt_band: prompt_tier_band(rollup.representative_prompt_tokens),
            has_reported_cost: reported_cost.is_some(),
            has_nonzero_tokens: has_nonzero_tokens(&rollup.totals),
        };
        let clamped_1h = rollup
            .cache_creation_1h_tokens
            .min(rollup.totals.cache_creation_tokens);
        if let Some(existing) = self.rollups.get_mut(&key) {
            existing.totals.uncached_input_tokens = existing
                .totals
                .uncached_input_tokens
                .saturating_add(rollup.totals.uncached_input_tokens);
            existing.totals.cached_input_tokens = existing
                .totals
                .cached_input_tokens
                .saturating_add(rollup.totals.cached_input_tokens);
            existing.totals.cache_creation_tokens = existing
                .totals
                .cache_creation_tokens
                .saturating_add(rollup.totals.cache_creation_tokens);
            existing.totals.output_tokens = existing
                .totals
                .output_tokens
                .saturating_add(rollup.totals.output_tokens);
            existing.totals.reasoning_tokens = existing
                .totals
                .reasoning_tokens
                .saturating_add(rollup.totals.reasoning_tokens);
            existing.cache_creation_1h_tokens =
                existing.cache_creation_1h_tokens.saturating_add(clamped_1h);
            existing.reported_cost_usd = match (existing.reported_cost_usd, reported_cost) {
                (Some(left), Some(right)) => Some(left + right),
                (Some(cost), None) | (None, Some(cost)) => Some(cost),
                (None, None) => None,
            };
            existing.record_count = existing.record_count.saturating_add(rollup.record_count);
            for session_id in &rollup.session_ids {
                insert_session_id(&mut existing.session_ids, session_id);
            }
        } else {
            let mut session_ids = Vec::new();
            for session_id in &rollup.session_ids {
                insert_session_id(&mut session_ids, session_id);
            }
            self.rollups.insert(
                key,
                UsageRollup {
                    quarter_hour_slot: rollup.quarter_hour_slot,
                    provider: rollup.provider,
                    model: rollup.model,
                    totals: rollup.totals,
                    cache_creation_1h_tokens: clamped_1h,
                    reported_cost_usd: reported_cost,
                    speed: rollup.speed,
                    representative_prompt_tokens: rollup.representative_prompt_tokens,
                    record_count: rollup.record_count,
                    session_ids,
                },
            );
        }
    }

    fn fold_record(&mut self, record: UsageRecord) {
        let prompt = prompt_tokens(&record.totals);
        let clamped_1h = record
            .cache_creation_1h_tokens
            .min(record.totals.cache_creation_tokens);
        let reported_cost = record.reported_cost_usd.filter(|cost| cost.is_finite());
        let mut session_ids = Vec::new();
        if !record.session_id.is_empty() {
            session_ids.push(record.session_id);
        }
        self.add_rollup(UsageRollup {
            quarter_hour_slot: quarter_hour_slot(record.timestamp_ms),
            provider: record.provider,
            model: record.model,
            totals: record.totals,
            cache_creation_1h_tokens: clamped_1h,
            reported_cost_usd: reported_cost,
            speed: record.speed,
            representative_prompt_tokens: prompt,
            record_count: 1,
            session_ids,
        });
    }

    /// Finalizes all deduplicated records into deterministically sorted rollups.
    pub(crate) fn finish(mut self) -> Vec<UsageRollup> {
        let keys = std::mem::take(&mut self.keyed_order);
        for key in keys {
            if let Some(record) = self.keyed_records.remove(&key) {
                self.fold_record(record);
            }
        }
        let mut out: Vec<UsageRollup> = self.rollups.into_values().collect();
        for rollup in &mut out {
            rollup.session_ids.sort();
        }
        out.sort_by(|left, right| {
            left.quarter_hour_slot
                .cmp(&right.quarter_hour_slot)
                .then_with(|| left.provider.cmp(&right.provider))
                .then_with(|| left.model.cmp(&right.model))
                .then_with(|| left.speed.cmp(&right.speed))
                .then_with(|| {
                    prompt_tier_band(left.representative_prompt_tokens)
                        .cmp(&prompt_tier_band(right.representative_prompt_tokens))
                })
                .then_with(|| {
                    left.reported_cost_usd
                        .is_some()
                        .cmp(&right.reported_cost_usd.is_some())
                })
        });
        out
    }
}

/// Folds raw malformed-record timestamps into sorted `(quarter_hour_slot, count)` pairs.
pub(crate) fn rollup_malformed_timestamps(timestamps: &[i64]) -> Vec<(i64, u64)> {
    let mut counts: BTreeMap<i64, u64> = BTreeMap::new();
    for &timestamp_ms in timestamps {
        let entry = counts.entry(quarter_hour_slot(timestamp_ms)).or_insert(0);
        *entry = entry.saturating_add(1);
    }
    counts.into_iter().collect()
}

/// Merges two `(quarter_hour_slot, count)` slices into a sorted combined vector.
pub(crate) fn merge_malformed_slots(left: &[(i64, u64)], right: &[(i64, u64)]) -> Vec<(i64, u64)> {
    let mut counts: BTreeMap<i64, u64> = BTreeMap::new();
    for &(slot, count) in left.iter().chain(right.iter()) {
        if count > 0 {
            let entry = counts.entry(slot).or_insert(0);
            *entry = entry.saturating_add(count);
        }
    }
    counts.into_iter().collect()
}

/// Uncached input + cache reads + cache writes.
pub(crate) fn prompt_tokens(totals: &UsageTokenTotals) -> u64 {
    totals.uncached_input_tokens + totals.cached_input_tokens + totals.cache_creation_tokens
}

/// Reads a JSON token count, treating anything other than a non-negative integer as zero.
pub(crate) fn token_count(value: Option<&serde_json::Value>) -> u64 {
    match value {
        Some(serde_json::Value::Number(number)) => match number.as_u64() {
            Some(count) => count,
            None => match number.as_f64() {
                Some(float) if float.is_finite() && float >= 0.0 => float.round() as u64,
                _ => 0,
            },
        },
        _ => 0,
    }
}

/// Milliseconds since the epoch from an RFC 3339 string or a number of milliseconds.
pub(crate) fn parse_timestamp_ms(value: Option<&serde_json::Value>) -> Option<i64> {
    match value {
        Some(serde_json::Value::String(text)) => match text.parse::<jiff::Timestamp>() {
            Ok(timestamp) => Some(timestamp.as_millisecond()),
            Err(_) => None,
        },
        Some(serde_json::Value::Number(number)) => match number.as_f64() {
            Some(float) if float.is_finite() && float > 0.0 => Some(float as i64),
            _ => None,
        },
        _ => None,
    }
}
