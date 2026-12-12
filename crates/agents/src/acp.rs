//! Non-blocking ACP Session Actor implementing JSON-RPC 2.0 over NDJSON stdio.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use futures_util::StreamExt;
use kingscode_core::CoreStore;
use kingscode_core::rules::{RuleVerdict, permission_subject, rule_candidate};
use kingscode_env::shell::resolved_tokio_command;
use kingscode_protocol::{
    AgentConfigOption, AgentConfigValue, ApprovalDecision, ApprovalStatus, AttachmentRef,
    DurableEvent, EphemeralDelta, InteractionMode, PlanEntry, ProviderRetryStatus, ThreadStatus,
    TurnFailureClass, TurnStatus, UserInputAction, UserInputStatus,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::codec::{FramedRead, LinesCodec};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::mcp_access::{McpLease, McpSessionProvider, lease_for_acp};
use crate::network_retry::{
    NETWORK_RETRY_CONTINUATION_PROMPT, NetworkRetryPolicy, detect_inline_network_error,
    is_transient_network_error, parse_acp_retrying_notification,
    split_trailing_inline_network_error,
};
use crate::probe::{
    SessionConfig, parse_available_commands, parse_config_options, parse_session_config,
};
#[cfg(windows)]
use crate::process::assign_kill_on_close_job;
#[cfg(unix)]
use crate::process::spawn_group_watchdog;
use crate::process::{capture_leader_start_time_async, escalate_and_reap, truncate_to_tail};
use crate::tool_images::{
    collect_acp_update_images, output_with_notes, store_tool_images, strip_image_data,
};
use crate::usage_limit::{acp_error_usage_limit, codex_reset_fallback_ms};
use crate::{TurnCheckpointHook, record_post_checkpoint};

const MAX_NDJSON_LINE_BYTES: usize = 16 * 1024 * 1024;
/// A stdout read buffer that grew past this (for a rare multi-MB NDJSON line) is given back
/// to the allocator once that line has been framed, instead of staying that large for the
/// rest of the session.
const NDJSON_READ_BUFFER_RETAIN_BYTES: usize = 1024 * 1024;
const STDERR_TAIL_MAX_BYTES: usize = 8 * 1024;
const MAX_INLINE_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_INLINE_IMAGE_BYTES_U64: u64 = 10 * 1024 * 1024;
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);
const INTERRUPT_GRACE: Duration = Duration::from_secs(2);
const MAX_PLAN_FILE_BYTES: u64 = 1024 * 1024;
const PLAN_MODE_FALLBACK_INSTRUCTION: &str = "Plan mode is active. Analyze the task, inspect relevant files read-only, and present a step-by-step plan without editing files or running destructive or mutating commands.";

/// Commands dispatched to a thread's single Session Actor (ACP or native Claude Code).
pub enum SessionCommand {
    SendPrompt {
        turn_id: String,
        text: String,
        attachments: Vec<AttachmentRef>,
        model: Option<String>,
        config_values: Vec<AgentConfigValue>,
        interaction_mode: InteractionMode,
        /// Pre-turn checkpoint commit, passed back to the post-turn checkpoint hook.
        pre_commit_sha: Option<String>,
    },
    /// Extra user input for the running turn. Only actors that report mid-turn input support
    /// (native Claude Code) act on it; ACP actors reject it. `reply` gets `true` only once the
    /// input was written to the running turn, so callers can fall back instead of losing it.
    MidTurnInput {
        text: String,
        attachments: Vec<AttachmentRef>,
        /// The `UserMessage` to persist once the input is written, before the actor handles
        /// any output it causes (its `turn_id` is replaced with the active turn's).
        user_message: Box<DurableEvent>,
        reply: oneshot::Sender<bool>,
    },
    Interrupt,
    RespondPermission {
        approval_id: String,
        decision: ApprovalDecision,
    },
    RespondUserInput {
        request_id: String,
        action: UserInputAction,
        content: Option<Value>,
    },
    /// The user's answer to a secret card an agent asked for (Codex's secret questions). The
    /// values go to the agent only: they are never stored or logged. `None` declines.
    RespondSecret {
        request_id: String,
        values: Option<HashMap<String, String>>,
        reply: oneshot::Sender<Result<(), SecretReplyError>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
    /// Asks the actor whether it could be stopped now without losing anything (see
    /// [`SessionIdleState`]); the manager stops idle sessions to free their memory.
    ReportIdleState {
        reply: oneshot::Sender<SessionIdleState>,
    },
}

/// What a Session Actor reports for idle eviction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionIdleState {
    /// A turn, prompt, retry, approval, question or background task is in flight, so the
    /// session must not be stopped.
    pub busy: bool,
    /// The agent process is running. False once it exited (or before the first prompt);
    /// providers that run in-process always report true.
    pub has_process: bool,
    /// Whether the session can be resumed if its actor is stopped. Live sessions that cannot
    /// resume (`false` while `has_process == true`) must not be idle-evicted or their
    /// in-memory conversation state would be lost.
    pub can_resume: bool,
}

/// Why an agent refused a secret card's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretReplyError {
    /// No such open card in this thread's session.
    NotFound,
    /// The session that asked has stopped.
    AgentStopped,
    /// The values do not match the card's inputs.
    Invalid(String),
}

/// Configuration for spawning an ACP agent subprocess for a thread.
#[derive(Debug, Clone)]
pub struct AcpLaunchConfig {
    pub thread_id: String,
    pub provider_agent_id: String,
    pub existing_session_id: Option<String>,
    /// The thread's stored model. A new ACP session starts on the agent's own default, so this is
    /// applied on the session's first prompt when that turn does not name a model itself.
    pub model: Option<String>,
    pub cwd: PathBuf,
    pub command: String,
    pub args: Vec<String>,
    pub env: std::collections::BTreeMap<String, String>,
    pub retry_policy: NetworkRetryPolicy,
}

enum OutgoingRpcKind {
    Initialize,
    /// `authenticate` with the agent's configured method, sent before any session opens.
    Authenticate,
    SessionNew,
    SessionLoad {
        session_id: String,
    },
    SessionResume {
        session_id: String,
    },
    SessionPrompt {
        turn_id: String,
    },
    /// `session/set_config_option` or legacy `session/set_model` sent ahead of a prompt.
    SetSessionSetting {
        turn_id: String,
        config_id: String,
        value: String,
    },
    /// `session/set_mode` sent ahead of a prompt to enter or leave plan mode.
    SetSessionMode {
        turn_id: String,
        mode_id: String,
    },
}

#[derive(Debug, Default)]
struct SessionModes {
    current_mode_id: Option<String>,
    available_mode_ids: Vec<String>,
}

#[derive(Debug, Clone)]
enum PrePlanModeState {
    SessionMode(String),
    ConfigOption { config_id: String, value: String },
}

fn is_acp_plan_mode_id(mode_id: &str) -> bool {
    let segment = match mode_id.trim().rsplit('#').next() {
        Some(seg) => seg,
        None => mode_id.trim(),
    };
    let lower = segment.to_ascii_lowercase();
    lower == "plan" || lower == "architect"
}

fn parse_session_modes(result: &Value) -> SessionModes {
    let Some(modes) = result.get("modes") else {
        return SessionModes::default();
    };
    let current_mode_id = modes
        .get("currentModeId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let available_mode_ids = match modes.get("availableModes").and_then(Value::as_array) {
        Some(items) => items
            .iter()
            .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
            .collect(),
        None => Vec::new(),
    };
    SessionModes {
        current_mode_id,
        available_mode_ids,
    }
}

fn is_acp_exit_plan_mode_request(tool_call: Option<&Value>, params: &Value) -> bool {
    if tool_call
        .and_then(|tc| tc.pointer("/_meta/claudeCode/toolName"))
        .and_then(Value::as_str)
        == Some("ExitPlanMode")
    {
        return true;
    }
    if tool_call
        .and_then(|tc| tc.get("kind"))
        .and_then(Value::as_str)
        != Some("switch_mode")
    {
        return false;
    }
    if tool_call
        .and_then(|tc| tc.get("title"))
        .and_then(Value::as_str)
        == Some("Approve Plan")
        || params.get("title").and_then(Value::as_str) == Some("Ready to code?")
    {
        return true;
    }
    tool_call
        .and_then(|tc| tc.get("rawInput"))
        .is_some_and(|raw| raw.get("plan").is_some() || raw.get("planFilePath").is_some())
}

async fn read_plan_file_bounded(path: &str) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let meta = match tokio::fs::metadata(trimmed).await {
        Ok(meta) => meta,
        Err(err) => {
            debug!(path = %trimmed, error = %err, "failed to stat ACP planFilePath");
            return None;
        }
    };
    if meta.len() > MAX_PLAN_FILE_BYTES {
        warn!(
            path = %trimmed,
            size = meta.len(),
            "ignoring oversized ACP planFilePath"
        );
        return None;
    }
    let content = match tokio::fs::read_to_string(trimmed).await {
        Ok(content) => content,
        Err(err) => {
            debug!(path = %trimmed, error = %err, "failed to read ACP planFilePath");
            return None;
        }
    };
    if content.trim().is_empty() {
        None
    } else {
        Some(content)
    }
}

async fn extract_acp_plan_markdown(tool_call: Option<&Value>) -> Option<String> {
    let Some(raw_input) = tool_call.and_then(|tc| tc.get("rawInput")) else {
        return None;
    };
    if let Some(plan_file_path) = raw_input.get("planFilePath").and_then(Value::as_str)
        && let Some(content) = read_plan_file_bounded(plan_file_path).await
    {
        return Some(content);
    }
    raw_input
        .get("plan")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_string)
}

struct PendingPermissionEntry {
    jsonrpc_id: Value,
    turn_id: Option<String>,
    allow_option_id: String,
    reject_option_id: String,
}

struct PendingUserInputEntry {
    jsonrpc_id: Value,
    turn_id: Option<String>,
}

/// How often an in-progress tool call's update is persisted. ACP `tool_call_update`s carry the
/// call's whole output so far, so persisting every one stored that output again per update (and
/// wrote a new blob file once it passed 64 KiB). Updates in between are held, and only the
/// latest is persisted: when the interval passes, the call finishes, or the turn moves on.
const TOOL_UPDATE_PERSIST_INTERVAL: Duration = Duration::from_millis(750);

/// An update that can be held by [`HeldToolUpdates`]: a newer one replaces the held one, keeping
/// what of the held one must survive (see [`keep_held_title`]).
trait HeldToolUpdate {
    fn replace_held(held: Self, next: Self) -> Self;
}

impl HeldToolUpdate for DurableEvent {
    fn replace_held(held: Self, next: Self) -> Self {
        keep_held_title(held, next)
    }
}

/// An in-progress ACP `tool_call_update`, kept as the agent sent it. Images, the raw output
/// and the output text are only extracted (and the output pretty-printed) when it is
/// persisted, so updates replaced while held cost no serialization or copying.
struct PendingToolUpdate {
    call_id: String,
    status: String,
    title: Option<String>,
    update: Value,
}

impl HeldToolUpdate for PendingToolUpdate {
    fn replace_held(held: Self, mut next: Self) -> Self {
        if next.title.is_none() {
            next.title = held.title;
        }
        next
    }
}

/// In-progress tool updates of a turn held back by `TOOL_UPDATE_PERSIST_INTERVAL`.
struct HeldToolUpdates<T = DurableEvent> {
    last_persisted_at: HashMap<String, Instant>,
    /// Latest held update per call id, with when it becomes due.
    held: HashMap<String, (T, Instant)>,
}

impl<T> Default for HeldToolUpdates<T> {
    fn default() -> Self {
        Self {
            last_persisted_at: HashMap::new(),
            held: HashMap::new(),
        }
    }
}

impl<T: HeldToolUpdate> HeldToolUpdates<T> {
    /// Returns the update to persist now, or `None` when it was held.
    fn offer(&mut self, call_id: &str, event: T, now: Instant, persist_now: bool) -> Option<T> {
        let due_at = self
            .last_persisted_at
            .get(call_id)
            .map(|last| *last + TOOL_UPDATE_PERSIST_INTERVAL);
        match due_at {
            Some(due_at) if now < due_at && !persist_now => {
                let event = match self.held.remove(call_id) {
                    Some((held, _)) => T::replace_held(held, event),
                    None => event,
                };
                self.held.insert(call_id.to_string(), (event, due_at));
                None
            }
            _ => {
                let event = match self.held.remove(call_id) {
                    Some((held, _)) => T::replace_held(held, event),
                    None => event,
                };
                self.last_persisted_at.insert(call_id.to_string(), now);
                Some(event)
            }
        }
    }

    /// Ends throttling for a finished call, returning its held update to persist first.
    fn take_for_finish(&mut self, call_id: &str) -> Option<T> {
        self.last_persisted_at.remove(call_id);
        self.held.remove(call_id).map(|(event, _)| event)
    }

    fn next_due_at(&self) -> Option<Instant> {
        self.held.values().map(|(_, due_at)| *due_at).min()
    }

    /// Removes the held updates due by `now` (all of them when `now` is `None`).
    fn take_due(&mut self, now: Option<Instant>) -> Vec<T> {
        let due_ids: Vec<String> = self
            .held
            .iter()
            .filter(|(_, (_, due_at))| now.is_none_or(|now| *due_at <= now))
            .map(|(call_id, _)| call_id.clone())
            .collect();
        let mut due = Vec::with_capacity(due_ids.len());
        for call_id in due_ids {
            if let Some((event, _)) = self.held.remove(&call_id) {
                if let Some(now) = now {
                    self.last_persisted_at.insert(call_id, now);
                }
                due.push(event);
            }
        }
        due
    }
}

/// A later update without a title keeps the title of the held one it replaces, so a command
/// named in a skipped update is not lost.
fn keep_held_title(held: DurableEvent, next: DurableEvent) -> DurableEvent {
    match (held, next) {
        (
            DurableEvent::ToolCallUpdated {
                title: Some(held_title),
                ..
            },
            DurableEvent::ToolCallUpdated {
                thread_id,
                turn_id,
                call_id,
                status,
                title: None,
                output,
                raw_output,
                images,
            },
        ) => DurableEvent::ToolCallUpdated {
            thread_id,
            turn_id,
            call_id,
            status,
            title: Some(held_title),
            output,
            raw_output,
            images,
        },
        (_, next) => next,
    }
}

struct ActiveRetryState {
    attempt: u32,
    max_attempts: Option<u32>,
    message: String,
    started_at: Instant,
    is_daemon_managed: bool,
}

struct PendingAcpRetry {
    deadline: Instant,
    needs_respawn: bool,
}

