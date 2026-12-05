//! Persistence for bots and the notification inbox they and automations write to.
//!
//! A bot's home folder is not stored: the row keeps the slug, and the path is computed from
//! the caller's `home_root` on every read, so moving the data directory moves every bot home.

use std::path::{Path, PathBuf};

use kingscode_protocol::{
    Bot, BotAvatar, BotLimits, BotNotificationPolicy, BotRun, BotRunStatus, BotTools, Notification,
    NotificationAction, NotificationLevel, NotificationSourceKind, RuntimeMode, TaskModelSelection,
    Thread,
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
    model_selection_json, runtime_mode, tools_json, notification_json, limits_json, \
    home_thread_id, first_run, paused, disabled_reason, consecutive_failures, sidebar_order, \
    created_at_ms, updated_at_ms";

/// Columns `row_to_notification` reads, in `SELECT` order.
const NOTIFICATION_COLUMNS: &str = "id, source_kind, source_id, level, title, body, actions_json, \
    read_at_ms, created_at_ms";

/// Columns `row_to_bot_run` reads, in `SELECT` order.
const BOT_RUN_COLUMNS: &str = "id, bot_id, automation_id, thread_id, subject, status, summary, \
    error, started_at_ms, finished_at_ms";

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
    /// Empty means every project.
    pub project_ids: Vec<String>,
    pub model_selection: TaskModelSelection,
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
        started_at: iso_from_ms(started_at_ms),
        finished_at: finished_at_ms.map(iso_from_ms),
    })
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
            "INSERT INTO bots (id, slug, name, purpose, avatar_json, project_ids_json, agent_id, \
             model_selection_json, runtime_mode, tools_json, notification_json, limits_json, \
             created_at_ms, updated_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&bot_id)
        .bind(&slug)
        .bind(&name)
        .bind(&input.purpose)
        .bind(&avatar_json)
        .bind(&project_ids_json)
        .bind(&agent_id)
        .bind(&model_selection_json)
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
        let row_opt = match sqlx::query(&format!("SELECT {BOT_COLUMNS} FROM bots WHERE id = ?"))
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
        let rows = match sqlx::query(&format!(
            "SELECT {BOT_COLUMNS} FROM bots \
             ORDER BY sidebar_order IS NULL, sidebar_order, created_at_ms"
        ))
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
             agent_id = ?, model_selection_json = ?, runtime_mode = ?, tools_json = ?, \
             notification_json = ?, limits_json = ?, sidebar_order = ?, updated_at_ms = ? \
             WHERE id = ?",
        )
        .bind(&name)
        .bind(&purpose)
        .bind(&avatar_json)
        .bind(&project_ids_json)
        .bind(model_selection.resolved_agent_id())
        .bind(&model_selection_json)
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
        let row_opt = match sqlx::query(&format!(
            "SELECT {BOT_RUN_COLUMNS} FROM bot_runs WHERE id = ?"
        ))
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
        let rows = match sqlx::query(&format!(
            "SELECT {BOT_RUN_COLUMNS} FROM bot_runs WHERE bot_id = ? \
             ORDER BY started_at_ms DESC, rowid DESC LIMIT ?"
        ))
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
             actions_json, created_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(notification_source_kind_str(source_kind))
        .bind(&source_id)
        .bind(notification_level_str(level))
        .bind(title)
        .bind(&body)
        .bind(&actions_json)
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
        let rows = match sqlx::query(&format!(
            "SELECT {NOTIFICATION_COLUMNS} FROM notifications \
             ORDER BY created_at_ms DESC, rowid DESC LIMIT ?"
        ))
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
            let mut query = sqlx::query(&sql).bind(now_ms);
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
        let row_opt = match sqlx::query(&format!(
            "SELECT {NOTIFICATION_COLUMNS} FROM notifications WHERE id = ?"
        ))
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
