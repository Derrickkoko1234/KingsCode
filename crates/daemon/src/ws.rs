//! Multiplexed WebSocket RPC handler (`GET /ws`) with 4 MB frame limit,
//! 5-second constant-time first-frame auth, race-free `thread.subscribe`,
//! lag detection (`resync_required`), and global `threads.subscribe`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use kingscode_agents::AgentError;
use kingscode_core::{CoreError, ThreadBroadcastItem};
use kingscode_protocol::{
    AgentInstallParams, AgentInstallResult, AgentLoginIdParams, AgentLoginInputParams,
    AgentLoginResult, AgentLoginStartParams, AgentLogoutParams, AgentProbeParams, AgentProbeResult,
    ApprovalRespondParams, ApprovalRespondResult, ClientFrame, PROTOCOL_VERSION, ProjectAddParams,
    ProjectAddResult, ProjectListResult, ProjectRemoveParams, ProjectRemoveResult,
    ProjectUpdateParams, ProjectUpdateResult, RpcError, ServerFrame, SystemSettingsGetResult,
    SystemSettingsSetParams, SystemSettingsSetResult, SystemUiSettingsGetResult,
    SystemUiSettingsSetParams, SystemUiSettingsSetResult, ThreadArchiveParams, ThreadArchiveResult,
    ThreadCreateParams, ThreadCreateResult, ThreadDeleteParams, ThreadDeleteResult,
    ThreadGetParams, ThreadGetResult, ThreadListParams, ThreadListResult, ThreadRenameParams,
    ThreadRenameResult, ThreadSubscribeParams, ThreadUnsubscribeParams, ThreadUnsubscribeResult,
    ThreadsSubscribeResult, TurnInterruptParams, TurnInterruptResult, TurnSendParams,
    TurnSendResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::DaemonState;

const MAX_WS_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

pub async fn ws_upgrade_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<DaemonState>>,
) -> Response {
    ws.max_message_size(MAX_WS_MESSAGE_BYTES)
        .on_upgrade(move |socket| handle_ws_connection(socket, state))
}

fn parse_params<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    match serde_json::from_value(params) {
        Ok(val) => Ok(val),
        Err(err) => Err(RpcError {
            code: "invalid_params".to_string(),
            message: format!("Invalid RPC params: {err}"),
        }),
    }
}

fn serialize_result<T: Serialize>(value: T) -> Result<Value, RpcError> {
    match serde_json::to_value(value) {
        Ok(val) => Ok(val),
        Err(err) => Err(RpcError {
            code: "internal_error".to_string(),
            message: format!("Failed to serialize RPC result: {err}"),
        }),
    }
}

fn map_core_error(err: CoreError) -> RpcError {
    let code = match err {
        CoreError::NotFound(_) => "not_found",
        CoreError::InvalidInput(_) => "invalid_params",
        CoreError::InvalidState(_) => "invalid_state",
        CoreError::Database(_) | CoreError::Io(_) | CoreError::Serialization(_) => "internal_error",
    };
    RpcError {
        code: code.to_string(),
        message: err.to_string(),
    }
}

fn map_agent_error(err: AgentError) -> RpcError {
    let code = match err {
        AgentError::Core(core_err) => return map_core_error(core_err),
        AgentError::ThreadBusy => "thread_busy",
        AgentError::ShuttingDown => "shutting_down",
        AgentError::ActorUnavailable
        | AgentError::InvalidState(_)
        | AgentError::SignIn(_)
        | AgentError::Install(_) => "agent_error",
    };
    RpcError {
        code: code.to_string(),
        message: err.to_string(),
    }
}

async fn send_frame(out_tx: &mpsc::Sender<ServerFrame>, frame: ServerFrame) {
    let _ = out_tx.send(frame).await;
}

fn response_frame(id: String, response: Result<Value, RpcError>) -> ServerFrame {
    match response {
        Ok(result) => ServerFrame::Res {
            id,
            ok: true,
            result: Some(result),
            error: None,
        },
        Err(error) => ServerFrame::Res {
            id,
            ok: false,
            result: None,
            error: Some(error),
        },
    }
}

