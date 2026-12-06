//! Persistence for bots and the notification inbox they and automations write to.
//!
//! A bot's home folder is not stored: the row keeps the slug, and the path is computed from
//! the caller's `home_root` on every read, so moving the data directory moves every bot home.

use std::path::{Path, PathBuf};

use kingscode_protocol::{
    Bot, BotAvatar, BotFallback, BotItem, BotItemEvent, BotItemLink, BotItemQuestion,
    BotItemStatus, BotLimits, BotNotificationPolicy, BotNotificationTone, BotRun, BotRunStatus,
    BotTools, Notification, NotificationAction, NotificationLevel, NotificationSourceKind,
    RuntimeMode, TaskModelSelection, Thread,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use crate::CoreError;
use crate::automation::iso_from_ms;
use crate::store::{CoreStore, db_err, now_epoch_ms, row_i64, row_opt_i64, row_opt_str, row_str};

/// Columns `row_to_bot` reads, in `SELECT` order.
const BOT_COLUMNS: &str = "id, slug, name, purpose, avatar_json, template_id, project_ids_json, \
    model_selection_json, fallback_json, runtime_mode, tools_json, notification_json, \
    limits_json, home_thread_id, first_run, paused, disabled_reason, consecutive_failures, sidebar_order, \
    created_at_ms, updated_at_ms";

/// Columns `row_to_notification` reads, in `SELECT` order.
const NOTIFICATION_COLUMNS: &str = "id, source_kind, source_id, level, title, body, actions_json, \
    sound, read_at_ms, created_at_ms";

/// Columns `row_to_bot_run` reads, in `SELECT` order.
const BOT_RUN_COLUMNS: &str = "id, bot_id, automation_id, thread_id, subject, status, summary, \
    error, agent_id, model, used_backup, started_at_ms, finished_at_ms";

/// Columns `row_to_bot_item` reads, in `SELECT` order.
const BOT_ITEM_COLUMNS: &str = "id, bot_id, number, title, done_means, status, question_json, \
    links_json, version, created_at_ms, updated_at_ms";

/// Columns `row_to_bot_item_event` reads, in `SELECT` order.
const BOT_ITEM_EVENT_COLUMNS: &str = "id, item_id, actor, kind, body, created_at_ms";

/// How many links one item may carry.
const BOT_ITEM_LINK_LIMIT: usize = 20;

/// How many choices an item's question may offer.
const BOT_ITEM_OPTION_LIMIT: usize = 6;

/// How many notifications the inbox keeps before the oldest are pruned.
const NOTIFICATION_KEEP: i64 = 500;

fn row_bool(row: &SqliteRow, col: &str) -> Result<bool, CoreError> {
    let value = match row_i64(row, col) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(value != 0)
}

fn decode_json<T: DeserializeOwned>(raw: &str, what: &str) -> Result<T, CoreError> {
    serde_json::from_str(raw)
        .map_err(|err| CoreError::Serialization(format!("decode {what}: {err}")))
}

/// Reads a column and decodes its JSON, so the two failure points stay one `match` per call.
fn decode_row<T: DeserializeOwned>(row: &SqliteRow, col: &str, what: &str) -> Result<T, CoreError> {
    let raw = match row_str(row, col) {
        Ok(raw) => raw,
        Err(err) => return Err(err),
    };
    decode_json(&raw, what)
}

/// Reads a nullable JSON column.
fn decode_opt_row<T: DeserializeOwned>(
    row: &SqliteRow,
    col: &str,
    what: &str,
) -> Result<Option<T>, CoreError> {
    let raw = match row_opt_str(row, col) {
        Ok(raw) => raw,
        Err(err) => return Err(err),
    };
    match raw {
        Some(raw) => match decode_json(&raw, what) {
            Ok(value) => Ok(Some(value)),
            Err(err) => Err(err),
        },
        None => Ok(None),
    }
}

fn encode_json<T: Serialize>(value: &T, what: &str) -> Result<String, CoreError> {
    serde_json::to_string(value)
        .map_err(|err| CoreError::Serialization(format!("encode {what}: {err}")))
}

/// Stores `RuntimeMode` as the serde string the migration documents, not the enum.
fn runtime_mode_str(mode: RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::ApprovalRequired => "approval-required",
        RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
    }
}

/// Reads a stored runtime mode; an unknown value falls back to the default.
fn parse_runtime_mode(raw: &str) -> RuntimeMode {
    match raw {
        "approval-required" => RuntimeMode::ApprovalRequired,
        "auto-accept-edits" => RuntimeMode::AutoAcceptEdits,
        "auto" => RuntimeMode::Auto,
        "full-access" => RuntimeMode::FullAccess,
        _ => RuntimeMode::default(),
    }
}

fn notification_source_kind_str(kind: NotificationSourceKind) -> &'static str {
    match kind {
        NotificationSourceKind::Bot => "bot",
        NotificationSourceKind::Automation => "automation",
        NotificationSourceKind::System => "system",
    }
}

fn parse_notification_source_kind(raw: &str) -> NotificationSourceKind {
    match raw {
        "automation" => NotificationSourceKind::Automation,
        "system" => NotificationSourceKind::System,
        _ => NotificationSourceKind::Bot,
    }
}

fn notification_level_str(level: NotificationLevel) -> &'static str {
    match level {
        NotificationLevel::Info => "info",
        NotificationLevel::Success => "success",
        NotificationLevel::Attention => "attention",
        NotificationLevel::Error => "error",
    }
}

fn parse_notification_level(raw: &str) -> NotificationLevel {
    match raw {
        "success" => NotificationLevel::Success,
        "attention" => NotificationLevel::Attention,
        "error" => NotificationLevel::Error,
        _ => NotificationLevel::Info,
    }
}

fn notification_tone_str(tone: BotNotificationTone) -> &'static str {
    match tone {
        BotNotificationTone::Chime => "chime",
        BotNotificationTone::Ping => "ping",
        BotNotificationTone::Bell => "bell",
        BotNotificationTone::Bubble => "bubble",
    }
}

/// A stored tone; an unknown one (from a newer build) plays nothing rather than failing the read.
fn parse_notification_tone(raw: &str) -> Option<BotNotificationTone> {
    match raw {
        "chime" => Some(BotNotificationTone::Chime),
        "ping" => Some(BotNotificationTone::Ping),
        "bell" => Some(BotNotificationTone::Bell),
        "bubble" => Some(BotNotificationTone::Bubble),
        _ => None,
    }
}

fn bot_run_status_str(status: BotRunStatus) -> &'static str {
    match status {
        BotRunStatus::Queued => "queued",
        BotRunStatus::Running => "running",
        BotRunStatus::Done => "done",
        BotRunStatus::Quiet => "quiet",
        BotRunStatus::Failed => "failed",
        BotRunStatus::Cancelled => "cancelled",
    }
}

fn parse_bot_run_status(raw: &str) -> BotRunStatus {
    match raw {
        "queued" => BotRunStatus::Queued,
        "running" => BotRunStatus::Running,
        "done" => BotRunStatus::Done,
        "quiet" => BotRunStatus::Quiet,
        "failed" => BotRunStatus::Failed,
        "cancelled" => BotRunStatus::Cancelled,
        _ => BotRunStatus::Queued,
    }
}

/// Stores `BotItemStatus` as the lowercase word the migration documents.
fn bot_item_status_str(status: BotItemStatus) -> &'static str {
    match status {
        BotItemStatus::Planned => "planned",
        BotItemStatus::Working => "working",
        BotItemStatus::Waiting => "waiting",
        BotItemStatus::NeedsYou => "needs_you",
        BotItemStatus::Done => "done",
        BotItemStatus::Canceled => "canceled",
    }
}

