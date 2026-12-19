//! Short-lived ACP handshakes outside any thread: probing an agent for its
//! models, config options and sign-in state, signing out, and caching probes.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kingscode_core::CoreStore;
use kingscode_protocol::{
    AcpAgentConfig, AgentAccount, AgentAuthMethod, AgentAuthMethodKind, AgentAuthState,
    AgentConfigChoice, AgentConfigOption, AgentConfigValue, AgentProbe, AgentSlashCommand,
    AgentUsageLimits,
};
use kingscode_usage::{codex_sessions_dir, read_codex_usage_limits, read_opencode_go_usage_limits};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::sync::watch;
use tracing::debug;

use crate::acp::{
    RunningProcess, eager_auth_method, extract_chunk_text, initialize_params, spawn_acp_process,
};
use crate::antigravity_usage::antigravity_usage_limits;

const SHORT_SESSION_TIMEOUT: Duration = Duration::from_secs(20);
const SESSION_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// Total time spent switching models during a probe to learn per-model options.
const MODEL_OPTIONS_PROBE_BUDGET: Duration = Duration::from_secs(4);
/// Per-switch cap so a stalled `session/set_config_option` cannot burn the probe timeout.
const MODEL_OPTION_SWITCH_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a one-shot prompt (such as a commit message) may run.
const TEXT_GENERATION_TIMEOUT: Duration = Duration::from_secs(180);
const AUTH_REQUIRED_CODE: i64 = -32000;
const METHOD_NOT_FOUND_CODE: i64 = -32601;
const STDERR_IN_ERROR_MAX_BYTES: usize = 1024;

/// Config options reported by an ACP session.
#[derive(Debug, Default)]
pub(crate) struct SessionConfig {
    pub(crate) options: Vec<AgentConfigOption>,
    /// True when the only option was synthesized from the older `models` field,
    /// so the model is changed with `session/set_model`.
    pub(crate) uses_legacy_set_model: bool,
}

/// A failed JSON-RPC request; `code` is `None` for transport failures.
struct RpcFailure {
    code: Option<i64>,
    message: String,
}

impl RpcFailure {
    fn transport(message: String) -> Self {
        Self {
            code: None,
            message,
        }
    }
}

/// One agent process driven request-by-request.
struct ShortSession {
    process: RunningProcess,
    next_rpc_id: u64,
    /// Params of the newest `auth/status_update` notification, if the agent sent one.
    latest_auth_status: Option<Value>,
    /// Slash commands reported via `session/update` (`available_commands_update`).
    available_commands: Vec<AgentSlashCommand>,
    /// Latest config options pushed via `session/update` (`config_option_update`).
    latest_config_options: Option<Vec<AgentConfigOption>>,
    /// Text of every `agent_message_chunk` so far; only prompts produce any.
    agent_text: String,
}

impl ShortSession {
    async fn spawn(
        agent: &AcpAgentConfig,
        env: &BTreeMap<String, String>,
        cwd: &Path,
        store: &CoreStore,
    ) -> Result<Self, String> {
        match spawn_acp_process(&agent.command, &agent.args, cwd, env, None, store).await {
            Ok(process) => Ok(Self {
                process,
                next_rpc_id: 0,
                latest_auth_status: None,
                available_commands: Vec::new(),
                latest_config_options: None,
                agent_text: String::new(),
            }),
            Err(err) => Err(err),
        }
    }