struct ActiveTurnState {
    turn_id: String,
    pre_commit_sha: Option<String>,
    original_text: String,
    original_attachments: Vec<AttachmentRef>,
    requested_model: Option<String>,
    requested_config_values: Vec<AgentConfigValue>,
    interaction_mode: InteractionMode,
    has_progress: bool,
    pending_inline_network_error: Option<(String, String)>,
    active_retry: Option<ActiveRetryState>,
    produced_proposed_plan: bool,
    last_assistant_message: Option<String>,
    message_id: String,
    message_buf: String,
    message_offset: u64,
    thinking_id: String,
    thinking_buf: String,
    thinking_offset: u64,
    content_index: u32,
    tool_calls: HashMap<String, String>,
    held_tool_updates: HeldToolUpdates<PendingToolUpdate>,
    last_context_used: Option<i64>,
    last_context_size: Option<i64>,
    last_cost_usd: Option<f64>,
}

impl ActiveTurnState {
    fn new(
        turn_id: String,
        pre_commit_sha: Option<String>,
        original_text: String,
        original_attachments: Vec<AttachmentRef>,
        requested_model: Option<String>,
        requested_config_values: Vec<AgentConfigValue>,
        interaction_mode: InteractionMode,
    ) -> Self {
        Self {
            turn_id,
            pre_commit_sha,
            original_text,
            original_attachments,
            requested_model,
            requested_config_values,
            interaction_mode,
            has_progress: false,
            pending_inline_network_error: None,
            active_retry: None,
            produced_proposed_plan: false,
            last_assistant_message: None,
            message_id: Uuid::new_v4().to_string(),
            message_buf: String::new(),
            message_offset: 0,
            thinking_id: Uuid::new_v4().to_string(),
            thinking_buf: String::new(),
            thinking_offset: 0,
            content_index: 0,
            tool_calls: HashMap::new(),
            held_tool_updates: HeldToolUpdates::default(),
            last_context_used: None,
            last_context_size: None,
            last_cost_usd: None,
        }
    }
}

/// A spawned ACP agent with its NDJSON pipes and tracked process group.
pub(crate) struct RunningProcess {
    child: Child,
    pgid: i64,
    pub(crate) leader_pid: u32,
    process_row_id: String,
    pub(crate) stdin_tx: Option<mpsc::Sender<String>>,
    pub(crate) stdout_rx: mpsc::Receiver<Result<String, String>>,
    pub(crate) stderr_tail: Arc<Mutex<String>>,
    pub(crate) stderr_reader: Option<tokio::task::JoinHandle<()>>,
    /// Access to KingsCode's MCP server; revoked when the process is dropped.
    pub(crate) mcp_lease: Option<McpLease>,
    /// Stops the agent's process group when dropped or when KingsCode dies; see
    /// `spawn_group_watchdog`. Never read: holding it keeps its stdin pipe open.
    #[cfg(unix)]
    _group_watchdog: Option<Child>,
    /// Stops the agent and every process it started when dropped or when KingsCode dies; see
    /// `assign_kill_on_close_job`. Never read: holding it keeps the job open.
    #[cfg(windows)]
    _job: Option<win32job::Job>,
}

impl RunningProcess {
    /// Closes stdin, waits for a clean exit, then escalates signals. Returns the exit code.
    pub(crate) async fn terminate(&mut self, store: &CoreStore) -> Option<i32> {
        // Close stdin so clean agents exit on EOF before escalating signals.
        self.stdin_tx = None;

        match tokio::time::timeout(SHUTDOWN_GRACE, self.child.wait()).await {
            Ok(Ok(status)) => {
                let _ = store.unregister_process(&self.process_row_id).await;
                status.code()
            }
            _ => self.force_kill(store).await,
        }
    }

    /// Runs the signal escalation ladder right away, without waiting for a clean exit.
    pub(crate) async fn force_kill(&mut self, store: &CoreStore) -> Option<i32> {
        self.stdin_tx = None;
        escalate_and_reap(
            &mut self.child,
            self.pgid,
            self.leader_pid,
            store,
            &self.process_row_id,
        )
        .await
    }
}

/// `initialize` params KingsCode sends to every ACP agent. The terminal-auth
/// and elicitation capabilities make agents advertise their sign-in methods
/// and send user questions as structured form elicitations.
pub(crate) fn initialize_params() -> Value {
    json!({
        "protocolVersion": 1,
        "clientCapabilities": {
            "auth": { "terminal": true },
            "elicitation": { "form": {}, "url": {} },
            "_meta": { "terminal-auth": true }
        },
        "clientInfo": {
            "name": "KingsCode",
            "version": "0.1.0"
        }
    })
}

/// Agent environment variable naming the ACP auth method to `authenticate` with right after
/// `initialize`, before any session opens. Antigravity picks its credential source (Google
/// account, Gemini Enterprise, Gemini API key or Agent Platform) from the method, so the UI
/// sets it from the provider's "Sign-in method".
pub(crate) const ACP_AUTH_METHOD_ENV: &str = "KINGSCODE_ACP_AUTH_METHOD";

/// The auth method `env` asks to authenticate with on every launch, if any.
pub(crate) fn eager_auth_method(env: &BTreeMap<String, String>) -> Option<String> {
    env.get(ACP_AUTH_METHOD_ENV)
        .map(|method| method.trim())
        .filter(|method| !method.is_empty())
        .map(str::to_string)
}

/// Whether `command` launches the `codex-acp` adapter (as opposed to the native `codex` CLI).
fn is_codex_acp_command(command: &str) -> bool {
    let program = command.trim();
    let base = match program.rsplit(['/', '\\']).next() {
        Some(base) => base,
        None => program,
    };
    base.eq_ignore_ascii_case("codex-acp")
        || base.eq_ignore_ascii_case("codex-acp.exe")
        || base.eq_ignore_ascii_case("codex-acp.cmd")
        || base.eq_ignore_ascii_case("codex-acp.bat")
}

/// Returns a launch environment with `CODEX_CONFIG`'s `"model"` set for `codex-acp` so
/// `thread/start` and `thread/resume` open directly on the thread's model instead of the
/// account default (which otherwise triggers Codex's model-mismatch resume warning).
/// Leaves `env` unchanged for non-`codex-acp` commands, empty/`"default"` models, or
/// unparseable existing `CODEX_CONFIG` values.
fn env_with_codex_acp_model(
    command: &str,
    env: &BTreeMap<String, String>,
    model: Option<&str>,
) -> BTreeMap<String, String> {
    if !is_codex_acp_command(command) {
        return env.clone();
    }
    let Some(model) = model
        .map(str::trim)
        .filter(|model| !model.is_empty() && *model != "default")
    else {
        return env.clone();
    };

    let mut config_map = match env.get("CODEX_CONFIG").map(|raw| raw.trim()) {
        None | Some("") => serde_json::Map::new(),
        Some(raw) => match serde_json::from_str::<Value>(raw) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                warn!("ignoring non-object CODEX_CONFIG when setting codex-acp launch model");
                return env.clone();
            }
            Err(err) => {
                warn!(error = %err, "ignoring invalid CODEX_CONFIG when setting codex-acp launch model");
                return env.clone();
            }
        },
    };
    config_map.insert("model".to_string(), json!(model));
    let Ok(serialized) = serde_json::to_string(&Value::Object(config_map)) else {
        return env.clone();
    };
    let mut updated = env.clone();
    updated.insert("CODEX_CONFIG".to_string(), serialized);
    updated
}

/// Creates the folder `CODEX_HOME` names when it is missing. Codex refuses to start with a
/// missing `CODEX_HOME`, and each ChatGPT account added in KingsCode starts with an empty one.
pub(crate) async fn ensure_codex_home(env: &BTreeMap<String, String>) {
    let Some(home) = env.get("CODEX_HOME").map(|home| home.trim()) else {
        return;
    };
    if home.is_empty() || !Path::new(home).is_absolute() {
        return;
    }
    if let Err(err) = tokio::fs::create_dir_all(home).await {
        warn!(error = %err, "failed to create CODEX_HOME");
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

fn jsonrpc_id_key(id: &Value) -> Option<String> {
    if let Some(s) = id.as_str() {
        return Some(format!("s:{s}"));
    }
    if let Some(n) = id.as_i64() {
        return Some(format!("n:{n}"));
    }
    if let Some(u) = id.as_u64() {
        return Some(format!("n:{u}"));
    }
    None
}

pub(crate) fn format_prompt_with_attachments(text: &str, attachments: &[AttachmentRef]) -> String {
    if attachments.is_empty() {
        return text.to_string();
    }
    let mut out = text.to_string();
    out.push_str("\n\nAttached files:\n");
    for att in attachments {
        match &att.path {
            Some(path) => out.push_str(&format!("- {} ({})\n", att.name, path)),
            None => out.push_str(&format!("- {} ({})\n", att.name, att.mime_type)),
        }
    }
    out
}

pub(crate) fn extract_chunk_text(update: &Value) -> Option<String> {
    let Some(content) = update.get("content") else {
        return None;
    };
    if content.get("type").and_then(Value::as_str) == Some("text")
        && let Some(text) = content.get("text").and_then(Value::as_str)
    {
        return Some(text.to_string());
    }
    if let Some(text) = content.as_str() {
        return Some(text.to_string());
    }
    None
}

/// Whether an ACP tool call status ends the call.
fn is_finished_tool_status(status: &str) -> bool {
    status == "completed" || status == "failed" || status == "cancelled"
}

/// Text of a tool call update: its text content, else `raw_output` pretty-printed.
fn extract_tool_output_text(update: &Value, raw_output: Option<&Value>) -> Option<String> {
    let mut collected = String::new();
    if let Some(items) = update.get("content").and_then(Value::as_array) {
        for item in items {
            if let Some(text) = item
                .pointer("/content/text")
                .and_then(Value::as_str)
                .or_else(|| item.get("text").and_then(Value::as_str))
            {
                collected.push_str(text);
            }
        }
    }
    if !collected.is_empty() {
        return Some(collected);
    }
    raw_output.and_then(|v| serde_json::to_string_pretty(v).ok())
}

fn pick_permission_options(params: &Value) -> (String, String) {
    let mut allow_id = "allow_once".to_string();
    let mut reject_id = "reject_once".to_string();
    let mut found_allow = false;
    let mut found_reject = false;

    if let Some(options) = params.get("options").and_then(Value::as_array) {
        for opt in options {
            let Some(option_id) = opt.get("optionId").and_then(Value::as_str) else {
                continue;
            };
            let kind = match opt.get("kind").and_then(Value::as_str) {
                Some(k) => k,
                None => "",
            };
            if !found_allow && kind == "allow_once" {
                allow_id = option_id.to_string();
                found_allow = true;
            } else if !found_reject && kind == "reject_once" {
                reject_id = option_id.to_string();
                found_reject = true;
            }
        }
    }
    (allow_id, reject_id)
}

pub(crate) async fn spawn_acp_process(
    command: &str,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    thread_id: Option<&str>,
    store: &CoreStore,
) -> Result<RunningProcess, String> {
    ensure_codex_home(env).await;
    let mut cmd = resolved_tokio_command(command, env);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return Err(format!("failed to spawn ACP agent '{command}': {err}"));
        }
    };
    // Before any await: whatever the agent starts before it joins the job stays outside it.
    #[cfg(windows)]
    let job = assign_kill_on_close_job(&child);

    let leader_pid = match child.id() {
        Some(pid) => pid,
        None => 0,
    };
    let pgid = i64::from(leader_pid);
    let leader_start_time = capture_leader_start_time_async(leader_pid).await;
    let process_row_id = match store
        .register_process(
            thread_id,
            "agent",
            pgid,
            i64::from(leader_pid),
            leader_start_time,
        )
        .await
    {
        Ok(id) => id,
        Err(err) => {
            warn!(error = %err, "failed to register agent process in SQLite");
            String::new()
        }
    };

    let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(256);
    if let Some(mut stdin) = child.stdin.take() {
        tokio::spawn(async move {
            while let Some(line) = stdin_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.write_all(b"\n").await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });
    }

    let (stdout_tx, stdout_rx) = mpsc::channel::<Result<String, String>>(512);
    if let Some(stdout) = child.stdout.take() {
        tokio::spawn(async move {
            let mut reader = FramedRead::new(
                stdout,
                LinesCodec::new_with_max_length(MAX_NDJSON_LINE_BYTES),
            );
            while let Some(item) = reader.next().await {
                match item {
                    Ok(line) => {
                        release_oversized_read_buffer(reader.read_buffer_mut(), line.len());
                        if stdout_tx.send(Ok(line)).await.is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = stdout_tx
                            .send(Err(format!("NDJSON stdout framing error: {err}")))
                            .await;
                        break;
                    }
                }
            }
        });
    }

    let stderr_tail = Arc::new(Mutex::new(String::new()));
    let stderr_reader = child.stderr.take().map(|stderr| {
        let tail_ref = Arc::clone(&stderr_tail);
        tokio::spawn(async move {
            let mut reader = FramedRead::new(stderr, LinesCodec::new_with_max_length(64 * 1024));
            while let Some(item) = reader.next().await {
                let Ok(line) = item else {
                    break;
                };
                let clean_line = crate::process::strip_ansi_escapes(&line);
                let mut guard = tail_ref.lock();
                if !guard.is_empty() {
                    guard.push('\n');
                }
                guard.push_str(&clean_line);
                truncate_to_tail(&mut guard, STDERR_TAIL_MAX_BYTES);
            }
        })
    });

    Ok(RunningProcess {
        child,
        pgid,
        leader_pid,
        process_row_id,
        stdin_tx: Some(stdin_tx),
        stdout_rx,
        stderr_tail,
        stderr_reader,
        mcp_lease: None,
        #[cfg(unix)]
        _group_watchdog: spawn_group_watchdog(leader_pid),
        #[cfg(windows)]
        _job: job,
    })
}

/// Gives a read buffer's memory back after a line of `line_len` bytes was framed from it, when
/// that line or the buffer is past [`NDJSON_READ_BUFFER_RETAIN_BYTES`]. Any bytes of the next
/// line already read are kept. (After a big line the buffer's own `capacity()` may look small
/// while it still shares the big allocation, hence the line length check.)
pub(crate) fn release_oversized_read_buffer(
    buffer: &mut tokio_util::bytes::BytesMut,
    line_len: usize,
) {
    if line_len < NDJSON_READ_BUFFER_RETAIN_BYTES
        && buffer.capacity() <= NDJSON_READ_BUFFER_RETAIN_BYTES
    {
        return;
    }
    let pending = std::mem::take(buffer);
    buffer.extend_from_slice(&pending);
}

/// How a turn ended, reported so the thread's message queue can drain or pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    Failed,
}

/// Called with `(thread_id, outcome)` after a turn's final event is stored and the thread is
/// no longer marked running.
pub type TurnEndedHook = Arc<dyn Fn(String, TurnOutcome) + Send + Sync>;