/// RPCs that may wait on an agent process for many seconds. They run off the read
/// loop so they cannot delay `turn.interrupt` or `approval.respond`.
fn runs_in_background(method: &str) -> bool {
    matches!(
        method,
        "agent.probe"
            | "agent.login.start"
            | "agent.logout"
            | "agent.install.cancel"
            | "agent.install.remove"
    )
}

fn spawn_thread_forwarder(
    thread_id: String,
    mut live_rx: broadcast::Receiver<ThreadBroadcastItem>,
    mut last_replayed_seq: i64,
    out_tx: mpsc::Sender<ServerFrame>,
) -> JoinHandle<()> {
    let topic = format!("thread:{thread_id}");
    tokio::spawn(async move {
        loop {
            match live_rx.recv().await {
                Ok(ThreadBroadcastItem::Durable(record)) => {
                    if record.seq <= last_replayed_seq {
                        continue;
                    }
                    last_replayed_seq = record.seq;
                    if out_tx
                        .send(ServerFrame::Event {
                            topic: topic.clone(),
                            seq: record.seq,
                            event: record.event,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(ThreadBroadcastItem::Delta(delta)) => {
                    if out_tx
                        .send(ServerFrame::Delta {
                            topic: topic.clone(),
                            delta,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!(
                        thread_id = %thread_id,
                        skipped,
                        "thread subscriber lagged; requesting resync"
                    );
                    let _ = out_tx
                        .send(ServerFrame::ResyncRequired {
                            thread_id: thread_id.clone(),
                            reason: format!(
                                "Broadcast channel lagged by {skipped} messages; re-subscribe required"
                            ),
                        })
                        .await;
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

fn spawn_global_forwarder(
    mut rx: broadcast::Receiver<kingscode_core::GlobalBroadcastItem>,
    out_tx: mpsc::Sender<ServerFrame>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(item) => {
                    if out_tx
                        .send(ServerFrame::Event {
                            topic: "threads".to_string(),
                            seq: item.seq,
                            event: item.event,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

struct ConnectionSubscriptions {
    thread_tasks: HashMap<String, JoinHandle<()>>,
    global_task: Option<JoinHandle<()>>,
}

impl ConnectionSubscriptions {
    fn new() -> Self {
        Self {
            thread_tasks: HashMap::new(),
            global_task: None,
        }
    }

    fn clear_all(&mut self) {
        for (_, handle) in self.thread_tasks.drain() {
            handle.abort();
        }
        if let Some(handle) = self.global_task.take() {
            handle.abort();
        }
    }
}

async fn handle_ws_connection(socket: WebSocket, state: Arc<DaemonState>) {
    let (mut ws_sink, mut ws_stream) = socket.split();

    // First-frame authentication with bounded timeout.
    let auth_frame_res = tokio::time::timeout(
        Duration::from_millis(state.ws_auth_timeout_ms),
        ws_stream.next(),
    )
    .await;

    let first_msg = match auth_frame_res {
        Ok(Some(Ok(msg))) => msg,
        Ok(Some(Err(_))) | Ok(None) => return,
        Err(_) => {
            if let Ok(text) = serde_json::to_string(&ServerFrame::AuthErr {
                message: "WebSocket authentication timed out".to_string(),
            }) {
                let _ = ws_sink.send(Message::Text(text.into())).await;
            }
            let _ = ws_sink.close().await;
            return;
        }
    };

    let auth_ok = match first_msg {
        Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
            Ok(ClientFrame::Auth { token }) => state.token.verify_constant_time(&token),
            _ => false,
        },
        _ => false,
    };

    if !auth_ok {
        if let Ok(text) = serde_json::to_string(&ServerFrame::AuthErr {
            message: "Invalid authentication token".to_string(),
        }) {
            let _ = ws_sink.send(Message::Text(text.into())).await;
        }
        let _ = ws_sink.close().await;
        return;
    }

    if let Ok(text) = serde_json::to_string(&ServerFrame::AuthOk {
        protocol_version: PROTOCOL_VERSION,
    }) && ws_sink.send(Message::Text(text.into())).await.is_err()
    {
        return;
    }

    let (out_tx, mut out_rx) = mpsc::channel::<ServerFrame>(1024);
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            let Ok(text) = serde_json::to_string(&frame) else {
                continue;
            };
            if ws_sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
        let _ = ws_sink.close().await;
    });

    let mut subs = ConnectionSubscriptions::new();

    while let Some(msg_res) = ws_stream.next().await {
        let msg = match msg_res {
            Ok(msg) => msg,
            Err(err) => {
                debug!(error = %err, "websocket read error");
                break;
            }
        };

        match msg {
            Message::Text(text) => {
                let frame: ClientFrame = match serde_json::from_str(&text) {
                    Ok(frame) => frame,
                    Err(err) => {
                        debug!(error = %err, "invalid client WebSocket frame");
                        continue;
                    }
                };
                match frame {
                    ClientFrame::Auth { .. } => {
                        send_frame(
                            &out_tx,
                            ServerFrame::AuthErr {
                                message: "Already authenticated".to_string(),
                            },
                        )
                        .await;
                    }
                    ClientFrame::Req { id, method, params } => {
                        if runs_in_background(&method) {
                            let state = Arc::clone(&state);
                            // Weak so a pending probe does not keep a closed socket open.
                            let reply_tx = out_tx.downgrade();
                            tokio::spawn(async move {
                                let response = dispatch_agent_rpc(&state, &method, params).await;
                                if let Some(reply_tx) = reply_tx.upgrade() {
                                    send_frame(&reply_tx, response_frame(id, response)).await;
                                }
                            });
                            continue;
                        }
                        let response =
                            dispatch_rpc(&state, &method, params, &out_tx, &mut subs).await;
                        send_frame(&out_tx, response_frame(id, response)).await;
                    }
                }
            }
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => continue,
        }
    }

    subs.clear_all();
    drop(out_tx);
    let _ = writer_task.await;
}

async fn dispatch_rpc(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
    out_tx: &mpsc::Sender<ServerFrame>,
    subs: &mut ConnectionSubscriptions,
) -> Result<Value, RpcError> {
    if state.shutting_down.load(Ordering::SeqCst) {
        return Err(RpcError {
            code: "shutting_down".to_string(),
            message: "Daemon is shutting down".to_string(),
        });
    }

    match method {
        "system.info" => serialize_result(state.system_info()),
        "system.env_health" => {
            let refresh = match params.get("refresh").and_then(Value::as_bool) {
                Some(b) => b,
                None => false,
            };
            let health = if refresh {
                state.env_resolver.refresh_now().await
            } else {
                state.env_resolver.current_health()
            };
            serialize_result(health)
        }
        "system.settings_get" => {
            let settings = match state.store.get_settings().await {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(SystemSettingsGetResult { settings })
        }
        "system.settings_set" => {
            let parsed: SystemSettingsSetParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let previous = match state.store.get_settings().await {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            let saved = match state.store.set_settings(&parsed.settings).await {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            state
                .agent_manager
                .invalidate_changed_agents(&previous.acp_agents, &saved.acp_agents);
            state.env_resolver.set_acp_agents(saved.acp_agents.clone());
            state.env_resolver.spawn_background_refresh();
            serialize_result(SystemSettingsSetResult { settings: saved })
        }
        "system.ui_settings_get" => {
            let settings = match state.store.get_ui_settings().await {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(SystemUiSettingsGetResult { settings })
        }
        "system.ui_settings_set" => {
            let parsed: SystemUiSettingsSetParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let saved = match state.store.set_ui_settings(&parsed.settings).await {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(SystemUiSettingsSetResult { settings: saved })
        }
        "project.list" => {
            let projects = match state.store.list_projects().await {
                Ok(list) => list,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ProjectListResult { projects })
        }
        "project.add" => {
            let parsed: ProjectAddParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let project = match state.store.add_project(parsed).await {
                Ok(p) => p,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ProjectAddResult { project })
        }
        "project.update" => {
            let parsed: ProjectUpdateParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let project = match state.store.update_project(parsed).await {
                Ok(p) => p,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ProjectUpdateResult { project })
        }
        "project.remove" => {
            let parsed: ProjectRemoveParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let removed = match state.store.remove_project(&parsed.project_id).await {
                Ok(r) => r,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ProjectRemoveResult { removed })
        }
        "thread.list" => {
            let parsed: ThreadListParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let include_archived = match parsed.include_archived {
                Some(b) => b,
                None => false,
            };
            let threads = match state
                .store
                .list_threads(parsed.project_id.as_deref(), include_archived)
                .await
            {
                Ok(list) => list,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ThreadListResult { threads })
        }
        "thread.create" => {
            let parsed: ThreadCreateParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let settings = match state.store.get_settings().await {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            let thread = match state
                .store
                .create_thread(parsed, &settings.default_agent_id)
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ThreadCreateResult { thread })
        }
        "thread.get" => {
            let parsed: ThreadGetParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let thread = match state.store.get_thread(&parsed.thread_id).await {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            let turns = match state.store.list_turns(&parsed.thread_id).await {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            let pending_approvals = match state
                .store
                .list_pending_approvals(Some(&parsed.thread_id))
                .await
            {
                Ok(a) => a,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ThreadGetResult {
                thread,
                turns,
                pending_approvals,
            })
        }
        "thread.rename" => {
            let parsed: ThreadRenameParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let thread = match state
                .store
                .rename_thread(&parsed.thread_id, &parsed.title)
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ThreadRenameResult { thread })
        }
        "thread.archive" => {
            let parsed: ThreadArchiveParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let thread = match state
                .store
                .archive_thread(&parsed.thread_id, parsed.archived)
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ThreadArchiveResult { thread })
        }
        "thread.delete" => {
            let parsed: ThreadDeleteParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let _ = state.agent_manager.interrupt_turn(&parsed.thread_id).await;
            let deleted = match state.store.delete_thread(&parsed.thread_id).await {
                Ok(d) => d,
                Err(err) => return Err(map_core_error(err)),
            };
            if let Some(handle) = subs.thread_tasks.remove(&parsed.thread_id) {
                handle.abort();
            }
            serialize_result(ThreadDeleteResult { deleted })
        }
        "thread.subscribe" => {
            let parsed: ThreadSubscribeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let after_seq = match parsed.after_seq {
                Some(seq) if seq >= 0 => seq,
                _ => 0,
            };
            let sub = match state
                .store
                .subscribe_thread(&parsed.thread_id, after_seq)
                .await
            {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            if let Some(old_handle) = subs.thread_tasks.remove(&parsed.thread_id) {
                old_handle.abort();
            }
            let handle = spawn_thread_forwarder(
                parsed.thread_id.clone(),
                sub.live_rx,
                sub.initial.last_replayed_seq,
                out_tx.clone(),
            );
            subs.thread_tasks.insert(parsed.thread_id, handle);
            serialize_result(sub.initial)
        }
        "thread.unsubscribe" => {
            let parsed: ThreadUnsubscribeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let unsubscribed = if let Some(handle) = subs.thread_tasks.remove(&parsed.thread_id) {
                handle.abort();
                true
            } else {
                false
            };
            serialize_result(ThreadUnsubscribeResult { unsubscribed })
        }
        "threads.subscribe" => {
            let rx = state.store.subscribe_global_threads();
            if let Some(old_handle) = subs.global_task.take() {
                old_handle.abort();
            }
            let projects = match state.store.list_projects().await {
                Ok(list) => list,
                Err(err) => return Err(map_core_error(err)),
            };
            let threads = match state.store.list_threads(None, false).await {
                Ok(list) => list,
                Err(err) => return Err(map_core_error(err)),
            };
            let pending = match state.store.list_pending_approvals(None).await {
                Ok(list) => list,
                Err(err) => return Err(map_core_error(err)),
            };
            let count = match u32::try_from(pending.len()) {
                Ok(n) => n,
                Err(_) => u32::MAX,
            };
            subs.global_task = Some(spawn_global_forwarder(rx, out_tx.clone()));
            serialize_result(ThreadsSubscribeResult {
                projects,
                threads,
                pending_approvals_count: count,
            })
        }
        "turn.send" => {
            let parsed: TurnSendParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let attachments = match parsed.attachments {
                Some(list) => list,
                None => Vec::new(),
            };
            let config_values = match parsed.config_values {
                Some(list) => list,
                None => Vec::new(),
            };
            let turn = match state
                .agent_manager
                .send_turn(
                    &parsed.thread_id,
                    parsed.text,
                    attachments,
                    parsed.model,
                    config_values,
                    parsed.message_id,
                )
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(TurnSendResult { turn })
        }
        "turn.interrupt" => {
            let parsed: TurnInterruptParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let interrupted = match state.agent_manager.interrupt_turn(&parsed.thread_id).await {
                Ok(b) => b,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(TurnInterruptResult { interrupted })
        }
        "approval.respond" => {
            let parsed: ApprovalRespondParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let res = match state
                .agent_manager
                .respond_approval(&parsed.approval_id, parsed.decision)
                .await
            {
                Ok(r) => r,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(ApprovalRespondResult {
                approval: res.approval,
                already_resolved: res.already_resolved,
            })
        }
        other if other.starts_with("agent.") => dispatch_agent_rpc(state, other, params).await,
        other => Err(unknown_method(other)),
    }
}

fn unknown_method(method: &str) -> RpcError {
    RpcError {
        code: "method_not_found".to_string(),
        message: format!("Unknown RPC method '{method}'"),
    }
}

/// Agent probe and sign-in RPCs, which need no connection subscription state.
async fn dispatch_agent_rpc(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    if state.shutting_down.load(Ordering::SeqCst) {
        return Err(RpcError {
            code: "shutting_down".to_string(),
            message: "Daemon is shutting down".to_string(),
        });
    }

    match method {
        "agent.probe" => {
            let parsed: AgentProbeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let refresh = parsed.refresh == Some(true);
            let probe = match state.agent_manager.probe(&parsed.agent_id, refresh).await {
                Ok(p) => p,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(AgentProbeResult { probe })
        }
        "agent.login.start" => {
            let parsed: AgentLoginStartParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let login = match state
                .agent_manager
                .login_start(&parsed.agent_id, parsed.method_id)
                .await
            {
                Ok(l) => l,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(AgentLoginResult { login })
        }
        "agent.login.status" => {
            let parsed: AgentLoginIdParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let login = match state.agent_manager.login_status(&parsed.login_id) {
                Ok(l) => l,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(AgentLoginResult { login })
        }
        "agent.login.input" => {
            let parsed: AgentLoginInputParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let login = match state
                .agent_manager
                .login_input(&parsed.login_id, parsed.data)
            {
                Ok(l) => l,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(AgentLoginResult { login })
        }
        "agent.login.cancel" => {
            let parsed: AgentLoginIdParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let login = match state.agent_manager.login_cancel(&parsed.login_id).await {
                Ok(l) => l,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(AgentLoginResult { login })
        }
        "agent.logout" => {
            let parsed: AgentLogoutParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let probe = match state.agent_manager.logout(&parsed.agent_id).await {
                Ok(p) => p,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(AgentProbeResult { probe })
        }
        "agent.install.status"
        | "agent.install.start"
        | "agent.install.cancel"
        | "agent.install.remove" => {
            let parsed: AgentInstallParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let manager = &state.agent_manager;
            let result = match method {
                "agent.install.start" => manager.install_start(&parsed.agent_id).await,
                "agent.install.cancel" => manager.install_cancel(&parsed.agent_id).await,
                "agent.install.remove" => manager.install_remove(&parsed.agent_id).await,
                _ => manager.install_status(&parsed.agent_id).await,
            };
            match result {
                Ok(install) => serialize_result(AgentInstallResult { install }),
                Err(err) => Err(map_agent_error(err)),
            }
        }
        other => Err(unknown_method(other)),
    }
}