    fn handle_notification(&mut self, message: &Value) {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return;
        };
        if method == "auth/status_update"
            && let Some(params) = message.get("params")
        {
            self.latest_auth_status = Some(params.clone());
            return;
        }
        let Some(update) = message
            .pointer("/params/update")
            .filter(|_| method == "session/update")
        else {
            return;
        };
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("available_commands_update") => {
                self.available_commands = parse_available_commands(update);
            }
            Some("config_option_update") => {
                if let Some(items) = update.get("configOptions").and_then(Value::as_array) {
                    self.latest_config_options = Some(parse_config_options(items));
                }
            }
            Some("agent_message_chunk") => {
                if let Some(text) = extract_chunk_text(update) {
                    self.agent_text.push_str(&text);
                }
            }
            _ => {}
        }
    }

    async fn send(&self, frame: &Value) -> Result<(), RpcFailure> {
        let Some(ref stdin_tx) = self.process.stdin_tx else {
            return Err(RpcFailure::transport(
                "ACP stdin pipe is closed".to_string(),
            ));
        };
        match stdin_tx.send(frame.to_string()).await {
            Ok(()) => Ok(()),
            Err(_) => Err(RpcFailure::transport(
                "ACP stdin writer task closed".to_string(),
            )),
        }
    }

    /// Sends a request and waits for its response. Notifications are inspected for
    /// `auth/status_update` and `available_commands_update`, and agent-to-client
    /// requests are refused so the agent never deadlocks.
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, RpcFailure> {
        self.next_rpc_id += 1;
        let request_id = format!("kc-{}", self.next_rpc_id);
        let frame = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": method,
            "params": params,
        });
        if let Err(failure) = self.send(&frame).await {
            return Err(failure);
        }

        loop {
            let line = match self.process.stdout_rx.recv().await {
                Some(Ok(line)) => line,
                Some(Err(err)) => return Err(RpcFailure::transport(err)),
                None => {
                    return Err(RpcFailure::transport(self.describe_early_exit(method)));
                }
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
                self.handle_notification(&message);
                continue;
            };
            if let Some(agent_method) = message.get("method").and_then(Value::as_str) {
                let refusal = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("Method '{agent_method}' is not implemented by KingsCode")
                    }
                });
                if let Err(failure) = self.send(&refusal).await {
                    return Err(failure);
                }
                continue;
            }
            if id.as_str() != Some(request_id.as_str()) {
                continue;
            }
            if let Some(error) = message.get("error") {
                let detail = match error.get("message").and_then(Value::as_str) {
                    Some(text) => text,
                    None => "ACP request failed",
                };
                return Err(RpcFailure {
                    code: error.get("code").and_then(Value::as_i64),
                    message: format!("{method} failed: {detail}"),
                });
            }
            return match message.get("result") {
                Some(result) => Ok(result.clone()),
                None => Ok(Value::Null),
            };
        }
    }

    /// Drains any immediate `session/update` notifications after `session/new` for at most `window`
    /// so agents that emit `available_commands_update` right after `session/new` are captured.
    async fn drain_available_commands(&mut self, window: Duration) {
        let deadline = tokio::time::Instant::now() + window;
        while self.available_commands.is_empty() {
            let Ok(recv_res) =
                tokio::time::timeout_at(deadline, self.process.stdout_rx.recv()).await
            else {
                break;
            };
            let Some(Ok(line)) = recv_res else {
                break;
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
                self.handle_notification(&message);
                continue;
            };
            if let Some(agent_method) = message.get("method").and_then(Value::as_str) {
                let refusal = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("Method '{agent_method}' is not implemented by KingsCode")
                    }
                });
                if self.send(&refusal).await.is_err() {
                    break;
                }
            }
        }
    }

    fn describe_early_exit(&self, method: &str) -> String {
        let mut stderr = self.process.stderr_tail.lock().clone();
        crate::process::truncate_to_tail(&mut stderr, STDERR_IN_ERROR_MAX_BYTES);
        if stderr.is_empty() {
            format!("ACP agent exited during {method}")
        } else {
            format!("ACP agent exited during {method}: {stderr}")
        }
    }
}

