//! Usage tracking schemas: token and cost totals scanned from local agent transcripts
//! (`usage.summary`), model price status (`usage.refresh_rates`), and account usage limits
//! that agent probes report. Field names and shapes mirror the web client's `UsageSummary` contract
//! so the web client passes them through unchanged.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Bumped for incompatible `UsageSummary` changes; the web client checks it.
pub const USAGE_CONTRACT_VERSION: u32 = 6;

/// Agents whose local usage KingsCode reads: CLI transcripts, and SubQ's ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum UsageProviderKind {
    Claude,
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    Antigravity,
    #[serde(rename = "subq")]
    Subq,
}

impl UsageProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Antigravity => "antigravity",
            Self::Subq => "subq",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum UsageResolution {
    Day,
    Hour,
}

/// Matches a provider's original model ID, before model aliases apply. No provider matches any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageModelSelector {
    #[serde(default)]
    #[ts(optional)]
    pub provider: Option<String>,
    pub model: String,
}

/// Keeps records matching `include` (all when omitted) and not matching `exclude`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageModelFilter {
    #[serde(default)]
    #[ts(optional)]
    pub include: Option<Vec<UsageModelSelector>>,
    #[serde(default)]
    #[ts(optional)]
    pub exclude: Option<Vec<UsageModelSelector>>,
}

/// A user-set price for one model, in USD per million tokens. Cache prices default to input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsagePriceOverride {
    pub input_cost_per_million_tokens: f64,
    pub output_cost_per_million_tokens: f64,
    #[serde(default)]
    #[ts(optional)]
    pub cache_read_cost_per_million_tokens: Option<f64>,
    #[serde(default)]
    #[ts(optional)]
    pub cache_write_cost_per_million_tokens: Option<f64>,
}

/// One usage window to summarize. Days are `YYYY-MM-DD` in `time_zone`; hourly windows also
/// need `since_time`/`until_time` instants at most 24 hours apart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummaryParams {
    pub since_day: String,
    pub until_day: String,
    /// IANA zone used to assign records to days.
    pub time_zone: String,
    #[serde(default)]
    #[ts(optional)]
    pub resolution: Option<UsageResolution>,
    #[serde(default)]
    #[ts(optional)]
    pub since_time: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub until_time: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub model_filter: Option<UsageModelFilter>,
    /// Keyed by model ID as reported (after aliases); replaces the downloaded price.
    #[serde(default)]
    pub price_overrides: BTreeMap<String, UsagePriceOverride>,
    /// Reported model ID to the model it should be counted and priced as.
    #[serde(default)]
    pub model_aliases: BTreeMap<String, String>,
    /// Days of history kept for deleted transcripts; `None` keeps everything.
    #[serde(default)]
    #[ts(optional)]
    pub retention_days: Option<u32>,
}

/// Input tokens are uncached + cache reads + cache writes; reasoning is already in output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageTokenTotals {
    #[ts(type = "number")]
    pub uncached_input_tokens: u64,
    #[ts(type = "number")]
    pub cached_input_tokens: u64,
    #[ts(type = "number")]
    pub cache_creation_tokens: u64,
    #[ts(type = "number")]
    pub output_tokens: u64,
    #[ts(type = "number")]
    pub reasoning_tokens: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageCategoryCost {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum UsageCostSource {
    ProviderReported,
    ModelPriced,
    Unpriced,
}

/// Totals for one day (or hour), provider, model, and transcript directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucket {
    pub day: String,
    /// Hour start as an ISO instant (`2026-01-01T10:00:00.000Z`); hourly windows only.
    #[serde(default)]
    #[ts(optional)]
    pub hour_start: Option<String>,
    pub provider: UsageProviderKind,
    pub model: String,
    #[serde(default)]
    #[ts(optional)]
    pub source_path: Option<String>,
    pub totals: UsageTokenTotals,
    pub cost_usd: f64,
    pub cache_savings_usd: f64,
    #[serde(default)]
    #[ts(optional)]
    pub category_cost_usd: Option<UsageCategoryCost>,
    #[serde(default)]
    #[ts(optional)]
    pub fast_cost_usd: Option<f64>,
    #[serde(default)]
    #[ts(optional)]
    pub ultrafast_cost_usd: Option<f64>,
    #[serde(default)]
    #[ts(optional)]
    pub speed_premium_usd: Option<f64>,
    pub cost_source: UsageCostSource,
    #[ts(type = "number")]
    pub records: u64,
    #[ts(type = "number")]
    pub unpriced_records: u64,
    #[ts(type = "number")]
    pub unpriced_tokens: u64,
    #[ts(type = "number")]
    pub sessions: u64,
}

/// Identifies a transcript directory so clients merging several environments count it once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageSourceFingerprint {
    pub host_id: String,
    pub provider: UsageProviderKind,
    pub resolved_home_path: String,
    /// `device:inode` of the directory; empty when unknown.
    pub volume_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum UsageSourceStatus {
    Ok,
    Missing,
    Partial,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageSource {
    pub fingerprint: UsageSourceFingerprint,
    pub status: UsageSourceStatus,
    #[ts(type = "number")]
    pub scanned_files: u64,
    #[ts(type = "number")]
    pub skipped_files: u64,
    #[ts(type = "number")]
    pub malformed_records: u64,
    #[ts(type = "number")]
    pub distinct_sessions: u64,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum UsagePricingStatus {
    Fresh,
    Cached,
    Unavailable,
}

/// Where model prices came from and how current they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsagePricing {
    pub status: UsagePricingStatus,
    pub source: String,
    /// ISO instant of the last successful download.
    pub fetched_at: Option<String>,
    #[ts(type = "number")]
    pub known_models: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub contract_version: u32,
    pub read_at: String,
    pub time_zone: String,
    pub since_day: String,
    pub until_day: String,
    pub buckets: Vec<UsageBucket>,
    pub sources: Vec<UsageSource>,
    pub pricing: UsagePricing,
    #[ts(type = "number")]
    pub scan_duration_ms: u64,
    #[serde(default)]
    #[ts(optional)]
    pub model_filter: Option<UsageModelFilter>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentUsageWindowKind {
    Session,
    Weekly,
    Monthly,
    Other,
}

/// One account limit, such as Claude's 5-hour session or Codex's weekly window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentUsageWindow {
    /// Stable per provider, so later reports replace the same row.
    pub id: String,
    pub kind: AgentUsageWindowKind,
    pub label: String,
    /// 0 to 100.
    pub used_percent: f64,
    /// ISO instant the window resets.
    pub resets_at: Option<String>,
    pub window_duration_mins: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentUsageLimitsUnavailableReason {
    /// The account has no limits to report, such as an API key.
    Unsupported,
    /// The agent could not be asked.
    ProbeFailed,
}

/// Account usage limits an agent reported when it was probed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentUsageLimits {
    #[ts(type = "number")]
    pub checked_at_ms: i64,
    pub windows: Vec<AgentUsageWindow>,
    /// A monthly spend cap of $0, which has no percentage to show as a window.
    #[serde(default)]
    pub zero_spend_cap: bool,
    #[serde(default)]
    pub unavailable: Option<AgentUsageLimitsUnavailableReason>,
}
