//! Core domain structs and enums matching the SQLite persistence schema
//! and environment-health models.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::rpc::AgentConfigValue;

/// How a thread checks out or edits its project repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    Local,
    Worktree,
}

/// Approval policy governing which tool permission requests are auto-approved on a thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeMode {
    #[default]
    ApprovalRequired,
    AutoAcceptEdits,
    Auto,
    FullAccess,
}

/// Interaction mode governing whether a thread runs in normal execution or plan-only mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum InteractionMode {
    #[default]
    Default,
    Plan,
}

/// Backing agent adapter implementation. Defaults to `Acp` so agent configs saved before
/// native Claude Code support deserialize unchanged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[default]
    Acp,
    ClaudeCode,
    /// SubQ's OpenAI-compatible API, called by the daemon itself: no CLI or ACP adapter runs.
    Subq,
}

/// Lifecycle state of an orchestration thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    Idle,
    SetupRunning,
    SetupFailed,
    Running,
    WaitingApproval,
    WorktreeMissing,
    Error,
}

/// Lifecycle state of a single prompt turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    Running,
    Completed,
    Interrupted,
    Failed,
    Superseded,
}

/// Lifecycle state of an interactive permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    Cancelled,
    Expired,
}

/// User decision submitted for a pending tool permission approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AllowOnce,
    AllowProject,
    Deny,
}

/// Lifecycle state of an interactive user-input (form elicitation) request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum UserInputStatus {
    Pending,
    Answered,
    Declined,
    Cancelled,
    Expired,
}

/// User action submitted for a pending user-input prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum UserInputAction {
    Accept,
    Decline,
}

/// Kind of interactive blocker a thread in `WaitingApproval` status is paused on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PendingRequestKind {
    Permission,
    UserInput,
}

/// Registered workspace project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub default_branch: String,
    pub setup_script: Option<String>,
    #[serde(default)]
    pub trust_claude_settings: bool,
    #[ts(type = "number")]
    pub created_at_ms: i64,
    #[ts(type = "number")]
    pub updated_at_ms: i64,
    /// Chosen favicon file, relative to `root_path`; detected automatically when absent.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub favicon_path: Option<String>,
    /// Icon override (`{kind: "lucide" | "emoji" | "monogram", ...}`), as the UI sent it.
    #[serde(default)]
    #[ts(optional, type = "unknown")]
    pub project_icon: Option<serde_json::Value>,
    /// Folders the project works in besides `root_path`.
    #[serde(default)]
    pub tracked_folders: Vec<ProjectTrackedFolder>,
    /// Project-scoped environment variables injected into terminals, setup scripts, and agents.
    #[serde(default)]
    pub env_vars: BTreeMap<String, String>,
}

/// A folder a project works in besides its home folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTrackedFolder {
    /// Absolute path.
    pub path: String,
    pub name: String,
}

