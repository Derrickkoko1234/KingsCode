//! Classifies transient network/upstream failures during agent turns, splits inline
//! provider warnings before they are persisted as assistant text, and computes bounded
//! exponential retry delays.

use std::time::Duration;

use serde_json::Value;

/// Prompt sent on retry after a turn already produced progress (tool calls, thinking, or partial
/// text) before a transient network interruption stopped it.
pub const NETWORK_RETRY_CONTINUATION_PROMPT: &str =
    "A network interruption occurred before you finished. Continue where you left off.";

/// Maximum characters allowed in a single inline warning chunk/line to be treated as a
/// standalone provider network warning rather than normal assistant prose.
const MAX_INLINE_WARNING_CHARS: usize = 300;

/// Bounded exponential backoff policy for automatic network-cutout retries within one turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkRetryPolicy {
    pub max_attempts: u32,
    pub initial_delay: Duration,
    pub max_delay: Duration,
    pub max_elapsed: Duration,
}

impl Default for NetworkRetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 10,
            initial_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(30),
            max_elapsed: Duration::from_secs(10 * 60),
        }
    }
}

impl NetworkRetryPolicy {
    /// Returns the delay to wait before `attempt` (1-based), or `None` once the attempt cap or
    /// `max_elapsed` budget has been exhausted.
    pub fn next_delay(&self, attempt: u32, elapsed: Duration) -> Option<Duration> {
        if attempt == 0 || attempt > self.max_attempts || elapsed >= self.max_elapsed {
            return None;
        }
        let exp = attempt.saturating_sub(1).min(31);
        let factor = 1u32.checked_shl(exp);
        let scaled = match factor {
            Some(mult) => self.initial_delay.saturating_mul(mult),
            None => self.max_delay,
        };
        let delay = scaled.min(self.max_delay);
        let remaining = self.max_elapsed.saturating_sub(elapsed);
        if remaining.is_zero() {
            return None;
        }
        Some(delay.min(remaining))
    }
}

/// Normalized provider-reported retry progress (Claude `system/api_retry` or ACP
/// `_session/retrying`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRetryNotice {
    pub message: String,
    pub attempt: u32,
    pub max_attempts: Option<u32>,
    pub retry_delay_ms: Option<u64>,
}

const PERMANENT_ERROR_PATTERNS: [&str; 28] = [
    "unauthorized",
    "unauthenticated",
    "authentication",
    "invalid api key",
    "api key",
    "not logged in",
    "login required",
    "sign in",
    "forbidden",
    "permission denied",
    "http 401",
    "status 401",
    "http 403",
    "status 403",
    "too large",
    "context length",
    "context window",
    "prompt is too long",
    "invalid model",
    "model not found",
    "invalid request",
    "bad request",
    "http 400",
    "status 400",
    "http 413",
    "status 413",
    "usage limit",
    "quota_exhausted",
];

const EXTRA_PERMANENT_ERROR_PATTERNS: [&str; 6] = [
    "quota exceeded",
    "limit reached",
    "failed to spawn",
    "enoent",
    "eperm",
    "no such file",
];

const TRANSIENT_NETWORK_PATTERNS: [&str; 43] = [
    "network issue",
    "network error",
    "networkerr",
    "network connection",
    "network is unreachable",
    "no internet",
    "offline",
    "econnreset",
    "econnrefused",
    "etimedout",
    "enotfound",
    "eai_again",
    "ehostunreach",
    "enetunreach",
    "epipe",
    "esockettimedout",
    "connection reset",
    "connection refused",
    "connection closed",
    "connection lost",
    "connection dropped",
    "connection timed out",
    "connection error",
    "failed to connect",
    "could not connect",
    "unable to connect",
    "socket hang up",
    "unexpected eof",
    "broken pipe",
    "dns lookup",
    "getaddrinfo",
    "fetch failed",
    "und_err_socket",
    "und_err_connect_timeout",
    "stream disconnected",
    "stream closed unexpectedly",
    "upstream connect error",
    "timed out",
    "timeout",
    "service unavailable",
    "temporarily unavailable",
    "bad gateway",
    "gateway timeout",
];

const TRANSIENT_OVERLOAD_PATTERNS: [&str; 3] =
    ["overloaded", "api_error_529", "status: unavailable"];

const STATUS_PREFIXES: [&str; 11] = [
    "http ", "http: ", "status ", "status: ", "status=", "code ", "code: ", "code=", "error ",
    "error: ", "(",
];

fn contains_token_after_prefix(haystack: &str, prefix: &str, code: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(prefix) {
        let after_prefix = start + pos + prefix.len();
        if let Some(rest) = haystack[after_prefix..].strip_prefix(code) {
            let next_is_digit = rest.chars().next().is_some_and(|ch| ch.is_ascii_digit());
            if !next_is_digit {
                return true;
            }
        }
        start = start + pos + 1;
    }
    false
}

