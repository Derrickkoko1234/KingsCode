//! Scheduled tasks, automations, and workflow runs: the daemon's own models for the
//! `scheduledTasks.*`, `automations.*`, and `workflows.*` RPCs.
//!
//! The shapes mirror what the UI's contracts expect (`packages/contracts/src/scheduledTask.ts`,
//! `workflow.ts`), so the adapter can map them one to one.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::bots::{BotResultsTo, BotRunsIn};

// ---------------------------------------------------------------------------------------------
// Shared launch settings
// ---------------------------------------------------------------------------------------------

/// How a scheduled task, automation, or workflow run picks (or reuses) its thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TaskThreadMode {
    /// Every run starts a new thread.
    NewThread,
    /// Runs continue the thread the first run started.
    Continue,
    /// Runs share one thread but each starts a fresh provider session.
    FreshSession,
}

/// Model and agent choice for a run. The UI sends a full `ModelSelection`
/// (`instanceId`, `model`, `options`); the daemon keeps the agent id and model, and sends the
/// string options (the reasoning level) with each turn. `agent_id` alone is accepted too, for
/// the MCP tools.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TaskModelSelection {
    #[serde(default)]
    pub agent_id: String,
    /// The UI's field for the same agent id.
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// The UI's provider option selections: `[{ "id", "value" }]`. String values (the
    /// reasoning level, for one) are sent to the agent with [`Self::config_values`]; booleans
    /// have no agent setting to go to and are kept only so the UI reads back what it saved.
    #[serde(default)]
    pub options: Option<serde_json::Value>,
}

impl TaskModelSelection {
    /// The string-valued option selections, as the agent config values a turn applies.
    pub fn config_values(&self) -> Vec<crate::rpc::AgentConfigValue> {
        let Some(serde_json::Value::Array(selections)) = self.options.as_ref() else {
            return Vec::new();
        };
        selections
            .iter()
            .filter_map(|selection| {
                let id = selection.get("id").and_then(serde_json::Value::as_str);
                let value = selection.get("value").and_then(serde_json::Value::as_str);
                match (id, value) {
                    (Some(id), Some(value)) if !id.trim().is_empty() => {
                        Some(crate::rpc::AgentConfigValue {
                            config_id: id.to_string(),
                            value: value.to_string(),
                        })
                    }
                    _ => None,
                }
            })
            .collect()
    }

