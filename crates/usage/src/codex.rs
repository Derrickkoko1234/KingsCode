//! Reads usage from Codex rollouts (`~/.codex/sessions/**/*.jsonl`) and the account limits
//! Codex last reported in them.
//!
//! `token_count` events carry no model or service tier, so both are carried forward from the
//! latest `turn_context` and `thread_settings_applied`. Each event reports the last request's
//! tokens and, usually, the running total; the total is used to drop repeats and replays.
//! Newer rollouts write one `token_usage_record` per request instead.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use kingscode_protocol::{
    AgentUsageLimits, AgentUsageWindow, AgentUsageWindowKind, UsageProviderKind, UsageTokenTotals,
};
use serde_json::{Value, json};

use crate::records::{Speed, UsageRecord, parse_timestamp_ms};
use crate::scan::list_transcript_files;

/// Only lines containing one of these can change usage or parser state.
pub(crate) const USAGE_MARKERS: [&[u8]; 5] = [
    b"\"token_count\"",
    b"\"token_usage_record\"",
    b"\"turn_context\"",
    b"\"thread_settings_applied\"",
    b"\"session_meta\"",
];

/// Forks copy and restamp parent history in a burst (0-40ms gaps); real child usage follows a
/// model turn (5s+ observed).
const FORK_COPY_MAX_GAP_MS: i64 = 1000;

/// Codex token counters, signed so differences can be checked before they are accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CodexUsage {
    input: i64,
    cached: i64,
    cache_write: i64,
    output: i64,
    reasoning: i64,
    total: i64,
}

impl CodexUsage {
    fn fields(&self) -> [i64; 6] {
        [
            self.input,
            self.cached,
            self.cache_write,
            self.output,
            self.reasoning,
            self.total,
        ]
    }

    /// `None` unless every count is non-negative and the counts are consistent.
    fn from_fields(fields: [i64; 6]) -> Option<Self> {
        let [input, cached, cache_write, output, reasoning, total] = fields;
        let usage = Self {
            input,
            cached,
            cache_write,
            output,
            reasoning,
            total,
        };
        let is_valid = fields.iter().all(|count| *count >= 0)
            && cached + cache_write <= input
            && reasoning <= output
            && total >= input + output;
        if is_valid { Some(usage) } else { None }
    }

    fn read(value: Option<&Value>) -> Option<Self> {
        let Some(raw) = value.and_then(Value::as_object) else {
            return None;
        };
        let count = |key: &str, default: i64| -> Option<i64> {
            match raw.get(key) {
                None => Some(default),
                Some(value) => value.as_i64(),
            }
        };
        let (Some(input), Some(output)) = (
            raw.get("input_tokens").and_then(Value::as_i64),
            raw.get("output_tokens").and_then(Value::as_i64),
        ) else {
            return None;
        };
        match (
            count("cached_input_tokens", 0),
            count("cache_write_input_tokens", 0),
            count("reasoning_output_tokens", 0),
            count("total_tokens", input + output),
        ) {
            (Some(cached), Some(cache_write), Some(reasoning), Some(total)) => {
                Self::from_fields([input, cached, cache_write, output, reasoning, total])
            }
            _ => None,
        }
    }

    fn combine(a: [i64; 6], b: [i64; 6], op: fn(i64, i64) -> i64) -> [i64; 6] {
        let mut out = [0; 6];
        for ((slot, left), right) in out.iter_mut().zip(a).zip(b) {
            *slot = op(left, right);
        }
        out
    }

    fn plus(previous: Option<&Self>, last: &Self) -> Option<Self> {
        let base = match previous {
            Some(previous) => previous.fields(),
            None => [0; 6],
        };
        Self::from_fields(Self::combine(base, last.fields(), |a, b| a + b))
    }

    fn minus(&self, other: &Self) -> Option<Self> {
        Self::from_fields(Self::combine(self.fields(), other.fields(), |a, b| a - b))
    }

    fn any_below(&self, other: &Self) -> bool {
        self.fields()
            .iter()
            .zip(other.fields())
            .any(|(mine, theirs)| *mine < theirs)
    }

    fn signature(&self) -> String {
        format!("{:?}", self.fields())
    }
}

#[derive(Debug, Clone)]
struct Attribution {
    timestamp_ms: i64,
    model: String,
    speed: Speed,
}

#[derive(Debug, Clone)]
struct UnreportedRequest {
    attribution: Attribution,
    usage: CodexUsage,
}