fn parse_bot_item_status(raw: &str) -> BotItemStatus {
    match raw {
        "working" => BotItemStatus::Working,
        "waiting" => BotItemStatus::Waiting,
        "needs_you" => BotItemStatus::NeedsYou,
        "done" => BotItemStatus::Done,
        "canceled" => BotItemStatus::Canceled,
        _ => BotItemStatus::Planned,
    }
}

/// A name cut to `max_chars` characters without splitting one.
fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((index, _)) => match text.get(..index) {
            Some(slice) => slice,
            None => text,
        },
        None => text,
    }
}

/// Validates a bot name and returns it trimmed.
fn validate_bot_name(name: &str) -> Result<String, CoreError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "bot name cannot be empty".to_string(),
        ));
    }
    if trimmed.chars().count() > 80 {
        return Err(CoreError::InvalidInput(
            "bot name must be 80 characters or fewer".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Validates an item title and returns it trimmed.
fn validate_item_title(title: &str) -> Result<String, CoreError> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "item title cannot be empty".to_string(),
        ));
    }
    if trimmed.chars().count() > 200 {
        return Err(CoreError::InvalidInput(
            "item title must be 200 characters or fewer".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Validates what finishing an item means; blank text means nothing at all.
fn normalize_done_means(text: Option<String>) -> Result<Option<String>, CoreError> {
    match text {
        Some(text) => {
            let trimmed = text.trim();
            if trimmed.chars().count() > 1000 {
                return Err(CoreError::InvalidInput(
                    "done means must be 1000 characters or fewer".to_string(),
                ));
            }
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        None => Ok(None),
    }
}

/// Validates a question and returns it with its text trimmed.
fn validate_item_question(question: BotItemQuestion) -> Result<BotItemQuestion, CoreError> {
    let ask = question.ask.trim();
    if ask.is_empty() {
        return Err(CoreError::InvalidInput(
            "an item question cannot be empty".to_string(),
        ));
    }
    if ask.chars().count() > 1000 {
        return Err(CoreError::InvalidInput(
            "an item question must be 1000 characters or fewer".to_string(),
        ));
    }
    if question.options.len() > BOT_ITEM_OPTION_LIMIT {
        return Err(CoreError::InvalidInput(format!(
            "an item question offers at most {BOT_ITEM_OPTION_LIMIT} options"
        )));
    }
    let mut options = Vec::with_capacity(question.options.len());
    for option in &question.options {
        let trimmed = option.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidInput(
                "item question options cannot be empty".to_string(),
            ));
        }
        if trimmed.chars().count() > 100 {
            return Err(CoreError::InvalidInput(
                "item question options must be 100 characters or fewer".to_string(),
            ));
        }
        options.push(trimmed.to_string());
    }
    let recommended = match question.recommended {
        Some(recommended) => {
            let trimmed = recommended.trim();
            if !options.iter().any(|option| option == trimmed) {
                return Err(CoreError::InvalidInput(
                    "the recommended option must be one of the options".to_string(),
                ));
            }
            Some(trimmed.to_string())
        }
        None => None,
    };
    Ok(BotItemQuestion {
        ask: ask.to_string(),
        options,
        recommended,
    })
}

/// Applies an item's invariant: a question always travels with `NeedsYou`, and `NeedsYou`
/// always carries a question. So asking forces the status, and any other status clears it.
fn normalize_item_state(
    status: BotItemStatus,
    question: Option<BotItemQuestion>,
) -> Result<(BotItemStatus, Option<BotItemQuestion>), CoreError> {
    let question = match question {
        Some(question) => match validate_item_question(question) {
            Ok(question) => Some(question),
            Err(err) => return Err(err),
        },
        None => None,
    };
    if question.is_some() {
        return Ok((BotItemStatus::NeedsYou, question));
    }
    if status == BotItemStatus::NeedsYou {
        return Err(CoreError::InvalidInput(
            "a needs_you item must carry a question".to_string(),
        ));
    }
    Ok((status, None))
}

/// Deduplicates an item's links, keeping their order, and enforces the per-item limit.
fn normalize_item_links(links: Vec<BotItemLink>) -> Result<Vec<BotItemLink>, CoreError> {
    let mut unique: Vec<BotItemLink> = Vec::with_capacity(links.len());
    for link in links {
        if !unique.contains(&link) {
            unique.push(link);
        }
    }
    if unique.len() > BOT_ITEM_LINK_LIMIT {
        return Err(CoreError::InvalidInput(format!(
            "an item carries at most {BOT_ITEM_LINK_LIMIT} links"
        )));
    }
    Ok(unique)
}

/// Turns a bot name into a stable, URL-safe slug: lowercase ASCII alphanumerics with runs of
/// anything else collapsed to one `-`. Empty results become `"bot"`.
pub fn bot_slug_from_name(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let trimmed = slug.trim_end_matches('-');
    let capped = truncate_chars(trimmed, 40);
    let capped = capped.trim_end_matches('-');
    if capped.is_empty() {
        "bot".to_string()
    } else {
        capped.to_string()
    }
}

/// The fields `bots.create` writes; everything else takes its default.
#[derive(Debug, Clone)]
pub struct NewBot {
    pub name: String,
    pub purpose: String,
    pub avatar: Option<BotAvatar>,
    /// The gallery template the bot was started from, if any.
    pub template_id: Option<String>,
    /// Empty means every project.
    pub project_ids: Vec<String>,
    pub model_selection: TaskModelSelection,
    pub fallback: BotFallback,
    pub runtime_mode: RuntimeMode,
    /// The folder bot homes live in; the bot's own home is `home_root/slug`.
    pub home_root: PathBuf,
}

/// The fields `bots.update` may change. `None` keeps a field; `Some(None)` clears one.
#[derive(Debug, Clone, Default)]
pub struct BotPatch {
    pub name: Option<String>,
    pub purpose: Option<String>,
    pub avatar: Option<Option<BotAvatar>>,
    pub project_ids: Option<Vec<String>>,
    pub model_selection: Option<TaskModelSelection>,
    pub fallback: Option<BotFallback>,
    pub runtime_mode: Option<RuntimeMode>,
    pub tools: Option<BotTools>,
    pub notifications: Option<BotNotificationPolicy>,
    pub limits: Option<BotLimits>,
    pub sidebar_order: Option<Option<i64>>,
}

/// One notification to add to the inbox.
#[derive(Debug, Clone)]
pub struct NewNotification {
    pub source_kind: NotificationSourceKind,
    pub source_id: Option<String>,
    pub level: NotificationLevel,
    pub title: String,
    pub body: Option<String>,
    pub actions: Vec<NotificationAction>,
    /// The sound the app plays when it arrives; `None` is silent.
    pub sound: Option<BotNotificationTone>,
}

/// One of a bot's tracked commitments to create.
#[derive(Debug, Clone)]
pub struct NewBotItem {
    pub title: String,
    pub done_means: Option<String>,
    pub status: BotItemStatus,
    pub question: Option<BotItemQuestion>,
    pub links: Vec<BotItemLink>,
}

/// The fields an item update may change. `None` keeps a field; `Some(None)` clears one.
#[derive(Debug, Clone, Default)]
pub struct BotItemPatch {
    pub title: Option<String>,
    pub done_means: Option<Option<String>>,
    pub status: Option<BotItemStatus>,
    pub question: Option<Option<BotItemQuestion>>,
    /// Links to append; links the item already has are ignored.
    pub add_links: Vec<BotItemLink>,
}

/// How a recorded run result changed the bot's failure streak.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotFailureState {
    /// How many runs in a row have now failed.
    pub consecutive_failures: i64,
    /// True when this result reached the bot's limit and paused it.
    pub paused_now: bool,
}

fn row_to_bot(row: &SqliteRow, home_root: &Path) -> Result<Bot, CoreError> {
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let slug = match row_str(row, "slug") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let name = match row_str(row, "name") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let purpose = match row_str(row, "purpose") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let avatar: Option<BotAvatar> = match decode_opt_row(row, "avatar_json", "bot avatar") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let template_id = match row_opt_str(row, "template_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let project_ids: Vec<String> = match decode_row(row, "project_ids_json", "bot projects") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let model_selection: TaskModelSelection =
        match decode_row(row, "model_selection_json", "bot model selection") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
    let fallback: BotFallback = match decode_row(row, "fallback_json", "bot fallback") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let runtime_raw = match row_str(row, "runtime_mode") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let tools: BotTools = match decode_row(row, "tools_json", "bot tools") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let notifications: BotNotificationPolicy =
        match decode_row(row, "notification_json", "bot notification policy") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
    let limits: BotLimits = match decode_row(row, "limits_json", "bot limits") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let home_thread_id = match row_opt_str(row, "home_thread_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let first_run = match row_bool(row, "first_run") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let paused = match row_bool(row, "paused") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let disabled_reason = match row_opt_str(row, "disabled_reason") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let consecutive_failures = match row_i64(row, "consecutive_failures") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let sidebar_order = match row_opt_i64(row, "sidebar_order") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let created_at_ms = match row_i64(row, "created_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let updated_at_ms = match row_i64(row, "updated_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let home_path = home_root.join(&slug).to_string_lossy().into_owned();
    Ok(Bot {
        id,
        slug,
        name,
        purpose,
        avatar,
        template_id,
        project_ids,
        model_selection,
        fallback,
        runtime_mode: parse_runtime_mode(&runtime_raw),
        tools,
        notifications,
        limits,
        home_thread_id,
        home_path,
        first_run,
        paused,
        disabled_reason,
        consecutive_failures,
        sidebar_order,
        created_at: iso_from_ms(created_at_ms),
        updated_at: iso_from_ms(updated_at_ms),
    })
}

fn row_to_notification(row: &SqliteRow) -> Result<Notification, CoreError> {
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let source_kind_raw = match row_str(row, "source_kind") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let source_id = match row_opt_str(row, "source_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let level_raw = match row_str(row, "level") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let title = match row_str(row, "title") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let body = match row_opt_str(row, "body") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let actions: Vec<NotificationAction> =
        match decode_row(row, "actions_json", "notification actions") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
    let sound = match row_opt_str(row, "sound") {
        Ok(value) => value.and_then(|raw| parse_notification_tone(&raw)),
        Err(err) => return Err(err),
    };
    let read_at_ms = match row_opt_i64(row, "read_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let created_at_ms = match row_i64(row, "created_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(Notification {
        id,
        source_kind: parse_notification_source_kind(&source_kind_raw),
        source_id,
        level: parse_notification_level(&level_raw),
        title,
        body,
        actions,
        sound,
        read_at: read_at_ms.map(iso_from_ms),
        created_at: iso_from_ms(created_at_ms),
    })
}

fn row_to_bot_run(row: &SqliteRow) -> Result<BotRun, CoreError> {
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let bot_id = match row_str(row, "bot_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let automation_id = match row_opt_str(row, "automation_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let thread_id = match row_opt_str(row, "thread_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let subject = match row_opt_str(row, "subject") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let status_raw = match row_str(row, "status") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let summary = match row_opt_str(row, "summary") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let error = match row_opt_str(row, "error") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let agent_id = match row_opt_str(row, "agent_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let model = match row_opt_str(row, "model") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let used_backup = match row_bool(row, "used_backup") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let started_at_ms = match row_i64(row, "started_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let finished_at_ms = match row_opt_i64(row, "finished_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(BotRun {
        id,
        bot_id,
        automation_id,
        thread_id,
        subject,
        status: parse_bot_run_status(&status_raw),
        summary,
        error,
        agent_id,
        model,
        used_backup,
        started_at: iso_from_ms(started_at_ms),
        finished_at: finished_at_ms.map(iso_from_ms),
    })
}

fn row_to_bot_item(row: &SqliteRow) -> Result<BotItem, CoreError> {
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let bot_id = match row_str(row, "bot_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let number = match row_i64(row, "number") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let title = match row_str(row, "title") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let done_means = match row_opt_str(row, "done_means") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let status_raw = match row_str(row, "status") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let question: Option<BotItemQuestion> =
        match decode_opt_row(row, "question_json", "item question") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
    let links: Vec<BotItemLink> = match decode_row(row, "links_json", "item links") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let version = match row_i64(row, "version") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let created_at_ms = match row_i64(row, "created_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let updated_at_ms = match row_i64(row, "updated_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(BotItem {
        id,
        bot_id,
        number,
        title,
        done_means,
        status: parse_bot_item_status(&status_raw),
        question,
        links,
        version,
        created_at: iso_from_ms(created_at_ms),
        updated_at: iso_from_ms(updated_at_ms),
    })
}

fn row_to_bot_item_event(row: &SqliteRow) -> Result<BotItemEvent, CoreError> {
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let item_id = match row_str(row, "item_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let actor = match row_str(row, "actor") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let kind = match row_str(row, "kind") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let body = match row_opt_str(row, "body") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let created_at_ms = match row_i64(row, "created_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(BotItemEvent {
        id,
        item_id,
        actor,
        kind,
        body,
        created_at: iso_from_ms(created_at_ms),
    })
}

/// The text a link carries, used as the body of its `link` event.
fn bot_item_link_target(link: &BotItemLink) -> &str {
    match link {
        BotItemLink::Thread { thread_id } => thread_id,
        BotItemLink::Url { url } => url,
    }
}

/// Inserts one item event inside an open transaction, so a mutation and its history commit
/// together.
async fn insert_bot_item_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    item_id: &str,
    actor: &str,
    kind: &str,
    body: Option<&str>,
    now_ms: i64,
) -> Result<(), CoreError> {
    let id = Uuid::new_v4().to_string();
    if let Err(err) = sqlx::query(
        "INSERT INTO bot_item_events (id, item_id, actor, kind, body, created_at_ms) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(item_id)
    .bind(actor)
    .bind(kind)
    .bind(body)
    .bind(now_ms)
    .execute(&mut **tx)
    .await
    {
        return Err(db_err("insert bot item event", err));
    }
    Ok(())
}

impl CoreStore {
    // ---- Bots ------------------------------------------------------------------------------

    /// Creates a bot, giving it the next free slug derived from its name.
    ///
    /// # Errors
    /// `InvalidInput` when the name is empty or longer than 80 characters;
    /// `Serialization` when a settings value cannot be encoded;
    /// `Database` when the row cannot be written.
    pub async fn create_bot(&self, input: NewBot) -> Result<Bot, CoreError> {
        let name = match validate_bot_name(&input.name) {
            Ok(name) => name,
            Err(err) => return Err(err),
        };
        let avatar_json = match &input.avatar {
            Some(avatar) => match encode_json(avatar, "bot avatar") {
                Ok(json) => Some(json),
                Err(err) => return Err(err),
            },
            None => None,
        };
        let project_ids_json = match encode_json(&input.project_ids, "bot projects") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let model_selection_json = match encode_json(&input.model_selection, "bot model selection")
        {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let fallback_json = match encode_json(&input.fallback, "bot fallback") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let tools_json = match encode_json(&BotTools::default(), "bot tools") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let notification_json =
            match encode_json(&BotNotificationPolicy::default(), "bot notification policy") {
                Ok(json) => json,
                Err(err) => return Err(err),
            };
        let limits_json = match encode_json(&BotLimits::default(), "bot limits") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let agent_id = input.model_selection.resolved_agent_id();
        let bot_id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();

        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("create_bot begin", err)),
        };
        let base = bot_slug_from_name(&name);
        let mut slug = base.clone();
        let mut suffix = 2;
        loop {
            let taken =
                match sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM bots WHERE slug = ?")
                    .bind(&slug)
                    .fetch_one(&mut *tx)
                    .await
                {
                    Ok(count) => count,
                    Err(err) => return Err(db_err("create_bot slug", err)),
                };
            if taken == 0 {
                break;
            }
            // Shorten the base so `<base>-<n>` still fits the 40-character slug limit the home
            // folder enforces.
            let suffix_text = format!("-{suffix}");
            let room = 40usize.saturating_sub(suffix_text.len());
            let shortened: String = base.chars().take(room).collect();
            slug = format!("{}{suffix_text}", shortened.trim_end_matches('-'));
            suffix += 1;
        }

        if let Err(err) = sqlx::query(
            "INSERT INTO bots (id, slug, name, purpose, avatar_json, template_id, \
             project_ids_json, agent_id, model_selection_json, fallback_json, runtime_mode, \
             tools_json, notification_json, limits_json, created_at_ms, updated_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&bot_id)
        .bind(&slug)
        .bind(&name)
        .bind(&input.purpose)
        .bind(&avatar_json)
        .bind(&input.template_id)
        .bind(&project_ids_json)
        .bind(&agent_id)
        .bind(&model_selection_json)
        .bind(&fallback_json)
        .bind(runtime_mode_str(input.runtime_mode))
        .bind(&tools_json)
        .bind(&notification_json)
        .bind(&limits_json)
        .bind(now_ms)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("create_bot insert", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("create_bot commit", err));
        }
        self.get_bot(&bot_id, &input.home_root).await
    }

    /// Reads one bot; its home path is `home_root/slug`.
    ///
    /// # Errors
    /// `NotFound` when no bot has `id`.
    pub async fn get_bot(&self, id: &str, home_root: &Path) -> Result<Bot, CoreError> {
        let row_opt = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_COLUMNS} FROM bots WHERE id = ?"
        )))
        .bind(id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row_opt) => row_opt,
            Err(err) => return Err(db_err("get_bot", err)),
        };
        match row_opt {
            Some(row) => row_to_bot(&row, home_root),
            None => Err(CoreError::NotFound(format!("bot '{id}'"))),
        }
    }

    /// Every bot, in sidebar order with unplaced bots last.
    ///
    /// # Errors
    /// `Database` when the rows cannot be read.
    pub async fn list_bots(&self, home_root: &Path) -> Result<Vec<Bot>, CoreError> {
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_COLUMNS} FROM bots \
             ORDER BY sidebar_order IS NULL, sidebar_order, created_at_ms"
        )))
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_bots", err)),
        };
        rows.iter().map(|row| row_to_bot(row, home_root)).collect()
    }

    /// Applies `patch` to a bot; omitted fields keep their stored value and the slug never
    /// changes.
    ///
    /// # Errors
    /// `NotFound` when no bot has `id`; `InvalidInput` when a new name is empty or too long;
    /// `Serialization` when a settings value cannot be encoded.
    pub async fn update_bot(
        &self,
        id: &str,
        patch: BotPatch,
        home_root: &Path,
    ) -> Result<Bot, CoreError> {
        let existing = match self.get_bot(id, home_root).await {
            Ok(bot) => bot,
            Err(err) => return Err(err),
        };
        let name = match &patch.name {
            Some(name) => match validate_bot_name(name) {
                Ok(name) => name,
                Err(err) => return Err(err),
            },
            None => existing.name.clone(),
        };
        let purpose = match patch.purpose {
            Some(purpose) => purpose,
            None => existing.purpose,
        };
        let avatar = match patch.avatar {
            Some(avatar) => avatar,
            None => existing.avatar,
        };
        let project_ids = match patch.project_ids {
            Some(project_ids) => project_ids,
            None => existing.project_ids,
        };
        let model_selection = match patch.model_selection {
            Some(model_selection) => model_selection,
            None => existing.model_selection,
        };
        let fallback = match patch.fallback {
            Some(fallback) => fallback,
            None => existing.fallback,
        };
        let runtime_mode = match patch.runtime_mode {
            Some(runtime_mode) => runtime_mode,
            None => existing.runtime_mode,
        };
        let tools = match patch.tools {
            Some(tools) => tools,
            None => existing.tools,
        };
        let notifications = match patch.notifications {
            Some(notifications) => notifications,
            None => existing.notifications,
        };
        let limits = match patch.limits {
            Some(limits) => limits,
            None => existing.limits,
        };
        let sidebar_order = match patch.sidebar_order {
            Some(sidebar_order) => sidebar_order,
            None => existing.sidebar_order,
        };

        let avatar_json = match &avatar {
            Some(avatar) => match encode_json(avatar, "bot avatar") {
                Ok(json) => Some(json),
                Err(err) => return Err(err),
            },
            None => None,
        };
        let project_ids_json = match encode_json(&project_ids, "bot projects") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let model_selection_json = match encode_json(&model_selection, "bot model selection") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let fallback_json = match encode_json(&fallback, "bot fallback") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let tools_json = match encode_json(&tools, "bot tools") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let notification_json = match encode_json(&notifications, "bot notification policy") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let limits_json = match encode_json(&limits, "bot limits") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };

        match sqlx::query(
            "UPDATE bots SET name = ?, purpose = ?, avatar_json = ?, project_ids_json = ?, \
             agent_id = ?, model_selection_json = ?, fallback_json = ?, runtime_mode = ?, \
             tools_json = ?, \
             notification_json = ?, limits_json = ?, sidebar_order = ?, updated_at_ms = ? \
             WHERE id = ?",
        )
        .bind(&name)
        .bind(&purpose)
        .bind(&avatar_json)
        .bind(&project_ids_json)
        .bind(model_selection.resolved_agent_id())
        .bind(&model_selection_json)
        .bind(&fallback_json)
        .bind(runtime_mode_str(runtime_mode))
        .bind(&tools_json)
        .bind(&notification_json)
        .bind(&limits_json)
        .bind(sidebar_order)
        .bind(now_epoch_ms())
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                return Err(CoreError::NotFound(format!("bot '{id}'")));
            }
            Ok(_) => (),
            Err(err) => return Err(db_err("update_bot", err)),
        }
        self.get_bot(id, home_root).await
    }

    /// Pauses or resumes a bot. Resuming clears why it was disabled and its failure streak.
    ///
    /// # Errors
    /// `NotFound` when no bot has `id`.
    pub async fn set_bot_paused(
        &self,
        id: &str,
        paused: bool,
        home_root: &Path,
    ) -> Result<Bot, CoreError> {
        match sqlx::query(
            "UPDATE bots SET paused = ?, \
             disabled_reason = CASE WHEN ? = 0 THEN NULL ELSE disabled_reason END, \
             consecutive_failures = CASE WHEN ? = 0 THEN 0 ELSE consecutive_failures END, \
             updated_at_ms = ? WHERE id = ?",
        )
        .bind(i64::from(paused))
        .bind(i64::from(paused))
        .bind(i64::from(paused))
        .bind(now_epoch_ms())
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                return Err(CoreError::NotFound(format!("bot '{id}'")));
            }
            Ok(_) => (),
            Err(err) => return Err(db_err("set_bot_paused", err)),
        }
        self.get_bot(id, home_root).await
    }

    /// Records the bot's home chat thread.
    ///
    /// # Errors
    /// `NotFound` when no bot has `id`.
    pub async fn set_bot_home_thread(&self, id: &str, thread_id: &str) -> Result<(), CoreError> {
        match sqlx::query("UPDATE bots SET home_thread_id = ?, updated_at_ms = ? WHERE id = ?")
            .bind(thread_id)
            .bind(now_epoch_ms())
            .bind(id)
            .execute(self.db().writer())
            .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("bot '{id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_bot_home_thread", err)),
        }
    }

    /// Clears the bot's first-run flag once its first run has started.
    ///
    /// # Errors
    /// `NotFound` when no bot has `id`.
    pub async fn set_bot_first_run(&self, id: &str, first_run: bool) -> Result<(), CoreError> {
        match sqlx::query("UPDATE bots SET first_run = ?, updated_at_ms = ? WHERE id = ?")
            .bind(i64::from(first_run))
            .bind(now_epoch_ms())
            .bind(id)
            .execute(self.db().writer())
            .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("bot '{id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_bot_first_run", err)),
        }
    }

    /// Deletes a bot. Its chats survive with `bot_id` cleared by the foreign key.
    ///
    /// # Errors
    /// `NotFound` when no bot has `id`.
    pub async fn delete_bot(&self, id: &str) -> Result<(), CoreError> {
        match sqlx::query("DELETE FROM bots WHERE id = ?")
            .bind(id)
            .execute(self.db().writer())
            .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("bot '{id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("delete_bot", err)),
        }
    }

    // ---- Bot threads -----------------------------------------------------------------------

    /// Sets the text prepended once to the thread's next agent prompt.
    ///
    /// # Errors
    /// `NotFound` when no thread has `thread_id`.
    pub async fn set_thread_pending_preamble(
        &self,
        thread_id: &str,
        preamble: Option<&str>,
    ) -> Result<(), CoreError> {
        match sqlx::query("UPDATE threads SET pending_preamble = ?, updated_at_ms = ? WHERE id = ?")
            .bind(preamble)
            .bind(now_epoch_ms())
            .bind(thread_id)
            .execute(self.db().writer())
            .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("thread '{thread_id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_thread_pending_preamble", err)),
        }
    }

    /// Reads and clears the thread's pending preamble in one transaction, so only one turn
    /// ever consumes it. Blank text reads as `None`.
    ///
    /// # Errors
    /// `NotFound` when no thread has `thread_id`.
    pub async fn take_thread_pending_preamble(
        &self,
        thread_id: &str,
    ) -> Result<Option<String>, CoreError> {
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin take_thread_pending_preamble tx", err)),
        };
        let row = match sqlx::query("SELECT pending_preamble FROM threads WHERE id = ?")
            .bind(thread_id)
            .fetch_optional(&mut *tx)
            .await
        {
            Ok(Some(row)) => row,
            Ok(None) => return Err(CoreError::NotFound(format!("thread '{thread_id}'"))),
            Err(err) => return Err(db_err("read thread pending preamble", err)),
        };
        let preamble = match row_opt_str(&row, "pending_preamble") {
            Ok(preamble) => preamble,
            Err(err) => return Err(err),
        };
        if let Err(err) = sqlx::query("UPDATE threads SET pending_preamble = NULL WHERE id = ?")
            .bind(thread_id)
            .execute(&mut *tx)
            .await
        {
            return Err(db_err("clear thread pending preamble", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("commit take_thread_pending_preamble tx", err));
        }
        match preamble {
            Some(text) if !text.trim().is_empty() => Ok(Some(text)),
            _ => Ok(None),
        }
    }

    /// The bot's active chats, newest first.
    ///
    /// # Errors
    /// `Database` when the thread rows cannot be read.
    pub async fn list_bot_threads(&self, bot_id: &str) -> Result<Vec<Thread>, CoreError> {
        let rows = match sqlx::query(
            "SELECT id FROM threads WHERE bot_id = ? AND archived = 0 \
             ORDER BY updated_at_ms DESC",
        )
        .bind(bot_id)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_bot_threads", err)),
        };
        let mut threads = Vec::with_capacity(rows.len());
        for row in &rows {
            let id = match row_str(row, "id") {
                Ok(id) => id,
                Err(err) => return Err(err),
            };
            let thread = match self.get_thread(&id).await {
                Ok(thread) => thread,
                Err(err) => return Err(err),
            };
            threads.push(thread);
        }
        Ok(threads)
    }

    // ---- Bot runs --------------------------------------------------------------------------

    /// Starts a run: inserts it as `running` with `started_at_ms = now`.
    ///
    /// # Errors
    /// `Database` when the row cannot be written or read back.
    pub async fn begin_bot_run(
        &self,
        bot_id: &str,
        automation_id: Option<&str>,
        subject: Option<&str>,
    ) -> Result<BotRun, CoreError> {
        let id = Uuid::new_v4().to_string();
        if let Err(err) = sqlx::query(
            "INSERT INTO bot_runs (id, bot_id, automation_id, subject, status, started_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(bot_id)
        .bind(automation_id)
        .bind(subject)
        .bind(bot_run_status_str(BotRunStatus::Running))
        .bind(now_epoch_ms())
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("begin_bot_run", err));
        }
        self.get_bot_run(&id).await
    }

    /// Records the chat a run wrote to.
    ///
    /// # Errors
    /// `NotFound` when no run has `run_id`.
    pub async fn set_bot_run_thread(&self, run_id: &str, thread_id: &str) -> Result<(), CoreError> {
        match sqlx::query("UPDATE bot_runs SET thread_id = ? WHERE id = ?")
            .bind(thread_id)
            .bind(run_id)
            .execute(self.db().writer())
            .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("bot run '{run_id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_bot_run_thread", err)),
        }
    }

    /// Records the agent and model the run's latest turn started on, and whether it is a backup.
    ///
    /// # Errors
    /// `NotFound` when no run has `run_id`.
    pub async fn set_bot_run_model(
        &self,
        run_id: &str,
        agent_id: &str,
        model: Option<&str>,
        used_backup: bool,
    ) -> Result<(), CoreError> {
        match sqlx::query(
            "UPDATE bot_runs SET agent_id = ?, model = ?, used_backup = ? WHERE id = ?",
        )
        .bind(agent_id)
        .bind(model)
        .bind(i64::from(used_backup))
        .bind(run_id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("bot run '{run_id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_bot_run_model", err)),
        }
    }

    /// Finishes a run, keeping at most 1000 characters of summary and 2000 of error.
    ///
    /// # Errors
    /// `NotFound` when no run has `run_id`; `Database` when the row cannot be written or read
    /// back.
    pub async fn finish_bot_run(
        &self,
        run_id: &str,
        status: BotRunStatus,
        summary: Option<&str>,
        error: Option<&str>,
    ) -> Result<BotRun, CoreError> {
        let summary = summary.map(|text| truncate_chars(text, 1000));
        let error = error.map(|text| truncate_chars(text, 2000));
        match sqlx::query(
            "UPDATE bot_runs SET status = ?, summary = ?, error = ?, finished_at_ms = ? \
             WHERE id = ?",
        )
        .bind(bot_run_status_str(status))
        .bind(summary)
        .bind(error)
        .bind(now_epoch_ms())
        .bind(run_id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                return Err(CoreError::NotFound(format!("bot run '{run_id}'")));
            }
            Ok(_) => (),
            Err(err) => return Err(db_err("finish_bot_run", err)),
        }
        self.get_bot_run(run_id).await
    }

    /// Reads one run.
    ///
    /// # Errors
    /// `NotFound` when no run has `run_id`.
    pub async fn get_bot_run(&self, run_id: &str) -> Result<BotRun, CoreError> {
        let row_opt = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_RUN_COLUMNS} FROM bot_runs WHERE id = ?"
        )))
        .bind(run_id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row_opt) => row_opt,
            Err(err) => return Err(db_err("get_bot_run", err)),
        };
        match row_opt {
            Some(row) => row_to_bot_run(&row),
            None => Err(CoreError::NotFound(format!("bot run '{run_id}'"))),
        }
    }

    /// A bot's runs, newest first, at most `limit` (clamped to 1..=200).
    ///
    /// # Errors
    /// `Database` when the rows cannot be read.
    pub async fn list_bot_runs(&self, bot_id: &str, limit: i64) -> Result<Vec<BotRun>, CoreError> {
        let limit = limit.clamp(1, 200);
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_RUN_COLUMNS} FROM bot_runs WHERE bot_id = ? \
             ORDER BY started_at_ms DESC, rowid DESC LIMIT ?"
        )))
        .bind(bot_id)
        .bind(limit)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_bot_runs", err)),
        };
        rows.iter().map(row_to_bot_run).collect()
    }

    /// How many of a bot's runs are queued or running.
    ///
    /// # Errors
    /// `Database` when the count cannot be read.
    pub async fn count_running_bot_runs(&self, bot_id: &str) -> Result<i64, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM bot_runs WHERE bot_id = ? AND status IN (?, ?)",
        )
        .bind(bot_id)
        .bind(bot_run_status_str(BotRunStatus::Queued))
        .bind(bot_run_status_str(BotRunStatus::Running))
        .fetch_one(self.db().reader())
        .await
        {
            Ok(count) => Ok(count),
            Err(err) => Err(db_err("count_running_bot_runs", err)),
        }
    }

    /// How many of a bot's runs started at or after `since_ms`.
    ///
    /// # Errors
    /// `Database` when the count cannot be read.
    pub async fn count_bot_runs_since(
        &self,
        bot_id: &str,
        since_ms: i64,
    ) -> Result<i64, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM bot_runs WHERE bot_id = ? AND started_at_ms >= ?",
        )
        .bind(bot_id)
        .bind(since_ms)
        .fetch_one(self.db().reader())
        .await
        {
            Ok(count) => Ok(count),
            Err(err) => Err(db_err("count_bot_runs_since", err)),
        }
    }

    /// Records how a run ended: a success clears the bot's failure streak, a failure extends
    /// it and pauses the bot when it reaches the bot's limit.
    ///
    /// # Errors
    /// `NotFound` when no bot has `bot_id`; `Serialization` when the limits cannot be decoded;
    /// `Database` when the bot row cannot be read or written.
    pub async fn record_bot_run_result(
        &self,
        bot_id: &str,
        failed: bool,
    ) -> Result<BotFailureState, CoreError> {
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("record_bot_run_result begin", err)),
        };
        let row = match sqlx::query(
            "SELECT consecutive_failures, paused, limits_json FROM bots WHERE id = ?",
        )
        .bind(bot_id)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(Some(row)) => row,
            Ok(None) => return Err(CoreError::NotFound(format!("bot '{bot_id}'"))),
            Err(err) => return Err(db_err("record_bot_run_result read", err)),
        };
        let failures = match row_i64(&row, "consecutive_failures") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let paused = match row_bool(&row, "paused") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let limits: BotLimits = match decode_row(&row, "limits_json", "bot limits") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };

        if !failed {
            if let Err(err) = sqlx::query(
                "UPDATE bots SET consecutive_failures = 0, updated_at_ms = ? WHERE id = ?",
            )
            .bind(now_epoch_ms())
            .bind(bot_id)
            .execute(&mut *tx)
            .await
            {
                return Err(db_err("record_bot_run_result reset", err));
            }
            if let Err(err) = tx.commit().await {
                return Err(db_err("record_bot_run_result commit", err));
            }
            return Ok(BotFailureState {
                consecutive_failures: 0,
                paused_now: false,
            });
        }

        let streak = failures + 1;
        let limit = limits.stop_after_consecutive_failures;
        let pause = limit > 0 && streak >= limit && !paused;
        let result = if pause {
            let reason = format!("Paused after {streak} failed runs in a row.");
            sqlx::query(
                "UPDATE bots SET consecutive_failures = ?, paused = 1, disabled_reason = ?, \
                 updated_at_ms = ? WHERE id = ?",
            )
            .bind(streak)
            .bind(&reason)
            .bind(now_epoch_ms())
            .bind(bot_id)
            .execute(&mut *tx)
            .await
        } else {
            sqlx::query("UPDATE bots SET consecutive_failures = ?, updated_at_ms = ? WHERE id = ?")
                .bind(streak)
                .bind(now_epoch_ms())
                .bind(bot_id)
                .execute(&mut *tx)
                .await
        };
        if let Err(err) = result {
            return Err(db_err("record_bot_run_result write", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("record_bot_run_result commit", err));
        }
        Ok(BotFailureState {
            consecutive_failures: streak,
            paused_now: pause,
        })
    }

    /// Fails every run a crash left queued or running. Returns how many were failed.
    ///
    /// # Errors
    /// `Database` when the rows cannot be written.
    pub async fn reconcile_bot_runs(&self) -> Result<u64, CoreError> {
        let now_ms = now_epoch_ms();
        match sqlx::query(
            "UPDATE bot_runs SET status = ?, error = ?, finished_at_ms = ? \
             WHERE status IN (?, ?)",
        )
        .bind(bot_run_status_str(BotRunStatus::Failed))
        .bind("KingsCode restarted during this run.")
        .bind(now_ms)
        .bind(bot_run_status_str(BotRunStatus::Queued))
        .bind(bot_run_status_str(BotRunStatus::Running))
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected()),
            Err(err) => Err(db_err("reconcile_bot_runs", err)),
        }
    }

    // ---- Bot items -------------------------------------------------------------------------

    /// Creates an item, numbered after the bot's existing ones.
    ///
    /// The numbering, the insert and the opening `status` event share one transaction, so two
    /// runs creating items at once cannot hand out the same number.
    ///
    /// # Errors
    /// `InvalidInput` when a field breaks the item rules; `Serialization` when a value cannot be
    /// encoded; `Database` when the rows cannot be written or read back.
    pub async fn create_bot_item(
        &self,
        bot_id: &str,
        input: NewBotItem,
        actor: &str,
    ) -> Result<BotItem, CoreError> {
        let NewBotItem {
            title,
            done_means,
            status,
            question,
            links,
        } = input;
        let title = match validate_item_title(&title) {
            Ok(title) => title,
            Err(err) => return Err(err),
        };
        let done_means = match normalize_done_means(done_means) {
            Ok(done_means) => done_means,
            Err(err) => return Err(err),
        };
        let (status, question) = match normalize_item_state(status, question) {
            Ok(state) => state,
            Err(err) => return Err(err),
        };
        let links = match normalize_item_links(links) {
            Ok(links) => links,
            Err(err) => return Err(err),
        };
        let question_json = match &question {
            Some(question) => match encode_json(question, "item question") {
                Ok(json) => Some(json),
                Err(err) => return Err(err),
            },
            None => None,
        };
        let links_json = match encode_json(&links, "item links") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let item_id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();

        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("create_bot_item begin", err)),
        };
        let number = match sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(MAX(number), 0) + 1 FROM bot_items WHERE bot_id = ?",
        )
        .bind(bot_id)
        .fetch_one(&mut *tx)
        .await
        {
            Ok(number) => number,
            Err(err) => return Err(db_err("create_bot_item number", err)),
        };
        if let Err(err) = sqlx::query(
            "INSERT INTO bot_items (id, bot_id, number, title, done_means, status, question_json, \
             links_json, version, created_at_ms, updated_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&item_id)
        .bind(bot_id)
        .bind(number)
        .bind(&title)
        .bind(&done_means)
        .bind(bot_item_status_str(status))
        .bind(&question_json)
        .bind(&links_json)
        .bind(1_i64)
        .bind(now_ms)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("create_bot_item insert", err));
        }
        if let Err(err) = insert_bot_item_event(
            &mut tx,
            &item_id,
            actor,
            "status",
            Some(bot_item_status_str(status)),
            now_ms,
        )
        .await
        {
            return Err(err);
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("create_bot_item commit", err));
        }
        self.get_bot_item(&item_id).await
    }

    /// Applies `patch` to an item; omitted fields keep their stored value.
    ///
    /// A question and the `NeedsYou` status always move together, so a status move away from
    /// `NeedsYou` clears the question and asking a new one forces `NeedsYou`. Every update bumps
    /// the version, which a caller can pin with `expected_version`.
    ///
    /// # Errors
    /// `NotFound` when no item has `item_id`; `InvalidInput` when the patch breaks the item
    /// rules or `expected_version` is stale; `Serialization` when a value cannot be encoded;
    /// `Database` when the rows cannot be written or read back.
    pub async fn update_bot_item(
        &self,
        item_id: &str,
        patch: BotItemPatch,
        expected_version: Option<i64>,
        actor: &str,
    ) -> Result<BotItem, CoreError> {
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("update_bot_item begin", err)),
        };
        let row_opt = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_ITEM_COLUMNS} FROM bot_items WHERE id = ?"
        )))
        .bind(item_id)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(row_opt) => row_opt,
            Err(err) => return Err(db_err("update_bot_item read", err)),
        };
        let existing = match row_opt {
            Some(row) => match row_to_bot_item(&row) {
                Ok(item) => item,
                Err(err) => return Err(err),
            },
            None => return Err(CoreError::NotFound(format!("bot item '{item_id}'"))),
        };
        if let Some(expected) = expected_version
            && expected != existing.version
        {
            return Err(CoreError::InvalidInput(
                "the item changed; read it again".to_string(),
            ));
        }

        let title = match patch.title {
            Some(title) => match validate_item_title(&title) {
                Ok(title) => title,
                Err(err) => return Err(err),
            },
            None => existing.title.clone(),
        };
        let done_means = match patch.done_means {
            Some(done_means) => match normalize_done_means(done_means) {
                Ok(done_means) => done_means,
                Err(err) => return Err(err),
            },
            None => existing.done_means.clone(),
        };
        let status = match patch.status {
            Some(status) => status,
            None => existing.status,
        };
        let question = match patch.question {
            Some(question) => question,
            None => existing.question.clone(),
        };
        // A move out of `NeedsYou` answers nothing, so the question goes with the status.
        let question = match patch.status {
            Some(status) if status != BotItemStatus::NeedsYou => None,
            _ => question,
        };
        let (status, question) = match normalize_item_state(status, question) {
            Ok(state) => state,
            Err(err) => return Err(err),
        };

        let requested_links = match normalize_item_links(patch.add_links) {
            Ok(links) => links,
            Err(err) => return Err(err),
        };
        let mut new_links = Vec::new();
        for link in requested_links {
            if !existing.links.contains(&link) {
                new_links.push(link);
            }
        }
        if existing.links.len() + new_links.len() > BOT_ITEM_LINK_LIMIT {
            return Err(CoreError::InvalidInput(format!(
                "an item carries at most {BOT_ITEM_LINK_LIMIT} links"
            )));
        }
        let mut links = existing.links.clone();
        links.extend(new_links.iter().cloned());

        let question_json = match &question {
            Some(question) => match encode_json(question, "item question") {
                Ok(json) => Some(json),
                Err(err) => return Err(err),
            },
            None => None,
        };
        let links_json = match encode_json(&links, "item links") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let version = existing.version + 1;
        let now_ms = now_epoch_ms();

        if let Err(err) = sqlx::query(
            "UPDATE bot_items SET title = ?, done_means = ?, status = ?, question_json = ?, \
             links_json = ?, version = ?, updated_at_ms = ? WHERE id = ?",
        )
        .bind(&title)
        .bind(&done_means)
        .bind(bot_item_status_str(status))
        .bind(&question_json)
        .bind(&links_json)
        .bind(version)
        .bind(now_ms)
        .bind(item_id)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("update_bot_item update", err));
        }
        if status != existing.status
            && let Err(err) = insert_bot_item_event(
                &mut tx,
                item_id,
                actor,
                "status",
                Some(bot_item_status_str(status)),
                now_ms,
            )
            .await
        {
            return Err(err);
        }
        for link in &new_links {
            if let Err(err) = insert_bot_item_event(
                &mut tx,
                item_id,
                actor,
                "link",
                Some(bot_item_link_target(link)),
                now_ms,
            )
            .await
            {
                return Err(err);
            }
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("update_bot_item commit", err));
        }
        self.get_bot_item(item_id).await
    }

    /// Appends one event to an item's history, keeping at most 4000 characters of body.
    ///
    /// # Errors
    /// `NotFound` when no item has `item_id`; `Database` when the row cannot be written or read
    /// back.
    pub async fn add_bot_item_event(
        &self,
        item_id: &str,
        actor: &str,
        kind: &str,
        body: Option<&str>,
    ) -> Result<BotItemEvent, CoreError> {
        if let Err(err) = self.get_bot_item(item_id).await {
            return Err(err);
        }
        let body = body.map(|text| truncate_chars(text, 4000).to_string());
        let id = Uuid::new_v4().to_string();
        if let Err(err) = sqlx::query(
            "INSERT INTO bot_item_events (id, item_id, actor, kind, body, created_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(item_id)
        .bind(actor)
        .bind(kind)
        .bind(&body)
        .bind(now_epoch_ms())
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("add_bot_item_event", err));
        }
        self.get_bot_item_event(&id).await
    }

    /// Reads one item.
    ///
    /// # Errors
    /// `NotFound` when no item has `item_id`.
    pub async fn get_bot_item(&self, item_id: &str) -> Result<BotItem, CoreError> {
        let row_opt = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_ITEM_COLUMNS} FROM bot_items WHERE id = ?"
        )))
        .bind(item_id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row_opt) => row_opt,
            Err(err) => return Err(db_err("get_bot_item", err)),
        };
        match row_opt {
            Some(row) => row_to_bot_item(&row),
            None => Err(CoreError::NotFound(format!("bot item '{item_id}'"))),
        }
    }

    /// Reads one of a bot's items by its `number`.
    ///
    /// # Errors
    /// `NotFound` when the bot has no item with that number.
    pub async fn get_bot_item_by_number(
        &self,
        bot_id: &str,
        number: i64,
    ) -> Result<BotItem, CoreError> {
        let row_opt = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_ITEM_COLUMNS} FROM bot_items WHERE bot_id = ? AND number = ?"
        )))
        .bind(bot_id)
        .bind(number)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row_opt) => row_opt,
            Err(err) => return Err(db_err("get_bot_item_by_number", err)),
        };
        match row_opt {
            Some(row) => row_to_bot_item(&row),
            None => Err(CoreError::NotFound(format!(
                "bot item #{number} of bot '{bot_id}'"
            ))),
        }
    }

    /// A bot's items: the ones needing the user first, then the rest by how recently they
    /// changed. Closed items come last and only when `include_closed` is set.
    ///
    /// # Errors
    /// `Database` when the rows cannot be read.
    pub async fn list_bot_items(
        &self,
        bot_id: &str,
        include_closed: bool,
    ) -> Result<Vec<BotItem>, CoreError> {
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_ITEM_COLUMNS} FROM bot_items WHERE bot_id = ? \
             AND (? = 1 OR status NOT IN ('done', 'canceled')) \
             ORDER BY CASE status \
                 WHEN 'needs_you' THEN 0 \
                 WHEN 'working' THEN 1 \
                 WHEN 'waiting' THEN 2 \
                 WHEN 'planned' THEN 3 \
                 ELSE 4 END, \
             updated_at_ms DESC, rowid DESC"
        )))
        .bind(bot_id)
        .bind(i64::from(include_closed))
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_bot_items", err)),
        };
        rows.iter().map(row_to_bot_item).collect()
    }

    /// An item's events, oldest first.
    ///
    /// # Errors
    /// `Database` when the rows cannot be read.
    pub async fn list_bot_item_events(
        &self,
        item_id: &str,
    ) -> Result<Vec<BotItemEvent>, CoreError> {
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_ITEM_EVENT_COLUMNS} FROM bot_item_events WHERE item_id = ? \
             ORDER BY created_at_ms, rowid"
        )))
        .bind(item_id)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_bot_item_events", err)),
        };
        rows.iter().map(row_to_bot_item_event).collect()
    }

    /// How many of a bot's items are waiting on the user.
    ///
    /// # Errors
    /// `Database` when the count cannot be read.
    pub async fn count_bot_items_needing_you(&self, bot_id: &str) -> Result<i64, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM bot_items WHERE bot_id = ? AND status = ?",
        )
        .bind(bot_id)
        .bind(bot_item_status_str(BotItemStatus::NeedsYou))
        .fetch_one(self.db().reader())
        .await
        {
            Ok(count) => Ok(count),
            Err(err) => Err(db_err("count_bot_items_needing_you", err)),
        }
    }

    /// Reads one event.
    ///
    /// # Errors
    /// `NotFound` when no event has `event_id`.
    async fn get_bot_item_event(&self, event_id: &str) -> Result<BotItemEvent, CoreError> {
        let row_opt = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {BOT_ITEM_EVENT_COLUMNS} FROM bot_item_events WHERE id = ?"
        )))
        .bind(event_id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row_opt) => row_opt,
            Err(err) => return Err(db_err("get_bot_item_event", err)),
        };
        match row_opt {
            Some(row) => row_to_bot_item_event(&row),
            None => Err(CoreError::NotFound(format!("bot item event '{event_id}'"))),
        }
    }

    // ---- Notifications ---------------------------------------------------------------------

    /// Adds a notification to the inbox and prunes the oldest past the keep limit.
    ///
    /// # Errors
    /// `InvalidInput` when the title is blank; `Serialization` when the actions cannot be
    /// encoded; `Database` when the row cannot be written.
    pub async fn create_notification(
        &self,
        input: NewNotification,
    ) -> Result<Notification, CoreError> {
        let NewNotification {
            source_kind,
            source_id,
            level,
            title,
            body,
            actions,
            sound,
        } = input;
        let title = title.trim();
        if title.is_empty() {
            return Err(CoreError::InvalidInput(
                "notification title cannot be empty".to_string(),
            ));
        }
        let title = truncate_chars(title, 200);
        let body = body.map(|body| truncate_chars(&body, 4000).to_string());
        let actions_json = match encode_json(&actions, "notification actions") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let id = Uuid::new_v4().to_string();
        if let Err(err) = sqlx::query(
            "INSERT INTO notifications (id, source_kind, source_id, level, title, body, \
             actions_json, sound, created_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(notification_source_kind_str(source_kind))
        .bind(&source_id)
        .bind(notification_level_str(level))
        .bind(title)
        .bind(&body)
        .bind(&actions_json)
        .bind(sound.map(notification_tone_str))
        .bind(now_epoch_ms())
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("create_notification", err));
        }
        if let Err(err) = self.prune_notifications(NOTIFICATION_KEEP).await {
            return Err(err);
        }
        self.get_notification(&id).await
    }

    /// The newest notifications, at most `limit`.
    ///
    /// # Errors
    /// `Database` when the rows cannot be read.
    pub async fn list_notifications(&self, limit: i64) -> Result<Vec<Notification>, CoreError> {
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {NOTIFICATION_COLUMNS} FROM notifications \
             ORDER BY created_at_ms DESC, rowid DESC LIMIT ?"
        )))
        .bind(limit)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_notifications", err)),
        };
        rows.iter().map(row_to_notification).collect()
    }

    /// How many notifications are unread.
    ///
    /// # Errors
    /// `Database` when the count cannot be read.
    pub async fn unread_notification_count(&self) -> Result<i64, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM notifications WHERE read_at_ms IS NULL",
        )
        .fetch_one(self.db().reader())
        .await
        {
            Ok(count) => Ok(count),
            Err(err) => Err(db_err("unread_notification_count", err)),
        }
    }

    /// Marks the given notifications read, or every unread one when `ids` is empty. Returns
    /// the remaining unread count.
    ///
    /// # Errors
    /// `Database` when the rows cannot be written or counted.
    pub async fn mark_notifications_read(&self, ids: &[String]) -> Result<i64, CoreError> {
        let now_ms = now_epoch_ms();
        let result = if ids.is_empty() {
            sqlx::query("UPDATE notifications SET read_at_ms = ? WHERE read_at_ms IS NULL")
                .bind(now_ms)
                .execute(self.db().writer())
                .await
        } else {
            let placeholders = vec!["?"; ids.len()].join(", ");
            let sql = format!(
                "UPDATE notifications SET read_at_ms = ? \
                 WHERE read_at_ms IS NULL AND id IN ({placeholders})"
            );
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(now_ms);
            for id in ids {
                query = query.bind(id);
            }
            query.execute(self.db().writer()).await
        };
        if let Err(err) = result {
            return Err(db_err("mark_notifications_read", err));
        }
        self.unread_notification_count().await
    }

    /// Reads one notification.
    ///
    /// # Errors
    /// `NotFound` when no notification has `id`.
    pub async fn get_notification(&self, id: &str) -> Result<Notification, CoreError> {
        let row_opt = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {NOTIFICATION_COLUMNS} FROM notifications WHERE id = ?"
        )))
        .bind(id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row_opt) => row_opt,
            Err(err) => return Err(db_err("get_notification", err)),
        };
        match row_opt {
            Some(row) => row_to_notification(&row),
            None => Err(CoreError::NotFound(format!("notification '{id}'"))),
        }
    }

    /// Deletes every notification but the newest `keep`. Returns how many were deleted.
    ///
    /// # Errors
    /// `Database` when the rows cannot be deleted.
    pub async fn prune_notifications(&self, keep: i64) -> Result<u64, CoreError> {
        match sqlx::query(
            "DELETE FROM notifications WHERE id NOT IN \
             (SELECT id FROM notifications ORDER BY created_at_ms DESC, rowid DESC LIMIT ?)",
        )
        .bind(keep)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected()),
            Err(err) => Err(db_err("prune_notifications", err)),
        }
    }
}