    /// The agent id, from either field the UI may send.
    pub fn resolved_agent_id(&self) -> String {
        if !self.agent_id.trim().is_empty() {
            self.agent_id.clone()
        } else {
            match self.instance_id.clone() {
                Some(instance_id) => instance_id,
                None => String::new(),
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Scheduled tasks
// ---------------------------------------------------------------------------------------------

/// How often a scheduled task runs. Mirrors `ScheduledTaskSchedule`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum ScheduledTaskSchedule {
    /// Every `every_ms`, at least one minute.
    Interval {
        #[ts(type = "number")]
        every_ms: i64,
    },
    /// At `time_of_day` (local `HH:MM`) on the given weekdays (0 = Sunday); every day when empty.
    FixedTime {
        time_of_day: String,
        #[serde(default)]
        weekdays: Vec<u8>,
    },
    /// Once, at `run_at` (ISO 8601 with an offset).
    Once { run_at: String },
    /// Each webhook request to the task's URL. Every field is optional, so a webhook schedule
    /// saved as `{"type":"webhook"}` still loads.
    Webhook {
        /// The HMAC-SHA256 check on the raw body (`null` for the URL token only). The secret
        /// itself is never part of the schedule.
        #[serde(default)]
        signature: Option<ScheduledTaskWebhookSignature>,
        /// Accepted for the UI's form; a local daemon receives requests directly, so none is
        /// ever held long enough to expire.
        #[serde(default)]
        #[ts(type = "number | null")]
        max_delivery_age_minutes: Option<i64>,
        /// `{ replayKey?, coalesceKey?, coalesceWindowSeconds? }`.
        #[serde(default)]
        #[ts(type = "unknown")]
        dedupe: Option<serde_json::Value>,
        /// Every filter must match for a request to run the task.
        #[serde(default)]
        #[ts(type = "Array<unknown> | null")]
        filters: Option<serde_json::Value>,
    },
}

/// How a webhook request is signed: `header` carries `prefix` + the HMAC-SHA256 of the raw body
/// in `encoding` (`hex` or `base64`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskWebhookSignature {
    pub header: String,
    pub encoding: String,
    #[serde(default)]
    pub prefix: String,
}

impl ScheduledTaskSchedule {
    /// A webhook schedule with nothing configured.
    pub fn plain_webhook() -> Self {
        Self::Webhook {
            signature: None,
            max_delivery_age_minutes: None,
            dedupe: None,
            filters: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ScheduledTaskRunStatus {
    Never,
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskWebhookEndpoint {
    pub path: String,
    #[serde(default)]
    #[ts(optional)]
    pub url: Option<String>,
    pub has_secret: bool,
}

/// One saved scheduled task, as the UI lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTask {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub schedule: ScheduledTaskSchedule,
    pub project_id: String,
    /// The thread runs continue; null until a run starts one.
    pub thread_id: Option<String>,
    pub thread_mode: TaskThreadMode,
    pub model_selection: TaskModelSelection,
    pub runtime_mode: crate::RuntimeMode,
    pub interaction_mode: crate::InteractionMode,
    /// `user`, `agent` or `system`.
    pub created_by: String,
    /// `web`, `mcp`, `provider`, `server`, ...
    pub creation_source: String,
    /// ISO 8601.
    pub created_at: String,
    /// ISO 8601.
    pub updated_at: String,
    /// ISO 8601; `None` when the task is disabled or has no next run.
    #[serde(default)]
    #[ts(optional)]
    pub next_run_at: Option<String>,
    /// ISO 8601.
    #[serde(default)]
    #[ts(optional)]
    pub last_run_at: Option<String>,
    pub last_run_status: ScheduledTaskRunStatus,
    #[serde(default)]
    #[ts(optional)]
    pub last_run_error: Option<String>,
    #[ts(type = "number")]
    pub run_count: i64,
    #[serde(default)]
    #[ts(optional)]
    pub webhook: Option<ScheduledTaskWebhookEndpoint>,
    /// Why the task cannot run regardless of `enabled`.
    #[serde(default)]
    #[ts(optional)]
    pub blocked_by_policy: Option<String>,
    /// Where new threads run: the UI's workspace strategy (`{"type":"root"}` and so on).
    #[serde(default = "default_workspace_strategy")]
    #[ts(type = "unknown")]
    pub workspace_strategy: serde_json::Value,
}

fn default_workspace_strategy() -> serde_json::Value {
    serde_json::json!({ "type": "root" })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ScheduledTaskListInput {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskListResult {
    pub tasks: Vec<ScheduledTask>,
    /// The server's IANA zone for fixed-time schedules.
    #[ts(optional)]
    pub time_zone: Option<String>,
}

/// The schedule a save may set. A fixed-time or one-time schedule may also be saved as an
/// interval through the generic form. Webhook schedules carry the UI's optional fields, which
/// this daemon accepts and ignores (its webhook support is the URL token only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum ScheduledTaskUpsertSchedule {
    Interval {
        #[ts(type = "number")]
        every_ms: i64,
    },
    FixedTime {
        time_of_day: String,
        #[serde(default)]
        weekdays: Vec<u8>,
    },
    Once {
        run_at: String,
    },
    Webhook {
        #[serde(default)]
        signature: Option<serde_json::Value>,
        #[serde(default)]
        max_delivery_age_minutes: Option<serde_json::Value>,
        #[serde(default)]
        dedupe: Option<serde_json::Value>,
        #[serde(default)]
        filters: Option<serde_json::Value>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskUpsertInput {
    #[serde(default)]
    pub id: Option<String>,
    /// Reject the save if the task no longer exists.
    #[serde(default)]
    pub require_existing: Option<bool>,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub schedule: ScheduledTaskUpsertSchedule,
    pub project_id: String,
    /// Omitted or null: keep the stored thread.
    #[serde(default)]
    #[ts(optional)]
    pub thread_id: Option<String>,
    /// True with no `thread_id`: the user cleared the thread.
    #[serde(default)]
    pub unbind_thread: Option<bool>,
    /// Omitted: keep the stored mode, or derive it from `thread_id`.
    #[serde(default)]
    pub thread_mode: Option<TaskThreadMode>,
    /// Which worktree or checkout a new thread runs in. The daemon launches new threads in
    /// the project folder for `root` and in a managed worktree for `worktree`.
    #[serde(default)]
    pub workspace_strategy: Option<serde_json::Value>,
    pub model_selection: TaskModelSelection,
    pub runtime_mode: crate::RuntimeMode,
    pub interaction_mode: crate::InteractionMode,
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub creation_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskSetEnabledInput {
    pub id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskDeleteInput {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskRunNowInput {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskMutationResult {
    pub task: ScheduledTask,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskDeleteResult {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskRunNowResult {
    pub task: ScheduledTask,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskRotateWebhookTokenInput {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskWebhookDeliverySummary {
    pub id: String,
    pub task_id: String,
    pub received_at: String,
    pub method: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[ts(type = "number")]
    pub body_bytes: i64,
    pub outcome: String,
    pub signature_verified: bool,
    pub missing_fields: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskListWebhookDeliveriesInput {
    pub id: String,
    #[serde(default)]
    pub accept_any_outcome: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskListWebhookDeliveriesResult {
    pub deliveries: Vec<ScheduledTaskWebhookDeliverySummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskGetWebhookDeliveryInput {
    pub id: String,
    pub delivery_id: String,
    #[serde(default)]
    pub accept_any_outcome: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskWebhookDelivery {
    #[serde(flatten)]
    pub summary: ScheduledTaskWebhookDeliverySummary,
    pub query: String,
    pub headers: std::collections::BTreeMap<String, String>,
    pub body: String,
    pub body_truncated: bool,
    #[serde(default)]
    pub rendered_prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ScheduledTaskGetWebhookDeliveryResult {
    pub delivery: ScheduledTaskWebhookDelivery,
}

// ---------------------------------------------------------------------------------------------
// Automations (rules engine)
// ---------------------------------------------------------------------------------------------

/// What starts an automation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum AutomationTrigger {
    /// Only `runNow`.
    Manual,
    /// A thread changed status; `status` filters it (`settled` when omitted).
    ThreadStatus {
        #[serde(default)]
        status: Option<String>,
    },
    /// A turn ended; `outcome` is `completed`, `failed`, `interrupted`, or omitted for any.
    TurnEnded {
        #[serde(default)]
        outcome: Option<String>,
    },
    /// A scheduled task's run finished (`task_id` limits it to one task).
    ScheduledTaskRan {
        #[serde(default)]
        task_id: Option<String>,
    },
    /// A pull request linked to a thread changed state; `state` filters it (`merged` when omitted).
    PullRequestState {
        #[serde(default)]
        state: Option<String>,
    },
}

/// One condition an event must meet. Every condition must match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum AutomationCondition {
    ProjectIs {
        project_id: String,
    },
    ThreadTitleContains {
        text: String,
    },
    /// The thread's agent id is `agent_id`.
    AgentIs {
        agent_id: String,
    },
    /// The event's detail text (an error, a state) contains `text`.
    DetailContains {
        text: String,
    },
}

/// What an automation does when it fires.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum AutomationAction {
    /// Send a prompt to the event's thread.
    SendPrompt { prompt: String },
    /// Launch a new thread in `project_id` (or the event's project) with `prompt`.
    LaunchThread {
        prompt: String,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        worktree: Option<bool>,
    },
    /// Create a scheduled task in `project_id` (or the event's project).
    CreateScheduledTask {
        title: String,
        prompt: String,
        #[serde(default)]
        project_id: Option<String>,
        schedule: ScheduledTaskUpsertSchedule,
    },
    /// Post a notification event to the UI.
    Notify { message: String },
    /// Wake a bot: run `prompt` in one of its chats with the event attached as fenced context.
    RunBot {
        bot_id: String,
        prompt: String,
        #[serde(default)]
        runs_in: BotRunsIn,
        #[serde(default)]
        results_to: BotResultsTo,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Automation {
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub trigger: AutomationTrigger,
    pub conditions: Vec<AutomationCondition>,
    pub actions: Vec<AutomationAction>,
    #[serde(default)]
    #[ts(optional = nullable, type = "number | null")]
    pub max_iterations: Option<i64>,
    #[ts(type = "number")]
    pub consecutive_failures: i64,
    #[serde(default)]
    #[ts(optional)]
    pub disabled_reason: Option<String>,
    #[ts(type = "number")]
    pub run_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AutomationRunStatus {
    Pending,
    Running,
    Succeeded,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub status: AutomationRunStatus,
    /// The event that started it, as JSON text for display.
    pub trigger_event: String,
    #[serde(default)]
    pub detail: Option<String>,
    pub started_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationListInput {
    #[serde(default)]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationListResult {
    pub automations: Vec<Automation>,
    pub runs: Vec<AutomationRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationUpsertInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub trigger: AutomationTrigger,
    #[serde(default)]
    pub conditions: Vec<AutomationCondition>,
    pub actions: Vec<AutomationAction>,
    #[serde(default)]
    #[ts(type = "number")]
    pub max_iterations: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationMutationResult {
    pub automation: Automation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationSetEnabledInput {
    pub id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationDeleteInput {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationDeleteResult {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationRunNowInput {
    pub id: String,
    /// The thread the run acts on; omitted runs actions that need an event thread as skipped.
    #[serde(default)]
    #[ts(optional)]
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationRunNowResult {
    pub run: AutomationRun,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationListRunsInput {
    pub automation_id: String,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutomationListRunsResult {
    pub runs: Vec<AutomationRun>,
}

// ---------------------------------------------------------------------------------------------
// Workflows
// ---------------------------------------------------------------------------------------------

/// A workflow definition as loaded from a file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDefinition {
    pub name: String,
    #[ts(type = "number")]
    pub version: i64,
    #[serde(default)]
    pub description: Option<String>,
    pub steps: Vec<WorkflowStepDefinition>,
}

/// One step of a workflow file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowStepDefinition {
    pub name: String,
    /// `agent`, `ask`, `sleep`, `shell`, `prompt`, or `set`.
    pub kind: String,
    /// The agent prompt (agent), question (ask), duration in seconds (sleep), command (shell),
    /// template (prompt), or value template (set).
    #[serde(default)]
    pub value: Option<String>,
    /// Choices for an `ask`.
    #[serde(default)]
    pub choices: Vec<String>,
    /// Project for an agent step; defaults to the run's project.
    #[serde(default)]
    pub project_id: Option<String>,
    /// Keep the thread of the step named here instead of starting one (agent).
    #[serde(default)]
    pub thread_from: Option<String>,
}

/// Something wrong with the definitions: in `file` when it is one file's, at `line` when it names one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDefinitionProblem {
    pub message: String,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDefinitionFile {
    pub name: String,
    pub source: String,
    /// The workflows its last good version defines, each as `name@version`.
    pub workflows: Vec<String>,
    pub problems: Vec<WorkflowDefinitionProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDefinitionFiles {
    pub directory: String,
    pub single: bool,
    pub files: Vec<WorkflowDefinitionFile>,
    pub problems: Vec<WorkflowDefinitionProblem>,
    #[ts(type = "number")]
    pub revision: i64,
    #[serde(default)]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowDefinitionGetInput {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDefinitionSaveInput {
    pub name: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDefinitionDeleteInput {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDefinitionChangeResult {
    pub changed: bool,
    pub problems: Vec<WorkflowDefinitionProblem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowRunStatus {
    Running,
    Waiting,
    Paused,
    Completed,
    Stopped,
    Skipped,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunSubject {
    pub kind: String,
    pub key: String,
    #[ts(type = "unknown")]
    pub address: serde_json::Value,
    pub title: String,
    #[serde(default)]
    #[ts(optional)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRun {
    pub run_id: String,
    pub workflow: String,
    #[ts(type = "number")]
    pub version: i64,
    pub title: String,
    pub status: WorkflowRunStatus,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    #[ts(type = "unknown")]
    #[ts(optional)]
    pub result: Option<serde_json::Value>,
    #[ts(type = "number")]
    pub pauses: i64,
    pub retired: bool,
    #[serde(default)]
    #[ts(optional)]
    pub resumes_at: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub parent_run_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub parent_step: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub subject: Option<WorkflowRunSubject>,
    pub started_at: String,
    pub updated_at: String,
    #[serde(default)]
    #[ts(optional)]
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowStep {
    pub name: String,
    /// `step`, `wait`, `agent`, `ask`, `sleep` or `queue`.
    pub kind: String,
    /// `running`, `completed` or `failed`.
    pub status: String,
    #[ts(type = "number")]
    pub attempts: i64,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub environment_id: Option<String>,
    #[serde(default)]
    #[ts(type = "unknown")]
    #[ts(optional)]
    pub result: Option<serde_json::Value>,
    #[serde(default)]
    pub said: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub ahead: Option<i64>,
    pub started_at: String,
    #[serde(default)]
    #[ts(optional)]
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowQuestion {
    pub run_id: String,
    pub name: String,
    #[ts(type = "unknown")]
    pub request: serde_json::Value,
    #[serde(default)]
    pub kind: Option<String>,
    pub asked_at: String,
    #[serde(default)]
    pub thread: Option<WorkflowQuestionThread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowQuestionThread {
    pub thread_id: String,
    #[serde(default)]
    pub environment_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowSummary {
    pub name: String,
    #[ts(type = "number")]
    pub version: i64,
    pub triggers: Vec<String>,
    #[serde(default)]
    #[ts(optional)]
    pub asks: Option<Vec<WorkflowSummaryAsk>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowSummaryAsk {
    pub kind: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunsSnapshot {
    pub workflows: Vec<WorkflowSummary>,
    pub runs: Vec<WorkflowRun>,
    pub questions: Vec<WorkflowQuestion>,
    #[serde(default)]
    #[ts(optional)]
    pub definition: Option<WorkflowDefinitionState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDefinitionState {
    #[ts(type = "number")]
    pub revision: i64,
    #[serde(default)]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowCounts {
    #[ts(type = "number")]
    pub needs_you: i64,
    #[ts(type = "number")]
    pub active: i64,
    #[ts(type = "number")]
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunGetInput {
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunDetail {
    pub run: WorkflowRun,
    pub steps: Vec<WorkflowStep>,
    pub references: Vec<WorkflowRunReference>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunReference {
    pub kind: String,
    pub key: String,
    #[ts(type = "unknown")]
    pub address: serde_json::Value,
    pub title: String,
    #[serde(default)]
    #[ts(optional)]
    pub url: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    pub steps: Vec<String>,
    pub origin: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunsAboutInput {
    pub subject: String,
    #[serde(default)]
    pub issue: Option<serde_json::Value>,
    #[serde(default)]
    pub pull_request: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunsAbout {
    pub runs: Vec<WorkflowRun>,
    pub questions: Vec<WorkflowQuestion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowAnswerInput {
    pub run_id: String,
    pub name: String,
    pub choice: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunResumeInput {
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunCancelInput {
    pub run_id: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunsSubscribeInput {
    /// Send what changed after the first list instead of the whole list every time.
    #[serde(default)]
    pub changes: Option<bool>,
}

#[cfg(test)]
mod task_model_selection_tests {
    use super::TaskModelSelection;

    fn with_options(options: Option<serde_json::Value>) -> TaskModelSelection {
        TaskModelSelection {
            agent_id: "claude".to_string(),
            instance_id: None,
            model: None,
            options,
        }
    }

    #[test]
    fn string_options_become_config_values() {
        let selection = with_options(Some(serde_json::json!([
            { "id": "effort", "value": "high" },
            { "id": "fastMode", "value": true },
            { "id": "", "value": "ignored" },
            { "value": "no id" },
        ])));
        let values = selection.config_values();
        assert_eq!(values.len(), 1);
        assert_eq!(
            values
                .first()
                .map(|value| (value.config_id.as_str(), value.value.as_str())),
            Some(("effort", "high"))
        );
    }

    #[test]
    fn missing_or_odd_options_give_no_config_values() {
        assert!(with_options(None).config_values().is_empty());
        assert!(
            with_options(Some(serde_json::json!({ "effort": "high" })))
                .config_values()
                .is_empty()
        );
    }
}
