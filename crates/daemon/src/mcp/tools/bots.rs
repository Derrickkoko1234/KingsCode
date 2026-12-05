//! Tools only bot chats get: notify the user, remember a durable note, forget one, and keep the
//! bot's work items current.
//!
//! Each resolves the calling thread's bot and refuses in any other chat, so an ordinary agent
//! session can neither post a notification as a bot, edit a bot's memory, nor change its items.

use std::path::Path;

use kingscode_core::{BotItemPatch, NewBotItem, NewNotification};
use kingscode_protocol::{
    Bot, BotItem, BotItemLink, BotItemQuestion, BotItemStatus, NotificationAction,
    NotificationLevel, NotificationSourceKind,
};
use serde_json::{Value, json};

use super::{ToolContext, ToolResult, ToolSpec, optional_text, required_text};
use crate::automation_hub::HubEvent;
use crate::bot_home;

const MAX_TITLE_CHARS: usize = 200;
const MAX_BODY_CHARS: usize = 4_000;
const MAX_URL_CHARS: usize = 2_000;
const MAX_NOTE_CHARS: usize = 1_000;
const MAX_ITEM_TITLE_CHARS: usize = 200;
const MAX_DONE_MEANS_CHARS: usize = 1_000;
const MAX_QUESTION_CHARS: usize = 1_000;
const MAX_OPTION_CHARS: usize = 100;
const MAX_QUESTION_OPTIONS: usize = 6;
const MAX_COMMENT_CHARS: usize = 4_000;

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
        ToolSpec {
            name: "bot_item_add",
            description: "Add one item to your work tracker: a commitment you made or a question for the owner. A question makes the item wait on the owner. Returns the item's number.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "One short line naming the item (up to 200 characters).",
                        "maxLength": MAX_ITEM_TITLE_CHARS,
                    },
                    "done_means": {
                        "type": "string",
                        "description": "How the owner can tell the item is finished (up to 1000 characters).",
                        "maxLength": MAX_DONE_MEANS_CHARS,
                    },
                    "status": {
                        "type": "string",
                        "enum": ["planned", "working", "waiting"],
                        "description": "Where the item starts; defaults to planned.",
                    },
                    "question": {
                        "type": "object",
                        "description": "A decision you need from the owner.",
                        "properties": {
                            "ask": {
                                "type": "string",
                                "description": "The question (up to 1000 characters).",
                                "maxLength": MAX_QUESTION_CHARS,
                            },
                            "options": {
                                "type": "array",
                                "description": "Short choices for the owner, at most 6.",
                                "items": {
                                    "type": "string",
                                    "maxLength": MAX_OPTION_CHARS,
                                },
                                "maxItems": MAX_QUESTION_OPTIONS,
                            },
                            "recommended": {
                                "type": "string",
                                "description": "The option you suggest, when you have a preference.",
                                "maxLength": MAX_OPTION_CHARS,
                            },
                        },
                        "required": ["ask"],
                    },
                },
                "required": ["title"],
            }),
        },
        ToolSpec {
            name: "bot_item_update",
            description: "Change one of your work items by number: its title, done means, status, question, or a comment in its history.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "number": {
                        "type": "integer",
                        "description": "The item's number, as bot_item_add returned it.",
                    },
                    "title": {
                        "type": "string",
                        "description": "A new name for the item (up to 200 characters).",
                        "maxLength": MAX_ITEM_TITLE_CHARS,
                    },
                    "done_means": {
                        "type": "string",
                        "description": "How the owner can tell the item is finished (up to 1000 characters).",
                        "maxLength": MAX_DONE_MEANS_CHARS,
                    },
                    "status": {
                        "type": "string",
                        "enum": ["planned", "working", "waiting", "needs_you", "done", "canceled"],
                        "description": "The item's new status.",
                    },
                    "question": {
                        "type": "object",
                        "description": "A decision you need from the owner; it makes the item needs_you.",
                        "properties": {
                            "ask": {
                                "type": "string",
                                "description": "The question (up to 1000 characters).",
                                "maxLength": MAX_QUESTION_CHARS,
                            },
                            "options": {
                                "type": "array",
                                "description": "Short choices for the owner, at most 6.",
                                "items": {
                                    "type": "string",
                                    "maxLength": MAX_OPTION_CHARS,
                                },
                                "maxItems": MAX_QUESTION_OPTIONS,
                            },
                            "recommended": {
                                "type": "string",
                                "description": "The option you suggest, when you have a preference.",
                                "maxLength": MAX_OPTION_CHARS,
                            },
                        },
                        "required": ["ask"],
                    },
                    "comment": {
                        "type": "string",
                        "description": "A note for the item's history (up to 4000 characters).",
                        "maxLength": MAX_COMMENT_CHARS,
                    },
                },
                "required": ["number"],
            }),
        },
        ToolSpec {
            name: "bot_item_list",
            description: "List your work items: open ones first, then closed ones when asked for.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "include_closed": {
                        "type": "boolean",
                        "description": "Also list done and canceled items.",
                    },
                },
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