/// Conversation thread scoped to a project and agent provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub provider: ProviderKind,
    pub provider_agent_id: String,
    pub model: Option<String>,
    /// ACP session options (for example reasoning effort) the latest turn that named any asked
    /// for; cleared when the model or agent changes without new ones. `None` until then.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub config_values: Option<Vec<AgentConfigValue>>,
    pub provider_session_id: Option<String>,
    pub workspace_mode: WorkspaceMode,
    #[serde(default)]
    pub runtime_mode: RuntimeMode,
    #[serde(default)]
    pub interaction_mode: InteractionMode,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub worktree_path: Option<String>,
    pub status: ThreadStatus,
    pub archived: bool,
    #[ts(type = "number")]
    pub last_seq: i64,
    #[ts(type = "number")]
    pub created_at_ms: i64,
    #[ts(type = "number")]
    pub updated_at_ms: i64,
    /// The newest turn (highest `turn_index`); every `latest_turn_*` field is `None` until
    /// the thread's first turn.
    pub latest_turn_id: Option<String>,
    pub latest_turn_status: Option<TurnStatus>,
    #[ts(type = "number | null")]
    pub latest_turn_started_at_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub latest_turn_finished_at_ms: Option<i64>,
    /// Derived kind of the active pending request when the thread is waiting on the user.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub pending_request_kind: Option<PendingRequestKind>,
    /// The thread this one was forked from, if any. Kept after the source is deleted.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub forked_from_thread_id: Option<String>,
    /// The last turn of the source thread the fork copied; `None` for a fork of an empty thread.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub forked_from_turn_id: Option<String>,
    /// A side chat: a fork opened beside its source, shown in the source's view rather than in
    /// thread lists.
    #[serde(default)]
    pub side_chat: bool,
    /// The bot this thread is a chat of; bot chats are shown on the bot's page, not in project lists.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub bot_id: Option<String>,
    /// How the user filed the thread in the sidebar; all `None` until they pin, settle or
    /// snooze it.
    /// Boxed to keep `Thread` (and every event that carries one) small.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub organization: Option<Box<ThreadOrganization>>,
    /// Pull requests and issues linked to the thread; `None` until one is linked.
    /// Boxed for the same reason as `organization`.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub links: Option<Box<ThreadLinks>>,
    /// Set while the thread's latest turn is stopped by an agent usage limit; cleared when a
    /// new turn starts. Boxed for the same reason as `organization`.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub usage_limit: Option<Box<ThreadUsageLimit>>,
    /// Set when this thread is an app-owned subagent child delegated from another thread.
    /// Boxed to keep `Thread` (and every event that carries one) small.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub subagent: Option<Box<ThreadSubagentMeta>>,
}

/// Persisted delegation metadata on an app-owned subagent child thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSubagentMeta {
    /// The parent thread that delegated this subagent. Kept after the parent is deleted.
    pub parent_thread_id: String,
    /// Stable task identifier (`NodeId`) for the delegated subagent record on the parent.
    pub task_id: String,
    /// Parent turn identifier (`RunId`) during which the subagent was delegated, if known.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub parent_turn_id: Option<String>,
    /// Task prompt handed to the subagent.
    pub prompt: String,
    /// Optional role label (e.g. "research", "implementation").
    #[serde(default)]
    #[ts(optional = nullable)]
    pub role: Option<String>,
    /// Latest assistant summary captured when the child's turn settled.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub result_summary: Option<String>,
}

/// Why an agent turn failed, when the agent said so (`DurableEvent::TurnFailed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TurnFailureClass {
    /// The user's usage or rate limit ran out; the agent works again after it resets.
    UsageLimit,
}

/// Lifecycle state of an in-turn provider retry (`DurableEvent::ProviderRetryUpdated`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ProviderRetryStatus {
    /// Waiting to retry or re-attempting the provider request.
    Running,
    /// A retry succeeded and the provider resumed producing output.
    Completed,
    /// Retries were exhausted or ended in a non-retryable failure.
    Failed,
    /// The user or daemon interrupted the turn while retrying.
    Interrupted,
}

/// A turn stopped by an agent usage limit, and what the user chose to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUsageLimit {
    /// The failed turn the limit stopped.
    pub turn_id: String,
    /// When the limit resets, if the agent (or its usage data) said.
    #[ts(type = "number | null")]
    pub reset_at_ms: Option<i64>,
    /// The user's choice to resume when the limit resets; `None` leaves it to the
    /// `autoResumeLimitedThreads` setting.
    pub auto_resume: Option<bool>,
    /// The user snoozed the thread until the reset.
    pub snooze: bool,
    /// Automatic resumes in a row that ended in a limit again; stops auto-resume at a cap.
    pub resume_attempts: u32,
}

/// Pull requests and issues linked to a thread. Each entry is stored as the client sent it
/// (`ThreadPullRequestLink` / `ThreadIssueLink` in the UI's contracts); the daemon does not read
/// them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLinks {
    #[serde(default)]
    #[ts(type = "Array<unknown>")]
    pub pull_requests: Vec<serde_json::Value>,
    #[serde(default)]
    #[ts(type = "Array<unknown>")]
    pub issues: Vec<serde_json::Value>,
}