/// Parser state carried across the lines of one rollout.
#[derive(Debug, Default)]
pub(crate) struct CodexScanState {
    model: String,
    speed: Speed,
    session_id: String,
    last_usage_signature: Option<String>,
    last_cumulative: Option<CodexUsage>,
    sequence_start_signature: Option<String>,
    latest_cumulative_at_ms: Option<i64>,
    unreported: Option<Vec<UnreportedRequest>>,
    request_ledger_active: bool,
    /// Timestamps of events whose counters did not add up.
    pub(crate) malformed_timestamps: Vec<i64>,
    saw_session_meta: bool,
    suppressing_fork_copies: bool,
    fork_copy_anchor_ms: i64,
}

impl CodexScanState {
    fn date_baseline(&mut self, timestamp_ms: i64) {
        self.latest_cumulative_at_ms = Some(match self.latest_cumulative_at_ms {
            Some(latest) => latest.max(timestamp_ms),
            None => timestamp_ms,
        });
    }

    fn rebase(&mut self, cumulative: CodexUsage, timestamp_ms: i64) {
        self.last_cumulative = Some(cumulative);
        self.date_baseline(timestamp_ms);
        self.unreported = None;
        if cumulative.input + cumulative.output == 0 {
            self.sequence_start_signature = None;
        }
    }

    fn note_malformed(&mut self, timestamp_ms: i64, count: usize) {
        for _ in 0..count {
            self.malformed_timestamps.push(timestamp_ms);
        }
    }

    fn attribution(&self, timestamp_ms: i64) -> Attribution {
        Attribution {
            timestamp_ms,
            model: self.model.clone(),
            speed: self.speed,
        }
    }

    fn is_fork_copy(&mut self, timestamp_ms: i64) -> bool {
        if !self.suppressing_fork_copies {
            return false;
        }
        if timestamp_ms - self.fork_copy_anchor_ms < FORK_COPY_MAX_GAP_MS {
            self.fork_copy_anchor_ms = timestamp_ms;
            return true;
        }
        self.suppressing_fork_copies = false;
        self.last_usage_signature = None;
        false
    }

    fn record(&self, usage: &CodexUsage, attribution: &Attribution) -> UsageRecord {
        UsageRecord {
            provider: UsageProviderKind::Codex,
            timestamp_ms: attribution.timestamp_ms,
            model: attribution.model.clone(),
            session_id: self.session_id.clone(),
            totals: UsageTokenTotals {
                // `from_fields` guarantees cached + cache writes never exceed input.
                uncached_input_tokens: (usage.input - usage.cached - usage.cache_write) as u64,
                cached_input_tokens: usage.cached as u64,
                cache_creation_tokens: usage.cache_write as u64,
                output_tokens: usage.output as u64,
                reasoning_tokens: usage.reasoning as u64,
            },
            cache_creation_1h_tokens: 0,
            reported_cost_usd: None,
            speed: attribution.speed,
            dedupe_key: None,
        }
    }
}

/// Missing, default and standard tiers bill as standard; fast aliases priority.
fn codex_speed(service_tier: Option<&Value>) -> Speed {
    match service_tier.and_then(Value::as_str) {
        Some("priority" | "fast") => Speed::Fast,
        Some("ultrafast") => Speed::Ultrafast,
        _ => Speed::Standard,
    }
}

fn is_forked_session_meta(payload: &serde_json::Map<String, Value>) -> bool {
    payload.get("forked_from_id").is_some_and(Value::is_string)
        || payload
            .get("source")
            .and_then(|source| source.pointer("/subagent/thread_spawn/parent_thread_id"))
            .is_some_and(Value::is_string)
}

/// Splits the jump in the running total across requests that had no `token_count`, when the
/// totals reconcile; `None` when they do not.
fn bridge_unreported(
    previous: Option<&CodexUsage>,
    cumulative: &CodexUsage,
    last: &CodexUsage,
    pending: Option<&Vec<UnreportedRequest>>,
) -> Option<Vec<UnreportedRequest>> {
    let (Some(previous), Some(pending)) = (previous, pending) else {
        return None;
    };
    let mut pending_sum = [0i64; 6];
    for request in pending {
        pending_sum = CodexUsage::combine(pending_sum, request.usage.fields(), |a, b| a + b);
    }
    let jump = CodexUsage::combine(cumulative.fields(), previous.fields(), |a, b| a - b);
    if jump != pending_sum {
        return None;
    }
    let Some((final_request, earlier)) = pending.split_last() else {
        return None;
    };
    let Some(remainder) = final_request.usage.minus(last) else {
        return None;
    };
    let mut bridged: Vec<UnreportedRequest> = earlier.to_vec();
    bridged.push(UnreportedRequest {
        attribution: final_request.attribution.clone(),
        usage: remainder,
    });
    bridged.retain(|request| request.usage.input + request.usage.output > 0);
    Some(bridged)
}