/// Spawns a non-blocking ACP Session Actor for a thread.
pub fn spawn_acp_session_actor(
    config: AcpLaunchConfig,
    store: CoreStore,
    active_turns: Arc<AtomicUsize>,
    active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    turn_ended_hook: Option<TurnEndedHook>,
    checkpoint_hook: Option<Arc<dyn TurnCheckpointHook>>,
    mcp_provider: Option<Arc<dyn McpSessionProvider>>,
) -> mpsc::Sender<SessionCommand> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<SessionCommand>(64);
    tokio::spawn(async move {
        let desired_model = config.model.clone();
        let actor = AcpActor {
            config,
            store,
            active_turns,
            active_turns_hook,
            turn_ended_hook,
            checkpoint_hook,
            mcp_provider,
            process: None,
            acp_session_id: None,
            supports_load: false,
            supports_resume: false,
            supports_mcp_http: false,
            supports_image_prompts: false,
            is_replaying_load: false,
            next_rpc_id: 0,
            outgoing_requests: HashMap::new(),
            pending_permissions: HashMap::new(),
            pending_user_inputs: HashMap::new(),
            active_turn: None,
            queued_prompt: None,
            pending_retry: None,
            interrupt_deadline: None,
            desired_model,
            session_config: SessionConfig::default(),
            session_modes: SessionModes::default(),
            pre_plan_mode: None,
        };
        actor.run(cmd_rx).await;
    });
    cmd_tx
}

/// A model or session config value a turn asks for.
enum RequestedSetting {
    Model(String),
    Config(AgentConfigValue),
}

/// A prompt waiting for the session to be ready and its settings to be applied.
struct QueuedPrompt {
    turn_id: String,
    pre_commit_sha: Option<String>,
    text: String,
    attachments: Vec<AttachmentRef>,
    requested_model: Option<String>,
    requested_config_values: Vec<AgentConfigValue>,
    interaction_mode: InteractionMode,
    pending_settings: VecDeque<RequestedSetting>,
    interaction_mode_applied: bool,
}

struct AcpActor {
    config: AcpLaunchConfig,
    store: CoreStore,
    active_turns: Arc<AtomicUsize>,
    active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    turn_ended_hook: Option<TurnEndedHook>,
    checkpoint_hook: Option<Arc<dyn TurnCheckpointHook>>,
    /// Gives each session a token for KingsCode's MCP server, when the agent can reach it.
    mcp_provider: Option<Arc<dyn McpSessionProvider>>,
    process: Option<RunningProcess>,
    acp_session_id: Option<String>,
    supports_load: bool,
    supports_resume: bool,
    /// The agent advertised `mcpCapabilities.http` in `initialize`.
    supports_mcp_http: bool,
    supports_image_prompts: bool,
    is_replaying_load: bool,
    next_rpc_id: u64,
    outgoing_requests: HashMap<String, OutgoingRpcKind>,
    pending_permissions: HashMap<String, PendingPermissionEntry>,
    pending_user_inputs: HashMap<String, PendingUserInputEntry>,
    active_turn: Option<ActiveTurnState>,
    queued_prompt: Option<QueuedPrompt>,
    pending_retry: Option<PendingAcpRetry>,
    interrupt_deadline: Option<Instant>,
    /// The thread's chosen model, kept across process respawns so a fresh ACP process
    /// opens or switches back to it even when a turn omits `model`.
    desired_model: Option<String>,
    /// Config options of the live ACP session, used to apply only changed values.
    session_config: SessionConfig,
    /// Session modes advertised in `session/new|load|resume` and `current_mode_update`.
    session_modes: SessionModes,
    /// Previous mode remembered before switching an ACP session into plan mode.
    pre_plan_mode: Option<PrePlanModeState>,
}

impl AcpActor {
    fn notify_active_turns(&self, count: usize) {
        if let Some(ref hook) = self.active_turns_hook {
            hook(count);
        }
    }

    fn increment_active_turns(&self) {
        let next = self.active_turns.fetch_add(1, Ordering::SeqCst) + 1;
        self.notify_active_turns(next);
    }

    fn notify_turn_ended(&self, outcome: TurnOutcome) {
        if let Some(ref hook) = self.turn_ended_hook {
            hook(self.config.thread_id.clone(), outcome);
        }
    }

    fn decrement_active_turns(&self) {
        let prev = self.active_turns.fetch_sub(1, Ordering::SeqCst);
        let next = prev.saturating_sub(1);
        self.notify_active_turns(next);
    }

    /// Persists held in-progress tool updates that are due by `now`, or all when `now` is `None`.
    async fn persist_held_tool_updates(&self, turn: &mut ActiveTurnState, now: Option<Instant>) {
        for pending in turn.held_tool_updates.take_due(now) {
            let event = self.tool_update_event(&turn.turn_id, pending).await;
            self.append_event(Some(&turn.turn_id), event).await;
        }
    }

    async fn append_event(&self, turn_id: Option<&str>, event: DurableEvent) {
        if let Err(err) = self
            .store
            .append_durable_event(&self.config.thread_id, turn_id, event)
            .await
        {
            warn!(thread_id = %self.config.thread_id, error = %err, "failed to append durable event");
        }
    }

    /// Captures the post-turn checkpoint; runs before the turn is reported as ended.
    async fn capture_post_checkpoint(&self, turn: &mut ActiveTurnState) {
        record_post_checkpoint(
            &self.store,
            self.checkpoint_hook.as_ref(),
            &self.config.thread_id,
            &turn.turn_id,
            self.config.cwd.clone(),
            turn.pre_commit_sha.take(),
        )
        .await;
    }

    async fn send_json(&self, value: &Value) -> Result<(), String> {
        let Some(ref proc_state) = self.process else {
            return Err("ACP subprocess is not running".to_string());
        };
        let Some(ref stdin_tx) = proc_state.stdin_tx else {
            return Err("ACP stdin pipe is closed".to_string());
        };
        let serialized = match serde_json::to_string(value) {
            Ok(line) => line,
            Err(err) => return Err(format!("serialize JSON-RPC frame: {err}")),
        };
        match stdin_tx.send(serialized).await {
            Ok(()) => Ok(()),
            Err(_) => Err("ACP stdin writer task closed".to_string()),
        }
    }

    async fn send_request(
        &mut self,
        method: &str,
        params: Value,
        kind: OutgoingRpcKind,
    ) -> Result<(), String> {
        self.next_rpc_id += 1;
        let id = format!("kc-{}", self.next_rpc_id);
        self.outgoing_requests.insert(format!("s:{id}"), kind);
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .await
    }

    async fn flush_open_buffers(&self, turn: &mut ActiveTurnState) {
        self.persist_held_tool_updates(turn, None).await;
        if !turn.thinking_buf.is_empty() {
            turn.has_progress = true;
            let text = std::mem::take(&mut turn.thinking_buf);
            let thinking_id = std::mem::replace(&mut turn.thinking_id, Uuid::new_v4().to_string());
            let idx = turn.content_index;
            turn.content_index += 1;
            turn.thinking_offset = 0;
            self.append_event(
                Some(&turn.turn_id),
                DurableEvent::ThinkingCompleted {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    message_id: thinking_id,
                    content_index: idx,
                    text,
                },
            )
            .await;
        }
        if !turn.message_buf.is_empty() {
            let text = std::mem::take(&mut turn.message_buf);
            if !text.trim().is_empty() {
                turn.has_progress = true;
                turn.last_assistant_message = Some(text.clone());
            }
            let message_id = std::mem::replace(&mut turn.message_id, Uuid::new_v4().to_string());
            let idx = turn.content_index;
            turn.content_index += 1;
            turn.message_offset = 0;
            self.append_event(
                Some(&turn.turn_id),
                DurableEvent::MessageCompleted {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    message_id,
                    content_index: idx,
                    text,
                },
            )
            .await;
        }
    }

    async fn emit_retry_status(
        &self,
        turn_id: &str,
        status: ProviderRetryStatus,
        message: String,
        attempt: u32,
        max_attempts: Option<u32>,
        retry_delay_ms: Option<u64>,
    ) {
        self.append_event(
            Some(turn_id),
            DurableEvent::ProviderRetryUpdated {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn_id.to_string(),
                status,
                message,
                attempt,
                max_attempts,
                retry_delay_ms,
                updated_at_ms: now_epoch_ms(),
            },
        )
        .await;
    }

    async fn resolve_active_retry(&self, turn: &mut ActiveTurnState, status: ProviderRetryStatus) {
        if let Some(retry) = turn.active_retry.take() {
            self.emit_retry_status(
                &turn.turn_id,
                status,
                retry.message,
                retry.attempt,
                retry.max_attempts,
                None,
            )
            .await;
        }
    }

    /// Re-emits a held inline warning chunk as normal assistant text when subsequent real output
    /// shows it was part of the message rather than a terminal network cutout.
    async fn flush_pending_inline_warning_as_text(&self, turn: &mut ActiveTurnState) {
        let Some((raw_chunk, _)) = turn.pending_inline_network_error.take() else {
            return;
        };
        if !turn.thinking_buf.is_empty() {
            turn.has_progress = true;
            let text = std::mem::take(&mut turn.thinking_buf);
            let thinking_id = std::mem::replace(&mut turn.thinking_id, Uuid::new_v4().to_string());
            let idx = turn.content_index;
            turn.content_index += 1;
            turn.thinking_offset = 0;
            self.append_event(
                Some(&turn.turn_id),
                DurableEvent::ThinkingCompleted {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    message_id: thinking_id,
                    content_index: idx,
                    text,
                },
            )
            .await;
        }
        let offset = turn.message_offset;
        let chunk_len = match u64::try_from(raw_chunk.len()) {
            Ok(len) => len,
            Err(_) => 0,
        };
        turn.message_offset += chunk_len;
        turn.message_buf.push_str(&raw_chunk);
        turn.has_progress = true;
        self.store.publish_ephemeral_delta(
            &self.config.thread_id,
            EphemeralDelta::TextDelta {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn.turn_id.clone(),
                message_id: turn.message_id.clone(),
                content_index: turn.content_index,
                offset,
                text: raw_chunk,
            },
        );
    }