/// The wire word for an item status, as the web app and protocol spell it.
fn status_word(status: BotItemStatus) -> &'static str {
    match status {
        BotItemStatus::Planned => "planned",
        BotItemStatus::Working => "working",
        BotItemStatus::Waiting => "waiting",
        BotItemStatus::NeedsYou => "needs_you",
        BotItemStatus::Done => "done",
        BotItemStatus::Canceled => "canceled",
    }
}

/// Reads one of the item status words an agent may write.
fn parse_status(text: &str) -> Result<BotItemStatus, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "planned" => Ok(BotItemStatus::Planned),
        "working" => Ok(BotItemStatus::Working),
        "waiting" => Ok(BotItemStatus::Waiting),
        "needs_you" => Ok(BotItemStatus::NeedsYou),
        "done" => Ok(BotItemStatus::Done),
        "canceled" | "cancelled" => Ok(BotItemStatus::Canceled),
        _ => Err(format!(
            "unknown status `{text}`: use planned, working, waiting, needs_you, done or canceled"
        )),
    }
}

/// A required whole-number argument; an item's `number` is the only one today.
fn required_number(args: &Value, key: &str) -> Result<i64, String> {
    match args.get(key) {
        None | Some(Value::Null) => Err(format!("`{key}` is required")),
        Some(Value::Number(number)) => match number.as_i64() {
            Some(value) => Ok(value),
            None => Err(format!("`{key}` must be a whole number")),
        },
        Some(_) => Err(format!("`{key}` must be a whole number")),
    }
}

/// The `question` object, when the caller gives one.
fn parse_question(args: &Value) -> Result<Option<BotItemQuestion>, String> {
    let question = match args.get("question") {
        None | Some(Value::Null) => return Ok(None),
        Some(value @ Value::Object(_)) => value,
        Some(_) => return Err("`question` must be an object".to_string()),
    };
    let ask = match required_text(question, "ask", MAX_QUESTION_CHARS) {
        Ok(ask) => ask,
        Err(message) => return Err(message),
    };
    let options = match question.get("options") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(values)) => {
            if values.len() > MAX_QUESTION_OPTIONS {
                return Err(format!(
                    "`question.options` accepts at most {MAX_QUESTION_OPTIONS} choices"
                ));
            }
            let mut options = Vec::with_capacity(values.len());
            for value in values {
                let Value::String(text) = value else {
                    return Err("`question.options` must be strings".to_string());
                };
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err("`question.options` choices cannot be empty".to_string());
                }
                if trimmed.chars().count() > MAX_OPTION_CHARS {
                    return Err(format!(
                        "`question.options` choices are at most {MAX_OPTION_CHARS} characters"
                    ));
                }
                options.push(trimmed.to_string());
            }
            options
        }
        Some(_) => return Err("`question.options` must be a list of strings".to_string()),
    };
    let recommended = match optional_text(question, "recommended", MAX_OPTION_CHARS) {
        Ok(recommended) => recommended,
        Err(message) => return Err(message),
    };
    Ok(Some(BotItemQuestion {
        ask,
        options,
        recommended,
    }))
}

/// One item as `bot_item_list` spells it: the number, title, status, and optional details.
fn item_summary(item: &BotItem) -> Value {
    let mut summary = serde_json::Map::new();
    summary.insert("number".to_string(), json!(item.number));
    summary.insert("title".to_string(), json!(item.title));
    summary.insert("status".to_string(), json!(status_word(item.status)));
    if let Some(done_means) = &item.done_means {
        summary.insert("doneMeans".to_string(), json!(done_means));
    }
    if let Some(question) = &item.question {
        let mut shape = serde_json::Map::new();
        shape.insert("ask".to_string(), json!(question.ask));
        shape.insert("options".to_string(), json!(question.options));
        if let Some(recommended) = &question.recommended {
            shape.insert("recommended".to_string(), json!(recommended));
        }
        summary.insert("question".to_string(), Value::Object(shape));
    }
    Value::Object(summary)
}