/// Sidebar filing of a thread. Timestamps are epoch milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadOrganization {
    #[ts(type = "number | null")]
    pub pinned_at_ms: Option<i64>,
    pub pin_order_key: Option<String>,
    pub active_order_key: Option<String>,
    /// `settled` or `active` when the user chose; `None` lets the thread settle on its own.
    pub settled_override: Option<String>,
    #[ts(type = "number | null")]
    pub settled_at_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub unsettled_at_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub snoozed_until_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub snoozed_at_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub auto_settle_disabled_at_ms: Option<i64>,
}

/// Individual prompt turn executed within a thread.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub id: String,
    pub thread_id: String,
    #[ts(type = "number")]
    pub turn_index: i64,
    pub status: TurnStatus,
    pub head_sha: Option<String>,
    pub pre_turn_commit_sha: Option<String>,
    pub pre_turn_index_sha: Option<String>,
    pub pre_turn_ref: Option<String>,
    pub post_turn_commit_sha: Option<String>,
    pub post_turn_ref: Option<String>,
    #[ts(type = "number | null")]
    pub input_tokens: Option<i64>,
    #[ts(type = "number | null")]
    pub output_tokens: Option<i64>,
    #[ts(type = "number | null")]
    pub context_used_tokens: Option<i64>,
    #[ts(type = "number | null")]
    pub context_window_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    #[ts(type = "number")]
    pub started_at_ms: i64,
    #[ts(type = "number | null")]
    pub finished_at_ms: Option<i64>,
    /// Checkpoint capture state (for example `captured`, `skipped`, `failed`); `None` for turns
    /// recorded before checkpoints existed.
    #[serde(default)]
    pub checkpoint_status: Option<String>,
    #[serde(default)]
    pub checkpoint_warning: Option<String>,
    /// Files the turn changed between its pre- and post-turn checkpoints.
    #[serde(default)]
    pub checkpoint_files: Vec<CheckpointFileSummary>,
}

/// One file changed by a turn, as recorded by its post-turn checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFileSummary {
    pub path: String,
    /// Change kind such as `added`, `modified`, `deleted` or `renamed`.
    pub kind: String,
    #[ts(type = "number")]
    pub additions: i64,
    #[ts(type = "number")]
    pub deletions: i64,
}

/// Persisted interactive tool approval request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub id: String,
    pub thread_id: String,
    pub turn_id: Option<String>,
    pub tool_name: String,
    pub summary: String,
    pub payload: serde_json::Value,
    pub status: ApprovalStatus,
    #[ts(type = "number")]
    pub created_at_ms: i64,
    #[ts(type = "number | null")]
    pub resolved_at_ms: Option<i64>,
    /// The rule "Always allow in project" stores for this request; `None` when no rule may
    /// safely cover it (compound shell commands, paths outside the workspace or in `.git`).
    pub rule_candidate: Option<ApprovalRuleCandidate>,
}

/// Persisted interactive user-input (form elicitation) request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PendingUserInput {
    pub id: String,
    pub thread_id: String,
    pub turn_id: Option<String>,
    pub message: String,
    pub requested_schema: serde_json::Value,
    pub status: UserInputStatus,
    pub content: Option<serde_json::Value>,
    #[ts(type = "number")]
    pub created_at_ms: i64,
    #[ts(type = "number | null")]
    pub resolved_at_ms: Option<i64>,
}

/// An exact approval rule key: the normalized ACP tool kind plus a safe argv prefix
/// (`execute`) or an escaped workspace-relative path glob (`read`, `edit`, `delete`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRuleCandidate {
    pub tool_kind: String,
    pub pattern: String,
}

/// Whether a saved approval rule allows or denies matching tool calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalRuleDecision {
    Allow,
    Deny,
}

