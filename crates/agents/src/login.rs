//! Runs an ACP agent's terminal sign-in command over plain pipes, capturing its
//! output and authorization URL so the UI can drive it without a terminal.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use kingscode_core::{CoreError, CoreStore};
use kingscode_protocol::{AgentAuthMethod, AgentAuthMethodKind, AgentLogin, AgentLoginPhase};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_util::codec::{FramedRead, LinesCodec};
use tracing::warn;
use uuid::Uuid;

use crate::AgentError;
use crate::probe::ProbeCache;
use crate::process::{capture_leader_start_time, truncate_to_tail};

const OUTPUT_TAIL_MAX_BYTES: usize = 16 * 1024;
const READ_CHUNK_BYTES: usize = 4 * 1024;
/// How long output must be quiet before a URL at its very end counts as complete.
const URL_IDLE: Duration = Duration::from_millis(500);
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
const KILL_GRACE: Duration = Duration::from_millis(500);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(4);
const AGENT_AUTH_MAX_LINE_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
struct LoginHandle {
    state: Arc<Mutex<AgentLogin>>,
    stdin_tx: Option<mpsc::Sender<String>>,
    cancel_tx: Arc<watch::Sender<bool>>,
    finished_rx: watch::Receiver<bool>,
}

impl LoginHandle {
    fn snapshot(&self) -> AgentLogin {
        self.state.lock().clone()
    }

    fn is_running(&self) -> bool {
        self.state.lock().phase == AgentLoginPhase::Running
    }

    /// Marks a running sign-in cancelled and waits for its process group to die.
    async fn cancel(&self) {
        {
            let mut state = self.state.lock();
            if state.phase == AgentLoginPhase::Running {
                state.phase = AgentLoginPhase::Cancelled;
                state.message = Some("Sign-in cancelled".to_string());
            }
        }
        let _ = self.cancel_tx.send(true);
        let mut finished_rx = self.finished_rx.clone();
        if tokio::time::timeout(
            CANCEL_TIMEOUT,
            finished_rx.wait_for(|is_finished| *is_finished),
        )
        .await
        .is_err()
        {
            warn!("timed out waiting for a cancelled sign-in command to exit");
        }
    }
}

#[derive(Default)]
struct StartGate {
    is_closed: bool,
}

/// Owns sign-in commands, allowing one running command per agent.
#[derive(Default)]
pub(crate) struct LoginManager {
    logins: Mutex<HashMap<String, LoginHandle>>,
    /// Serializes starts and shutdown so two starts cannot both stay running.
    start_gate: tokio::sync::Mutex<StartGate>,
}

fn unknown_login(login_id: &str) -> AgentError {
    AgentError::Core(CoreError::NotFound(format!("sign-in '{login_id}'")))
}

/// Returns the first `https://` URL and whether something already follows it
/// (otherwise more of the URL may still be coming).
fn find_authorization_url(output: &str) -> Option<(&str, bool)> {
    const SCHEME: &str = "https://";
    let Some(start) = output.find(SCHEME) else {
        return None;
    };
    let Some(tail) = output.get(start..) else {
        return None;
    };
    let end = tail.find(|ch: char| {
        ch.is_whitespace() || ch.is_control() || matches!(ch, '"' | '\'' | '`' | ')' | '<' | '>')
    });
    let (url, is_terminated) = match end {
        Some(end) => match tail.get(..end) {
            Some(url) => (url, true),
            None => return None,
        },
        None => (tail, false),
    };
    if url.len() > SCHEME.len() {
        Some((url, is_terminated))
    } else {
        None
    }
}

fn record_authorization_url(login: &mut AgentLogin, accept_unterminated: bool) {
    if login.authorization_url.is_some() {
        return;
    }
    if let Some((url, is_terminated)) = find_authorization_url(&login.output)
        && (is_terminated || accept_unterminated)
    {
        login.authorization_url = Some(url.to_string());
    }
}

