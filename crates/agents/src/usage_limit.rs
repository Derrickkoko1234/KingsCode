//! Recognises an agent stopping because the user hit a usage or rate limit, and when it resets.
//!
//! Pure parsing over the shapes each agent really sends, so ordinary failures (a plain 429, a
//! context overflow, a sign-in error) are never mistaken for a limit. Verified signals:
//!
//! - **Claude Code** (`claude` 2.1.332, stream-json): `rate_limit_event` frames carry
//!   `rate_limit_info {status, resetsAt (epoch seconds), rateLimitType}`; a turn the account's
//!   limit refused ends in a `result` frame with `is_error: true` and
//!   `api_error: "usage_limit_reached"` (its `api_error_params.rate_limit_info` says which limit
//!   and when it resets), and text such as `You've hit your 5-hour limit · resets 3pm
//!   (Europe/London)`. Older CLIs say `Claude AI usage limit reached|<epoch seconds>`.
//! - **Codex** (`codex-acp` 2.12.1): the turn fails with JSON-RPC error `-32603` whose
//!   `data.codexErrorInfo` is `"usageLimitExceeded"` and `data.message` the CLI's
//!   `You've hit your usage limit. ...`. The error has no reset time; callers fall back to the
//!   rate limits Codex wrote to its session files (`exhausted_window_reset_ms`).
//! - **claude-agent-acp** (0.113.0): the turn error's `data` is `{errorKind: "rate_limit",
//!   rateLimit: {status, resetsAt, ...}}` and its text is the CLI's.
//! - **OpenCode** and **Antigravity**: text only. OpenCode words them `... usage limit reached`;
//!   Antigravity's Google backend names `QUOTA_EXHAUSTED` and a `quotaResetDelay`. These are
//!   matched from strings found in the installed binaries, not from a captured ACP error.
//!
//! ACP stop reasons (`end_turn`, `max_tokens`, `max_turn_requests`, `refusal`, `cancelled`) never
//! signal a limit.

use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use kingscode_protocol::AgentUsageLimits;
use serde_json::Value;

/// A turn that stopped on a usage limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageLimitSignal {
    /// When the limit resets (epoch ms), if the agent said.
    pub reset_at_ms: Option<i64>,
    /// The agent's own wording, for the turn's failure message.
    pub message: String,
}

/// An epoch timestamp this far from zero is milliseconds, not seconds.
const EPOCH_MS_THRESHOLD: i64 = 100_000_000_000;

/// The reset time of a Claude Code `rate_limit_event` that refused the request (`status:
/// "rejected"`), in epoch ms. An `allowed` or `allowed_warning` event is informational.
pub fn claude_rate_limit_event_reset_ms(frame: &Value) -> Option<i64> {
    if frame.get("type").and_then(Value::as_str) != Some("rate_limit_event") {
        return None;
    }
    match frame.get("rate_limit_info") {
        Some(info) => rejected_rate_limit_reset_ms(info),
        None => None,
    }
}

/// `rate_limit_info` (or `rateLimit`) that refused a request: its `resetsAt` in epoch ms.
fn rejected_rate_limit_reset_ms(info: &Value) -> Option<i64> {
    if info.get("status").and_then(Value::as_str) != Some("rejected") {
        return None;
    }
    match info.get("resetsAt") {
        Some(reset) => epoch_to_ms(reset),
        None => None,
    }
}

/// Whether a failed Claude Code `result` frame is a usage limit, and when it resets. `message` is
/// the frame's error text; `observed_reset_at_ms` the reset a `rate_limit_event` reported earlier
/// in the turn. Typed (`api_error`) and textual signals both count; an error that is neither
/// (a 429 on the organization's rate, a network failure) is not a limit.
pub fn claude_result_usage_limit(
    frame: &Value,
    message: &str,
    observed_reset_at_ms: Option<i64>,
    now_ms: i64,
) -> Option<UsageLimitSignal> {
    let typed = frame.get("api_error").and_then(Value::as_str) == Some("usage_limit_reached");
    let text = limit_text_reset(message, now_ms);
    if !typed && text.is_none() {
        return None;
    }
    let params_reset = frame
        .pointer("/api_error_params/rate_limit_info")
        .and_then(|info| info.get("resetsAt"))
        .and_then(epoch_to_ms);
    let reset_at_ms = match (params_reset, observed_reset_at_ms) {
        (Some(reset), _) | (None, Some(reset)) => Some(reset),
        (None, None) => text.flatten(),
    };
    Some(UsageLimitSignal {
        reset_at_ms,
        message: message.to_string(),
    })
}

