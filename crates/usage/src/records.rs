//! One billed model call read from a transcript, before pricing and bucketing.

use kingscode_protocol::{UsageProviderKind, UsageTokenTotals};
use serde::{Deserialize, Serialize};

/// Service tier a call was billed at; fast and ultrafast cost more per token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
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
