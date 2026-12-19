//! Core persistence operations, transactional durable event logging,
//! race-free `thread.subscribe`, and idempotent approval resolution.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kingscode_protocol::{
    AcpAgentConfig, AgentConfigValue, AppSettings, ApprovalDecision, ApprovalRuleCandidate,
    ApprovalRuleDecision, ApprovalRuleRecord, ApprovalRulesUpsertParams, ApprovalStatus,
    CheckpointFileSummary, ContextBreakdown, DurableEvent, EphemeralDelta, InteractionMode,
    PendingApproval, PendingRequestKind, PendingUserInput, Project, ProjectAddParams,
    ProjectTrackedFolder, ProjectUpdateParams, ProviderKind, RuntimeMode, Thread,
    ThreadCreateParams, ThreadEventRecord, ThreadHistoryPageResult, ThreadSearchMatch,
    ThreadSearchMessagesParams, ThreadSearchMessagesResult, ThreadStatus, ThreadSubagentMeta,
    ThreadSubscribeResult, ThreadToolOutputResult, Turn, TurnStatus, UserInputAction,
    UserInputStatus, WorkspaceMode,
};
use sqlx::{Row, Sqlite, Transaction, sqlite::SqliteRow};
use tokio::process::Command;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::bus::{EventBus, GlobalBroadcastItem, ThreadBroadcastItem};
use crate::db::CoreDb;
use crate::rules::{
    ApprovalRule, PermissionSubject, RuleDecision, RuleSubject, RuleVerdict, evaluate_rules,
    validate_rule_pattern,
};
use crate::{CoreError, PeerThreadOrigin};

/// Columns `row_to_project` reads, in `SELECT` order.
const PROJECT_COLUMNS: &str = "id, name, root_path, default_branch, setup_script, \
                               trust_claude_settings, created_at_ms, updated_at_ms, \
                               favicon_path, project_icon_json, tracked_folders_json, \
                               env_vars_json";

/// Columns `row_to_turn` reads, in `SELECT` order.
const TURN_COLUMNS: &str = "id, thread_id, turn_index, status, head_sha, pre_turn_commit_sha, \
                            pre_turn_index_sha, pre_turn_ref, post_turn_commit_sha, post_turn_ref, \
                            input_tokens, output_tokens, context_used_tokens, \
                            context_window_tokens, cost_usd, started_at_ms, finished_at_ms, \
                            checkpoint_status, checkpoint_warning, checkpoint_files_json";

/// Columns `row_to_approval_rule` reads, in `SELECT` order.
const APPROVAL_RULE_COLUMNS: &str =
    "id, project_id, provider_agent_id, tool_kind, pattern, decision, created_at_ms";

/// Result of resolving a pending approval atomically.
#[derive(Debug, Clone)]
pub struct ApprovalResolution {
    pub approval: PendingApproval,
    pub already_resolved: bool,
}

/// Result of resolving a pending user-input prompt atomically.
#[derive(Debug, Clone)]
pub struct UserInputResolution {
    pub user_input: PendingUserInput,
    pub already_resolved: bool,
}

/// Live subscription bundle returned by `CoreStore::subscribe_thread`.
pub struct ThreadSubscription {
    pub initial: ThreadSubscribeResult,
    pub live_rx: broadcast::Receiver<ThreadBroadcastItem>,
}

/// Tracked OS process row stored in SQLite `processes`.
#[derive(Debug, Clone)]
pub struct TrackedProcess {
    pub id: String,
    pub thread_id: Option<String>,
    pub kind: String,
    pub pgid: i64,
    pub leader_pid: i64,
    pub leader_start_time: i64,
    pub started_at_ms: i64,
}

/// Latest turn inside the compaction window, awaiting provider and instance policy checks.
pub struct IdleCompactionCandidate {
    pub thread_id: String,
    pub turn_id: String,
    pub provider: ProviderKind,
    pub provider_agent_id: String,
}

/// Central database + event bus store shared across daemon handlers and agent actors.
#[derive(Clone)]
pub struct CoreStore {
    db: CoreDb,
    bus: Arc<EventBus>,
}

const MAX_AGENT_ENV_VARS: usize = 64;
const MAX_AGENT_ENV_NAME_LEN: usize = 128;
const MAX_AGENT_ENV_VALUE_BYTES: usize = 32 * 1024;

/// Rejects agent environment variables a process could not be started with, or that are
/// unreasonably large. Messages never repeat names or values, which may hold secrets.
fn validate_agent_env(agents: &[AcpAgentConfig]) -> Result<(), String> {
    for agent in agents {
        if agent.env.len() > MAX_AGENT_ENV_VARS {
            return Err(format!(
                "agent '{}' has more than {MAX_AGENT_ENV_VARS} environment variables",
                agent.id
            ));
        }
        let mut names = HashSet::new();
        for (index, var) in agent.env.iter().enumerate() {
            let problem = if var.name.is_empty()
                || var.name.len() > MAX_AGENT_ENV_NAME_LEN
                || var.name.starts_with(|ch: char| ch.is_ascii_digit())
                || !var
                    .name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                "needs a name of letters, digits and '_', not starting with a digit, \
                 of at most 128 characters"
            } else if !names.insert(var.name.as_str()) {
                "repeats an earlier name"
            } else if var.value.len() > MAX_AGENT_ENV_VALUE_BYTES {
                "has a value over 32 KiB"
            } else if var.value.contains('\0') {
                "has a value containing a NUL byte"
            } else {
                continue;
            };
            return Err(format!(
                "agent '{}' environment variable {} {problem}",
                agent.id,
                index + 1
            ));
        }
    }
    Ok(())
}

fn utf8_preview(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    match text.get(..end) {
        Some(slice) => slice,
        None => "",
    }
}

pub(crate) fn now_epoch_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(dur) => match i64::try_from(dur.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

pub(crate) fn db_err(context: &str, err: sqlx::Error) -> CoreError {
    if matches!(err, sqlx::Error::PoolTimedOut) {
        tracing::error!(
            context,
            "timed out waiting for a database connection; another operation is holding it"
        );
        return CoreError::Database(format!(
            "{context}: the database is busy (timed out waiting for a connection)"
        ));
    }
    CoreError::Database(format!("{context}: {err}"))
}

pub(crate) fn row_str(row: &SqliteRow, col: &str) -> Result<String, CoreError> {
    match row.try_get::<String, _>(col) {
        Ok(val) => Ok(val),
        Err(err) => Err(db_err(col, err)),
    }
}

pub(crate) fn row_opt_str(row: &SqliteRow, col: &str) -> Result<Option<String>, CoreError> {
    match row.try_get::<Option<String>, _>(col) {
        Ok(val) => Ok(val),
        Err(err) => Err(db_err(col, err)),
    }
}

pub(crate) fn row_i64(row: &SqliteRow, col: &str) -> Result<i64, CoreError> {
    match row.try_get::<i64, _>(col) {
        Ok(val) => Ok(val),
        Err(err) => Err(db_err(col, err)),
    }
}

pub(crate) fn row_opt_i64(row: &SqliteRow, col: &str) -> Result<Option<i64>, CoreError> {
    match row.try_get::<Option<i64>, _>(col) {
        Ok(val) => Ok(val),
        Err(err) => Err(db_err(col, err)),
    }
}

fn row_opt_f64(row: &SqliteRow, col: &str) -> Result<Option<f64>, CoreError> {
    match row.try_get::<Option<f64>, _>(col) {
        Ok(val) => Ok(val),
        Err(err) => Err(db_err(col, err)),
    }
}

fn parse_provider(raw: &str) -> Result<ProviderKind, CoreError> {
    match raw {
        "acp" => Ok(ProviderKind::Acp),
        "claude_code" => Ok(ProviderKind::ClaudeCode),
        "subq" => Ok(ProviderKind::Subq),
        other => Err(CoreError::InvalidState(format!(
            "unknown provider '{other}'"
        ))),
    }
}

fn provider_str(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Acp => "acp",
        ProviderKind::ClaudeCode => "claude_code",
        ProviderKind::Subq => "subq",
    }
}

fn parse_workspace_mode(raw: &str) -> Result<WorkspaceMode, CoreError> {
    match raw {
        "local" => Ok(WorkspaceMode::Local),
        "worktree" => Ok(WorkspaceMode::Worktree),
        other => Err(CoreError::InvalidState(format!(
            "unknown workspace_mode '{other}'"
        ))),
    }
}

fn workspace_mode_str(mode: WorkspaceMode) -> &'static str {
    match mode {
        WorkspaceMode::Local => "local",
        WorkspaceMode::Worktree => "worktree",
    }
}

pub(crate) fn parse_runtime_mode(raw: &str) -> Result<RuntimeMode, CoreError> {
    match raw {
        "approval-required" => Ok(RuntimeMode::ApprovalRequired),
        "auto-accept-edits" => Ok(RuntimeMode::AutoAcceptEdits),
        "auto" => Ok(RuntimeMode::Auto),
        "full-access" => Ok(RuntimeMode::FullAccess),
        other => Err(CoreError::InvalidState(format!(
            "unknown runtime_mode '{other}'"
        ))),
    }
}

pub(crate) fn runtime_mode_str(mode: RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::ApprovalRequired => "approval-required",
        RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
    }
}

fn runtime_mode_rank(mode: RuntimeMode) -> i64 {
    match mode {
        RuntimeMode::ApprovalRequired => 1,
        RuntimeMode::AutoAcceptEdits => 2,
        RuntimeMode::Auto => 3,
        RuntimeMode::FullAccess => 4,
    }
}

fn parse_interaction_mode(raw: &str) -> Result<InteractionMode, CoreError> {
    match raw {
        "default" => Ok(InteractionMode::Default),
        "plan" => Ok(InteractionMode::Plan),
        other => Err(CoreError::InvalidState(format!(
            "unknown interaction_mode '{other}'"
        ))),
    }
}

fn interaction_mode_str(mode: InteractionMode) -> &'static str {
    match mode {
        InteractionMode::Default => "default",
        InteractionMode::Plan => "plan",
    }
}

fn parse_thread_status(raw: &str) -> Result<ThreadStatus, CoreError> {
    match raw {
        "idle" => Ok(ThreadStatus::Idle),
        "setup_running" => Ok(ThreadStatus::SetupRunning),
        "setup_failed" => Ok(ThreadStatus::SetupFailed),
        "running" => Ok(ThreadStatus::Running),
        "waiting_approval" => Ok(ThreadStatus::WaitingApproval),
        "worktree_missing" => Ok(ThreadStatus::WorktreeMissing),
        "error" => Ok(ThreadStatus::Error),
        other => Err(CoreError::InvalidState(format!(
            "unknown thread status '{other}'"
        ))),
    }
}

pub fn thread_status_str(status: ThreadStatus) -> &'static str {
    match status {
        ThreadStatus::Idle => "idle",
        ThreadStatus::SetupRunning => "setup_running",
        ThreadStatus::SetupFailed => "setup_failed",
        ThreadStatus::Running => "running",
        ThreadStatus::WaitingApproval => "waiting_approval",
        ThreadStatus::WorktreeMissing => "worktree_missing",
        ThreadStatus::Error => "error",
    }
}

fn parse_turn_status(raw: &str) -> Result<TurnStatus, CoreError> {
    match raw {
        "running" => Ok(TurnStatus::Running),
        "completed" => Ok(TurnStatus::Completed),
        "interrupted" => Ok(TurnStatus::Interrupted),
        "failed" => Ok(TurnStatus::Failed),
        "superseded" => Ok(TurnStatus::Superseded),
        other => Err(CoreError::InvalidState(format!(
            "unknown turn status '{other}'"
        ))),
    }
}

pub fn turn_status_str(status: TurnStatus) -> &'static str {
    match status {
        TurnStatus::Running => "running",
        TurnStatus::Completed => "completed",
        TurnStatus::Interrupted => "interrupted",
        TurnStatus::Failed => "failed",
        TurnStatus::Superseded => "superseded",
    }
}

fn parse_approval_status(raw: &str) -> Result<ApprovalStatus, CoreError> {
    match raw {
        "pending" => Ok(ApprovalStatus::Pending),
        "approved" => Ok(ApprovalStatus::Approved),
        "denied" => Ok(ApprovalStatus::Denied),
        "cancelled" => Ok(ApprovalStatus::Cancelled),
        "expired" => Ok(ApprovalStatus::Expired),
        other => Err(CoreError::InvalidState(format!(
            "unknown approval status '{other}'"
        ))),
    }
}

pub fn approval_status_str(status: ApprovalStatus) -> &'static str {
    match status {
        ApprovalStatus::Pending => "pending",
        ApprovalStatus::Approved => "approved",
        ApprovalStatus::Denied => "denied",
        ApprovalStatus::Cancelled => "cancelled",
        ApprovalStatus::Expired => "expired",
    }
}

fn parse_user_input_status(raw: &str) -> Result<UserInputStatus, CoreError> {
    match raw {
        "pending" => Ok(UserInputStatus::Pending),
        "answered" => Ok(UserInputStatus::Answered),
        "declined" => Ok(UserInputStatus::Declined),
        "cancelled" => Ok(UserInputStatus::Cancelled),
        "expired" => Ok(UserInputStatus::Expired),
        other => Err(CoreError::InvalidState(format!(
            "unknown user input status '{other}'"
        ))),
    }
}

fn user_input_status_str(status: UserInputStatus) -> &'static str {
    match status {
        UserInputStatus::Pending => "pending",
        UserInputStatus::Answered => "answered",
        UserInputStatus::Declined => "declined",
        UserInputStatus::Cancelled => "cancelled",
        UserInputStatus::Expired => "expired",
    }
}

fn parse_pending_request_kind(
    raw: Option<String>,
) -> Result<Option<PendingRequestKind>, CoreError> {
    match raw.as_deref() {
        None => Ok(None),
        Some("permission") => Ok(Some(PendingRequestKind::Permission)),
        Some("user_input") => Ok(Some(PendingRequestKind::UserInput)),
        Some(other) => Err(CoreError::InvalidState(format!(
            "unknown pending request kind '{other}'"
        ))),
    }
}

/// Applies a project's folder edits: `track` adds or renames by path, `untrack` removes by path.
/// Applied to the stored list so two clients' edits do not undo each other. Capped at 128.
pub fn apply_tracked_folder_changes(
    mut folders: Vec<ProjectTrackedFolder>,
    track: Option<Vec<ProjectTrackedFolder>>,
    untrack: Option<Vec<String>>,
) -> Vec<ProjectTrackedFolder> {
    if let Some(paths) = untrack {
        folders.retain(|folder| !paths.iter().any(|path| path == &folder.path));
    }
    for added in track.into_iter().flatten() {
        let path = added.path.trim().to_string();
        let name = added.name.trim().to_string();
        if path.is_empty() || name.is_empty() {
            continue;
        }
        match folders.iter_mut().find(|folder| folder.path == path) {
            Some(existing) => existing.name = name,
            None => folders.push(ProjectTrackedFolder { path, name }),
        }
    }
    folders.truncate(128);
    folders
}