fn now_epoch_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => match i64::try_from(duration.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn parse_choice(item: &Value, value_key: &str) -> Option<AgentConfigChoice> {
    let Some(value) = string_field(item, value_key) else {
        return None;
    };
    let name = match string_field(item, "name") {
        Some(name) => name,
        None => value.clone(),
    };
    Some(AgentConfigChoice {
        value,
        name,
        description: string_field(item, "description"),
    })
}

/// Maps ACP `configOptions` entries of type `select`, flattening option groups.
pub(crate) fn parse_config_options(items: &[Value]) -> Vec<AgentConfigOption> {
    let mut options = Vec::new();
    for item in items {
        if item.get("type").and_then(Value::as_str) != Some("select") {
            continue;
        }
        let Some(id) = string_field(item, "id") else {
            continue;
        };
        let mut choices = Vec::new();
        if let Some(entries) = item.get("options").and_then(Value::as_array) {
            for entry in entries {
                match entry.get("options").and_then(Value::as_array) {
                    Some(grouped) => choices.extend(
                        grouped
                            .iter()
                            .filter_map(|choice| parse_choice(choice, "value")),
                    ),
                    None => choices.extend(parse_choice(entry, "value")),
                }
            }
        }
        let name = match string_field(item, "name") {
            Some(name) => name,
            None => id.clone(),
        };
        options.push(AgentConfigOption {
            id,
            name,
            description: string_field(item, "description"),
            category: string_field(item, "category"),
            current_value: string_field(item, "currentValue"),
            choices,
        });
    }
    options
}

/// Maps ACP `available_commands_update` entries into `AgentSlashCommand`.
pub(crate) fn parse_available_commands(update: &Value) -> Vec<AgentSlashCommand> {
    let Some(items) = update.get("availableCommands").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut commands = Vec::new();
    for item in items {
        let Some(raw_name) = string_field(item, "name") else {
            continue;
        };
        let name = raw_name.trim().trim_start_matches('/').to_string();
        if name.is_empty() {
            continue;
        }
        let description = string_field(item, "description")
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        let input_hint = item
            .pointer("/input/hint")
            .and_then(Value::as_str)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        commands.push(AgentSlashCommand {
            name,
            description,
            input_hint,
        });
    }
    commands
}

/// Reads the config of a `session/new`, `session/load` or `session/resume`
/// result, falling back to the older `models` field.
pub(crate) fn parse_session_config(result: &Value) -> SessionConfig {
    if let Some(items) = result.get("configOptions").and_then(Value::as_array)
        && !items.is_empty()
    {
        return SessionConfig {
            options: parse_config_options(items),
            uses_legacy_set_model: false,
        };
    }
    let Some(models) = result
        .pointer("/models/availableModels")
        .and_then(Value::as_array)
    else {
        return SessionConfig::default();
    };
    SessionConfig {
        options: vec![AgentConfigOption {
            id: "model".to_string(),
            name: "Model".to_string(),
            description: None,
            category: Some("model".to_string()),
            current_value: result
                .pointer("/models/currentModelId")
                .and_then(Value::as_str)
                .map(str::to_string),
            choices: models
                .iter()
                .filter_map(|model| parse_choice(model, "modelId"))
                .collect(),
        }],
        uses_legacy_set_model: true,
    }
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    match value.and_then(Value::as_array) {
        Some(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        None => Vec::new(),
    }
}

/// Collects terminal sign-in methods first, falling back to interactive ACP `agent`
/// sign-in methods (skipping API-key and gateway entries that need external secrets)
/// when the agent advertises no terminal sign-in command. `preferred` (the agent's
/// configured sign-in method) is always offered as an `agent` method when advertised, so
/// a choice such as Antigravity's Gemini Enterprise can be signed in to.
fn parse_auth_methods(
    initialize: &Value,
    agent: &AcpAgentConfig,
    preferred: Option<&str>,
) -> Vec<AgentAuthMethod> {
    let Some(items) = initialize.get("authMethods").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut terminal_methods = Vec::new();
    for item in items {
        let Some(id) = string_field(item, "id") else {
            continue;
        };
        let terminal_meta = item.pointer("/_meta/terminal-auth");
        let meta_command = terminal_meta.and_then(|meta| string_field(meta, "command"));
        let (command, args) = match meta_command {
            Some(command) => (
                command,
                string_list(terminal_meta.and_then(|meta| meta.get("args"))),
            ),
            None => {
                if item.get("type").and_then(Value::as_str) != Some("terminal") {
                    continue;
                }
                let mut args = agent.args.clone();
                args.extend(string_list(item.get("args")));
                (agent.command.clone(), args)
            }
        };
        let name = match string_field(item, "name") {
            Some(name) => name,
            None => id.clone(),
        };
        terminal_methods.push(AgentAuthMethod {
            id,
            name,
            description: string_field(item, "description"),
            kind: AgentAuthMethodKind::Terminal,
            command,
            args,
        });
    }
    if !terminal_methods.is_empty() {
        if let Some(preferred) = preferred
            && !terminal_methods.iter().any(|method| method.id == preferred)
            && let Some(item) = items.iter().find(|item| {
                string_field(item, "id").as_deref() == Some(preferred)
                    && matches!(
                        item.get("type").and_then(Value::as_str),
                        None | Some("agent")
                    )
            })
        {
            terminal_methods.push(AgentAuthMethod {
                id: preferred.to_string(),
                name: match string_field(item, "name") {
                    Some(name) => name,
                    None => preferred.to_string(),
                },
                description: string_field(item, "description"),
                kind: AgentAuthMethodKind::Agent,
                command: agent.command.clone(),
                args: agent.args.clone(),
            });
        }
        return terminal_methods;
    }

    let mut agent_methods = Vec::new();
    for item in items {
        let Some(id) = string_field(item, "id") else {
            continue;
        };
        let method_type = item.get("type").and_then(Value::as_str);
        if !matches!(method_type, None | Some("agent")) {
            continue;
        }
        if preferred != Some(id.as_str())
            && (id == "api-key"
                || item.pointer("/_meta/api-key").is_some()
                || item.pointer("/_meta/gateway").is_some())
        {
            continue;
        }
        let name = match string_field(item, "name") {
            Some(name) => name,
            None => id.clone(),
        };
        agent_methods.push(AgentAuthMethod {
            id,
            name,
            description: string_field(item, "description"),
            kind: AgentAuthMethodKind::Agent,
            command: agent.command.clone(),
            args: agent.args.clone(),
        });
    }
    agent_methods
}

fn apply_auth_status(status: &Value, probe: &mut AgentProbe) {
    probe.auth_state = match status.get("state").and_then(Value::as_str) {
        Some("authenticated") => AgentAuthState::Authenticated,
        Some("unauthenticated") => AgentAuthState::Unauthenticated,
        _ => AgentAuthState::Unknown,
    };
    let Some(accounts) = status.get("accounts").and_then(Value::as_array) else {
        return;
    };
    let account = accounts
        .iter()
        .find(|account| account.get("active").and_then(Value::as_bool) == Some(true))
        .or_else(|| accounts.first());
    probe.account = account.and_then(|account| {
        string_field(account, "label").map(|label| AgentAccount {
            label,
            email: string_field(account, "email"),
            organization: string_field(account, "organization"),
            plan: account
                .pointer("/_meta/claudeCode/plan")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    });
}

/// A session the agent allows closing, remembered so it can be closed after the probe.
#[derive(Default)]
struct ClosableSession {
    is_close_supported: bool,
    session_id: Option<String>,
}

fn non_model_options(options: &[AgentConfigOption]) -> Vec<AgentConfigOption> {
    options
        .iter()
        .filter(|option| option.category.as_deref() != Some("model"))
        .cloned()
        .collect()
}

/// Switches through each advertised model in the probe session to discover
/// model-specific options (such as OpenCode's per-model `effort` levels).
/// Returns an empty map when every probed model exposes the same options as
/// `session/new`, or when the agent does not support `session/set_config_option`.
async fn probe_model_config_options(
    session: &mut ShortSession,
    session_id: &str,
    initial_config: &SessionConfig,
) -> BTreeMap<String, Vec<AgentConfigOption>> {
    if initial_config.uses_legacy_set_model {
        return BTreeMap::new();
    }
    let Some(model_option) = initial_config
        .options
        .iter()
        .find(|option| option.category.as_deref() == Some("model"))
    else {
        return BTreeMap::new();
    };
    if model_option.choices.len() <= 1 {
        return BTreeMap::new();
    }

    let baseline = non_model_options(&initial_config.options);
    let mut per_model: BTreeMap<String, Vec<AgentConfigOption>> = BTreeMap::new();
    if let Some(current) = model_option
        .current_value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        per_model.insert(current.to_string(), baseline.clone());
    }

    let deadline = tokio::time::Instant::now() + MODEL_OPTIONS_PROBE_BUDGET;
    for choice in &model_option.choices {
        let model_value = choice.value.trim();
        if model_value.is_empty() || per_model.contains_key(model_value) {
            continue;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            debug!(
                probed = per_model.len(),
                total = model_option.choices.len(),
                "per-model ACP option probe reached time budget"
            );
            break;
        }
        let step_timeout = (deadline - now).min(MODEL_OPTION_SWITCH_TIMEOUT);
        session.latest_config_options = None;
        let params = json!({
            "sessionId": session_id,
            "configId": model_option.id,
            "value": model_value,
        });
        match tokio::time::timeout(
            step_timeout,
            session.request("session/set_config_option", params),
        )
        .await
        {
            Ok(Ok(result)) => {
                let updated = match result.get("configOptions").and_then(Value::as_array) {
                    Some(items) => Some(parse_config_options(items)),
                    None => session.latest_config_options.take(),
                };
                if let Some(options) = updated {
                    per_model.insert(model_value.to_string(), non_model_options(&options));
                }
            }
            Ok(Err(failure)) => {
                debug!(
                    model = %model_value,
                    error = %failure.message,
                    "ACP session/set_config_option during probe failed"
                );
                if failure.code.is_none() || failure.code == Some(METHOD_NOT_FOUND_CODE) {
                    break;
                }
            }
            Err(_) => {
                debug!(
                    model = %model_value,
                    "ACP session/set_config_option during probe timed out"
                );
                break;
            }
        }
    }

    let has_model_specific_options = per_model.values().any(|options| options != &baseline);
    if has_model_specific_options {
        per_model
    } else {
        BTreeMap::new()
    }
}

/// Runs the handshake, filling `probe` as answers arrive so a failure or timeout
/// keeps what was already learned.
async fn run_probe_steps(
    session: &mut ShortSession,
    agent: &AcpAgentConfig,
    cwd: &Path,
    preferred_auth: Option<&str>,
    probe: &mut AgentProbe,
    closable: &mut ClosableSession,
) {
    let initialize = match session.request("initialize", initialize_params()).await {
        Ok(result) => result,
        Err(failure) => {
            probe.error = Some(failure.message);
            return;
        }
    };
    probe.agent_name = initialize
        .pointer("/agentInfo/name")
        .and_then(Value::as_str)
        .map(str::to_string);
    probe.agent_version = initialize
        .pointer("/agentInfo/version")
        .and_then(Value::as_str)
        .map(str::to_string);
    probe.auth_methods = parse_auth_methods(&initialize, agent, preferred_auth);
    let has_capability = |pointer: &str| {
        initialize
            .pointer(pointer)
            .is_some_and(|value| value.is_object() || value == &Value::Bool(true))
    };
    probe.can_logout = has_capability("/agentCapabilities/auth/logout");
    closable.is_close_supported = has_capability("/agentCapabilities/sessionCapabilities/close");

    // The configured method selects the credential source (Antigravity), so it is sent
    // before anything that needs an account, as a session start does.
    if let Some(method_id) = preferred_auth
        && let Err(failure) = session
            .request("authenticate", json!({ "methodId": method_id }))
            .await
    {
        probe.auth_state = AgentAuthState::Unauthenticated;
        probe.error = Some(failure.message);
        return;
    }

    if has_capability("/agentCapabilities/auth/status") {
        match session.request("auth/status", json!({})).await {
            Ok(status) => apply_auth_status(&status, probe),
            // Not fatal: models can still be listed.
            Err(failure) => probe.error = Some(failure.message),
        }
    }

    let params = json!({ "cwd": cwd.to_string_lossy(), "mcpServers": [] });
    let session_new = session.request("session/new", params).await;
    // Some agents (codex-acp) answer `auth/status` with "unknown" while their account
    // check is still running, then push the real state as a notification.
    if let Some(status) = session.latest_auth_status.take() {
        apply_auth_status(&status, probe);
    }
    match session_new {
        Ok(result) => {
            let initial_config = parse_session_config(&result);
            probe.config_options = initial_config.options.clone();
            let session_id = string_field(&result, "sessionId");
            closable.session_id = session_id.clone();
            if session.available_commands.is_empty() {
                session
                    .drain_available_commands(Duration::from_millis(150))
                    .await;
            }
            if let Some(ref sid) = session_id {
                probe.model_config_options =
                    probe_model_config_options(session, sid, &initial_config).await;
            }
            probe.slash_commands = std::mem::take(&mut session.available_commands);
            // Agents like agy omit `auth/status` and demand auth on `session/new` when signed out.
            if probe.auth_state == AgentAuthState::Unknown && probe.can_logout {
                probe.auth_state = AgentAuthState::Authenticated;
            }
        }
        Err(failure) => {
            if failure.code != Some(AUTH_REQUIRED_CODE)
                || probe.auth_state == AgentAuthState::Authenticated
            {
                probe.error = Some(failure.message);
            } else {
                probe.auth_state = AgentAuthState::Unauthenticated;
            }
        }
    }
}

/// Resolves once `cancel` turns true, and never if its sender is gone.
pub(crate) async fn wait_for_cancel(mut cancel: watch::Receiver<bool>) {
    if cancel.wait_for(|is_cancelled| *is_cancelled).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Codex writes the account limits it last saw into its rollouts, so Codex probes (through
/// `codex-acp` or the Codex CLI itself) read the newest report from disk. Antigravity's are
/// asked for alongside the probe.
pub(crate) async fn codex_usage_limits(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
) -> Option<AgentUsageLimits> {
    let is_codex = Path::new(&agent.command)
        .file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("codex-acp") || name.eq_ignore_ascii_case("codex")
        });
    if !is_codex {
        return None;
    }
    let sessions_dir = codex_sessions_dir(env);
    match tokio::task::spawn_blocking(move || {
        read_codex_usage_limits(&sessions_dir, now_epoch_ms())
    })
    .await
    {
        Ok(limits) => limits,
        Err(_) => None,
    }
}

/// Asks OpenCode Go for the account limits when `agent` runs the OpenCode CLI, or returns
/// `None` for other agents and when `cancel` turns true first.
async fn opencode_usage_limits(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    cancel: watch::Receiver<bool>,
) -> Option<AgentUsageLimits> {
    let command_name = Path::new(&agent.command)
        .file_stem()
        .and_then(|name| name.to_str());
    if command_name != Some("opencode") {
        return None;
    }
    tokio::select! {
        limits = read_opencode_go_usage_limits(env, now_epoch_ms()) => Some(limits),
        _ = wait_for_cancel(cancel) => None,
    }
}

/// Spawns `agent`, asks for its identity, sign-in state and session config
/// options using `cwd` as the throwaway session directory, then stops it.
/// Failures are reported in `AgentProbe::error`.
pub async fn probe_acp_agent(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    store: &CoreStore,
    cwd: &Path,
) -> AgentProbe {
    let (_never_cancel, cancel) = watch::channel(false);
    probe_until_cancelled(agent, env, store, cwd, cancel).await
}

/// [`probe_acp_agent`] that stops early, still terminating the agent, when `cancel` turns true.
pub(crate) async fn probe_until_cancelled(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    store: &CoreStore,
    cwd: &Path,
    cancel: watch::Receiver<bool>,
) -> AgentProbe {
    let (mut probe, antigravity_limits, opencode_limits) = tokio::join!(
        probe_session(agent, env, store, cwd, cancel.clone()),
        antigravity_usage_limits(agent, env, cwd, now_epoch_ms(), cancel.clone()),
        opencode_usage_limits(agent, env, cancel),
    );
    // Signed-out accounts have no quota to show, so a failed check there is not news.
    if probe.auth_state != AgentAuthState::Unauthenticated
        && let Some(limits) = antigravity_limits.or(opencode_limits)
    {
        probe.usage_limits = Some(limits);
    }
    probe
}

async fn probe_session(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    store: &CoreStore,
    cwd: &Path,
    cancel: watch::Receiver<bool>,
) -> AgentProbe {
    let mut probe = AgentProbe {
        agent_id: agent.id.clone(),
        probed_at_ms: now_epoch_ms(),
        agent_name: None,
        agent_version: None,
        config_options: Vec::new(),
        model_config_options: BTreeMap::new(),
        slash_commands: Vec::new(),
        auth_state: AgentAuthState::Unknown,
        account: None,
        auth_methods: Vec::new(),
        can_logout: false,
        error: None,
        usage_limits: codex_usage_limits(agent, env).await,
    };
    let mut session = match ShortSession::spawn(agent, env, cwd, store).await {
        Ok(session) => session,
        Err(err) => {
            probe.error = Some(err);
            return probe;
        }
    };

    let mut closable = ClosableSession::default();
    let preferred_auth = eager_auth_method(env);
    let interruption = tokio::select! {
        finished = tokio::time::timeout(
            SHORT_SESSION_TIMEOUT,
            run_probe_steps(
                &mut session,
                agent,
                cwd,
                preferred_auth.as_deref(),
                &mut probe,
                &mut closable,
            ),
        ) => finished.err().map(|_| format!(
            "Timed out after {}s waiting for the agent",
            SHORT_SESSION_TIMEOUT.as_secs()
        )),
        _ = wait_for_cancel(cancel) => Some("KingsCode is shutting down".to_string()),
    };
    match interruption {
        Some(message) => probe.error = Some(message),
        None => {
            if closable.is_close_supported
                && let Some(session_id) = closable.session_id
            {
                let close = session.request("session/close", json!({ "sessionId": session_id }));
                if !matches!(
                    tokio::time::timeout(SESSION_CLOSE_TIMEOUT, close).await,
                    Ok(Ok(_))
                ) {
                    debug!(agent_id = %agent.id, "ACP session/close after probe failed");
                }
            }
        }
    }

    session.process.terminate(store).await;
    probe
}

/// Opens a session, picks `model` when the agent offers it, sends `prompt`, and returns the
/// agent's reply text. Tool permission requests are refused, so the agent can only answer.
#[allow(clippy::too_many_arguments)]
async fn run_prompt_steps(
    session: &mut ShortSession,
    cwd: &Path,
    preferred_auth: Option<&str>,
    model: Option<&str>,
    config_values: &[AgentConfigValue],
    prompt: &str,
    closable: &mut ClosableSession,
) -> Result<String, String> {
    let initialize = match session.request("initialize", initialize_params()).await {
        Ok(result) => result,
        Err(failure) => return Err(failure.message),
    };
    closable.is_close_supported = initialize
        .pointer("/agentCapabilities/sessionCapabilities/close")
        .is_some_and(|value| value.is_object() || value == &Value::Bool(true));
    if let Some(method_id) = preferred_auth
        && let Err(failure) = session
            .request("authenticate", json!({ "methodId": method_id }))
            .await
    {
        return Err(failure.message);
    }

    let params = json!({ "cwd": cwd.to_string_lossy(), "mcpServers": [] });
    let created = match session.request("session/new", params).await {
        Ok(result) => result,
        Err(failure) => return Err(failure.message),
    };
    let Some(session_id) = string_field(&created, "sessionId") else {
        return Err("the agent did not open a session".to_string());
    };
    closable.session_id = Some(session_id.clone());

    let mut config = parse_session_config(&created);
    if let Some(model) = model
        .map(str::trim)
        .filter(|model| !model.is_empty() && *model != "default")
    {
        let model_option = config
            .options
            .iter()
            .find(|option| option.category.as_deref() == Some("model"));
        if let Some(option) = model_option
            && option.current_value.as_deref() != Some(model)
            && option.choices.iter().any(|choice| choice.value == model)
        {
            let (method, params) = if config.uses_legacy_set_model {
                (
                    "session/set_model",
                    json!({ "sessionId": session_id, "modelId": model }),
                )
            } else {
                (
                    "session/set_config_option",
                    json!({ "sessionId": session_id, "configId": option.id, "value": model }),
                )
            };
            session.latest_config_options = None;
            match session.request(method, params).await {
                Ok(result) => {
                    if let Some(items) = result.get("configOptions").and_then(Value::as_array) {
                        config.options = parse_config_options(items);
                    } else if let Some(updated) = session.latest_config_options.take() {
                        config.options = updated;
                    }
                }
                Err(failure) => return Err(failure.message),
            }
        }
    }

    if !config_values.is_empty() {
        for requested in config_values {
            let Some(option) = config_option_for(&config.options, &requested.config_id) else {
                continue;
            };
            if option.category.as_deref() == Some("model")
                || option.current_value.as_deref() == Some(requested.value.as_str())
                || !option
                    .choices
                    .iter()
                    .any(|choice| choice.value == requested.value)
            {
                continue;
            }
            let params = json!({
                "sessionId": session_id,
                "configId": option.id,
                "value": requested.value,
            });
            // An option the agent rejects keeps its default rather than failing the generation.
            if let Err(failure) = session.request("session/set_config_option", params).await {
                debug!(config_id = %option.id, error = %failure.message, "text generation option rejected");
            }
        }
    }

    session.agent_text.clear();
    let prompt_params = json!({
        "sessionId": session_id,
        "prompt": [{ "type": "text", "text": prompt }],
    });
    let result = match session.request("session/prompt", prompt_params).await {
        Ok(result) => result,
        Err(failure) => return Err(failure.message),
    };
    if result.get("stopReason").and_then(Value::as_str) == Some("refusal") {
        return Err("the agent refused the request".to_string());
    }
    Ok(std::mem::take(&mut session.agent_text))
}

/// Names a reasoning effort setting goes by across providers (Codex's `reasoningEffort` setting
/// is `reasoning_effort` in codex-acp, `effort` in Claude Code).
const EFFORT_CONFIG_IDS: [&str; 3] = ["effort", "reasoningEffort", "reasoning_effort"];

/// Whether a requested config id names the reasoning effort.
pub(crate) fn is_effort_config_id(config_id: &str) -> bool {
    EFFORT_CONFIG_IDS.contains(&config_id)
}

/// Config id of a model's speed option. The model picker shows an option with this id as its
/// Normal / Fast switch.
pub(crate) const SPEED_CONFIG_ID: &str = "serviceTier";

/// The speed option's choice for the model's standard speed (the picker reads `default` as
/// Normal).
pub(crate) const STANDARD_SPEED: &str = "default";

/// A speed option offering Normal and the provider's faster `tiers`, set to `current`, or to
/// Normal when `current` is `None` or not one of the choices.
pub(crate) fn speed_option(
    tiers: Vec<AgentConfigChoice>,
    current: Option<String>,
) -> AgentConfigOption {
    let current = current.filter(|value| tiers.iter().any(|tier| tier.value == *value));
    let mut choices = vec![AgentConfigChoice {
        value: STANDARD_SPEED.to_string(),
        name: "Normal".to_string(),
        description: None,
    }];
    choices.extend(tiers);
    AgentConfigOption {
        id: SPEED_CONFIG_ID.to_string(),
        name: "Speed".to_string(),
        description: None,
        category: None,
        current_value: Some(match current {
            Some(value) => value,
            None => STANDARD_SPEED.to_string(),
        }),
        choices,
    }
}

/// The agent's option a requested config id sets: the option with that id, else, for an effort
/// id, the agent's own reasoning option (`thought_level`) whatever it is called. Without this a
/// saved effort under another provider's name is skipped and the agent runs at its default.
fn config_option_for<'a>(
    options: &'a [AgentConfigOption],
    config_id: &str,
) -> Option<&'a AgentConfigOption> {
    options
        .iter()
        .find(|option| option.id == config_id)
        .or_else(|| {
            if !is_effort_config_id(config_id) {
                return None;
            }
            options.iter().find(|option| {
                option.category.as_deref() == Some("thought_level")
                    || is_effort_config_id(&option.id)
            })
        })
}

/// Runs one prompt in a fresh session of `agent` and returns its reply text. Stops early,
/// still terminating the agent, when `cancel` turns true.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn prompt_once_until_cancelled(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    store: &CoreStore,
    cwd: &Path,
    model: Option<&str>,
    config_values: &[AgentConfigValue],
    prompt: &str,
    cancel: watch::Receiver<bool>,
) -> Result<String, String> {
    let mut session = match ShortSession::spawn(agent, env, cwd, store).await {
        Ok(session) => session,
        Err(err) => return Err(err),
    };
    let mut closable = ClosableSession::default();
    let preferred_auth = eager_auth_method(env);
    let outcome = tokio::select! {
        finished = tokio::time::timeout(
            TEXT_GENERATION_TIMEOUT,
            run_prompt_steps(
                &mut session,
                cwd,
                preferred_auth.as_deref(),
                model,
                config_values,
                prompt,
                &mut closable,
            ),
        ) => match finished {
            Ok(result) => result,
            Err(_) => Err(format!(
                "Timed out after {}s waiting for the agent",
                TEXT_GENERATION_TIMEOUT.as_secs()
            )),
        },
        _ = wait_for_cancel(cancel) => Err("KingsCode is shutting down".to_string()),
    };
    if outcome.is_ok()
        && closable.is_close_supported
        && let Some(session_id) = closable.session_id
    {
        let close = session.request("session/close", json!({ "sessionId": session_id }));
        if !matches!(
            tokio::time::timeout(SESSION_CLOSE_TIMEOUT, close).await,
            Ok(Ok(_))
        ) {
            debug!(agent_id = %agent.id, "ACP session/close after prompt failed");
        }
    }
    session.process.terminate(store).await;
    outcome
}