/// Pulls a one-time verification code out of a device-code prompt such as
/// `"Sign in to ChatGPT and enter this code: ABCD-1234"`.
fn extract_device_code(message: &str) -> Option<String> {
    let lower = message.to_ascii_lowercase();
    let Some(offset) = lower.find("code:") else {
        return None;
    };
    let Some(after) = message.get(offset + "code:".len()..) else {
        return None;
    };
    let Some(raw_token) = after.split_whitespace().next() else {
        return None;
    };
    let token =
        raw_token.trim_matches(|ch: char| matches!(ch, '.' | ',' | ';' | ')' | ']' | '"' | '\''));
    if token.is_empty() || token.len() > 64 {
        None
    } else {
        Some(token.to_string())
    }
}

enum RpcOutcome {
    Succeeded,
    Cancelled,
    Failed(String),
}

async fn send_jsonrpc(stdin: &mut ChildStdin, frame: &Value) -> Result<(), String> {
    let Ok(serialized) = serde_json::to_string(frame) else {
        return Err("Failed to serialize sign-in request".to_string());
    };
    if stdin.write_all(serialized.as_bytes()).await.is_err()
        || stdin.write_all(b"\n").await.is_err()
        || stdin.flush().await.is_err()
    {
        return Err("Sign-in agent closed stdin unexpectedly".to_string());
    }
    Ok(())
}

fn record_elicitation_prompt(state: &Arc<Mutex<AgentLogin>>, params: &Value) {
    let mut login = state.lock();
    if login.authorization_url.is_none()
        && let Some(url) = params.get("url").and_then(Value::as_str)
        && url.starts_with("https://")
    {
        login.authorization_url = Some(url.to_string());
    }
    if let Some(message) = params.get("message").and_then(Value::as_str) {
        if login.user_code.is_none() {
            login.user_code = extract_device_code(message);
        }
        login.output.push_str(message);
        login.output.push('\n');
        truncate_to_tail(&mut login.output, OUTPUT_TAIL_MAX_BYTES);
    }
}

async fn wait_for_jsonrpc_response(
    stdout: &mut FramedRead<tokio::process::ChildStdout, LinesCodec>,
    stdin: &mut ChildStdin,
    cancel_rx: &mut watch::Receiver<bool>,
    target_id: &str,
    state: &Arc<Mutex<AgentLogin>>,
    handle_elicitation: bool,
) -> RpcOutcome {
    loop {
        let line_item = tokio::select! {
            item = stdout.next() => item,
            _ = cancel_rx.wait_for(|is_cancelled| *is_cancelled) => {
                return RpcOutcome::Cancelled;
            }
        };
        let line = match line_item {
            Some(Ok(line)) => line,
            Some(Err(err)) => {
                return RpcOutcome::Failed(format!("Sign-in agent framing error: {err}"));
            }
            None => {
                return RpcOutcome::Failed("Sign-in exited before completing".to_string());
            }
        };
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
            continue;
        };
        if let Some(agent_method) = message.get("method").and_then(Value::as_str) {
            let reply = if handle_elicitation && agent_method == "elicitation/create" {
                let params = match message.get("params") {
                    Some(params) => params,
                    None => &Value::Null,
                };
                if params.get("mode").and_then(Value::as_str) == Some("url") {
                    record_elicitation_prompt(state, params);
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "action": "accept" }
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "action": "decline" }
                    })
                }
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("Method '{agent_method}' is not implemented by KingsCode")
                    }
                })
            };
            if let Err(err) = send_jsonrpc(stdin, &reply).await {
                return RpcOutcome::Failed(err);
            }
            continue;
        }
        if id.as_str() != Some(target_id) {
            continue;
        }
        if let Some(error) = message.get("error") {
            let detail = match error.get("message").and_then(Value::as_str) {
                Some(text) => text.to_string(),
                None => "Sign-in request failed".to_string(),
            };
            return RpcOutcome::Failed(detail);
        }
        return RpcOutcome::Succeeded;
    }
}