fn row_to_project(row: &SqliteRow) -> Result<Project, CoreError> {
    let trust_claude_settings = match row_i64(row, "trust_claude_settings") {
        Ok(v) => v != 0,
        Err(e) => return Err(e),
    };
    Ok(Project {
        id: match row_str(row, "id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        name: match row_str(row, "name") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        root_path: match row_str(row, "root_path") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        default_branch: match row_str(row, "default_branch") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        setup_script: match row_opt_str(row, "setup_script") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        trust_claude_settings,
        created_at_ms: match row_i64(row, "created_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        updated_at_ms: match row_i64(row, "updated_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        favicon_path: match row_opt_str(row, "favicon_path") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        project_icon: match row_opt_str(row, "project_icon_json") {
            Ok(Some(raw)) => serde_json::from_str(&raw).ok(),
            Ok(None) => None,
            Err(e) => return Err(e),
        },
        tracked_folders: match row_opt_str(row, "tracked_folders_json") {
            Ok(Some(raw)) => match serde_json::from_str(&raw) {
                Ok(folders) => folders,
                Err(_) => Vec::new(),
            },
            Ok(None) => Vec::new(),
            Err(e) => return Err(e),
        },
        env_vars: match row_opt_str(row, "env_vars_json") {
            Ok(Some(raw)) => match serde_json::from_str::<BTreeMap<String, String>>(&raw) {
                Ok(vars) => sanitize_project_env_vars(vars),
                Err(_) => BTreeMap::new(),
            },
            Ok(None) => BTreeMap::new(),
            Err(e) => return Err(e),
        },
    })
}

/// Drops invalid environment variable names (empty or containing `=` or NUL) while preserving
/// values intact.
fn sanitize_project_env_vars(raw: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut cleaned = BTreeMap::new();
    for (key, value) in raw {
        let trimmed = key.trim();
        if trimmed.is_empty()
            || trimmed.contains('=')
            || trimmed.contains('\0')
            || value.contains('\0')
        {
            continue;
        }
        cleaned.insert(trimmed.to_string(), value);
    }
    cleaned
}

/// A `SELECT` of every column `row_to_thread` reads, joined to each thread's newest turn
/// via its maintained `latest_turn_id` summary column. `tail` continues the statement and
/// refers to the thread as `t`.
macro_rules! select_threads {
    ($tail:literal) => {
        concat!(
            "SELECT t.id, t.project_id, t.title, t.provider, t.provider_agent_id, t.model, t.config_values_json, \
             t.provider_session_id, t.workspace_mode, t.runtime_mode, t.interaction_mode, t.branch, t.base_ref, t.worktree_path, \
             t.forked_from_thread_id, t.forked_from_turn_id, t.side_chat, t.bot_id, \
             t.parent_thread_id, t.relationship_to_parent, t.delegated_task_id, \
             t.delegated_by_turn_id, t.delegated_prompt, t.delegated_role, \
             t.delegated_result_summary, \
             t.pinned_at_ms, t.pin_order_key, t.active_order_key, t.settled_override, t.settled_at_ms, \
             t.unsettled_at_ms, t.snoozed_until_ms, t.snoozed_at_ms, t.auto_settle_disabled_at_ms, \
             t.pull_requests_json, t.issues_json, \
             t.usage_limit_turn_id, t.usage_limit_reset_at_ms, t.limit_auto_resume, t.limit_snooze, \
             t.limit_resume_attempts, t.status, t.archived, t.last_seq, t.created_at_ms, t.updated_at_ms, \
             turn.id AS latest_turn_id, turn.status AS latest_turn_status, \
             turn.started_at_ms AS latest_turn_started_at_ms, \
             turn.finished_at_ms AS latest_turn_finished_at_ms, \
             CASE \
               WHEN t.pending_approval_count > 0 THEN 'permission' \
               WHEN t.pending_user_input_count > 0 THEN 'user_input' \
               ELSE NULL \
             END AS pending_request_kind \
             FROM threads AS t LEFT JOIN turns AS turn ON turn.id = t.latest_turn_id ",
            $tail
        )
    };
}

fn row_to_thread(row: &SqliteRow) -> Result<Thread, CoreError> {
    let provider_raw = match row_str(row, "provider") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let mode_raw = match row_str(row, "workspace_mode") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let runtime_mode_raw = match row_str(row, "runtime_mode") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let interaction_mode_raw = match row_str(row, "interaction_mode") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let status_raw = match row_str(row, "status") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let archived_int = match row_i64(row, "archived") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let latest_turn_status = match row_opt_str(row, "latest_turn_status") {
        Ok(Some(raw)) => match parse_turn_status(&raw) {
            Ok(v) => Some(v),
            Err(e) => return Err(e),
        },
        Ok(None) => None,
        Err(e) => return Err(e),
    };
    let pending_request_kind = match row_opt_str(row, "pending_request_kind") {
        Ok(raw) => match parse_pending_request_kind(raw) {
            Ok(kind) => kind,
            Err(e) => return Err(e),
        },
        Err(e) => return Err(e),
    };

    Ok(Thread {
        id: match row_str(row, "id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        project_id: match row_str(row, "project_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        title: match row_str(row, "title") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        provider: match parse_provider(&provider_raw) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        provider_agent_id: match row_str(row, "provider_agent_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        model: match row_opt_str(row, "model") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        // Unreadable JSON only loses what the client shows, so it reads as no options.
        config_values: match row_opt_str(row, "config_values_json") {
            Ok(Some(raw)) => serde_json::from_str(&raw).ok(),
            Ok(None) => None,
            Err(e) => return Err(e),
        },
        provider_session_id: match row_opt_str(row, "provider_session_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        workspace_mode: match parse_workspace_mode(&mode_raw) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        runtime_mode: match parse_runtime_mode(&runtime_mode_raw) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        interaction_mode: match parse_interaction_mode(&interaction_mode_raw) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        branch: match row_opt_str(row, "branch") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        base_ref: match row_opt_str(row, "base_ref") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        worktree_path: match row_opt_str(row, "worktree_path") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        status: match parse_thread_status(&status_raw) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        archived: archived_int != 0,
        last_seq: match row_i64(row, "last_seq") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        created_at_ms: match row_i64(row, "created_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        updated_at_ms: match row_i64(row, "updated_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        latest_turn_id: match row_opt_str(row, "latest_turn_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        latest_turn_status,
        latest_turn_started_at_ms: match row_opt_i64(row, "latest_turn_started_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        latest_turn_finished_at_ms: match row_opt_i64(row, "latest_turn_finished_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        pending_request_kind,
        forked_from_thread_id: match row_opt_str(row, "forked_from_thread_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        forked_from_turn_id: match row_opt_str(row, "forked_from_turn_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        side_chat: match row_i64(row, "side_chat") {
            Ok(v) => v != 0,
            Err(e) => return Err(e),
        },
        bot_id: match row_opt_str(row, "bot_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        organization: match crate::organize::row_to_thread_organization(row) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        links: match crate::thread_links::row_to_thread_links(row) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        usage_limit: match crate::usage_limit::row_to_thread_usage_limit(row) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        subagent: match row_to_thread_subagent(row) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
    })
}

fn row_to_thread_subagent(row: &SqliteRow) -> Result<Option<Box<ThreadSubagentMeta>>, CoreError> {
    let relationship = match row_opt_str(row, "relationship_to_parent") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    if relationship.as_deref() != Some("subagent") {
        return Ok(None);
    }
    let parent_thread_id = match row_opt_str(row, "parent_thread_id") {
        Ok(Some(v)) if !v.trim().is_empty() => v,
        Ok(_) => return Ok(None),
        Err(e) => return Err(e),
    };
    let task_id = match row_opt_str(row, "delegated_task_id") {
        Ok(Some(v)) if !v.trim().is_empty() => v,
        Ok(_) => return Ok(None),
        Err(e) => return Err(e),
    };
    let parent_turn_id = match row_opt_str(row, "delegated_by_turn_id") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let prompt = match row_opt_str(row, "delegated_prompt") {
        Ok(Some(v)) => v,
        Ok(None) => String::new(),
        Err(e) => return Err(e),
    };
    let role = match row_opt_str(row, "delegated_role") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let result_summary = match row_opt_str(row, "delegated_result_summary") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    Ok(Some(Box::new(ThreadSubagentMeta {
        parent_thread_id,
        task_id,
        parent_turn_id,
        prompt,
        role,
        result_summary,
    })))
}

fn row_to_turn(row: &SqliteRow) -> Result<Turn, CoreError> {
    let status_raw = match row_str(row, "status") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let checkpoint_files = match row_opt_str(row, "checkpoint_files_json") {
        Ok(Some(raw)) => match serde_json::from_str::<Vec<CheckpointFileSummary>>(&raw) {
            Ok(files) => files,
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "decode checkpoint_files_json: {err}"
                )));
            }
        },
        Ok(None) => Vec::new(),
        Err(e) => return Err(e),
    };
    Ok(Turn {
        id: match row_str(row, "id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        thread_id: match row_str(row, "thread_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        turn_index: match row_i64(row, "turn_index") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        status: match parse_turn_status(&status_raw) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        head_sha: match row_opt_str(row, "head_sha") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        pre_turn_commit_sha: match row_opt_str(row, "pre_turn_commit_sha") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        pre_turn_index_sha: match row_opt_str(row, "pre_turn_index_sha") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        pre_turn_ref: match row_opt_str(row, "pre_turn_ref") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        post_turn_commit_sha: match row_opt_str(row, "post_turn_commit_sha") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        post_turn_ref: match row_opt_str(row, "post_turn_ref") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        input_tokens: match row_opt_i64(row, "input_tokens") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        output_tokens: match row_opt_i64(row, "output_tokens") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        context_used_tokens: match row_opt_i64(row, "context_used_tokens") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        context_window_tokens: match row_opt_i64(row, "context_window_tokens") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        cost_usd: match row_opt_f64(row, "cost_usd") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        started_at_ms: match row_i64(row, "started_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        finished_at_ms: match row_opt_i64(row, "finished_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        checkpoint_status: match row_opt_str(row, "checkpoint_status") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        checkpoint_warning: match row_opt_str(row, "checkpoint_warning") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        checkpoint_files,
    })
}

fn approval_rule_decision_str(decision: ApprovalRuleDecision) -> &'static str {
    match decision {
        ApprovalRuleDecision::Allow => "allow",
        ApprovalRuleDecision::Deny => "deny",
    }
}

fn row_to_approval_rule(row: &SqliteRow) -> Result<ApprovalRuleRecord, CoreError> {
    let decision = match row_str(row, "decision") {
        Ok(raw) => match raw.as_str() {
            "allow" => ApprovalRuleDecision::Allow,
            "deny" => ApprovalRuleDecision::Deny,
            other => {
                return Err(CoreError::Serialization(format!(
                    "unknown approval rule decision '{other}'"
                )));
            }
        },
        Err(e) => return Err(e),
    };
    Ok(ApprovalRuleRecord {
        id: match row_str(row, "id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        project_id: match row_opt_str(row, "project_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        provider_agent_id: match row_str(row, "provider_agent_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        tool_kind: match row_str(row, "tool_kind") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        pattern: match row_str(row, "pattern") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        decision,
        created_at_ms: match row_i64(row, "created_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
    })
}

fn row_to_approval(row: &SqliteRow) -> Result<PendingApproval, CoreError> {
    let status_raw = match row_str(row, "status") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let payload_json = match row_str(row, "payload_json") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let payload = match serde_json::from_str::<serde_json::Value>(&payload_json) {
        Ok(val) => val,
        Err(err) => {
            return Err(CoreError::Serialization(format!(
                "decode approval payload: {err}"
            )));
        }
    };
    let rule_candidate = match row_opt_str(row, "rule_candidate_json") {
        Ok(None) => None,
        Ok(Some(json)) => match serde_json::from_str::<ApprovalRuleCandidate>(&json) {
            Ok(candidate) => Some(candidate),
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "decode approval rule candidate: {err}"
                )));
            }
        },
        Err(e) => return Err(e),
    };
    Ok(PendingApproval {
        id: match row_str(row, "id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        thread_id: match row_str(row, "thread_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        turn_id: match row_opt_str(row, "turn_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        tool_name: match row_str(row, "tool_name") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        summary: match row_str(row, "summary") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        payload,
        status: match parse_approval_status(&status_raw) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        created_at_ms: match row_i64(row, "created_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        resolved_at_ms: match row_opt_i64(row, "resolved_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        rule_candidate,
    })
}

fn row_to_user_input(row: &SqliteRow) -> Result<PendingUserInput, CoreError> {
    let status_raw = match row_str(row, "status") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let requested_schema_json = match row_str(row, "requested_schema_json") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let requested_schema = match serde_json::from_str::<serde_json::Value>(&requested_schema_json) {
        Ok(val) => val,
        Err(err) => {
            return Err(CoreError::Serialization(format!(
                "decode user input schema: {err}"
            )));
        }
    };
    let content = match row_opt_str(row, "content_json") {
        Ok(None) => None,
        Ok(Some(json)) => match serde_json::from_str::<serde_json::Value>(&json) {
            Ok(val) => Some(val),
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "decode user input content: {err}"
                )));
            }
        },
        Err(e) => return Err(e),
    };
    Ok(PendingUserInput {
        id: match row_str(row, "id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        thread_id: match row_str(row, "thread_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        turn_id: match row_opt_str(row, "turn_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        message: match row_str(row, "message") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        requested_schema,
        status: match parse_user_input_status(&status_raw) {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        content,
        created_at_ms: match row_i64(row, "created_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        resolved_at_ms: match row_opt_i64(row, "resolved_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
    })
}

pub(crate) fn row_to_event_record(row: &SqliteRow) -> Result<ThreadEventRecord, CoreError> {
    let payload_json = match row_str(row, "payload_json") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let event = match serde_json::from_str::<DurableEvent>(&payload_json) {
        Ok(ev) => ev,
        Err(err) => {
            return Err(CoreError::Serialization(format!(
                "decode thread_event: {err}"
            )));
        }
    };
    Ok(ThreadEventRecord {
        thread_id: match row_str(row, "thread_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        seq: match row_i64(row, "seq") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        turn_id: match row_opt_str(row, "turn_id") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        event,
        created_at_ms: match row_i64(row, "created_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
    })
}

/// Event kinds that make up one turn's content, paged by turn in `subscribe_thread_window` and
/// `read_thread_history_page`. Every other kind is thread state and is always replayed.
///
/// Keep in sync with the partial index predicate in `0034_thread_events_state_index.sql` (via a
/// new migration if this list changes) so SQLite continues to use `idx_thread_events_thread_state`.
const TURN_CONTENT_EVENT_KINDS_SQL: &str = "('turn_started', 'user_message', 'message_completed', \
     'thinking_completed', 'tool_call_started', 'tool_call_updated', 'tool_call_finished', \
     'permission_requested', 'permission_resolved', 'user_input_requested', 'user_input_resolved', \
     'plan_updated', 'proposed_plan', 'context_usage', 'turn_completed', 'turn_interrupted', \
     'turn_failed', 'provider_retry_updated', 'checkpoint_captured', 'agent_handed_off')";

fn has_non_empty_string_field(
    fields: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> bool {
    fields
        .get(key)
        .and_then(serde_json::Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
}

/// Conservatively matches provider-native subagent calls (Claude `Task`/`Agent`, Antigravity
/// `invoke_subagent`, Codex `spawn_agent`) whose client projection computes live `progress` from
/// child tool-call events.
fn is_potential_native_subagent_call(title: &str, raw_input: &serde_json::Value) -> bool {
    let Some(fields) = raw_input.as_object() else {
        return false;
    };
    if has_non_empty_string_field(fields, "subagent_type") {
        return true;
    }
    let lower_title = title.trim().to_ascii_lowercase();
    if lower_title.contains("invoke_subagent")
        || (has_non_empty_string_field(fields, "Prompt")
            && (has_non_empty_string_field(fields, "Role")
                || has_non_empty_string_field(fields, "TypeName")))
    {
        return true;
    }
    let has_spawn_prompt = has_non_empty_string_field(fields, "message")
        || has_non_empty_string_field(fields, "prompt")
        || has_non_empty_string_field(fields, "task");
    has_spawn_prompt
        && (has_non_empty_string_field(fields, "agent_type") || lower_title.contains("spawn_agent"))
}

fn durable_event_kind(event: &DurableEvent) -> &'static str {
    match event {
        DurableEvent::TurnStarted { .. } => "turn_started",
        DurableEvent::UserMessage { .. } => "user_message",
        DurableEvent::MessageCompleted { .. } => "message_completed",
        DurableEvent::ThinkingCompleted { .. } => "thinking_completed",
        DurableEvent::ToolCallStarted { .. } => "tool_call_started",
        DurableEvent::ToolCallUpdated { .. } => "tool_call_updated",
        DurableEvent::ToolCallFinished { .. } => "tool_call_finished",
        DurableEvent::PermissionRequested { .. } => "permission_requested",
        DurableEvent::PermissionResolved { .. } => "permission_resolved",
        DurableEvent::UserInputRequested { .. } => "user_input_requested",
        DurableEvent::UserInputResolved { .. } => "user_input_resolved",
        DurableEvent::QueueUpdated { .. } => "queue_updated",
        DurableEvent::PlanUpdated { .. } => "plan_updated",
        DurableEvent::ProposedPlan { .. } => "proposed_plan",
        DurableEvent::ModeChanged { .. } => "mode_changed",
        DurableEvent::AvailableCommandsUpdated { .. } => "available_commands_updated",
        DurableEvent::ContextUsage { .. } => "context_usage",
        DurableEvent::TurnCompleted { .. } => "turn_completed",
        DurableEvent::TurnInterrupted { .. } => "turn_interrupted",
        DurableEvent::TurnFailed { .. } => "turn_failed",
        DurableEvent::ProviderRetryUpdated { .. } => "provider_retry_updated",
        DurableEvent::SessionExited { .. } => "session_exited",
        DurableEvent::ThreadStatusChanged { .. } => "thread_status_changed",
        DurableEvent::ProjectUpdated { .. } => "project_updated",
        DurableEvent::ProjectRemoved { .. } => "project_removed",
        DurableEvent::ThreadUpdated { .. } => "thread_updated",
        DurableEvent::ThreadDeleted { .. } => "thread_deleted",
        DurableEvent::CheckpointCaptured { .. } => "checkpoint_captured",
        DurableEvent::ThreadRolledBack { .. } => "thread_rolled_back",
        DurableEvent::AgentHandedOff { .. } => "agent_handed_off",
    }
}

/// Longest each `git` call in [`detect_default_branch`] may take. Adding a project waits on
/// both, so a hung `git` (a stuck lock, a slow network filesystem) must not hold the RPC until
/// the client gives up at 30s.
const DEFAULT_BRANCH_GIT_TIMEOUT: Duration = Duration::from_secs(4);

/// Trimmed stdout of `git -C <root> --no-optional-locks <args>`, or `None` when it fails,
/// prints nothing, or runs past [`DEFAULT_BRANCH_GIT_TIMEOUT`] (the process is then killed).
async fn git_probe_stdout(root_str: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    kingscode_git::runner::hide_console_window(&mut cmd);
    cmd.args(["-C", root_str, "--no-optional-locks"])
        .args(args)
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = match tokio::time::timeout(DEFAULT_BRANCH_GIT_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(_)) => return None,
        Err(_) => {
            tracing::warn!(
                root = root_str,
                ?args,
                timeout_ms = DEFAULT_BRANCH_GIT_TIMEOUT.as_millis(),
                "git timed out while detecting the default branch"
            );
            return None;
        }
    };
    if !output.status.success() {
        return None;
    }
    let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

async fn detect_default_branch(root_path: &Path) -> String {
    let root_str = root_path.to_string_lossy().into_owned();
    if let Some(remote_head) = git_probe_stdout(
        &root_str,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .await
    {
        return match remote_head.strip_prefix("origin/") {
            Some(stripped) if !stripped.is_empty() => stripped.to_string(),
            _ => remote_head,
        };
    }
    if let Some(current) = git_probe_stdout(&root_str, &["branch", "--show-current"]).await {
        return current;
    }
    "main".to_string()
}

impl CoreStore {
    pub fn new(db: CoreDb) -> Self {
        Self {
            db,
            bus: Arc::new(EventBus::new()),
        }
    }

    pub fn db(&self) -> &CoreDb {
        &self.db
    }

    /// The daemon data directory (holds the database, blobs and rollback trash).
    pub fn data_dir(&self) -> &Path {
        self.db.data_dir()
    }

    pub fn bus(&self) -> &Arc<EventBus> {
        &self.bus
    }

    pub fn subscribe_global_threads(&self) -> broadcast::Receiver<GlobalBroadcastItem> {
        self.bus.subscribe_global()
    }

    pub fn subscribe_turn_ends(&self) -> broadcast::Receiver<ThreadEventRecord> {
        self.bus.subscribe_turn_ends()
    }

    pub async fn count_projects(&self) -> Result<i64, CoreError> {
        let row = match sqlx::query("SELECT COUNT(*) AS count FROM projects")
            .fetch_one(self.db.reader())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("count_projects", err)),
        };
        row_i64(&row, "count")
    }

    pub async fn list_projects(&self) -> Result<Vec<Project>, CoreError> {
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {PROJECT_COLUMNS} FROM projects ORDER BY updated_at_ms DESC, name ASC"
        )))
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_projects", err)),
        };

        let mut projects = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_project(row) {
                Ok(project) => projects.push(project),
                Err(err) => return Err(err),
            }
        }
        Ok(projects)
    }

    /// Every registered workspace folder as stored: project roots, then the worktree of every
    /// thread that has one, archived threads included. Reads only the paths, for access checks
    /// that would otherwise load every project and thread row.
    pub async fn list_workspace_roots(&self) -> Result<Vec<String>, CoreError> {
        match sqlx::query_scalar::<_, String>(
            "SELECT root_path FROM (\
               SELECT root_path, 0 AS source FROM projects \
               UNION ALL \
               SELECT worktree_path AS root_path, 1 AS source FROM threads \
               WHERE worktree_path IS NOT NULL\
             ) ORDER BY source",
        )
        .fetch_all(self.db.reader())
        .await
        {
            Ok(roots) => Ok(roots),
            Err(err) => Err(db_err("list_workspace_roots", err)),
        }
    }

    pub async fn get_project(&self, project_id: &str) -> Result<Project, CoreError> {
        let row_opt = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?"
        )))
        .bind(project_id)
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_project", err)),
        };

        match row_opt {
            Some(row) => row_to_project(&row),
            None => Err(CoreError::NotFound(format!("project '{project_id}'"))),
        }
    }

    pub async fn add_project(&self, params: ProjectAddParams) -> Result<Project, CoreError> {
        let raw_path = Path::new(&params.root_path);
        let canonical = match fs::canonicalize(raw_path) {
            Ok(path) => path,
            Err(err) => {
                return Err(CoreError::InvalidInput(format!(
                    "invalid project path '{}': {err}",
                    params.root_path
                )));
            }
        };
        if !canonical.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "project path '{}' is not a directory",
                canonical.display()
            )));
        }

        let canon_str = canonical.to_string_lossy().into_owned();
        if let Ok(Some(existing_row)) = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE root_path = ?"
        )))
        .bind(&canon_str)
        .fetch_optional(self.db.reader())
        .await
            && let Ok(existing) = row_to_project(&existing_row)
        {
            return Ok(existing);
        }

        let name = match params.name {
            Some(custom) if !custom.trim().is_empty() => custom.trim().to_string(),
            _ => match canonical.file_name().and_then(|s| s.to_str()) {
                Some(folder) if !folder.is_empty() => folder.to_string(),
                _ => "Project".to_string(),
            },
        };
        let default_branch = detect_default_branch(&canonical).await;
        let now_ms = now_epoch_ms();
        let id = match params.id {
            Some(raw) if !raw.trim().is_empty() => raw.trim().to_string(),
            _ => Uuid::new_v4().to_string(),
        };

        if let Err(err) = sqlx::query(
            "INSERT INTO projects (id, name, root_path, default_branch, setup_script, trust_claude_settings, created_at_ms, updated_at_ms) \
             VALUES (?, ?, ?, ?, ?, 0, ?, ?)",
        )
        .bind(&id)
        .bind(&name)
        .bind(&canon_str)
        .bind(&default_branch)
        .bind(&params.setup_script)
        .bind(now_ms)
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("insert project", err));
        }

        let project = Project {
            id,
            name,
            root_path: canon_str,
            default_branch,
            setup_script: params.setup_script,
            trust_claude_settings: false,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            favicon_path: None,
            project_icon: None,
            tracked_folders: Vec::new(),
            env_vars: BTreeMap::new(),
        };
        self.bus.publish_global(DurableEvent::ProjectUpdated {
            project: project.clone(),
        });
        Ok(project)
    }

    pub async fn update_project(&self, params: ProjectUpdateParams) -> Result<Project, CoreError> {
        let existing = match self.get_project(&params.project_id).await {
            Ok(p) => p,
            Err(err) => return Err(err),
        };
        let next_name = match params.name {
            Some(name) if !name.trim().is_empty() => name.trim().to_string(),
            _ => existing.name,
        };
        let next_setup_script = match params.setup_script {
            Some(script) => {
                if script.trim().is_empty() {
                    None
                } else {
                    Some(script)
                }
            }
            None => existing.setup_script,
        };
        let next_trust_claude_settings = match params.trust_claude_settings {
            Some(v) => v,
            None => existing.trust_claude_settings,
        };
        let next_favicon_path = if params.clear_favicon_path == Some(true) {
            None
        } else {
            match params.favicon_path.map(|path| path.trim().to_string()) {
                Some(path) if !path.is_empty() => Some(path),
                _ => existing.favicon_path,
            }
        };
        let next_project_icon = if params.clear_project_icon == Some(true) {
            None
        } else {
            match params.project_icon {
                Some(icon) => Some(icon),
                None => existing.project_icon,
            }
        };
        let next_tracked_folders = apply_tracked_folder_changes(
            match params.tracked_folders {
                Some(folders) => folders,
                None => existing.tracked_folders,
            },
            params.track_folders,
            params.untrack_folders,
        );
        let next_env_vars = match params.env_vars {
            Some(vars) => sanitize_project_env_vars(vars),
            None => existing.env_vars,
        };
        let project_icon_json = next_project_icon.as_ref().map(|icon| icon.to_string());
        let tracked_folders_json = if next_tracked_folders.is_empty() {
            None
        } else {
            match serde_json::to_string(&next_tracked_folders) {
                Ok(json) => Some(json),
                Err(err) => return Err(CoreError::Serialization(err.to_string())),
            }
        };
        let env_vars_json = if next_env_vars.is_empty() {
            None
        } else {
            match serde_json::to_string(&next_env_vars) {
                Ok(json) => Some(json),
                Err(err) => return Err(CoreError::Serialization(err.to_string())),
            }
        };
        let now_ms = now_epoch_ms();

        if let Err(err) = sqlx::query(
            "UPDATE projects SET name = ?, setup_script = ?, trust_claude_settings = ?, favicon_path = ?, \
             project_icon_json = ?, tracked_folders_json = ?, env_vars_json = ?, updated_at_ms = ? WHERE id = ?",
        )
        .bind(&next_name)
        .bind(&next_setup_script)
        .bind(i64::from(next_trust_claude_settings))
        .bind(&next_favicon_path)
        .bind(&project_icon_json)
        .bind(&tracked_folders_json)
        .bind(&env_vars_json)
        .bind(now_ms)
        .bind(&existing.id)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("update project", err));
        }

        let updated = Project {
            id: existing.id,
            name: next_name,
            root_path: existing.root_path,
            default_branch: existing.default_branch,
            setup_script: next_setup_script,
            trust_claude_settings: next_trust_claude_settings,
            created_at_ms: existing.created_at_ms,
            updated_at_ms: now_ms,
            favicon_path: next_favicon_path,
            project_icon: next_project_icon,
            tracked_folders: next_tracked_folders,
            env_vars: next_env_vars,
        };
        self.bus.publish_global(DurableEvent::ProjectUpdated {
            project: updated.clone(),
        });
        Ok(updated)
    }

    /// Ensures the scratch workspace directory and its singleton `"Scratch"` project exist.
    pub async fn ensure_scratch_project(&self, scratch_root: &Path) -> Result<Project, CoreError> {
        if let Err(err) = tokio::fs::create_dir_all(scratch_root).await {
            return Err(CoreError::Io(format!(
                "failed to create scratch directory {}: {err}",
                scratch_root.display()
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(err) =
                tokio::fs::set_permissions(scratch_root, fs::Permissions::from_mode(0o700)).await
            {
                return Err(CoreError::Io(format!(
                    "failed to set 0700 permissions on {}: {err}",
                    scratch_root.display()
                )));
            }
        }

        let canonical = match fs::canonicalize(scratch_root) {
            Ok(path) => path,
            Err(err) => {
                return Err(CoreError::InvalidInput(format!(
                    "invalid scratch project path '{}': {err}",
                    scratch_root.display()
                )));
            }
        };
        if !canonical.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "scratch project path '{}' is not a directory",
                canonical.display()
            )));
        }
        let canon_str = canonical.to_string_lossy().into_owned();

        let mut tx = match self.db.writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin ensure_scratch_project tx", err)),
        };

        let existing_row = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE root_path = ?"
        )))
        .bind(&canon_str)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("select scratch project", err)),
        };
        if let Some(row) = existing_row {
            let project = match row_to_project(&row) {
                Ok(p) => p,
                Err(err) => return Err(err),
            };
            if let Err(err) = tx.commit().await {
                return Err(db_err("commit ensure_scratch_project read tx", err));
            }
            return Ok(project);
        }

        let id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();
        let name = "Scratch".to_string();
        let default_branch = "main".to_string();

        if let Err(err) = sqlx::query(
            "INSERT INTO projects (id, name, root_path, default_branch, setup_script, trust_claude_settings, created_at_ms, updated_at_ms) \
             VALUES (?, ?, ?, ?, NULL, 0, ?, ?)",
        )
        .bind(&id)
        .bind(&name)
        .bind(&canon_str)
        .bind(&default_branch)
        .bind(now_ms)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("insert scratch project", err));
        }

        if let Err(err) = tx.commit().await {
            return Err(db_err("commit ensure_scratch_project tx", err));
        }

        let project = Project {
            id,
            name,
            root_path: canon_str,
            default_branch,
            setup_script: None,
            trust_claude_settings: false,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            favicon_path: None,
            project_icon: None,
            tracked_folders: Vec::new(),
            env_vars: BTreeMap::new(),
        };
        self.bus.publish_global(DurableEvent::ProjectUpdated {
            project: project.clone(),
        });
        Ok(project)
    }

    pub async fn remove_project(&self, project_id: &str) -> Result<bool, CoreError> {
        let threads = match self.list_threads(Some(project_id), true).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };

        let mut tx = match self.db.writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin remove_project tx", err)),
        };

        let mut blob_cleanup: Vec<(String, Vec<std::path::PathBuf>)> =
            Vec::with_capacity(threads.len());
        for thread in &threads {
            let paths = match self
                .collect_and_delete_thread_blob_rows(&mut tx, &thread.id)
                .await
            {
                Ok(paths) => paths,
                Err(err) => return Err(err),
            };
            blob_cleanup.push((thread.id.clone(), paths));
        }

        let result = match sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(project_id)
            .execute(&mut *tx)
            .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("remove_project", err)),
        };

        if let Err(err) = tx.commit().await {
            return Err(db_err("commit remove_project tx", err));
        }

        let removed = result.rows_affected() > 0;
        if removed {
            for (thread_id, paths) in blob_cleanup {
                self.unlink_thread_blob_files(&thread_id, paths);
            }
            for thread in threads {
                self.bus.remove_thread(&thread.id);
                self.bus.publish_global(DurableEvent::ThreadDeleted {
                    thread_id: thread.id,
                });
            }
            self.bus.publish_global(DurableEvent::ProjectRemoved {
                project_id: project_id.to_string(),
            });
        }
        Ok(removed)
    }

    pub async fn list_threads(
        &self,
        project_id: Option<&str>,
        include_archived: bool,
    ) -> Result<Vec<Thread>, CoreError> {
        let rows = match (project_id, include_archived) {
            (Some(pid), true) => {
                sqlx::query(select_threads!(
                    "WHERE t.project_id = ? ORDER BY t.updated_at_ms DESC"
                ))
                .bind(pid)
                .fetch_all(self.db.reader())
                .await
            }
            (Some(pid), false) => {
                sqlx::query(select_threads!(
                    "WHERE t.project_id = ? AND t.archived = 0 ORDER BY t.updated_at_ms DESC"
                ))
                .bind(pid)
                .fetch_all(self.db.reader())
                .await
            }
            (None, true) => {
                sqlx::query(select_threads!("ORDER BY t.updated_at_ms DESC"))
                    .fetch_all(self.db.reader())
                    .await
            }
            (None, false) => {
                sqlx::query(select_threads!(
                    "WHERE t.archived = 0 ORDER BY t.updated_at_ms DESC"
                ))
                .fetch_all(self.db.reader())
                .await
            }
        };

        let rows = match rows {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_threads", err)),
        };

        let mut threads = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_thread(row) {
                Ok(thread) => threads.push(thread),
                Err(err) => return Err(err),
            }
        }
        Ok(threads)
    }

    /// Returns idle threads whose latest completed turn finished in (after_ms, through_ms].
    pub async fn list_idle_compaction_candidates(
        &self,
        after_ms: i64,
        through_ms: i64,
        min_tokens: i64,
    ) -> Result<Vec<IdleCompactionCandidate>, CoreError> {
        let rows = match sqlx::query_as::<_, (String, String, String, String)>(
            "SELECT t.id, turn.id, t.provider, t.provider_agent_id
             FROM threads t JOIN turns turn ON turn.id = t.latest_turn_id
             WHERE t.archived = 0 AND t.status = 'idle' AND turn.status = 'completed'
               AND turn.finished_at_ms > ? AND turn.finished_at_ms <= ?
               AND turn.context_used_tokens >= ? ORDER BY t.updated_at_ms DESC",
        )
        .bind(after_ms)
        .bind(through_ms)
        .bind(min_tokens)
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_idle_compaction_candidates", err)),
        };
        rows.into_iter()
            .map(|(thread_id, turn_id, provider, provider_agent_id)| {
                parse_provider(&provider).map(|provider| IdleCompactionCandidate {
                    thread_id,
                    turn_id,
                    provider,
                    provider_agent_id,
                })
            })
            .collect()
    }

    /// Includes active threads with retry holds so a cleared limit also clears its hold.
    /// The scheduler still checks the latest turn, busy state and per-thread policy.
    pub async fn list_usage_limit_resume_candidates(
        &self,
        held_thread_ids: &[&str],
    ) -> Result<Vec<Thread>, CoreError> {
        let rows = match sqlx::query(select_threads!(
            "WHERE t.archived = 0 AND (t.usage_limit_turn_id IS NOT NULL \
             OR t.id IN (SELECT value FROM json_each(?))) ORDER BY t.updated_at_ms DESC"
        ))
        .bind(sqlx::types::Json(held_thread_ids))
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_usage_limit_resume_candidates", err)),
        };
        rows.iter().map(row_to_thread).collect()
    }

    /// Searches non-archived thread titles and message events (`user_message` and
    /// `message_completed`) for whitespace-separated case-insensitive query tokens.
    pub async fn search_thread_messages(
        &self,
        params: &ThreadSearchMessagesParams,
    ) -> Result<ThreadSearchMessagesResult, CoreError> {
        let trimmed = params.query.trim();
        if trimmed.chars().count() < 2 {
            return Ok(ThreadSearchMessagesResult {
                matches: Vec::new(),
                threads: Vec::new(),
            });
        }

        let limit = match params.limit {
            Some(val) => match usize::try_from(val.clamp(1, 50)) {
                Ok(n) => n,
                Err(_) => 30,
            },
            None => 30,
        };

        let project_filter: Option<HashSet<String>> = match &params.project_ids {
            Some(ids) if ids.is_empty() => {
                return Ok(ThreadSearchMessagesResult {
                    matches: Vec::new(),
                    threads: Vec::new(),
                });
            }
            Some(ids) => Some(ids.iter().cloned().collect()),
            None => None,
        };

        let mut tokens: Vec<String> = Vec::new();
        let mut fts_tokens: Vec<String> = Vec::new();
        let mut residual_ascii_tokens: Vec<String> = Vec::new();
        for raw in trimmed.split_whitespace() {
            let lower = raw.to_lowercase();
            if lower.is_empty() || tokens.contains(&lower) {
                continue;
            }
            // SQLite's FTS5 trigram tokenizer indexes 3-codepoint sequences using 1-to-1 Unicode
            // case folding, so tokens with >= 3 chars and 1-to-1 lowercase mapping can be
            // prefiltered by the FTS5 index. Shorter tokens (e.g. 2-char queries) or
            // multi-codepoint case expansions fall back to `instr` (ASCII) + `score_search_text`.
            let can_use_fts = raw.chars().count() >= 3
                && !lower.contains('\0')
                && raw.chars().all(|ch| ch.to_lowercase().count() == 1);
            if can_use_fts {
                fts_tokens.push(lower.clone());
            } else if lower.is_ascii() {
                residual_ascii_tokens.push(lower.clone());
            }
            tokens.push(lower);
        }
        if tokens.is_empty() {
            return Ok(ThreadSearchMessagesResult {
                matches: Vec::new(),
                threads: Vec::new(),
            });
        }
        let full_query_lower = trimmed.to_lowercase();
        let titles_only = params.titles_only == Some(true);

        let all_threads = match self.list_threads(None, false).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        let mut threads_by_id: HashMap<String, Thread> = HashMap::new();
        for thread in all_threads {
            if let Some(filter) = &project_filter
                && !filter.contains(&thread.project_id)
            {
                continue;
            }
            threads_by_id.insert(thread.id.clone(), thread);
        }
        if threads_by_id.is_empty() {
            return Ok(ThreadSearchMessagesResult {
                matches: Vec::new(),
                threads: Vec::new(),
            });
        }

        let mut matches = Vec::new();
        let mut matched_thread_ids = HashSet::new();

        const SEARCH_CANDIDATE_LIMIT: i64 = 2000;

        if !titles_only {
            let fts_match_query = if fts_tokens.is_empty() {
                None
            } else {
                Some(format_fts5_phrase_query(&fts_tokens))
            };
            let mut sql = if fts_match_query.is_some() {
                String::from(
                    "SELECT te.thread_id, te.kind, \
                            json_extract(te.payload_json, '$.text') AS text, \
                            json_extract(te.payload_json, '$.message_id') AS message_id, \
                            te.created_at_ms \
                     FROM thread_events_fts \
                     JOIN thread_message_fts_map AS m ON m.id = thread_events_fts.rowid \
                     JOIN thread_events AS te ON te.thread_id = m.thread_id AND te.seq = m.seq \
                     JOIN threads AS t ON t.id = te.thread_id \
                     WHERE thread_events_fts MATCH ? \
                       AND te.kind IN ('user_message', 'message_completed') \
                       AND t.archived = 0",
                )
            } else {
                String::from(
                    "SELECT te.thread_id, te.kind, \
                            json_extract(te.payload_json, '$.text') AS text, \
                            json_extract(te.payload_json, '$.message_id') AS message_id, \
                            te.created_at_ms \
                     FROM thread_events AS te \
                     JOIN threads AS t ON t.id = te.thread_id \
                     WHERE te.kind IN ('user_message', 'message_completed') \
                       AND t.archived = 0",
                )
            };
            let mut project_binds: Vec<&str> = Vec::new();
            if let Some(filter) = &project_filter
                && filter.len() <= 500
            {
                let placeholders = vec!["?"; filter.len()].join(", ");
                sql.push_str(&format!(" AND t.project_id IN ({placeholders})"));
                for pid in filter {
                    project_binds.push(pid.as_str());
                }
            }
            for _ in &residual_ascii_tokens {
                sql.push_str(" AND instr(lower(json_extract(te.payload_json, '$.text')), ?) > 0");
            }
            sql.push_str(" ORDER BY te.created_at_ms DESC, te.seq DESC LIMIT ?");

            let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
            if let Some(match_query) = &fts_match_query {
                q = q.bind(match_query);
            }
            for pid in project_binds {
                q = q.bind(pid);
            }
            for token in &residual_ascii_tokens {
                q = q.bind(token);
            }
            q = q.bind(SEARCH_CANDIDATE_LIMIT);

            let rows = match q.fetch_all(self.db.reader()).await {
                Ok(rows) => rows,
                Err(err) => return Err(db_err("search_thread_messages", err)),
            };

            for row in &rows {
                let thread_id = match row_str(row, "thread_id") {
                    Ok(v) => v,
                    Err(err) => return Err(err),
                };
                let Some(thread) = threads_by_id.get(&thread_id) else {
                    continue;
                };
                let kind = match row_str(row, "kind") {
                    Ok(v) => v,
                    Err(err) => return Err(err),
                };
                let created_at_ms = match row_i64(row, "created_at_ms") {
                    Ok(v) => v,
                    Err(err) => return Err(err),
                };
                let Some(text) = (match row_opt_str(row, "text") {
                    Ok(v) => v,
                    Err(err) => return Err(err),
                }) else {
                    continue;
                };
                if text.trim().is_empty() {
                    continue;
                }
                let Some((hits, match_char_idx)) =
                    Self::score_search_text(&text, &tokens, &full_query_lower)
                else {
                    continue;
                };
                let message_id = match row_opt_str(row, "message_id") {
                    Ok(v) => v,
                    Err(err) => return Err(err),
                };
                let source = if kind == "user_message" {
                    "user".to_string()
                } else {
                    "assistant".to_string()
                };
                let snippet = Self::build_search_snippet(&text, match_char_idx);
                matched_thread_ids.insert(thread_id.clone());
                matches.push(ThreadSearchMatch {
                    thread_id,
                    project_id: thread.project_id.clone(),
                    source,
                    snippet,
                    created_at_ms,
                    message_id,
                    hits,
                });
            }
        }

        for thread in threads_by_id.values() {
            if !titles_only && matched_thread_ids.contains(&thread.id) {
                continue;
            }
            if let Some((hits, _)) =
                Self::score_search_text(&thread.title, &tokens, &full_query_lower)
            {
                matches.push(ThreadSearchMatch {
                    thread_id: thread.id.clone(),
                    project_id: thread.project_id.clone(),
                    source: "user".to_string(),
                    snippet: thread.title.clone(),
                    created_at_ms: thread.updated_at_ms,
                    message_id: None,
                    hits,
                });
            }
        }

        matches.sort_by(|a, b| {
            b.hits
                .cmp(&a.hits)
                .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
        });
        matches.truncate(limit);

        let mut seen_threads = HashSet::new();
        let mut threads = Vec::new();
        for item in &matches {
            if seen_threads.insert(item.thread_id.clone())
                && let Some(thread) = threads_by_id.get(&item.thread_id)
            {
                threads.push(thread.clone());
            }
        }

        Ok(ThreadSearchMessagesResult { matches, threads })
    }

    fn score_search_text(
        text: &str,
        tokens: &[String],
        full_query_lower: &str,
    ) -> Option<(i64, usize)> {
        let lower = text.to_lowercase();
        let mut total_hits: usize = 0;
        let mut earliest_byte: Option<usize> = None;

        for token in tokens {
            let mut count = 0usize;
            for (idx, _) in lower.match_indices(token.as_str()) {
                if count == 0 {
                    earliest_byte = Some(match earliest_byte {
                        Some(prev) => prev.min(idx),
                        None => idx,
                    });
                }
                count += 1;
            }
            if count == 0 {
                return None;
            }
            total_hits = total_hits.saturating_add(count);
        }

        let match_byte = if tokens.len() > 1 {
            match lower.find(full_query_lower) {
                Some(phrase_idx) => {
                    total_hits = total_hits.saturating_add(1);
                    phrase_idx
                }
                None => match earliest_byte {
                    Some(idx) => idx,
                    None => 0,
                },
            }
        } else {
            match earliest_byte {
                Some(idx) => idx,
                None => 0,
            }
        };

        let prefix = match lower.get(..match_byte) {
            Some(s) => s,
            None => "",
        };
        let match_char_idx = prefix.chars().count();
        let hits = match i64::try_from(total_hits) {
            Ok(val) => val,
            Err(_) => i64::MAX,
        };
        Some((hits, match_char_idx))
    }

    fn build_search_snippet(text: &str, match_char_idx: usize) -> String {
        const MAX_SNIPPET_CHARS: usize = 240;

        let mut char_byte_starts: Vec<usize> = text.char_indices().map(|(idx, _)| idx).collect();
        let total_chars = char_byte_starts.len();
        if total_chars <= MAX_SNIPPET_CHARS {
            return text.to_string();
        }
        char_byte_starts.push(text.len());

        let anchor = match_char_idx.min(total_chars);
        let half_window = MAX_SNIPPET_CHARS / 2;
        let mut start_char = anchor.saturating_sub(half_window);
        let mut end_char = start_char
            .saturating_add(MAX_SNIPPET_CHARS)
            .min(total_chars);
        if end_char == total_chars {
            start_char = total_chars.saturating_sub(MAX_SNIPPET_CHARS);
        }

        let has_leading = start_char > 0;
        let has_trailing = end_char < total_chars;
        if has_leading {
            start_char = start_char.saturating_add(1);
        }
        if has_trailing {
            end_char = end_char.saturating_sub(1);
        }
        if end_char < start_char {
            end_char = start_char;
        }

        let start_byte = match char_byte_starts.get(start_char) {
            Some(b) => *b,
            None => 0,
        };
        let end_byte = match char_byte_starts.get(end_char) {
            Some(b) => *b,
            None => text.len(),
        };
        let slice = match text.get(start_byte..end_byte) {
            Some(s) => s,
            None => "",
        };

        let mut out = String::with_capacity(slice.len() + 6);
        if has_leading {
            out.push('…');
        }
        out.push_str(slice);
        if has_trailing {
            out.push('…');
        }
        out
    }

    pub async fn get_thread(&self, thread_id: &str) -> Result<Thread, CoreError> {
        let row_opt = match sqlx::query(select_threads!("WHERE t.id = ?"))
            .bind(thread_id)
            .fetch_optional(self.db.reader())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_thread", err)),
        };

        match row_opt {
            Some(row) => row_to_thread(&row),
            None => Err(CoreError::NotFound(format!("thread '{thread_id}'"))),
        }
    }

    pub async fn create_thread(
        &self,
        params: ThreadCreateParams,
        default_agent_id: &str,
    ) -> Result<Thread, CoreError> {
        self.create_thread_with_subagent(params, default_agent_id, None)
            .await
    }

    pub async fn create_thread_with_subagent(
        &self,
        params: ThreadCreateParams,
        default_agent_id: &str,
        subagent: Option<ThreadSubagentMeta>,
    ) -> Result<Thread, CoreError> {
        self.insert_thread(params, default_agent_id, subagent, None)
            .await
    }

    /// Creates a peer-owned thread and persists its immutable approval ceiling in the same insert.
    pub async fn create_peer_thread(
        &self,
        params: ThreadCreateParams,
        default_agent_id: &str,
        origin: PeerThreadOrigin,
    ) -> Result<Thread, CoreError> {
        self.insert_thread(params, default_agent_id, None, Some(origin))
            .await
    }

    async fn insert_thread(
        &self,
        params: ThreadCreateParams,
        default_agent_id: &str,
        subagent: Option<ThreadSubagentMeta>,
        origin: Option<PeerThreadOrigin>,
    ) -> Result<Thread, CoreError> {
        let project = match self.get_project(&params.project_id).await {
            Ok(project) => project,
            Err(err) => return Err(err),
        };

        let now_ms = now_epoch_ms();
        let id = match params.id {
            Some(raw) if !raw.trim().is_empty() => raw.trim().to_string(),
            _ => Uuid::new_v4().to_string(),
        };
        let title = match params.title {
            Some(t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => "New thread".to_string(),
        };
        let provider_agent_id = match params.provider_agent_id {
            Some(a) if !a.trim().is_empty() => a.trim().to_string(),
            _ => default_agent_id.to_string(),
        };
        let provider = match params.provider {
            Some(p) => p,
            None => match self.provider_for_agent(&provider_agent_id).await {
                Ok(p) => p,
                Err(err) => return Err(err),
            },
        };
        let workspace_mode = match params.workspace_mode {
            Some(mode) => mode,
            None => WorkspaceMode::Local,
        };
        let runtime_mode = match params.runtime_mode {
            Some(mode) => mode,
            None => RuntimeMode::ApprovalRequired,
        };
        if origin.as_ref().is_some_and(|origin| {
            runtime_mode_rank(runtime_mode) > runtime_mode_rank(origin.runtime_ceiling)
        }) {
            return Err(CoreError::InvalidInput(
                "runtime mode exceeds peer ceiling".to_string(),
            ));
        }
        let interaction_mode = match params.interaction_mode {
            Some(mode) => mode,
            None => InteractionMode::Default,
        };
        let worktree_path = match params.worktree_path {
            Some(path) if !path.trim().is_empty() => Some(path.trim().to_string()),
            _ => Some(project.root_path.clone()),
        };
        if origin.as_ref().is_some_and(|origin| origin.worktree_only)
            && (workspace_mode != WorkspaceMode::Worktree
                || worktree_path.as_deref() == Some(project.root_path.as_str()))
        {
            return Err(CoreError::InvalidInput(
                "peer thread requires a worktree".to_string(),
            ));
        }
        let branch = match params.branch {
            Some(b) if !b.trim().is_empty() => Some(b.trim().to_string()),
            _ => Some(project.default_branch.clone()),
        };
        let base_ref = match params.base_ref {
            Some(b) if !b.trim().is_empty() => Some(b.trim().to_string()),
            _ => Some(project.default_branch.clone()),
        };
        let status = ThreadStatus::Idle;
        let (
            parent_thread_id,
            relationship_to_parent,
            delegated_task_id,
            delegated_by_turn_id,
            delegated_prompt,
            delegated_role,
            delegated_result_summary,
        ) = match &subagent {
            Some(meta) => (
                Some(meta.parent_thread_id.as_str()),
                Some("subagent"),
                Some(meta.task_id.as_str()),
                meta.parent_turn_id.as_deref(),
                Some(meta.prompt.as_str()),
                meta.role.as_deref(),
                meta.result_summary.as_deref(),
            ),
            None => (None, None, None, None, None, None, None),
        };

        if let Err(err) = sqlx::query(
            "INSERT INTO threads (id, project_id, title, provider, provider_agent_id, model, provider_session_id, \
             workspace_mode, runtime_mode, interaction_mode, branch, base_ref, worktree_path, \
             parent_thread_id, relationship_to_parent, delegated_task_id, delegated_by_turn_id, \
             delegated_prompt, delegated_role, delegated_result_summary, \
             status, archived, last_seq, created_at_ms, updated_at_ms, peer_client_id, peer_runtime_ceiling, peer_worktree_only) \
             VALUES (?, ?, ?, ?, ?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 0, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&project.id)
        .bind(&title)
        .bind(provider_str(provider))
        .bind(&provider_agent_id)
        .bind(&params.model)
        .bind(workspace_mode_str(workspace_mode))
        .bind(runtime_mode_str(runtime_mode))
        .bind(interaction_mode_str(interaction_mode))
        .bind(&branch)
        .bind(&base_ref)
        .bind(&worktree_path)
        .bind(parent_thread_id)
        .bind(relationship_to_parent)
        .bind(delegated_task_id)
        .bind(delegated_by_turn_id)
        .bind(delegated_prompt)
        .bind(delegated_role)
        .bind(delegated_result_summary)
        .bind(thread_status_str(status))
        .bind(now_ms)
        .bind(now_ms)
        .bind(origin.as_ref().map(|origin| origin.client_id.as_str()))
        .bind(origin.as_ref().map(|origin| runtime_mode_str(origin.runtime_ceiling)))
        .bind(origin.is_some_and(|origin| origin.worktree_only))
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("insert thread", err));
        }

        let thread = Thread {
            id,
            project_id: project.id,
            title,
            provider,
            provider_agent_id,
            model: params.model,
            config_values: None,
            provider_session_id: None,
            workspace_mode,
            runtime_mode,
            interaction_mode,
            branch,
            base_ref,
            worktree_path,
            status,
            archived: false,
            last_seq: 0,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            latest_turn_id: None,
            latest_turn_status: None,
            latest_turn_started_at_ms: None,
            latest_turn_finished_at_ms: None,
            pending_request_kind: None,
            forked_from_thread_id: None,
            forked_from_turn_id: None,
            side_chat: false,
            bot_id: None,
            organization: None,
            links: None,
            usage_limit: None,
            subagent: subagent.map(Box::new),
        };

        self.bus.publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(thread)
    }

    /// Looks up a delegated subagent child thread by its stable `delegated_task_id`.
    pub async fn get_thread_by_delegated_task_id(
        &self,
        task_id: &str,
    ) -> Result<Option<Thread>, CoreError> {
        let row_opt = match sqlx::query(select_threads!(
            "WHERE t.delegated_task_id = ? AND t.relationship_to_parent = 'subagent'"
        ))
        .bind(task_id)
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_thread_by_delegated_task_id", err)),
        };
        match row_opt {
            Some(row) => match row_to_thread(&row) {
                Ok(thread) => Ok(Some(thread)),
                Err(err) => Err(err),
            },
            None => Ok(None),
        }
    }

    /// Lists all app-owned delegated subagent children of `parent_thread_id`, oldest first.
    pub async fn list_subagent_children(
        &self,
        parent_thread_id: &str,
    ) -> Result<Vec<Thread>, CoreError> {
        let rows = match sqlx::query(select_threads!(
            "WHERE t.parent_thread_id = ? AND t.relationship_to_parent = 'subagent' ORDER BY t.created_at_ms ASC"
        ))
        .bind(parent_thread_id)
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_subagent_children", err)),
        };
        let mut children = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_thread(row) {
                Ok(thread) => children.push(thread),
                Err(err) => return Err(err),
            }
        }
        Ok(children)
    }

    /// Atomically records a delegated subagent child's completion summary and claims one-time
    /// completion delivery back to its parent thread. Returns `Ok(Some(thread))` only for the
    /// caller that won the delivery claim; subsequent calls update the summary and return `None`.
    pub async fn claim_delegated_completion(
        &self,
        child_thread_id: &str,
        result_summary: Option<&str>,
    ) -> Result<Option<Thread>, CoreError> {
        let now_ms = now_epoch_ms();
        let claimed = match sqlx::query(
            "UPDATE threads \
             SET delegated_completion_delivered = 1, \
                 delegated_result_summary = COALESCE(?, delegated_result_summary), \
                 updated_at_ms = ? \
             WHERE id = ? \
               AND relationship_to_parent = 'subagent' \
               AND parent_thread_id IS NOT NULL \
               AND delegated_completion_delivered = 0",
        )
        .bind(result_summary)
        .bind(now_ms)
        .bind(child_thread_id)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res.rows_affected() > 0,
            Err(err) => return Err(db_err("claim_delegated_completion", err)),
        };
        if !claimed {
            if let Some(summary) = result_summary {
                // Only write (and publish ThreadUpdated) when the summary actually changes. The
                // completion watcher re-runs on every settled subagent ThreadUpdated, so an
                // unconditional write here feeds its own event back into the watcher and spins
                // forever, flooding SQLite and the threads broadcast.
                let updated = match sqlx::query(
                    "UPDATE threads SET delegated_result_summary = ?, updated_at_ms = ? \
                     WHERE id = ? AND relationship_to_parent = 'subagent' \
                       AND delegated_result_summary IS NOT ?",
                )
                .bind(summary)
                .bind(now_ms)
                .bind(child_thread_id)
                .bind(summary)
                .execute(self.db.writer())
                .await
                {
                    Ok(res) => res.rows_affected() > 0,
                    Err(err) => return Err(db_err("update_subagent_result_summary", err)),
                };
                if updated && let Ok(thread) = self.get_thread(child_thread_id).await {
                    self.bus
                        .publish_global(DurableEvent::ThreadUpdated { thread });
                }
            }
            return Ok(None);
        }
        let thread = match self.get_thread(child_thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(err),
        };
        self.bus.publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(Some(thread))
    }

    /// Re-arms one-time completion delivery when a delegated subagent starts another run, so the
    /// parent is woken again when that run settles. Returns whether a delivered flag was cleared.
    ///
    /// Publishes nothing: the completion watcher calls this from its own event loop, and an extra
    /// `ThreadUpdated` here would feed back into it.
    pub async fn rearm_delegated_completion(
        &self,
        child_thread_id: &str,
    ) -> Result<bool, CoreError> {
        match sqlx::query(
            "UPDATE threads SET delegated_completion_delivered = 0 \
             WHERE id = ? \
               AND relationship_to_parent = 'subagent' \
               AND parent_thread_id IS NOT NULL \
               AND delegated_completion_delivered = 1",
        )
        .bind(child_thread_id)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => Ok(res.rows_affected() > 0),
            Err(err) => Err(db_err("rearm_delegated_completion", err)),
        }
    }

    /// The current error, if the latest status change was an error. The status event
    /// is available to completion watchers before the provider emits TurnFailed.
    pub async fn latest_thread_error(&self, thread_id: &str) -> Result<Option<String>, CoreError> {
        let payload = match sqlx::query_scalar::<_, String>(
            "SELECT payload_json FROM thread_events WHERE thread_id = ? \
             AND kind = 'thread_status_changed' ORDER BY seq DESC LIMIT 1",
        )
        .bind(thread_id)
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(Some(payload)) => payload,
            Ok(None) => return Ok(None),
            Err(err) => return Err(db_err("latest_thread_error", err)),
        };
        match serde_json::from_str::<DurableEvent>(&payload) {
            Ok(DurableEvent::ThreadStatusChanged {
                status: ThreadStatus::Error,
                message,
                ..
            }) => Ok(message),
            _ => Ok(None),
        }
    }

    /// Returns the text of the latest completed assistant message in `thread_id`, if any.
    pub async fn latest_assistant_message_text(
        &self,
        thread_id: &str,
    ) -> Result<Option<String>, CoreError> {
        let row_opt = match sqlx::query(
            "SELECT payload_json FROM thread_events \
             WHERE thread_id = ? AND kind = 'message_completed' \
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(thread_id)
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("latest_assistant_message_text", err)),
        };
        let Some(row) = row_opt else {
            return Ok(None);
        };
        let payload_json = match row_str(&row, "payload_json") {
            Ok(raw) => raw,
            Err(err) => return Err(err),
        };
        let event = match serde_json::from_str::<DurableEvent>(&payload_json) {
            Ok(evt) => evt,
            Err(_) => return Ok(None),
        };
        match event {
            DurableEvent::MessageCompleted { text, .. } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(trimmed.to_string()))
                }
            }
            _ => Ok(None),
        }
    }

    /// Lists tool call lifecycle events (`tool_call_started`, `tool_call_updated`,
    /// `tool_call_finished`) for `thread_id`, oldest first.
    pub async fn list_tool_call_events(
        &self,
        thread_id: &str,
    ) -> Result<Vec<ThreadEventRecord>, CoreError> {
        let rows = match sqlx::query(
            "SELECT thread_id, seq, turn_id, payload_json, created_at_ms \
             FROM thread_events \
             WHERE thread_id = ? \
               AND kind IN ('tool_call_started', 'tool_call_updated', 'tool_call_finished') \
             ORDER BY seq ASC",
        )
        .bind(thread_id)
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_tool_call_events", err)),
        };
        let mut records = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_event_record(row) {
                Ok(record) => records.push(record),
                Err(err) => return Err(err),
            }
        }
        Ok(records)
    }

    /// The adapter configured for `provider_agent_id` in settings: native Claude Code for the
    /// bundled `claude-code` agent or any agent configured with that provider, else ACP.
    async fn provider_for_agent(&self, provider_agent_id: &str) -> Result<ProviderKind, CoreError> {
        if provider_agent_id == "claude-code" {
            return Ok(ProviderKind::ClaudeCode);
        }
        let settings = match self.get_settings().await {
            Ok(settings) => settings,
            Err(err) => return Err(err),
        };
        Ok(
            match settings
                .acp_agents
                .iter()
                .find(|agent| agent.id == provider_agent_id)
            {
                Some(agent) => agent.provider,
                None => ProviderKind::Acp,
            },
        )
    }

    /// Returns thread IDs in the database currently pointing at `worktree_path`.
    pub async fn list_worktree_thread_ids(
        &self,
        worktree_path: &str,
    ) -> Result<Vec<String>, CoreError> {
        let rows = match sqlx::query(
            "SELECT id FROM threads WHERE worktree_path = ? ORDER BY created_at_ms ASC",
        )
        .bind(worktree_path.trim())
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_worktree_thread_ids", err)),
        };
        let mut ids = Vec::with_capacity(rows.len());
        for row in rows {
            if let Ok(id) = row.try_get::<String, _>("id") {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    pub async fn rename_thread(&self, thread_id: &str, title: &str) -> Result<Thread, CoreError> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidInput(
                "thread title cannot be empty".to_string(),
            ));
        }
        let now_ms = now_epoch_ms();
        let res = match sqlx::query("UPDATE threads SET title = ?, updated_at_ms = ? WHERE id = ?")
            .bind(trimmed)
            .bind(now_ms)
            .bind(thread_id)
            .execute(self.db.writer())
            .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("rename_thread", err)),
        };
        if res.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("thread '{thread_id}'")));
        }

        let thread = match self.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(err),
        };
        self.bus.publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(thread)
    }

    /// Makes `thread_id` a chat of `bot_id`, with `preamble` waiting for its next turn.
    ///
    /// # Errors
    /// `NotFound` when the thread does not exist.
    pub async fn assign_thread_to_bot(
        &self,
        thread_id: &str,
        bot_id: &str,
        preamble: Option<&str>,
    ) -> Result<Thread, CoreError> {
        let res = match sqlx::query(
            "UPDATE threads SET bot_id = ?, pending_preamble = ?, updated_at_ms = ? WHERE id = ?",
        )
        .bind(bot_id)
        .bind(preamble)
        .bind(now_epoch_ms())
        .bind(thread_id)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("assign_thread_to_bot", err)),
        };
        if res.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("thread '{thread_id}'")));
        }

        let thread = match self.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(err),
        };
        self.bus.publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(thread)
    }

    /// Points a thread at another branch and/or worktree. `None` leaves a field alone and
    /// `Some(None)` clears it. A worktree path makes the thread a worktree thread; clearing it
    /// returns the thread to the project folder.
    pub async fn update_thread_workspace(
        &self,
        thread_id: &str,
        branch: Option<Option<String>>,
        worktree_path: Option<Option<String>>,
    ) -> Result<Thread, CoreError> {
        let existing = match self.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(err),
        };
        let normalize = |value: Option<String>| {
            value
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let next_branch = match branch {
            Some(value) => normalize(value),
            None => existing.branch.clone(),
        };
        let next_worktree = match worktree_path {
            Some(value) => normalize(value),
            None => existing.worktree_path.clone(),
        };
        let next_mode = if next_worktree.is_some() {
            WorkspaceMode::Worktree
        } else {
            WorkspaceMode::Local
        };
        let now_ms = now_epoch_ms();
        let updated = match sqlx::query(
            "UPDATE threads SET branch = ?, worktree_path = ?, workspace_mode = ?, updated_at_ms = ?
             WHERE id = ? AND (peer_worktree_only = 0
                OR ? <> (SELECT root_path FROM projects WHERE id = threads.project_id))",
        )
        .bind(&next_branch)
        .bind(&next_worktree)
        .bind(workspace_mode_str(next_mode))
        .bind(now_ms)
        .bind(thread_id)
        .bind(&next_worktree)
        .execute(self.db.writer())
        .await
        {
            Ok(updated) => updated,
            Err(err) => return Err(db_err("update_thread_workspace", err)),
        };
        if updated.rows_affected() == 0 {
            return match self.get_thread(thread_id).await {
                Ok(_) => Err(CoreError::InvalidInput(
                    "peer thread requires a worktree".to_string(),
                )),
                Err(err) => Err(err),
            };
        }
        let thread = match self.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(err),
        };
        self.bus.publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(thread)
    }

    /// Reads the thread's first non-empty user message and first non-empty assistant reply
    /// (excluding superseded turns) to seed title generation.
    pub async fn read_thread_title_context(
        &self,
        thread_id: &str,
    ) -> Result<(Option<String>, Option<String>), CoreError> {
        if let Err(err) = self.get_thread(thread_id).await {
            return Err(err);
        }

        let rows = match sqlx::query(
            "SELECT te.thread_id, te.seq, te.turn_id, te.payload_json, te.created_at_ms \
             FROM thread_events te \
             LEFT JOIN turns t ON te.turn_id = t.id \
             WHERE te.thread_id = ? \
               AND te.kind IN ('user_message', 'message_completed') \
               AND (t.status IS NULL OR t.status != 'superseded') \
             ORDER BY te.seq ASC",
        )
        .bind(thread_id)
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("read_thread_title_context", err)),
        };

        let mut first_user_message: Option<String> = None;
        let mut first_assistant_reply: Option<String> = None;

        for row in &rows {
            let record = match row_to_event_record(row) {
                Ok(record) => record,
                Err(err) => return Err(err),
            };
            match record.event {
                DurableEvent::UserMessage { text, .. }
                    if first_user_message.is_none() && !text.trim().is_empty() =>
                {
                    first_user_message = Some(text);
                }
                DurableEvent::MessageCompleted { text, .. }
                    if first_assistant_reply.is_none() && !text.trim().is_empty() =>
                {
                    first_assistant_reply = Some(text);
                }
                _ => {}
            }
            if first_user_message.is_some() && first_assistant_reply.is_some() {
                break;
            }
        }

        Ok((first_user_message, first_assistant_reply))
    }

    /// Reads the latest non-superseded user message and assistant reply for follow-up prompt
    /// suggestion generation.
    pub async fn read_thread_recent_exchange(
        &self,
        thread_id: &str,
    ) -> Result<(Option<String>, Option<String>), CoreError> {
        if let Err(err) = self.get_thread(thread_id).await {
            return Err(err);
        }

        let rows = match sqlx::query(
            "SELECT te.thread_id, te.seq, te.turn_id, te.payload_json, te.created_at_ms \
             FROM thread_events te \
             LEFT JOIN turns t ON te.turn_id = t.id \
             WHERE te.thread_id = ? \
               AND te.kind IN ('user_message', 'message_completed') \
               AND (t.status IS NULL OR t.status != 'superseded') \
             ORDER BY te.seq DESC \
             LIMIT 16",
        )
        .bind(thread_id)
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("read_thread_recent_exchange", err)),
        };

        let mut last_user_message: Option<String> = None;
        let mut last_assistant_reply: Option<String> = None;

        for row in &rows {
            let record = match row_to_event_record(row) {
                Ok(record) => record,
                Err(err) => return Err(err),
            };
            match record.event {
                DurableEvent::UserMessage { text, .. }
                    if last_user_message.is_none() && !text.trim().is_empty() =>
                {
                    last_user_message = Some(text);
                }
                DurableEvent::MessageCompleted { text, .. }
                    if last_assistant_reply.is_none() && !text.trim().is_empty() =>
                {
                    last_assistant_reply = Some(text);
                }
                _ => {}
            }
            if last_user_message.is_some() && last_assistant_reply.is_some() {
                break;
            }
        }

        Ok((last_user_message, last_assistant_reply))
    }

    /// Updates a thread's runtime approval mode and broadcasts `ThreadUpdated`.
    pub async fn set_thread_runtime_mode(
        &self,
        thread_id: &str,
        runtime_mode: RuntimeMode,
    ) -> Result<Thread, CoreError> {
        let now_ms = now_epoch_ms();
        let res = match sqlx::query(
            // Guard the write itself so a queued peer turn can never run above its ceiling.
            "UPDATE threads SET runtime_mode = ?, updated_at_ms = ? WHERE id = ?
             AND ((peer_client_id IS NULL AND peer_runtime_ceiling IS NULL)
               OR (peer_client_id IS NOT NULL AND ? <= CASE peer_runtime_ceiling
                 WHEN 'approval-required' THEN 1 WHEN 'auto-accept-edits' THEN 2
                 WHEN 'auto' THEN 3 WHEN 'full-access' THEN 4 ELSE 0 END))",
        )
        .bind(runtime_mode_str(runtime_mode))
        .bind(now_ms)
        .bind(thread_id)
        .bind(runtime_mode_rank(runtime_mode))
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("set_thread_runtime_mode", err)),
        };
        if res.rows_affected() == 0 {
            return match self.get_thread(thread_id).await {
                Ok(_) => Err(CoreError::InvalidInput(
                    "runtime mode exceeds peer ceiling".to_string(),
                )),
                Err(err) => Err(err),
            };
        }

        let thread = match self.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(err),
        };
        self.bus.publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(thread)
    }

    /// Updates a thread's interaction mode and broadcasts `ThreadUpdated`.
    pub async fn set_thread_interaction_mode(
        &self,
        thread_id: &str,
        interaction_mode: InteractionMode,
    ) -> Result<Thread, CoreError> {
        let now_ms = now_epoch_ms();
        let res = match sqlx::query(
            "UPDATE threads SET interaction_mode = ?, updated_at_ms = ? WHERE id = ?",
        )
        .bind(interaction_mode_str(interaction_mode))
        .bind(now_ms)
        .bind(thread_id)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("set_thread_interaction_mode", err)),
        };
        if res.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("thread '{thread_id}'")));
        }

        let thread = match self.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(err),
        };
        self.bus.publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(thread)
    }

    pub async fn archive_thread(
        &self,
        thread_id: &str,
        archived: bool,
    ) -> Result<Thread, CoreError> {
        let now_ms = now_epoch_ms();
        let archived_int: i64 = if archived { 1 } else { 0 };
        let res =
            match sqlx::query("UPDATE threads SET archived = ?, updated_at_ms = ? WHERE id = ?")
                .bind(archived_int)
                .bind(now_ms)
                .bind(thread_id)
                .execute(self.db.writer())
                .await
            {
                Ok(res) => res,
                Err(err) => return Err(db_err("archive_thread", err)),
            };
        if res.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("thread '{thread_id}'")));
        }

        let thread = match self.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(err),
        };
        self.bus.publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(thread)
    }

    pub async fn delete_thread(&self, thread_id: &str) -> Result<bool, CoreError> {
        let mut tx = match self.db.writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin delete_thread tx", err)),
        };

        let blob_paths = match self
            .collect_and_delete_thread_blob_rows(&mut tx, thread_id)
            .await
        {
            Ok(paths) => paths,
            Err(err) => return Err(err),
        };

        let res = match sqlx::query("DELETE FROM threads WHERE id = ?")
            .bind(thread_id)
            .execute(&mut *tx)
            .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("delete_thread", err)),
        };

        if let Err(err) = tx.commit().await {
            return Err(db_err("commit delete_thread tx", err));
        }

        let deleted = res.rows_affected() > 0;
        if deleted {
            self.bus.remove_thread(thread_id);
            self.unlink_thread_blob_files(thread_id, blob_paths);
            self.bus.publish_global(DurableEvent::ThreadDeleted {
                thread_id: thread_id.to_string(),
            });
        }
        Ok(deleted)
    }

    pub(crate) fn remove_thread_blobs(&self, thread_id: &str) {
        let dir = self.db.blobs_dir().join(thread_id);
        if dir.exists() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    pub async fn update_thread_status(
        &self,
        thread_id: &str,
        status: ThreadStatus,
        message: Option<String>,
    ) -> Result<ThreadEventRecord, CoreError> {
        let now_ms = now_epoch_ms();
        if let Err(err) = self
            .set_thread_status_internal(thread_id, status, now_ms)
            .await
        {
            return Err(err);
        }

        let record = match self
            .append_durable_event(
                thread_id,
                None,
                DurableEvent::ThreadStatusChanged {
                    thread_id: thread_id.to_string(),
                    status,
                    message,
                },
            )
            .await
        {
            Ok(rec) => rec,
            Err(err) => return Err(err),
        };

        if let Ok(thread) = self.get_thread(thread_id).await {
            self.bus
                .publish_global(DurableEvent::ThreadUpdated { thread });
        }

        Ok(record)
    }

    pub(crate) async fn set_thread_status_internal(
        &self,
        thread_id: &str,
        status: ThreadStatus,
        now_ms: i64,
    ) -> Result<(), CoreError> {
        let res = match sqlx::query("UPDATE threads SET status = ?, updated_at_ms = ? WHERE id = ?")
            .bind(thread_status_str(status))
            .bind(now_ms)
            .bind(thread_id)
            .execute(self.db.writer())
            .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("set_thread_status", err)),
        };
        if res.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("thread '{thread_id}'")));
        }
        Ok(())
    }

    /// Forgets the thread's provider session, so its next turn starts a fresh agent session
    /// instead of resuming the old one. The thread's messages stay.
    pub async fn clear_thread_provider_session_id(&self, thread_id: &str) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        match sqlx::query(
            "UPDATE threads SET provider_session_id = NULL, updated_at_ms = ? WHERE id = ?",
        )
        .bind(now_ms)
        .bind(thread_id)
        .execute(self.db.writer())
        .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("thread '{thread_id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("clear_thread_provider_session_id", err)),
        }
    }

    pub async fn update_thread_provider_session_id(
        &self,
        thread_id: &str,
        provider_session_id: &str,
    ) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        if let Err(err) = sqlx::query(
            "UPDATE threads SET provider_session_id = ?, updated_at_ms = ? WHERE id = ?",
        )
        .bind(provider_session_id)
        .bind(now_ms)
        .bind(thread_id)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("update_thread_provider_session_id", err));
        }
        Ok(())
    }

    pub async fn update_thread_model(
        &self,
        thread_id: &str,
        model: Option<&str>,
    ) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        if let Err(err) =
            sqlx::query("UPDATE threads SET model = ?, updated_at_ms = ? WHERE id = ?")
                .bind(model)
                .bind(now_ms)
                .bind(thread_id)
                .execute(self.db.writer())
                .await
        {
            return Err(db_err("update_thread_model", err));
        }
        Ok(())
    }

    /// Stores the ACP session options a thread runs with; an empty list clears them.
    pub async fn update_thread_config_values(
        &self,
        thread_id: &str,
        config_values: &[AgentConfigValue],
    ) -> Result<(), CoreError> {
        let config_values_json = if config_values.is_empty() {
            None
        } else {
            match serde_json::to_string(config_values) {
                Ok(json) => Some(json),
                Err(err) => {
                    return Err(CoreError::Serialization(format!(
                        "serialize thread config values: {err}"
                    )));
                }
            }
        };
        if let Err(err) = sqlx::query("UPDATE threads SET config_values_json = ? WHERE id = ?")
            .bind(config_values_json)
            .bind(thread_id)
            .execute(self.db.writer())
            .await
        {
            return Err(db_err("update_thread_config_values", err));
        }
        Ok(())
    }

    pub async fn update_thread_model_selection(
        &self,
        thread_id: &str,
        model: Option<&str>,
        provider_agent_id: Option<&str>,
    ) -> Result<Thread, CoreError> {
        let existing = match self.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        let next_agent_id = match provider_agent_id {
            Some(agent) if !agent.trim().is_empty() => agent.trim().to_string(),
            Some(_) => {
                return Err(CoreError::InvalidInput(
                    "provider_agent_id cannot be empty".to_string(),
                ));
            }
            None => existing.provider_agent_id.clone(),
        };
        let next_model = match model {
            Some(raw) if !raw.trim().is_empty() => Some(raw.trim().to_string()),
            _ => None,
        };
        let clear_session = next_agent_id != existing.provider_agent_id;
        let now_ms = now_epoch_ms();

        let res = match if clear_session {
            // The provider follows the agent, so a thread moved off Claude Code no longer
            // launches the new agent as Claude Code.
            let next_provider = match self.provider_for_agent(&next_agent_id).await {
                Ok(provider) => provider,
                Err(err) => return Err(err),
            };
            sqlx::query(
                "UPDATE threads SET model = ?, provider = ?, provider_agent_id = ?, provider_session_id = NULL, updated_at_ms = ? WHERE id = ?",
            )
            .bind(&next_model)
            .bind(provider_str(next_provider))
            .bind(&next_agent_id)
            .bind(now_ms)
            .bind(thread_id)
            .execute(self.db.writer())
            .await
        } else {
            sqlx::query(
                "UPDATE threads SET model = ?, provider_agent_id = ?, updated_at_ms = ? WHERE id = ?",
            )
            .bind(&next_model)
            .bind(&next_agent_id)
            .bind(now_ms)
            .bind(thread_id)
            .execute(self.db.writer())
            .await
        } {
            Ok(res) => res,
            Err(err) => return Err(db_err("update_thread_model_selection", err)),
        };

        if res.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("thread '{thread_id}'")));
        }

        let updated = match self.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(err),
        };
        self.bus.publish_global(DurableEvent::ThreadUpdated {
            thread: updated.clone(),
        });
        Ok(updated)
    }

    pub async fn list_turns(&self, thread_id: &str) -> Result<Vec<Turn>, CoreError> {
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {TURN_COLUMNS} FROM turns WHERE thread_id = ? ORDER BY turn_index ASC"
        )))
        .bind(thread_id)
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_turns", err)),
        };

        let mut turns = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_turn(row) {
                Ok(turn) => turns.push(turn),
                Err(err) => return Err(err),
            }
        }
        Ok(turns)
    }

    pub async fn create_turn(&self, thread_id: &str) -> Result<Turn, CoreError> {
        let now_ms = now_epoch_ms();
        let turn_id = Uuid::new_v4().to_string();

        let mut tx = match self.db.writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin create_turn tx", err)),
        };

        let max_row = match sqlx::query(
            "SELECT COALESCE(MAX(turn_index), 0) AS max_idx FROM turns WHERE thread_id = ?",
        )
        .bind(thread_id)
        .fetch_one(&mut *tx)
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("query max turn_index", err)),
        };
        let max_idx = match row_i64(&max_row, "max_idx") {
            Ok(idx) => idx,
            Err(err) => return Err(err),
        };
        let turn_index = max_idx + 1;

        if let Err(err) = sqlx::query(
            "INSERT INTO turns (id, thread_id, turn_index, status, started_at_ms) \
             VALUES (?, ?, ?, 'running', ?)",
        )
        .bind(&turn_id)
        .bind(thread_id)
        .bind(turn_index)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("insert turn", err));
        }

        // New work brings a settled or snoozed thread back to Active. A user's
        // explicit "keep active" choice stays.
        if let Err(err) = sqlx::query(
            "UPDATE threads SET settled_at_ms = NULL, snoozed_until_ms = NULL, snoozed_at_ms = NULL, \
             settled_override = CASE WHEN settled_override = 'settled' THEN NULL ELSE settled_override END \
             WHERE id = ?",
        )
        .bind(thread_id)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("wake thread for new turn", err));
        }

        if let Err(err) = sqlx::query(crate::usage_limit::CLEAR_LIMIT_FOR_NEW_TURN_SQL)
            .bind(thread_id)
            .execute(&mut *tx)
            .await
        {
            return Err(db_err("clear usage limit for new turn", err));
        }

        if let Err(err) = tx.commit().await {
            return Err(db_err("commit create_turn tx", err));
        }

        Ok(Turn {
            id: turn_id,
            thread_id: thread_id.to_string(),
            turn_index,
            status: TurnStatus::Running,
            head_sha: None,
            pre_turn_commit_sha: None,
            pre_turn_index_sha: None,
            pre_turn_ref: None,
            post_turn_commit_sha: None,
            post_turn_ref: None,
            input_tokens: None,
            output_tokens: None,
            context_used_tokens: None,
            context_window_tokens: None,
            cost_usd: None,
            started_at_ms: now_ms,
            finished_at_ms: None,
            checkpoint_status: None,
            checkpoint_warning: None,
            checkpoint_files: Vec::new(),
        })
    }

    /// One turn by ID, or `None` if it does not exist.
    pub async fn get_turn(&self, turn_id: &str) -> Result<Option<Turn>, CoreError> {
        let row = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {TURN_COLUMNS} FROM turns WHERE id = ?"
        )))
        .bind(turn_id)
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_turn", err)),
        };
        match row {
            Some(row) => match row_to_turn(&row) {
                Ok(turn) => Ok(Some(turn)),
                Err(err) => Err(err),
            },
            None => Ok(None),
        }
    }

    /// Counts committed `tool_call_started` events recorded for `turn_id`.
    pub async fn count_turn_tool_calls(
        &self,
        thread_id: &str,
        turn_id: &str,
    ) -> Result<i64, CoreError> {
        let row = match sqlx::query(
            "SELECT COUNT(*) AS count FROM thread_events \
             WHERE thread_id = ? AND turn_id = ? AND kind = 'tool_call_started'",
        )
        .bind(thread_id)
        .bind(turn_id)
        .fetch_one(self.db.reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("count_turn_tool_calls", err)),
        };
        row_i64(&row, "count")
    }

    /// Records a turn's pre-turn checkpoint (or why none was captured, via `status` and
    /// `warning`).
    ///
    /// # Errors
    /// `NotFound` when the turn does not exist.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_turn_pre_checkpoint(
        &self,
        turn_id: &str,
        head_sha: Option<&str>,
        pre_commit_sha: Option<&str>,
        pre_index_sha: Option<&str>,
        pre_ref: Option<&str>,
        status: &str,
        warning: Option<&str>,
    ) -> Result<(), CoreError> {
        let result = match sqlx::query(
            "UPDATE turns SET head_sha = ?, pre_turn_commit_sha = ?, pre_turn_index_sha = ?, \
             pre_turn_ref = ?, checkpoint_status = ?, checkpoint_warning = ? WHERE id = ?",
        )
        .bind(head_sha)
        .bind(pre_commit_sha)
        .bind(pre_index_sha)
        .bind(pre_ref)
        .bind(status)
        .bind(warning)
        .bind(turn_id)
        .execute(self.db.writer())
        .await
        {
            Ok(result) => result,
            Err(err) => return Err(db_err("set_turn_pre_checkpoint", err)),
        };
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("turn '{turn_id}'")));
        }
        Ok(())
    }

    /// Records a turn's post-turn checkpoint and the files it changed.
    ///
    /// # Errors
    /// `NotFound` when the turn does not exist.
    pub async fn set_turn_post_checkpoint(
        &self,
        turn_id: &str,
        post_commit_sha: Option<&str>,
        post_ref: Option<&str>,
        files: &[CheckpointFileSummary],
        status: &str,
        warning: Option<&str>,
    ) -> Result<(), CoreError> {
        let files_json = match serde_json::to_string(files) {
            Ok(json) => json,
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "encode checkpoint files: {err}"
                )));
            }
        };
        let result = match sqlx::query(
            "UPDATE turns SET post_turn_commit_sha = ?, post_turn_ref = ?, \
             checkpoint_files_json = ?, checkpoint_status = ?, checkpoint_warning = ? WHERE id = ?",
        )
        .bind(post_commit_sha)
        .bind(post_ref)
        .bind(&files_json)
        .bind(status)
        .bind(warning)
        .bind(turn_id)
        .execute(self.db.writer())
        .await
        {
            Ok(result) => result,
            Err(err) => return Err(db_err("set_turn_post_checkpoint", err)),
        };
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("turn '{turn_id}'")));
        }
        Ok(())
    }

    /// Marks every turn after `target_turn_index` as `superseded` (rows are kept for history)
    /// and returns their IDs in turn order. Already superseded turns are left out.
    pub async fn supersede_turns_after(
        &self,
        thread_id: &str,
        target_turn_index: i64,
    ) -> Result<Vec<String>, CoreError> {
        let mut tx = match self.db.writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin supersede_turns_after tx", err)),
        };
        let rows = match sqlx::query(
            "SELECT id FROM turns WHERE thread_id = ? AND turn_index > ? AND status != 'superseded' \
             ORDER BY turn_index ASC",
        )
        .bind(thread_id)
        .bind(target_turn_index)
        .fetch_all(&mut *tx)
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("select turns to supersede", err)),
        };
        let mut turn_ids = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_str(row, "id") {
                Ok(id) => turn_ids.push(id),
                Err(err) => return Err(err),
            }
        }
        if let Err(err) = sqlx::query(
            "UPDATE turns SET status = 'superseded' \
             WHERE thread_id = ? AND turn_index > ? AND status != 'superseded'",
        )
        .bind(thread_id)
        .bind(target_turn_index)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("supersede turns", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("commit supersede_turns_after tx", err));
        }
        Ok(turn_ids)
    }

    /// Stores the note and session-fork flag a rollback leaves for the thread's next turn,
    /// replacing any earlier pending state.
    ///
    /// # Errors
    /// `NotFound` when the thread does not exist.
    pub async fn set_thread_rollback_state(
        &self,
        thread_id: &str,
        note: Option<&str>,
        fork_session: bool,
    ) -> Result<(), CoreError> {
        let result = match sqlx::query(
            "UPDATE threads SET pending_rollback_note = ?, pending_fork_session = ? WHERE id = ?",
        )
        .bind(note)
        .bind(i64::from(fork_session))
        .bind(thread_id)
        .execute(self.db.writer())
        .await
        {
            Ok(result) => result,
            Err(err) => return Err(db_err("set_thread_rollback_state", err)),
        };
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("thread '{thread_id}'")));
        }
        Ok(())
    }

    /// Reads and clears the thread's pending rollback note and session-fork flag in one
    /// transaction, so only one turn ever consumes them.
    ///
    /// # Errors
    /// `NotFound` when the thread does not exist.
    pub async fn take_thread_rollback_state(
        &self,
        thread_id: &str,
    ) -> Result<(Option<String>, bool), CoreError> {
        let mut tx = match self.db.writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin take_thread_rollback_state tx", err)),
        };
        let row = match sqlx::query(
            "SELECT pending_rollback_note, pending_fork_session FROM threads WHERE id = ?",
        )
        .bind(thread_id)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(Some(row)) => row,
            Ok(None) => return Err(CoreError::NotFound(format!("thread '{thread_id}'"))),
            Err(err) => return Err(db_err("read thread rollback state", err)),
        };
        let note = match row_opt_str(&row, "pending_rollback_note") {
            Ok(note) => note,
            Err(err) => return Err(err),
        };
        let fork_session = match row_i64(&row, "pending_fork_session") {
            Ok(flag) => flag != 0,
            Err(err) => return Err(err),
        };
        if let Err(err) = sqlx::query(
            "UPDATE threads SET pending_rollback_note = NULL, pending_fork_session = 0 WHERE id = ?",
        )
        .bind(thread_id)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("clear thread rollback state", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("commit take_thread_rollback_state tx", err));
        }
        Ok((note, fork_session))
    }

    pub async fn finish_turn(
        &self,
        turn_id: &str,
        status: TurnStatus,
        context_used_tokens: Option<i64>,
        context_window_tokens: Option<i64>,
        cost_usd: Option<f64>,
    ) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        if let Err(err) = sqlx::query(
            "UPDATE turns SET status = ?, finished_at_ms = ?, \
             context_used_tokens = COALESCE(?, context_used_tokens), \
             context_window_tokens = COALESCE(?, context_window_tokens), \
             cost_usd = COALESCE(?, cost_usd) \
             WHERE id = ?",
        )
        .bind(turn_status_str(status))
        .bind(now_ms)
        .bind(context_used_tokens)
        .bind(context_window_tokens)
        .bind(cost_usd)
        .bind(turn_id)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("finish_turn", err));
        }
        Ok(())
    }

    async fn spill_json_value(
        &self,
        thread_id: &str,
        kind: &str,
        value: serde_json::Value,
    ) -> Result<serde_json::Value, CoreError> {
        let serialized = match serde_json::to_vec(&value) {
            Ok(bytes) => bytes,
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "serialize tool json for spill check: {err}"
                )));
            }
        };
        if serialized.len() <= crate::blobs::BLOB_SPILL_THRESHOLD_BYTES {
            return Ok(value);
        }
        let record = match self
            .store_blob(Some(thread_id), kind, "application/json", &serialized)
            .await
        {
            Ok(rec) => rec,
            Err(err) => return Err(err),
        };
        let lossy = String::from_utf8_lossy(&serialized);
        let preview = utf8_preview(&lossy, 4096);
        Ok(serde_json::json!({
            "truncated": true,
            "blobId": record.id,
            "byteLength": serialized.len(),
            "preview": preview,
        }))
    }

    async fn spill_text_string(
        &self,
        thread_id: &str,
        kind: &str,
        text: String,
    ) -> Result<String, CoreError> {
        if text.len() <= crate::blobs::BLOB_SPILL_THRESHOLD_BYTES {
            return Ok(text);
        }
        let record = match self
            .store_blob(
                Some(thread_id),
                kind,
                "text/plain; charset=utf-8",
                text.as_bytes(),
            )
            .await
        {
            Ok(rec) => rec,
            Err(err) => return Err(err),
        };
        let preview = utf8_preview(&text, 4096);
        Ok(format!(
            "{preview}\n...[truncated; full output in blob {}]",
            record.id
        ))
    }

    async fn spill_large_event_fields(
        &self,
        thread_id: &str,
        event: DurableEvent,
    ) -> Result<DurableEvent, CoreError> {
        match event {
            DurableEvent::ToolCallStarted {
                thread_id: event_thread_id,
                turn_id,
                call_id,
                title,
                tool_kind,
                raw_input,
                parent_call_id,
            } => {
                let raw_input = match self
                    .spill_json_value(thread_id, "tool_input", raw_input)
                    .await
                {
                    Ok(v) => v,
                    Err(err) => return Err(err),
                };
                Ok(DurableEvent::ToolCallStarted {
                    thread_id: event_thread_id,
                    turn_id,
                    call_id,
                    title,
                    tool_kind,
                    raw_input,
                    parent_call_id,
                })
            }
            DurableEvent::ToolCallUpdated {
                thread_id: event_thread_id,
                turn_id,
                call_id,
                status,
                title,
                output,
                raw_output,
                images,
            } => {
                let output = match output {
                    Some(text) => {
                        match self.spill_text_string(thread_id, "tool_output", text).await {
                            Ok(t) => Some(t),
                            Err(err) => return Err(err),
                        }
                    }
                    None => None,
                };
                let raw_output = match raw_output {
                    Some(val) => {
                        match self
                            .spill_json_value(thread_id, "tool_raw_output", val)
                            .await
                        {
                            Ok(v) => Some(v),
                            Err(err) => return Err(err),
                        }
                    }
                    None => None,
                };
                Ok(DurableEvent::ToolCallUpdated {
                    thread_id: event_thread_id,
                    turn_id,
                    call_id,
                    status,
                    title,
                    output,
                    raw_output,
                    images,
                })
            }
            DurableEvent::ToolCallFinished {
                thread_id: event_thread_id,
                turn_id,
                call_id,
                status,
                output,
                raw_output,
                images,
            } => {
                let output = match output {
                    Some(text) => {
                        match self.spill_text_string(thread_id, "tool_output", text).await {
                            Ok(t) => Some(t),
                            Err(err) => return Err(err),
                        }
                    }
                    None => None,
                };
                let raw_output = match raw_output {
                    Some(val) => {
                        match self
                            .spill_json_value(thread_id, "tool_raw_output", val)
                            .await
                        {
                            Ok(v) => Some(v),
                            Err(err) => return Err(err),
                        }
                    }
                    None => None,
                };
                Ok(DurableEvent::ToolCallFinished {
                    thread_id: event_thread_id,
                    turn_id,
                    call_id,
                    status,
                    output,
                    raw_output,
                    images,
                })
            }
            other => Ok(other),
        }
    }

    /// Transactionally increments `threads.last_seq` and inserts into `thread_events`,
    /// broadcasting to live subscribers ONLY AFTER the SQLite commit succeeds.
    pub async fn append_durable_event(
        &self,
        thread_id: &str,
        turn_id: Option<&str>,
        event: DurableEvent,
    ) -> Result<ThreadEventRecord, CoreError> {
        let records = match self
            .append_durable_events(thread_id, vec![(turn_id.map(str::to_string), event)])
            .await
        {
            Ok(records) => records,
            Err(err) => return Err(err),
        };
        match records.into_iter().next() {
            Some(record) => Ok(record),
            None => Err(CoreError::Database(
                "append_durable_events returned empty batch for single event".to_string(),
            )),
        }
    }

    /// Transactionally appends a batch of durable events for `thread_id` in order within a single
    /// SQLite transaction, advancing `threads.last_seq` once and broadcasting committed records
    /// ONLY AFTER the transaction commits.
    pub async fn append_durable_events(
        &self,
        thread_id: &str,
        events: Vec<(Option<String>, DurableEvent)>,
    ) -> Result<Vec<ThreadEventRecord>, CoreError> {
        if events.is_empty() {
            return Ok(Vec::new());
        }

        let mut prepared = Vec::with_capacity(events.len());
        for (turn_id, event) in events {
            let event = match self.spill_large_event_fields(thread_id, event).await {
                Ok(ev) => ev,
                Err(err) => return Err(err),
            };
            let payload_json = match serde_json::to_string(&event) {
                Ok(json) => json,
                Err(err) => {
                    return Err(CoreError::Serialization(format!(
                        "serialize durable event: {err}"
                    )));
                }
            };
            prepared.push((turn_id, event, payload_json));
        }

        let batch_len = match i64::try_from(prepared.len()) {
            Ok(len) => len,
            Err(_) => {
                return Err(CoreError::InvalidInput(
                    "durable event batch exceeds i64::MAX".to_string(),
                ));
            }
        };
        let now_ms = now_epoch_ms();

        let mut tx = match self.db.writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin append_durable_events tx", err)),
        };

        let end_seq =
            match Self::allocate_thread_sequences(&mut tx, thread_id, batch_len, now_ms).await {
                Ok(seq) => seq,
                Err(err) => return Err(err),
            };
        let first_seq = end_seq - batch_len + 1;

        let mut records = Vec::with_capacity(prepared.len());
        let mut became_limited = false;

        for (index, (turn_id, event, payload_json)) in prepared.into_iter().enumerate() {
            let offset = match i64::try_from(index) {
                Ok(offset) => offset,
                Err(_) => {
                    return Err(CoreError::InvalidInput(
                        "durable event index exceeds i64::MAX".to_string(),
                    ));
                }
            };
            let seq = first_seq + offset;

            let record = ThreadEventRecord {
                thread_id: thread_id.to_string(),
                seq,
                turn_id,
                event,
                created_at_ms: now_ms,
            };
            if let Err(err) = Self::insert_thread_event(&mut tx, &record, &payload_json).await {
                return Err(err);
            }

            if let DurableEvent::ContextUsage {
                turn_id: ref usage_turn_id,
                used,
                size,
                cost_usd,
                ..
            } = record.event
            {
                let used_i64 = i64::try_from(used).ok();
                let window_i64 = if size > 0 {
                    i64::try_from(size).ok()
                } else {
                    None
                };
                if let Err(err) = sqlx::query(
                    "UPDATE turns SET \
                     context_used_tokens = COALESCE(?, context_used_tokens), \
                     context_window_tokens = COALESCE(?, context_window_tokens), \
                     cost_usd = COALESCE(?, cost_usd) \
                     WHERE id = ?",
                )
                .bind(used_i64)
                .bind(window_i64)
                .bind(cost_usd)
                .bind(usage_turn_id)
                .execute(&mut *tx)
                .await
                {
                    return Err(db_err("update turn context usage", err));
                }
            }

            match crate::usage_limit::project_turn_end(&mut tx, thread_id, &record.event).await {
                Ok(limited) => {
                    if limited {
                        became_limited = true;
                    }
                }
                Err(err) => return Err(err),
            }

            records.push(record);
        }

        if let Err(err) = self.commit_thread_events(tx, &records).await {
            return Err(err);
        }
        if became_limited {
            self.after_usage_limit_recorded(thread_id).await;
        }

        Ok(records)
    }

    async fn allocate_thread_sequences(
        tx: &mut Transaction<'_, Sqlite>,
        thread_id: &str,
        batch_len: i64,
        now_ms: i64,
    ) -> Result<i64, CoreError> {
        let seq_row = match sqlx::query(
            "UPDATE threads SET last_seq = last_seq + ?, updated_at_ms = ? WHERE id = ? RETURNING last_seq",
        )
        .bind(batch_len)
        .bind(now_ms)
        .bind(thread_id)
        .fetch_optional(&mut **tx)
        .await
        {
            Ok(Some(row)) => row,
            Ok(None) => return Err(CoreError::NotFound(format!("thread '{thread_id}'"))),
            Err(err) => return Err(db_err("increment thread last_seq", err)),
        };

        row_i64(&seq_row, "last_seq")
    }

    async fn insert_thread_event(
        tx: &mut Transaction<'_, Sqlite>,
        record: &ThreadEventRecord,
        payload_json: &str,
    ) -> Result<(), CoreError> {
        if let Err(err) = sqlx::query(
                "INSERT INTO thread_events (thread_id, seq, turn_id, kind, payload_json, created_at_ms) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(&record.thread_id)
            .bind(record.seq)
            .bind(record.turn_id.as_deref())
            .bind(durable_event_kind(&record.event))
            .bind(payload_json)
            .bind(record.created_at_ms)
            .execute(&mut **tx)
            .await
            {
                return Err(db_err("insert thread_event", err));
            }

        Ok(())
    }

    pub(crate) async fn append_peer_request_event(
        &self,
        mut tx: Transaction<'_, Sqlite>,
        thread_id: String,
        turn_id: Option<String>,
        event: DurableEvent,
    ) -> Result<(), CoreError> {
        let payload_json = match serde_json::to_string(&event) {
            Ok(json) => json,
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "serialize peer request: {err}"
                )));
            }
        };
        let now_ms = now_epoch_ms();
        let seq = match Self::allocate_thread_sequences(&mut tx, &thread_id, 1, now_ms).await {
            Ok(seq) => seq,
            Err(err) => return Err(err),
        };
        let record = ThreadEventRecord {
            thread_id,
            turn_id,
            seq,
            event,
            created_at_ms: now_ms,
        };
        if let Err(err) = Self::insert_thread_event(&mut tx, &record, &payload_json).await {
            return Err(err);
        }
        self.commit_thread_events(tx, &[record]).await
    }

    async fn commit_thread_events(
        &self,
        tx: Transaction<'_, Sqlite>,
        records: &[ThreadEventRecord],
    ) -> Result<(), CoreError> {
        if let Err(err) = tx.commit().await {
            return Err(db_err("commit append_durable_events tx", err));
        }

        for record in records {
            self.bus.publish_committed_thread_event(record.clone());
            if let DurableEvent::ThreadStatusChanged { .. } = record.event {
                self.bus.publish_global(record.event.clone());
            }
        }
        Ok(())
    }

    /// Publishes an unsequenced ephemeral streaming delta to live subscribers.
    pub fn publish_ephemeral_delta(&self, thread_id: &str, delta: EphemeralDelta) {
        self.bus.publish_delta(thread_id, delta);
    }

    /// Race-free subscription: subscribes to the broadcast channel FIRST,
    /// then reads SQLite replay (`seq > after_seq`), in-flight buffers, and pending approvals.
    pub async fn subscribe_thread(
        &self,
        thread_id: &str,
        after_seq: i64,
    ) -> Result<ThreadSubscription, CoreError> {
        self.subscribe_thread_window(thread_id, after_seq, None)
            .await
    }

    /// `subscribe_thread`, replaying on a first subscribe (`after_seq` 0) only the content of the
    /// newest `tail_turns` turns. Thread state (queue, mode, status, rollbacks) is always
    /// replayed; older turns come from `read_thread_history_page`.
    pub async fn subscribe_thread_window(
        &self,
        thread_id: &str,
        after_seq: i64,
        tail_turns: Option<u32>,
    ) -> Result<ThreadSubscription, CoreError> {
        let live_rx = self.bus.subscribe_thread_channel(thread_id);

        let thread = match self.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        let turns = match self.list_turns(thread_id).await {
            Ok(turns) => turns,
            Err(err) => return Err(err),
        };

        let history_start_turn_index = match tail_turns {
            Some(count) if after_seq == 0 && count > 0 => {
                match self.history_window_start(thread_id, i64::MAX, count).await {
                    Ok(start) => start,
                    Err(err) => return Err(err),
                }
            }
            _ => None,
        };

        let event_rows = match history_start_turn_index {
            Some(start_turn_index) => {
                // Split into two mathematically disjoint branches so SQLite avoids scanning the
                // thread's entire `thread_events` history:
                // - Branch 1 reads thread-state rows from `idx_thread_events_thread_state`.
                // - Branch 2 drives from `idx_turns_thread` and probes `idx_thread_events_turn_id`.
                // `CROSS JOIN` pins join order and unary `+` keeps `sqlite_autoindex_thread_events_1`
                // from being chosen even after `ANALYZE` (which otherwise scans every event of the
                // thread to skip sorting). Branch 2 requires `te.turn_id = tu.id` (non-NULL) and
                // `te.kind IN TURN_CONTENT_EVENT_KINDS_SQL`, so it cannot overlap Branch 1.
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "SELECT thread_id, seq, turn_id, payload_json, created_at_ms \
                     FROM thread_events \
                     WHERE thread_id = ?1 AND seq > ?2 \
                       AND (turn_id IS NULL OR kind NOT IN {TURN_CONTENT_EVENT_KINDS_SQL}) \
                     UNION ALL \
                     SELECT te.thread_id, te.seq, te.turn_id, te.payload_json, te.created_at_ms \
                     FROM turns AS tu \
                     CROSS JOIN thread_events AS te ON te.turn_id = tu.id \
                     WHERE tu.thread_id = ?1 AND tu.turn_index >= ?3 \
                       AND +te.thread_id = ?1 AND +te.seq > ?2 \
                       AND te.kind IN {TURN_CONTENT_EVENT_KINDS_SQL} \
                     ORDER BY seq ASC"
                )))
                .bind(thread_id)
                .bind(after_seq)
                .bind(start_turn_index)
                .fetch_all(self.db.reader())
                .await
            }
            None => {
                sqlx::query(
                    "SELECT thread_id, seq, turn_id, payload_json, created_at_ms \
                     FROM thread_events WHERE thread_id = ? AND seq > ? ORDER BY seq ASC",
                )
                .bind(thread_id)
                .bind(after_seq)
                .fetch_all(self.db.reader())
                .await
            }
        };
        let event_rows = match event_rows {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("query thread_events after_seq", err)),
        };

        let mut events = Vec::with_capacity(event_rows.len());
        let mut last_replayed_seq = after_seq;
        for row in &event_rows {
            match row_to_event_record(row) {
                Ok(rec) => {
                    if rec.seq > last_replayed_seq {
                        last_replayed_seq = rec.seq;
                    }
                    events.push(rec);
                }
                Err(err) => return Err(err),
            }
        }

        let pending_approvals = match self.list_pending_approvals(Some(thread_id)).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        let pending_user_inputs = match self.list_pending_user_inputs(Some(thread_id)).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        let in_flight =
            self.bus
                .snapshot_in_flight(thread_id, pending_approvals, pending_user_inputs);

        Ok(ThreadSubscription {
            initial: ThreadSubscribeResult {
                thread,
                turns,
                events,
                in_flight,
                last_replayed_seq,
                history_start_turn_index,
            },
            live_rx,
        })
    }

    /// The content events of the `turn_count` turns (not counting rolled-back ones) before
    /// `before_turn_index`, or of every older turn when `turn_count` is `None`.
    pub async fn read_thread_history_page(
        &self,
        thread_id: &str,
        before_turn_index: i64,
        turn_count: Option<u32>,
    ) -> Result<ThreadHistoryPageResult, CoreError> {
        let window_start = match turn_count {
            Some(count) if count > 0 => {
                match self
                    .history_window_start(thread_id, before_turn_index, count)
                    .await
                {
                    Ok(start) => start,
                    Err(err) => return Err(err),
                }
            }
            _ => None,
        };
        // `CROSS JOIN` and `+te.thread_id` keep SQLite driving from `idx_turns_thread` into
        // `idx_thread_events_turn_id` rather than scanning every event of the thread in `seq` order.
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT te.thread_id, te.seq, te.turn_id, te.payload_json, te.created_at_ms \
             FROM turns AS tu \
             CROSS JOIN thread_events AS te ON te.turn_id = tu.id \
             WHERE tu.thread_id = ?1 AND tu.turn_index >= ?2 AND tu.turn_index < ?3 \
               AND +te.thread_id = ?1 \
               AND te.kind IN {TURN_CONTENT_EVENT_KINDS_SQL} \
             ORDER BY te.seq ASC"
        )))
        .bind(thread_id)
        .bind(match window_start {
            Some(start) => start,
            None => i64::MIN,
        })
        .bind(before_turn_index)
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("read_thread_history_page", err)),
        };
        let mut events = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_event_record(row) {
                Ok(record) => events.push(record),
                Err(err) => return Err(err),
            }
        }
        Ok(ThreadHistoryPageResult {
            events,
            history_start_turn_index: window_start,
        })
    }

    /// The lowest `turn_index` of the newest `turn_count` turns below `before_turn_index`
    /// (rolled-back turns in that range are included but not counted), when older turns remain
    /// below it; `None` when that range already reaches the thread's first turn.
    async fn history_window_start(
        &self,
        thread_id: &str,
        before_turn_index: i64,
        turn_count: u32,
    ) -> Result<Option<i64>, CoreError> {
        let start = match sqlx::query_scalar::<_, i64>(
            "SELECT turn_index FROM turns WHERE thread_id = ? AND turn_index < ? \
             AND status != 'superseded' ORDER BY turn_index DESC LIMIT 1 OFFSET ?",
        )
        .bind(thread_id)
        .bind(before_turn_index)
        .bind(i64::from(turn_count.saturating_sub(1)))
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(Some(start)) => start,
            Ok(None) => return Ok(None),
            Err(err) => return Err(db_err("history_window_start", err)),
        };
        match sqlx::query_scalar::<_, i64>(
            "SELECT EXISTS (SELECT 1 FROM turns WHERE thread_id = ? AND turn_index < ?)",
        )
        .bind(thread_id)
        .bind(start)
        .fetch_one(self.db.reader())
        .await
        {
            Ok(0) => Ok(None),
            Ok(_) => Ok(Some(start)),
            Err(err) => Err(db_err("history_window_start older turns", err)),
        }
    }

    /// Builds a minimal `ThreadSubscribeResult` containing only the durable events needed to
    /// project a single tool call (`item-tool-<call_id>`), using `idx_thread_events_thread_call_id`.
    ///
    /// Returns `Ok(None)` when no matching tool event exists, or when the tool call is a
    /// provider-native subagent call whose projected `progress` depends on child tool calls, so
    /// callers can fall back to `subscribe_thread`.
    pub async fn read_thread_tool_item_snapshot(
        &self,
        thread_id: &str,
        call_id: &str,
    ) -> Result<Option<ThreadSubscribeResult>, CoreError> {
        if call_id.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "call_id must not be empty".to_string(),
            ));
        }

        let thread = match self.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        let turns = match self.list_turns(thread_id).await {
            Ok(turns) => turns,
            Err(err) => return Err(err),
        };

        let event_rows = match sqlx::query(
            "SELECT thread_id, seq, turn_id, payload_json, created_at_ms \
             FROM thread_events \
             WHERE thread_id = ? \
               AND call_id = ? \
               AND call_id IS NOT NULL \
               AND kind IN ('tool_call_started', 'tool_call_updated', 'tool_call_finished') \
             ORDER BY seq ASC",
        )
        .bind(thread_id)
        .bind(call_id)
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("query thread tool item events", err)),
        };

        if event_rows.is_empty() {
            return Ok(None);
        }

        let mut events = Vec::with_capacity(event_rows.len());
        let mut parent_call_ids = Vec::new();
        for row in &event_rows {
            let record = match row_to_event_record(row) {
                Ok(rec) => rec,
                Err(err) => return Err(err),
            };
            if let DurableEvent::ToolCallStarted {
                title,
                raw_input,
                parent_call_id,
                ..
            } = &record.event
            {
                if is_potential_native_subagent_call(title, raw_input) {
                    return Ok(None);
                }
                if let Some(parent_id) = parent_call_id
                    && !parent_id.is_empty()
                    && !parent_call_ids.contains(parent_id)
                {
                    parent_call_ids.push(parent_id.clone());
                }
            }
            events.push(record);
        }

        // Include the direct parent's `tool_call_started` so client projection preserves
        // `parentItemId` and drops children of web-fetch agents identically to a full replay.
        for parent_id in parent_call_ids {
            let parent_rows = match sqlx::query(
                "SELECT thread_id, seq, turn_id, payload_json, created_at_ms \
                 FROM thread_events \
                 WHERE thread_id = ? \
                   AND call_id = ? \
                   AND call_id IS NOT NULL \
                   AND kind = 'tool_call_started' \
                 ORDER BY seq ASC",
            )
            .bind(thread_id)
            .bind(&parent_id)
            .fetch_all(self.db.reader())
            .await
            {
                Ok(rows) => rows,
                Err(err) => return Err(db_err("query parent tool_call_started", err)),
            };
            for row in &parent_rows {
                let record = match row_to_event_record(row) {
                    Ok(rec) => rec,
                    Err(err) => return Err(err),
                };
                if !events.iter().any(|existing| existing.seq == record.seq) {
                    events.push(record);
                }
            }
        }
        events.sort_by_key(|record| record.seq);

        let last_replayed_seq = events.iter().fold(0i64, |max, rec| max.max(rec.seq));
        let pending_approvals = match self.list_pending_approvals(Some(thread_id)).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        let pending_user_inputs = match self.list_pending_user_inputs(Some(thread_id)).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        let in_flight =
            self.bus
                .snapshot_in_flight(thread_id, pending_approvals, pending_user_inputs);

        Ok(Some(ThreadSubscribeResult {
            thread,
            turns,
            events,
            in_flight,
            last_replayed_seq,
            history_start_turn_index: None,
        }))
    }

    /// Reads the latest full output and raw output for a tool call on `thread_id`, resolving any
    /// spilled blob references and capping oversized payloads at 4 MiB.
    pub async fn read_tool_output(
        &self,
        thread_id: &str,
        call_id: &str,
    ) -> Result<ThreadToolOutputResult, CoreError> {
        if call_id.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "call_id must not be empty".to_string(),
            ));
        }
        if let Err(err) = self.get_thread(thread_id).await {
            return Err(err);
        }

        let rows = match sqlx::query(
            "SELECT thread_id, seq, turn_id, payload_json, created_at_ms \
             FROM thread_events \
             WHERE thread_id = ? \
               AND call_id = ? \
               AND call_id IS NOT NULL \
               AND kind IN ('tool_call_started', 'tool_call_updated', 'tool_call_finished') \
             ORDER BY seq ASC",
        )
        .bind(thread_id)
        .bind(call_id)
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("query tool_output events", err)),
        };

        let mut found = false;
        let mut latest_output: Option<String> = None;
        let mut latest_raw_output: Option<serde_json::Value> = None;
        let mut latest_images: Vec<kingscode_protocol::ToolOutputImageRef> = Vec::new();

        for row in &rows {
            let record = match row_to_event_record(row) {
                Ok(rec) => rec,
                Err(err) => return Err(err),
            };
            match record.event {
                DurableEvent::ToolCallStarted {
                    call_id: ev_call_id,
                    ..
                } if ev_call_id == call_id => {
                    found = true;
                }
                DurableEvent::ToolCallUpdated {
                    call_id: ev_call_id,
                    output,
                    raw_output,
                    images,
                    ..
                }
                | DurableEvent::ToolCallFinished {
                    call_id: ev_call_id,
                    output,
                    raw_output,
                    images,
                    ..
                } if ev_call_id == call_id => {
                    found = true;
                    if !images.is_empty() {
                        latest_images = images;
                    }
                    if output.as_ref().is_some_and(|text| !text.is_empty()) {
                        latest_output = output;
                        latest_raw_output = raw_output;
                    } else if raw_output.as_ref().is_some_and(|val| !val.is_null()) {
                        latest_output = None;
                        latest_raw_output = raw_output;
                    }
                }
                _ => {}
            }
        }

        if !found {
            return Ok(ThreadToolOutputResult {
                found: false,
                output: None,
                raw_output: None,
                truncated: false,
                images: Vec::new(),
            });
        }

        let mut truncated = false;
        let resolved_output = match latest_output {
            Some(text) => {
                if let Some(blob_id) = extract_spilled_text_blob_id(&text) {
                    match self
                        .read_blob_range(blob_id, 0, MAX_TOOL_OUTPUT_READ_BYTES + 1)
                        .await
                    {
                        Ok((_, bytes)) => {
                            let (decoded, was_capped) = decode_capped_utf8_bytes(&bytes);
                            if was_capped {
                                truncated = true;
                            }
                            Some(decoded)
                        }
                        Err(CoreError::NotFound(_)) => {
                            truncated = true;
                            Some(text)
                        }
                        Err(err) => return Err(err),
                    }
                } else {
                    let (capped, was_capped) = cap_utf8_tool_output(text);
                    if was_capped {
                        truncated = true;
                    }
                    Some(capped)
                }
            }
            None => None,
        };

        // Avoid sending a second multi-megabyte payload when `output` already holds resolved text.
        let resolved_raw_output = match latest_raw_output {
            Some(val) if resolved_output.is_none() => {
                if let Some(blob_id) = extract_spilled_json_blob_id(&val) {
                    match self
                        .read_blob_range(blob_id, 0, MAX_TOOL_OUTPUT_READ_BYTES + 1)
                        .await
                    {
                        Ok((_, bytes)) => {
                            if bytes.len() > MAX_TOOL_OUTPUT_READ_BYTES {
                                truncated = true;
                                let (capped, _) = decode_capped_utf8_bytes(&bytes);
                                Some(serde_json::Value::String(capped))
                            } else {
                                match serde_json::from_slice::<serde_json::Value>(&bytes) {
                                    Ok(parsed) => Some(parsed),
                                    Err(_) => Some(serde_json::Value::String(
                                        String::from_utf8_lossy(&bytes).into_owned(),
                                    )),
                                }
                            }
                        }
                        Err(CoreError::NotFound(_)) => {
                            truncated = true;
                            Some(val)
                        }
                        Err(err) => return Err(err),
                    }
                } else {
                    Some(val)
                }
            }
            Some(val) if extract_spilled_json_blob_id(&val).is_none() => Some(val),
            _ => None,
        };

        Ok(ThreadToolOutputResult {
            found: true,
            output: resolved_output,
            raw_output: resolved_raw_output,
            truncated,
            images: latest_images,
        })
    }

    pub async fn insert_pending_approval(
        &self,
        thread_id: &str,
        turn_id: Option<&str>,
        tool_name: &str,
        summary: &str,
        payload: serde_json::Value,
        rule_candidate: Option<ApprovalRuleCandidate>,
    ) -> Result<PendingApproval, CoreError> {
        let id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();
        let payload_json = match serde_json::to_string(&payload) {
            Ok(json) => json,
            Err(err) => return Err(CoreError::Serialization(format!("encode approval: {err}"))),
        };
        let rule_candidate_json = match &rule_candidate {
            Some(candidate) => match serde_json::to_string(candidate) {
                Ok(json) => Some(json),
                Err(err) => {
                    return Err(CoreError::Serialization(format!(
                        "encode approval rule candidate: {err}"
                    )));
                }
            },
            None => None,
        };

        if let Err(err) = sqlx::query(
            "INSERT INTO pending_approvals (id, thread_id, turn_id, tool_name, summary, payload_json, status, created_at_ms, resolved_at_ms, rule_candidate_json) \
             VALUES (?, ?, ?, ?, ?, ?, 'pending', ?, NULL, ?)",
        )
        .bind(&id)
        .bind(thread_id)
        .bind(turn_id)
        .bind(tool_name)
        .bind(summary)
        .bind(&payload_json)
        .bind(now_ms)
        .bind(&rule_candidate_json)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("insert pending_approval", err));
        }

        Ok(PendingApproval {
            id,
            thread_id: thread_id.to_string(),
            turn_id: turn_id.map(str::to_string),
            tool_name: tool_name.to_string(),
            summary: summary.to_string(),
            payload,
            status: ApprovalStatus::Pending,
            created_at_ms: now_ms,
            resolved_at_ms: None,
            rule_candidate,
        })
    }

    /// Inserts a pending user-input (form elicitation) request for `thread_id`.
    pub async fn insert_pending_user_input(
        &self,
        thread_id: &str,
        turn_id: Option<&str>,
        message: &str,
        requested_schema: serde_json::Value,
    ) -> Result<PendingUserInput, CoreError> {
        let id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();
        let requested_schema_json = match serde_json::to_string(&requested_schema) {
            Ok(json) => json,
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "encode user input schema: {err}"
                )));
            }
        };

        if let Err(err) = sqlx::query(
            "INSERT INTO pending_user_inputs (id, thread_id, turn_id, message, requested_schema_json, status, content_json, created_at_ms, resolved_at_ms) \
             VALUES (?, ?, ?, ?, ?, 'pending', NULL, ?, NULL)",
        )
        .bind(&id)
        .bind(thread_id)
        .bind(turn_id)
        .bind(message)
        .bind(&requested_schema_json)
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("insert pending_user_input", err));
        }

        Ok(PendingUserInput {
            id,
            thread_id: thread_id.to_string(),
            turn_id: turn_id.map(str::to_string),
            message: message.to_string(),
            requested_schema,
            status: UserInputStatus::Pending,
            content: None,
            created_at_ms: now_ms,
            resolved_at_ms: None,
        })
    }

    /// Checks a permission request against explicit approval rules and the thread's runtime mode.
    pub async fn evaluate_approval_rules(
        &self,
        thread_id: &str,
        subject: &PermissionSubject,
    ) -> Result<RuleVerdict, CoreError> {
        let thread_row = match sqlx::query(
            "SELECT runtime_mode, provider_agent_id, project_id FROM threads WHERE id = ?",
        )
        .bind(thread_id)
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("evaluate_approval_rules thread", err)),
        };

        let Some(thread_row) = thread_row else {
            return Ok(RuleVerdict::Ask);
        };
        let runtime_mode_raw = match row_str(&thread_row, "runtime_mode") {
            Ok(v) => v,
            Err(err) => return Err(err),
        };
        let runtime_mode = match parse_runtime_mode(&runtime_mode_raw) {
            Ok(mode) => mode,
            Err(err) => return Err(err),
        };

        let base_verdict = if subject.subject == RuleSubject::Unmatchable {
            RuleVerdict::Ask
        } else {
            let provider_agent_id = match row_str(&thread_row, "provider_agent_id") {
                Ok(v) => v,
                Err(err) => return Err(err),
            };
            let project_id = match row_str(&thread_row, "project_id") {
                Ok(v) => v,
                Err(err) => return Err(err),
            };
            let rows = match sqlx::query(
                "SELECT tool_kind, pattern, decision FROM approval_rules \
                 WHERE provider_agent_id = ? AND tool_kind = ? \
                   AND (project_id = ? OR project_id IS NULL)",
            )
            .bind(&provider_agent_id)
            .bind(&subject.tool_kind)
            .bind(&project_id)
            .fetch_all(self.db.reader())
            .await
            {
                Ok(rows) => rows,
                Err(err) => return Err(db_err("evaluate_approval_rules", err)),
            };

            let mut rules = Vec::with_capacity(rows.len());
            for row in &rows {
                let decision = match row_str(row, "decision") {
                    Ok(raw) => match raw.as_str() {
                        "allow" => RuleDecision::Allow,
                        "deny" => RuleDecision::Deny,
                        other => {
                            return Err(CoreError::Serialization(format!(
                                "unknown approval rule decision '{other}'"
                            )));
                        }
                    },
                    Err(err) => return Err(err),
                };
                let tool_kind = match row_str(row, "tool_kind") {
                    Ok(v) => v,
                    Err(err) => return Err(err),
                };
                let pattern = match row_str(row, "pattern") {
                    Ok(v) => v,
                    Err(err) => return Err(err),
                };
                rules.push(ApprovalRule {
                    tool_kind,
                    pattern,
                    decision,
                });
            }
            evaluate_rules(&rules, subject)
        };

        if base_verdict == RuleVerdict::Deny {
            return Ok(RuleVerdict::Deny);
        }
        if subject.touches_git {
            return Ok(RuleVerdict::Ask);
        }
        match runtime_mode {
            RuntimeMode::FullAccess | RuntimeMode::Auto => Ok(RuleVerdict::Allow),
            RuntimeMode::AutoAcceptEdits => {
                if is_auto_accept_edits_allowed(subject) {
                    Ok(RuleVerdict::Allow)
                } else {
                    Ok(base_verdict)
                }
            }
            RuntimeMode::ApprovalRequired => Ok(base_verdict),
        }
    }

    /// Saved approval rules newest first: one project's rules plus global rules, or every rule
    /// when `project_id` is `None`.
    pub async fn list_approval_rules(
        &self,
        project_id: Option<&str>,
    ) -> Result<Vec<ApprovalRuleRecord>, CoreError> {
        let rows = match project_id {
            Some(pid) => {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "SELECT {APPROVAL_RULE_COLUMNS} FROM approval_rules \
                     WHERE project_id = ? OR project_id IS NULL \
                     ORDER BY created_at_ms DESC, id ASC"
                )))
                .bind(pid)
                .fetch_all(self.db.reader())
                .await
            }
            None => {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "SELECT {APPROVAL_RULE_COLUMNS} FROM approval_rules \
                     ORDER BY created_at_ms DESC, id ASC"
                )))
                .fetch_all(self.db.reader())
                .await
            }
        };
        let rows = match rows {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_approval_rules", err)),
        };
        let mut rules = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_approval_rule(row) {
                Ok(rule) => rules.push(rule),
                Err(err) => return Err(err),
            }
        }
        Ok(rules)
    }

    /// Saves an approval rule. A rule with the same scope (project or global), agent, tool kind
    /// and normalized pattern keeps its ID and gets the new decision.
    ///
    /// # Errors
    /// `InvalidInput` for an empty agent ID or a pattern `validate_rule_pattern` rejects;
    /// `NotFound` for an unknown project.
    pub async fn upsert_approval_rule(
        &self,
        params: &ApprovalRulesUpsertParams,
    ) -> Result<ApprovalRuleRecord, CoreError> {
        let provider_agent_id = params.provider_agent_id.trim();
        if provider_agent_id.is_empty() {
            return Err(CoreError::InvalidInput(
                "approval rule needs a provider agent ID".to_string(),
            ));
        }
        let tool_kind = params.tool_kind.trim().to_ascii_lowercase();
        let pattern = match validate_rule_pattern(&tool_kind, &params.pattern) {
            Ok(pattern) => pattern,
            Err(message) => return Err(CoreError::InvalidInput(message)),
        };
        let project_id = match params.project_id.as_deref().map(str::trim) {
            Some(pid) if !pid.is_empty() => Some(pid.to_string()),
            _ => None,
        };
        if let Some(pid) = project_id.as_deref()
            && let Err(err) = self.get_project(pid).await
        {
            return Err(err);
        }
        let decision = approval_rule_decision_str(params.decision);

        let mut tx = match self.db.writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin upsert_approval_rule tx", err)),
        };
        // `project_id = NULL` never matches, so the global scope needs its own query (and has
        // its own partial unique index).
        let existing =
            match project_id.as_deref() {
                Some(pid) => sqlx::query(
                    "SELECT id FROM approval_rules WHERE project_id = ? AND provider_agent_id = ? \
                     AND tool_kind = ? AND pattern = ?",
                )
                .bind(pid)
                .bind(provider_agent_id)
                .bind(&tool_kind)
                .bind(&pattern)
                .fetch_optional(&mut *tx)
                .await,
                None => {
                    sqlx::query(
                        "SELECT id FROM approval_rules WHERE project_id IS NULL \
                     AND provider_agent_id = ? AND tool_kind = ? AND pattern = ?",
                    )
                    .bind(provider_agent_id)
                    .bind(&tool_kind)
                    .bind(&pattern)
                    .fetch_optional(&mut *tx)
                    .await
                }
            };
        let rule_id = match existing {
            Ok(Some(row)) => {
                let id = match row_str(&row, "id") {
                    Ok(id) => id,
                    Err(err) => return Err(err),
                };
                if let Err(err) = sqlx::query("UPDATE approval_rules SET decision = ? WHERE id = ?")
                    .bind(decision)
                    .bind(&id)
                    .execute(&mut *tx)
                    .await
                {
                    return Err(db_err("update approval rule", err));
                }
                id
            }
            Ok(None) => {
                let id = Uuid::new_v4().to_string();
                if let Err(err) = sqlx::query(
                    "INSERT INTO approval_rules \
                     (id, project_id, provider_agent_id, tool_kind, pattern, decision, created_at_ms) \
                     VALUES (?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(&id)
                .bind(&project_id)
                .bind(provider_agent_id)
                .bind(&tool_kind)
                .bind(&pattern)
                .bind(decision)
                .bind(now_epoch_ms())
                .execute(&mut *tx)
                .await
                {
                    return Err(db_err("insert approval rule", err));
                }
                id
            }
            Err(err) => return Err(db_err("find approval rule", err)),
        };
        let row = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {APPROVAL_RULE_COLUMNS} FROM approval_rules WHERE id = ?"
        )))
        .bind(&rule_id)
        .fetch_one(&mut *tx)
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("read approval rule", err)),
        };
        let rule = match row_to_approval_rule(&row) {
            Ok(rule) => rule,
            Err(err) => return Err(err),
        };
        if let Err(err) = tx.commit().await {
            return Err(db_err("commit upsert_approval_rule tx", err));
        }
        Ok(rule)
    }

    /// Deletes an approval rule; `false` when no rule had that ID.
    pub async fn delete_approval_rule(&self, rule_id: &str) -> Result<bool, CoreError> {
        match sqlx::query("DELETE FROM approval_rules WHERE id = ?")
            .bind(rule_id)
            .execute(self.db.writer())
            .await
        {
            Ok(result) => Ok(result.rows_affected() > 0),
            Err(err) => Err(db_err("delete_approval_rule", err)),
        }
    }

    pub async fn list_pending_approvals(
        &self,
        thread_id: Option<&str>,
    ) -> Result<Vec<PendingApproval>, CoreError> {
        let rows = match thread_id {
            Some(tid) => {
                sqlx::query(
                    "SELECT id, thread_id, turn_id, tool_name, summary, payload_json, status, created_at_ms, resolved_at_ms, rule_candidate_json \
                     FROM pending_approvals WHERE thread_id = ? AND status = 'pending' ORDER BY created_at_ms ASC",
                )
                .bind(tid)
                .fetch_all(self.db.reader())
                .await
            }
            None => {
                sqlx::query(
                    "SELECT id, thread_id, turn_id, tool_name, summary, payload_json, status, created_at_ms, resolved_at_ms, rule_candidate_json \
                     FROM pending_approvals WHERE status = 'pending' ORDER BY created_at_ms ASC",
                )
                .fetch_all(self.db.reader())
                .await
            }
        };

        let rows = match rows {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_pending_approvals", err)),
        };

        let mut list = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_approval(row) {
                Ok(item) => list.push(item),
                Err(err) => return Err(err),
            }
        }
        Ok(list)
    }

    /// Counts approvals still waiting on the user, across all threads, without loading them.
    pub async fn count_pending_approvals(&self) -> Result<u32, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM pending_approvals WHERE status = 'pending'",
        )
        .fetch_one(self.db.reader())
        .await
        {
            Ok(count) => match u32::try_from(count) {
                Ok(count) => Ok(count),
                Err(_) => Ok(u32::MAX),
            },
            Err(err) => Err(db_err("count_pending_approvals", err)),
        }
    }

    pub async fn get_approval(&self, approval_id: &str) -> Result<PendingApproval, CoreError> {
        let row_opt = match sqlx::query(
            "SELECT id, thread_id, turn_id, tool_name, summary, payload_json, status, created_at_ms, resolved_at_ms, rule_candidate_json \
             FROM pending_approvals WHERE id = ?",
        )
        .bind(approval_id)
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_approval", err)),
        };

        match row_opt {
            Some(row) => row_to_approval(&row),
            None => Err(CoreError::NotFound(format!("approval '{approval_id}'"))),
        }
    }

    /// Idempotent resolution: updates `status` ONLY IF currently `'pending'`.
    /// Duplicate calls return `already_resolved: true` without error.
    ///
    /// `AllowProject` also stores the approval's rule candidate as a project `allow` rule in the
    /// same transaction, and fails with `InvalidInput` when the approval has no candidate.
    pub async fn resolve_pending_approval(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<ApprovalResolution, CoreError> {
        let target_status = match decision {
            ApprovalDecision::AllowOnce | ApprovalDecision::AllowProject => {
                ApprovalStatus::Approved
            }
            ApprovalDecision::Deny => ApprovalStatus::Denied,
        };
        let now_ms = now_epoch_ms();

        let rule_to_store = if decision == ApprovalDecision::AllowProject {
            let current = match self.get_approval(approval_id).await {
                Ok(a) => a,
                Err(err) => return Err(err),
            };
            match current.rule_candidate {
                Some(candidate) => Some(candidate),
                // A repeat of an answered request stays idempotent below.
                None if current.status != ApprovalStatus::Pending => None,
                None => {
                    return Err(CoreError::InvalidInput(
                        "this request can't be saved as a project rule; approve it once instead"
                            .to_string(),
                    ));
                }
            }
        } else {
            None
        };

        let mut tx = match self.db.writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin resolve_pending_approval tx", err)),
        };
        let result = match sqlx::query(
            "UPDATE pending_approvals SET status = ?, resolved_at_ms = ? WHERE id = ? AND status = 'pending'",
        )
        .bind(approval_status_str(target_status))
        .bind(now_ms)
        .bind(approval_id)
        .execute(&mut *tx)
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("resolve_pending_approval", err)),
        };
        let already_resolved = result.rows_affected() == 0;

        if let (false, Some(candidate)) = (already_resolved, rule_to_store) {
            // An existing rule with the same key (even a `deny`) is kept as is.
            if let Err(err) = sqlx::query(
                "INSERT OR IGNORE INTO approval_rules \
                 (id, project_id, provider_agent_id, tool_kind, pattern, decision, created_at_ms) \
                 SELECT ?, t.project_id, t.provider_agent_id, ?, ?, 'allow', ? \
                 FROM pending_approvals a JOIN threads t ON t.id = a.thread_id WHERE a.id = ?",
            )
            .bind(Uuid::new_v4().to_string())
            .bind(&candidate.tool_kind)
            .bind(&candidate.pattern)
            .bind(now_ms)
            .bind(approval_id)
            .execute(&mut *tx)
            .await
            {
                return Err(db_err("insert approval rule", err));
            }
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("commit resolve_pending_approval tx", err));
        }

        let approval = match self.get_approval(approval_id).await {
            Ok(a) => a,
            Err(err) => return Err(err),
        };

        Ok(ApprovalResolution {
            approval,
            already_resolved,
        })
    }

    /// Marks any `'pending'` approval row for `approval_id` as `'cancelled'`.
    pub async fn cancel_pending_approval(&self, approval_id: &str) -> Result<bool, CoreError> {
        let now_ms = now_epoch_ms();
        let res = match sqlx::query(
            "UPDATE pending_approvals SET status = 'cancelled', resolved_at_ms = ? \
             WHERE id = ? AND status = 'pending'",
        )
        .bind(now_ms)
        .bind(approval_id)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("cancel_pending_approval", err)),
        };
        Ok(res.rows_affected() > 0)
    }

    /// Lists pending user-input prompts, optionally scoped to `thread_id`.
    pub async fn list_pending_user_inputs(
        &self,
        thread_id: Option<&str>,
    ) -> Result<Vec<PendingUserInput>, CoreError> {
        let rows = match thread_id {
            Some(tid) => {
                sqlx::query(
                    "SELECT id, thread_id, turn_id, message, requested_schema_json, status, content_json, created_at_ms, resolved_at_ms \
                     FROM pending_user_inputs WHERE thread_id = ? AND status = 'pending' ORDER BY created_at_ms ASC",
                )
                .bind(tid)
                .fetch_all(self.db.reader())
                .await
            }
            None => {
                sqlx::query(
                    "SELECT id, thread_id, turn_id, message, requested_schema_json, status, content_json, created_at_ms, resolved_at_ms \
                     FROM pending_user_inputs WHERE status = 'pending' ORDER BY created_at_ms ASC",
                )
                .fetch_all(self.db.reader())
                .await
            }
        };

        let rows = match rows {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_pending_user_inputs", err)),
        };

        let mut list = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_user_input(row) {
                Ok(item) => list.push(item),
                Err(err) => return Err(err),
            }
        }
        Ok(list)
    }

    /// Fetches a single user-input prompt by `request_id`.
    pub async fn get_user_input(&self, request_id: &str) -> Result<PendingUserInput, CoreError> {
        let row_opt = match sqlx::query(
            "SELECT id, thread_id, turn_id, message, requested_schema_json, status, content_json, created_at_ms, resolved_at_ms \
             FROM pending_user_inputs WHERE id = ?",
        )
        .bind(request_id)
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_user_input", err)),
        };

        match row_opt {
            Some(row) => row_to_user_input(&row),
            None => Err(CoreError::NotFound(format!("user input '{request_id}'"))),
        }
    }

    /// Idempotently resolves a pending user-input prompt in SQLite: updates `status` and
    /// `content_json` only if currently `'pending'`. Duplicate calls return `already_resolved: true`
    /// with the existing persisted outcome.
    pub async fn resolve_pending_user_input(
        &self,
        thread_id: &str,
        request_id: &str,
        action: UserInputAction,
        content: Option<serde_json::Value>,
    ) -> Result<UserInputResolution, CoreError> {
        let existing = match self.get_user_input(request_id).await {
            Ok(row) => row,
            Err(err) => return Err(err),
        };
        if existing.thread_id != thread_id {
            return Err(CoreError::NotFound(format!(
                "user input '{request_id}' on thread '{thread_id}'"
            )));
        }
        if existing.status != UserInputStatus::Pending {
            return Ok(UserInputResolution {
                user_input: existing,
                already_resolved: true,
            });
        }

        let (target_status, normalized_content) = match action {
            UserInputAction::Accept => {
                let obj = match content {
                    None | Some(serde_json::Value::Null) => serde_json::json!({}),
                    Some(val) if val.is_object() => val,
                    Some(_) => {
                        return Err(CoreError::InvalidInput(
                            "user_input.respond accept content must be a JSON object".to_string(),
                        ));
                    }
                };
                (UserInputStatus::Answered, Some(obj))
            }
            UserInputAction::Decline => (UserInputStatus::Declined, None),
        };
        let content_json = match &normalized_content {
            Some(val) => match serde_json::to_string(val) {
                Ok(json) => Some(json),
                Err(err) => {
                    return Err(CoreError::Serialization(format!(
                        "encode user input content: {err}"
                    )));
                }
            },
            None => None,
        };
        let now_ms = now_epoch_ms();

        let result = match sqlx::query(
            "UPDATE pending_user_inputs SET status = ?, content_json = ?, resolved_at_ms = ? \
             WHERE id = ? AND thread_id = ? AND status = 'pending'",
        )
        .bind(user_input_status_str(target_status))
        .bind(&content_json)
        .bind(now_ms)
        .bind(request_id)
        .bind(thread_id)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("resolve_pending_user_input", err)),
        };
        let already_resolved = result.rows_affected() == 0;
        let user_input = match self.get_user_input(request_id).await {
            Ok(row) => row,
            Err(err) => return Err(err),
        };

        Ok(UserInputResolution {
            user_input,
            already_resolved,
        })
    }

    /// Marks any `'pending'` user-input row for `request_id` as `'cancelled'`.
    pub async fn cancel_pending_user_input(&self, request_id: &str) -> Result<bool, CoreError> {
        let now_ms = now_epoch_ms();
        let res = match sqlx::query(
            "UPDATE pending_user_inputs SET status = 'cancelled', resolved_at_ms = ? \
             WHERE id = ? AND status = 'pending'",
        )
        .bind(now_ms)
        .bind(request_id)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("cancel_pending_user_input", err)),
        };
        Ok(res.rows_affected() > 0)
    }

    pub async fn get_settings(&self) -> Result<AppSettings, CoreError> {
        let row_opt =
            match sqlx::query("SELECT value_json FROM settings WHERE key = 'app_settings'")
                .fetch_optional(self.db.reader())
                .await
            {
                Ok(row) => row,
                Err(err) => return Err(db_err("get_settings", err)),
            };

        let Some(row) = row_opt else {
            return Ok(AppSettings::default());
        };
        let raw = match row_str(&row, "value_json") {
            Ok(val) => val,
            Err(err) => return Err(err),
        };
        match serde_json::from_str::<AppSettings>(&raw) {
            Ok(mut settings) => {
                settings.add_missing_default_agents();
                Ok(settings)
            }
            Err(err) => Err(CoreError::Serialization(format!(
                "decode app_settings: {err}"
            ))),
        }
    }

    /// Saves the application settings.
    ///
    /// # Errors
    /// `InvalidInput` when an agent's environment variables break the limits checked by
    /// `validate_agent_env`.
    pub async fn set_settings(&self, settings: &AppSettings) -> Result<AppSettings, CoreError> {
        if let Err(message) = validate_agent_env(&settings.acp_agents) {
            return Err(CoreError::InvalidInput(message));
        }
        let now_ms = now_epoch_ms();
        let value_json = match serde_json::to_string(settings) {
            Ok(json) => json,
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "encode app_settings: {err}"
                )));
            }
        };

        if let Err(err) = sqlx::query(
            "INSERT INTO settings (key, value_json, updated_at_ms) VALUES ('app_settings', ?, ?) \
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms",
        )
        .bind(&value_json)
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("set_settings", err));
        }
        Ok(settings.clone())
    }

    /// Reads a daemon-internal JSON value from the settings table, `None` when unset.
    pub async fn get_setting_value(
        &self,
        key: &str,
    ) -> Result<Option<serde_json::Value>, CoreError> {
        let row_opt = match sqlx::query("SELECT value_json FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(self.db.reader())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_setting_value", err)),
        };
        let Some(row) = row_opt else {
            return Ok(None);
        };
        let raw = match row_str(&row, "value_json") {
            Ok(val) => val,
            Err(err) => return Err(err),
        };
        match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(value) => Ok(Some(value)),
            Err(err) => Err(CoreError::Serialization(format!("decode {key}: {err}"))),
        }
    }

    /// Writes (or with `None`, removes) a daemon-internal JSON value in the settings table.
    pub async fn set_setting_value(
        &self,
        key: &str,
        value: Option<&serde_json::Value>,
    ) -> Result<(), CoreError> {
        let result = match value {
            Some(value) => {
                sqlx::query(
                    "INSERT INTO settings (key, value_json, updated_at_ms) VALUES (?, ?, ?) \
                     ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms",
                )
                .bind(key)
                .bind(value.to_string())
                .bind(now_epoch_ms())
                .execute(self.db.writer())
                .await
            }
            None => {
                sqlx::query("DELETE FROM settings WHERE key = ?")
                    .bind(key)
                    .execute(self.db.writer())
                    .await
            }
        };
        match result {
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_setting_value", err)),
        }
    }

    /// The context breakdown of the thread's newest `context_usage` event that has one, so a
    /// resumed session can keep splitting its usage the same way.
    pub async fn latest_context_breakdown(
        &self,
        thread_id: &str,
    ) -> Result<Option<ContextBreakdown>, CoreError> {
        let row_opt = match sqlx::query(
            "SELECT payload_json FROM thread_events \
             WHERE thread_id = ? AND kind = 'context_usage' \
             AND json_extract(payload_json, '$.breakdown') IS NOT NULL \
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(thread_id)
        .fetch_optional(self.db.reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("latest_context_breakdown", err)),
        };
        let Some(row) = row_opt else {
            return Ok(None);
        };
        let raw = match row_str(&row, "payload_json") {
            Ok(val) => val,
            Err(err) => return Err(err),
        };
        match serde_json::from_str::<DurableEvent>(&raw) {
            Ok(DurableEvent::ContextUsage { breakdown, .. }) => Ok(breakdown),
            Ok(_) => Ok(None),
            Err(err) => Err(CoreError::Serialization(format!(
                "decode context_usage event: {err}"
            ))),
        }
    }

    /// Loads the UI's non-provider server settings blob, or `None` before the first save.
    pub async fn get_ui_settings(&self) -> Result<Option<serde_json::Value>, CoreError> {
        let row_opt =
            match sqlx::query("SELECT value_json FROM settings WHERE key = 'ui_server_settings'")
                .fetch_optional(self.db.reader())
                .await
            {
                Ok(row) => row,
                Err(err) => return Err(db_err("get_ui_settings", err)),
            };

        let Some(row) = row_opt else {
            return Ok(None);
        };
        let raw = match row_str(&row, "value_json") {
            Ok(val) => val,
            Err(err) => return Err(err),
        };
        match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(settings) => Ok(Some(settings)),
            Err(err) => Err(CoreError::Serialization(format!(
                "decode ui_server_settings: {err}"
            ))),
        }
    }

    /// Replaces the UI's non-provider server settings blob. `Value`'s `Display` output is
    /// always valid JSON, so encoding cannot fail.
    pub async fn set_ui_settings(
        &self,
        settings: &serde_json::Value,
    ) -> Result<serde_json::Value, CoreError> {
        let now_ms = now_epoch_ms();
        if let Err(err) = sqlx::query(
            "INSERT INTO settings (key, value_json, updated_at_ms) VALUES ('ui_server_settings', ?, ?) \
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms",
        )
        .bind(settings.to_string())
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("set_ui_settings", err));
        }
        Ok(settings.clone())
    }

    /// Loads persisted global keybinding rules, or an empty vector before the first save.
    pub async fn get_keybindings(&self) -> Result<Vec<serde_json::Value>, CoreError> {
        let row_opt = match sqlx::query("SELECT value_json FROM settings WHERE key = 'keybindings'")
            .fetch_optional(self.db.reader())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_keybindings", err)),
        };

        let Some(row) = row_opt else {
            return Ok(Vec::new());
        };
        let raw = match row_str(&row, "value_json") {
            Ok(val) => val,
            Err(err) => return Err(err),
        };
        match serde_json::from_str::<Vec<serde_json::Value>>(&raw) {
            Ok(rules) => Ok(rules),
            Err(err) => Err(CoreError::Serialization(format!(
                "decode keybindings: {err}"
            ))),
        }
    }

    /// Replaces persisted global keybinding rules in SQLite and returns the saved list.
    pub async fn set_keybindings(
        &self,
        rules: &[serde_json::Value],
    ) -> Result<Vec<serde_json::Value>, CoreError> {
        let now_ms = now_epoch_ms();
        let value_json = match serde_json::to_string(rules) {
            Ok(json) => json,
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "encode keybindings: {err}"
                )));
            }
        };

        if let Err(err) = sqlx::query(
            "INSERT INTO settings (key, value_json, updated_at_ms) VALUES ('keybindings', ?, ?) \
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms",
        )
        .bind(&value_json)
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("set_keybindings", err));
        }
        Ok(rules.to_vec())
    }

    pub async fn register_process(
        &self,
        thread_id: Option<&str>,
        kind: &str,
        pgid: i64,
        leader_pid: i64,
        leader_start_time: i64,
    ) -> Result<String, CoreError> {
        let id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();
        if let Err(err) = sqlx::query(
            "INSERT INTO processes (id, thread_id, kind, pgid, leader_pid, leader_start_time, started_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(thread_id)
        .bind(kind)
        .bind(pgid)
        .bind(leader_pid)
        .bind(leader_start_time)
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            return Err(db_err("register_process", err));
        }
        Ok(id)
    }

    pub async fn unregister_process(&self, process_id: &str) -> Result<(), CoreError> {
        if let Err(err) = sqlx::query("DELETE FROM processes WHERE id = ?")
            .bind(process_id)
            .execute(self.db.writer())
            .await
        {
            return Err(db_err("unregister_process", err));
        }
        Ok(())
    }

    pub async fn list_processes(&self) -> Result<Vec<TrackedProcess>, CoreError> {
        let rows = match sqlx::query(
            "SELECT id, thread_id, kind, pgid, leader_pid, leader_start_time, started_at_ms FROM processes",
        )
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_processes", err)),
        };

        let mut list = Vec::with_capacity(rows.len());
        for row in &rows {
            list.push(TrackedProcess {
                id: match row_str(row, "id") {
                    Ok(v) => v,
                    Err(e) => return Err(e),
                },
                thread_id: match row_opt_str(row, "thread_id") {
                    Ok(v) => v,
                    Err(e) => return Err(e),
                },
                kind: match row_str(row, "kind") {
                    Ok(v) => v,
                    Err(e) => return Err(e),
                },
                pgid: match row_i64(row, "pgid") {
                    Ok(v) => v,
                    Err(e) => return Err(e),
                },
                leader_pid: match row_i64(row, "leader_pid") {
                    Ok(v) => v,
                    Err(e) => return Err(e),
                },
                leader_start_time: match row_i64(row, "leader_start_time") {
                    Ok(v) => v,
                    Err(e) => return Err(e),
                },
                started_at_ms: match row_i64(row, "started_at_ms") {
                    Ok(v) => v,
                    Err(e) => return Err(e),
                },
            });
        }
        Ok(list)
    }

    pub(crate) async fn clear_processes(&self) -> Result<(), CoreError> {
        if let Err(err) = sqlx::query("DELETE FROM processes")
            .execute(self.db.writer())
            .await
        {
            return Err(db_err("clear_processes", err));
        }
        Ok(())
    }

    pub(crate) async fn mark_running_turns_interrupted(
        &self,
        now_ms: i64,
    ) -> Result<u64, CoreError> {
        match sqlx::query(
            "UPDATE turns SET status = 'interrupted', finished_at_ms = ? WHERE status = 'running'",
        )
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => Ok(res.rows_affected()),
            Err(err) => Err(db_err("mark_running_turns_interrupted", err)),
        }
    }

    pub(crate) async fn expire_pending_approvals(&self, now_ms: i64) -> Result<u64, CoreError> {
        match sqlx::query(
            "UPDATE pending_approvals SET status = 'expired', resolved_at_ms = ? WHERE status = 'pending'",
        )
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => Ok(res.rows_affected()),
            Err(err) => Err(db_err("expire_pending_approvals", err)),
        }
    }

    pub(crate) async fn expire_pending_user_inputs(&self, now_ms: i64) -> Result<u64, CoreError> {
        let pending_rows = match sqlx::query(
            "SELECT id, thread_id, turn_id FROM pending_user_inputs WHERE status = 'pending' ORDER BY created_at_ms ASC",
        )
        .fetch_all(self.db.reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list pending_user_inputs for expiry", err)),
        };
        if pending_rows.is_empty() {
            return Ok(0);
        }

        let res = match sqlx::query(
            "UPDATE pending_user_inputs SET status = 'expired', resolved_at_ms = ? WHERE status = 'pending'",
        )
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("expire_pending_user_inputs", err)),
        };

        type PendingDurableEventBatch = Vec<(Option<String>, DurableEvent)>;
        let mut events_by_thread: Vec<(String, PendingDurableEventBatch)> = Vec::new();
        let mut thread_index_by_id: HashMap<String, usize> = HashMap::new();
        for row in &pending_rows {
            let request_id = match row_str(row, "id") {
                Ok(v) => v,
                Err(err) => return Err(err),
            };
            let thread_id = match row_str(row, "thread_id") {
                Ok(v) => v,
                Err(err) => return Err(err),
            };
            let turn_id = match row_opt_str(row, "turn_id") {
                Ok(v) => v,
                Err(err) => return Err(err),
            };
            let event = DurableEvent::UserInputResolved {
                thread_id: thread_id.clone(),
                turn_id: turn_id.clone(),
                request_id,
                status: UserInputStatus::Expired,
                content: None,
            };
            if let Some(&idx) = thread_index_by_id.get(&thread_id) {
                if let Some((_, list)) = events_by_thread.get_mut(idx) {
                    list.push((turn_id, event));
                }
            } else {
                let idx = events_by_thread.len();
                thread_index_by_id.insert(thread_id.clone(), idx);
                events_by_thread.push((thread_id, vec![(turn_id, event)]));
            }
        }

        for (thread_id, batch) in events_by_thread {
            if let Err(err) = self.append_durable_events(&thread_id, batch).await {
                return Err(err);
            }
        }

        Ok(res.rows_affected())
    }

    pub(crate) async fn reset_crashed_thread_statuses(
        &self,
        now_ms: i64,
    ) -> Result<u64, CoreError> {
        let r1 = match sqlx::query(
            "UPDATE threads SET status = 'idle', updated_at_ms = ? WHERE status IN ('running', 'waiting_approval')",
        )
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res.rows_affected(),
            Err(err) => return Err(db_err("reset running threads", err)),
        };

        let r2 = match sqlx::query(
            "UPDATE threads SET status = 'setup_failed', updated_at_ms = ? WHERE status = 'setup_running'",
        )
        .bind(now_ms)
        .execute(self.db.writer())
        .await
        {
            Ok(res) => res.rows_affected(),
            Err(err) => return Err(db_err("reset setup_running threads", err)),
        };

        Ok(r1 + r2)
    }

    /// Appends a durable `ToolCallFinished` event with `status` for every tool call on
    /// `thread_id` whose latest lifecycle event is still open (skipping superseded turns).
    ///
    /// Called when the agent session that started those calls ends (switch, eviction, exit,
    /// or replacement) and can never report them finished. Preserves any output or images
    /// already recorded on earlier `ToolCallUpdated` events.
    pub async fn close_open_tool_calls(
        &self,
        thread_id: &str,
        status: &str,
    ) -> Result<u64, CoreError> {
        self.close_open_tool_calls_inner(Some(thread_id), status)
            .await
    }

    /// Appends a durable `ToolCallFinished` event with `status` for every still-open tool
    /// call across all threads (skipping superseded turns). Used during startup crash
    /// reconciliation before any agent sessions exist.
    pub(crate) async fn close_all_open_tool_calls(&self, status: &str) -> Result<u64, CoreError> {
        self.close_open_tool_calls_inner(None, status).await
    }

    async fn close_open_tool_calls_inner(
        &self,
        thread_id: Option<&str>,
        status: &str,
    ) -> Result<u64, CoreError> {
        let rows = match thread_id {
            Some(tid) => {
                sqlx::query(
                    "SELECT
                         te.thread_id,
                         te.call_id,
                         COALESCE(te.turn_id, json_extract(te.payload_json, '$.turn_id')) AS turn_id
                     FROM thread_events te
                     JOIN (
                         SELECT thread_id, call_id, MAX(seq) AS max_seq
                         FROM thread_events
                         WHERE thread_id = ?1 AND call_id IS NOT NULL
                         GROUP BY thread_id, call_id
                     ) latest
                       ON te.thread_id = latest.thread_id AND te.seq = latest.max_seq
                     WHERE (
                         te.kind = 'tool_call_started'
                         OR (
                             te.kind = 'tool_call_updated'
                             AND lower(COALESCE(json_extract(te.payload_json, '$.status'), ''))
                                 NOT IN ('completed', 'done', 'success', 'failed', 'error', 'cancelled', 'canceled', 'interrupted')
                         )
                     )
                       AND NOT EXISTS (
                           SELECT 1 FROM turns t
                           WHERE t.id = COALESCE(te.turn_id, json_extract(te.payload_json, '$.turn_id'))
                             AND t.status = 'superseded'
                       )
                     ORDER BY te.thread_id ASC, te.seq ASC",
                )
                .bind(tid)
                .fetch_all(self.db.reader())
                .await
            }
            None => {
                sqlx::query(
                    "SELECT
                         te.thread_id,
                         te.call_id,
                         COALESCE(te.turn_id, json_extract(te.payload_json, '$.turn_id')) AS turn_id
                     FROM thread_events te
                     JOIN (
                         SELECT thread_id, call_id, MAX(seq) AS max_seq
                         FROM thread_events
                         WHERE call_id IS NOT NULL
                         GROUP BY thread_id, call_id
                     ) latest
                       ON te.thread_id = latest.thread_id AND te.seq = latest.max_seq
                     WHERE (
                         te.kind = 'tool_call_started'
                         OR (
                             te.kind = 'tool_call_updated'
                             AND lower(COALESCE(json_extract(te.payload_json, '$.status'), ''))
                                 NOT IN ('completed', 'done', 'success', 'failed', 'error', 'cancelled', 'canceled', 'interrupted')
                         )
                     )
                       AND NOT EXISTS (
                           SELECT 1 FROM turns t
                           WHERE t.id = COALESCE(te.turn_id, json_extract(te.payload_json, '$.turn_id'))
                             AND t.status = 'superseded'
                       )
                     ORDER BY te.thread_id ASC, te.seq ASC",
                )
                .fetch_all(self.db.reader())
                .await
            }
        };
        let rows = match rows {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list open tool calls", err)),
        };
        if rows.is_empty() {
            return Ok(0);
        }

        type PendingDurableEventBatch = Vec<(Option<String>, DurableEvent)>;
        let mut events_by_thread: Vec<(String, PendingDurableEventBatch)> = Vec::new();
        let mut thread_index_by_id: HashMap<String, usize> = HashMap::new();
        let mut closed_count: u64 = 0;

        for row in &rows {
            let row_thread_id = match row_str(row, "thread_id") {
                Ok(v) => v,
                Err(err) => return Err(err),
            };
            let call_id = match row_str(row, "call_id") {
                Ok(v) => v,
                Err(err) => return Err(err),
            };
            let turn_id_opt = match row_opt_str(row, "turn_id") {
                Ok(v) => v,
                Err(err) => return Err(err),
            };
            let turn_id = match &turn_id_opt {
                Some(v) => v.clone(),
                None => String::new(),
            };
            let event = DurableEvent::ToolCallFinished {
                thread_id: row_thread_id.clone(),
                turn_id,
                call_id,
                status: status.to_string(),
                output: None,
                raw_output: None,
                images: Vec::new(),
            };
            closed_count += 1;
            if let Some(&idx) = thread_index_by_id.get(&row_thread_id) {
                if let Some((_, list)) = events_by_thread.get_mut(idx) {
                    list.push((turn_id_opt, event));
                }
            } else {
                let idx = events_by_thread.len();
                thread_index_by_id.insert(row_thread_id.clone(), idx);
                events_by_thread.push((row_thread_id, vec![(turn_id_opt, event)]));
            }
        }

        for (tid, batch) in events_by_thread {
            if let Err(err) = self.append_durable_events(&tid, batch).await {
                return Err(err);
            }
        }

        Ok(closed_count)
    }
}