/// A saved approval rule, scoped to one project or global when `project_id` is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRuleRecord {
    pub id: String,
    pub project_id: Option<String>,
    pub provider_agent_id: String,
    pub tool_kind: String,
    pub pattern: String,
    pub decision: ApprovalRuleDecision,
    #[ts(type = "number")]
    pub created_at_ms: i64,
}

/// Reference to a user attachment sent with a prompt turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRef {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub path: Option<String>,
}

/// An image a tool call returned (a screenshot, an image file the agent read, an MCP image
/// result). The bytes live in a thread blob; events carry only this reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutputImageRef {
    pub blob_id: String,
    /// One of `image/png`, `image/jpeg`, `image/gif`, `image/webp`.
    pub mime_type: String,
    #[ts(type = "number")]
    pub byte_size: u64,
}

/// How a thread's used context splits up, as the context window popup shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextBreakdown {
    /// The system prompt, tool definitions, MCP tools, memory files, skills and agents.
    #[ts(type = "number")]
    pub instructions: u64,
    /// The conversation: messages and tool results.
    #[ts(type = "number")]
    pub conversation: u64,
    /// Room the agent holds back for compaction: part of the window, but never filled.
    #[ts(type = "number")]
    pub reserved: u64,
    /// Whether the split is estimated, for agents that do not report one.
    pub estimated: bool,
}

impl ContextBreakdown {
    /// Splits `used` context tokens: `instructions` of them (capped at `used`) are the system
    /// prompt and tools, the rest is the conversation.
    pub fn split(used: u64, instructions: u64, reserved: u64, estimated: bool) -> Self {
        let instructions = instructions.min(used);
        Self {
            instructions,
            conversation: used - instructions,
            reserved,
            estimated,
        }
    }
}

/// A follow-up message waiting to start its own turn once the thread's active turn ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    pub id: String,
    pub thread_id: String,
    /// Sort key only; lower runs first. Not contiguous.
    #[ts(type = "number")]
    pub position: i64,
    pub text: String,
    pub attachments: Vec<AttachmentRef>,
    /// The client's id for the user message, kept for the turn this message starts.
    pub message_id: Option<String>,
    pub model: Option<String>,
    pub config_values: Vec<AgentConfigValue>,
    /// Prompt sent to the agent when it differs from the displayed `text` (for example with
    /// inline diff comments expanded).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub provider_text: Option<String>,
    /// Structured client context attached to the message (for example inline diff comments).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub context_json: Option<serde_json::Value>,
    /// The agent this message is for when it differs from the thread's: starting it hands the
    /// thread to that agent.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub provider_agent_id: Option<String>,
    #[ts(type = "number")]
    pub created_at_ms: i64,
}

/// Agent plan step status emitted by ACP `plan` updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    pub content: String,
    pub priority: Option<String>,
    pub status: String,
}

/// Partially accumulated ephemeral message/thinking buffer for an active turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InFlightMessage {
    pub turn_id: String,
    pub message_id: String,
    pub kind: String,
    #[ts(type = "number")]
    pub content_index: u32,
    pub text: String,
}

/// Work an agent left running in the background (a shell command, monitor or subagent), as the
/// agent reports it. Live only: never persisted, and gone when the agent process ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentBackgroundTask {
    pub task_id: String,
    /// The agent's own task type, e.g. Claude Code's `local_bash` or `local_agent`.
    pub task_type: String,
    pub description: String,
    /// The command the task runs, when the reporting agent named one; shown in the bar's details.
    #[serde(default)]
    #[ts(optional)]
    pub command: Option<String>,
    /// The background subagent task that started this one, if any.
    #[serde(default)]
    #[ts(optional)]
    pub parent_task_id: Option<String>,
    /// The tool call that started the task, once the agent has named it.
    #[serde(default)]
    #[ts(optional)]
    pub call_id: Option<String>,
}

