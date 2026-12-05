//! Tools only bot chats get: notify the user, remember a durable note, forget one, keep the
//! bot's work items current, schedule the bot's own follow-ups, and look at the other bots.
//!
//! Each resolves the calling thread's bot and refuses in any other chat, so an ordinary agent
//! session can neither post a notification as a bot, edit a bot's memory, nor change its items.

use std::path::Path;

use kingscode_core::automation::{iso_from_ms, ms_from_iso};
use kingscode_core::{BotItemPatch, NewBotItem, NewNotification};
use kingscode_protocol::{
    Bot, BotItem, BotItemLink, BotItemQuestion, BotItemStatus, BotResultsTo, BotRunsIn,
    BotScheduleUpsertInput, NotificationAction, NotificationLevel, NotificationSourceKind,
    ScheduledTaskUpsertSchedule,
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
const MAX_SCHEDULE_TITLE_CHARS: usize = 120;
const MAX_SCHEDULE_PROMPT_CHARS: usize = 4_000;
const MAX_REMINDER_CHARS: usize = 1_000;
const MAX_ID_CHARS: usize = 200;
/// An ISO 8601 timestamp with an offset fits easily in this many characters.
const MAX_ISO_CHARS: usize = 40;
/// The fastest a bot may schedule itself, so a bot never polls more often than this.
const MIN_EVERY_MINUTES: i64 = 15;
/// A week: the longest interval a bot may set.
const MAX_EVERY_MINUTES: i64 = 10_080;
/// 366 days, the furthest out a reminder may be set.
const MAX_REMIND_MINUTES: i64 = 527_040;
/// How far in the future a one-time schedule may fall.
const MAX_SCHEDULE_HORIZON_MS: i64 = 366 * 24 * 60 * 60 * 1_000;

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
        ToolSpec {
            name: "bot_schedule_create",
            description: "Schedule one of your own follow-ups or recurring checks. You may schedule at most once every 15 minutes; webhook schedules are not available to bots.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "One short line naming the schedule (up to 120 characters).",
                        "maxLength": MAX_SCHEDULE_TITLE_CHARS,
                    },
                    "prompt": {
                        "type": "string",
                        "description": "What to do when it fires (up to 4000 characters).",
                        "maxLength": MAX_SCHEDULE_PROMPT_CHARS,
                    },
                    "schedule": {
                        "type": "object",
                        "description": "One of: interval { every_minutes, at least 15 }; fixed_time { time: HH:MM, weekdays: [0..6], 0 = Sunday }; once { at: ISO 8601 with an offset }.",
                        "properties": {
                            "type": {
                                "type": "string",
                                "enum": ["interval", "fixed_time", "once"],
                            },
                            "every_minutes": {
                                "type": "integer",
                                "description": "Minutes between runs, from 15 to 10080.",
                            },
                            "time": {
                                "type": "string",
                                "description": "Local time of day as HH:MM.",
                            },
                            "weekdays": {
                                "type": "array",
                                "items": { "type": "integer" },
                                "description": "Days from 0 (Sunday) to 6; empty means every day.",
                            },
                            "at": {
                                "type": "string",
                                "description": "When it runs once, as ISO 8601 with an offset.",
                            },
                        },
                        "required": ["type"],
                    },
                    "runs_in": {
                        "type": "string",
                        "enum": ["new_chat", "home_chat"],
                        "description": "Where the run works; defaults to new_chat.",
                    },
                    "results_to": {
                        "type": "string",
                        "enum": ["chat", "notification", "none"],
                        "description": "Where the outcome goes; defaults to notification.",
                    },
                },
                "required": ["title", "prompt", "schedule"],
            }),
        },
        ToolSpec {
            name: "bot_remind",
            description: "Set one reminder for yourself, either in a number of minutes or at one time. Like a once schedule, it wakes you in your home chat and notifies the owner.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "message": {
                        "type": "string",
                        "description": "What to be reminded of (up to 1000 characters).",
                        "maxLength": MAX_REMINDER_CHARS,
                    },
                    "in_minutes": {
                        "type": "integer",
                        "description": "Minutes from now, from 1 to 527040 (366 days).",
                    },
                    "at": {
                        "type": "string",
                        "description": "When to be reminded, as ISO 8601 with an offset.",
                    },
                },
                "required": ["message"],
            }),
        },
        ToolSpec {
            name: "bot_schedule_list",
            description: "List your own schedules and reminders.",
            input_schema: json!({
                "type": "object",
                "properties": {},
            }),
        },
        ToolSpec {
            name: "bot_schedule_delete",
            description: "Delete one of your own schedules or reminders by its id.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "The schedule id a create or list returned.",
                        "maxLength": MAX_ID_CHARS,
                    },
                },
                "required": ["id"],
            }),
        },
        ToolSpec {
            name: "bot_list",
            description: "List every KingsCode bot: its name, slug, purpose and whether it is paused.",
            input_schema: json!({
                "type": "object",
                "properties": {},
            }),
        },
        ToolSpec {
            name: "bot_chats",
            description: "List your own chats, with the home chat marked.",
            input_schema: json!({
                "type": "object",
                "properties": {},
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
        sound: None,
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

/// The current time in epoch milliseconds.
fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

/// The `weekdays` list of a fixed-time schedule: 0 (Sunday) to 6 (Saturday). Missing or empty
/// means every day; duplicates are dropped so the stored list stays tidy.
fn parse_weekdays(schedule: &Value) -> Result<Vec<u8>, String> {
    let values = match schedule.get("weekdays") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(values)) => values,
        Some(_) => {
            return Err("`weekdays` must be a list of numbers from 0 (Sunday) to 6".to_string());
        }
    };
    let mut weekdays = Vec::with_capacity(values.len());
    for value in values {
        let Some(day) = value.as_u64() else {
            return Err("`weekdays` must be a list of numbers from 0 (Sunday) to 6".to_string());
        };
        if day > 6 {
            return Err("`weekdays` must be a list of numbers from 0 (Sunday) to 6".to_string());
        }
        let day = day as u8;
        if !weekdays.contains(&day) {
            weekdays.push(day);
        }
    }
    Ok(weekdays)
}

/// An ISO 8601 time with an offset, checked to be in the future and within 366 days. Returns the
/// same instant in the canonical form the scheduler stores.
fn future_iso(text: &str, now_ms: i64, what: &str) -> Result<String, String> {
    let at = match ms_from_iso(text) {
        Some(at) => at,
        None => {
            return Err(format!(
                "{what} needs an ISO 8601 date and time with an offset"
            ));
        }
    };
    if at <= now_ms {
        return Err(format!("{what} must be in the future"));
    }
    if at > now_ms.saturating_add(MAX_SCHEDULE_HORIZON_MS) {
        return Err(format!("{what} must be within 366 days"));
    }
    Ok(iso_from_ms(at))
}

/// The schedule from a `bot_schedule_create` argument, in the shape the scheduler stores.
///
/// Webhook schedules are refused: a bot must not open URLs into itself, so only the owner can
/// make those.
fn parse_bot_schedule(schedule: &Value) -> Result<ScheduledTaskUpsertSchedule, String> {
    if !schedule.is_object() {
        return Err("`schedule` must be an object".to_string());
    }
    let kind = match schedule.get("type").and_then(Value::as_str) {
        Some(kind) => kind,
        None => return Err("`schedule.type` must be interval, fixed_time or once".to_string()),
    };
    match kind {
        "interval" => {
            let minutes = match required_number(schedule, "every_minutes") {
                Ok(minutes) => minutes,
                Err(message) => return Err(message),
            };
            if minutes < MIN_EVERY_MINUTES {
                return Err(format!(
                    "`every_minutes` must be at least {MIN_EVERY_MINUTES}: a bot must not poll faster."
                ));
            }
            if minutes > MAX_EVERY_MINUTES {
                return Err(format!(
                    "`every_minutes` must be at most {MAX_EVERY_MINUTES} (7 days)."
                ));
            }
            Ok(ScheduledTaskUpsertSchedule::Interval {
                every_ms: minutes.saturating_mul(60_000),
            })
        }
        "fixed_time" => {
            let time = match required_text(schedule, "time", MAX_ISO_CHARS) {
                Ok(time) => time,
                Err(message) => return Err(message),
            };
            if crate::scheduler::next_fixed_time_ms(&time, &[], 0).is_none() {
                return Err("`time` must be a 24-hour local time like 09:30".to_string());
            }
            let weekdays = match parse_weekdays(schedule) {
                Ok(weekdays) => weekdays,
                Err(message) => return Err(message),
            };
            Ok(ScheduledTaskUpsertSchedule::FixedTime {
                time_of_day: time,
                weekdays,
            })
        }
        "once" => {
            let at = match required_text(schedule, "at", MAX_ISO_CHARS) {
                Ok(at) => at,
                Err(message) => return Err(message),
            };
            match future_iso(&at, now_ms(), "`at`") {
                Ok(at) => Ok(ScheduledTaskUpsertSchedule::Once { run_at: at }),
                Err(message) => Err(message),
            }
        }
        "webhook" => Err(
            "A bot cannot create webhook schedules; use interval, fixed_time or once.".to_string(),
        ),
        other => Err(format!(
            "unknown schedule type `{other}`: use interval, fixed_time or once"
        )),
    }
}

/// The when of a `bot_remind` argument: exactly one of `in_minutes` or `at`, as ISO 8601.
fn parse_reminder_time(args: &Value, now_ms: i64) -> Result<String, String> {
    let in_minutes = match args.get("in_minutes") {
        None | Some(Value::Null) => None,
        Some(Value::Number(number)) => match number.as_i64() {
            Some(minutes) => Some(minutes),
            None => return Err("`in_minutes` must be a whole number".to_string()),
        },
        Some(_) => return Err("`in_minutes` must be a whole number".to_string()),
    };
    let at = match optional_text(args, "at", MAX_ISO_CHARS) {
        Ok(at) => at,
        Err(message) => return Err(message),
    };
    match (in_minutes, at) {
        (Some(_), Some(_)) => Err("give exactly one of `in_minutes` or `at`".to_string()),
        (None, None) => Err("give one of `in_minutes` or `at`".to_string()),
        (Some(minutes), None) => {
            if !(1..=MAX_REMIND_MINUTES).contains(&minutes) {
                return Err(format!(
                    "`in_minutes` must be between 1 and {MAX_REMIND_MINUTES}"
                ));
            }
            Ok(iso_from_ms(
                now_ms.saturating_add(minutes.saturating_mul(60_000)),
            ))
        }
        (None, Some(at)) => future_iso(&at, now_ms, "`at`"),
    }
}

/// Where a bot-created schedule's run works, defaulting to a fresh chat.
fn schedule_runs_in(args: &Value) -> Result<BotRunsIn, String> {
    match optional_text(args, "runs_in", MAX_OPTION_CHARS) {
        Ok(Some(word)) => match word.as_str() {
            "new_chat" => Ok(BotRunsIn::NewChat),
            "home_chat" => Ok(BotRunsIn::HomeChat),
            _ => Err("`runs_in` must be new_chat or home_chat".to_string()),
        },
        Ok(None) => Ok(BotRunsIn::NewChat),
        Err(message) => Err(message),
    }
}

/// Where a bot-created schedule's outcome goes, defaulting to a notification.
fn schedule_results_to(args: &Value) -> Result<BotResultsTo, String> {
    match optional_text(args, "results_to", MAX_OPTION_CHARS) {
        Ok(Some(word)) => match word.as_str() {
            "chat" => Ok(BotResultsTo::Chat),
            "notification" => Ok(BotResultsTo::Notification),
            "none" => Ok(BotResultsTo::None),
            _ => Err("`results_to` must be chat, notification or none".to_string()),
        },
        Ok(None) => Ok(BotResultsTo::Notification),
        Err(message) => Err(message),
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
        sound: None,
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

pub(super) async fn bot_schedule_create(ctx: &ToolContext, args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let title = match required_text(args, "title", MAX_SCHEDULE_TITLE_CHARS) {
        Ok(title) => title,
        Err(message) => return ToolResult::Err(message),
    };
    let prompt = match required_text(args, "prompt", MAX_SCHEDULE_PROMPT_CHARS) {
        Ok(prompt) => prompt,
        Err(message) => return ToolResult::Err(message),
    };
    let schedule = match args.get("schedule") {
        Some(schedule) => match parse_bot_schedule(schedule) {
            Ok(schedule) => schedule,
            Err(message) => return ToolResult::Err(message),
        },
        None => return ToolResult::Err("`schedule` is required".to_string()),
    };
    let runs_in = match schedule_runs_in(args) {
        Ok(runs_in) => runs_in,
        Err(message) => return ToolResult::Err(message),
    };
    let results_to = match schedule_results_to(args) {
        Ok(results_to) => results_to,
        Err(message) => return ToolResult::Err(message),
    };
    let input = BotScheduleUpsertInput {
        bot_id: bot.id,
        id: None,
        title,
        prompt,
        enabled: true,
        schedule,
        runs_in: Some(runs_in),
        results_to: Some(results_to),
    };
    match crate::bot_rpc::save_bot_schedule(&ctx.state, input).await {
        Ok(schedule) => ToolResult::Ok(json!({
            "id": schedule.task.id,
            "nextRunAt": schedule.task.next_run_at,
        })),
        Err(err) => ToolResult::Err(format!("Could not save the schedule: {}", err.message)),
    }
}

pub(super) async fn bot_remind(ctx: &ToolContext, args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let message = match required_text(args, "message", MAX_REMINDER_CHARS) {
        Ok(message) => message,
        Err(message) => return ToolResult::Err(message),
    };
    let at = match parse_reminder_time(args, now_ms()) {
        Ok(at) => at,
        Err(message) => return ToolResult::Err(message),
    };
    let short = message.chars().take(60).collect::<String>();
    let input = BotScheduleUpsertInput {
        bot_id: bot.id,
        id: None,
        title: format!("Reminder: {short}"),
        prompt: format!(
            "Reminder you set earlier: {message}\n\
             Tell the owner, or do the follow-up it describes."
        ),
        enabled: true,
        schedule: ScheduledTaskUpsertSchedule::Once { run_at: at.clone() },
        // A reminder is the bot's own business, so it stays in its home chat and tells the owner.
        runs_in: Some(BotRunsIn::HomeChat),
        results_to: Some(BotResultsTo::Notification),
    };
    match crate::bot_rpc::save_bot_schedule(&ctx.state, input).await {
        Ok(schedule) => ToolResult::Ok(json!({ "id": schedule.task.id, "at": at })),
        Err(err) => ToolResult::Err(format!("Could not save the reminder: {}", err.message)),
    }
}

pub(super) async fn bot_schedule_list(ctx: &ToolContext, _args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let records = match ctx.state.store.list_bot_scheduled_tasks(&bot.id).await {
        Ok(records) => records,
        Err(err) => return ToolResult::Err(format!("Could not list the schedules: {err}")),
    };
    let mut entries = Vec::with_capacity(records.len());
    for record in &records {
        let schedule = match serde_json::to_value(&record.task.schedule) {
            Ok(schedule) => schedule,
            Err(err) => return ToolResult::Err(format!("Could not read a schedule: {err}")),
        };
        entries.push(json!({
            "id": &record.task.id,
            "title": &record.task.title,
            // The task's own schedule, so the bot sees exactly what the scheduler will run.
            "schedule": schedule,
            "enabled": record.task.enabled,
            "nextRunAt": record.task.next_run_at,
            "lastRunStatus": &record.task.last_run_status,
        }));
    }
    ToolResult::Ok(Value::Array(entries))
}

pub(super) async fn bot_schedule_delete(ctx: &ToolContext, args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let id = match required_text(args, "id", MAX_ID_CHARS) {
        Ok(id) => id,
        Err(message) => return ToolResult::Err(message),
    };
    // Passing the bot id makes the store refuse a schedule that belongs to someone else.
    match crate::bot_rpc::delete_bot_schedule(&ctx.state, Some(&bot.id), &id).await {
        Ok(()) => ToolResult::Ok(json!({ "deleted": id })),
        Err(err) => ToolResult::Err(err.message),
    }
}

pub(super) async fn bot_list(ctx: &ToolContext, _args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    let bots = match ctx
        .state
        .store
        .list_bots(&bot_home::bots_root(ctx.state.store.data_dir()))
        .await
    {
        Ok(bots) => bots,
        Err(err) => return ToolResult::Err(format!("Could not list the bots: {err}")),
    };
    let entries = bots
        .iter()
        .map(|each| {
            json!({
                "name": &each.name,
                "slug": &each.slug,
                "purpose": &each.purpose,
                "paused": each.paused,
                "isYou": each.id == bot.id,
            })
        })
        .collect();
    ToolResult::Ok(Value::Array(entries))
}

pub(super) async fn bot_chats(ctx: &ToolContext, _args: &Value) -> ToolResult {
    let bot = match calling_bot(ctx).await {
        Ok(bot) => bot,
        Err(message) => return ToolResult::Err(message),
    };
    // `list_bot_threads` already skips archived chats, which is what the bot should see.
    let threads = match ctx.state.store.list_bot_threads(&bot.id).await {
        Ok(threads) => threads,
        Err(err) => return ToolResult::Err(format!("Could not list the chats: {err}")),
    };
    let entries = threads
        .iter()
        .map(|thread| {
            json!({
                "threadId": &thread.id,
                "title": &thread.title,
                "updatedAt": iso_from_ms(thread.updated_at_ms),
                "isHome": bot.home_thread_id.as_deref() == Some(thread.id.as_str()),
            })
        })
        .collect();
    ToolResult::Ok(Value::Array(entries))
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

    #[test]
    fn parse_bot_schedule_reads_every_allowed_type() {
        let interval = match parse_bot_schedule(&json!({ "type": "interval", "every_minutes": 60 }))
        {
            Ok(schedule) => schedule,
            Err(message) => panic!("expected an interval schedule: {message}"),
        };
        assert_eq!(
            interval,
            ScheduledTaskUpsertSchedule::Interval {
                every_ms: 3_600_000
            }
        );

        let fixed = match parse_bot_schedule(&json!({
            "type": "fixed_time",
            "time": "09:30",
            "weekdays": [1, 3, 1],
        })) {
            Ok(schedule) => schedule,
            Err(message) => panic!("expected a fixed-time schedule: {message}"),
        };
        assert_eq!(
            fixed,
            ScheduledTaskUpsertSchedule::FixedTime {
                time_of_day: "09:30".to_string(),
                weekdays: vec![1, 3],
            }
        );

        // A fixed time without weekdays runs every day.
        let daily = match parse_bot_schedule(&json!({ "type": "fixed_time", "time": "07:00" })) {
            Ok(schedule) => schedule,
            Err(message) => panic!("expected a daily schedule: {message}"),
        };
        assert_eq!(
            daily,
            ScheduledTaskUpsertSchedule::FixedTime {
                time_of_day: "07:00".to_string(),
                weekdays: Vec::new(),
            }
        );

        let at = iso_from_ms(now_ms() + 3_600_000);
        let once = match parse_bot_schedule(&json!({ "type": "once", "at": at })) {
            Ok(schedule) => schedule,
            Err(message) => panic!("expected a one-time schedule: {message}"),
        };
        assert_eq!(once, ScheduledTaskUpsertSchedule::Once { run_at: at });
    }

    #[test]
    fn parse_bot_schedule_refuses_too_fast_webhook_and_bad_once() {
        match parse_bot_schedule(&json!({ "type": "interval", "every_minutes": 5 })) {
            Ok(schedule) => panic!("five minutes must be refused, got {schedule:?}"),
            Err(message) => assert!(message.contains("15"), "{message}"),
        }
        match parse_bot_schedule(&json!({ "type": "interval", "every_minutes": 10_081 })) {
            Ok(schedule) => panic!("more than a week must be refused, got {schedule:?}"),
            Err(message) => assert!(message.contains("10080"), "{message}"),
        }
        match parse_bot_schedule(&json!({ "type": "webhook" })) {
            Ok(schedule) => panic!("a webhook must be refused, got {schedule:?}"),
            Err(message) => assert!(message.contains("webhook"), "{message}"),
        }
        let past = iso_from_ms(now_ms() - 60_000);
        match parse_bot_schedule(&json!({ "type": "once", "at": past })) {
            Ok(schedule) => panic!("a past time must be refused, got {schedule:?}"),
            Err(message) => assert!(message.contains("future"), "{message}"),
        }
        let too_far = iso_from_ms(now_ms() + MAX_SCHEDULE_HORIZON_MS + 3_600_000);
        match parse_bot_schedule(&json!({ "type": "once", "at": too_far })) {
            Ok(schedule) => panic!("a time over a year out must be refused, got {schedule:?}"),
            Err(message) => assert!(message.contains("366"), "{message}"),
        }
        match parse_bot_schedule(&json!({ "type": "once", "at": "tomorrow" })) {
            Ok(schedule) => panic!("a bare word must be refused, got {schedule:?}"),
            Err(message) => assert!(message.contains("ISO 8601"), "{message}"),
        }
    }

    #[test]
    fn parse_reminder_time_needs_exactly_one_time() {
        let now = 1_000_000;
        let in_an_hour = match parse_reminder_time(&json!({ "in_minutes": 60 }), now) {
            Ok(at) => at,
            Err(message) => panic!("expected a reminder time: {message}"),
        };
        assert_eq!(in_an_hour, iso_from_ms(now + 3_600_000));

        let at_time = iso_from_ms(now + 3_600_000);
        let at = match parse_reminder_time(&json!({ "at": at_time }), now) {
            Ok(at) => at,
            Err(message) => panic!("expected the same reminder time: {message}"),
        };
        assert_eq!(at, at_time);

        match parse_reminder_time(&json!({}), now) {
            Ok(at) => panic!("a reminder needs a time, got {at}"),
            Err(message) => assert!(message.contains("in_minutes"), "{message}"),
        }
        match parse_reminder_time(
            &json!({ "in_minutes": 5, "at": iso_from_ms(now + 60_000) }),
            now,
        ) {
            Ok(at) => panic!("two times must be refused, got {at}"),
            Err(message) => assert!(message.contains("exactly one"), "{message}"),
        }
        match parse_reminder_time(&json!({ "in_minutes": 0 }), now) {
            Ok(at) => panic!("zero minutes must be refused, got {at}"),
            Err(message) => assert!(message.contains("between 1"), "{message}"),
        }
        match parse_reminder_time(&json!({ "at": iso_from_ms(now - 1) }), now) {
            Ok(at) => panic!("a past reminder must be refused, got {at}"),
            Err(message) => assert!(message.contains("future"), "{message}"),
        }
    }
}