const MAX_TOOL_OUTPUT_READ_BYTES: usize = 4 * 1024 * 1024;
const SPILLED_TEXT_MARKER: &str = "\n...[truncated; full output in blob ";
const TOOL_OUTPUT_CAPPED_NOTE: &str = "\n\n… [output capped at 4 MiB]";

pub(crate) fn extract_spilled_text_blob_id(text: &str) -> Option<&str> {
    let Some(idx) = text.rfind(SPILLED_TEXT_MARKER) else {
        return None;
    };
    let Some(rest) = text.get(idx + SPILLED_TEXT_MARKER.len()..) else {
        return None;
    };
    let Some(blob_id) = rest.strip_suffix(']') else {
        return None;
    };
    if crate::blobs::validate_blob_segment(blob_id, "blob id").is_err() {
        return None;
    }
    Some(blob_id)
}

pub(crate) fn extract_spilled_json_blob_id(value: &serde_json::Value) -> Option<&str> {
    if value.get("truncated").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    let Some(blob_id) = value.get("blobId").and_then(serde_json::Value::as_str) else {
        return None;
    };
    if crate::blobs::validate_blob_segment(blob_id, "blob id").is_err() {
        return None;
    }
    Some(blob_id)
}

fn cap_utf8_tool_output(text: String) -> (String, bool) {
    if text.len() <= MAX_TOOL_OUTPUT_READ_BYTES {
        return (text, false);
    }
    let preview = utf8_preview(&text, MAX_TOOL_OUTPUT_READ_BYTES);
    (format!("{preview}{TOOL_OUTPUT_CAPPED_NOTE}"), true)
}