    async fn schedule_network_retry(&mut self, error_message: String, needs_respawn: bool) -> bool {
        let Some(mut turn) = self.active_turn.take() else {
            return false;
        };
        self.queued_prompt = None;
        let now = Instant::now();
        let (attempt, started_at) = match turn.active_retry.as_ref() {
            Some(prev) if prev.is_daemon_managed => {
                (prev.attempt.saturating_add(1), prev.started_at)
            }
            _ => (1, now),
        };
        let elapsed = now.saturating_duration_since(started_at);
        let cleaned_message = {
            let trimmed = error_message.trim();
            if trimmed.is_empty() {
                "Network connection lost.".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let policy = self.config.retry_policy;
        let Some(delay) = policy.next_delay(attempt, elapsed) else {
            if let Some(ref mut prev) = turn.active_retry {
                prev.message = cleaned_message;
            }
            self.active_turn = Some(turn);
            self.pending_retry = None;
            return false;
        };
        let delay_ms = match u64::try_from(delay.as_millis()) {
            Ok(ms) => ms,
            Err(_) => u64::MAX,
        };
        let max_attempts = Some(policy.max_attempts);
        turn.active_retry = Some(ActiveRetryState {
            attempt,
            max_attempts,
            message: cleaned_message.clone(),
            started_at,
            is_daemon_managed: true,
        });
        let turn_id = turn.turn_id.clone();
        self.active_turn = Some(turn);
        self.emit_retry_status(
            &turn_id,
            ProviderRetryStatus::Running,
            cleaned_message,
            attempt,
            max_attempts,
            Some(delay_ms),
        )
        .await;
        self.pending_retry = Some(PendingAcpRetry {
            deadline: now + delay,
            needs_respawn,
        });
        true
    }

    async fn execute_pending_retry(&mut self) {
        let Some(pending) = self.pending_retry.take() else {
            return;
        };
        let Some(turn) = self.active_turn.as_ref() else {
            return;
        };
        let can_continue_session =
            !pending.needs_respawn || self.config.existing_session_id.is_some();
        let (text, attachments) = if turn.has_progress && can_continue_session {
            (NETWORK_RETRY_CONTINUATION_PROMPT.to_string(), Vec::new())
        } else {
            (
                turn.original_text.clone(),
                turn.original_attachments.clone(),
            )
        };
        let respawn =
            pending.needs_respawn || self.process.is_none() || self.acp_session_id.is_none();
        let retry_model = match turn.requested_model.clone() {
            Some(requested) => Some(requested),
            None if respawn => self.desired_model.clone(),
            None => None,
        };
        let pending_settings = retry_model
            .iter()
            .cloned()
            .map(RequestedSetting::Model)
            .chain(
                turn.requested_config_values
                    .iter()
                    .cloned()
                    .map(RequestedSetting::Config),
            )
            .collect();
        let turn_id = turn.turn_id.clone();
        let pre_commit_sha = turn.pre_commit_sha.clone();
        let requested_model = turn.requested_model.clone();
        let requested_config_values = turn.requested_config_values.clone();
        let interaction_mode = turn.interaction_mode;

        if respawn {
            self.shutdown_process(false).await;
            let spawn_env = env_with_codex_acp_model(
                &self.config.command,
                &self.config.env,
                retry_model.as_deref(),
            );
            self.queued_prompt = Some(QueuedPrompt {
                turn_id,
                pre_commit_sha,
                text,
                attachments,
                requested_model,
                requested_config_values,
                interaction_mode,
                pending_settings,
                interaction_mode_applied: false,
            });
            match spawn_acp_process(
                &self.config.command,
                &self.config.args,
                &self.config.cwd,
                &spawn_env,
                Some(&self.config.thread_id),
                &self.store,
            )
            .await
            {
                Ok(proc_state) => {
                    self.process = Some(proc_state);
                    if let Err(err) = self
                        .send_request(
                            "initialize",
                            initialize_params(),
                            OutgoingRpcKind::Initialize,
                        )
                        .await
                    {
                        self.shutdown_process(false).await;
                        if !(is_transient_network_error(&err)
                            && self.schedule_network_retry(err.clone(), true).await)
                        {
                            self.fail_active_turn(err, false).await;
                        }
                    }
                }
                Err(err) => {
                    if !(is_transient_network_error(&err)
                        && self.schedule_network_retry(err.clone(), true).await)
                    {
                        self.fail_active_turn(err, false).await;
                    }
                }
            }
        } else {
            self.queued_prompt = Some(QueuedPrompt {
                turn_id,
                pre_commit_sha,
                text,
                attachments,
                requested_model,
                requested_config_values,
                interaction_mode,
                pending_settings: VecDeque::new(),
                interaction_mode_applied: true,
            });
            self.send_queued_prompt().await;
        }
    }

    async fn fail_active_turn(&mut self, message: String, auth_required: bool) {
        self.fail_active_turn_with(message, auth_required, None, None)
            .await;
    }

    /// Fails the active turn, recording the agent's `failure_class` (and, for a usage limit, when
    /// it resets) when it said why.
    async fn fail_active_turn_with(
        &mut self,
        message: String,
        auth_required: bool,
        failure_class: Option<TurnFailureClass>,
        usage_limit_reset_at_ms: Option<i64>,
    ) {
        self.pending_retry = None;
        self.queued_prompt = None;
        if let Some(mut turn) = self.active_turn.take() {
            turn.pending_inline_network_error = None;
            self.resolve_active_retry(&mut turn, ProviderRetryStatus::Failed)
                .await;
            self.flush_open_buffers(&mut turn).await;
            self.capture_post_checkpoint(&mut turn).await;
            let finished_at_ms = now_epoch_ms();
            let _ = self
                .store
                .finish_turn(
                    &turn.turn_id,
                    TurnStatus::Failed,
                    turn.last_context_used,
                    turn.last_context_size,
                    turn.last_cost_usd,
                )
                .await;
            let _ = self
                .store
                .update_thread_status(
                    &self.config.thread_id,
                    ThreadStatus::Error,
                    Some(message.clone()),
                )
                .await;
            self.decrement_active_turns();
            self.append_event(
                Some(&turn.turn_id),
                DurableEvent::TurnFailed {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    message,
                    auth_required,
                    failure_class,
                    usage_limit_reset_at_ms,
                    finished_at_ms,
                },
            )
            .await;
            self.notify_turn_ended(TurnOutcome::Failed);
        }
        self.interrupt_deadline = None;
    }

    async fn interrupt_active_turn(&mut self, reason: &str) {
        self.pending_retry = None;
        self.queued_prompt = None;
        if let Some(mut turn) = self.active_turn.take() {
            self.flush_pending_inline_warning_as_text(&mut turn).await;
            self.resolve_active_retry(&mut turn, ProviderRetryStatus::Interrupted)
                .await;
            self.flush_open_buffers(&mut turn).await;
            self.capture_post_checkpoint(&mut turn).await;
            let finished_at_ms = now_epoch_ms();
            let _ = self
                .store
                .finish_turn(
                    &turn.turn_id,
                    TurnStatus::Interrupted,
                    turn.last_context_used,
                    turn.last_context_size,
                    turn.last_cost_usd,
                )
                .await;
            let _ = self
                .store
                .update_thread_status(&self.config.thread_id, ThreadStatus::Idle, None)
                .await;
            self.decrement_active_turns();
            self.append_event(
                Some(&turn.turn_id),
                DurableEvent::TurnInterrupted {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    reason: reason.to_string(),
                    finished_at_ms,
                },
            )
            .await;
            self.notify_turn_ended(TurnOutcome::Interrupted);
        }
        self.interrupt_deadline = None;
    }

    async fn cancel_all_pending_permissions(&mut self) {
        let entries: Vec<(String, PendingPermissionEntry)> =
            self.pending_permissions.drain().collect();
        for (approval_id, entry) in entries {
            let _ = self
                .send_json(&json!({
                    "jsonrpc": "2.0",
                    "id": entry.jsonrpc_id,
                    "result": {
                        "outcome": {
                            "outcome": "cancelled"
                        }
                    }
                }))
                .await;
            let _ = self.store.cancel_pending_approval(&approval_id).await;
            self.append_event(
                entry.turn_id.as_deref(),
                DurableEvent::PermissionResolved {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: entry.turn_id.clone(),
                    approval_id,
                    status: ApprovalStatus::Cancelled,
                    decision: None,
                },
            )
            .await;
        }
    }

    async fn cancel_all_pending_user_inputs(&mut self) {
        let entries: Vec<(String, PendingUserInputEntry)> =
            self.pending_user_inputs.drain().collect();
        for (request_id, entry) in entries {
            let _ = self
                .send_json(&json!({
                    "jsonrpc": "2.0",
                    "id": entry.jsonrpc_id,
                    "result": {
                        "action": "cancel"
                    }
                }))
                .await;
            let _ = self.store.cancel_pending_user_input(&request_id).await;
            self.append_event(
                entry.turn_id.as_deref(),
                DurableEvent::UserInputResolved {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: entry.turn_id.clone(),
                    request_id,
                    status: UserInputStatus::Cancelled,
                    content: None,
                },
            )
            .await;
        }
    }

    async fn start_or_send_prompt(&mut self, prompt: QueuedPrompt) {
        self.pending_retry = None;
        self.increment_active_turns();
        self.active_turn = Some(ActiveTurnState::new(
            prompt.turn_id.clone(),
            prompt.pre_commit_sha.clone(),
            prompt.text.clone(),
            prompt.attachments.clone(),
            prompt.requested_model.clone(),
            prompt.requested_config_values.clone(),
            prompt.interaction_mode,
        ));
        self.queued_prompt = Some(prompt);

        if self.process.is_some() {
            self.send_queued_prompt().await;
            return;
        }

        let launch_model = match self
            .queued_prompt
            .as_ref()
            .and_then(|queued| queued.requested_model.as_deref())
        {
            Some(model) => Some(model),
            None => self.desired_model.as_deref(),
        };
        let spawn_env =
            env_with_codex_acp_model(&self.config.command, &self.config.env, launch_model);

        match spawn_acp_process(
            &self.config.command,
            &self.config.args,
            &self.config.cwd,
            &spawn_env,
            Some(&self.config.thread_id),
            &self.store,
        )
        .await
        {
            Ok(proc_state) => {
                self.process = Some(proc_state);
                if let Err(err) = self
                    .send_request(
                        "initialize",
                        initialize_params(),
                        OutgoingRpcKind::Initialize,
                    )
                    .await
                {
                    self.fail_active_turn(err, false).await;
                }
            }
            Err(err) => {
                self.fail_active_turn(err, false).await;
            }
        }
    }

    /// Applies the queued prompt's next changed setting, or sends `session/prompt`
    /// once none are left. Does nothing until the session is ready. Each setting
    /// request resumes here when the agent answers, because one change (such as the
    /// model) can alter the other options.
    async fn send_queued_prompt(&mut self) {
        let Some(session_id) = self.acp_session_id.clone() else {
            return;
        };
        let Some(mut prompt) = self.queued_prompt.take() else {
            return;
        };

        while let Some(setting) = prompt.pending_settings.pop_front() {
            let Some((config_id, value)) = self.plan_setting_change(&setting) else {
                continue;
            };
            let (method, params) = if self.session_config.uses_legacy_set_model {
                (
                    "session/set_model",
                    json!({ "sessionId": session_id, "modelId": value }),
                )
            } else {
                (
                    "session/set_config_option",
                    json!({ "sessionId": session_id, "configId": config_id, "value": value }),
                )
            };
            let kind = OutgoingRpcKind::SetSessionSetting {
                turn_id: prompt.turn_id.clone(),
                config_id,
                value,
            };
            self.queued_prompt = Some(prompt);
            if let Err(err) = self.send_request(method, params, kind).await {
                self.fail_active_turn(err, false).await;
            }
            return;
        }

        if !prompt.interaction_mode_applied {
            prompt.interaction_mode_applied = true;
            match prompt.interaction_mode {
                InteractionMode::Plan => {
                    if let Some(plan_mode_id) = self
                        .session_modes
                        .available_mode_ids
                        .iter()
                        .find(|id| is_acp_plan_mode_id(id))
                        .cloned()
                    {
                        if self.pre_plan_mode.is_none()
                            && let Some(ref current_id) = self.session_modes.current_mode_id
                            && !is_acp_plan_mode_id(current_id)
                        {
                            self.pre_plan_mode =
                                Some(PrePlanModeState::SessionMode(current_id.clone()));
                        }
                        if self.session_modes.current_mode_id.as_deref()
                            != Some(plan_mode_id.as_str())
                        {
                            let kind = OutgoingRpcKind::SetSessionMode {
                                turn_id: prompt.turn_id.clone(),
                                mode_id: plan_mode_id.clone(),
                            };
                            let params = json!({
                                "sessionId": session_id,
                                "modeId": plan_mode_id,
                            });
                            self.queued_prompt = Some(prompt);
                            if let Err(err) =
                                self.send_request("session/set_mode", params, kind).await
                            {
                                self.fail_active_turn(err, false).await;
                            }
                            return;
                        }
                    } else if let Some((config_id, target_value, previous_value)) =
                        (!self.session_config.uses_legacy_set_model)
                            .then(|| {
                                self.session_config.options.iter().find_map(|option| {
                                    if option.category.as_deref() != Some("mode") {
                                        return None;
                                    }
                                    let Some(choice) = option
                                        .choices
                                        .iter()
                                        .find(|c| is_acp_plan_mode_id(&c.value))
                                    else {
                                        return None;
                                    };
                                    Some((
                                        option.id.clone(),
                                        choice.value.clone(),
                                        option.current_value.clone(),
                                    ))
                                })
                            })
                            .flatten()
                    {
                        if self.pre_plan_mode.is_none()
                            && let Some(ref current_value) = previous_value
                            && !is_acp_plan_mode_id(current_value)
                        {
                            self.pre_plan_mode = Some(PrePlanModeState::ConfigOption {
                                config_id: config_id.clone(),
                                value: current_value.clone(),
                            });
                        }
                        if previous_value.as_deref() != Some(target_value.as_str()) {
                            let kind = OutgoingRpcKind::SetSessionSetting {
                                turn_id: prompt.turn_id.clone(),
                                config_id: config_id.clone(),
                                value: target_value.clone(),
                            };
                            let params = json!({
                                "sessionId": session_id,
                                "configId": config_id,
                                "value": target_value,
                            });
                            self.queued_prompt = Some(prompt);
                            if let Err(err) = self
                                .send_request("session/set_config_option", params, kind)
                                .await
                            {
                                self.fail_active_turn(err, false).await;
                            }
                            return;
                        }
                    } else {
                        // Agent has no native plan mode; instruct the prompt itself without
                        // altering the persisted DurableEvent::UserMessage.
                        prompt.text = if prompt.text.trim().is_empty() {
                            PLAN_MODE_FALLBACK_INSTRUCTION.to_string()
                        } else {
                            format!("{PLAN_MODE_FALLBACK_INSTRUCTION}\n\n{}", prompt.text)
                        };
                    }
                }
                InteractionMode::Default => {
                    // A session resumed after a restart can still be in the agent's plan mode
                    // with no remembered pre-plan mode; leave it for `default` (or the first
                    // non-plan mode) so a default-mode turn can edit again.
                    if self.pre_plan_mode.is_none()
                        && self
                            .session_modes
                            .current_mode_id
                            .as_deref()
                            .is_some_and(is_acp_plan_mode_id)
                    {
                        let available = &self.session_modes.available_mode_ids;
                        let fallback = match available.iter().find(|id| id.as_str() == "default") {
                            Some(id) => Some(id.clone()),
                            None => available
                                .iter()
                                .find(|id| !is_acp_plan_mode_id(id))
                                .cloned(),
                        };
                        if let Some(mode_id) = fallback {
                            self.pre_plan_mode = Some(PrePlanModeState::SessionMode(mode_id));
                        }
                    }
                    if let Some(previous) = self.pre_plan_mode.take() {
                        match previous {
                            PrePlanModeState::SessionMode(mode_id) => {
                                if self.session_modes.current_mode_id.as_deref()
                                    != Some(mode_id.as_str())
                                {
                                    let kind = OutgoingRpcKind::SetSessionMode {
                                        turn_id: prompt.turn_id.clone(),
                                        mode_id: mode_id.clone(),
                                    };
                                    let params = json!({
                                        "sessionId": session_id,
                                        "modeId": mode_id,
                                    });
                                    self.queued_prompt = Some(prompt);
                                    if let Err(err) =
                                        self.send_request("session/set_mode", params, kind).await
                                    {
                                        self.fail_active_turn(err, false).await;
                                    }
                                    return;
                                }
                            }
                            PrePlanModeState::ConfigOption { config_id, value } => {
                                let requested =
                                    RequestedSetting::Config(AgentConfigValue { config_id, value });
                                if let Some((resolved_id, resolved_value)) =
                                    self.plan_setting_change(&requested)
                                {
                                    let kind = OutgoingRpcKind::SetSessionSetting {
                                        turn_id: prompt.turn_id.clone(),
                                        config_id: resolved_id.clone(),
                                        value: resolved_value.clone(),
                                    };
                                    let params = json!({
                                        "sessionId": session_id,
                                        "configId": resolved_id,
                                        "value": resolved_value,
                                    });
                                    self.queued_prompt = Some(prompt);
                                    if let Err(err) = self
                                        .send_request("session/set_config_option", params, kind)
                                        .await
                                    {
                                        self.fail_active_turn(err, false).await;
                                    }
                                    return;
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut path_only_attachments = Vec::with_capacity(prompt.attachments.len());
        let mut image_blocks = Vec::new();
        for att in &prompt.attachments {
            let mime_lower = att.mime_type.trim().to_ascii_lowercase();
            let is_supported_image = matches!(
                mime_lower.as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            );
            if self.supports_image_prompts
                && is_supported_image
                && att.size_bytes <= MAX_INLINE_IMAGE_BYTES_U64
                && let Some(ref path) = att.path
                && let Ok(bytes) = tokio::fs::read(path).await
                && bytes.len() <= MAX_INLINE_IMAGE_BYTES
            {
                let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                image_blocks.push(json!({
                    "type": "image",
                    "mimeType": att.mime_type,
                    "data": encoded,
                }));
            } else {
                path_only_attachments.push(att.clone());
            }
        }

        let prompt_text = format_prompt_with_attachments(&prompt.text, &path_only_attachments);
        let mut prompt_blocks = Vec::with_capacity(1 + image_blocks.len());
        prompt_blocks.push(json!({ "type": "text", "text": prompt_text }));
        prompt_blocks.extend(image_blocks);

        if let Err(err) = self
            .send_request(
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": prompt_blocks,
                }),
                OutgoingRpcKind::SessionPrompt {
                    turn_id: prompt.turn_id,
                },
            )
            .await
        {
            self.fail_active_turn(err, false).await;
        }
    }

    /// Returns the `(config_id, value)` to send, or `None` when the session lacks
    /// the option, already has the value, or does not offer it as a choice.
    fn plan_setting_change(&self, setting: &RequestedSetting) -> Option<(String, String)> {
        let (option, value) = match setting {
            RequestedSetting::Model(model) => (
                self.session_config
                    .options
                    .iter()
                    .find(|option| option.category.as_deref() == Some("model")),
                model,
            ),
            RequestedSetting::Config(requested) => (
                self.session_config.options.iter().find(|option| {
                    // Legacy agents only expose the synthetic model option.
                    !self.session_config.uses_legacy_set_model && option.id == requested.config_id
                }),
                &requested.value,
            ),
        };
        let Some(option) = option else {
            debug!(
                thread_id = %self.config.thread_id,
                value = %value,
                "ACP session has no matching config option; skipping"
            );
            return None;
        };
        if option.current_value.as_deref() == Some(value.as_str()) {
            return None;
        }
        if !option.choices.iter().any(|choice| &choice.value == value) {
            warn!(
                thread_id = %self.config.thread_id,
                config_id = %option.id,
                value = %value,
                "ignoring value the ACP agent does not offer"
            );
            return None;
        }
        Some((option.id.clone(), value.clone()))
    }

    fn record_applied_setting(&mut self, config_id: &str, value: String, result: &Value) {
        if let Some(items) = result.get("configOptions").and_then(Value::as_array) {
            self.session_config.options = parse_config_options(items);
            return;
        }
        if let Some(option) = self
            .session_config
            .options
            .iter_mut()
            .find(|option: &&mut AgentConfigOption| option.id == config_id)
        {
            option.current_value = Some(value);
        }
    }

    /// Resumes the queued prompt if the setting response belongs to it (the turn
    /// may have been interrupted while the request was outstanding).
    async fn continue_queued_prompt(&mut self, turn_id: &str) {
        if self
            .queued_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.turn_id == turn_id)
        {
            self.send_queued_prompt().await;
        }
    }

    async fn handle_stdout_line(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                debug!(
                    thread_id = %self.config.thread_id,
                    error = %err,
                    "skipping malformed ACP NDJSON line"
                );
                return;
            }
        };

        let has_id = value.get("id").is_some_and(|v| !v.is_null());
        let has_method = value.get("method").and_then(Value::as_str).is_some();

        if has_id && has_method {
            self.handle_agent_request(&value).await;
            return;
        }

        if has_method {
            self.handle_agent_notification(value).await;
            return;
        }

        if has_id {
            self.handle_agent_response(&value).await;
        }
    }

    async fn handle_agent_request(&mut self, msg: &Value) {
        let Some(req_id) = msg.get("id").cloned() else {
            return;
        };
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            return;
        };
        let params = match msg.get("params") {
            Some(p) => p,
            None => &Value::Null,
        };

        if method == "session/request_permission" {
            if let Some(mut turn) = self.active_turn.take() {
                self.flush_pending_inline_warning_as_text(&mut turn).await;
                self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                    .await;
                turn.has_progress = true;
                self.active_turn = Some(turn);
            }
            let tool_call = params.get("toolCall");
            let tool_name = match tool_call
                .and_then(|tc| tc.get("kind").or_else(|| tc.get("title")))
                .and_then(Value::as_str)
            {
                Some(name) => name,
                None => "tool",
            };
            let summary = match tool_call
                .and_then(|tc| tc.get("title"))
                .and_then(Value::as_str)
            {
                Some(title) => title,
                None => "Approve tool execution",
            };
            let (allow_option_id, reject_option_id) = pick_permission_options(params);
            if let Some(turn_id) = self
                .active_turn
                .as_ref()
                .filter(|t| t.interaction_mode == InteractionMode::Plan)
                .map(|t| t.turn_id.clone())
                && is_acp_exit_plan_mode_request(tool_call, params)
            {
                // Intercept ExitPlanMode before approval rules so FullAccess never auto-approves
                // exiting plan mode; reply with the agent's reject option to stay in planning.
                if let Some(markdown) = extract_acp_plan_markdown(tool_call).await {
                    if let Some(turn) = self.active_turn.as_mut() {
                        turn.produced_proposed_plan = true;
                    }
                    self.append_event(
                        Some(&turn_id),
                        DurableEvent::ProposedPlan {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: turn_id.clone(),
                            plan_id: Uuid::new_v4().to_string(),
                            markdown,
                        },
                    )
                    .await;
                }
                self.reply_permission_option(req_id, &reject_option_id)
                    .await;
                return;
            }
            let turn_id = self.active_turn.as_ref().map(|t| t.turn_id.clone());
            let subject = permission_subject(params, &self.config.cwd);
            let verdict = match self
                .store
                .evaluate_approval_rules(&self.config.thread_id, &subject)
                .await
            {
                Ok(verdict) => verdict,
                Err(err) => {
                    warn!(error = %err, "failed to evaluate approval rules; asking the user");
                    RuleVerdict::Ask
                }
            };

            let approval = match self
                .store
                .insert_pending_approval(
                    &self.config.thread_id,
                    turn_id.as_deref(),
                    tool_name,
                    summary,
                    params.clone(),
                    rule_candidate(&subject),
                )
                .await
            {
                Ok(approval) => approval,
                Err(err) => {
                    warn!(error = %err, "failed to persist pending approval; rejecting");
                    self.reply_permission_option(req_id, &reject_option_id)
                        .await;
                    return;
                }
            };
            let approval_id = approval.id.clone();
            let auto_decision = match verdict {
                RuleVerdict::Allow => Some(ApprovalDecision::AllowOnce),
                RuleVerdict::Deny => Some(ApprovalDecision::Deny),
                RuleVerdict::Ask => None,
            };
            let requested = DurableEvent::PermissionRequested {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn_id.clone(),
                approval_id: approval.id,
                tool_name: approval.tool_name,
                summary: approval.summary,
                payload: approval.payload,
                rule_candidate: approval.rule_candidate,
                auto_resolved: auto_decision.is_some().then_some(true),
            };

            // A stored rule settles the request without a card; the timeline still records
            // the request and its outcome.
            if let Some(decision) = auto_decision {
                self.append_event(turn_id.as_deref(), requested).await;
                let (option_id, status) = match decision {
                    ApprovalDecision::Deny => (&reject_option_id, ApprovalStatus::Denied),
                    ApprovalDecision::AllowOnce | ApprovalDecision::AllowProject => {
                        (&allow_option_id, ApprovalStatus::Approved)
                    }
                };
                if let Err(err) = self
                    .store
                    .resolve_pending_approval(&approval_id, decision)
                    .await
                {
                    warn!(error = %err, "failed to record rule-based approval");
                }
                self.reply_permission_option(req_id, option_id).await;
                self.append_event(
                    turn_id.as_deref(),
                    DurableEvent::PermissionResolved {
                        thread_id: self.config.thread_id.clone(),
                        turn_id: turn_id.clone(),
                        approval_id,
                        status,
                        decision: Some(decision),
                    },
                )
                .await;
                return;
            }

            self.pending_permissions.insert(
                approval_id,
                PendingPermissionEntry {
                    jsonrpc_id: req_id,
                    turn_id: turn_id.clone(),
                    allow_option_id,
                    reject_option_id,
                },
            );
            let _ = self
                .store
                .update_thread_status(&self.config.thread_id, ThreadStatus::WaitingApproval, None)
                .await;
            self.append_event(turn_id.as_deref(), requested).await;
            return;
        }

        if method == "elicitation/create"
            && params.get("mode").and_then(Value::as_str) == Some("form")
        {
            if let Some(mut turn) = self.active_turn.take() {
                self.flush_pending_inline_warning_as_text(&mut turn).await;
                self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                    .await;
                turn.has_progress = true;
                self.active_turn = Some(turn);
            }
            let message = match params.get("message").and_then(Value::as_str) {
                Some(text) => text,
                None => "Please provide input.",
            };
            let requested_schema = match params.get("requestedSchema") {
                Some(schema) if !schema.is_null() => schema.clone(),
                _ => json!({ "type": "object", "properties": {} }),
            };
            let turn_id = self.active_turn.as_ref().map(|t| t.turn_id.clone());
            let pending = match self
                .store
                .insert_pending_user_input(
                    &self.config.thread_id,
                    turn_id.as_deref(),
                    message,
                    requested_schema,
                )
                .await
            {
                Ok(pending) => pending,
                Err(err) => {
                    warn!(error = %err, "failed to persist pending user input; cancelling");
                    let _ = self
                        .send_json(&json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": { "action": "cancel" }
                        }))
                        .await;
                    return;
                }
            };
            let request_id = pending.id.clone();
            self.pending_user_inputs.insert(
                request_id.clone(),
                PendingUserInputEntry {
                    jsonrpc_id: req_id,
                    turn_id: turn_id.clone(),
                },
            );
            let _ = self
                .store
                .update_thread_status(&self.config.thread_id, ThreadStatus::WaitingApproval, None)
                .await;
            self.append_event(
                turn_id.as_deref(),
                DurableEvent::UserInputRequested {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn_id.clone(),
                    request_id,
                    message: pending.message,
                    requested_schema: pending.requested_schema,
                },
            )
            .await;
            return;
        }

        // Answer all unknown agent->client JSON-RPC requests cleanly so the agent never deadlocks.
        let _ = self
            .send_json(&json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("Method '{method}' is not implemented by KingsCode")
                }
            }))
            .await;
    }

    /// Answers a `session/request_permission` with one of the agent's offered option IDs.
    async fn reply_permission_option(&mut self, jsonrpc_id: Value, option_id: &str) {
        let _ = self
            .send_json(&json!({
                "jsonrpc": "2.0",
                "id": jsonrpc_id,
                "result": {
                    "outcome": {
                        "outcome": "selected",
                        "optionId": option_id
                    }
                }
            }))
            .await;
    }

    async fn handle_agent_notification(&mut self, mut msg: Value) {
        if msg.get("method").and_then(Value::as_str) == Some("_session/retrying") {
            if let Some(params) = msg.get("params") {
                let matches_session = match (
                    params.get("sessionId").and_then(Value::as_str),
                    self.acp_session_id.as_deref(),
                ) {
                    (Some(sid), Some(current)) => sid == current,
                    _ => true,
                };
                if matches_session && let Some(mut turn) = self.active_turn.take() {
                    let prev_attempt = match turn.active_retry.as_ref() {
                        Some(retry) => retry.attempt,
                        None => 0,
                    };
                    if let Some(notice) = parse_acp_retrying_notification(params, prev_attempt) {
                        let started_at = match turn.active_retry.as_ref() {
                            Some(retry) => retry.started_at,
                            None => Instant::now(),
                        };
                        turn.active_retry = Some(ActiveRetryState {
                            attempt: notice.attempt,
                            max_attempts: notice.max_attempts,
                            message: notice.message.clone(),
                            started_at,
                            is_daemon_managed: false,
                        });
                        self.emit_retry_status(
                            &turn.turn_id,
                            ProviderRetryStatus::Running,
                            notice.message,
                            notice.attempt,
                            notice.max_attempts,
                            notice.retry_delay_ms,
                        )
                        .await;
                    }
                    self.active_turn = Some(turn);
                }
            }
            return;
        }
        if msg.get("method").and_then(Value::as_str) != Some("session/update") {
            debug!(method = ?msg.get("method"), "ignoring unknown ACP notification");
            return;
        }
        // Tracked even between turns or during load replay so later diffs stay accurate.
        if msg
            .pointer("/params/update/sessionUpdate")
            .and_then(Value::as_str)
            == Some("config_option_update")
        {
            if let Some(items) = msg
                .pointer("/params/update/configOptions")
                .and_then(Value::as_array)
            {
                self.session_config = SessionConfig {
                    options: parse_config_options(items),
                    uses_legacy_set_model: false,
                };
            }
            return;
        }
        if msg
            .pointer("/params/update/sessionUpdate")
            .and_then(Value::as_str)
            == Some("current_mode_update")
        {
            if let Some(mode_id) = msg
                .pointer("/params/update/currentModeId")
                .and_then(Value::as_str)
            {
                self.session_modes.current_mode_id = Some(mode_id.to_string());
                if !self.is_replaying_load
                    && let Some(turn) = self.active_turn.as_ref()
                {
                    self.append_event(
                        Some(&turn.turn_id),
                        DurableEvent::ModeChanged {
                            thread_id: self.config.thread_id.clone(),
                            mode_id: mode_id.to_string(),
                        },
                    )
                    .await;
                }
            }
            return;
        }
        if self.is_replaying_load {
            debug!(thread_id = %self.config.thread_id, "suppressing replayed session/load update");
            return;
        }

        let Some(update) = msg.pointer("/params/update") else {
            return;
        };
        let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
            return;
        };

        if kind == "available_commands_update" {
            let commands = parse_available_commands(update);
            let turn_id = self.active_turn.as_ref().map(|t| t.turn_id.as_str());
            self.append_event(
                turn_id,
                DurableEvent::AvailableCommandsUpdated {
                    thread_id: self.config.thread_id.clone(),
                    commands,
                },
            )
            .await;
            return;
        }

        let Some(mut turn) = self.active_turn.take() else {
            debug!(kind = %kind, "ignoring session/update outside active turn");
            return;
        };

        if kind == "tool_call_update" {
            // Owned, so a held update is kept without copying it.
            let update = match msg.pointer_mut("/params/update") {
                Some(update) => update.take(),
                None => Value::Null,
            };
            self.handle_tool_call_update(&mut turn, update).await;
            self.active_turn = Some(turn);
            return;
        }

        match kind {
            "agent_message_chunk" => {
                if let Some(chunk) = extract_chunk_text(update) {
                    if let Some(err_msg) = detect_inline_network_error(&chunk) {
                        if turn.pending_inline_network_error.is_some() {
                            self.flush_pending_inline_warning_as_text(&mut turn).await;
                            self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                                .await;
                        }
                        turn.pending_inline_network_error = Some((chunk, err_msg));
                    } else {
                        self.flush_pending_inline_warning_as_text(&mut turn).await;
                        self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                            .await;
                        turn.has_progress = true;
                        if !turn.thinking_buf.is_empty() {
                            let text = std::mem::take(&mut turn.thinking_buf);
                            let thinking_id = std::mem::replace(
                                &mut turn.thinking_id,
                                Uuid::new_v4().to_string(),
                            );
                            let idx = turn.content_index;
                            turn.content_index += 1;
                            turn.thinking_offset = 0;
                            self.append_event(
                                Some(&turn.turn_id),
                                DurableEvent::ThinkingCompleted {
                                    thread_id: self.config.thread_id.clone(),
                                    turn_id: turn.turn_id.clone(),
                                    message_id: thinking_id,
                                    content_index: idx,
                                    text,
                                },
                            )
                            .await;
                        }
                        let offset = turn.message_offset;
                        let chunk_len = match u64::try_from(chunk.len()) {
                            Ok(len) => len,
                            Err(_) => 0,
                        };
                        turn.message_offset += chunk_len;
                        turn.message_buf.push_str(&chunk);
                        self.store.publish_ephemeral_delta(
                            &self.config.thread_id,
                            EphemeralDelta::TextDelta {
                                thread_id: self.config.thread_id.clone(),
                                turn_id: turn.turn_id.clone(),
                                message_id: turn.message_id.clone(),
                                content_index: turn.content_index,
                                offset,
                                text: chunk,
                            },
                        );
                    }
                }
            }
            "agent_thought_chunk" => {
                if let Some(chunk) = extract_chunk_text(update) {
                    self.flush_pending_inline_warning_as_text(&mut turn).await;
                    self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                        .await;
                    turn.has_progress = true;
                    let offset = turn.thinking_offset;
                    let chunk_len = match u64::try_from(chunk.len()) {
                        Ok(len) => len,
                        Err(_) => 0,
                    };
                    turn.thinking_offset += chunk_len;
                    turn.thinking_buf.push_str(&chunk);
                    self.store.publish_ephemeral_delta(
                        &self.config.thread_id,
                        EphemeralDelta::ThinkingDelta {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: turn.turn_id.clone(),
                            message_id: turn.thinking_id.clone(),
                            content_index: turn.content_index,
                            offset,
                            text: chunk,
                        },
                    );
                }
            }
            "tool_call" => {
                self.flush_pending_inline_warning_as_text(&mut turn).await;
                self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                    .await;
                turn.has_progress = true;
                self.flush_open_buffers(&mut turn).await;
                let call_id = match update.get("toolCallId").and_then(Value::as_str) {
                    Some(id) => id.to_string(),
                    None => Uuid::new_v4().to_string(),
                };
                let title = match update.get("title").and_then(Value::as_str) {
                    Some(t) => t.to_string(),
                    None => "Tool call".to_string(),
                };
                let tool_kind = match update.get("kind").and_then(Value::as_str) {
                    Some(k) => k.to_string(),
                    None => "other".to_string(),
                };
                let raw_input = match update.get("rawInput") {
                    Some(v) => v.clone(),
                    None => json!({}),
                };
                // Claude's ACP adapter tags a subagent's calls with the Task call that runs it.
                let parent_call_id = update
                    .pointer("/_meta/claudeCode/parentToolUseId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_string);
                turn.tool_calls.insert(call_id.clone(), title.clone());
                let started_call_id = call_id.clone();
                self.append_event(
                    Some(&turn.turn_id),
                    DurableEvent::ToolCallStarted {
                        thread_id: self.config.thread_id.clone(),
                        turn_id: turn.turn_id.clone(),
                        call_id,
                        title,
                        tool_kind,
                        raw_input,
                        parent_call_id,
                    },
                )
                .await;
                // The start event has no image field, so images sent with it follow as an update.
                let stored = store_tool_images(
                    &self.store,
                    &self.config.thread_id,
                    collect_acp_update_images(update),
                )
                .await;
                if !stored.refs.is_empty() || !stored.notes.is_empty() {
                    self.append_event(
                        Some(&turn.turn_id),
                        DurableEvent::ToolCallUpdated {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: turn.turn_id.clone(),
                            call_id: started_call_id,
                            status: "in_progress".to_string(),
                            title: None,
                            output: output_with_notes(None, &stored.notes),
                            raw_output: None,
                            images: stored.refs,
                        },
                    )
                    .await;
                }
            }
            "plan" => {
                self.flush_pending_inline_warning_as_text(&mut turn).await;
                self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                    .await;
                turn.has_progress = true;
                let mut entries = Vec::new();
                if let Some(arr) = update.get("entries").and_then(Value::as_array) {
                    for item in arr {
                        let Some(content) = item.get("content").and_then(Value::as_str) else {
                            continue;
                        };
                        let status = match item.get("status").and_then(Value::as_str) {
                            Some(s) => s.to_string(),
                            None => "pending".to_string(),
                        };
                        let priority = item
                            .get("priority")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        entries.push(PlanEntry {
                            content: content.to_string(),
                            priority,
                            status,
                        });
                    }
                }
                self.append_event(
                    Some(&turn.turn_id),
                    DurableEvent::PlanUpdated {
                        thread_id: self.config.thread_id.clone(),
                        turn_id: turn.turn_id.clone(),
                        entries,
                    },
                )
                .await;
            }
            "usage_update" => {
                let used = match update.get("used").and_then(Value::as_u64) {
                    Some(v) => v,
                    None => 0,
                };
                let size = match update.get("size").and_then(Value::as_u64) {
                    Some(v) => v,
                    None => 0,
                };
                let cost_usd = update.pointer("/cost/amount").and_then(Value::as_f64);
                turn.last_context_used = i64::try_from(used).ok();
                turn.last_context_size = if size > 0 {
                    i64::try_from(size).ok()
                } else {
                    None
                };
                turn.last_cost_usd = cost_usd;
                self.append_event(
                    Some(&turn.turn_id),
                    DurableEvent::ContextUsage {
                        thread_id: self.config.thread_id.clone(),
                        turn_id: turn.turn_id.clone(),
                        used,
                        size,
                        cost_usd,
                        // `claude-agent-acp` runs Claude Code, which reads the same window.
                        auto_compact_threshold: crate::claude::claude_auto_compact_threshold(
                            &self.config.env,
                            size,
                        ),
                        breakdown: None,
                    },
                )
                .await;
            }
            "user_message_chunk" | "session_info_update" => {
                debug!(kind = %kind, "received ACP informational update");
            }
            other => {
                debug!(kind = %other, raw = %update, "skipping unknown ACP sessionUpdate variant");
            }
        }

        self.active_turn = Some(turn);
    }

    /// Records an ACP `tool_call_update`. In-progress updates are throttled by
    /// [`HeldToolUpdates`] before anything is extracted from them, so an update replaced while
    /// held is never serialized or copied; persisted ones carry the same content as before.
    async fn handle_tool_call_update(&mut self, turn: &mut ActiveTurnState, update: Value) {
        self.flush_pending_inline_warning_as_text(turn).await;
        self.resolve_active_retry(turn, ProviderRetryStatus::Completed)
            .await;
        turn.has_progress = true;
        let call_id = match update.get("toolCallId").and_then(Value::as_str) {
            Some(id) => id.to_string(),
            None => Uuid::new_v4().to_string(),
        };
        let status = match update.get("status").and_then(Value::as_str) {
            Some(s) => s.to_string(),
            None => "in_progress".to_string(),
        };
        let title = update
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string);
        let finished = is_finished_tool_status(&status);
        // Image refs are only in the update that carried them, so it is never held (and
        // replaced by a later one).
        let persist_now = !finished && !collect_acp_update_images(&update).is_empty();
        let pending = PendingToolUpdate {
            call_id: call_id.clone(),
            status,
            title,
            update,
        };
        if finished {
            // The held update goes first: a final event without output keeps the output the
            // client last saw.
            if let Some(held) = turn.held_tool_updates.take_for_finish(&call_id) {
                let event = self.tool_update_event(&turn.turn_id, held).await;
                self.append_event(Some(&turn.turn_id), event).await;
            }
            let event = self.tool_update_event(&turn.turn_id, pending).await;
            self.append_event(Some(&turn.turn_id), event).await;
            return;
        }
        if let Some(pending) =
            turn.held_tool_updates
                .offer(&call_id, pending, Instant::now(), persist_now)
        {
            let event = self.tool_update_event(&turn.turn_id, pending).await;
            self.append_event(Some(&turn.turn_id), event).await;
        }
    }

    /// The durable event for a tool update about to be persisted: its images go to blobs and
    /// out of the raw output; a result that is only an image has no text worth pretty-printing
    /// from its raw output.
    async fn tool_update_event(&self, turn_id: &str, pending: PendingToolUpdate) -> DurableEvent {
        let PendingToolUpdate {
            call_id,
            status,
            title,
            mut update,
        } = pending;
        let found = collect_acp_update_images(&update);
        let has_images = !found.is_empty();
        let stored = store_tool_images(&self.store, &self.config.thread_id, found).await;
        // Taken rather than cloned: `update` is owned and only its `content` is read below.
        let mut raw_output = update.get_mut("rawOutput").map(Value::take);
        if let Some(raw_output) = raw_output.as_mut() {
            strip_image_data(raw_output);
        }
        let output = output_with_notes(
            extract_tool_output_text(
                &update,
                if has_images {
                    None
                } else {
                    raw_output.as_ref()
                },
            ),
            &stored.notes,
        );
        let images = stored.refs;
        if is_finished_tool_status(&status) {
            DurableEvent::ToolCallFinished {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn_id.to_string(),
                call_id,
                status,
                output,
                raw_output,
                images,
            }
        } else {
            DurableEvent::ToolCallUpdated {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn_id.to_string(),
                call_id,
                status,
                title,
                output,
                raw_output,
                images,
            }
        }
    }

    /// The `mcpServers` list for `session/new|load|resume`: KingsCode's own server, over HTTP
    /// when the agent advertised HTTP MCP support and through the stdio bridge otherwise. The
    /// agent's own configured servers are untouched; this list only adds ours. The lease goes on
    /// the process so the token ends with it.
    async fn kingscode_mcp_servers(&mut self) -> Value {
        let Some(provider) = self.mcp_provider.as_ref() else {
            return json!([]);
        };
        let Some((lease, server)) = lease_for_acp(
            provider,
            &self.config.thread_id,
            &self.config.provider_agent_id,
            self.supports_mcp_http,
        )
        .await
        else {
            return json!([]);
        };
        match self.process.as_mut() {
            Some(process) => {
                process.mcp_lease = Some(lease);
                json!([server])
            }
            // No process to hold the lease: dropping it revokes the token again.
            None => json!([]),
        }
    }

    /// Resumes, loads or creates the ACP session once the agent is initialized (and
    /// authenticated, when its config asks for that).
    async fn open_session(&mut self) {
        let existing_sid = self.config.existing_session_id.clone();
        let cwd_str = self.config.cwd.to_string_lossy().into_owned();
        let mcp_servers = self.kingscode_mcp_servers().await;
        if let Some(sid) = existing_sid {
            if self.supports_resume {
                if let Err(err) = self
                    .send_request(
                        "session/resume",
                        json!({ "sessionId": sid, "cwd": cwd_str, "mcpServers": mcp_servers }),
                        OutgoingRpcKind::SessionResume { session_id: sid },
                    )
                    .await
                {
                    self.fail_active_turn(err, false).await;
                }
                return;
            }
            if self.supports_load {
                self.is_replaying_load = true;
                if let Err(err) = self
                    .send_request(
                        "session/load",
                        json!({ "sessionId": sid, "cwd": cwd_str, "mcpServers": mcp_servers }),
                        OutgoingRpcKind::SessionLoad { session_id: sid },
                    )
                    .await
                {
                    self.is_replaying_load = false;
                    self.fail_active_turn(err, false).await;
                }
                return;
            }
        }

        if let Err(err) = self
            .send_request(
                "session/new",
                json!({ "cwd": cwd_str, "mcpServers": mcp_servers }),
                OutgoingRpcKind::SessionNew,
            )
            .await
        {
            self.fail_active_turn(err, false).await;
        }
    }

    async fn handle_agent_response(&mut self, msg: &Value) {
        let Some(id_val) = msg.get("id") else {
            return;
        };
        let Some(id_key) = jsonrpc_id_key(id_val) else {
            return;
        };
        let Some(kind) = self.outgoing_requests.remove(&id_key) else {
            return;
        };

        if let Some(error_obj) = msg.get("error") {
            if let OutgoingRpcKind::SetSessionSetting {
                turn_id,
                config_id,
                value,
            } = &kind
            {
                warn!(
                    thread_id = %self.config.thread_id,
                    config_id = %config_id,
                    value = %value,
                    error = %error_obj,
                    "ACP agent rejected a session setting; continuing with the prompt"
                );
                self.continue_queued_prompt(turn_id).await;
                return;
            }
            if let OutgoingRpcKind::SetSessionMode { turn_id, mode_id } = &kind {
                warn!(
                    thread_id = %self.config.thread_id,
                    mode_id = %mode_id,
                    error = %error_obj,
                    "ACP agent rejected session/set_mode; continuing with the prompt"
                );
                self.continue_queued_prompt(turn_id).await;
                return;
            }
            self.is_replaying_load = false;
            let code = match error_obj.get("code").and_then(Value::as_i64) {
                Some(c) => c,
                None => -1,
            };
            let message = match error_obj.get("message").and_then(Value::as_str) {
                Some(m) => m.to_string(),
                None => "ACP request failed".to_string(),
            };
            let data_message = error_obj
                .pointer("/data/message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let best_message = match data_message {
                Some(detail) if !message.contains(detail) => format!("{message}: {detail}"),
                Some(detail) => detail.to_string(),
                None => message.clone(),
            };
            // A turn the account's usage limit stopped: Codex's error carries no reset time, so
            // its session files supply it.
            if matches!(kind, OutgoingRpcKind::SessionPrompt { .. })
                && let Some(limit) =
                    acp_error_usage_limit(&message, error_obj.get("data"), now_epoch_ms())
            {
                let reset_at_ms = match limit.reset_at_ms {
                    Some(reset_at_ms) => Some(reset_at_ms),
                    None => {
                        codex_reset_fallback_ms(
                            &self.config.command,
                            &self.config.env,
                            now_epoch_ms(),
                        )
                        .await
                    }
                };
                self.fail_active_turn_with(
                    limit.message,
                    false,
                    Some(TurnFailureClass::UsageLimit),
                    reset_at_ms,
                )
                .await;
                return;
            }
            if matches!(kind, OutgoingRpcKind::SessionPrompt { .. })
                && code != -32000
                && self.interrupt_deadline.is_none()
                && is_transient_network_error(&best_message)
            {
                if let Some(mut turn) = self.active_turn.take() {
                    turn.pending_inline_network_error = None;
                    self.flush_open_buffers(&mut turn).await;
                    self.active_turn = Some(turn);
                }
                if self
                    .schedule_network_retry(best_message.clone(), false)
                    .await
                {
                    return;
                }
                self.fail_active_turn(best_message, false).await;
                return;
            }
            if !matches!(kind, OutgoingRpcKind::SessionPrompt { .. })
                && !matches!(kind, OutgoingRpcKind::Authenticate)
                && code != -32000
                && self.interrupt_deadline.is_none()
                && is_transient_network_error(&best_message)
            {
                self.shutdown_process(false).await;
                if self
                    .schedule_network_retry(best_message.clone(), true)
                    .await
                {
                    return;
                }
                self.fail_active_turn(best_message, false).await;
                return;
            }
            // A rejected `authenticate` means the configured sign-in did not work either.
            let auth_required = code == -32000 || matches!(kind, OutgoingRpcKind::Authenticate);
            self.fail_active_turn(best_message, auth_required).await;
            // A failed handshake leaves a process with no session; stop it so the
            // next turn (for example after signing in) starts fresh.
            if !matches!(kind, OutgoingRpcKind::SessionPrompt { .. }) {
                self.shutdown_process(false).await;
            }
            return;
        }

        let result = match msg.get("result") {
            Some(res) => res,
            None => &Value::Null,
        };

        match kind {
            OutgoingRpcKind::Initialize => {
                self.supports_load = result
                    .pointer("/agentCapabilities/loadSession")
                    .and_then(Value::as_bool)
                    == Some(true);
                self.supports_resume = result
                    .pointer("/agentCapabilities/sessionCapabilities/resume")
                    .is_some();
                self.supports_image_prompts = result
                    .pointer("/agentCapabilities/promptCapabilities/image")
                    .and_then(Value::as_bool)
                    == Some(true);
                self.supports_mcp_http = result
                    .pointer("/agentCapabilities/mcpCapabilities/http")
                    .and_then(Value::as_bool)
                    == Some(true);

                if let Some(method_id) = eager_auth_method(&self.config.env) {
                    if let Err(err) = self
                        .send_request(
                            "authenticate",
                            json!({ "methodId": method_id }),
                            OutgoingRpcKind::Authenticate,
                        )
                        .await
                    {
                        self.fail_active_turn(err, false).await;
                    }
                    return;
                }
                self.open_session().await;
            }
            OutgoingRpcKind::Authenticate => {
                self.open_session().await;
            }
            OutgoingRpcKind::SessionNew => {
                let Some(sid) = result.get("sessionId").and_then(Value::as_str) else {
                    self.fail_active_turn(
                        "ACP session/new did not return sessionId".to_string(),
                        false,
                    )
                    .await;
                    return;
                };
                self.on_session_ready(sid.to_string(), result).await;
            }
            OutgoingRpcKind::SessionResume { session_id } => {
                let sid = match result.get("sessionId").and_then(Value::as_str) {
                    Some(s) => s.to_string(),
                    None => session_id,
                };
                self.on_session_ready(sid, result).await;
            }
            OutgoingRpcKind::SessionLoad { session_id } => {
                self.is_replaying_load = false;
                let sid = match result.get("sessionId").and_then(Value::as_str) {
                    Some(s) => s.to_string(),
                    None => session_id,
                };
                self.on_session_ready(sid, result).await;
            }
            OutgoingRpcKind::SessionPrompt { turn_id } => {
                let stop_reason = match result.get("stopReason").and_then(Value::as_str) {
                    Some(s) => s.to_string(),
                    None => "end_turn".to_string(),
                };
                let was_interrupting = self.interrupt_deadline.take().is_some();
                self.cancel_all_pending_permissions().await;
                self.cancel_all_pending_user_inputs().await;

                if self
                    .active_turn
                    .as_ref()
                    .is_some_and(|turn| turn.turn_id == turn_id)
                    && let Some(mut turn) = self.active_turn.take()
                {
                    if stop_reason == "cancelled" || was_interrupting {
                        self.pending_retry = None;
                        self.flush_pending_inline_warning_as_text(&mut turn).await;
                        self.resolve_active_retry(&mut turn, ProviderRetryStatus::Interrupted)
                            .await;
                        self.flush_open_buffers(&mut turn).await;
                        self.capture_post_checkpoint(&mut turn).await;
                        let finished_at_ms = now_epoch_ms();
                        let _ = self
                            .store
                            .finish_turn(
                                &turn.turn_id,
                                TurnStatus::Interrupted,
                                turn.last_context_used,
                                turn.last_context_size,
                                turn.last_cost_usd,
                            )
                            .await;
                        let _ = self
                            .store
                            .update_thread_status(&self.config.thread_id, ThreadStatus::Idle, None)
                            .await;
                        self.decrement_active_turns();
                        self.append_event(
                            Some(&turn.turn_id),
                            DurableEvent::TurnInterrupted {
                                thread_id: self.config.thread_id.clone(),
                                turn_id: turn.turn_id.clone(),
                                reason: "cancelled".to_string(),
                                finished_at_ms,
                            },
                        )
                        .await;
                        self.notify_turn_ended(TurnOutcome::Interrupted);
                    } else if stop_reason == "error" {
                        let explicit_err = result
                            .get("error")
                            .and_then(|v| {
                                v.as_str()
                                    .or_else(|| v.get("message").and_then(Value::as_str))
                            })
                            .or_else(|| result.get("message").and_then(Value::as_str))
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let err_message = match explicit_err {
                            Some(msg) => {
                                turn.pending_inline_network_error = None;
                                msg
                            }
                            None => match turn.pending_inline_network_error.take() {
                                Some((_, err)) => err,
                                None => {
                                    match split_trailing_inline_network_error(&turn.message_buf) {
                                        Some((prefix, err)) => {
                                            let trimmed = prefix.trim_end();
                                            if trimmed.trim().is_empty() {
                                                turn.message_buf.clear();
                                            } else {
                                                turn.message_buf = trimmed.to_string();
                                            }
                                            err
                                        }
                                        None => "ACP prompt ended with error".to_string(),
                                    }
                                }
                            },
                        };
                        if let Some(limit) =
                            acp_error_usage_limit(&err_message, result.get("error"), now_epoch_ms())
                        {
                            self.active_turn = Some(turn);
                            self.fail_active_turn_with(
                                limit.message,
                                false,
                                Some(TurnFailureClass::UsageLimit),
                                limit.reset_at_ms,
                            )
                            .await;
                            return;
                        }
                        if is_transient_network_error(&err_message) {
                            self.flush_open_buffers(&mut turn).await;
                            self.active_turn = Some(turn);
                            if self
                                .schedule_network_retry(err_message.clone(), false)
                                .await
                            {
                                return;
                            }
                        } else {
                            self.active_turn = Some(turn);
                        }
                        self.fail_active_turn(err_message, false).await;
                    } else {
                        let inline_error = match turn.pending_inline_network_error.take() {
                            Some((_, err)) => {
                                let trimmed = turn.message_buf.trim_end();
                                if trimmed.trim().is_empty() {
                                    turn.message_buf.clear();
                                } else {
                                    turn.message_buf = trimmed.to_string();
                                }
                                Some(err)
                            }
                            None => match split_trailing_inline_network_error(&turn.message_buf) {
                                Some((prefix, err)) => {
                                    let trimmed = prefix.trim_end();
                                    if trimmed.trim().is_empty() {
                                        turn.message_buf.clear();
                                    } else {
                                        turn.message_buf = trimmed.to_string();
                                    }
                                    Some(err)
                                }
                                None => None,
                            },
                        };
                        if let Some(err_msg) = inline_error {
                            self.flush_open_buffers(&mut turn).await;
                            self.active_turn = Some(turn);
                            if self.schedule_network_retry(err_msg.clone(), false).await {
                                return;
                            }
                            self.fail_active_turn(err_msg, false).await;
                            return;
                        }
                        self.pending_retry = None;
                        self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                            .await;
                        self.flush_open_buffers(&mut turn).await;
                        self.capture_post_checkpoint(&mut turn).await;
                        let finished_at_ms = now_epoch_ms();
                        if turn.interaction_mode == InteractionMode::Plan
                            && !turn.produced_proposed_plan
                            && let Some(markdown) = turn.last_assistant_message.take()
                            && !markdown.trim().is_empty()
                        {
                            self.append_event(
                                Some(&turn.turn_id),
                                DurableEvent::ProposedPlan {
                                    thread_id: self.config.thread_id.clone(),
                                    turn_id: turn.turn_id.clone(),
                                    plan_id: Uuid::new_v4().to_string(),
                                    markdown,
                                },
                            )
                            .await;
                        }
                        let _ = self
                            .store
                            .finish_turn(
                                &turn.turn_id,
                                TurnStatus::Completed,
                                turn.last_context_used,
                                turn.last_context_size,
                                turn.last_cost_usd,
                            )
                            .await;
                        let _ = self
                            .store
                            .update_thread_status(&self.config.thread_id, ThreadStatus::Idle, None)
                            .await;
                        self.decrement_active_turns();
                        self.append_event(
                            Some(&turn.turn_id),
                            DurableEvent::TurnCompleted {
                                thread_id: self.config.thread_id.clone(),
                                turn_id: turn.turn_id.clone(),
                                stop_reason,
                                finished_at_ms,
                            },
                        )
                        .await;
                        self.notify_turn_ended(TurnOutcome::Completed);
                    }
                }
            }
            OutgoingRpcKind::SetSessionSetting {
                turn_id,
                config_id,
                value,
            } => {
                self.record_applied_setting(&config_id, value, result);
                self.continue_queued_prompt(&turn_id).await;
            }
            OutgoingRpcKind::SetSessionMode { turn_id, mode_id } => {
                self.session_modes.current_mode_id = Some(mode_id);
                self.continue_queued_prompt(&turn_id).await;
            }
        }
    }

    async fn on_session_ready(&mut self, session_id: String, result: &Value) {
        self.acp_session_id = Some(session_id.clone());
        self.config.existing_session_id = Some(session_id.clone());
        self.session_config = parse_session_config(result);
        self.session_modes = parse_session_modes(result);
        let _ = self
            .store
            .update_thread_provider_session_id(&self.config.thread_id, &session_id)
            .await;

        self.send_queued_prompt().await;
    }

    async fn handle_command(&mut self, cmd: SessionCommand) -> Option<oneshot::Sender<()>> {
        match cmd {
            SessionCommand::SendPrompt {
                turn_id,
                text,
                attachments,
                model,
                config_values,
                interaction_mode,
                pre_commit_sha,
            } => {
                // Turns only name a model when it changes, so every prompt that spawns a fresh
                // process (initial start, resume after eviction, or crash respawn) carries the
                // thread's latest chosen model; live processes already have it applied.
                if let Some(ref requested) = model {
                    self.desired_model = Some(requested.clone());
                }
                let model = match model {
                    Some(requested) => Some(requested),
                    None if self.process.is_none() => self.desired_model.clone(),
                    None => None,
                };
                let pending_settings = model
                    .iter()
                    .cloned()
                    .map(RequestedSetting::Model)
                    .chain(config_values.iter().cloned().map(RequestedSetting::Config))
                    .collect();
                self.start_or_send_prompt(QueuedPrompt {
                    turn_id,
                    pre_commit_sha,
                    text,
                    attachments,
                    requested_model: model,
                    requested_config_values: config_values,
                    interaction_mode,
                    pending_settings,
                    interaction_mode_applied: false,
                })
                .await;
                None
            }
            SessionCommand::RespondPermission {
                approval_id,
                decision,
            } => {
                if let Some(entry) = self.pending_permissions.remove(&approval_id) {
                    let option_id = match decision {
                        ApprovalDecision::AllowOnce | ApprovalDecision::AllowProject => {
                            entry.allow_option_id
                        }
                        ApprovalDecision::Deny => entry.reject_option_id,
                    };
                    self.reply_permission_option(entry.jsonrpc_id, &option_id)
                        .await;
                    let status = match decision {
                        ApprovalDecision::AllowOnce | ApprovalDecision::AllowProject => {
                            ApprovalStatus::Approved
                        }
                        ApprovalDecision::Deny => ApprovalStatus::Denied,
                    };
                    if self.pending_permissions.is_empty()
                        && self.pending_user_inputs.is_empty()
                        && self.active_turn.is_some()
                    {
                        let _ = self
                            .store
                            .update_thread_status(
                                &self.config.thread_id,
                                ThreadStatus::Running,
                                None,
                            )
                            .await;
                    }
                    self.append_event(
                        entry.turn_id.as_deref(),
                        DurableEvent::PermissionResolved {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: entry.turn_id.clone(),
                            approval_id,
                            status,
                            decision: Some(decision),
                        },
                    )
                    .await;
                }
                None
            }
            SessionCommand::RespondUserInput {
                request_id,
                action,
                content,
            } => {
                if let Some(entry) = self.pending_user_inputs.remove(&request_id) {
                    let (reply_payload, status, resolved_content) = match action {
                        UserInputAction::Accept => {
                            let reply_content = match content {
                                Some(val) if val.is_object() => val,
                                _ => json!({}),
                            };
                            (
                                json!({
                                    "action": "accept",
                                    "content": reply_content,
                                }),
                                UserInputStatus::Answered,
                                Some(reply_content),
                            )
                        }
                        UserInputAction::Decline => (
                            json!({
                                "action": "decline",
                            }),
                            UserInputStatus::Declined,
                            None,
                        ),
                    };
                    let _ = self
                        .send_json(&json!({
                            "jsonrpc": "2.0",
                            "id": entry.jsonrpc_id,
                            "result": reply_payload,
                        }))
                        .await;
                    if self.pending_permissions.is_empty()
                        && self.pending_user_inputs.is_empty()
                        && self.active_turn.is_some()
                    {
                        let _ = self
                            .store
                            .update_thread_status(
                                &self.config.thread_id,
                                ThreadStatus::Running,
                                None,
                            )
                            .await;
                    }
                    self.append_event(
                        entry.turn_id.as_deref(),
                        DurableEvent::UserInputResolved {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: entry.turn_id.clone(),
                            request_id,
                            status,
                            content: resolved_content,
                        },
                    )
                    .await;
                }
                None
            }
            SessionCommand::Interrupt => {
                self.cancel_all_pending_permissions().await;
                self.cancel_all_pending_user_inputs().await;
                let was_waiting_retry = self.pending_retry.take().is_some();
                if !was_waiting_retry && let Some(ref session_id) = self.acp_session_id {
                    let _ = self
                        .send_json(&json!({
                            "jsonrpc": "2.0",
                            "method": "session/cancel",
                            "params": { "sessionId": session_id }
                        }))
                        .await;
                }
                if was_waiting_retry
                    || (self.acp_session_id.is_some() && self.queued_prompt.is_some())
                {
                    // Either waiting on a network retry timer or on a setting change, so no
                    // prompt is running on the agent to answer `session/cancel`.
                    self.interrupt_active_turn("cancelled").await;
                } else if self.active_turn.is_some() {
                    self.interrupt_deadline = Some(Instant::now() + INTERRUPT_GRACE);
                }
                None
            }
            SessionCommand::MidTurnInput { reply, .. } => {
                warn!(
                    thread_id = %self.config.thread_id,
                    "ACP sessions cannot take input mid-turn; rejecting it"
                );
                let _ = reply.send(false);
                None
            }
            SessionCommand::RespondSecret { reply, .. } => {
                let _ = reply.send(Err(SecretReplyError::NotFound));
                None
            }
            SessionCommand::Shutdown { reply } => Some(reply),
            SessionCommand::ReportIdleState { reply } => {
                let _ = reply.send(SessionIdleState {
                    busy: self.active_turn.is_some()
                        || self.queued_prompt.is_some()
                        || self.pending_retry.is_some()
                        || self.interrupt_deadline.is_some()
                        || !self.pending_permissions.is_empty()
                        || !self.pending_user_inputs.is_empty(),
                    has_process: self.process.is_some(),
                    can_resume: self.acp_session_id.is_some()
                        && (self.supports_resume || self.supports_load),
                });
                None
            }
        }
    }

    async fn close_open_tool_calls(&self) {
        if let Err(err) = self
            .store
            .close_open_tool_calls(&self.config.thread_id, "interrupted")
            .await
        {
            warn!(
                thread_id = %self.config.thread_id,
                error = %err,
                "failed to close open tool calls on ACP session shutdown"
            );
        }
    }

    async fn shutdown_process(&mut self, cancel_running: bool) {
        if cancel_running {
            self.pending_retry = None;
            self.cancel_all_pending_permissions().await;
            self.cancel_all_pending_user_inputs().await;
            if let Some(ref session_id) = self.acp_session_id {
                let _ = self
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "method": "session/cancel",
                        "params": { "sessionId": session_id }
                    }))
                    .await;
            }
        }

        let Some(mut proc_state) = self.process.take() else {
            if cancel_running && self.active_turn.is_some() {
                self.interrupt_active_turn("shutdown").await;
            }
            self.close_open_tool_calls().await;
            return;
        };

        let exit_code = proc_state.terminate(&self.store).await;

        self.acp_session_id = None;
        self.outgoing_requests.clear();
        self.session_config = SessionConfig::default();
        self.session_modes = SessionModes::default();
        self.pre_plan_mode = None;
        let stderr_tail = proc_state.stderr_tail.lock().clone();
        if cancel_running && self.active_turn.is_some() {
            self.interrupt_active_turn("shutdown").await;
        }
        // Any tool calls this process left running can never finish once it exits.
        self.close_open_tool_calls().await;
        self.append_event(
            None,
            DurableEvent::SessionExited {
                thread_id: self.config.thread_id.clone(),
                code: exit_code,
                stderr_tail,
            },
        )
        .await;
    }

    async fn run(mut self, mut cmd_rx: mpsc::Receiver<SessionCommand>) {
        loop {
            let sleep_until = self.interrupt_deadline;
            let pending_retry_deadline = self.pending_retry.as_ref().map(|retry| retry.deadline);
            let has_process = self.process.is_some();
            let held_tool_updates_due_at = self
                .active_turn
                .as_ref()
                .and_then(|turn| turn.held_tool_updates.next_due_at());

            tokio::select! {
                cmd_opt = cmd_rx.recv() => {
                    let Some(cmd) = cmd_opt else {
                        self.shutdown_process(self.active_turn.is_some()).await;
                        break;
                    };
                    if let Some(reply) = self.handle_command(cmd).await {
                        self.shutdown_process(self.active_turn.is_some()).await;
                        let _ = reply.send(());
                        break;
                    }
                }
                line_opt = async {
                    match self.process.as_mut() {
                        Some(proc_state) => proc_state.stdout_rx.recv().await,
                        None => std::future::pending().await,
                    }
                }, if has_process => {
                    match line_opt {
                        Some(Ok(line)) => {
                            self.handle_stdout_line(&line).await;
                        }
                        Some(Err(err)) => {
                            warn!(thread_id = %self.config.thread_id, error = %err, "ACP stdout stream error");
                            self.cancel_all_pending_permissions().await;
                            self.cancel_all_pending_user_inputs().await;
                            self.fail_active_turn(err, false).await;
                            self.shutdown_process(false).await;
                        }
                        None => {
                            // stdout closed (process exited).
                            self.cancel_all_pending_permissions().await;
                            self.cancel_all_pending_user_inputs().await;
                            let stderr_tail = match self.process.as_ref() {
                                Some(proc_state) => proc_state.stderr_tail.lock().clone(),
                                None => String::new(),
                            };
                            if let Some(ref mut pending) = self.pending_retry {
                                pending.needs_respawn = true;
                                self.shutdown_process(false).await;
                            } else if let Some(mut turn) = self.active_turn.take() {
                                if self.interrupt_deadline.is_some() {
                                    self.active_turn = Some(turn);
                                    self.interrupt_active_turn("process exited during interrupt").await;
                                    self.shutdown_process(false).await;
                                } else {
                                    self.flush_open_buffers(&mut turn).await;
                                    let can_retry = is_transient_network_error(&stderr_tail)
                                        && (!turn.has_progress
                                            || (self.config.existing_session_id.is_some()
                                                && (self.supports_resume || self.supports_load)));
                                    self.active_turn = Some(turn);
                                    self.shutdown_process(false).await;
                                    if !(can_retry
                                        && self.schedule_network_retry(stderr_tail.clone(), true).await)
                                    {
                                        let trimmed_stderr = stderr_tail.trim();
                                        let message = if trimmed_stderr.is_empty() {
                                            "ACP agent exited unexpectedly".to_string()
                                        } else {
                                            format!("ACP agent exited unexpectedly: {trimmed_stderr}")
                                        };
                                        self.fail_active_turn(message, false).await;
                                    }
                                }
                            } else {
                                self.shutdown_process(false).await;
                            }
                        }
                    }
                }
                _ = async {
                    match sleep_until {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                }, if sleep_until.is_some() => {
                    self.interrupt_deadline = None;
                    if self.active_turn.is_some() {
                        warn!(thread_id = %self.config.thread_id, "ACP interrupt timed out; escalating process group kill");
                        self.shutdown_process(true).await;
                    }
                }
                _ = async {
                    match pending_retry_deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                }, if pending_retry_deadline.is_some() => {
                    self.execute_pending_retry().await;
                }
                _ = async {
                    match held_tool_updates_due_at {
                        Some(due_at) => tokio::time::sleep_until(due_at).await,
                        None => std::future::pending().await,
                    }
                }, if held_tool_updates_due_at.is_some() => {
                    if let Some(mut turn) = self.active_turn.take() {
                        self.persist_held_tool_updates(&mut turn, Some(Instant::now())).await;
                        self.active_turn = Some(turn);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod held_tool_update_tests {
    use super::*;

    fn pending(call_id: &str, title: Option<&str>, output: &str) -> PendingToolUpdate {
        PendingToolUpdate {
            call_id: call_id.to_string(),
            status: "in_progress".to_string(),
            title: title.map(str::to_string),
            update: json!({ "toolCallId": call_id, "rawOutput": { "output": output } }),
        }
    }

    #[test]
    fn held_raw_updates_keep_only_the_latest_and_the_held_title() {
        let mut held: HeldToolUpdates<PendingToolUpdate> = HeldToolUpdates::default();
        let start = Instant::now();
        let first = held.offer("call", pending("call", None, "a"), start, false);
        assert!(first.is_some(), "the first update persists right away");
        let within = start + Duration::from_millis(100);
        assert!(
            held.offer("call", pending("call", Some("ls"), "ab"), within, false)
                .is_none()
        );
        assert!(
            held.offer("call", pending("call", None, "abc"), within, false)
                .is_none()
        );
        let due = held.take_due(Some(start + TOOL_UPDATE_PERSIST_INTERVAL));
        assert_eq!(due.len(), 1);
        let Some(latest) = due.first() else {
            panic!("expected a due update");
        };
        // The replaced updates were dropped untouched; the latest carries the earlier title.
        assert_eq!(latest.title.as_deref(), Some("ls"));
        assert_eq!(
            latest.update.pointer("/rawOutput/output"),
            Some(&json!("abc"))
        );
    }

    #[test]
    fn oversized_read_buffers_are_released_but_keep_pending_bytes() {
        let mut small = tokio_util::bytes::BytesMut::with_capacity(8 * 1024);
        small.extend_from_slice(b"partial");
        release_oversized_read_buffer(&mut small, 100);
        assert_eq!(small.capacity(), 8 * 1024, "small buffers are left alone");

        let mut big = tokio_util::bytes::BytesMut::with_capacity(4 * 1024 * 1024);
        big.extend_from_slice(b"{\"next\":");
        release_oversized_read_buffer(&mut big, 10);
        assert_eq!(big.as_ref(), b"{\"next\":");
        assert!(big.capacity() < NDJSON_READ_BUFFER_RETAIN_BYTES);

        // A big line was framed even though the remaining handle looks small.
        let mut after_big_line = tokio_util::bytes::BytesMut::with_capacity(64);
        after_big_line.extend_from_slice(b"x");
        release_oversized_read_buffer(&mut after_big_line, 3 * 1024 * 1024);
        assert_eq!(after_big_line.as_ref(), b"x");
    }

    fn update(call_id: &str, title: Option<&str>, output: &str) -> DurableEvent {
        DurableEvent::ToolCallUpdated {
            thread_id: "thread".to_string(),
            turn_id: "turn".to_string(),
            call_id: call_id.to_string(),
            status: "in_progress".to_string(),
            title: title.map(str::to_string),
            output: Some(output.to_string()),
            raw_output: None,
            images: Vec::new(),
        }
    }

    fn output_of(event: &DurableEvent) -> Option<&str> {
        match event {
            DurableEvent::ToolCallUpdated { output, .. } => output.as_deref(),
            _ => None,
        }
    }

    fn title_of(event: &DurableEvent) -> Option<&str> {
        match event {
            DurableEvent::ToolCallUpdated { title, .. } => title.as_deref(),
            _ => None,
        }
    }

    #[test]
    fn holds_updates_within_the_interval_and_keeps_only_the_latest() {
        let mut held = HeldToolUpdates::default();
        let start = Instant::now();

        let first = held.offer("call", update("call", None, "a"), start, false);
        assert_eq!(first.as_ref().and_then(output_of), Some("a"));

        let later = start + Duration::from_millis(100);
        assert!(
            held.offer(
                "call",
                update("call", Some("cargo build"), "ab"),
                later,
                false
            )
            .is_none()
        );
        assert!(
            held.offer("call", update("call", None, "abc"), later, false)
                .is_none()
        );
        assert_eq!(
            held.next_due_at(),
            Some(start + TOOL_UPDATE_PERSIST_INTERVAL)
        );

        // Not due yet, then due: only the latest is persisted, with the skipped update's title.
        assert!(held.take_due(Some(later)).is_empty());
        let due = held.take_due(Some(start + TOOL_UPDATE_PERSIST_INTERVAL));
        assert_eq!(due.len(), 1);
        assert_eq!(due.first().and_then(output_of), Some("abc"));
        assert_eq!(due.first().and_then(title_of), Some("cargo build"));
        assert!(held.next_due_at().is_none());
    }

    #[test]
    fn persist_now_and_finish_release_the_held_update() {
        let mut held = HeldToolUpdates::default();
        let start = Instant::now();
        let later = start + Duration::from_millis(10);

        assert!(
            held.offer("call", update("call", None, "a"), start, false)
                .is_some()
        );
        assert!(
            held.offer("call", update("call", None, "ab"), later, false)
                .is_none()
        );
        let forced = held.offer("call", update("call", None, "abc"), later, true);
        assert_eq!(forced.as_ref().and_then(output_of), Some("abc"));
        assert!(held.next_due_at().is_none());

        assert!(
            held.offer("call", update("call", None, "abcd"), later, false)
                .is_none()
        );
        let before_finish = held.take_for_finish("call");
        assert_eq!(before_finish.as_ref().and_then(output_of), Some("abcd"));
        // After finishing, a new update for the call is not throttled.
        assert!(
            held.offer("call", update("call", None, "x"), later, false)
                .is_some()
        );
    }

    #[test]
    fn flushing_without_a_time_releases_every_held_update() {
        let mut held = HeldToolUpdates::default();
        let start = Instant::now();
        let later = start + Duration::from_millis(10);
        for call_id in ["one", "two"] {
            assert!(
                held.offer(call_id, update(call_id, None, "a"), start, false)
                    .is_some()
            );
            assert!(
                held.offer(call_id, update(call_id, None, "ab"), later, false)
                    .is_none()
            );
        }
        assert_eq!(held.take_due(None).len(), 2);
        assert!(held.next_due_at().is_none());
    }

    #[test]
    fn codex_acp_command_detection() {
        assert!(is_codex_acp_command("codex-acp"));
        assert!(is_codex_acp_command("/Users/me/bin/codex-acp"));
        assert!(is_codex_acp_command("C:\\tools\\codex-acp.exe"));
        assert!(is_codex_acp_command("C:\\tools\\codex-acp.cmd"));
        assert!(!is_codex_acp_command("codex"));
        assert!(!is_codex_acp_command("/usr/local/bin/agy"));
        assert!(!is_codex_acp_command("opencode"));
    }

    #[test]
    fn codex_acp_launch_env_sets_and_merges_codex_config_model() {
        let base: BTreeMap<String, String> = BTreeMap::new();

        // Injects CODEX_CONFIG when absent for codex-acp.
        let injected = env_with_codex_acp_model("codex-acp", &base, Some("gpt-6.2-astra"));
        let parsed = injected
            .get("CODEX_CONFIG")
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        assert_eq!(parsed, Some(json!({ "model": "gpt-6.2-astra" })));

        // Merges into existing CODEX_CONFIG without dropping other keys, overriding an old model.
        let mut with_existing = BTreeMap::new();
        with_existing.insert(
            "CODEX_CONFIG".to_string(),
            r#"{"model":"gpt-6.2-sol","model_reasoning_effort":"high"}"#.to_string(),
        );
        let merged = env_with_codex_acp_model(
            "/opt/bin/codex-acp",
            &with_existing,
            Some(" gpt-6.2-astra "),
        );
        let merged_parsed = merged
            .get("CODEX_CONFIG")
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        assert_eq!(
            merged_parsed,
            Some(json!({
                "model": "gpt-6.2-astra",
                "model_reasoning_effort": "high"
            }))
        );

        // Skips non-codex-acp commands and empty / "default" models.
        assert_eq!(
            env_with_codex_acp_model("agy", &base, Some("gemini-4-neon")),
            base
        );
        assert_eq!(env_with_codex_acp_model("codex-acp", &base, None), base);
        assert_eq!(
            env_with_codex_acp_model("codex-acp", &base, Some("  ")),
            base
        );
        assert_eq!(
            env_with_codex_acp_model("codex-acp", &base, Some("default")),
            base
        );

        // Leaves unparseable or non-object CODEX_CONFIG untouched.
        let mut invalid = BTreeMap::new();
        invalid.insert("CODEX_CONFIG".to_string(), "not-json".to_string());
        assert_eq!(
            env_with_codex_acp_model("codex-acp", &invalid, Some("gpt-6.2-astra")),
            invalid
        );
        let mut non_object = BTreeMap::new();
        non_object.insert("CODEX_CONFIG".to_string(), "[1, 2]".to_string());
        assert_eq!(
            env_with_codex_acp_model("codex-acp", &non_object, Some("gpt-6.2-astra")),
            non_object
        );
    }
}