/// Returns `true` when `message` describes a transient network, socket, DNS, or upstream
/// availability cutout rather than an auth, request-shape, usage-limit, or local spawn error.
pub fn is_transient_network_error(message: &str) -> bool {
    let lower = message.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }

    if PERMANENT_ERROR_PATTERNS
        .iter()
        .chain(EXTRA_PERMANENT_ERROR_PATTERNS.iter())
        .any(|pat| lower.contains(pat))
    {
        return false;
    }

    if TRANSIENT_NETWORK_PATTERNS
        .iter()
        .chain(TRANSIENT_OVERLOAD_PATTERNS.iter())
        .any(|pat| lower.contains(pat))
    {
        return true;
    }

    if contains_token_after_prefix(&lower, "code ", "14")
        || contains_token_after_prefix(&lower, "code: ", "14")
        || contains_token_after_prefix(&lower, "code=", "14")
    {
        return true;
    }

    for code in ["502", "503", "504", "529"] {
        if STATUS_PREFIXES
            .iter()
            .any(|prefix| contains_token_after_prefix(&lower, prefix, code))
        {
            return true;
        }
    }

    false
}

/// Detects standalone inline provider network warning chunks such as Antigravity's
/// `"\n⚠ There was a network issue connecting to the server, please try again.\n"`.
/// Returns the cleaned error text (without the warning symbol) when matched.
pub fn detect_inline_network_error(chunk: &str) -> Option<String> {
    let trimmed = chunk.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_INLINE_WARNING_CHARS {
        return None;
    }
    let Some(after_symbol) = trimmed.strip_prefix('\u{26A0}') else {
        return None;
    };
    let body = after_symbol.trim_start_matches('\u{FE0F}').trim();
    if body.is_empty() || !is_transient_network_error(body) {
        return None;
    }
    Some(body.to_string())
}

/// Splits a trailing inline network warning line from `text`, returning
/// `Some((prefix_slice, cleaned_error))` if the last non-empty line is an inline warning.
pub fn split_trailing_inline_network_error(text: &str) -> Option<(&str, String)> {
    let trimmed_end = text.trim_end();
    if trimmed_end.is_empty() {
        return None;
    }
    let line_start = match trimmed_end.rfind('\n') {
        Some(idx) => idx + 1,
        None => 0,
    };
    let last_line = &trimmed_end[line_start..];
    let Some(error) = detect_inline_network_error(last_line) else {
        return None;
    };
    Some((&text[..line_start], error))
}