/// Whether an ACP agent's JSON-RPC error is a usage limit, and when it resets. `message` is the
/// error's `message` and `data` its optional `data`. Codex's typed `codexErrorInfo` and
/// claude-agent-acp's `errorKind` are checked first, then the wording every agent shares.
pub fn acp_error_usage_limit(
    message: &str,
    data: Option<&Value>,
    now_ms: i64,
) -> Option<UsageLimitSignal> {
    let detail = data
        .and_then(|data| data.get("message"))
        .and_then(Value::as_str);
    // Codex's error message is a bare "Internal error"; the sentence is in `data.message`.
    let text = match detail {
        Some(detail) if !detail.trim().is_empty() => detail,
        _ => message,
    };
    let codex_typed = data
        .and_then(|data| data.get("codexErrorInfo"))
        .and_then(Value::as_str)
        == Some("usageLimitExceeded");
    // claude-agent-acp reports `rate_limit` for plain 429s too: only a refusal with a reset, or
    // the limit's own wording, is a usage limit.
    let claude_reset = data
        .filter(|data| data.get("errorKind").and_then(Value::as_str) == Some("rate_limit"))
        .and_then(|data| data.get("rateLimit"))
        .and_then(rejected_rate_limit_reset_ms);
    let text_reset = limit_text_reset(text, now_ms);
    let quota_reset = data.and_then(|data| quota_reset_delay_ms(data, now_ms));
    if !codex_typed && claude_reset.is_none() && text_reset.is_none() && quota_reset.is_none() {
        return None;
    }
    Some(UsageLimitSignal {
        reset_at_ms: claude_reset.or(quota_reset).or(text_reset.flatten()),
        message: text.to_string(),
    })
}

/// The latest reset among a probe's windows that are used up and still ahead, in epoch ms: the
/// time the account can run again. `None` when no window is exhausted (the data is stale or the
/// limit is not one of the windows), so a reset is never guessed.
pub fn exhausted_window_reset_ms(limits: &AgentUsageLimits, now_ms: i64) -> Option<i64> {
    limits
        .windows
        .iter()
        .filter(|window| window.used_percent >= 99.5)
        .filter_map(|window| window.resets_at.as_deref())
        .filter_map(|iso| Timestamp::from_str(iso).ok())
        .map(|timestamp| timestamp.as_millisecond())
        .filter(|reset_ms| *reset_ms > now_ms)
        .max()
}

/// The reset time of Codex's exhausted limit, read from the rate limits it last wrote to its
/// session files. `codex-acp` only: other agents keep no such record.
pub async fn codex_reset_fallback_ms(
    command: &str,
    env: &BTreeMap<String, String>,
    now_ms: i64,
) -> Option<i64> {
    let command_name = Path::new(command)
        .file_stem()
        .and_then(|name| name.to_str());
    if command_name != Some("codex-acp") {
        return None;
    }
    let sessions_dir = kingscode_usage::codex_sessions_dir(env);
    let limits = match tokio::task::spawn_blocking(move || {
        kingscode_usage::read_codex_usage_limits(&sessions_dir, now_ms)
    })
    .await
    {
        Ok(Some(limits)) => limits,
        Ok(None) | Err(_) => return None,
    };
    exhausted_window_reset_ms(&limits, now_ms)
}

/// A JSON number of epoch seconds (or ms) as epoch ms.
fn epoch_to_ms(value: &Value) -> Option<i64> {
    let number = match value.as_i64() {
        Some(number) => number,
        None => match value.as_f64() {
            Some(float) if float.is_finite() => float as i64,
            _ => return None,
        },
    };
    if number <= 0 {
        return None;
    }
    if number >= EPOCH_MS_THRESHOLD {
        Some(number)
    } else {
        number.checked_mul(1000)
    }
}

/// `None`: the text is not a usage-limit notice. `Some(reset)`: it is, and `reset` is the reset
/// time it states (if any).
fn limit_text_reset(text: &str, now_ms: i64) -> Option<Option<i64>> {
    // ASCII lowercasing keeps byte offsets, so positions found in `lower` index `text`.
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("claude ai usage limit reached") {
        return Some(legacy_claude_reset_ms(text));
    }
    if !is_limit_wording(&lower.replace('\u{2019}', "'")) {
        return None;
    }
    Some(resets_clause_ms(text, &lower, now_ms))
}