async fn run_agent_auth(
    child: &mut Child,
    method_id: &str,
    state: &Arc<Mutex<AgentLogin>>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> RpcOutcome {
    let Some(mut stdin) = child.stdin.take() else {
        return RpcOutcome::Failed("Sign-in agent stdin pipe is unavailable".to_string());
    };
    let Some(stdout_pipe) = child.stdout.take() else {
        return RpcOutcome::Failed("Sign-in agent stdout pipe is unavailable".to_string());
    };
    let mut stdout = FramedRead::new(
        stdout_pipe,
        LinesCodec::new_with_max_length(AGENT_AUTH_MAX_LINE_BYTES),
    );
    let init = json!({
        "jsonrpc": "2.0",
        "id": "kc-login-1",
        "method": "initialize",
        "params": crate::acp::initialize_params(),
    });
    if let Err(err) = send_jsonrpc(&mut stdin, &init).await {
        return RpcOutcome::Failed(err);
    }
    match wait_for_jsonrpc_response(
        &mut stdout,
        &mut stdin,
        cancel_rx,
        "kc-login-1",
        state,
        false,
    )
    .await
    {
        RpcOutcome::Succeeded => {}
        other => return other,
    }
    let auth = json!({
        "jsonrpc": "2.0",
        "id": "kc-login-2",
        "method": "authenticate",
        "params": { "methodId": method_id },
    });
    if let Err(err) = send_jsonrpc(&mut stdin, &auth).await {
        return RpcOutcome::Failed(err);
    }
    wait_for_jsonrpc_response(
        &mut stdout,
        &mut stdin,
        cancel_rx,
        "kc-login-2",
        state,
        true,
    )
    .await
}

/// Decodes the complete UTF-8 in `pending`, leaving a split trailing character
/// for the next read.
fn take_decodable_text(pending: &mut Vec<u8>) -> String {
    let mut text = String::new();
    loop {
        let error = match std::str::from_utf8(pending) {
            Ok(valid) => {
                text.push_str(valid);
                pending.clear();
                return text;
            }
            Err(error) => error,
        };
        let valid: Vec<u8> = pending.drain(..error.valid_up_to()).collect();
        text.push_str(&String::from_utf8_lossy(&valid));
        let Some(invalid_len) = error.error_len() else {
            return text;
        };
        pending.drain(..invalid_len);
        text.push(char::REPLACEMENT_CHARACTER);
    }
}

fn spawn_output_reader<R>(mut stream: R, state: Arc<Mutex<AgentLogin>>) -> JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut buffer = [0_u8; READ_CHUNK_BYTES];
        let mut pending = Vec::new();
        loop {
            let read = match tokio::time::timeout(URL_IDLE, stream.read(&mut buffer)).await {
                Ok(read) => read,
                Err(_) => {
                    record_authorization_url(&mut state.lock(), true);
                    continue;
                }
            };
            let Ok(count) = read else {
                break;
            };
            if count == 0 {
                break;
            }
            pending.extend(buffer.iter().take(count));
            let text = take_decodable_text(&mut pending);
            let mut login = state.lock();
            login.output.push_str(&text);
            record_authorization_url(&mut login, false);
            truncate_to_tail(&mut login.output, OUTPUT_TAIL_MAX_BYTES);
        }
        record_authorization_url(&mut state.lock(), true);
    })
}

/// Terminates the whole process group. The leader is reaped only after the final
/// signal so its group id cannot be reused in between.
async fn kill_process_group(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id()
        && let Ok(pgid) = i32::try_from(pid)
    {
        let group = nix::unistd::Pid::from_raw(pgid);
        let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGTERM);
        tokio::time::sleep(KILL_GRACE).await;
        let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
    }
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        crate::process::kill_windows_process_tree(pid).await;
    } else {
        let _ = child.start_kill();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = child.start_kill();
    if tokio::time::timeout(KILL_GRACE, child.wait())
        .await
        .is_err()
    {
        warn!("timed out reaping a cancelled sign-in command");
    }
}

