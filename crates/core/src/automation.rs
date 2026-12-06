//! Persistence for scheduled tasks, automations, and durable workflow runs.
//!
//! Scheduled runs are claimed in one transaction that also moves the task's next run, so a
//! crash can neither double-run an occurrence nor lose it (the unique occurrence index backs
//! this). Automation runs are keyed by an idempotency key for the same reason.

use kingscode_protocol::{
    Automation, AutomationAction, AutomationCondition, AutomationRun, AutomationRunStatus,
    AutomationTrigger, BotResultsTo, BotRunsIn, ScheduledTask, ScheduledTaskRunStatus,
    ScheduledTaskSchedule, ScheduledTaskWebhookEndpoint, TaskModelSelection, TaskThreadMode,
    WorkflowDefinitionState, WorkflowQuestion, WorkflowRun, WorkflowRunReference,
    WorkflowRunStatus, WorkflowStep, WorkflowSummary,
};
use serde_json::Value;
use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use crate::CoreError;
use crate::store::{CoreStore, db_err, now_epoch_ms, row_i64, row_opt_i64, row_opt_str, row_str};

/// ISO 8601 with a `Z` suffix, the shape the UI's `IsoDateTime` expects.
pub fn iso_from_ms(ms: i64) -> String {
    match jiff::Timestamp::from_millisecond(ms) {
        Ok(timestamp) => timestamp.to_string(),
        Err(_) => "1970-01-01T00:00:00Z".to_string(),
    }
}

/// Parses an ISO 8601 time with an offset; `None` when it is not one.
pub fn ms_from_iso(text: &str) -> Option<i64> {
    text.parse::<jiff::Timestamp>()
        .ok()
        .map(jiff::Timestamp::as_millisecond)
}

fn row_bool(row: &SqliteRow, col: &str) -> Result<bool, CoreError> {
    let value = match row_i64(row, col) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(value != 0)
}

fn parse_thread_mode(raw: &str) -> TaskThreadMode {
    match raw {
        "continue" => TaskThreadMode::Continue,
        "fresh_session" => TaskThreadMode::FreshSession,
        _ => TaskThreadMode::NewThread,
    }
}

fn thread_mode_str(mode: TaskThreadMode) -> &'static str {
    match mode {
        TaskThreadMode::NewThread => "new_thread",
        TaskThreadMode::Continue => "continue",
        TaskThreadMode::FreshSession => "fresh_session",
    }
}

fn parse_bot_runs_in(raw: Option<&str>) -> BotRunsIn {
    match raw {
        Some("home_chat") => BotRunsIn::HomeChat,
        _ => BotRunsIn::NewChat,
    }
}

fn parse_bot_results_to(raw: Option<&str>) -> BotResultsTo {
    match raw {
        Some("notification") => BotResultsTo::Notification,
        Some("none") => BotResultsTo::None,
        _ => BotResultsTo::Chat,
    }
}

fn parse_run_status(raw: &str) -> ScheduledTaskRunStatus {
    match raw {
        "running" => ScheduledTaskRunStatus::Running,
        "succeeded" => ScheduledTaskRunStatus::Succeeded,
        "failed" => ScheduledTaskRunStatus::Failed,
        _ => ScheduledTaskRunStatus::Never,
    }
}

fn automation_run_status_str(status: AutomationRunStatus) -> &'static str {
    match status {
        AutomationRunStatus::Pending => "pending",
        AutomationRunStatus::Running => "running",
        AutomationRunStatus::Succeeded => "succeeded",
        AutomationRunStatus::Failed => "failed",
        AutomationRunStatus::Skipped => "skipped",
    }
}

fn parse_automation_run_status(raw: &str) -> AutomationRunStatus {
    match raw {
        "running" => AutomationRunStatus::Running,
        "succeeded" => AutomationRunStatus::Succeeded,
        "failed" => AutomationRunStatus::Failed,
        "skipped" => AutomationRunStatus::Skipped,
        _ => AutomationRunStatus::Pending,
    }
}

fn workflow_status_str(status: WorkflowRunStatus) -> &'static str {
    match status {
        WorkflowRunStatus::Running => "running",
        WorkflowRunStatus::Waiting => "waiting",
        WorkflowRunStatus::Paused => "paused",
        WorkflowRunStatus::Completed => "completed",
        WorkflowRunStatus::Stopped => "stopped",
        WorkflowRunStatus::Skipped => "skipped",
        WorkflowRunStatus::Cancelled => "cancelled",
    }
}

fn parse_workflow_status(raw: &str) -> WorkflowRunStatus {
    match raw {
        "waiting" => WorkflowRunStatus::Waiting,
        "paused" => WorkflowRunStatus::Paused,
        "completed" => WorkflowRunStatus::Completed,
        "stopped" => WorkflowRunStatus::Stopped,
        "skipped" => WorkflowRunStatus::Skipped,
        "cancelled" => WorkflowRunStatus::Cancelled,
        _ => WorkflowRunStatus::Running,
    }
}

fn decode_json<T: serde::de::DeserializeOwned>(raw: &str, what: &str) -> Result<T, CoreError> {
    serde_json::from_str(raw)
        .map_err(|err| CoreError::Serialization(format!("decode {what}: {err}")))
}

/// Reads a column and decodes its JSON, so the two failure points stay one `match` per call.
fn decode_row<T: serde::de::DeserializeOwned>(
    row: &SqliteRow,
    col: &str,
    what: &str,
) -> Result<T, CoreError> {
    let raw = match row_str(row, col) {
        Ok(raw) => raw,
        Err(err) => return Err(err),
    };
    decode_json(&raw, what)
}

fn encode_json<T: serde::Serialize>(value: &T, what: &str) -> Result<String, CoreError> {
    serde_json::to_string(value)
        .map_err(|err| CoreError::Serialization(format!("encode {what}: {err}")))
}

/// A saved task row, with what only the scheduler needs.
#[derive(Debug, Clone)]
pub struct ScheduledTaskRecord {
    pub task: ScheduledTask,
    pub prompt: String,
    pub schedule: ScheduledTaskSchedule,
    pub thread_mode: TaskThreadMode,
    pub model_selection: TaskModelSelection,
    pub runtime_mode: kingscode_protocol::RuntimeMode,
    pub interaction_mode: kingscode_protocol::InteractionMode,
    /// The UI's workspace strategy for new threads, as JSON (`{"type":"root"}` by default).
    pub workspace_strategy: Value,
    pub next_run_at_ms: Option<i64>,
    pub webhook_token_hash: Option<String>,
    pub webhook_path: Option<String>,
    pub webhook_secret: Option<String>,
    /// The bot this task wakes; `None` for an ordinary task that prompts a thread.
    pub bot_id: Option<String>,
    pub bot_runs_in: BotRunsIn,
    pub bot_results_to: BotResultsTo,
}

const TASK_COLUMNS: &str = "id, project_id, title, prompt, enabled, schedule_kind, schedule_json, \
    thread_id, thread_mode, model_selection_json, runtime_mode, interaction_mode, created_by, \
    creation_source, next_run_at_ms, last_run_at_ms, last_run_status, last_run_error, run_count, \
    webhook_token_hash, webhook_path, webhook_secret, signature_header, signature_prefix, \
    signature_encoding, workspace_strategy_json, created_at_ms, updated_at_ms, bot_id, \
    bot_runs_in, bot_results_to";

