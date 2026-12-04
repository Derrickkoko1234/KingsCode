//! Reads usage from SubQ's ledger (`<data dir>/subq-usage/usage.jsonl`). SubQ is not a CLI, so
//! the SubQ session actor in the daemon writes one JSON line per API request: token counts,
//! model, time and the cost SubQ reported. Prompts and replies are never written here.

use std::path::Path;

use kingscode_protocol::{UsageProviderKind, UsageTokenTotals};
use serde::Deserialize;
use serde_json::Value;

use crate::records::{Speed, UsageRecord, parse_timestamp_ms, token_count};

/// Only lines containing this can carry model token usage, so others skip JSON parsing.
pub(crate) const USAGE_MARKER: &[u8] = b"\"prompt_tokens\"";

#[derive(Deserialize)]
struct SubqLine {
    timestamp: Option<Value>,
    model: Option<String>,
    request_id: Option<String>,
    prompt_tokens: Option<Value>,
    completion_tokens: Option<Value>,
    cached_tokens: Option<Value>,
    cost_usd: Option<Value>,
}

/// Parses one line of the SubQ usage ledger; `session_id` comes from the ledger file's name.
pub(crate) fn parse_line(line: &[u8], session_id: &str) -> Vec<UsageRecord> {
    let Ok(parsed) = serde_json::from_slice::<SubqLine>(line) else {
        return Vec::new();
    };
    let Some(timestamp_ms) = parse_timestamp_ms(parsed.timestamp.as_ref()) else {
        return Vec::new();
    };
    let model = match parsed.model {
        Some(model) => model.trim().to_string(),
        None => String::new(),
    };
    if model.is_empty() {
        return Vec::new();
    }
    let prompt_tokens = token_count(parsed.prompt_tokens.as_ref());
    let output_tokens = token_count(parsed.completion_tokens.as_ref());
    // SubQ reports cached input inside the prompt count, like OpenAI.
    let cached_input_tokens = token_count(parsed.cached_tokens.as_ref()).min(prompt_tokens);
    let uncached_input_tokens = prompt_tokens - cached_input_tokens;
    if uncached_input_tokens == 0 && cached_input_tokens == 0 && output_tokens == 0 {
        return Vec::new();
    }
    let reported_cost_usd = parsed
        .cost_usd
        .as_ref()
        .and_then(Value::as_f64)
        .filter(|cost| cost.is_finite() && *cost >= 0.0);
    let session_id = session_id.to_string();
    let dedupe_key = match (session_id.is_empty(), parsed.request_id) {
        (false, Some(request_id)) if !request_id.is_empty() => {
            Some(format!("subq:{session_id}:{request_id}"))
        }
        _ => None,
    };

    vec![UsageRecord {
        provider: UsageProviderKind::Subq,
        timestamp_ms,
        model,
        session_id,
        totals: UsageTokenTotals {
            uncached_input_tokens,
            cached_input_tokens,
            cache_creation_tokens: 0,
            output_tokens,
            reasoning_tokens: 0,
        },
        cache_creation_1h_tokens: 0,
        reported_cost_usd,
        speed: Speed::Standard,
        dedupe_key,
    }]
}

/// Extracts `<session id>` from `.../<session id>.jsonl`.
pub(crate) fn session_id_from_path(path: &Path) -> String {
    match path.file_stem().and_then(|name| name.to_str()) {
        Some(name) => name.to_string(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_line, session_id_from_path};
    use kingscode_protocol::UsageProviderKind;
    use std::path::Path;

    #[test]
    fn parses_a_ledger_line_with_cached_input_and_reported_cost() {
        let line = br#"{"timestamp":"2026-11-28T14:57:49Z","model":"subq-savant-latest","request_id":"r1","prompt_tokens":1200,"completion_tokens":80,"cached_tokens":200,"cost_usd":0.00016}"#;
        let records = parse_line(line, "subq-1");
        assert_eq!(records.len(), 1);
        let Some(record) = records.first() else {
            panic!("expected a record");
        };
        assert_eq!(record.provider, UsageProviderKind::Subq);
        assert_eq!(record.model, "subq-savant-latest");
        assert_eq!(record.session_id, "subq-1");
        assert_eq!(record.totals.uncached_input_tokens, 1000);
        assert_eq!(record.totals.cached_input_tokens, 200);
        assert_eq!(record.totals.output_tokens, 80);
        assert_eq!(record.reported_cost_usd, Some(0.00016));
        assert_eq!(record.dedupe_key.as_deref(), Some("subq:subq-1:r1"));
    }

    #[test]
    fn skips_lines_without_a_time_model_or_tokens() {
        assert!(
            parse_line(br#"{"model":"subq-savant-latest","prompt_tokens":10}"#, "s").is_empty()
        );
        assert!(
            parse_line(br#"{"timestamp":1795867200000,"prompt_tokens":10}"#, "s").is_empty(),
            "no model"
        );
        assert!(
            parse_line(
                br#"{"timestamp":1795867200000,"model":"subq-savant-latest"}"#,
                "s"
            )
            .is_empty(),
            "no tokens"
        );
    }

    #[test]
    fn extracts_the_session_id_from_the_ledger_path() {
        let path = Path::new("/home/user/.kingscode/subq-usage/subq-abc.jsonl");
        assert_eq!(session_id_from_path(path), "subq-abc");
    }
}