/// In-flight streaming state returned on `thread.subscribe` for mid-turn reconnects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
pub struct InFlightSnapshot {
    pub messages: Vec<InFlightMessage>,
    pub pending_approvals: Vec<PendingApproval>,
    #[serde(default)]
    #[ts(optional)]
    pub pending_user_inputs: Option<Vec<PendingUserInput>>,
    /// The agent's running background tasks; absent when there are none.
    #[serde(default)]
    #[ts(optional)]
    pub background_tasks: Option<Vec<AgentBackgroundTask>>,
}

/// Daemon metadata returned by `system.info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub environment_id: String,
    pub app_name: String,
    pub version: String,
    pub os: String,
    pub arch: String,
    pub protocol_version: u32,
    pub data_dir: String,
    /// Folder that "New project" creates projects in (`~/KingsCode Projects`).
    #[serde(default)]
    #[ts(optional)]
    pub new_projects_root: Option<String>,
}

/// Discovery status of an individual CLI binary probed by `crates/env`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolProbeStatus {
    pub name: String,
    pub command: String,
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub meets_minimum: bool,
    pub error: Option<String>,
}

/// One extra environment variable set on a configured agent's processes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AcpAgentEnvVar {
    pub name: String,
    pub value: String,
}

/// Configured agent definition and availability probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AcpAgentConfig {
    pub id: String,
    pub display_name: String,
    pub command: String,
    pub args: Vec<String>,
    pub default_model: Option<String>,
    pub enabled: bool,
    /// Adapter that runs this agent; missing in settings saved before native Claude Code.
    #[serde(default)]
    pub provider: ProviderKind,
    /// Extra environment variables for this agent's processes; they override the resolved
    /// login-shell environment.
    #[serde(default)]
    pub env: Vec<AcpAgentEnvVar>,
}

/// Read-only summary of one Claude Code settings file: its permission rules and hook event
/// names. Never carries `env` values or other secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSettingsSource {
    /// `user`, `user_local`, `project` or `project_local`.
    pub scope: String,
    pub path: String,
    pub exists: bool,
    pub allow_rules: Vec<String>,
    pub deny_rules: Vec<String>,
    pub ask_rules: Vec<String>,
    pub hook_events: Vec<String>,
}

/// `ANTHROPIC_BASE_URL` sending Claude Code to a server other than Anthropic's API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AnthropicBaseUrlOverride {
    /// Host of the URL, with its port when one is given; never the path, query or credentials.
    /// `None` when the value is not a valid http(s) URL.
    pub host: Option<String>,
    /// Where the value comes from: `environment` (the login environment), or `user` /
    /// `user_local` for the `env` block of `~/.claude/settings.json` /
    /// `~/.claude/settings.local.json`, which Claude Code applies over the environment.
    pub source: String,
}

/// Combined login-shell resolution and tool availability snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EnvHealth {
    pub login_shell: String,
    pub from_cache: bool,
    #[ts(type = "number | null")]
    pub refreshed_at_ms: Option<i64>,
    pub git: ToolProbeStatus,
    pub claude: ToolProbeStatus,
    pub gh: ToolProbeStatus,
    pub node: ToolProbeStatus,
    pub acp_agents: Vec<ToolProbeStatus>,
    pub configured_agents: Vec<AcpAgentConfig>,
    pub anthropic_api_key_set: bool,
    #[serde(default)]
    pub anthropic_base_url: Option<AnthropicBaseUrlOverride>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub claude_settings_sources: Vec<ClaudeSettingsSource>,
}

/// User-configurable daemon application settings persisted in SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub default_agent_id: String,
    pub worktrees_dir: Option<String>,
    pub acp_agents: Vec<AcpAgentConfig>,
    #[serde(default)]
    pub outbound_notifications: OutboundNotificationSettings,
}

