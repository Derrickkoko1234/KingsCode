//! The tools KingsCode offers every agent session.
//!
//! To add a tool: write its `specs()` entry and `call` function in a module here (or a new one),
//! then list the specs in [`list`] and the name in [`call`]. Every tool acts only for the
//! calling session's thread ([`ToolContext::session`]); inputs are validated and size-limited
//! before anything happens.

mod background_tasks;
mod delegation;
mod secrets;
mod threads;
mod user;

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::watch;

use super::sessions::McpSessionInfo;
use crate::DaemonState;

pub(super) use background_tasks::BackgroundTaskRegistry;
pub(super) use secrets::{AnswerError, SecretAnswer, SecretRequests};

/// Who is calling and what they may do.
pub struct ToolContext {
    pub state: Arc<DaemonState>,
    pub session: Arc<McpSessionInfo>,
    /// Flips to `true` when the session ends, so calls waiting on the user stop.
    pub ended: watch::Receiver<bool>,
}

/// A tool's outcome. `Err` is a failure the agent should read and adapt to (bad input, missing
/// thread, ...), reported as an MCP tool error rather than a protocol error.
pub enum ToolResult {
    Ok(Value),
    Err(String),
}

/// One tool's catalogue entry.
pub(super) struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

impl ToolSpec {
    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema,
        })
    }
}

/// Every tool, for `tools/list`.
pub fn list() -> Vec<Value> {
    [
        secrets::specs(),
        user::specs(),
        threads::specs(),
        delegation::specs(),
        background_tasks::specs(),
    ]
    .into_iter()
    .flatten()
    .map(|spec| spec.to_json())
    .collect()
}

/// Runs the named tool; `None` when there is no such tool.
pub async fn call(ctx: &ToolContext, name: &str, args: Value) -> Option<ToolResult> {
    Some(match name {
        "request_secret" => secrets::request_secret(ctx, &args).await,
        "send_to_user" => user::send_to_user(&args),
        "thread_list" => threads::thread_list(ctx, &args).await,
        "thread_read" => threads::thread_read(ctx, &args).await,
        "thread_launch" => threads::thread_launch(ctx, &args).await,
        "thread_send" => threads::thread_send(ctx, &args).await,
        "thread_interrupt" => threads::thread_interrupt(ctx, &args).await,
        "orchestrator_capabilities" => delegation::orchestrator_capabilities(ctx).await,
        "delegate_task" => delegation::delegate_task(ctx, &args).await,
        "task_status" => delegation::task_status(ctx, &args).await,
        "task_cancel" => delegation::task_cancel(ctx, &args).await,
        "report_background_task" => background_tasks::report_background_task(ctx, &args).await,
        _ => return None,
    })
}

/// A required string argument, trimmed, non-empty and at most `max_chars` characters.
pub(super) fn required_text(args: &Value, key: &str, max_chars: usize) -> Result<String, String> {
    match optional_text(args, key, max_chars) {
        Ok(Some(text)) => Ok(text),
        Ok(None) => Err(format!("`{key}` is required")),
        Err(message) => Err(message),
    }
}

/// An optional string argument; empty counts as absent.
pub(super) fn optional_text(
    args: &Value,
    key: &str,
    max_chars: usize,
) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > max_chars {
                Err(format!("`{key}` is longer than {max_chars} characters"))
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}