fn discarded_requests(pending: Option<&Vec<UnreportedRequest>>, last: &CodexUsage) -> usize {
    match pending.and_then(|pending| pending.last().map(|last_pending| (pending, last_pending))) {
        Some((pending, final_request)) => pending.len() - usize::from(final_request.usage == *last),
        None => 0,
    }
}

/// Records from one rollout line, updating `state`.
pub(crate) fn parse_line(line: &[u8], state: &mut CodexScanState) -> Vec<UsageRecord> {
    let Ok(parsed) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    parse_record(&parsed, state)
}

fn parse_record(record: &Value, state: &mut CodexScanState) -> Vec<UsageRecord> {
    let Some(payload) = record.get("payload").and_then(Value::as_object) else {
        return Vec::new();
    };
    let record_type = record.get("type").and_then(Value::as_str);
    let payload_type = payload.get("type").and_then(Value::as_str);
    let timestamp_ms = parse_timestamp_ms(record.get("timestamp"));

    if record_type == Some("session_meta") {
        if state.saw_session_meta {
            return Vec::new();
        }
        state.saw_session_meta = true;
        let id = match payload.get("id") {
            Some(id) => Some(id),
            None => payload.get("session_id"),
        };
        if let Some(id) = id.and_then(Value::as_str) {
            state.session_id = id.to_string();
        }
        if let Some(meta_timestamp_ms) = timestamp_ms
            && is_forked_session_meta(payload)
        {
            state.suppressing_fork_copies = true;
            state.fork_copy_anchor_ms = meta_timestamp_ms;
        }
        return Vec::new();
    }

    if record_type == Some("turn_context") {
        state.request_ledger_active = false;
        if let Some(model) = payload.get("model").and_then(Value::as_str) {
            state.model = model.to_string();
        }
        return Vec::new();
    }

    if record_type == Some("token_usage_record") {
        let usage = CodexUsage::read(payload.get("usage"));
        let (Some(timestamp_ms), Some(usage)) = (timestamp_ms, usage) else {
            return Vec::new();
        };
        if state.model.is_empty() || state.is_fork_copy(timestamp_ms) {
            return Vec::new();
        }
        let response_id = payload
            .get("response_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        if let Some(response_id) = response_id {
            let pending = match state.unreported.take() {
                Some(pending) => pending,
                None => Vec::new(),
            };
            state.request_ledger_active = true;
            for request in &pending {
                state.last_cumulative =
                    CodexUsage::plus(state.last_cumulative.as_ref(), &request.usage);
            }
            state.last_cumulative = CodexUsage::plus(state.last_cumulative.as_ref(), &usage);
            state.date_baseline(timestamp_ms);
            let mut records: Vec<UsageRecord> = pending
                .iter()
                .map(|request| state.record(&request.usage, &request.attribution))
                .collect();
            let mut current = state.record(&usage, &state.attribution(timestamp_ms));
            current.dedupe_key = Some(json!(["codex", state.session_id, response_id]).to_string());
            records.push(current);
            return records;
        }
        state.request_ledger_active = false;
        let request = UnreportedRequest {
            attribution: state.attribution(timestamp_ms),
            usage,
        };
        match state.unreported.as_mut() {
            Some(pending) => pending.push(request),
            None => state.unreported = Some(vec![request]),
        }
        return Vec::new();
    }

    if payload_type == Some("thread_settings_applied") {
        if let Some(settings) = payload.get("thread_settings").and_then(Value::as_object) {
            state.speed = codex_speed(settings.get("service_tier"));
        }
        return Vec::new();
    }

    if payload_type != Some("token_count") {
        return Vec::new();
    }
    let Some(info) = payload.get("info").and_then(Value::as_object) else {
        return Vec::new();
    };
    let Some(timestamp_ms) = timestamp_ms else {
        return Vec::new();
    };
    if state.model.is_empty() {
        return Vec::new();
    }
    let last = CodexUsage::read(info.get("last_token_usage"));
    let has_cumulative = info
        .get("total_token_usage")
        .is_some_and(|value| !value.is_null());
    let cumulative = if has_cumulative {
        CodexUsage::read(info.get("total_token_usage"))
    } else {
        None
    };

    if state.is_fork_copy(timestamp_ms) {
        let signature = last.as_ref().map(CodexUsage::signature);
        if let Some(cumulative) = cumulative {
            state.rebase(cumulative, timestamp_ms);
        } else if let Some(last) = last.as_ref()
            && !has_cumulative
            && signature != state.last_usage_signature
        {
            state.last_cumulative = CodexUsage::plus(state.last_cumulative.as_ref(), last);
            state.date_baseline(timestamp_ms);
        }
        state.last_usage_signature = signature;
        return Vec::new();
    }
    if state.request_ledger_active {
        if let Some(cumulative) = cumulative {
            state.rebase(cumulative, timestamp_ms);
        }
        return Vec::new();
    }

    let previous = state.last_cumulative;
    let latest_cumulative_at_ms = state.latest_cumulative_at_ms;
    let pending = state.unreported.clone();
    if let Some(cumulative) = cumulative {
        state.rebase(cumulative, timestamp_ms);
    }
    let Some(last) = last else {
        state.note_malformed(timestamp_ms, 1);
        return Vec::new();
    };
    if has_cumulative && cumulative.is_none() {
        state.note_malformed(timestamp_ms, 1);
        return Vec::new();
    }
    if last.input + last.output == 0 {
        state.last_usage_signature = None;
        return Vec::new();
    }
    if let (Some(cumulative), Some(previous)) = (cumulative.as_ref(), previous.as_ref())
        && cumulative == previous
    {
        return Vec::new();
    }
    if last.total != last.input + last.output {
        state.note_malformed(timestamp_ms, 1);
        return Vec::new();
    }
    let signature = last.signature();
    let mut unreported: Vec<UnreportedRequest> = Vec::new();
    if let Some(cumulative) = cumulative {
        let restarted = cumulative == last;
        let sequence_start = format!("{timestamp_ms}:{signature}");
        if restarted && state.sequence_start_signature.as_deref() == Some(sequence_start.as_str()) {
            state.last_cumulative = previous;
            if latest_cumulative_at_ms.is_none() {
                state.latest_cumulative_at_ms = None;
            }
            return Vec::new();
        }
        let lowered = previous
            .as_ref()
            .is_some_and(|previous| cumulative.any_below(previous));
        let rewound =
            lowered && latest_cumulative_at_ms.is_some_and(|latest| timestamp_ms > latest);
        let reconciled = match previous.as_ref() {
            Some(previous) if !rewound => cumulative.minus(previous) == Some(last),
            _ => cumulative.minus(&last).is_some(),
        };
        if !restarted && !reconciled {
            match bridge_unreported(previous.as_ref(), &cumulative, &last, pending.as_ref()) {
                Some(bridged) => unreported = bridged,
                None => {
                    let is_stale = latest_cumulative_at_ms.is_some_and(|latest| {
                        timestamp_ms < latest
                            || (timestamp_ms == latest
                                && lowered
                                && cumulative.input + cumulative.output > 0)
                    });
                    if is_stale {
                        state.last_cumulative = previous;
                        if pending.is_some() {
                            state.unreported = pending;
                        }
                    }
                    state.note_malformed(timestamp_ms, 1);
                    return Vec::new();
                }
            }
        } else if !restarted && rewound {
            state.note_malformed(timestamp_ms, discarded_requests(pending.as_ref(), &last));
        }
        if restarted {
            state.sequence_start_signature = Some(sequence_start);
        }
    } else {
        if state.last_usage_signature.as_deref() == Some(signature.as_str()) {
            return Vec::new();
        }
        let Some(advanced) = CodexUsage::plus(previous.as_ref(), &last) else {
            state.note_malformed(timestamp_ms, 1);
            return Vec::new();
        };
        state.last_cumulative = Some(advanced);
        state.date_baseline(timestamp_ms);
    }
    state.last_usage_signature = Some(signature);
    let mut records: Vec<UsageRecord> = unreported
        .iter()
        .map(|request| state.record(&request.usage, &request.attribution))
        .collect();
    records.push(state.record(&last, &state.attribution(timestamp_ms)));
    records
}