/// Destinations and event types enabled for daemon outbound notifications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OutboundNotificationSettings {
    pub gateway_url: String,
    pub webhook_url: String,
    pub approval_requested: bool,
    pub user_input_requested: bool,
    pub secret_requested: bool,
    pub turn_completed: bool,
    pub turn_failed: bool,
    pub bot_notification: bool,
}

impl Default for OutboundNotificationSettings {
    fn default() -> Self {
        Self {
            gateway_url: String::new(),
            webhook_url: String::new(),
            approval_requested: true,
            user_input_requested: true,
            secret_requested: true,
            turn_completed: true,
            turn_failed: true,
            bot_notification: true,
        }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            default_agent_id: "opencode".to_string(),
            worktrees_dir: None,
            acp_agents: vec![
                AcpAgentConfig {
                    id: "opencode".to_string(),
                    display_name: "OpenCode (ACP)".to_string(),
                    command: "opencode".to_string(),
                    args: vec!["acp".to_string()],
                    default_model: Some("opencode-acp".to_string()),
                    enabled: true,
                    provider: ProviderKind::Acp,
                    env: Vec::new(),
                },
                AcpAgentConfig {
                    id: "claude-code".to_string(),
                    display_name: "Claude Code".to_string(),
                    command: "claude".to_string(),
                    args: Vec::new(),
                    default_model: Some("default".to_string()),
                    enabled: true,
                    provider: ProviderKind::ClaudeCode,
                    env: Vec::new(),
                },
                AcpAgentConfig {
                    id: "codex-acp".to_string(),
                    display_name: "Codex".to_string(),
                    command: "codex".to_string(),
                    args: Vec::new(),
                    default_model: None,
                    enabled: true,
                    provider: ProviderKind::Acp,
                    env: Vec::new(),
                },
                AcpAgentConfig {
                    id: "antigravity-acp".to_string(),
                    display_name: "Antigravity (ACP)".to_string(),
                    command: "agy".to_string(),
                    args: vec!["acp".to_string()],
                    default_model: None,
                    enabled: true,
                    provider: ProviderKind::Acp,
                    env: Vec::new(),
                },
            ],
            outbound_notifications: OutboundNotificationSettings::default(),
        }
    }
}

impl AppSettings {
    /// Appends each built-in agent whose id is missing, so settings saved before an agent was
    /// added still list it. Saved agents, including disabled or edited built-ins, keep their
    /// edits, except that a built-in always keeps its built-in `provider`: settings saved before
    /// the field existed (or by a client that drops it) would otherwise turn `claude-code` into
    /// an ACP agent.
    pub fn add_missing_default_agents(&mut self) {
        for default_agent in Self::default().acp_agents {
            match self
                .acp_agents
                .iter_mut()
                .find(|agent| agent.id == default_agent.id)
            {
                Some(saved) => saved.provider = default_agent.provider,
                None => self.acp_agents.push(default_agent),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AcpAgentConfig, AppSettings};

    #[test]
    fn agents_saved_without_env_still_deserialize() {
        let saved = r#"{"id":"opencode","displayName":"OpenCode","command":"opencode",
            "args":["acp"],"defaultModel":null,"enabled":true,"provider":"acp"}"#;
        match serde_json::from_str::<AcpAgentConfig>(saved) {
            Ok(agent) => assert!(agent.env.is_empty()),
            Err(err) => panic!("old agent settings failed to load: {err}"),
        }
    }

    #[test]
    fn settings_saved_before_outbound_notifications_still_deserialize() {
        let saved = r#"{"defaultAgentId":"opencode","worktreesDir":null,"acpAgents":[]}"#;
        let settings = match serde_json::from_str::<AppSettings>(saved) {
            Ok(settings) => settings,
            Err(err) => panic!("old app settings failed to load: {err}"),
        };
        assert!(settings.outbound_notifications.gateway_url.is_empty());
        assert!(settings.outbound_notifications.webhook_url.is_empty());
        assert!(settings.outbound_notifications.approval_requested);
        assert!(settings.outbound_notifications.bot_notification);
    }
}
