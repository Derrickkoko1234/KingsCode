//! Typed RPC request parameter and response result schemas for Phase 1 methods.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::domain::{
    AppSettings, ApprovalDecision, AttachmentRef, InFlightSnapshot, PendingApproval, Project,
    ProviderKind, Thread, Turn, WorkspaceMode,
};
use crate::events::ThreadEventRecord;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemSettingsGetResult {
    pub settings: AppSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemSettingsSetParams {
    pub settings: AppSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemSettingsSetResult {
    pub settings: AppSettings,
}

/// UI-owned server settings (everything except the daemon-owned provider list), stored as an
/// opaque JSON object. `settings` is `null` until the UI saves for the first time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemUiSettingsGetResult {
    #[ts(type = "unknown")]
    pub settings: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemUiSettingsSetParams {
    #[ts(type = "unknown")]
    pub settings: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemUiSettingsSetResult {
    #[ts(type = "unknown")]
    pub settings: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListResult {
    pub projects: Vec<Project>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAddParams {
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    pub root_path: String,
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub setup_script: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAddResult {
    pub project: Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateParams {
    pub project_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub setup_script: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateResult {
    pub project: Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRemoveParams {
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRemoveResult {
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListParams {
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub include_archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListResult {
    pub threads: Vec<Thread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCreateParams {
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    pub project_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub provider: Option<ProviderKind>,
    #[serde(default)]
    #[ts(optional)]
    pub provider_agent_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub workspace_mode: Option<WorkspaceMode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCreateResult {
    pub thread: Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGetParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGetResult {
    pub thread: Thread,
    pub turns: Vec<Turn>,
    pub pending_approvals: Vec<PendingApproval>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRenameParams {
    pub thread_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRenameResult {
    pub thread: Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadArchiveParams {
    pub thread_id: String,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadArchiveResult {
    pub thread: Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeleteParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSubscribeParams {
    pub thread_id: String,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub after_seq: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSubscribeResult {
    pub thread: Thread,
    pub turns: Vec<Turn>,
    pub events: Vec<ThreadEventRecord>,
    pub in_flight: InFlightSnapshot,
    #[ts(type = "number")]
    pub last_replayed_seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUnsubscribeParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUnsubscribeResult {
    pub unsubscribed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadsSubscribeResult {
    pub projects: Vec<Project>,
    pub threads: Vec<Thread>,
    pub pending_approvals_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnSendParams {
    pub thread_id: String,
    pub text: String,
    #[serde(default)]
    #[ts(optional)]
    pub attachments: Option<Vec<AttachmentRef>>,
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<String>,
    /// The client's id for this user message, stored so the client can match it to its own copy.
    #[serde(default)]
    #[ts(optional)]
    pub message_id: Option<String>,
    /// ACP session config values (for example `effort`) to apply before the prompt.
    #[serde(default)]
    #[ts(optional)]
    pub config_values: Option<Vec<AgentConfigValue>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnSendResult {
    pub turn: Turn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnInterruptParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnInterruptResult {
    pub interrupted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRespondParams {
    pub approval_id: String,
    pub decision: ApprovalDecision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRespondResult {
    pub approval: PendingApproval,
    pub already_resolved: bool,
}

/// One ACP session config value to set with `session/set_config_option`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfigValue {
    pub config_id: String,
    pub value: String,
}

/// One selectable value of an ACP session config option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfigChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

/// An ACP `select` session config option (model, effort, mode, ...) reported by `session/new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfigOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// ACP category such as `model`, `thought_level`, `mode`, or `speed`.
    pub category: Option<String>,
    pub current_value: Option<String>,
    pub choices: Vec<AgentConfigChoice>,
}

/// Whether an ACP agent reports a signed-in account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentAuthState {
    Authenticated,
    Unauthenticated,
    Unknown,
}

/// The signed-in account an ACP agent reports through `auth/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccount {
    pub label: String,
    pub email: Option<String>,
    pub organization: Option<String>,
    pub plan: Option<String>,
}

/// How KingsCode drives an agent's advertised sign-in method.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentAuthMethodKind {
    /// Runs `command` + `args` over pipes (ACP terminal auth).
    #[default]
    Terminal,
    /// Spawns the agent and sends an ACP `authenticate` request for `id`,
    /// forwarding any `elicitation/create` URL prompts to the UI.
    Agent,
}

/// A sign-in method an ACP agent advertises in `initialize.authMethods`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthMethod {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub kind: AgentAuthMethodKind,
    /// Command from `_meta["terminal-auth"]`, or the agent's own command when absent.
    pub command: String,
    pub args: Vec<String>,
}

/// What a short-lived ACP handshake learned about an agent: models, options, and sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentProbe {
    pub agent_id: String,
    #[ts(type = "number")]
    pub probed_at_ms: i64,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub config_options: Vec<AgentConfigOption>,
    pub auth_state: AgentAuthState,
    pub account: Option<AgentAccount>,
    pub auth_methods: Vec<AgentAuthMethod>,
    /// True when the agent advertises `agentCapabilities.auth.logout`.
    pub can_logout: bool,
    /// Why the probe could not finish, such as a spawn failure or timeout.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentProbeParams {
    pub agent_id: String,
    /// When false, a cached probe is returned if one exists.
    #[serde(default)]
    #[ts(optional)]
    pub refresh: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentProbeResult {
    pub probe: AgentProbe,
}

/// Lifecycle of a sign-in command started by `agent.login.start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentLoginPhase {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// A running or finished sign-in command and the output it printed so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogin {
    pub login_id: String,
    pub agent_id: String,
    pub method_id: String,
    pub phase: AgentLoginPhase,
    /// Combined stdout and stderr, capped to the last 16 KiB.
    pub output: String,
    /// First `https://` URL the command printed, for opening in a browser.
    pub authorization_url: Option<String>,
    /// One-time code from an `elicitation/create` device-code prompt, if any.
    #[serde(default)]
    pub user_code: Option<String>,
    pub exit_code: Option<i32>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoginStartParams {
    pub agent_id: String,
    /// Defaults to the agent's first advertised method.
    #[serde(default)]
    #[ts(optional)]
    pub method_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoginIdParams {
    pub login_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoginInputParams {
    pub login_id: String,
    /// Text written to the sign-in command's stdin, such as a pasted OAuth code plus newline.
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoginResult {
    pub login: AgentLogin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogoutParams {
    pub agent_id: String,
}

/// Lifecycle of a KingsCode-managed agent install started by `agent.install.start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentInstallPhase {
    /// No install is running; `installed_version` says whether one finished earlier.
    Idle,
    Downloading,
    Verifying,
    /// Unpacking the download, or installing packages with npm.
    Extracting,
    Succeeded,
    Failed,
    Cancelled,
}

/// The state of an agent's managed install, kept under KingsCode's data directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstall {
    pub agent_id: String,
    /// Set while an install runs and after it finishes; cancel uses it to target that run.
    pub install_id: Option<String>,
    pub phase: AgentInstallPhase,
    /// False when KingsCode has no managed install for this agent's command.
    pub can_install: bool,
    #[ts(type = "number")]
    pub downloaded_bytes: u64,
    #[ts(type = "number | null")]
    pub total_bytes: Option<u64>,
    /// The version being installed, or the newest one installed.
    pub version: Option<String>,
    /// The version of the finished managed install, if any.
    pub installed_version: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstallParams {
    pub agent_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstallResult {
    pub install: AgentInstall,
}