fn decode_capped_utf8_bytes(bytes: &[u8]) -> (String, bool) {
    if bytes.len() <= MAX_TOOL_OUTPUT_READ_BYTES {
        return (String::from_utf8_lossy(bytes).into_owned(), false);
    }
    let slice = match bytes.get(..MAX_TOOL_OUTPUT_READ_BYTES) {
        Some(s) => s,
        None => bytes,
    };
    let lossy = String::from_utf8_lossy(slice);
    let preview = utf8_preview(&lossy, MAX_TOOL_OUTPUT_READ_BYTES);
    (format!("{preview}{TOOL_OUTPUT_CAPPED_NOTE}"), true)
}

fn is_auto_accept_edits_allowed(subject: &PermissionSubject) -> bool {
    match subject.tool_kind.as_str() {
        "read" | "search" | "think" => true,
        "edit" | "delete" | "move" => {
            matches!(&subject.subject, RuleSubject::Paths(paths) if !paths.is_empty())
        }
        _ => false,
    }
}

/// Formats search tokens as an FTS5 `MATCH` expression where each token is safely
/// double-quoted as a literal phrase (doubling any embedded `"`) and combined with `AND`.
fn format_fts5_phrase_query(tokens: &[String]) -> String {
    let mut query = String::new();
    for (idx, token) in tokens.iter().enumerate() {
        if idx > 0 {
            query.push_str(" AND ");
        }
        query.push('"');
        for ch in token.chars() {
            if ch == '"' {
                query.push_str("\"\"");
            } else {
                query.push(ch);
            }
        }
        query.push('"');
    }
    query
}