const SESSION_MINS: u32 = 300;
const WEEK_MINS: u32 = 10_080;
const MONTH_MINS: u32 = 43_200;
/// How many of the newest rollouts to search for a rate-limit report.
const RATE_LIMIT_FILES_SEARCHED: usize = 10;

fn window_kind(minutes: u32) -> (AgentUsageWindowKind, &'static str) {
    if minutes >= MONTH_MINS {
        (AgentUsageWindowKind::Monthly, "Monthly")
    } else if minutes >= WEEK_MINS {
        (AgentUsageWindowKind::Weekly, "Weekly")
    } else {
        (AgentUsageWindowKind::Session, "Session")
    }
}

fn iso_from_epoch_seconds(seconds: f64) -> Option<String> {
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    match jiff::Timestamp::from_millisecond((seconds * 1000.0) as i64) {
        Ok(timestamp) => Some(timestamp.to_string()),
        Err(_) => None,
    }
}

/// One `primary`/`secondary` window. A window whose reset time has passed has refilled, so it
/// reads as unused until Codex reports again.
fn rate_limit_window(
    id: &str,
    window: &Value,
    fallback_minutes: u32,
    event_ms: i64,
    now_ms: i64,
) -> Option<AgentUsageWindow> {
    let Some(used_percent) = window.get("used_percent").and_then(Value::as_f64) else {
        return None;
    };
    let minutes = match window
        .get("window_minutes")
        .and_then(Value::as_u64)
        .map(u32::try_from)
    {
        Some(Ok(minutes)) => minutes,
        Some(Err(_)) => u32::MAX,
        None => fallback_minutes,
    };
    let resets_at_seconds = match window.get("resets_at").and_then(Value::as_f64) {
        Some(seconds) => Some(seconds),
        None => window
            .get("resets_in_seconds")
            .and_then(Value::as_f64)
            .map(|seconds| event_ms as f64 / 1000.0 + seconds),
    };
    let has_reset = resets_at_seconds.is_some_and(|seconds| seconds * 1000.0 <= now_ms as f64);
    let (kind, label) = window_kind(minutes);
    Some(AgentUsageWindow {
        id: id.to_string(),
        kind,
        label: label.to_string(),
        used_percent: if has_reset {
            0.0
        } else {
            used_percent.clamp(0.0, 100.0)
        },
        resets_at: if has_reset {
            None
        } else {
            resets_at_seconds.and_then(iso_from_epoch_seconds)
        },
        window_duration_mins: Some(minutes),
    })
}