async fn run_logout_steps(session: &mut ShortSession) -> Result<(), String> {
    if let Err(failure) = session.request("initialize", initialize_params()).await {
        return Err(failure.message);
    }
    match session.request("auth/logout", json!({})).await {
        Ok(_) => Ok(()),
        Err(failure) => Err(failure.message),
    }
}

/// Signs the agent out with the ACP `auth/logout` request.
pub(crate) async fn logout_until_cancelled(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    store: &CoreStore,
    cwd: &Path,
    cancel: watch::Receiver<bool>,
) -> Result<(), String> {
    let mut session = match ShortSession::spawn(agent, env, cwd, store).await {
        Ok(session) => session,
        Err(err) => return Err(err),
    };
    let outcome = tokio::select! {
        finished = tokio::time::timeout(SHORT_SESSION_TIMEOUT, run_logout_steps(&mut session)) => {
            match finished {
                Ok(result) => result,
                Err(_) => Err("Timed out waiting for the agent to sign out".to_string()),
            }
        }
        _ = wait_for_cancel(cancel) => Err("KingsCode is shutting down".to_string()),
    };
    session.process.terminate(store).await;
    outcome
}

#[derive(Default)]
struct CacheSlot {
    generation: u64,
    probe: Option<AgentProbe>,
}

