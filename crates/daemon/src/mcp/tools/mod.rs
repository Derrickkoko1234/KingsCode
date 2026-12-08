//! The tools KingsCode offers every agent session.
//!
//! To add a tool: write its `specs()` entry and `call` function in a module here (or a new one),
//! then list the specs in [`list`] and the name in [`call`]. Every tool acts only for the
//! calling session's thread ([`ToolContext::session`]); inputs are validated and size-limited
//! before anything happens.
//!
//! [`list`] is async because some tools are offered only to some chats: the bot tools appear
//! only when the calling thread is a bot's chat.

mod background_tasks;
mod bots;
mod delegation;
mod html_render;
mod html_render_bootstrap;
mod model_choice;
pub(super) mod peers;
mod preview;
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

/// Base64-encoded image returned alongside JSON tool metadata (e.g. `preview_snapshot`).
pub struct ToolImage {
    pub mime_type: &'static str,
    pub data: String,
}

/// A tool's outcome. `Err` is a failure the agent should read and adapt to (bad input, missing
/// thread, ...), reported as an MCP tool error rather than a protocol error.
pub enum ToolResult {
    Ok(Value),
    OkWithImages {
        value: Value,
        images: Vec<ToolImage>,
    },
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

/// Every tool the calling session may use, for `tools/list`.
pub async fn list(ctx: &ToolContext) -> Vec<Value> {
    let mut specs: Vec<ToolSpec> = [
        secrets::specs(),
        user::specs(),
        html_render::specs(),
        preview::specs(),
        threads::specs(),
        delegation::specs(),
        background_tasks::specs(),
    ]
    .into_iter()
    .flatten()
    .collect();
    // Bot-only tools stay off the list for ordinary chats, so their agents never try them. A
    // thread that cannot be read is treated as an ordinary one.
    let (is_bot_chat, peer_writes) = match ctx.state.store.get_thread(&ctx.session.thread_id).await
    {
        Ok(thread) => (
            thread.bot_id.is_some(),
            thread.interaction_mode != kingscode_protocol::InteractionMode::Plan,
        ),
        Err(_) => (false, false),
    };
    specs.extend(peers::outbound_specs(peer_writes));
    if is_bot_chat {
        specs.extend(bots::specs());
    }
    specs.into_iter().map(|spec| spec.to_json()).collect()
}

/// Runs the named tool; `None` when there is no such tool.
pub async fn call(ctx: &ToolContext, name: &str, args: Value) -> Option<ToolResult> {
    Some(match name {
        "request_secret" => secrets::request_secret(ctx, &args).await,
        "send_to_user" => user::send_to_user(&args),
        "html_render" => html_render::html_render(ctx, &args).await,
        "preview_status" => preview::preview_status(ctx, &args).await,
        "preview_open" => preview::preview_open(ctx, &args).await,
        "preview_navigate" => preview::preview_navigate(ctx, &args).await,
        "preview_snapshot" => preview::preview_snapshot(ctx, &args).await,
        "preview_act" => preview::preview_act(ctx, &args).await,
        "preview_evaluate" => preview::preview_evaluate(ctx, &args).await,
        "preview_wait_for" => preview::preview_wait_for(ctx, &args).await,
        "preview_resize" => preview::preview_resize(ctx, &args).await,
        "preview_set_appearance" => preview::preview_set_appearance(ctx, &args).await,
        "preview_dialog" => preview::preview_dialog(ctx, &args).await,
        "t3_preview_close" => preview::preview_close(ctx, &args).await,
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
        "bot_notify" => bots::bot_notify(ctx, &args).await,
        "bot_remember" => bots::bot_remember(ctx, &args).await,
        "bot_forget" => bots::bot_forget(ctx, &args).await,
        "bot_item_add" => bots::bot_item_add(ctx, &args).await,
        "bot_item_update" => bots::bot_item_update(ctx, &args).await,
        "bot_item_list" => bots::bot_item_list(ctx, &args).await,
        "bot_schedule_create" => bots::bot_schedule_create(ctx, &args).await,
        "bot_remind" => bots::bot_remind(ctx, &args).await,
        "bot_schedule_list" => bots::bot_schedule_list(ctx, &args).await,
        "bot_schedule_delete" => bots::bot_schedule_delete(ctx, &args).await,
        "bot_list" => bots::bot_list(ctx, &args).await,
        "bot_chats" => bots::bot_chats(ctx, &args).await,
        _ => return peers::outbound_call(ctx, name, &args).await,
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