/// Windows from a `token_count` event's `rate_limits`, or `None` when it reports none.
fn rate_limits_from(rate_limits: &Value, event_ms: i64, now_ms: i64) -> Option<AgentUsageLimits> {
    if let Some(limit_id) = rate_limits.get("limit_id").and_then(Value::as_str)
        && limit_id != "codex"
    {
        return None;
    }
    // Positions, not durations: without `window_minutes`, Free and Go plans use a monthly
    // primary window and paid plans a 5-hour one.
    let plan = rate_limits.get("plan_type").and_then(Value::as_str);
    let primary_fallback = if matches!(plan, Some("free" | "go")) {
        MONTH_MINS
    } else {
        SESSION_MINS
    };
    let mut windows: Vec<AgentUsageWindow> = Vec::new();
    for (id, fallback) in [("primary", primary_fallback), ("secondary", WEEK_MINS)] {
        if let Some(window) = rate_limits.get(id).filter(|window| window.is_object())
            && let Some(parsed) = rate_limit_window(id, window, fallback, event_ms, now_ms)
        {
            windows.push(parsed);
        }
    }
    if let Some(individual) = rate_limits.get("individual_limit")
        && let Some(remaining) = individual.get("remaining_percent").and_then(Value::as_f64)
    {
        windows.push(AgentUsageWindow {
            id: "individual".to_string(),
            kind: AgentUsageWindowKind::Monthly,
            label: "Monthly credit limit".to_string(),
            used_percent: (100.0 - remaining).clamp(0.0, 100.0),
            resets_at: individual
                .get("resets_at")
                .and_then(Value::as_f64)
                .and_then(iso_from_epoch_seconds),
            window_duration_mins: None,
        });
    }
    if windows.is_empty() {
        return None;
    }
    Some(AgentUsageLimits {
        checked_at_ms: event_ms,
        windows,
        zero_spend_cap: false,
        unavailable: None,
    })
}