/// Tells the owner about an item that now needs them, when the bot's policy asks for it.
async fn notify_needs_you(ctx: &ToolContext, bot: &Bot, item: &BotItem) {
    if !bot.notifications.needs_you {
        return;
    }
    let Some(question) = &item.question else {
        return;
    };
    let input = NewNotification {
        source_kind: NotificationSourceKind::Bot,
        source_id: Some(bot.id.clone()),
        level: NotificationLevel::Attention,
        title: format!("{} needs you", bot.name),
        body: Some(question.ask.clone()),
        actions: vec![
            NotificationAction::OpenItem {
                bot_id: bot.id.clone(),
                item_id: item.id.clone(),
            },
            NotificationAction::OpenThread {
                thread_id: ctx.session.thread_id.clone(),
            },
        ],
    };
    if let Err(err) = crate::notifications::notify(&ctx.state, input).await {
        tracing::warn!(error = %err, bot_id = %bot.id, "failed to post a needs-you notification");
    }
}

pub(super) async fn bot_item_add(ctx: &ToolContext, args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let title = match required_text(args, "title", MAX_ITEM_TITLE_CHARS) {
        Ok(title) => title,
        Err(message) => return ToolResult::Err(message),
    };
    let done_means = match optional_text(args, "done_means", MAX_DONE_MEANS_CHARS) {
        Ok(done_means) => done_means,
        Err(message) => return ToolResult::Err(message),
    };
    let status = match optional_text(args, "status", MAX_OPTION_CHARS) {
        Ok(Some(text)) => match parse_status(&text) {
            Ok(status) => status,
            Err(message) => return ToolResult::Err(message),
        },
        Ok(None) => BotItemStatus::Planned,
        Err(message) => return ToolResult::Err(message),
    };
    // A new item starts open; a question alone makes it wait on the owner.
    if !matches!(
        status,
        BotItemStatus::Planned | BotItemStatus::Working | BotItemStatus::Waiting
    ) {
        return ToolResult::Err(
            "`status` must be planned, working or waiting; use bot_item_update to close an item"
                .to_string(),
        );
    }
    let question = match parse_question(args) {
        Ok(question) => question,
        Err(message) => return ToolResult::Err(message),
    };
    let input = NewBotItem {
        title,
        done_means,
        status,
        question,
        links: vec![BotItemLink::Thread {
            thread_id: ctx.session.thread_id.clone(),
        }],
    };
    let item = match ctx.state.store.create_bot_item(&bot.id, input, "bot").await {
        Ok(item) => item,
        Err(err) => return ToolResult::Err(format!("Could not add the item: {err}")),
    };
    ctx.state.automation_hub.publish(HubEvent::BotsChanged);
    // An added item never waited on the owner before, so a question is always worth telling them.
    if item.status == BotItemStatus::NeedsYou {
        notify_needs_you(ctx, &bot, &item).await;
    }
    ToolResult::Ok(json!({
        "number": item.number,
        "status": status_word(item.status),
    }))
}