fn record_exit(login: &mut AgentLogin, exit: Option<std::io::Result<ExitStatus>>) {
    let Some(exit) = exit else {
        return;
    };
    let (phase, exit_code, message) = match exit {
        Ok(status) if status.success() => (AgentLoginPhase::Succeeded, status.code(), None),
        Ok(status) => (
            AgentLoginPhase::Failed,
            status.code(),
            Some(format!("Sign-in command failed with {status}")),
        ),
        Err(err) => (
            AgentLoginPhase::Failed,
            None,
            Some(format!("Could not wait for the sign-in command: {err}")),
        ),
    };
    if login.phase == AgentLoginPhase::Running {
        login.phase = phase;
        login.exit_code = exit_code;
        login.message = message;
    }
}

/// Everything needed to run one sign-in command.
pub(crate) struct LoginLaunch {
    pub(crate) agent_id: String,
    pub(crate) method: AgentAuthMethod,
    pub(crate) env: BTreeMap<String, String>,
}

impl LoginManager {
    /// Starts a sign-in command in the user's home directory, first cancelling any
    /// running one for the same agent. A successful exit invalidates its probe.
    pub(crate) async fn start(
        &self,
        launch: LoginLaunch,
        store: &CoreStore,
        probe_cache: Arc<ProbeCache>,
    ) -> Result<AgentLogin, AgentError> {
        let gate = self.start_gate.lock().await;
        if gate.is_closed {
            return Err(AgentError::ShuttingDown);
        }

        let previous: Vec<LoginHandle> = {
            let mut logins = self.logins.lock();
            // Forget older finished sign-ins so the map stays small.
            logins.retain(|_, handle| {
                handle.is_running() || handle.snapshot().agent_id != launch.agent_id
            });
            logins
                .values()
                .filter(|handle| handle.snapshot().agent_id == launch.agent_id)
                .cloned()
                .collect()
        };
        for handle in previous {
            handle.cancel().await;
        }

        let home = match launch
            .env
            .get("HOME")
            .or_else(|| launch.env.get("USERPROFILE"))
        {
            Some(home) => PathBuf::from(home),
            None => match std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
                Some(home) => PathBuf::from(home),
                None => std::env::temp_dir(),
            },
        };
        crate::acp::ensure_codex_home(&launch.env);
        let program =
            match kingscode_env::shell::resolve_command_in_env(&launch.method.command, &launch.env)
            {
                Some(path) => path,
                None => PathBuf::from(&launch.method.command),
            };
        let mut command = Command::new(program);
        kingscode_env::shell::hide_console_window(&mut command);
        command
            .args(&launch.method.args)
            .current_dir(home)
            .env_clear()
            .envs(&launch.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                return Err(AgentError::SignIn(format!(
                    "failed to start sign-in command '{}': {err}",
                    launch.method.command
                )));
            }
        };

        // Tracked so startup reconciliation reaps it after a daemon crash.
        let process_row_id = match child.id() {
            Some(pid) => match store
                .register_process(
                    None,
                    "login",
                    i64::from(pid),
                    i64::from(pid),
                    capture_leader_start_time(pid),
                )
                .await
            {
                Ok(id) => Some(id),
                Err(err) => {
                    warn!(error = %err, "failed to register sign-in process in SQLite");
                    None
                }
            },
            None => None,
        };

        let login_id = Uuid::new_v4().to_string();
        let method_id = launch.method.id;
        let state = Arc::new(Mutex::new(AgentLogin {
            login_id: login_id.clone(),
            agent_id: launch.agent_id.clone(),
            method_id: method_id.clone(),
            phase: AgentLoginPhase::Running,
            output: String::new(),
            authorization_url: None,
            user_code: None,
            exit_code: None,
            message: None,
        }));

        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        let (finished_tx, finished_rx) = watch::channel(false);

        match launch.method.kind {
            AgentAuthMethodKind::Terminal => {
                let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(64);
                if let Some(mut stdin) = child.stdin.take() {
                    tokio::spawn(async move {
                        while let Some(data) = stdin_rx.recv().await {
                            if stdin.write_all(data.as_bytes()).await.is_err()
                                || stdin.flush().await.is_err()
                            {
                                break;
                            }
                        }
                    });
                }

                let mut readers = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    readers.push(spawn_output_reader(stdout, Arc::clone(&state)));
                }
                if let Some(stderr) = child.stderr.take() {
                    readers.push(spawn_output_reader(stderr, Arc::clone(&state)));
                }

                let handle = LoginHandle {
                    state: Arc::clone(&state),
                    stdin_tx: Some(stdin_tx),
                    cancel_tx: Arc::new(cancel_tx),
                    finished_rx,
                };
                let snapshot = handle.snapshot();
                self.logins.lock().insert(login_id, handle);

                let store = store.clone();
                tokio::spawn(async move {
                    let exit = tokio::select! {
                        status = child.wait() => Some(status),
                        _ = cancel_rx.wait_for(|is_cancelled| *is_cancelled) => None,
                    };
                    if exit.is_none() {
                        kill_process_group(&mut child).await;
                    }
                    // A background grandchild can hold the pipes open, so do not wait forever.
                    for mut reader in readers {
                        if tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, &mut reader)
                            .await
                            .is_err()
                        {
                            reader.abort();
                        }
                    }
                    if let Some(row_id) = process_row_id
                        && let Err(err) = store.unregister_process(&row_id).await
                    {
                        warn!(error = %err, "failed to unregister sign-in process");
                    }
                    // Invalidate before publishing success so a client that sees it re-probes.
                    if let Some(Ok(status)) = &exit
                        && status.success()
                    {
                        probe_cache.invalidate(&launch.agent_id);
                    }
                    record_exit(&mut state.lock(), exit);
                    let _ = finished_tx.send(true);
                });

                drop(gate);
                Ok(snapshot)
            }
            AgentAuthMethodKind::Agent => {
                let mut readers = Vec::new();
                if let Some(stderr) = child.stderr.take() {
                    readers.push(spawn_output_reader(stderr, Arc::clone(&state)));
                }

                let handle = LoginHandle {
                    state: Arc::clone(&state),
                    stdin_tx: None,
                    cancel_tx: Arc::new(cancel_tx),
                    finished_rx,
                };
                let snapshot = handle.snapshot();
                self.logins.lock().insert(login_id, handle);

                let store = store.clone();
                tokio::spawn(async move {
                    let outcome =
                        run_agent_auth(&mut child, &method_id, &state, &mut cancel_rx).await;
                    if matches!(outcome, RpcOutcome::Cancelled)
                        || tokio::time::timeout(KILL_GRACE, child.wait())
                            .await
                            .is_err()
                    {
                        kill_process_group(&mut child).await;
                    }
                    for mut reader in readers {
                        if tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, &mut reader)
                            .await
                            .is_err()
                        {
                            reader.abort();
                        }
                    }
                    if let Some(row_id) = process_row_id
                        && let Err(err) = store.unregister_process(&row_id).await
                    {
                        warn!(error = %err, "failed to unregister sign-in process");
                    }
                    match outcome {
                        RpcOutcome::Succeeded => {
                            probe_cache.invalidate(&launch.agent_id);
                            let mut login = state.lock();
                            if login.phase == AgentLoginPhase::Running {
                                login.phase = AgentLoginPhase::Succeeded;
                                login.exit_code = Some(0);
                                login.message = None;
                            }
                        }
                        RpcOutcome::Cancelled => {}
                        RpcOutcome::Failed(message) => {
                            let mut login = state.lock();
                            if login.phase == AgentLoginPhase::Running {
                                let detail = if message == "Sign-in exited before completing"
                                    && !login.output.trim().is_empty()
                                {
                                    login.output.trim().to_string()
                                } else {
                                    message
                                };
                                login.phase = AgentLoginPhase::Failed;
                                login.message = Some(detail);
                            }
                        }
                    }
                    let _ = finished_tx.send(true);
                });

                drop(gate);
                Ok(snapshot)
            }
        }
    }

    fn find(&self, login_id: &str) -> Result<LoginHandle, AgentError> {
        match self.logins.lock().get(login_id) {
            Some(handle) => Ok(handle.clone()),
            None => Err(unknown_login(login_id)),
        }
    }

    pub(crate) fn status(&self, login_id: &str) -> Result<AgentLogin, AgentError> {
        match self.find(login_id) {
            Ok(handle) => Ok(handle.snapshot()),
            Err(err) => Err(err),
        }
    }

    /// Writes `data` unchanged to the command's stdin.
    pub(crate) fn input(&self, login_id: &str, data: String) -> Result<AgentLogin, AgentError> {
        let handle = match self.find(login_id) {
            Ok(handle) => handle,
            Err(err) => return Err(err),
        };
        let Some(ref stdin_tx) = handle.stdin_tx else {
            return Err(AgentError::SignIn(
                "The sign-in command is not accepting input".to_string(),
            ));
        };
        if !handle.is_running() || stdin_tx.try_send(data).is_err() {
            return Err(AgentError::SignIn(
                "The sign-in command is not accepting input".to_string(),
            ));
        }
        Ok(handle.snapshot())
    }

    pub(crate) async fn cancel(&self, login_id: &str) -> Result<AgentLogin, AgentError> {
        let handle = match self.find(login_id) {
            Ok(handle) => handle,
            Err(err) => return Err(err),
        };
        handle.cancel().await;
        Ok(handle.snapshot())
    }

    /// Cancels every sign-in and refuses new ones.
    pub(crate) async fn shutdown(&self) {
        let mut gate = self.start_gate.lock().await;
        gate.is_closed = true;
        let handles: Vec<LoginHandle> = self.logins.lock().values().cloned().collect();
        futures_util::future::join_all(handles.iter().map(LoginHandle::cancel)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::{extract_device_code, find_authorization_url, take_decodable_text};

    #[test]
    fn finds_first_url_and_reports_whether_it_is_complete() {
        assert_eq!(
            find_authorization_url("open (https://a.example/x?y=1) or https://b.example\n"),
            Some(("https://a.example/x?y=1", true))
        );
        assert_eq!(
            find_authorization_url("visit \u{1b}[4mhttps://a.example/x\u{1b}[0m"),
            Some(("https://a.example/x", true))
        );
        assert_eq!(
            find_authorization_url("visit https://a.exa"),
            Some(("https://a.exa", false))
        );
        assert_eq!(find_authorization_url("https:// http://a.example"), None);
    }

    #[test]
    fn keeps_split_utf8_characters_for_the_next_read() {
        let mut pending = vec![b'a', 0xFF, b'b', 0xE2, 0x9C];
        assert_eq!(take_decodable_text(&mut pending), "a\u{FFFD}b");
        pending.push(0x93);
        assert_eq!(take_decodable_text(&mut pending), "\u{2713}");
        assert!(pending.is_empty());
    }

    #[test]
    fn extracts_device_code_from_elicitation_message() {
        assert_eq!(
            extract_device_code("Sign in to ChatGPT and enter this code: ABCD-1234."),
            Some("ABCD-1234".to_string())
        );
        assert_eq!(
            extract_device_code("CODE:  ZXCV-9999 "),
            Some("ZXCV-9999".to_string())
        );
        assert_eq!(extract_device_code("Open the browser to continue."), None);
        assert_eq!(extract_device_code("Enter code: ..."), None);
    }
}