/// The limits in the newest `token_count` event that reports any, searching the most recently
/// written rollouts under `sessions_dir`. `None` when Codex has not reported limits there.
pub fn read_codex_usage_limits(sessions_dir: &Path, now_ms: i64) -> Option<AgentUsageLimits> {
    let listing = list_transcript_files(sessions_dir, 0.0);
    let mut files = listing.files;
    files.sort_by(|a, b| b.mtime_ms.total_cmp(&a.mtime_ms));
    for file in files.iter().take(RATE_LIMIT_FILES_SEARCHED) {
        let Ok(handle) = File::open(&file.path) else {
            continue;
        };
        let mut latest: Option<AgentUsageLimits> = None;
        let mut reader = BufReader::new(handle);
        let mut line: Vec<u8> = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if !contains(&line, b"\"rate_limits\"") {
                continue;
            }
            let Ok(event) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if event.pointer("/payload/type").and_then(Value::as_str) != Some("token_count") {
                continue;
            }
            let (Some(rate_limits), Some(event_ms)) = (
                event.pointer("/payload/rate_limits"),
                parse_timestamp_ms(event.get("timestamp")),
            ) else {
                continue;
            };
            if let Some(limits) = rate_limits_from(rate_limits, event_ms, now_ms) {
                latest = Some(limits);
            }
        }
        if latest.is_some() {
            return latest;
        }
    }
    None
}

/// Byte substring search; transcripts are scanned for markers before any JSON parsing.
pub(crate) fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::{CodexScanState, parse_line, rate_limits_from};
    use serde_json::json;

    fn token_count(timestamp: &str, last: [i64; 3], total: Option<[i64; 3]>) -> String {
        let usage = |[input, cached, output]: [i64; 3]| json!({ "input_tokens": input, "cached_input_tokens": cached, "output_tokens": output, "total_tokens": input + output });
        json!({
            "timestamp": timestamp,
            "type": "event_msg",
            "payload": { "type": "token_count", "info": {
                "last_token_usage": usage(last),
                "total_token_usage": total.map(usage),
            } }
        })
        .to_string()
    }

    #[test]
    fn carries_model_forward_and_drops_repeated_totals() {
        let mut state = CodexScanState::default();
        let meta =
            r#"{"timestamp":"2026-11-01T10:00:00Z","type":"session_meta","payload":{"id":"s1"}}"#;
        let turn = r#"{"timestamp":"2026-11-01T10:00:01Z","type":"turn_context","payload":{"model":"gpt-5.5","turn_id":"t1"}}"#;
        assert!(parse_line(meta.as_bytes(), &mut state).is_empty());
        assert!(parse_line(turn.as_bytes(), &mut state).is_empty());

        let first = token_count("2026-11-01T10:00:02Z", [100, 40, 10], Some([100, 40, 10]));
        let records = parse_line(first.as_bytes(), &mut state);
        assert_eq!(records.len(), 1);
        let Some(record) = records.first() else {
            panic!("expected a record");
        };
        assert_eq!(record.model, "gpt-5.5");
        assert_eq!(record.session_id, "s1");
        assert_eq!(record.totals.uncached_input_tokens, 60);
        assert_eq!(record.totals.cached_input_tokens, 40);

        // The same totals again are a repeat, not new usage.
        assert!(parse_line(first.as_bytes(), &mut state).is_empty());

        let second = token_count("2026-11-01T10:00:03Z", [50, 0, 5], Some([150, 40, 15]));
        assert_eq!(parse_line(second.as_bytes(), &mut state).len(), 1);

        // Totals that do not add up are counted as malformed.
        let bad = token_count("2026-11-01T10:00:04Z", [50, 0, 5], Some([999, 40, 15]));
        assert!(parse_line(bad.as_bytes(), &mut state).is_empty());
        assert_eq!(state.malformed_timestamps.len(), 1);
    }

    #[test]
    fn maps_rate_limit_windows() {
        let limits = rate_limits_from(
            &json!({
                "limit_id": "codex",
                "plan_type": "plus",
                "primary": { "used_percent": 32.0, "window_minutes": 300, "resets_at": 4_000_000_000_i64 },
                "secondary": { "used_percent": 10.0, "window_minutes": 10080, "resets_at": 1 }
            }),
            1_000,
            2_000_000,
        );
        let Some(limits) = limits else {
            panic!("expected limits");
        };
        assert_eq!(limits.windows.len(), 2);
        let Some(primary) = limits.windows.first() else {
            panic!("expected a primary window");
        };
        assert_eq!(primary.label, "Session");
        assert!((primary.used_percent - 32.0).abs() < f64::EPSILON);
        let Some(secondary) = limits.windows.get(1) else {
            panic!("expected a secondary window");
        };
        // Its reset time has passed, so it has refilled.
        assert_eq!(secondary.label, "Weekly");
        assert!(secondary.used_percent.abs() < f64::EPSILON);
        assert!(rate_limits_from(&json!({ "limit_id": "other" }), 0, 0).is_none());
    }
}
