//! Appends one line per SubQ API request to the usage ledger the Usage page scans:
//! `<data dir>/subq-usage/<session id>.jsonl`. Only token counts, the model, the time and the
//! reported cost are written; prompts, replies and tool output never are.

use std::path::PathBuf;

use serde_json::json;
use tokio::io::AsyncWriteExt;
use tracing::warn;

use super::api;
use crate::acp::now_epoch_ms;

/// Appends one request's usage. Failures are logged and never fail the turn.
pub(super) async fn append(
    usage_dir: &PathBuf,
    session_id: &str,
    model: &str,
    request_id: &str,
    usage: api::Usage,
) {
    let safe: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if safe.is_empty() {
        return;
    }
    let line = json!({
        "timestamp": now_epoch_ms(),
        "model": model,
        "request_id": request_id,
        "prompt_tokens": usage.prompt_tokens,
        "completion_tokens": usage.completion_tokens,
        "cached_tokens": usage.cached_tokens,
        "cost_usd": usage.cost_usd(),
    });
    let mut encoded = match serde_json::to_vec(&line) {
        Ok(bytes) => bytes,
        Err(err) => {
            warn!(%err, "failed to encode SubQ usage");
            return;
        }
    };
    encoded.push(b'\n');
    if let Err(err) = tokio::fs::create_dir_all(usage_dir).await {
        warn!(path = %usage_dir.display(), %err, "failed to create the SubQ usage folder");
        return;
    }
    let path = usage_dir.join(format!("{safe}.jsonl"));
    match tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .await
    {
        Ok(mut file) => {
            if let Err(err) = file.write_all(&encoded).await {
                warn!(path = %path.display(), %err, "failed to write SubQ usage");
            }
        }
        Err(err) => warn!(path = %path.display(), %err, "failed to open the SubQ usage ledger"),
    }
}