/// Parses Claude Code's `{"type":"system","subtype":"api_retry",...}` frame.
pub fn parse_claude_api_retry(frame: &Value) -> Option<ProviderRetryNotice> {
    if frame.get("type").and_then(Value::as_str) != Some("system")
        || frame.get("subtype").and_then(Value::as_str) != Some("api_retry")
    {
        return None;
    }
    let attempt = match frame
        .get("attempt")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
    {
        Some(v) if v > 0 => v,
        _ => 1,
    };
    let max_attempts = frame
        .get("max_retries")
        .or_else(|| frame.get("maxRetries"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0)
        .map(|v| v.max(attempt));
    let retry_delay_ms = frame
        .get("retry_delay_ms")
        .or_else(|| frame.get("retryDelayMs"))
        .and_then(Value::as_u64);
    let raw_message = frame
        .get("error")
        .and_then(|v| {
            v.as_str()
                .or_else(|| v.get("message").and_then(Value::as_str))
        })
        .or_else(|| frame.get("message").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let error_status = frame
        .get("error_status")
        .or_else(|| frame.get("errorStatus"))
        .and_then(Value::as_u64);
    let message = match (raw_message, error_status) {
        (Some(msg), Some(status)) => {
            let status_str = status.to_string();
            if msg.contains(&status_str) {
                msg.to_string()
            } else {
                format!("{msg} (HTTP {status})")
            }
        }
        (Some(msg), None) => msg.to_string(),
        (None, Some(status)) => format!("Claude API request failed (HTTP {status})"),
        (None, None) => "Claude API request failed".to_string(),
    };
    Some(ProviderRetryNotice {
        message,
        attempt,
        max_attempts,
        retry_delay_ms,
    })
}

/// Parses an ACP `_session/retrying` extension notification's `params` object.
pub fn parse_acp_retrying_notification(
    params: &Value,
    prev_attempt: u32,
) -> Option<ProviderRetryNotice> {
    if !params.is_object() {
        return None;
    }
    let attempt = match params
        .get("attempt")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
    {
        Some(v) if v > 0 => v,
        _ => prev_attempt.saturating_add(1).max(1),
    };
    let max_attempts = params
        .get("maxAttempts")
        .or_else(|| params.get("max_attempts"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0)
        .map(|v| v.max(attempt));
    let retry_delay_ms = params
        .get("retryDelayMs")
        .or_else(|| params.get("retry_delay_ms"))
        .and_then(Value::as_u64);
    let detail = params
        .get("detail")
        .or_else(|| params.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let message = match detail {
        Some(text) => text.to_string(),
        None => match params.get("category").and_then(Value::as_str) {
            Some("rate_limited") => "Provider rate limited".to_string(),
            Some("server_error") => "Provider server error".to_string(),
            Some("timed_out") => "Provider request timed out".to_string(),
            Some("connection") => "Provider connection interrupted".to_string(),
            _ => "Retrying provider request".to_string(),
        },
    };
    Some(ProviderRetryNotice {
        message,
        attempt,
        max_attempts,
        retry_delay_ms,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn retry_policy_caps_delay_and_respects_budget() {
        let policy = NetworkRetryPolicy {
            max_attempts: 4,
            initial_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(10),
            max_elapsed: Duration::from_secs(25),
        };
        assert_eq!(policy.next_delay(0, Duration::ZERO), None);
        assert_eq!(
            policy.next_delay(1, Duration::ZERO),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            policy.next_delay(2, Duration::from_secs(2)),
            Some(Duration::from_secs(4))
        );
        assert_eq!(
            policy.next_delay(3, Duration::from_secs(6)),
            Some(Duration::from_secs(8))
        );
        assert_eq!(
            policy.next_delay(4, Duration::from_secs(14)),
            Some(Duration::from_secs(10))
        );
        // Clamped to remaining budget when nearing max_elapsed.
        assert_eq!(
            policy.next_delay(4, Duration::from_secs(22)),
            Some(Duration::from_secs(3))
        );
        // Exhausted by attempt count or elapsed budget.
        assert_eq!(policy.next_delay(5, Duration::from_secs(1)), None);
        assert_eq!(policy.next_delay(1, Duration::from_secs(25)), None);
    }

    #[test]
    fn classifies_transient_network_errors_and_rejects_permanent_ones() {
        assert!(is_transient_network_error(
            "There was a network issue connecting to the server, please try again."
        ));
        assert!(is_transient_network_error("fetch failed: ECONNRESET"));
        assert!(is_transient_network_error("socket hang up"));
        assert!(is_transient_network_error(
            "getaddrinfo ENOTFOUND api.example.com"
        ));
        assert!(is_transient_network_error("Upstream error (HTTP 503)"));
        assert!(is_transient_network_error(
            "gRPC error code 14: unavailable"
        ));

        assert!(!is_transient_network_error(""));
        assert!(!is_transient_network_error("HTTP 401 Unauthorized"));
        assert!(!is_transient_network_error("Invalid API key"));
        assert!(!is_transient_network_error("You've hit your usage limit"));
        assert!(!is_transient_network_error(
            "failed to spawn ACP agent 'agy': ENOENT"
        ));
        assert!(!is_transient_network_error(
            "HTTP 413 request too large (timeout mentioned)"
        ));
        // Arbitrary numbers and longer code prefixes should not match 503 / 14.
        assert!(!is_transient_network_error("Request id 503001 failed"));
        assert!(!is_transient_network_error("Exit code 140"));
    }

    #[test]
    fn detects_and_splits_inline_network_warnings() {
        let standalone =
            "\n⚠ There was a network issue connecting to the server, please try again.\n";
        assert_eq!(
            detect_inline_network_error(standalone).as_deref(),
            Some("There was a network issue connecting to the server, please try again.")
        );

        let with_prefix = "Let me inspect that file.\n⚠ There was a network issue connecting to the server, please try again.\n";
        let split = split_trailing_inline_network_error(with_prefix);
        assert_eq!(
            split,
            Some((
                "Let me inspect that file.\n",
                "There was a network issue connecting to the server, please try again.".to_string()
            ))
        );

        assert_eq!(
            detect_inline_network_error("⚠ Beware of sharp edges!"),
            None
        );
        assert_eq!(
            detect_inline_network_error("There was a network issue connecting to the server."),
            None
        );
    }

    #[test]
    fn parses_claude_api_retry_and_acp_session_retrying() {
        let claude = json!({
            "type": "system",
            "subtype": "api_retry",
            "attempt": 2,
            "max_retries": 5,
            "retry_delay_ms": 1500,
            "error": "Connection error",
            "error_status": 529
        });
        assert_eq!(
            parse_claude_api_retry(&claude),
            Some(ProviderRetryNotice {
                message: "Connection error (HTTP 529)".to_string(),
                attempt: 2,
                max_attempts: Some(5),
                retry_delay_ms: Some(1500),
            })
        );
        assert_eq!(
            parse_claude_api_retry(&json!({"type": "system", "subtype": "init"})),
            None
        );

        let acp = json!({
            "sessionId": "s1",
            "category": "connection",
            "detail": "Upstream socket closed"
        });
        assert_eq!(
            parse_acp_retrying_notification(&acp, 1),
            Some(ProviderRetryNotice {
                message: "Upstream socket closed".to_string(),
                attempt: 2,
                max_attempts: None,
                retry_delay_ms: None,
            })
        );

        let acp_no_detail = json!({
            "sessionId": "s1",
            "category": "timed_out"
        });
        assert_eq!(
            parse_acp_retrying_notification(&acp_no_detail, 0),
            Some(ProviderRetryNotice {
                message: "Provider request timed out".to_string(),
                attempt: 1,
                max_attempts: None,
                retry_delay_ms: None,
            })
        );
    }
}