pub(super) async fn bot_item_update(ctx: &ToolContext, args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let number = match required_number(args, "number") {
        Ok(number) => number,
        Err(message) => return ToolResult::Err(message),
    };
    let existing = match ctx
        .state
        .store
        .get_bot_item_by_number(&bot.id, number)
        .await
    {
        Ok(item) => item,
        Err(err) => return ToolResult::Err(format!("Could not read item #{number}: {err}")),
    };
    let title = match optional_text(args, "title", MAX_ITEM_TITLE_CHARS) {
        Ok(title) => title,
        Err(message) => return ToolResult::Err(message),
    };
    let done_means = match optional_text(args, "done_means", MAX_DONE_MEANS_CHARS) {
        Ok(done_means) => done_means,
        Err(message) => return ToolResult::Err(message),
    };
    let status = match optional_text(args, "status", MAX_OPTION_CHARS) {
        Ok(Some(text)) => match parse_status(&text) {
            Ok(status) => Some(status),
            Err(message) => return ToolResult::Err(message),
        },
        Ok(None) => None,
        Err(message) => return ToolResult::Err(message),
    };
    let question = match parse_question(args) {
        Ok(question) => question,
        Err(message) => return ToolResult::Err(message),
    };
    let comment = match optional_text(args, "comment", MAX_COMMENT_CHARS) {
        Ok(comment) => comment,
        Err(message) => return ToolResult::Err(message),
    };
    // The item remembers the chats it came from, so the owner can follow its history.
    let link = BotItemLink::Thread {
        thread_id: ctx.session.thread_id.clone(),
    };
    let add_links = if existing.links.contains(&link) {
        Vec::new()
    } else {
        vec![link]
    };
    let patch = BotItemPatch {
        title,
        done_means: done_means.map(Some),
        status,
        question: question.map(Some),
        add_links,
    };
    let item = match ctx
        .state
        .store
        .update_bot_item(&existing.id, patch, None, "bot")
        .await
    {
        Ok(item) => item,
        Err(err) => return ToolResult::Err(format!("Could not update item #{number}: {err}")),
    };
    if let Some(comment) = &comment
        && let Err(err) = ctx
            .state
            .store
            .add_bot_item_event(&item.id, "bot", "comment", Some(comment))
            .await
    {
        return ToolResult::Err(format!("Could not comment on item #{number}: {err}"));
    }
    ctx.state.automation_hub.publish(HubEvent::BotsChanged);
    if item.status == BotItemStatus::NeedsYou && existing.status != BotItemStatus::NeedsYou {
        notify_needs_you(ctx, &bot, &item).await;
    }
    ToolResult::Ok(json!({
        "number": item.number,
        "status": status_word(item.status),
    }))
}

pub(super) async fn bot_item_list(ctx: &ToolContext, args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let include_closed = match args.get("include_closed") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(include)) => *include,
        Some(_) => return ToolResult::Err("`include_closed` must be true or false".to_string()),
    };
    let items = match ctx
        .state
        .store
        .list_bot_items(&bot.id, include_closed)
        .await
    {
        Ok(items) => items,
        Err(err) => return ToolResult::Err(format!("Could not list the items: {err}")),
    };
    ToolResult::Ok(Value::Array(items.iter().map(item_summary).collect()))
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

    #[test]
    fn parse_status_reads_every_status_word() {
        assert_eq!(
            parse_status("planned"),
            Ok(BotItemStatus::Planned),
            "planned"
        );
        assert_eq!(
            parse_status(" Working "),
            Ok(BotItemStatus::Working),
            "working"
        );
        assert_eq!(
            parse_status("waiting"),
            Ok(BotItemStatus::Waiting),
            "waiting"
        );
        assert_eq!(
            parse_status("needs_you"),
            Ok(BotItemStatus::NeedsYou),
            "needs_you"
        );
        assert_eq!(parse_status("done"), Ok(BotItemStatus::Done), "done");
        assert_eq!(
            parse_status("cancelled"),
            Ok(BotItemStatus::Canceled),
            "cancelled"
        );
        match parse_status("blocked") {
            Ok(status) => panic!("expected an unknown status to fail, got {status:?}"),
            Err(message) => assert!(message.contains("blocked"), "{message}"),
        }
    }

    #[test]
    fn parse_question_reads_ask_options_and_recommended() {
        let args = json!({
            "question": {
                "ask": " Which day? ",
                "options": ["Mon", " Fri "],
                "recommended": "Fri",
            }
        });
        let question = match parse_question(&args) {
            Ok(Some(question)) => question,
            other => panic!("expected a parsed question, got {other:?}"),
        };
        assert_eq!(question.ask, "Which day?");
        assert_eq!(question.options, vec!["Mon", "Fri"]);
        assert_eq!(question.recommended.as_deref(), Some("Fri"));

        let missing = json!({});
        match parse_question(&missing) {
            Ok(None) => {}
            other => panic!("expected no question, got {other:?}"),
        }

        let no_ask = json!({ "question": { "options": ["Mon"] } });
        match parse_question(&no_ask) {
            Ok(_) => panic!("a question without an ask must fail"),
            Err(message) => assert!(message.contains("ask"), "{message}"),
        }

        let too_many = json!({
            "question": {
                "ask": "Which?",
                "options": ["a", "b", "c", "d", "e", "f", "g"],
            }
        });
        match parse_question(&too_many) {
            Ok(_) => panic!("a question with seven choices must fail"),
            Err(message) => assert!(message.contains("at most"), "{message}"),
        }
    }
}