/// In-memory probes per agent id. The generation stops a probe that was already
/// running during an invalidation from caching stale results.
#[derive(Default)]
pub(crate) struct ProbeCache {
    slots: Mutex<HashMap<String, CacheSlot>>,
}

impl ProbeCache {
    pub(crate) fn get(&self, agent_id: &str) -> Option<AgentProbe> {
        self.slots
            .lock()
            .get(agent_id)
            .and_then(|slot| slot.probe.clone())
    }

    pub(crate) fn generation(&self, agent_id: &str) -> u64 {
        self.slots
            .lock()
            .entry(agent_id.to_string())
            .or_default()
            .generation
    }

    pub(crate) fn store_if_current(&self, generation: u64, probe: &AgentProbe) {
        if let Some(slot) = self.slots.lock().get_mut(&probe.agent_id)
            && slot.generation == generation
        {
            slot.probe = Some(probe.clone());
        }
    }

    pub(crate) fn invalidate(&self, agent_id: &str) {
        let mut slots = self.slots.lock();
        let slot = slots.entry(agent_id.to_string()).or_default();
        slot.generation += 1;
        slot.probe = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{config_option_for, parse_auth_methods};
    use kingscode_protocol::AgentConfigOption;
    use kingscode_protocol::{AcpAgentConfig, AgentAuthMethodKind};
    use serde_json::json;

    fn sample_agent(command: &str, args: &[&str]) -> AcpAgentConfig {
        AcpAgentConfig {
            id: "test-agent".to_string(),
            display_name: "Test Agent".to_string(),
            command: command.to_string(),
            args: args.iter().map(|s| (*s).to_string()).collect(),
            default_model: None,
            enabled: true,
            provider: kingscode_protocol::ProviderKind::Acp,
            env: Vec::new(),
        }
    }

    fn option(id: &str, category: &str) -> AgentConfigOption {
        AgentConfigOption {
            id: id.to_string(),
            name: id.to_string(),
            description: None,
            category: Some(category.to_string()),
            current_value: None,
            choices: Vec::new(),
        }
    }

    #[test]
    fn effort_ids_reach_the_agents_reasoning_option() {
        // codex-acp's options; the text generation setting saves Codex effort as `reasoningEffort`.
        let options = vec![
            option("model", "model"),
            option("reasoning_effort", "thought_level"),
            option("mode", "mode"),
        ];
        let id = |config_id: &str| {
            config_option_for(&options, config_id).map(|option| option.id.as_str())
        };
        assert_eq!(id("reasoningEffort"), Some("reasoning_effort"));
        assert_eq!(id("effort"), Some("reasoning_effort"));
        assert_eq!(id("reasoning_effort"), Some("reasoning_effort"));
        assert_eq!(id("mode"), Some("mode"));
        // Only effort ids fall back to the reasoning option.
        assert_eq!(id("speed"), None);
        assert_eq!(
            config_option_for(&[option("mode", "mode")], "reasoningEffort"),
            None
        );
    }

    #[test]
    fn prefers_terminal_methods_over_agent_methods() {
        let initialize = json!({
            "authMethods": [
                { "id": "oauth-personal", "name": "Log in with Google" },
                { "id": "gemini-api-key", "name": "Gemini API key" },
                {
                    "id": "terminal-login",
                    "name": "Log in from the terminal",
                    "type": "terminal",
                    "args": ["--login"]
                }
            ]
        });
        let methods = parse_auth_methods(&initialize, &sample_agent("agy", &["acp"]), None);
        assert_eq!(methods.len(), 1);
        let Some(method) = methods.first() else {
            panic!("expected terminal method");
        };
        assert_eq!(method.id, "terminal-login");
        assert_eq!(method.kind, AgentAuthMethodKind::Terminal);
        assert_eq!(method.command, "agy");
        assert_eq!(method.args, vec!["acp", "--login"]);
    }

    #[test]
    fn offers_the_configured_method_beside_terminal_methods() {
        // Antigravity's real `initialize` answer (agy 1.5.13), trimmed.
        let initialize = json!({
            "authMethods": [
                { "id": "oauth-personal", "name": "Log in with Google" },
                { "id": "oauth-business", "name": "Log in with Gemini Enterprise" },
                { "id": "gemini-api-key", "name": "Gemini API key" },
                {
                    "id": "terminal-login",
                    "name": "Log in from the terminal",
                    "type": "terminal",
                    "args": ["--login"]
                }
            ]
        });
        let agy = sample_agent("agy", &["acp"]);
        let ids = |preferred: Option<&str>| -> Vec<(String, AgentAuthMethodKind)> {
            parse_auth_methods(&initialize, &agy, preferred)
                .into_iter()
                .map(|method| (method.id, method.kind))
                .collect()
        };
        assert_eq!(
            ids(Some("oauth-business")),
            vec![
                ("terminal-login".to_string(), AgentAuthMethodKind::Terminal),
                ("oauth-business".to_string(), AgentAuthMethodKind::Agent),
            ]
        );
        assert_eq!(
            ids(Some("gemini-api-key")),
            vec![
                ("terminal-login".to_string(), AgentAuthMethodKind::Terminal),
                ("gemini-api-key".to_string(), AgentAuthMethodKind::Agent),
            ]
        );
        // Not advertised, or the terminal method itself: nothing is added.
        assert_eq!(ids(Some("vertex")).len(), 1);
        assert_eq!(ids(Some("terminal-login")).len(), 1);
    }

    #[test]
    fn collects_interactive_agent_methods_when_no_terminal_method_exists() {
        let initialize = json!({
            "authMethods": [
                {
                    "id": "api-key",
                    "name": "API Key",
                    "_meta": { "api-key": { "provider": "openai" } }
                },
                {
                    "id": "chat-gpt",
                    "name": "ChatGPT",
                    "description": "Use ChatGPT to authenticate"
                },
                {
                    "id": "chat-gpt-device-code",
                    "name": "ChatGPT (device code)",
                    "type": "agent"
                },
                {
                    "id": "gateway",
                    "name": "Custom model gateway",
                    "_meta": { "gateway": { "protocol": "openai" } }
                }
            ]
        });
        let methods = parse_auth_methods(&initialize, &sample_agent("codex-acp", &[]), None);
        let summary: Vec<(&str, AgentAuthMethodKind, &str)> = methods
            .iter()
            .map(|m| (m.id.as_str(), m.kind, m.command.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("chat-gpt", AgentAuthMethodKind::Agent, "codex-acp"),
                (
                    "chat-gpt-device-code",
                    AgentAuthMethodKind::Agent,
                    "codex-acp"
                ),
            ]
        );
    }
}