/// Wording that means "your plan's usage ran out", not a transient rate limit or a size limit.
fn is_limit_wording(lower: &str) -> bool {
    const NOT_A_USAGE_LIMIT: [&str; 5] = [
        "context",
        "token limit",
        "rate limit exceeded",
        "max_tokens",
        "fast limit",
    ];
    if NOT_A_USAGE_LIMIT
        .iter()
        .any(|phrase| lower.contains(phrase))
    {
        return false;
    }
    // Claude Code: "You've hit your 5-hour limit", "You've hit your weekly limit",
    // "You've hit your monthly spend limit"; Codex: "You've hit your usage limit".
    let hit_your_limit = match lower.split_once("you've hit your ") {
        Some((_, rest)) => rest
            .split(['·', '.', '\n'])
            .next()
            .is_some_and(|clause| clause.contains("limit")),
        None => false,
    };
    hit_your_limit
        || lower.contains("usage limit reached")
        || lower.contains("usage limit exceeded")
        || lower.contains("you're out of extra usage")
        || lower.contains("quota_exhausted")
}

/// `Claude AI usage limit reached|<epoch seconds>`, from CLIs before the `resets` wording.
fn legacy_claude_reset_ms(text: &str) -> Option<i64> {
    let Some((_, rest)) = text.split_once('|') else {
        return None;
    };
    let Some(digits) = rest.split_whitespace().next() else {
        return None;
    };
    match digits.parse::<i64>() {
        Ok(seconds) => epoch_to_ms(&Value::from(seconds)),
        Err(_) => None,
    }
}

/// The time of a `resets <time>` clause: `resets 3pm`, `resets 7:10am (Europe/London)` (the
/// next such wall-clock time, in that zone or the system's), or `resets in 4h 30m`. A clause with
/// a date this does not read yields `None` rather than a wrong time.
fn resets_clause_ms(text: &str, lower: &str, now_ms: i64) -> Option<i64> {
    let marker = "resets ";
    let Some(marker_start) = lower.find(marker) else {
        return None;
    };
    let Some(after_marker) = text.get(marker_start + marker.len()..) else {
        return None;
    };
    let rest = after_marker.trim_start();
    if let Some(duration) = rest.strip_prefix("in ") {
        return match duration_ms(duration) {
            Some(delay) => now_ms.checked_add(delay),
            None => None,
        };
    }
    let Some(digits_end) = rest.find(|c: char| !c.is_ascii_digit() && c != ':') else {
        return None;
    };
    let (clock, after_clock) = rest.split_at(digits_end);
    let is_pm = match after_clock.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("pm") => true,
        Some("am") => false,
        _ => return None,
    };
    let (hour_text, minute_text) = match clock.split_once(':') {
        Some(parts) => parts,
        None => (clock, "0"),
    };
    let (Ok(hour_12), Ok(minute)) = (hour_text.parse::<i8>(), minute_text.parse::<i8>()) else {
        return None;
    };
    if !(1..=12).contains(&hour_12) || !(0..=59).contains(&minute) {
        return None;
    }
    let hour_24 = (hour_12 % 12) + if is_pm { 12 } else { 0 };
    let zone_name = after_clock
        .get(2..)
        .map(str::trim_start)
        .and_then(|tail| tail.strip_prefix('('))
        .and_then(|tail| tail.split_once(')'))
        .map(|(name, _)| name);
    let zone = match zone_name {
        Some(name) => match TimeZone::get(name) {
            Ok(zone) => zone,
            Err(_) => return None,
        },
        None => TimeZone::system(),
    };
    next_wall_clock_ms(hour_24, minute, &zone, now_ms)
}

/// The next time (after `now_ms`) the clock in `zone` reads `hour:minute`, in epoch ms.
fn next_wall_clock_ms(hour: i8, minute: i8, zone: &TimeZone, now_ms: i64) -> Option<i64> {
    let Ok(now_timestamp) = Timestamp::from_millisecond(now_ms) else {
        return None;
    };
    let now = now_timestamp.to_zoned(zone.clone());
    let today = now.date();
    for date in [Some(today), today.tomorrow().ok()] {
        let Some(date) = date else {
            continue;
        };
        let Ok(candidate) = date.at(hour, minute, 0, 0).to_zoned(zone.clone()) else {
            continue;
        };
        let candidate_ms = candidate.timestamp().as_millisecond();
        if candidate_ms > now_ms {
            return Some(candidate_ms);
        }
    }
    None
}

