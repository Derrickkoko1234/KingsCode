//! Reads usage from Antigravity CLI (`agy`) transcripts
//! (`~/.gemini/antigravity-cli/brain/<conversation-id>/.system_generated/logs/transcript.jsonl`).

use std::path::Path;

use kingscode_protocol::{UsageProviderKind, UsageTokenTotals};
use serde::Deserialize;
use serde_json::Value;

use crate::records::{Speed, UsageRecord, parse_timestamp_ms, token_count};

/// Only lines containing this can carry model token usage, so others skip JSON parsing.
pub(crate) const USAGE_MARKER: &[u8] = b"\"input_tokens\"";

/// Reasoning effort suffixes appended by Antigravity CLI to model identifiers.
const EFFORT_SUFFIXES: [&str; 5] = ["-xhigh", "-high", "-medium", "-low", "-max"];

#[derive(Deserialize)]
struct AntigravityLine {
    step_index: Option<u64>,
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
    created_at: Option<Value>,
    model: Option<String>,
    input_tokens: Option<Value>,
    output_tokens: Option<Value>,
    cache_read_tokens: Option<Value>,
    cache_creation_tokens: Option<Value>,
    reasoning_tokens: Option<Value>,
}

/// Strips Antigravity's effort suffix (`-high`, `-medium`, etc.) so `pricing.rs` can resolve
/// published model rates.
fn normalize_model_id(raw_model: &str) -> String {
    let trimmed = raw_model.trim();
    let without_prefix = match trimmed.strip_prefix("models/") {
        Some(rest) => rest,
        None => trimmed,
    };
    for suffix in EFFORT_SUFFIXES {
        if let Some(base) = without_prefix.strip_suffix(suffix)
            && !base.is_empty()
        {
            return base.to_string();
        }
    }
    without_prefix.to_string()
}

/// Extracts `<conversation-id>` from `.../<conversation-id>/.system_generated/logs/transcript.jsonl`.
pub(crate) fn session_id_from_path(path: &Path) -> String {
    let Some(logs_dir) = path.parent() else {
        return String::new();
    };
    let Some(system_dir) = logs_dir.parent() else {
        return String::new();
    };
    let Some(conversation_dir) = system_dir.parent() else {
        return String::new();
    };
    match conversation_dir.file_name().and_then(|name| name.to_str()) {
        Some(name) => name.to_string(),
        None => String::new(),
    }
}

/// Parses one line of an Antigravity `transcript.jsonl` file.
pub(crate) fn parse_line(line: &[u8], session_id: &str) -> Vec<UsageRecord> {
    let Ok(parsed) = serde_json::from_slice::<AntigravityLine>(line) else {
        return Vec::new();
    };
    if parsed.kind.as_deref() != Some("PLANNER_RESPONSE") {
        return Vec::new();
    }
    if let Some(status) = parsed.status.as_deref()
        && status != "DONE"
    {
        return Vec::new();
    }
    let Some(timestamp_ms) = parse_timestamp_ms(parsed.created_at.as_ref()) else {
        return Vec::new();
    };
    let model = match parsed.model.as_deref() {
        Some(raw) => normalize_model_id(raw),
        None => String::new(),
    };
    if model.is_empty() {
        return Vec::new();
    }

    let uncached_input_tokens = token_count(parsed.input_tokens.as_ref());
    let cached_input_tokens = token_count(parsed.cache_read_tokens.as_ref());
    let cache_creation_tokens = token_count(parsed.cache_creation_tokens.as_ref());
    let output_tokens = token_count(parsed.output_tokens.as_ref());
    let reasoning_tokens = token_count(parsed.reasoning_tokens.as_ref());
    if uncached_input_tokens == 0
        && cached_input_tokens == 0
        && cache_creation_tokens == 0
        && output_tokens == 0
    {
        return Vec::new();
    }

    let dedupe_key = match (session_id.is_empty(), parsed.step_index) {
        (false, Some(step_index)) => Some(format!("antigravity:{session_id}:{step_index}")),
        _ => None,
    };

    vec![UsageRecord {
        provider: UsageProviderKind::Antigravity,
        timestamp_ms,
        model,
        session_id: session_id.to_string(),
        totals: UsageTokenTotals {
            uncached_input_tokens,
            cached_input_tokens,
            cache_creation_tokens,
            output_tokens,
            reasoning_tokens,
        },
        cache_creation_1h_tokens: 0,
        reported_cost_usd: None,
        speed: Speed::Standard,
        dedupe_key,
    }]
}

#[cfg(test)]
mod tests {
    use super::{parse_line, session_id_from_path};
    use kingscode_protocol::UsageProviderKind;
    use std::path::Path;

    #[test]
    fn parses_planner_response_and_normalizes_effort_suffix() {
        let line = br#"{"step_index":3,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-28T14:57:49Z","model":"claude-opus-4-5-high","input_tokens":11246,"output_tokens":38,"cache_read_tokens":500}"#;
        let records = parse_line(line, "conv-123");
        assert_eq!(records.len(), 1);
        let Some(record) = records.first() else {
            panic!("expected a record");
        };
        assert_eq!(record.provider, UsageProviderKind::Antigravity);
        assert_eq!(record.model, "claude-opus-4-5");
        assert_eq!(record.session_id, "conv-123");
        assert_eq!(record.totals.uncached_input_tokens, 11246);
        assert_eq!(record.totals.cached_input_tokens, 500);
        assert_eq!(record.totals.output_tokens, 38);
        assert_eq!(record.dedupe_key.as_deref(), Some("antigravity:conv-123:3"));
    }

    #[test]
    fn skips_non_planner_steps_and_running_lines() {
        let checkpoint = br#"{"step_index":5,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE","created_at":"2026-11-28T14:57:49Z","input_tokens":100,"output_tokens":20,"cache_read_tokens":0}"#;
        assert!(parse_line(checkpoint, "conv-1").is_empty());

        let running = br#"{"step_index":6,"source":"MODEL","type":"PLANNER_RESPONSE","status":"RUNNING","created_at":"2026-11-28T14:57:49Z","model":"gemini-4-hydrogen-high","input_tokens":100,"output_tokens":0}"#;
        assert!(parse_line(running, "conv-1").is_empty());
    }

    #[test]
    fn extracts_conversation_id_from_transcript_path() {
        let path = Path::new(
            "/home/user/.gemini/antigravity-cli/brain/0510d7db-1ce9/.system_generated/logs/transcript.jsonl",
        );
        assert_eq!(session_id_from_path(path), "0510d7db-1ce9");
    }
}
