//! Tools only bot chats get: notify the user, remember a durable note, and forget one.
//!
//! Each resolves the calling thread's bot and refuses in any other chat, so an ordinary agent
//! session can neither post a notification as a bot nor edit a bot's memory.

use std::path::Path;

use kingscode_core::NewNotification;
use kingscode_protocol::{Bot, NotificationAction, NotificationLevel, NotificationSourceKind};
use serde_json::{Value, json};

use super::{ToolContext, ToolResult, ToolSpec, optional_text, required_text};
use crate::bot_home;

const MAX_TITLE_CHARS: usize = 200;
const MAX_BODY_CHARS: usize = 4_000;
const MAX_URL_CHARS: usize = 2_000;
const MAX_NOTE_CHARS: usize = 1_000;

const ONLY_IN_BOT_CHAT: &str = "This tool only works in a bot's chat.";

/// The bot whose chat the calling session belongs to. A thread that is not a bot chat gets a
/// refusal the agent can read.
async fn calling_bot(ctx: &ToolContext) -> Result<Bot, String> {
    let bot_id = match ctx.state.store.get_thread(&ctx.session.thread_id).await {
        Ok(thread) => match thread.bot_id {
            Some(bot_id) => bot_id,
            None => return Err(ONLY_IN_BOT_CHAT.to_string()),
        },
        // A session outlives its thread only briefly; treat it like a non-bot chat.
        Err(_) => return Err(ONLY_IN_BOT_CHAT.to_string()),
    };
    match ctx
        .state
        .store
        .get_bot(&bot_id, &bot_home::bots_root(ctx.state.store.data_dir()))
        .await
    {
        Ok(bot) => Ok(bot),
        Err(err) => Err(format!("Could not read this chat's bot: {err}")),
    }
}

/// Whether a notification may open `url`: only `http` and `https`, so a click never runs a
/// script or opens a local file.
fn is_http_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "bot_notify",
            description: "Notify the user about this bot's work. Use it when a run finishes, when you need the user, or when you could not finish. The notification opens this chat, and the url when given.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "One short line telling the user what happened (up to 200 characters).",
                        "maxLength": MAX_TITLE_CHARS,
                    },
                    "body": {
                        "type": "string",
                        "description": "Optional details (up to 4000 characters).",
                        "maxLength": MAX_BODY_CHARS,
                    },
                    "url": {
                        "type": "string",
                        "description": "Optional http(s) link to open with the notification (up to 2000 characters).",
                        "maxLength": MAX_URL_CHARS,
                    },
                },
                "required": ["title"],
            }),
        },
        ToolSpec {
            name: "bot_remember",
            description: "Add one durable note to this bot's MEMORY.md, so you recall it in every chat. Keep it to one short line.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "note": {
                        "type": "string",
                        "description": "One single-line note (up to 1000 characters).",
                        "maxLength": MAX_NOTE_CHARS,
                    },
                },
                "required": ["note"],
            }),
        },
        ToolSpec {
            name: "bot_forget",
            description: "Remove every note in this bot's MEMORY.md that contains the given text.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "text": {
                        "type": "string",
                        "description": "Text a remembered note must contain to be removed (up to 1000 characters).",
                        "maxLength": MAX_NOTE_CHARS,
                    },
                },
                "required": ["text"],
            }),
        },
    ]
}

pub(super) async fn bot_notify(ctx: &ToolContext, args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let title = match required_text(args, "title", MAX_TITLE_CHARS) {
        Ok(title) => title,
        Err(message) => return ToolResult::Err(message),
    };
    let body = match optional_text(args, "body", MAX_BODY_CHARS) {
        Ok(body) => body,
        Err(message) => return ToolResult::Err(message),
    };
    let url = match optional_text(args, "url", MAX_URL_CHARS) {
        Ok(Some(url)) if is_http_url(&url) => Some(url),
        Ok(Some(_)) => {
            return ToolResult::Err("`url` must start with https:// or http://".to_string());
        }
        Ok(None) => None,
        Err(message) => return ToolResult::Err(message),
    };
    let mut actions = vec![NotificationAction::OpenThread {
        thread_id: ctx.session.thread_id.clone(),
    }];
    if let Some(url) = url {
        actions.push(NotificationAction::OpenUrl { url });
    }
    // The bot's notification policy chooses whether the inbox raises a desktop alert; it never
    // stops the bot from telling the user something itself.
    let input = NewNotification {
        source_kind: NotificationSourceKind::Bot,
        source_id: Some(bot.id),
        level: NotificationLevel::Info,
        title,
        body,
        actions,
    };
    match crate::notifications::notify(&ctx.state, input).await {
        Ok(notification) => ToolResult::Ok(json!({ "notificationId": notification.id })),
        Err(err) => ToolResult::Err(format!("Could not send the notification: {err}")),
    }
}

pub(super) async fn bot_remember(ctx: &ToolContext, args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let note = match required_text(args, "note", MAX_NOTE_CHARS) {
        Ok(note) => note,
        Err(message) => return ToolResult::Err(message),
    };
    match bot_home::remember(Path::new(&bot.home_path), &note).await {
        Ok(()) => ToolResult::Ok(json!({ "remembered": note })),
        Err(err) => ToolResult::Err(format!("Could not remember the note: {err}")),
    }
}

pub(super) async fn bot_forget(ctx: &ToolContext, args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let text = match required_text(args, "text", MAX_NOTE_CHARS) {
        Ok(text) => text,
        Err(message) => return ToolResult::Err(message),
    };
    match bot_home::forget(Path::new(&bot.home_path), &text).await {
        Ok(removed) => ToolResult::Ok(json!({ "removed": removed })),
        Err(err) => ToolResult::Err(format!("Could not forget the note: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_and_https_urls_are_allowed() {
        assert!(is_http_url("https://example.com/pr/1"));
        assert!(is_http_url("http://localhost:3000"));
        assert!(!is_http_url("file:///etc/passwd"));
        assert!(!is_http_url("javascript:alert(1)"));
        assert!(!is_http_url("example.com"));
    }
}
