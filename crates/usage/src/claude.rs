//! Reads usage from Claude Code transcripts (`~/.claude/projects/**/*.jsonl`): one record per
//! assistant message, plus one per advisor call in `usage.iterations`.

use kingscode_protocol::{UsageProviderKind, UsageTokenTotals};
use serde::Deserialize;
use serde_json::Value;

use crate::records::{Speed, UsageRecord, parse_timestamp_ms, token_count};

/// Only lines containing this can carry usage, so others skip JSON parsing.
pub(crate) const USAGE_MARKER: &[u8] = b"\"usage\"";

/// The fields read from a transcript line; message content is skipped without being built.
#[derive(Deserialize)]
struct ClaudeLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<Value>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    #[serde(rename = "costUSD")]
    cost_usd: Option<f64>,
    message: Option<ClaudeMessage>,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<serde_json::Map<String, Value>>,
}

fn totals_from(usage: &serde_json::Map<String, Value>) -> UsageTokenTotals {
    UsageTokenTotals {
        uncached_input_tokens: token_count(usage.get("input_tokens")),
        cached_input_tokens: token_count(usage.get("cache_read_input_tokens")),
        cache_creation_tokens: token_count(usage.get("cache_creation_input_tokens")),
        output_tokens: token_count(usage.get("output_tokens")),
        reasoning_tokens: 0,
    }
}

fn cache_creation_1h(usage: &serde_json::Map<String, Value>) -> u64 {
    token_count(
        usage
            .get("cache_creation")
            .and_then(|split| split.get("ephemeral_1h_input_tokens")),
    )
}

fn is_priceable_model(model: &str) -> bool {
    !model.is_empty() && model != "<synthetic>"
}

/// Records from one transcript line. Claude Code writes one line per content block of a
/// message, all with the same message and request IDs, so the `dedupe_key` lets callers count
/// each message once.
pub(crate) fn parse_line(line: &[u8]) -> Vec<UsageRecord> {
    let Ok(parsed) = serde_json::from_slice::<ClaudeLine>(line) else {
        return Vec::new();
    };
    if parsed.kind.as_deref() != Some("assistant") {
        return Vec::new();
    }
    let Some(message) = parsed.message else {
        return Vec::new();
    };
    let Some(usage) = message.usage else {
        return Vec::new();
    };
    let Some(timestamp_ms) = parse_timestamp_ms(parsed.timestamp.as_ref()) else {
        return Vec::new();
    };
    let model = match message.model {
        Some(model) => model,
        None => String::new(),
    };
    if !is_priceable_model(&model) {
        return Vec::new();
    }
    let dedupe_key = match (message.id.as_deref(), parsed.request_id.as_deref()) {
        (None, None) => None,
        (Some(message_id), None) => Some(format!("{message_id}:")),
        (None, Some(request_id)) => Some(format!(":{request_id}")),
        (Some(message_id), Some(request_id)) => Some(format!("{message_id}:{request_id}")),
    };
    let speed = if usage.get("speed").and_then(Value::as_str) == Some("fast") {
        Speed::Fast
    } else {
        Speed::Standard
    };
    let session_id = match parsed.session_id {
        Some(session_id) => session_id,
        None => String::new(),
    };
    let mut records = vec![UsageRecord {
        provider: UsageProviderKind::Claude,
        timestamp_ms,
        model,
        session_id: session_id.clone(),
        totals: totals_from(&usage),
        cache_creation_1h_tokens: cache_creation_1h(&usage),
        reported_cost_usd: parsed.cost_usd.filter(|cost| cost.is_finite()),
        speed,
        dedupe_key: dedupe_key.clone(),
    }];
    if let Some(iterations) = usage.get("iterations").and_then(Value::as_array) {
        for (index, iteration) in iterations.iter().enumerate() {
            let Some(advisor) = iteration.as_object() else {
                continue;
            };
            if advisor.get("type").and_then(Value::as_str) != Some("advisor_message") {
                continue;
            }
            let advisor_model = match advisor.get("model").and_then(Value::as_str) {
                Some(model) if is_priceable_model(model) => model.to_string(),
                _ => continue,
            };
            records.push(UsageRecord {
                provider: UsageProviderKind::Claude,
                timestamp_ms,
                model: advisor_model,
                session_id: session_id.clone(),
                totals: totals_from(advisor),
                cache_creation_1h_tokens: cache_creation_1h(advisor),
                reported_cost_usd: None,
                speed,
                dedupe_key: dedupe_key
                    .as_ref()
                    .map(|key| format!("{key}:advisor:{index}")),
            });
        }
    }
    records
}

#[cfg(test)]
mod tests {
    use super::parse_line;

    #[test]
    fn reads_assistant_usage_and_advisors() {
        let line = br#"{"type":"assistant","timestamp":"2026-11-01T10:00:00.000Z","requestId":"req_1","sessionId":"s1","message":{"id":"msg_1","model":"claude-opus-4-5","content":[{"type":"text","text":"hi"}],"usage":{"input_tokens":3,"cache_read_input_tokens":100,"cache_creation_input_tokens":20,"cache_creation":{"ephemeral_1h_input_tokens":5},"output_tokens":7,"iterations":[{"type":"advisor_message","model":"claude-haiku-4-5","input_tokens":1,"output_tokens":2}]}}}"#;
        let records = parse_line(line);
        assert_eq!(records.len(), 2);
        let Some(first) = records.first() else {
            panic!("expected a record");
        };
        assert_eq!(first.totals.cached_input_tokens, 100);
        assert_eq!(first.cache_creation_1h_tokens, 5);
        assert_eq!(first.dedupe_key.as_deref(), Some("msg_1:req_1"));
        assert_eq!(first.timestamp_ms, 1_793_527_200_000);
        let Some(advisor) = records.get(1) else {
            panic!("expected an advisor record");
        };
        assert_eq!(advisor.model, "claude-haiku-4-5");
        assert_eq!(advisor.dedupe_key.as_deref(), Some("msg_1:req_1:advisor:0"));
    }

    #[test]
    fn skips_user_lines_and_synthetic_models() {
        assert!(parse_line(br#"{"type":"user","message":{"usage":{}}}"#).is_empty());
        assert!(
            parse_line(br#"{"type":"assistant","timestamp":"2026-11-01T10:00:00Z","message":{"model":"<synthetic>","usage":{"input_tokens":1}}}"#)
                .is_empty()
        );
    }
}