#[cfg(test)]
mod timeout_tests {
    use super::*;

    #[test]
    fn pool_timeout_reads_as_database_busy() {
        let err = db_err("insert project", sqlx::Error::PoolTimedOut);
        let message = err.to_string();
        assert!(message.contains("insert project"), "{message}");
        assert!(message.contains("database is busy"), "{message}");
    }

    #[tokio::test]
    async fn default_branch_falls_back_to_main_outside_a_repo() {
        let Ok(dir) = tempfile::tempdir() else {
            panic!("tempdir");
        };
        assert_eq!(detect_default_branch(dir.path()).await, "main");
    }

    #[test]
    fn format_fts5_phrase_query_escapes_quotes_and_operators() {
        let tokens = vec![
            "needle".to_string(),
            "a\"b".to_string(),
            "NOT".to_string(),
            "foo*bar".to_string(),
        ];
        assert_eq!(
            format_fts5_phrase_query(&tokens),
            "\"needle\" AND \"a\"\"b\" AND \"NOT\" AND \"foo*bar\""
        );
    }

    #[tokio::test]
    async fn read_thread_tool_item_snapshot_matches_full_replay_for_tool_events() {
        let Ok(dir) = tempfile::tempdir() else {
            panic!("tempdir");
        };
        let db = match CoreDb::open(dir.path()).await {
            Ok(db) => db,
            Err(err) => panic!("open db: {err}"),
        };
        let store = CoreStore::new(db);
        let project = match store
            .add_project(ProjectAddParams {
                id: None,
                root_path: dir.path().to_string_lossy().to_string(),
                name: Some("Test".to_string()),
                setup_script: None,
            })
            .await
        {
            Ok(project) => project,
            Err(err) => panic!("add project: {err}"),
        };
        let thread = match store
            .create_thread(
                kingscode_protocol::ThreadCreateParams {
                    id: None,
                    project_id: project.id,
                    title: Some("Parity".to_string()),
                    provider: None,
                    provider_agent_id: Some("opencode".to_string()),
                    model: None,
                    workspace_mode: None,
                    runtime_mode: Some(RuntimeMode::FullAccess),
                    interaction_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                },
                "opencode",
            )
            .await
        {
            Ok(thread) => thread,
            Err(err) => panic!("create thread: {err}"),
        };
        let turn = match store.create_turn(&thread.id).await {
            Ok(turn) => turn,
            Err(err) => panic!("create turn: {err}"),
        };
        let events_to_append = vec![
            DurableEvent::ToolCallStarted {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                call_id: "other-call".to_string(),
                title: "Other".to_string(),
                tool_kind: "read".to_string(),
                raw_input: serde_json::json!({"path": "/tmp/a"}),
                parent_call_id: None,
            },
            DurableEvent::ToolCallStarted {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                call_id: "parent-call".to_string(),
                title: "Fetch".to_string(),
                tool_kind: "fetch".to_string(),
                raw_input: serde_json::json!({"url": "https://example.com"}),
                parent_call_id: None,
            },
            DurableEvent::ToolCallStarted {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                call_id: "target-call".to_string(),
                title: "Run cargo test".to_string(),
                tool_kind: "execute".to_string(),
                raw_input: serde_json::json!({"command": "cargo test"}),
                parent_call_id: Some("parent-call".to_string()),
            },
            DurableEvent::ToolCallUpdated {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                call_id: "target-call".to_string(),
                title: Some("Run cargo test".to_string()),
                status: "running".to_string(),
                output: Some("running...".to_string()),
                raw_output: None,
                images: Vec::new(),
            },
            DurableEvent::ToolCallFinished {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                call_id: "target-call".to_string(),
                status: "completed".to_string(),
                output: Some("ok".to_string()),
                raw_output: Some(serde_json::json!({"exit_code": 0})),
                images: Vec::new(),
            },
            DurableEvent::ToolCallStarted {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                call_id: "subagent-call".to_string(),
                title: "Task".to_string(),
                tool_kind: "other".to_string(),
                raw_input: serde_json::json!({"subagent_type": "Explore", "prompt": "search"}),
                parent_call_id: None,
            },
        ];
        for event in events_to_append {
            if let Err(err) = store
                .append_durable_event(&thread.id, Some(&turn.id), event)
                .await
            {
                panic!("append event: {err}");
            }
        }

        let full = match store.subscribe_thread(&thread.id, 0).await {
            Ok(sub) => sub.initial,
            Err(err) => panic!("subscribe_thread: {err}"),
        };
        let targeted = match store
            .read_thread_tool_item_snapshot(&thread.id, "target-call")
            .await
        {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => panic!("expected targeted snapshot"),
            Err(err) => panic!("read_thread_tool_item_snapshot: {err}"),
        };
        let expected_events: Vec<_> = full
            .events
            .into_iter()
            .filter(|rec| match &rec.event {
                DurableEvent::ToolCallStarted { call_id, .. } => {
                    call_id == "target-call" || call_id == "parent-call"
                }
                DurableEvent::ToolCallUpdated { call_id, .. }
                | DurableEvent::ToolCallFinished { call_id, .. } => call_id == "target-call",
                _ => false,
            })
            .collect();
        assert_eq!(targeted.events, expected_events);
        assert_eq!(targeted.thread, full.thread);
        assert_eq!(targeted.turns, full.turns);

        assert!(matches!(
            store
                .read_thread_tool_item_snapshot(&thread.id, "missing-call")
                .await,
            Ok(None)
        ));
        assert!(matches!(
            store
                .read_thread_tool_item_snapshot(&thread.id, "subagent-call")
                .await,
            Ok(None)
        ));
    }
}