fn row_to_task(row: &SqliteRow) -> Result<ScheduledTaskRecord, CoreError> {
    let schedule: ScheduledTaskSchedule = match decode_row(row, "schedule_json", "schedule") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let model_selection: TaskModelSelection =
        match decode_row(row, "model_selection_json", "model selection") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
    let runtime_raw = match row_str(row, "runtime_mode") {
        Ok(raw) => raw,
        Err(err) => return Err(err),
    };
    let runtime_mode = match runtime_raw.as_str() {
        "approval-required" => kingscode_protocol::RuntimeMode::ApprovalRequired,
        "auto-accept-edits" => kingscode_protocol::RuntimeMode::AutoAcceptEdits,
        "auto" => kingscode_protocol::RuntimeMode::Auto,
        _ => kingscode_protocol::RuntimeMode::FullAccess,
    };
    let interaction_raw = match row_str(row, "interaction_mode") {
        Ok(raw) => raw,
        Err(err) => return Err(err),
    };
    let interaction_mode = match interaction_raw.as_str() {
        "plan" => kingscode_protocol::InteractionMode::Plan,
        _ => kingscode_protocol::InteractionMode::Default,
    };
    let workspace_strategy: Value =
        match decode_row(row, "workspace_strategy_json", "workspace strategy") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
    let next_run_at_ms = match row_opt_i64(row, "next_run_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let webhook_path = match row_opt_str(row, "webhook_path") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let title = match row_str(row, "title") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let prompt = match row_str(row, "prompt") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let enabled = match row_bool(row, "enabled") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let project_id = match row_str(row, "project_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let thread_id = match row_opt_str(row, "thread_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let thread_mode_raw = match row_str(row, "thread_mode") {
        Ok(raw) => raw,
        Err(err) => return Err(err),
    };
    let created_by = match row_str(row, "created_by") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let creation_source = match row_str(row, "creation_source") {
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
    let last_run_at_ms = match row_opt_i64(row, "last_run_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let last_run_status_raw = match row_str(row, "last_run_status") {
        Ok(raw) => raw,
        Err(err) => return Err(err),
    };
    let last_run_error = match row_opt_str(row, "last_run_error") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let run_count = match row_i64(row, "run_count") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let has_secret = match row_opt_str(row, "webhook_secret") {
        Ok(secret) => secret.is_some(),
        Err(_) => false,
    };
    let task = ScheduledTask {
        id,
        title,
        prompt: prompt.clone(),
        enabled,
        schedule: schedule.clone(),
        project_id,
        thread_id,
        thread_mode: parse_thread_mode(&thread_mode_raw),
        model_selection: model_selection.clone(),
        runtime_mode,
        interaction_mode,
        created_by,
        creation_source,
        created_at: iso_from_ms(created_at_ms),
        updated_at: iso_from_ms(updated_at_ms),
        next_run_at: next_run_at_ms.map(iso_from_ms),
        last_run_at: last_run_at_ms.map(iso_from_ms),
        last_run_status: parse_run_status(&last_run_status_raw),
        last_run_error,
        run_count,
        webhook: webhook_path.map(|path| ScheduledTaskWebhookEndpoint {
            path,
            url: None,
            has_secret,
        }),
        blocked_by_policy: None,
        workspace_strategy: workspace_strategy.clone(),
    };
    let webhook_token_hash = match row_opt_str(row, "webhook_token_hash") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let webhook_path = match row_opt_str(row, "webhook_path") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let webhook_secret = match row_opt_str(row, "webhook_secret") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let bot_id = match row_opt_str(row, "bot_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let bot_runs_in_raw = match row_opt_str(row, "bot_runs_in") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let bot_results_to_raw = match row_opt_str(row, "bot_results_to") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(ScheduledTaskRecord {
        task,
        prompt,
        schedule,
        thread_mode: parse_thread_mode(&thread_mode_raw),
        model_selection,
        runtime_mode,
        interaction_mode,
        workspace_strategy,
        next_run_at_ms,
        webhook_token_hash,
        webhook_path,
        webhook_secret,
        bot_id,
        bot_runs_in: parse_bot_runs_in(bot_runs_in_raw.as_deref()),
        bot_results_to: parse_bot_results_to(bot_results_to_raw.as_deref()),
    })
}

/// A claim on one occurrence, before the run starts.
#[derive(Debug, Clone)]
pub struct ScheduledTaskClaim {
    pub run_id: String,
    pub task: ScheduledTaskRecord,
    pub scheduled_for_ms: i64,
    /// A user's "run now": an extra run that leaves the schedule (and a one-time task) alone.
    pub manual: bool,
    /// Text from outside, such as a webhook body, that a bot run receives fenced as data;
    /// `None` for ordinary tasks.
    pub untrusted_input: Option<String>,
    /// Where the outside text's full body was saved in the bot's home, when it was;
    /// `None` for ordinary tasks.
    pub payload_file: Option<String>,
}

/// A saved automation row.
#[derive(Debug, Clone)]
pub struct AutomationRecord {
    pub automation: Automation,
    pub trigger: AutomationTrigger,
    pub conditions: Vec<AutomationCondition>,
    pub actions: Vec<AutomationAction>,
    pub max_iterations: Option<i64>,
    /// The bot this automation wakes, when it is the bot's own event trigger; `None` for an
    /// ordinary automation.
    pub bot_id: Option<String>,
}

fn row_to_automation(row: &SqliteRow) -> Result<AutomationRecord, CoreError> {
    let project_id = match row_opt_str(row, "project_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let trigger: AutomationTrigger = match decode_row(row, "trigger_json", "trigger") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let conditions: Vec<AutomationCondition> =
        match decode_row(row, "conditions_json", "conditions") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
    let actions: Vec<AutomationAction> = match decode_row(row, "actions_json", "actions") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let max_iterations = match row_opt_i64(row, "max_iterations") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let bot_id = match row_opt_str(row, "bot_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let name = match row_str(row, "name") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let enabled = match row_bool(row, "enabled") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let consecutive_failures = match row_i64(row, "consecutive_failures") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let disabled_reason = match row_opt_str(row, "disabled_reason") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let run_count = match row_i64(row, "run_count") {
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
    Ok(AutomationRecord {
        automation: Automation {
            id,
            project_id,
            name,
            enabled,
            trigger: trigger.clone(),
            conditions: conditions.clone(),
            actions: actions.clone(),
            max_iterations,
            consecutive_failures,
            disabled_reason,
            run_count,
            created_at: iso_from_ms(created_at_ms),
            updated_at: iso_from_ms(updated_at_ms),
        },
        trigger,
        conditions,
        actions,
        max_iterations,
        bot_id,
    })
}

fn row_to_automation_run(row: &SqliteRow) -> Result<AutomationRun, CoreError> {
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let automation_id = match row_str(row, "automation_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let status_raw = match row_str(row, "status") {
        Ok(raw) => raw,
        Err(err) => return Err(err),
    };
    let trigger_event = match row_str(row, "trigger_event_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let detail = match row_opt_str(row, "detail") {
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
    Ok(AutomationRun {
        id,
        automation_id,
        status: parse_automation_run_status(&status_raw),
        trigger_event,
        detail,
        started_at: iso_from_ms(started_at_ms),
        finished_at: finished_at_ms.map(iso_from_ms),
    })
}

fn row_to_workflow_run(row: &SqliteRow) -> Result<WorkflowRun, CoreError> {
    let tags_raw = match row_opt_str(row, "tags_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let tags: Option<Vec<String>> = match tags_raw {
        Some(raw) => match decode_json(&raw, "tags") {
            Ok(tags) => Some(tags),
            Err(err) => return Err(err),
        },
        None => None,
    };
    let subject_raw = match row_opt_str(row, "subject_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let subject = match subject_raw {
        Some(raw) => match decode_json(&raw, "subject") {
            Ok(subject) => Some(subject),
            Err(err) => return Err(err),
        },
        None => None,
    };
    let run_id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let workflow = match row_str(row, "workflow") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let version = match row_i64(row, "version") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let title = match row_str(row, "title") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let status_raw = match row_str(row, "status") {
        Ok(raw) => raw,
        Err(err) => return Err(err),
    };
    let detail = match row_opt_str(row, "detail") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let result_raw = match row_opt_str(row, "result_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let result = match result_raw {
        Some(raw) => match decode_json(&raw, "result") {
            Ok(result) => Some(result),
            Err(err) => return Err(err),
        },
        None => None,
    };
    let pauses = match row_i64(row, "pauses") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let resumes_at_ms = match row_opt_i64(row, "resumes_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let parent_run_id = match row_opt_str(row, "parent_run_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let parent_step = match row_opt_str(row, "parent_step") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let started_at_ms = match row_i64(row, "started_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let updated_at_ms = match row_i64(row, "updated_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let ended_at_ms = match row_opt_i64(row, "ended_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(WorkflowRun {
        run_id,
        workflow,
        version,
        title,
        status: parse_workflow_status(&status_raw),
        detail,
        result,
        pauses,
        retired: false,
        resumes_at: resumes_at_ms.map(iso_from_ms),
        parent_run_id,
        parent_step,
        tags,
        subject,
        started_at: iso_from_ms(started_at_ms),
        updated_at: iso_from_ms(updated_at_ms),
        ended_at: ended_at_ms.map(iso_from_ms),
    })
}

fn row_to_workflow_step(row: &SqliteRow) -> Result<WorkflowStep, CoreError> {
    let name = match row_str(row, "name") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let kind = match row_str(row, "kind") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let status = match row_str(row, "status") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let attempts = match row_i64(row, "attempts") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let detail = match row_opt_str(row, "detail") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let thread_id = match row_opt_str(row, "thread_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let result_raw = match row_opt_str(row, "result_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let result = match result_raw {
        Some(raw) => match decode_json(&raw, "step result") {
            Ok(result) => Some(result),
            Err(err) => return Err(err),
        },
        None => None,
    };
    let said = match row_opt_str(row, "said") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let started_at_ms = match row_i64(row, "started_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let ended_at_ms = match row_opt_i64(row, "ended_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(WorkflowStep {
        name,
        kind,
        status,
        attempts,
        detail,
        thread_id,
        environment_id: None,
        result,
        said,
        ahead: None,
        started_at: iso_from_ms(started_at_ms),
        ended_at: ended_at_ms.map(iso_from_ms),
    })
}

fn row_to_workflow_question(row: &SqliteRow) -> Result<WorkflowQuestion, CoreError> {
    let thread_id = match row_opt_str(row, "thread_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let run_id = match row_str(row, "run_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let name = match row_str(row, "name") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let request = match decode_row(row, "request_json", "question request") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let kind = match row_opt_str(row, "kind") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let asked_at_ms = match row_i64(row, "asked_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(WorkflowQuestion {
        run_id,
        name,
        request,
        kind,
        asked_at: iso_from_ms(asked_at_ms),
        thread: thread_id.map(|thread_id| kingscode_protocol::WorkflowQuestionThread {
            thread_id,
            environment_id: None,
        }),
    })
}

impl CoreStore {
    // ---- Scheduled tasks -------------------------------------------------------------------

    /// Every scheduled task, oldest first.
    pub async fn list_scheduled_tasks(&self) -> Result<Vec<ScheduledTaskRecord>, CoreError> {
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {TASK_COLUMNS} FROM scheduled_tasks ORDER BY created_at_ms"
        )))
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_scheduled_tasks", err)),
        };
        rows.iter().map(row_to_task).collect()
    }

    /// The bot's own scheduled tasks, newest first; they stay out of the normal task list.
    pub async fn list_bot_scheduled_tasks(
        &self,
        bot_id: &str,
    ) -> Result<Vec<ScheduledTaskRecord>, CoreError> {
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {TASK_COLUMNS} FROM scheduled_tasks WHERE bot_id = ? \
             ORDER BY created_at_ms DESC"
        )))
        .bind(bot_id)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_bot_scheduled_tasks", err)),
        };
        rows.iter().map(row_to_task).collect()
    }

    pub async fn get_scheduled_task(&self, id: &str) -> Result<ScheduledTaskRecord, CoreError> {
        let row = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {TASK_COLUMNS} FROM scheduled_tasks WHERE id = ?"
        )))
        .bind(id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_scheduled_task", err)),
        };
        match row {
            Some(row) => row_to_task(&row),
            None => Err(CoreError::NotFound(format!("scheduled task '{id}'"))),
        }
    }

    /// The task whose hashed webhook token is `token_hash`.
    pub async fn scheduled_task_by_webhook_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ScheduledTaskRecord>, CoreError> {
        let row = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {TASK_COLUMNS} FROM scheduled_tasks WHERE webhook_token_hash = ?"
        )))
        .bind(token_hash)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("scheduled_task_by_webhook_hash", err)),
        };
        match row {
            Some(row) => match row_to_task(&row) {
                Ok(task) => Ok(Some(task)),
                Err(err) => Err(err),
            },
            None => Ok(None),
        }
    }

    /// Inserts or updates a task. Returns the saved row. `thread_id` is the task's whole binding:
    /// the caller resolves "keep the current thread" vs "unbind", so `None` clears it.
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_scheduled_task(
        &self,
        id: Option<&str>,
        project_id: &str,
        title: &str,
        prompt: &str,
        enabled: bool,
        schedule: &ScheduledTaskSchedule,
        thread_id: Option<&str>,
        thread_mode: TaskThreadMode,
        workspace_strategy: &Value,
        model_selection: &TaskModelSelection,
        runtime_mode: kingscode_protocol::RuntimeMode,
        interaction_mode: kingscode_protocol::InteractionMode,
        created_by: &str,
        creation_source: &str,
        next_run_at_ms: Option<i64>,
        webhook_token_hash: Option<&str>,
        webhook_path: Option<&str>,
        webhook_secret: Option<&str>,
    ) -> Result<ScheduledTaskRecord, CoreError> {
        let now_ms = now_epoch_ms();
        let task_id = match id {
            Some(id) => id.to_string(),
            None => Uuid::new_v4().to_string(),
        };
        let kind = match schedule {
            ScheduledTaskSchedule::Interval { .. } => "interval",
            ScheduledTaskSchedule::FixedTime { .. } => "fixed_time",
            ScheduledTaskSchedule::Once { .. } => "once",
            ScheduledTaskSchedule::Webhook { .. } => "webhook",
        };
        let schedule_json = match encode_json(schedule, "schedule") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let workspace_json = match encode_json(workspace_strategy, "workspace strategy") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let model_json = match encode_json(model_selection, "model selection") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let runtime = match runtime_mode {
            kingscode_protocol::RuntimeMode::ApprovalRequired => "approval-required",
            kingscode_protocol::RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
            kingscode_protocol::RuntimeMode::Auto => "auto",
            kingscode_protocol::RuntimeMode::FullAccess => "full-access",
        };
        let interaction = match interaction_mode {
            kingscode_protocol::InteractionMode::Plan => "plan",
            kingscode_protocol::InteractionMode::Default => "default",
        };
        let result = sqlx::query(
            "INSERT INTO scheduled_tasks (id, project_id, title, prompt, enabled, schedule_kind, \
             schedule_json, thread_id, thread_mode, workspace_strategy_json, model_selection_json, runtime_mode, \
             interaction_mode, created_by, creation_source, next_run_at_ms, last_run_status, \
             run_count, webhook_token_hash, webhook_path, webhook_secret, created_at_ms, \
             updated_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'never', 0, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET project_id = excluded.project_id, \
             title = excluded.title, prompt = excluded.prompt, enabled = excluded.enabled, \
             schedule_kind = excluded.schedule_kind, schedule_json = excluded.schedule_json, \
             thread_id = excluded.thread_id, \
             thread_mode = excluded.thread_mode, \
             workspace_strategy_json = excluded.workspace_strategy_json, \
             model_selection_json = excluded.model_selection_json, \
             runtime_mode = excluded.runtime_mode, \
             interaction_mode = excluded.interaction_mode, \
             next_run_at_ms = excluded.next_run_at_ms, \
             webhook_token_hash = COALESCE(excluded.webhook_token_hash, scheduled_tasks.webhook_token_hash), \
             webhook_path = COALESCE(excluded.webhook_path, scheduled_tasks.webhook_path), \
             webhook_secret = COALESCE(excluded.webhook_secret, scheduled_tasks.webhook_secret), \
             updated_at_ms = excluded.updated_at_ms",
        )
        .bind(&task_id)
        .bind(project_id)
        .bind(title)
        .bind(prompt)
        .bind(i64::from(enabled))
        .bind(kind)
        .bind(&schedule_json)
        .bind(thread_id)
        .bind(thread_mode_str(thread_mode))
        .bind(&workspace_json)
        .bind(&model_json)
        .bind(runtime)
        .bind(interaction)
        .bind(created_by)
        .bind(creation_source)
        .bind(next_run_at_ms)
        .bind(webhook_token_hash)
        .bind(webhook_path)
        .bind(webhook_secret)
        .bind(now_ms)
        .bind(now_ms)
        .execute(self.db().writer())
        .await;

        match result {
            Ok(_) => (),
            Err(err) => return Err(db_err("upsert_scheduled_task", err)),
        };
        self.get_scheduled_task(&task_id).await
    }

    pub async fn set_scheduled_task_enabled(
        &self,
        id: &str,
        enabled: bool,
        next_run_at_ms: Option<i64>,
    ) -> Result<ScheduledTaskRecord, CoreError> {
        let now_ms = now_epoch_ms();
        match sqlx::query(
            "UPDATE scheduled_tasks SET enabled = ?, next_run_at_ms = ?, updated_at_ms = ? \
             WHERE id = ?",
        )
        .bind(i64::from(enabled))
        .bind(next_run_at_ms)
        .bind(now_ms)
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                return Err(CoreError::NotFound(format!("scheduled task '{id}'")));
            }
            Ok(_) => (),
            Err(err) => return Err(db_err("set_scheduled_task_enabled", err)),
        }
        self.get_scheduled_task(id).await
    }

    /// Makes the task one of `bot_id`'s schedules. `upsert_scheduled_task` never touches these
    /// columns, so a later save keeps the binding.
    pub async fn set_scheduled_task_bot(
        &self,
        task_id: &str,
        bot_id: &str,
        runs_in: BotRunsIn,
        results_to: BotResultsTo,
    ) -> Result<(), CoreError> {
        let runs_in = match runs_in {
            BotRunsIn::NewChat => "new_chat",
            BotRunsIn::HomeChat => "home_chat",
        };
        let results_to = match results_to {
            BotResultsTo::Chat => "chat",
            BotResultsTo::Notification => "notification",
            BotResultsTo::None => "none",
        };
        match sqlx::query(
            "UPDATE scheduled_tasks SET bot_id = ?, bot_runs_in = ?, bot_results_to = ?, \
             updated_at_ms = ? WHERE id = ?",
        )
        .bind(bot_id)
        .bind(runs_in)
        .bind(results_to)
        .bind(now_epoch_ms())
        .bind(task_id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("scheduled task '{task_id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_scheduled_task_bot", err)),
        }
    }

    pub async fn delete_scheduled_task(&self, id: &str) -> Result<(), CoreError> {
        match sqlx::query("DELETE FROM scheduled_tasks WHERE id = ?")
            .bind(id)
            .execute(self.db().writer())
            .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("scheduled task '{id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("delete_scheduled_task", err)),
        }
    }

    /// The task's next due time, if any enabled task has one.
    pub async fn next_scheduled_run_at(&self) -> Result<Option<i64>, CoreError> {
        match sqlx::query_scalar::<_, Option<i64>>(
            "SELECT MIN(next_run_at_ms) FROM scheduled_tasks WHERE enabled = 1",
        )
        .fetch_one(self.db().reader())
        .await
        {
            Ok(value) => Ok(value),
            Err(err) => Err(db_err("next_scheduled_run_at", err)),
        }
    }

    /// The ids of enabled tasks due at or before `now_ms`.
    pub async fn due_scheduled_task_ids(&self, now_ms: i64) -> Result<Vec<String>, CoreError> {
        match sqlx::query_scalar::<_, String>(
            "SELECT id FROM scheduled_tasks WHERE enabled = 1 AND next_run_at_ms IS NOT NULL \
             AND next_run_at_ms <= ? ORDER BY next_run_at_ms",
        )
        .bind(now_ms)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(ids) => Ok(ids),
            Err(err) => Err(db_err("due_scheduled_task_ids", err)),
        }
    }

    /// Whether the task has a run still marked running.
    pub async fn scheduled_task_has_running_run(&self, id: &str) -> Result<bool, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM scheduled_task_runs WHERE task_id = ? AND status = 'running'",
        )
        .bind(id)
        .fetch_one(self.db().reader())
        .await
        {
            Ok(count) => Ok(count > 0),
            Err(err) => Err(db_err("scheduled_task_has_running_run", err)),
        }
    }

    /// Claims the task's next occurrence: inserts its run row and moves `next_run_at_ms` to
    /// `following_run_at_ms` (or clears it) in one transaction. `None` when another claim won.
    pub async fn claim_scheduled_task_occurrence(
        &self,
        id: &str,
        scheduled_for_ms: i64,
        following_run_at_ms: Option<i64>,
        skip_reason: Option<&str>,
    ) -> Result<Option<ScheduledTaskClaim>, CoreError> {
        let now_ms = now_epoch_ms();
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("claim_scheduled_task_occurrence begin", err)),
        };
        // Only the claim that still sees this exact occurrence moves the schedule on.
        let moved = match sqlx::query(
            "UPDATE scheduled_tasks SET next_run_at_ms = ?, last_run_at_ms = ?, updated_at_ms = ? \
             WHERE id = ? AND next_run_at_ms = ?",
        )
        .bind(following_run_at_ms)
        .bind(now_ms)
        .bind(now_ms)
        .bind(id)
        .bind(scheduled_for_ms)
        .execute(&mut *tx)
        .await
        {
            Ok(done) => done.rows_affected() == 1,
            Err(err) => return Err(db_err("claim_scheduled_task_occurrence move", err)),
        };
        if !moved {
            let _ = tx.rollback().await;
            return Ok(None);
        }
        let run_id = Uuid::new_v4().to_string();
        let status = if skip_reason.is_some() {
            "skipped"
        } else {
            "running"
        };
        if let Err(err) = sqlx::query(
            "INSERT INTO scheduled_task_runs (id, task_id, scheduled_for_ms, started_at_ms, \
             finished_at_ms, status, error) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&run_id)
        .bind(id)
        .bind(scheduled_for_ms)
        .bind(now_ms)
        .bind(if skip_reason.is_some() {
            Some(now_ms)
        } else {
            None
        })
        .bind(status)
        .bind(skip_reason)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("claim_scheduled_task_occurrence run", err));
        }
        // A skip is not a failure: the run row carries it, and the task keeps its last outcome.
        if skip_reason.is_none()
            && let Err(err) = sqlx::query(
                "UPDATE scheduled_tasks SET last_run_status = 'running', last_run_error = NULL \
                 WHERE id = ?",
            )
            .bind(id)
            .execute(&mut *tx)
            .await
        {
            return Err(db_err("claim_scheduled_task_occurrence running", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("claim_scheduled_task_occurrence commit", err));
        }
        let task = match self.get_scheduled_task(id).await {
            Ok(task) => task,
            Err(err) => return Err(err),
        };
        Ok(Some(ScheduledTaskClaim {
            run_id,
            task,
            scheduled_for_ms,
            manual: false,
            untrusted_input: None,
            payload_file: None,
        }))
    }

    /// Starts an extra, off-schedule run of the task now (a user's "run now"). Its schedule is
    /// untouched, and it works on a disabled, webhook, or finished one-time task too. `None`
    /// while a run of the task is still going.
    pub async fn claim_manual_scheduled_task_run(
        &self,
        id: &str,
    ) -> Result<Option<ScheduledTaskClaim>, CoreError> {
        let now_ms = now_epoch_ms();
        let run_id = Uuid::new_v4().to_string();
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("claim_manual_scheduled_task_run begin", err)),
        };
        // A manual run has no occurrence of its own: it is marked `manual`, which keeps it out
        // of the occurrence index, and the NOT EXISTS guard is what refuses an overlap.
        let inserted = match sqlx::query(
            "INSERT INTO scheduled_task_runs (id, task_id, scheduled_for_ms, \
             started_at_ms, status, manual) SELECT ?, id, ?, ?, 'running', 1 FROM scheduled_tasks \
             WHERE id = ? AND NOT EXISTS (SELECT 1 FROM scheduled_task_runs \
             WHERE task_id = ? AND status = 'running')",
        )
        .bind(&run_id)
        .bind(now_ms)
        .bind(now_ms)
        .bind(id)
        .bind(id)
        .execute(&mut *tx)
        .await
        {
            Ok(done) => done.rows_affected() == 1,
            Err(err) => return Err(db_err("claim_manual_scheduled_task_run run", err)),
        };
        if !inserted {
            let _ = tx.rollback().await;
            // Tell a missing task apart from a busy one.
            return match self.get_scheduled_task(id).await {
                Ok(_) => Ok(None),
                Err(err) => Err(err),
            };
        }
        if let Err(err) = sqlx::query(
            "UPDATE scheduled_tasks SET last_run_at_ms = ?, last_run_status = 'running', \
             last_run_error = NULL, updated_at_ms = ? WHERE id = ?",
        )
        .bind(now_ms)
        .bind(now_ms)
        .bind(id)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("claim_manual_scheduled_task_run task", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("claim_manual_scheduled_task_run commit", err));
        }
        let task = match self.get_scheduled_task(id).await {
            Ok(task) => task,
            Err(err) => return Err(err),
        };
        Ok(Some(ScheduledTaskClaim {
            run_id,
            task,
            scheduled_for_ms: now_ms,
            manual: true,
            untrusted_input: None,
            payload_file: None,
        }))
    }

    /// The turn that the user message `message_id` started on `thread_id`, if it has started.
    /// Unattended runs use it to follow a queued prompt to its turn.
    pub async fn turn_for_user_message(
        &self,
        thread_id: &str,
        message_id: &str,
    ) -> Result<Option<String>, CoreError> {
        match sqlx::query_scalar::<_, Option<String>>(
            "SELECT json_extract(payload_json, '$.turn_id') FROM thread_events \
             WHERE thread_id = ? AND kind = 'user_message' \
             AND json_extract(payload_json, '$.message_id') = ? LIMIT 1",
        )
        .bind(thread_id)
        .bind(message_id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(turn_id) => Ok(turn_id.flatten()),
            Err(err) => Err(db_err("turn_for_user_message", err)),
        }
    }

    /// Binds `thread_id` to the task if it has no thread yet, so the UI can link a run that
    /// is still going.
    pub async fn bind_scheduled_task_thread_if_unset(
        &self,
        id: &str,
        thread_id: &str,
    ) -> Result<(), CoreError> {
        match sqlx::query(
            "UPDATE scheduled_tasks SET thread_id = ?, updated_at_ms = ? \
             WHERE id = ? AND thread_id IS NULL",
        )
        .bind(thread_id)
        .bind(now_epoch_ms())
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("bind_scheduled_task_thread_if_unset", err)),
        }
    }

    /// Records a run's thread and its outcome.
    pub async fn finish_scheduled_task_run(
        &self,
        run_id: &str,
        task_id: &str,
        thread_id: Option<&str>,
        succeeded: bool,
        error: Option<&str>,
    ) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        let status = if succeeded { "succeeded" } else { "failed" };
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("finish_scheduled_task_run begin", err)),
        };
        if let Err(err) = sqlx::query(
            "UPDATE scheduled_task_runs SET status = ?, finished_at_ms = ?, thread_id = ?, \
             error = ? WHERE id = ?",
        )
        .bind(status)
        .bind(now_ms)
        .bind(thread_id)
        .bind(error)
        .bind(run_id)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("finish_scheduled_task_run update", err));
        }
        if let Err(err) = sqlx::query(
            "UPDATE scheduled_tasks SET last_run_status = ?, last_run_error = ?, run_count = \
             run_count + 1, thread_id = COALESCE(thread_id, ?), updated_at_ms = ? WHERE id = ?",
        )
        .bind(status)
        .bind(error)
        .bind(thread_id)
        .bind(now_ms)
        .bind(task_id)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("finish_scheduled_task_run task", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("finish_scheduled_task_run commit", err));
        }
        Ok(())
    }

    /// Marks every run left running by a crash as failed, and disables finished one-time tasks.
    /// Returns how many runs were stranded.
    pub async fn reconcile_scheduled_runs(&self) -> Result<u64, CoreError> {
        let now_ms = now_epoch_ms();
        let stranded = match sqlx::query(
            "UPDATE scheduled_task_runs SET status = 'failed', finished_at_ms = ?, \
             error = 'interrupted by restart' WHERE status = 'running'",
        )
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => done.rows_affected(),
            Err(err) => return Err(db_err("reconcile_scheduled_runs runs", err)),
        };
        if let Err(err) = sqlx::query(
            "UPDATE scheduled_tasks SET last_run_status = 'failed', \
             last_run_error = 'interrupted by restart', updated_at_ms = ? \
             WHERE last_run_status = 'running'",
        )
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("reconcile_scheduled_runs tasks", err));
        }
        Ok(stranded)
    }

    /// Marks every automation run left running by a crash as failed. Returns how many were
    /// stranded.
    pub async fn reconcile_automation_runs(&self) -> Result<u64, CoreError> {
        let now_ms = now_epoch_ms();
        let stranded = match sqlx::query(
            "UPDATE automation_runs SET status = ?, finished_at_ms = ?, \
             detail = 'interrupted by restart' WHERE status = ?",
        )
        .bind(automation_run_status_str(AutomationRunStatus::Failed))
        .bind(now_ms)
        .bind(automation_run_status_str(AutomationRunStatus::Running))
        .execute(self.db().writer())
        .await
        {
            Ok(done) => done.rows_affected(),
            Err(err) => return Err(db_err("reconcile_automation_runs", err)),
        };
        Ok(stranded)
    }

    /// Saves one webhook delivery and returns its id.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_webhook_delivery(
        &self,
        task_id: &str,
        method: &str,
        content_type: Option<&str>,
        body_bytes: i64,
        outcome: &str,
        signature_verified: bool,
        missing_fields: &[String],
        error: Option<&str>,
        query: &str,
        headers: &std::collections::BTreeMap<String, String>,
        body: &str,
        body_truncated: bool,
        rendered_prompt: Option<&str>,
        replay_key: Option<&str>,
        coalesce_key: Option<&str>,
    ) -> Result<String, CoreError> {
        let id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();
        let missing_json = match encode_json(&missing_fields.to_vec(), "missing fields") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let headers_json = match encode_json(headers, "headers") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        if let Err(err) = sqlx::query(
            "INSERT INTO scheduled_task_webhook_deliveries (id, task_id, received_at_ms, method, \
             content_type, body_bytes, outcome, signature_verified, missing_fields_json, error, \
             query, headers_json, body, body_truncated, rendered_prompt, replay_key, \
             coalesce_key) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(task_id)
        .bind(now_ms)
        .bind(method)
        .bind(content_type)
        .bind(body_bytes)
        .bind(outcome)
        .bind(i64::from(signature_verified))
        .bind(&missing_json)
        .bind(error)
        .bind(query)
        .bind(&headers_json)
        .bind(body)
        .bind(i64::from(body_truncated))
        .bind(rendered_prompt)
        .bind(replay_key)
        .bind(coalesce_key)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("record_webhook_delivery", err));
        }
        Ok(id)
    }

    /// Whether a delivery of the task with this replay key already ran (or was folded into a
    /// run), so a repeated request is a duplicate.
    pub async fn webhook_replay_seen(
        &self,
        task_id: &str,
        replay_key: &str,
    ) -> Result<bool, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM scheduled_task_webhook_deliveries WHERE task_id = ? \
             AND replay_key = ? AND outcome IN ('accepted', 'coalesced')",
        )
        .bind(task_id)
        .bind(replay_key)
        .fetch_one(self.db().reader())
        .await
        {
            Ok(count) => Ok(count > 0),
            Err(err) => Err(db_err("webhook_replay_seen", err)),
        }
    }

    /// Whether a delivery of the task with this coalesce key started a run since `since_ms`.
    pub async fn webhook_coalesce_recent(
        &self,
        task_id: &str,
        coalesce_key: &str,
        since_ms: i64,
    ) -> Result<bool, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM scheduled_task_webhook_deliveries WHERE task_id = ? \
             AND coalesce_key = ? AND outcome = 'accepted' AND received_at_ms >= ?",
        )
        .bind(task_id)
        .bind(coalesce_key)
        .bind(since_ms)
        .fetch_one(self.db().reader())
        .await
        {
            Ok(count) => Ok(count > 0),
            Err(err) => Err(db_err("webhook_coalesce_recent", err)),
        }
    }

    /// How many deliveries of the task started a run since `since_ms`, for the rate limit.
    pub async fn webhook_accepted_since(
        &self,
        task_id: &str,
        since_ms: i64,
    ) -> Result<i64, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM scheduled_task_webhook_deliveries WHERE task_id = ? \
             AND outcome = 'accepted' AND received_at_ms >= ?",
        )
        .bind(task_id)
        .bind(since_ms)
        .fetch_one(self.db().reader())
        .await
        {
            Ok(count) => Ok(count),
            Err(err) => Err(db_err("webhook_accepted_since", err)),
        }
    }

    /// Sets (or, with `None`, removes) the task's webhook URL token: its hash for lookups and
    /// the path the UI shows. Removing it also forgets the signing secret.
    pub async fn set_scheduled_task_webhook_token(
        &self,
        id: &str,
        token: Option<(&str, &str)>,
    ) -> Result<(), CoreError> {
        let (hash, path) = match token {
            Some((hash, path)) => (Some(hash), Some(path)),
            None => (None, None),
        };
        match sqlx::query(
            "UPDATE scheduled_tasks SET webhook_token_hash = ?, webhook_path = ?, \
             webhook_secret = CASE WHEN ? IS NULL THEN NULL ELSE webhook_secret END, \
             updated_at_ms = ? WHERE id = ?",
        )
        .bind(hash)
        .bind(path)
        .bind(hash)
        .bind(now_epoch_ms())
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("scheduled task '{id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_scheduled_task_webhook_token", err)),
        }
    }

    /// Sets or clears the secret webhook signatures are checked with.
    pub async fn set_scheduled_task_webhook_secret(
        &self,
        id: &str,
        secret: Option<&str>,
    ) -> Result<(), CoreError> {
        match sqlx::query(
            "UPDATE scheduled_tasks SET webhook_secret = ?, updated_at_ms = ? WHERE id = ?",
        )
        .bind(secret)
        .bind(now_epoch_ms())
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_scheduled_task_webhook_secret", err)),
        }
    }

    /// Recent deliveries of one task, newest first.
    pub async fn list_webhook_deliveries(
        &self,
        task_id: &str,
        limit: i64,
    ) -> Result<Vec<kingscode_protocol::ScheduledTaskWebhookDeliverySummary>, CoreError> {
        let rows = match sqlx::query(
            "SELECT id, task_id, received_at_ms, method, content_type, body_bytes, outcome, \
             signature_verified, missing_fields_json, error FROM scheduled_task_webhook_deliveries \
             WHERE task_id = ? ORDER BY received_at_ms DESC LIMIT ?",
        )
        .bind(task_id)
        .bind(limit)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_webhook_deliveries", err)),
        };
        rows.iter()
            .map(|row| {
                let id = match row_str(row, "id") {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                let task_id = match row_str(row, "task_id") {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                let received_at_ms = match row_i64(row, "received_at_ms") {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                let method = match row_str(row, "method") {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                let content_type = match row_opt_str(row, "content_type") {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                let body_bytes = match row_i64(row, "body_bytes") {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                let outcome = match row_str(row, "outcome") {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                let signature_verified = match row_bool(row, "signature_verified") {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                let missing_fields = match decode_row(row, "missing_fields_json", "missing fields")
                {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                let error = match row_opt_str(row, "error") {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
                Ok(kingscode_protocol::ScheduledTaskWebhookDeliverySummary {
                    id,
                    task_id,
                    received_at: iso_from_ms(received_at_ms),
                    method,
                    content_type,
                    body_bytes,
                    outcome,
                    signature_verified,
                    missing_fields,
                    error,
                })
            })
            .collect()
    }

    /// One delivery with its request.
    pub async fn get_webhook_delivery(
        &self,
        task_id: &str,
        delivery_id: &str,
    ) -> Result<kingscode_protocol::ScheduledTaskWebhookDelivery, CoreError> {
        let row = match sqlx::query(
            "SELECT id, task_id, received_at_ms, method, content_type, body_bytes, outcome, \
             signature_verified, missing_fields_json, error, query, headers_json, body, \
             body_truncated, rendered_prompt FROM scheduled_task_webhook_deliveries \
             WHERE id = ? AND task_id = ?",
        )
        .bind(delivery_id)
        .bind(task_id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_webhook_delivery", err)),
        };
        let Some(row) = row else {
            return Err(CoreError::NotFound(format!(
                "webhook delivery '{delivery_id}'"
            )));
        };
        let id = match row_str(&row, "id") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let task_id = match row_str(&row, "task_id") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let received_at_ms = match row_i64(&row, "received_at_ms") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let method = match row_str(&row, "method") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let content_type = match row_opt_str(&row, "content_type") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let body_bytes = match row_i64(&row, "body_bytes") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let outcome = match row_str(&row, "outcome") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let signature_verified = match row_bool(&row, "signature_verified") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let missing_fields = match decode_row(&row, "missing_fields_json", "missing") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let error = match row_opt_str(&row, "error") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let query = match row_str(&row, "query") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let headers = match decode_row(&row, "headers_json", "headers") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let body = match row_str(&row, "body") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let body_truncated = match row_bool(&row, "body_truncated") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let rendered_prompt = match row_opt_str(&row, "rendered_prompt") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        Ok(kingscode_protocol::ScheduledTaskWebhookDelivery {
            summary: kingscode_protocol::ScheduledTaskWebhookDeliverySummary {
                id,
                task_id,
                received_at: iso_from_ms(received_at_ms),
                method,
                content_type,
                body_bytes,
                outcome,
                signature_verified,
                missing_fields,
                error,
            },
            query,
            headers,
            body,
            body_truncated,
            rendered_prompt,
        })
    }

    // ---- Automations -----------------------------------------------------------------------

    pub async fn list_automations(
        &self,
        project_id: Option<&str>,
    ) -> Result<Vec<AutomationRecord>, CoreError> {
        let rows = match project_id {
            Some(project_id) => {
                sqlx::query(
                    "SELECT id, project_id, name, enabled, trigger_kind, trigger_json, \
                 conditions_json, actions_json, max_iterations, consecutive_failures, \
                 disabled_reason, run_count, created_at_ms, updated_at_ms, bot_id FROM automations \
                 WHERE project_id = ? OR project_id IS NULL ORDER BY created_at_ms",
                )
                .bind(project_id)
                .fetch_all(self.db().reader())
                .await
            }
            None => {
                sqlx::query(
                    "SELECT id, project_id, name, enabled, trigger_kind, trigger_json, \
                 conditions_json, actions_json, max_iterations, consecutive_failures, \
                 disabled_reason, run_count, created_at_ms, updated_at_ms, bot_id FROM automations \
                 ORDER BY created_at_ms",
                )
                .fetch_all(self.db().reader())
                .await
            }
        };
        let rows = match rows {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_automations", err)),
        };
        rows.iter().map(row_to_automation).collect()
    }

    /// The bot's own event triggers, oldest first; they stay out of the normal automation list.
    pub async fn list_bot_automations(
        &self,
        bot_id: &str,
    ) -> Result<Vec<AutomationRecord>, CoreError> {
        let rows = match sqlx::query(
            "SELECT id, project_id, name, enabled, trigger_kind, trigger_json, \
             conditions_json, actions_json, max_iterations, consecutive_failures, \
             disabled_reason, run_count, created_at_ms, updated_at_ms, bot_id FROM automations \
             WHERE bot_id = ? ORDER BY created_at_ms",
        )
        .bind(bot_id)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_bot_automations", err)),
        };
        rows.iter().map(row_to_automation).collect()
    }

    pub async fn get_automation(&self, id: &str) -> Result<AutomationRecord, CoreError> {
        let row = match sqlx::query(
            "SELECT id, project_id, name, enabled, trigger_kind, trigger_json, conditions_json, \
             actions_json, max_iterations, consecutive_failures, disabled_reason, run_count, \
             created_at_ms, updated_at_ms, bot_id FROM automations WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_automation", err)),
        };
        match row {
            Some(row) => row_to_automation(&row),
            None => Err(CoreError::NotFound(format!("automation '{id}'"))),
        }
    }

    /// Inserts or updates an automation and returns the saved row.
    ///
    /// The update leaves `bot_id` alone, so saving a bot's event trigger keeps it the bot's.
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_automation(
        &self,
        id: Option<&str>,
        project_id: Option<&str>,
        name: &str,
        enabled: bool,
        trigger: &AutomationTrigger,
        conditions: &[AutomationCondition],
        actions: &[AutomationAction],
        max_iterations: Option<i64>,
    ) -> Result<AutomationRecord, CoreError> {
        let now_ms = now_epoch_ms();
        let automation_id = match id {
            Some(id) => id.to_string(),
            None => Uuid::new_v4().to_string(),
        };
        let trigger_kind = match trigger {
            AutomationTrigger::Manual => "manual",
            AutomationTrigger::ThreadStatus { .. } => "thread_status",
            AutomationTrigger::TurnEnded { .. } => "turn_ended",
            AutomationTrigger::ScheduledTaskRan { .. } => "scheduled_task_ran",
            AutomationTrigger::PullRequestState { .. } => "pull_request_state",
        };
        let trigger_json = match encode_json(trigger, "trigger") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let conditions_json = match encode_json(&conditions.to_vec(), "conditions") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let actions_json = match encode_json(&actions.to_vec(), "actions") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        if let Err(err) = sqlx::query(
            "INSERT INTO automations (id, project_id, name, enabled, trigger_kind, trigger_json, \
             conditions_json, actions_json, max_iterations, created_at_ms, updated_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET project_id = excluded.project_id, \
             name = excluded.name, enabled = excluded.enabled, \
             trigger_kind = excluded.trigger_kind, trigger_json = excluded.trigger_json, \
             conditions_json = excluded.conditions_json, actions_json = excluded.actions_json, \
             max_iterations = excluded.max_iterations, disabled_reason = NULL, \
             consecutive_failures = 0, updated_at_ms = excluded.updated_at_ms",
        )
        .bind(&automation_id)
        .bind(project_id)
        .bind(name)
        .bind(i64::from(enabled))
        .bind(trigger_kind)
        .bind(&trigger_json)
        .bind(&conditions_json)
        .bind(&actions_json)
        .bind(max_iterations)
        .bind(now_ms)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("upsert_automation", err));
        }
        self.get_automation(&automation_id).await
    }

    pub async fn set_automation_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<AutomationRecord, CoreError> {
        let now_ms = now_epoch_ms();
        match sqlx::query(
            "UPDATE automations SET enabled = ?, disabled_reason = NULL, \
             consecutive_failures = 0, updated_at_ms = ? WHERE id = ?",
        )
        .bind(i64::from(enabled))
        .bind(now_ms)
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                return Err(CoreError::NotFound(format!("automation '{id}'")));
            }
            Ok(_) => (),
            Err(err) => return Err(db_err("set_automation_enabled", err)),
        }
        self.get_automation(id).await
    }

    /// Makes the automation one of `bot_id`'s event triggers. `upsert_automation` never touches
    /// `bot_id`, so a later save keeps the binding.
    pub async fn set_automation_bot(
        &self,
        automation_id: &str,
        bot_id: &str,
    ) -> Result<(), CoreError> {
        match sqlx::query("UPDATE automations SET bot_id = ?, updated_at_ms = ? WHERE id = ?")
            .bind(bot_id)
            .bind(now_epoch_ms())
            .bind(automation_id)
            .execute(self.db().writer())
            .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("automation '{automation_id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("set_automation_bot", err)),
        }
    }

    pub async fn delete_automation(&self, id: &str) -> Result<(), CoreError> {
        match sqlx::query("DELETE FROM automations WHERE id = ?")
            .bind(id)
            .execute(self.db().writer())
            .await
        {
            Ok(done) if done.rows_affected() == 0 => {
                Err(CoreError::NotFound(format!("automation '{id}'")))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("delete_automation", err)),
        }
    }

    /// Inserts a run for `(automation, idempotency_key)`. `None` when that run already exists.
    pub async fn begin_automation_run(
        &self,
        automation_id: &str,
        idempotency_key: &str,
        trigger_event: &Value,
    ) -> Result<Option<AutomationRun>, CoreError> {
        let id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();
        let event_json = match encode_json(trigger_event, "trigger event") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        let inserted = match sqlx::query(
            "INSERT OR IGNORE INTO automation_runs (id, automation_id, idempotency_key, \
             trigger_event_json, status, started_at_ms) VALUES (?, ?, ?, ?, 'running', ?)",
        )
        .bind(&id)
        .bind(automation_id)
        .bind(idempotency_key)
        .bind(&event_json)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => done.rows_affected() == 1,
            Err(err) => return Err(db_err("begin_automation_run", err)),
        };
        if !inserted {
            return Ok(None);
        }
        if let Err(err) = sqlx::query(
            "UPDATE automations SET run_count = run_count + 1, updated_at_ms = ? WHERE id = ?",
        )
        .bind(now_ms)
        .bind(automation_id)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("begin_automation_run count", err));
        }
        Ok(Some(AutomationRun {
            id,
            automation_id: automation_id.to_string(),
            status: AutomationRunStatus::Running,
            trigger_event: event_json,
            detail: None,
            started_at: iso_from_ms(now_ms),
            finished_at: None,
        }))
    }

    /// Records a run's outcome and updates the automation's failure chain.
    pub async fn finish_automation_run(
        &self,
        run_id: &str,
        automation_id: &str,
        status: AutomationRunStatus,
        detail: Option<&str>,
        max_iterations: Option<i64>,
    ) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("finish_automation_run begin", err)),
        };
        if let Err(err) = sqlx::query(
            "UPDATE automation_runs SET status = ?, detail = ?, finished_at_ms = ? WHERE id = ?",
        )
        .bind(automation_run_status_str(status))
        .bind(detail)
        .bind(now_ms)
        .bind(run_id)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("finish_automation_run update", err));
        }
        match status {
            AutomationRunStatus::Failed => {
                if let Err(err) = sqlx::query(
                    "UPDATE automations SET consecutive_failures = consecutive_failures + 1, \
                     enabled = CASE WHEN consecutive_failures + 1 >= 5 THEN 0 ELSE enabled END, \
                     disabled_reason = CASE WHEN consecutive_failures + 1 >= 5 \
                         THEN 'failures' ELSE disabled_reason END, updated_at_ms = ? WHERE id = ?",
                )
                .bind(now_ms)
                .bind(automation_id)
                .execute(&mut *tx)
                .await
                {
                    return Err(db_err("finish_automation_run failure", err));
                }
            }
            AutomationRunStatus::Succeeded => {
                if let Err(err) = sqlx::query(
                    "UPDATE automations SET consecutive_failures = 0, \
                     enabled = CASE WHEN ? IS NOT NULL AND run_count >= ? THEN 0 ELSE enabled END, \
                     disabled_reason = CASE WHEN ? IS NOT NULL AND run_count >= ? \
                         THEN 'max-iterations' ELSE disabled_reason END, updated_at_ms = ? \
                     WHERE id = ?",
                )
                .bind(max_iterations)
                .bind(max_iterations)
                .bind(max_iterations)
                .bind(max_iterations)
                .bind(now_ms)
                .bind(automation_id)
                .execute(&mut *tx)
                .await
                {
                    return Err(db_err("finish_automation_run success", err));
                }
            }
            _ => {}
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("finish_automation_run commit", err));
        }
        Ok(())
    }

    /// Recent runs, newest first.
    pub async fn list_automation_runs(
        &self,
        automation_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AutomationRun>, CoreError> {
        let rows =
            match automation_id {
                Some(id) => sqlx::query(
                    "SELECT id, automation_id, trigger_event_json, status, detail, started_at_ms, \
                 finished_at_ms FROM automation_runs WHERE automation_id = ? \
                 ORDER BY started_at_ms DESC LIMIT ?",
                )
                .bind(id)
                .bind(limit)
                .fetch_all(self.db().reader())
                .await,
                None => sqlx::query(
                    "SELECT id, automation_id, trigger_event_json, status, detail, started_at_ms, \
                 finished_at_ms FROM automation_runs ORDER BY started_at_ms DESC LIMIT ?",
                )
                .bind(limit)
                .fetch_all(self.db().reader())
                .await,
            };
        let rows = match rows {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_automation_runs", err)),
        };
        rows.iter().map(row_to_automation_run).collect()
    }

    /// Threads an automation started, so it never triggers on its own work.
    pub async fn add_automation_thread_marker(
        &self,
        automation_id: &str,
        thread_id: &str,
    ) -> Result<(), CoreError> {
        if let Err(err) = sqlx::query(
            "INSERT OR IGNORE INTO automation_threads (automation_id, thread_id, created_at_ms) \
             VALUES (?, ?, ?)",
        )
        .bind(automation_id)
        .bind(thread_id)
        .bind(now_epoch_ms())
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("add_automation_thread_marker", err));
        }
        Ok(())
    }

    pub async fn get_automation_thread_markers(
        &self,
        automation_id: &str,
    ) -> Result<Vec<String>, CoreError> {
        match sqlx::query_scalar::<_, String>(
            "SELECT thread_id FROM automation_threads WHERE automation_id = ?",
        )
        .bind(automation_id)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(ids) => Ok(ids),
            Err(err) => Err(db_err("get_automation_thread_markers", err)),
        }
    }

    // ---- Workflows -------------------------------------------------------------------------

    /// Inserts a new workflow run and returns its id.
    pub async fn create_workflow_run(
        &self,
        workflow: &str,
        version: i64,
        title: &str,
        state_json: &str,
        parent_run_id: Option<&str>,
        parent_step: Option<&str>,
    ) -> Result<String, CoreError> {
        let id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();
        if let Err(err) = sqlx::query(
            "INSERT INTO workflow_runs (id, workflow, version, title, status, state_json, \
             parent_run_id, parent_step, started_at_ms, updated_at_ms) \
             VALUES (?, ?, ?, ?, 'running', ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(workflow)
        .bind(version)
        .bind(title)
        .bind(state_json)
        .bind(parent_run_id)
        .bind(parent_step)
        .bind(now_ms)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("create_workflow_run", err));
        }
        Ok(id)
    }

    /// Saves a run's state machine and summary fields.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_workflow_run(
        &self,
        run_id: &str,
        status: WorkflowRunStatus,
        detail: Option<&str>,
        result: Option<&Value>,
        state_json: &str,
        pauses: i64,
        resumes_at_ms: Option<i64>,
    ) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        let result_json = match result {
            Some(value) => match encode_json(value, "workflow result") {
                Ok(json) => Some(json),
                Err(err) => return Err(err),
            },
            None => None,
        };
        let ended = matches!(
            status,
            WorkflowRunStatus::Completed
                | WorkflowRunStatus::Stopped
                | WorkflowRunStatus::Skipped
                | WorkflowRunStatus::Cancelled
        );
        // A cancelled run stays cancelled: a pass that was on a step when the cancel came must
        // not write its outcome over it.
        if let Err(err) = sqlx::query(
            "UPDATE workflow_runs SET status = ?, detail = ?, result_json = ?, state_json = ?, \
             pauses = ?, resumes_at_ms = ?, updated_at_ms = ?, ended_at_ms = CASE WHEN ? = 1 \
                 THEN COALESCE(ended_at_ms, ?) ELSE NULL END \
             WHERE id = ? AND status != 'cancelled'",
        )
        .bind(workflow_status_str(status))
        .bind(detail)
        .bind(result_json)
        .bind(state_json)
        .bind(pauses)
        .bind(resumes_at_ms)
        .bind(now_ms)
        .bind(i64::from(ended))
        .bind(now_ms)
        .bind(run_id)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("update_workflow_run", err));
        }
        Ok(())
    }

    /// Cancels a run that has not ended, without touching its saved state (a pass may be on a
    /// step), and withdraws its open questions. A run that already ended is left as it is;
    /// a missing run is an error.
    pub async fn cancel_workflow_run(&self, run_id: &str, reason: &str) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("cancel_workflow_run begin", err)),
        };
        let exists =
            match sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM workflow_runs WHERE id = ?")
                .bind(run_id)
                .fetch_one(&mut *tx)
                .await
            {
                Ok(count) => count > 0,
                Err(err) => return Err(db_err("cancel_workflow_run find", err)),
            };
        if !exists {
            let _ = tx.rollback().await;
            return Err(CoreError::NotFound(format!("workflow run '{run_id}'")));
        }
        let cancelled = match sqlx::query(
            "UPDATE workflow_runs SET status = 'cancelled', detail = ?, resumes_at_ms = NULL, \
             updated_at_ms = ?, ended_at_ms = COALESCE(ended_at_ms, ?) \
             WHERE id = ? AND status IN ('running', 'waiting', 'paused')",
        )
        .bind(reason)
        .bind(now_ms)
        .bind(now_ms)
        .bind(run_id)
        .execute(&mut *tx)
        .await
        {
            Ok(done) => done.rows_affected() == 1,
            Err(err) => return Err(db_err("cancel_workflow_run update", err)),
        };
        if cancelled
            && let Err(err) = sqlx::query(
                "DELETE FROM workflow_questions WHERE run_id = ? AND answer_json IS NULL",
            )
            .bind(run_id)
            .execute(&mut *tx)
            .await
        {
            return Err(db_err("cancel_workflow_run questions", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("cancel_workflow_run commit", err));
        }
        Ok(())
    }

    pub async fn get_workflow_run(&self, run_id: &str) -> Result<WorkflowRun, CoreError> {
        let row = match sqlx::query(
            "SELECT id, workflow, version, title, status, detail, result_json, pauses, \
             resumes_at_ms, parent_run_id, parent_step, tags_json, subject_json, started_at_ms, \
             updated_at_ms, ended_at_ms FROM workflow_runs WHERE id = ?",
        )
        .bind(run_id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("get_workflow_run", err)),
        };
        match row {
            Some(row) => row_to_workflow_run(&row),
            None => Err(CoreError::NotFound(format!("workflow run '{run_id}'"))),
        }
    }

    /// A run's saved state machine.
    pub async fn get_workflow_run_state(&self, run_id: &str) -> Result<Value, CoreError> {
        let raw = match sqlx::query_scalar::<_, String>(
            "SELECT state_json FROM workflow_runs WHERE id = ?",
        )
        .bind(run_id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(Some(raw)) => raw,
            Ok(None) => return Err(CoreError::NotFound(format!("workflow run '{run_id}'"))),
            Err(err) => return Err(db_err("get_workflow_run_state", err)),
        };
        decode_json(&raw, "workflow state")
    }

    /// Runs newest first, `limit` at most.
    pub async fn list_workflow_runs(&self, limit: i64) -> Result<Vec<WorkflowRun>, CoreError> {
        let rows = match sqlx::query(
            "SELECT id, workflow, version, title, status, detail, result_json, pauses, \
             resumes_at_ms, parent_run_id, parent_step, tags_json, subject_json, started_at_ms, \
             updated_at_ms, ended_at_ms FROM workflow_runs ORDER BY started_at_ms DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_workflow_runs", err)),
        };
        rows.iter().map(row_to_workflow_run).collect()
    }

    /// Runs the executor may move on by itself. A paused run (a step failed) is left for a
    /// person to resume, so it is not retried on every tick.
    pub async fn active_workflow_run_ids(&self) -> Result<Vec<String>, CoreError> {
        match sqlx::query_scalar::<_, String>(
            "SELECT id FROM workflow_runs WHERE status IN ('running', 'waiting') \
             ORDER BY started_at_ms",
        )
        .fetch_all(self.db().reader())
        .await
        {
            Ok(ids) => Ok(ids),
            Err(err) => Err(db_err("active_workflow_run_ids", err)),
        }
    }

    pub async fn workflow_run_counts(
        &self,
    ) -> Result<kingscode_protocol::WorkflowCounts, CoreError> {
        let row = match sqlx::query(
            "SELECT COUNT(*) AS total, \
             SUM(CASE WHEN status IN ('running', 'waiting', 'paused') THEN 1 ELSE 0 END) AS active, \
             SUM(CASE WHEN status = 'paused' THEN 1 ELSE 0 END) AS paused \
             FROM workflow_runs",
        )
        .fetch_one(self.db().reader())
        .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("workflow_run_counts", err)),
        };
        let questions = match sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM workflow_questions WHERE answer_json IS NULL",
        )
        .fetch_one(self.db().reader())
        .await
        {
            Ok(count) => count,
            Err(err) => return Err(db_err("workflow_run_counts questions", err)),
        };
        let paused = match row_opt_i64(&row, "paused") {
            Ok(value) => match value {
                Some(paused) => paused,
                None => 0,
            },
            Err(err) => return Err(err),
        };
        let active = match row_opt_i64(&row, "active") {
            Ok(value) => match value {
                Some(active) => active,
                None => 0,
            },
            Err(err) => return Err(err),
        };
        let total = match row_i64(&row, "total") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        Ok(kingscode_protocol::WorkflowCounts {
            needs_you: paused + questions,
            active,
            total,
        })
    }

    /// Upserts one step of a run by its position.
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_workflow_step(
        &self,
        run_id: &str,
        position: i64,
        name: &str,
        kind: &str,
        status: &str,
        detail: Option<&str>,
        thread_id: Option<&str>,
        result: Option<&Value>,
        said: Option<&str>,
    ) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        let result_json = match result {
            Some(value) => match encode_json(value, "step result") {
                Ok(json) => Some(json),
                Err(err) => return Err(err),
            },
            None => None,
        };
        if let Err(err) = sqlx::query(
            "INSERT INTO workflow_run_steps (run_id, position, name, kind, status, detail, \
             thread_id, result_json, said, started_at_ms, ended_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(run_id, position) DO UPDATE SET status = excluded.status, \
             detail = excluded.detail, thread_id = excluded.thread_id, \
             result_json = excluded.result_json, said = excluded.said, \
             ended_at_ms = excluded.ended_at_ms",
        )
        .bind(run_id)
        .bind(position)
        .bind(name)
        .bind(kind)
        .bind(status)
        .bind(detail)
        .bind(thread_id)
        .bind(&result_json)
        .bind(said)
        .bind(now_ms)
        .bind(if status == "running" {
            None
        } else {
            Some(now_ms)
        })
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("upsert_workflow_step", err));
        }
        Ok(())
    }

    pub async fn list_workflow_steps(&self, run_id: &str) -> Result<Vec<WorkflowStep>, CoreError> {
        let rows = match sqlx::query(
            "SELECT name, kind, status, attempts, detail, thread_id, result_json, said, \
             started_at_ms, ended_at_ms FROM workflow_run_steps WHERE run_id = ? \
             ORDER BY position",
        )
        .bind(run_id)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_workflow_steps", err)),
        };
        rows.iter().map(row_to_workflow_step).collect()
    }

    /// Opens a question and returns whether it was new.
    pub async fn ask_workflow_question(
        &self,
        run_id: &str,
        name: &str,
        request: &Value,
        kind: Option<&str>,
        thread_id: Option<&str>,
    ) -> Result<bool, CoreError> {
        let now_ms = now_epoch_ms();
        let request_json = match encode_json(request, "question") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        match sqlx::query(
            "INSERT OR IGNORE INTO workflow_questions (run_id, name, request_json, kind, \
             thread_id, asked_at_ms) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(run_id)
        .bind(name)
        .bind(&request_json)
        .bind(kind)
        .bind(thread_id)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected() == 1),
            Err(err) => Err(db_err("ask_workflow_question", err)),
        }
    }

    /// Answers a question; `false` when it was already answered.
    pub async fn answer_workflow_question(
        &self,
        run_id: &str,
        name: &str,
        answer: &Value,
    ) -> Result<bool, CoreError> {
        let now_ms = now_epoch_ms();
        let answer_json = match encode_json(answer, "answer") {
            Ok(value) => value,
            Err(err) => return Err(err),
        };
        match sqlx::query(
            "UPDATE workflow_questions SET answer_json = ?, answered_at_ms = ? \
             WHERE run_id = ? AND name = ? AND answer_json IS NULL",
        )
        .bind(&answer_json)
        .bind(now_ms)
        .bind(run_id)
        .bind(name)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected() == 1),
            Err(err) => Err(db_err("answer_workflow_question", err)),
        }
    }

    /// The answer to a question, if one was given.
    pub async fn workflow_question_answer(
        &self,
        run_id: &str,
        name: &str,
    ) -> Result<Option<Value>, CoreError> {
        let raw = match sqlx::query_scalar::<_, Option<String>>(
            "SELECT answer_json FROM workflow_questions WHERE run_id = ? AND name = ?",
        )
        .bind(run_id)
        .bind(name)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(Some(Some(raw))) => raw,
            Ok(_) => return Ok(None),
            Err(err) => return Err(db_err("workflow_question_answer", err)),
        };
        match decode_json(&raw, "answer") {
            Ok(answer) => Ok(Some(answer)),
            Err(err) => Err(err),
        }
    }

    /// Every question still waiting for an answer.
    pub async fn open_workflow_questions(&self) -> Result<Vec<WorkflowQuestion>, CoreError> {
        let rows = match sqlx::query(
            "SELECT run_id, name, request_json, kind, thread_id, asked_at_ms \
             FROM workflow_questions WHERE answer_json IS NULL ORDER BY asked_at_ms",
        )
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("open_workflow_questions", err)),
        };
        rows.iter().map(row_to_workflow_question).collect()
    }

    /// The references a run touched, as stored on its steps.
    pub async fn workflow_run_references(
        &self,
        run_id: &str,
    ) -> Result<Vec<WorkflowRunReference>, CoreError> {
        let steps = match self.list_workflow_steps(run_id).await {
            Ok(steps) => steps,
            Err(err) => return Err(err),
        };
        let mut references = Vec::new();
        for step in steps {
            if let Some(thread_id) = step.thread_id {
                references.push(WorkflowRunReference {
                    kind: "thread".to_string(),
                    key: thread_id.clone(),
                    address: serde_json::json!({ "threadId": thread_id }),
                    title: format!("Thread of step {}", step.name),
                    url: None,
                    state: None,
                    steps: vec![step.name.clone()],
                    origin: "step".to_string(),
                });
            }
        }
        Ok(references)
    }

    /// The revision and problem of the definitions, as the last load recorded them.
    pub async fn workflow_definition_state(
        &self,
    ) -> Result<Option<WorkflowDefinitionState>, CoreError> {
        let revision = match sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM settings WHERE key = 'workflow_definition_revision'",
        )
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(Some(raw)) => match decode_json::<i64>(&raw, "revision") {
                Ok(revision) => revision,
                Err(_) => 0,
            },
            Ok(None) => return Ok(None),
            Err(err) => return Err(db_err("workflow_definition_state", err)),
        };
        let problem = match sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM settings WHERE key = 'workflow_definition_problem'",
        )
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(Some(raw)) => match decode_json::<Option<String>>(&raw, "problem") {
                Ok(problem) => problem,
                Err(_) => None,
            },
            Ok(_) => None,
            Err(err) => return Err(db_err("workflow_definition_state problem", err)),
        };
        Ok(Some(WorkflowDefinitionState { revision, problem }))
    }

    /// The workflows registered from the definitions folder, newest versions only.
    pub async fn workflow_summaries(&self) -> Result<Vec<WorkflowSummary>, CoreError> {
        let raw = match sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM settings WHERE key = 'workflow_summaries'",
        )
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(Some(raw)) => raw,
            Ok(None) => return Ok(Vec::new()),
            Err(err) => return Err(db_err("workflow_summaries", err)),
        };
        match decode_json(&raw, "workflow summaries") {
            Ok(summaries) => Ok(summaries),
            Err(_) => Ok(Vec::new()),
        }
    }
}