/// Google's `quotaResetDelay` (`"3600s"`, `"5h48m24s"`) anywhere in an error's `data`, as a reset
/// time. Only read alongside `QUOTA_EXHAUSTED`, never alone.
fn quota_reset_delay_ms(data: &Value, now_ms: i64) -> Option<i64> {
    if !data.to_string().contains("QUOTA_EXHAUSTED") {
        return None;
    }
    let Some(delay_text) = find_string_field(data, "quotaResetDelay") else {
        return None;
    };
    match duration_ms(delay_text) {
        Some(delay) => now_ms.checked_add(delay),
        None => None,
    }
}

fn find_string_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    match value {
        Value::Object(map) => {
            if let Some(found) = map.get(key).and_then(Value::as_str) {
                return Some(found);
            }
            map.values().find_map(|child| find_string_field(child, key))
        }
        Value::Array(items) => items.iter().find_map(|child| find_string_field(child, key)),
        _ => None,
    }
}

/// `4h 30m`, `5h48m24s`, `3600.5s`: the sum of its number-and-unit parts, in ms. `None` for
/// anything else, so text after a duration is ignored but an unknown unit is not guessed.
fn duration_ms(text: &str) -> Option<i64> {
    let mut total_ms: f64 = 0.0;
    let mut number = String::new();
    let mut parts = 0;
    for c in text.chars() {
        if c.is_ascii_digit() || c == '.' {
            number.push(c);
            continue;
        }
        if c == ' ' && number.is_empty() {
            continue;
        }
        let unit_ms = match c {
            'd' => 86_400_000.0,
            'h' => 3_600_000.0,
            'm' => 60_000.0,
            's' => 1_000.0,
            _ => break,
        };
        let Ok(amount) = number.parse::<f64>() else {
            return None;
        };
        total_ms += amount * unit_ms;
        number.clear();
        parts += 1;
    }
    if parts == 0 || !total_ms.is_finite() || total_ms <= 0.0 {
        return None;
    }
    Some(total_ms as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingscode_protocol::{AgentUsageWindow, AgentUsageWindowKind};
    use serde_json::json;

    /// 2025-11-13 10:00:00 UTC.
    const NOW_MS: i64 = 1_763_028_000_000;

    fn limit(reset_at_ms: Option<i64>) -> Option<UsageLimitSignal> {
        Some(UsageLimitSignal {
            reset_at_ms,
            message: String::new(),
        })
    }

    fn reset_of(signal: Option<UsageLimitSignal>) -> Option<Option<i64>> {
        signal.map(|signal| signal.reset_at_ms)
    }

    // ----- Claude Code ------------------------------------------------------------------

    #[test]
    fn rate_limit_event_reports_the_reset_only_when_rejected() {
        let rejected = json!({
            "type": "rate_limit_event",
            "rate_limit_info": {"status": "rejected", "resetsAt": 1_763_053_200, "rateLimitType": "five_hour", "isUsingOverage": false},
            "uuid": "u", "session_id": "s"
        });
        assert_eq!(
            claude_rate_limit_event_reset_ms(&rejected),
            Some(1_763_053_200_000)
        );
        for status in ["allowed", "allowed_warning"] {
            let frame = json!({
                "type": "rate_limit_event",
                "rate_limit_info": {"status": status, "resetsAt": 1_763_053_200, "rateLimitType": "seven_day"}
            });
            assert_eq!(claude_rate_limit_event_reset_ms(&frame), None, "{status}");
        }
        let no_reset =
            json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected"}});
        assert_eq!(claude_rate_limit_event_reset_ms(&no_reset), None);
        let other =
            json!({"type": "assistant", "rate_limit_info": {"status": "rejected", "resetsAt": 5}});
        assert_eq!(claude_rate_limit_event_reset_ms(&other), None);
    }

    #[test]
    fn typed_result_is_a_limit_with_the_reset_from_its_params() {
        let frame = json!({
            "type": "result", "subtype": "success", "is_error": true,
            "result": "You've hit your 5-hour limit",
            "api_error": "usage_limit_reached",
            "api_error_params": {"rate_limit_info": {"status": "rejected", "resetsAt": 1_763_053_200, "rateLimitType": "five_hour"}}
        });
        let signal =
            claude_result_usage_limit(&frame, "You've hit your 5-hour limit", None, NOW_MS);
        assert_eq!(reset_of(signal), Some(Some(1_763_053_200_000)));
    }

    #[test]
    fn typed_result_falls_back_to_the_event_then_the_text() {
        let frame = json!({"is_error": true, "api_error": "usage_limit_reached"});
        assert_eq!(
            reset_of(claude_result_usage_limit(
                &frame,
                "limit",
                Some(42_000),
                NOW_MS
            )),
            Some(Some(42_000))
        );
        assert_eq!(
            reset_of(claude_result_usage_limit(&frame, "limit", None, NOW_MS)),
            Some(None)
        );
        let text = "You've hit your limit · resets 3pm (UTC)";
        let utc_frame = json!({"is_error": true, "api_error": "usage_limit_reached"});
        assert_eq!(
            reset_of(claude_result_usage_limit(&utc_frame, text, None, NOW_MS)),
            Some(Some(NOW_MS + 5 * 3_600_000))
        );
    }

    #[test]
    fn textual_result_is_a_limit_even_without_the_typed_field() {
        let frame = json!({"is_error": true, "result": "..."});
        let text = "You've hit your session limit · resets 7:10am (UTC)";
        // 07:10 UTC has passed at 10:00 UTC, so the next one is tomorrow.
        let next = NOW_MS + 21 * 3_600_000 + 10 * 60_000;
        assert_eq!(
            reset_of(claude_result_usage_limit(&frame, text, None, NOW_MS)),
            Some(Some(next))
        );
        let legacy = format!("Claude AI usage limit reached|{}", 1_763_053_200);
        assert_eq!(
            reset_of(claude_result_usage_limit(&frame, &legacy, None, NOW_MS)),
            Some(Some(1_763_053_200_000))
        );
    }

    #[test]
    fn claude_notice_wording_variants() {
        for text in [
            "You've hit your 5-hour limit · resets 3pm (Europe/London)",
            "You\u{2019}ve hit your weekly limit · resets 12am (UTC)",
            "You've hit your Opus limit",
            "You've hit your monthly spend limit",
            "You're out of extra usage · resets 3pm",
            "Claude AI usage limit reached|1763053200",
            "Usage limit reached",
        ] {
            assert!(limit_text_reset(text, NOW_MS).is_some(), "{text}");
        }
    }

    #[test]
    fn ordinary_claude_failures_are_not_limits() {
        let frame = json!({"is_error": true, "subtype": "success"});
        for text in [
            "API Error: 429 {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"This request would exceed the rate limit for your organization\"}}",
            "Rate limit exceeded, retry later",
            "Not logged in · Please run /login",
            "Prompt is too long: context limit reached",
            "Claude Code exited unexpectedly",
            "Output token limit exceeded (max_tokens)",
            "You've hit your fast limit",
            "API Error: 529 overloaded_error",
            "",
        ] {
            assert_eq!(
                claude_result_usage_limit(&frame, text, None, NOW_MS),
                None,
                "{text}"
            );
        }
        // A rejected rate-limit event alone does not make a failure a usage limit.
        assert_eq!(
            claude_result_usage_limit(&frame, "API Error: 500", Some(5_000), NOW_MS),
            None
        );
        // `model_requires_usage_credits` is a billing refusal, not a limit that resets.
        let credits = json!({"is_error": true, "api_error": "model_requires_usage_credits"});
        assert_eq!(
            claude_result_usage_limit(&credits, "needs usage credits", None, NOW_MS),
            None
        );
    }

    // ----- reset clauses ----------------------------------------------------------------

    #[test]
    fn resets_clause_reads_times_zones_and_durations() {
        // 15:00 in London is 15:00 UTC in November.
        let three_pm_london = NOW_MS + 5 * 3_600_000;
        assert_eq!(
            limit_text_reset("You've hit your limit · resets 3pm (Europe/London)", NOW_MS),
            Some(Some(three_pm_london))
        );
        // New York is UTC-5 in November: 3pm there is 20:00 UTC.
        assert_eq!(
            limit_text_reset(
                "You've hit your limit · resets 3pm (America/New_York)",
                NOW_MS
            ),
            Some(Some(NOW_MS + 10 * 3_600_000))
        );
        assert_eq!(
            limit_text_reset("You've hit your limit · resets 10am (UTC)", NOW_MS),
            Some(Some(NOW_MS + 24 * 3_600_000)),
            "the same minute is not ahead, so tomorrow"
        );
        assert_eq!(
            limit_text_reset("You've hit your limit · resets in 4h 30m", NOW_MS),
            Some(Some(NOW_MS + 4 * 3_600_000 + 30 * 60_000))
        );
    }

    #[test]
    fn unreadable_reset_clauses_leave_the_reset_unknown() {
        for text in [
            "You've hit your limit · resets Dec 5, 3pm (UTC)",
            "You've hit your limit · resets 3pm (Not/AZone)",
            "You've hit your limit · resets 13pm (UTC)",
            "You've hit your limit",
        ] {
            assert_eq!(limit_text_reset(text, NOW_MS), Some(None), "{text}");
        }
    }

    // ----- ACP agents -------------------------------------------------------------------

    #[test]
    fn codex_usage_limit_error_is_typed_and_has_no_reset() {
        let data = json!({
            "message": "You've hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/settings/usage to purchase more credits or try again at 4:15 PM.",
            "codexErrorInfo": "usageLimitExceeded"
        });
        let signal = acp_error_usage_limit("Internal error", Some(&data), NOW_MS);
        let Some(signal) = signal else {
            panic!("a usageLimitExceeded error is a limit");
        };
        assert_eq!(signal.reset_at_ms, None);
        assert!(signal.message.starts_with("You've hit your usage limit."));
    }

    #[test]
    fn codex_typed_error_is_a_limit_whatever_its_text_says() {
        let data = json!({"message": "boom", "codexErrorInfo": "usageLimitExceeded"});
        assert!(acp_error_usage_limit("Internal error", Some(&data), NOW_MS).is_some());
        // Other Codex error kinds are not.
        for kind in [
            "rateLimitExceeded",
            "serverOverloaded",
            "contextWindowExceeded",
            "unauthorized",
        ] {
            let data = json!({"message": "boom", "codexErrorInfo": kind});
            assert_eq!(
                acp_error_usage_limit("Internal error", Some(&data), NOW_MS),
                None,
                "{kind}"
            );
        }
    }

    #[test]
    fn claude_agent_acp_rate_limit_needs_a_rejection_or_the_limit_wording() {
        let rejected = json!({
            "errorKind": "rate_limit",
            "rateLimit": {"status": "rejected", "resetsAt": 1_763_053_200, "rateLimitType": "seven_day"}
        });
        assert_eq!(
            reset_of(acp_error_usage_limit(
                "You've hit your weekly limit",
                Some(&rejected),
                NOW_MS
            )),
            Some(Some(1_763_053_200_000))
        );
        let plain_429 = json!({"errorKind": "rate_limit"});
        assert_eq!(
            acp_error_usage_limit("429 Too Many Requests", Some(&plain_429), NOW_MS),
            None
        );
        let warning = json!({"errorKind": "rate_limit", "rateLimit": {"status": "allowed_warning", "resetsAt": 5}});
        assert_eq!(
            acp_error_usage_limit("Rate limited", Some(&warning), NOW_MS),
            None
        );
        let billing = json!({"errorKind": "billing_error"});
        assert_eq!(
            acp_error_usage_limit("Credit balance is too low", Some(&billing), NOW_MS),
            None
        );
    }

    #[test]
    fn opencode_and_antigravity_wording() {
        for message in [
            "Free usage limit reached. Connect a provider or subscribe to OpenCode Go to keep going, or switch models.",
            "Workspace usage limit reached. Model use is paused until the limit resets.",
            "usage limit reached. Switch to a free model, or turn on Extra Usage on the Go page in OpenCode Console to keep going.",
        ] {
            assert_eq!(
                reset_of(acp_error_usage_limit(message, None, NOW_MS)),
                Some(None),
                "{message}"
            );
        }
        let google = json!({
            "status": "RESOURCE_EXHAUSTED",
            "details": [{"reason": "QUOTA_EXHAUSTED", "metadata": {"quotaResetDelay": "5h48m24s"}}]
        });
        assert_eq!(
            reset_of(acp_error_usage_limit(
                "You have exhausted your capacity",
                Some(&google),
                NOW_MS
            )),
            Some(Some(NOW_MS + (5 * 3_600 + 48 * 60 + 24) * 1_000))
        );
        // The delay alone, without the quota wording, is not enough.
        let retry = json!({"details": [{"quotaResetDelay": "30s"}]});
        assert_eq!(
            acp_error_usage_limit("Try later", Some(&retry), NOW_MS),
            None
        );
    }

    #[test]
    fn ordinary_acp_errors_are_not_limits() {
        for (code_message, data) in [
            (
                "Internal error",
                Some(
                    json!({"message": "Rate limit exceeded", "codexErrorInfo": "rateLimitExceeded"}),
                ),
            ),
            ("Authentication required", None),
            ("ACP request failed", None),
            (
                "Invalid params",
                Some(json!({"message": "context window exceeded"})),
            ),
            (
                "Internal error",
                Some(json!({"message": "connection reset by peer"})),
            ),
            ("Request failed with status 429 Too Many Requests", None),
            ("Token limit exceeded for this model", None),
        ] {
            assert_eq!(
                acp_error_usage_limit(code_message, data.as_ref(), NOW_MS),
                None,
                "{code_message}"
            );
        }
    }

    // ----- Codex fallback ---------------------------------------------------------------

    fn window(id: &str, used_percent: f64, resets_at: Option<&str>) -> AgentUsageWindow {
        AgentUsageWindow {
            id: id.to_string(),
            kind: AgentUsageWindowKind::Session,
            label: id.to_string(),
            used_percent,
            resets_at: resets_at.map(str::to_string),
            window_duration_mins: None,
        }
    }

    fn limits(windows: Vec<AgentUsageWindow>) -> AgentUsageLimits {
        AgentUsageLimits {
            checked_at_ms: NOW_MS,
            windows,
            zero_spend_cap: false,
            unavailable: None,
        }
    }

    #[test]
    fn the_fallback_uses_the_latest_exhausted_window_still_ahead() {
        // NOW is 2025-11-13T10:00:00Z.
        let both = limits(vec![
            window("primary", 100.0, Some("2025-11-13T15:00:00Z")),
            window("secondary", 100.0, Some("2025-11-17T00:00:00Z")),
        ]);
        let weekly_ms = 1_763_337_600_000;
        assert_eq!(exhausted_window_reset_ms(&both, NOW_MS), Some(weekly_ms));

        let only_session = limits(vec![
            window("primary", 100.0, Some("2025-11-13T15:00:00Z")),
            window("secondary", 40.0, Some("2025-11-17T00:00:00Z")),
        ]);
        assert_eq!(
            exhausted_window_reset_ms(&only_session, NOW_MS),
            Some(1_763_046_000_000)
        );
    }

    #[test]
    fn the_fallback_never_guesses() {
        let stale = limits(vec![window("primary", 100.0, Some("2025-11-12T15:00:00Z"))]);
        assert_eq!(exhausted_window_reset_ms(&stale, NOW_MS), None);
        let none_full = limits(vec![window("primary", 90.0, Some("2025-11-13T15:00:00Z"))]);
        assert_eq!(exhausted_window_reset_ms(&none_full, NOW_MS), None);
        let no_reset = limits(vec![window("primary", 100.0, None)]);
        assert_eq!(exhausted_window_reset_ms(&no_reset, NOW_MS), None);
        let bad = limits(vec![window("primary", 100.0, Some("soon"))]);
        assert_eq!(exhausted_window_reset_ms(&bad, NOW_MS), None);
        assert_eq!(limit(None).map(|s| s.reset_at_ms), Some(None));
    }

    #[test]
    fn durations_and_epochs() {
        assert_eq!(duration_ms("3600s"), Some(3_600_000));
        assert_eq!(duration_ms("1h30m"), Some(5_400_000));
        assert_eq!(duration_ms("1.5s"), Some(1_500));
        assert_eq!(duration_ms("soon"), None);
        assert_eq!(duration_ms("0s"), None);
        assert_eq!(epoch_to_ms(&json!(1_763_053_200)), Some(1_763_053_200_000));
        assert_eq!(
            epoch_to_ms(&json!(1_763_053_200_000_i64)),
            Some(1_763_053_200_000)
        );
        assert_eq!(epoch_to_ms(&json!(0)), None);
        assert_eq!(epoch_to_ms(&json!("1763053200")), None);
    }
}
