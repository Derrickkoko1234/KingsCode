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
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use kingscode_agents::text_generation::{
    BranchNamingMode, branch_name_prompt, prompt_suggestion_prompt, thread_title_prompt,
};
use kingscode_agents::{AgentError, TurnStartSignal};
use kingscode_core::queue::NewQueuedMessage;
use kingscode_core::{CoreError, ThreadBroadcastItem};
use kingscode_protocol::{
    AgentInstallParams, AgentInstallResult, AgentLoginIdParams, AgentLoginInputParams,
    AgentLoginResult, AgentLoginStartParams, AgentLogoutParams, AgentProbeParams, AgentProbeResult,
    AgentRegistrySearchParams, AgentRegistrySearchResult, ApprovalRespondParams,
    ApprovalRespondResult, ApprovalRulesDeleteParams, ApprovalRulesDeleteResult,
    ApprovalRulesListParams, ApprovalRulesListResult, ApprovalRulesUpsertParams,
    ApprovalRulesUpsertResult, AttachmentCreateAssetUrlParams, AttachmentCreateAssetUrlResult,
    AttachmentCreateUploadParams, AttachmentCreateUploadResult, AttachmentDeleteParams,
    AttachmentDeleteResult, AttachmentPersistInlineParams, AttachmentPersistInlineResult,
    AttachmentRef, BlobReadParams, BlobReadResult, BranchNamingModeParam, ClientFrame,
    DurableEvent, EphemeralDelta, GhAuthAccount, PROTOCOL_VERSION, ProjectAddParams,
    ProjectAddResult, ProjectCreateNewParams, ProjectCreateNewResult, ProjectEnsureScratchResult,
    ProjectListResult, ProjectRemoveParams, ProjectRemoveResult, ProjectUpdateParams,
    ProjectUpdateResult, ProviderKind, RpcError, ServerFrame, SystemEnvHealthParams,
    SystemKeybindingsGetResult, SystemKeybindingsSetParams, SystemKeybindingsSetResult,
    SystemSettingsGetResult, SystemSettingsSetParams, SystemSettingsSetResult,
    SystemSourceControlDiscoveryResult, SystemUiSettingsGetResult, SystemUiSettingsSetParams,
    SystemUiSettingsSetResult, TelemetryConsent, TelemetrySetConsentParams,
    TelemetrySetConsentResult, TelemetryTrackParams, TelemetryTrackResult, ThreadArchiveParams,
    ThreadArchiveResult, ThreadCreateParams, ThreadCreateResult, ThreadDeleteParams,
    ThreadDeleteResult, ThreadForkParams, ThreadForkResult, ThreadGenerateBranchNameParams,
    ThreadGenerateBranchNameResult, ThreadGenerateTitleParams, ThreadGenerateTitleResult,
    ThreadGetParams, ThreadGetResult, ThreadHistoryPageParams, ThreadLimitRecoveryParams,
    ThreadLimitRecoveryResult, ThreadListParams, ThreadListResult, ThreadOrganizeParams,
    ThreadOrganizeResult, ThreadRenameParams, ThreadRenameResult, ThreadSearchMessagesParams,
    ThreadSetInteractionModeParams, ThreadSetInteractionModeResult, ThreadSetRuntimeModeParams,
    ThreadSetRuntimeModeResult, ThreadStatus, ThreadSubscribeParams, ThreadSuggestPromptParams,
    ThreadSuggestPromptResult, ThreadToolOutputParams, ThreadUnsubscribeParams,
    ThreadUnsubscribeResult, ThreadUpdateModelParams, ThreadUpdateModelResult,
    ThreadUpdateWorkspaceParams, ThreadUpdateWorkspaceResult, ThreadsSubscribeResult,
    TurnFollowUpResult, TurnForceStopParams, TurnForceStopResult, TurnInterruptParams,
    TurnInterruptResult, TurnQueueCancelParams, TurnQueueCancelResult, TurnQueueEditParams,
    TurnQueueReorderParams, TurnQueueResult, TurnQueueStartParams, TurnRollbackParams,
    TurnRollbackResult, TurnSendParams, TurnSendResult, TurnStatus, UsageSummaryParams,
    UserInputRespondParams, UserInputRespondResult, WorkspaceMode,
};
use kingscode_protocol::{AppSettings, OutboundNotificationSettings};
use kingscode_usage::{UsageDirectories, UsageError};
use parking_lot::Mutex;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::DaemonState;

const MAX_WS_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_BLOB_READ_RPC_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES_PER_TURN: usize = 80 * 1024 * 1024;
const WS_MAIN_OUTBOUND_CAPACITY: usize = 1024;
const WS_PTY_OUTBOUND_CAPACITY: usize = 256;
/// Frames written before one socket flush.
const MAX_WS_WRITE_BATCH: usize = 64;
/// Queued stream deltas stop joining once a frame's text reaches this size.
const MAX_MERGED_DELTA_BYTES: usize = 64 * 1024;

/// Parse a notification destination without including its value in diagnostics.
/// Empty destinations disable that delivery channel.
pub(crate) fn notification_url(value: &str, is_gateway: bool) -> Option<reqwest::Url> {
    let Some((_, location)) = value.trim().split_once("://") else {
        return None;
    };
    let Some(authority) = location.split(['/', '\\', '?', '#']).next() else {
        return None;
    };
    // URL normalization removes an empty userinfo marker.
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let url = match reqwest::Url::parse(value) {
        Ok(url) => url,
        Err(_) => return None,
    };
    if url.authority().contains('@') || url.fragment().is_some() {
        return None;
    }
    if is_gateway {
        if url.scheme() != "https" || url.query().is_some() || url.path() != "/" {
            return None;
        }
    } else if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    if url.host_str().is_none() {
        return None;
    }
    Some(url)
}

fn validate_notification_settings(settings: &OutboundNotificationSettings) -> Result<(), RpcError> {
    let valid_gateway =
        settings.gateway_url.is_empty() || notification_url(&settings.gateway_url, true).is_some();
    if !valid_gateway {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "Invalid outbound notification gateway URL".to_string(),
        });
    }
    let valid_webhook =
        settings.webhook_url.is_empty() || notification_url(&settings.webhook_url, false).is_some();
    if !valid_webhook {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "Invalid outbound notification webhook URL".to_string(),
        });
    }
    Ok(())
}

fn has_notification_settings_param(params: &Value) -> bool {
    params
        .get("settings")
        .and_then(Value::as_object)
        .is_some_and(|settings| settings.contains_key("outboundNotifications"))
}

fn preserve_omitted_notification_settings(
    has_notification_settings: bool,
    requested: &mut SystemSettingsSetParams,
    persisted: &AppSettings,
) {
    if !has_notification_settings {
        requested.settings.outbound_notifications = persisted.outbound_notifications.clone();
    }
}

fn redact_notification_destinations(auth: &crate::auth::AuthContext, settings: &mut AppSettings) {
    if !auth.has(crate::auth_scope::AuthScope::SettingsWrite) {
        settings.outbound_notifications.gateway_url.clear();
        settings.outbound_notifications.webhook_url.clear();
    }
}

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

pub(crate) fn map_core_error(err: CoreError) -> RpcError {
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

/// After a thread switches to another agent: stops the previous agent's live session so the
/// next turn starts the new one, and hands the new agent the conversation so far with that
/// turn (agents cannot read each other's sessions).
async fn hand_thread_to_new_agent(
    state: &Arc<DaemonState>,
    thread: &kingscode_protocol::Thread,
) -> Result<(), RpcError> {
    match state.agent_manager.hand_off_conversation(&thread.id).await {
        Ok(()) => Ok(()),
        Err(err) => Err(map_agent_error(err)),
    }
}

pub(crate) fn map_agent_error(err: AgentError) -> RpcError {
    let code = match err {
        AgentError::Core(core_err) => return map_core_error(core_err),
        AgentError::ThreadBusy => "thread_busy",
        AgentError::ShuttingDown => "shutting_down",
        AgentError::ActorUnavailable
        | AgentError::InvalidState(_)
        | AgentError::SignIn(_)
        | AgentError::Install(_)
        | AgentError::TextGeneration(_) => "agent_error",
    };
    RpcError {
        code: code.to_string(),
        message: err.to_string(),
    }
}

pub(crate) enum WsOutbound {
    Text(Box<ServerFrame>),
    /// A frame already encoded as JSON by the task that produced it, so large RPC results
    /// don't hold up the connection's single writer while they serialize.
    Json(String),
    Binary(Vec<u8>),
}

impl WsOutbound {
    pub(crate) fn text(frame: ServerFrame) -> Self {
        Self::Text(Box::new(frame))
    }
}

/// Encodes `[1][pty_id_len][pty_id_utf8][payload]` for binary WS PTY frames.
pub(crate) fn encode_pty_binary_frame(pty_id: &str, payload: &[u8]) -> Option<Vec<u8>> {
    let id_bytes = pty_id.as_bytes();
    let Ok(id_len) = u8::try_from(id_bytes.len()) else {
        return None;
    };
    let mut frame = Vec::with_capacity(2 + id_bytes.len() + payload.len());
    frame.push(1u8);
    frame.push(id_len);
    frame.extend_from_slice(id_bytes);
    frame.extend_from_slice(payload);
    Some(frame)
}

fn decode_pty_binary_frame(bytes: &[u8]) -> Option<(&str, &[u8])> {
    if bytes.first().copied() != Some(1u8) {
        return None;
    }
    let Some(&len_byte) = bytes.get(1) else {
        return None;
    };
    let id_end = 2usize.saturating_add(usize::from(len_byte));
    let Some(id_bytes) = bytes.get(2..id_end) else {
        return None;
    };
    let Ok(pty_id) = std::str::from_utf8(id_bytes) else {
        return None;
    };
    let Some(payload) = bytes.get(id_end..) else {
        return None;
    };
    Some((pty_id, payload))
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

/// Appends `incoming` to `existing` when both stream into the same block (same kind, turn,
/// message or call, and content index), the way the client's delta batcher joins them.
/// Returns `incoming` untouched when they don't belong together.
fn merge_stream_delta(
    existing: &mut EphemeralDelta,
    incoming: EphemeralDelta,
) -> Option<EphemeralDelta> {
    match (existing, incoming) {
        (
            EphemeralDelta::TextDelta {
                turn_id,
                message_id,
                content_index,
                text,
                ..
            },
            EphemeralDelta::TextDelta {
                turn_id: next_turn_id,
                message_id: next_message_id,
                content_index: next_content_index,
                text: next_text,
                ..
            },
        )
        | (
            EphemeralDelta::ThinkingDelta {
                turn_id,
                message_id,
                content_index,
                text,
                ..
            },
            EphemeralDelta::ThinkingDelta {
                turn_id: next_turn_id,
                message_id: next_message_id,
                content_index: next_content_index,
                text: next_text,
                ..
            },
        )
        | (
            EphemeralDelta::ToolOutputDelta {
                turn_id,
                call_id: message_id,
                content_index,
                chunk: text,
                ..
            },
            EphemeralDelta::ToolOutputDelta {
                turn_id: next_turn_id,
                call_id: next_message_id,
                content_index: next_content_index,
                chunk: next_text,
                ..
            },
        ) if *turn_id == next_turn_id
            && *message_id == next_message_id
            && *content_index == next_content_index
            && text.len() + next_text.len() <= MAX_MERGED_DELTA_BYTES =>
        {
            text.push_str(&next_text);
            None
        }
        (_, incoming) => Some(incoming),
    }
}

fn spawn_thread_forwarder(
    thread_id: String,
    mut live_rx: broadcast::Receiver<ThreadBroadcastItem>,
    mut last_replayed_seq: i64,
    out_tx: mpsc::Sender<WsOutbound>,
    start_after: Option<tokio::sync::oneshot::Receiver<()>>,
) -> JoinHandle<()> {
    let topic = format!("thread:{thread_id}");
    tokio::spawn(async move {
        if let Some(rx) = start_after {
            let _ = rx.await;
        }
        // An item read while merging deltas that didn't merge; handled on the next pass.
        let mut held: Option<Result<ThreadBroadcastItem, broadcast::error::RecvError>> = None;
        loop {
            let received = match held.take() {
                Some(item) => item,
                None => live_rx.recv().await,
            };
            match received {
                Ok(ThreadBroadcastItem::Durable(record)) => {
                    if record.seq <= last_replayed_seq {
                        continue;
                    }
                    last_replayed_seq = record.seq;
                    if out_tx
                        .send(WsOutbound::text(ServerFrame::Event {
                            topic: topic.clone(),
                            seq: record.seq,
                            event: Box::new(record.event),
                        }))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(ThreadBroadcastItem::Delta(mut delta)) => {
                    // Join the deltas already queued behind this one into one frame, without
                    // waiting for more: a busy stream or slow socket sends fewer, larger frames.
                    loop {
                        match live_rx.try_recv() {
                            Ok(ThreadBroadcastItem::Delta(next)) => {
                                if let Some(unmerged) = merge_stream_delta(&mut delta, next) {
                                    held = Some(Ok(ThreadBroadcastItem::Delta(unmerged)));
                                    break;
                                }
                            }
                            Ok(other) => {
                                held = Some(Ok(other));
                                break;
                            }
                            Err(broadcast::error::TryRecvError::Empty) => break,
                            Err(broadcast::error::TryRecvError::Lagged(skipped)) => {
                                held = Some(Err(broadcast::error::RecvError::Lagged(skipped)));
                                break;
                            }
                            Err(broadcast::error::TryRecvError::Closed) => {
                                held = Some(Err(broadcast::error::RecvError::Closed));
                                break;
                            }
                        }
                    }
                    if out_tx
                        .send(WsOutbound::text(ServerFrame::Delta {
                            topic: topic.clone(),
                            delta,
                        }))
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
                        .send(WsOutbound::text(ServerFrame::ResyncRequired {
                            thread_id: thread_id.clone(),
                            reason: format!(
                                "Broadcast channel lagged by {skipped} messages; re-subscribe required"
                            ),
                        }))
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
    out_tx: mpsc::Sender<WsOutbound>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(item) => {
                    if out_tx
                        .send(WsOutbound::text(ServerFrame::Event {
                            topic: "threads".to_string(),
                            seq: item.seq,
                            event: Box::new(item.event),
                        }))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    // A dropped `thread_updated` would leave a thread out of the client's list
                    // until reload, so the client re-subscribes for a fresh snapshot. Forwarding
                    // continues meanwhile; the re-subscribe replaces this task.
                    warn!(skipped, "threads subscriber lagged; requesting resync");
                    if out_tx
                        .send(WsOutbound::text(ServerFrame::ThreadsResyncRequired {
                            reason: format!(
                                "Broadcast channel lagged by {skipped} messages; re-subscribe required"
                            ),
                        }))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

pub(crate) struct PtySubHandles {
    pub(crate) is_attached: bool,
    pub(crate) output_task: JoinHandle<()>,
    pub(crate) event_task: JoinHandle<()>,
}

#[derive(Default)]
struct VersionedTask {
    handle: Option<JoinHandle<()>>,
    seq: u64,
}

impl VersionedTask {
    fn set(
        &mut self,
        handle: JoinHandle<()>,
        req_seq: u64,
        closed: bool,
    ) -> Option<JoinHandle<()>> {
        if closed || req_seq < self.seq {
            return Some(handle);
        }
        self.seq = req_seq;
        self.handle.replace(handle)
    }

    fn remove(&mut self, req_seq: u64) -> Option<JoinHandle<()>> {
        if req_seq < self.seq {
            return None;
        }
        self.seq = req_seq;
        self.handle.take()
    }
}

#[derive(Default)]
struct VersionedTaskMap {
    tasks: HashMap<String, JoinHandle<()>>,
    seqs: HashMap<String, u64>,
}

impl VersionedTaskMap {
    fn set(
        &mut self,
        key: String,
        handle: JoinHandle<()>,
        req_seq: u64,
        closed: bool,
    ) -> Option<JoinHandle<()>> {
        let latest = match self.seqs.get(&key) {
            Some(&seq) => seq,
            None => 0,
        };
        if closed || req_seq < latest {
            return Some(handle);
        }
        self.seqs.insert(key.clone(), req_seq);
        self.tasks.insert(key, handle)
    }

    fn remove(&mut self, key: &str, req_seq: u64) -> Option<JoinHandle<()>> {
        let latest = match self.seqs.get(key) {
            Some(&seq) => seq,
            None => 0,
        };
        if req_seq < latest {
            return None;
        }
        self.seqs.insert(key.to_string(), req_seq);
        self.tasks.remove(key)
    }
}

#[derive(Default)]
struct SubscriptionState {
    closed: bool,
    pty_tx: Option<mpsc::WeakSender<WsOutbound>>,
    threads: VersionedTaskMap,
    global: VersionedTask,
    git_tasks: HashMap<String, (String, JoinHandle<()>)>,
    git_seqs: HashMap<String, u64>,
    setups: VersionedTaskMap,
    clone: VersionedTask,
    pty_subs: HashMap<(String, u64), PtySubHandles>,
    pty_metadata: VersionedTask,
    local_servers: VersionedTask,
    /// Topic streams (scheduled tasks, automations, workflows), one slot per topic, so
    /// subscribing to one never cancels another.
    topics: VersionedTaskMap,
}

#[derive(Clone)]
pub(crate) struct ConnectionSubscriptions {
    inner: Arc<Mutex<SubscriptionState>>,
}

impl ConnectionSubscriptions {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SubscriptionState::default())),
        }
    }

    pub(crate) fn with_pty_sender(pty_tx: mpsc::WeakSender<WsOutbound>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(SubscriptionState {
                pty_tx: Some(pty_tx),
                ..SubscriptionState::default()
            })),
        }
    }

    pub(crate) fn upgrade_pty_sender(&self) -> Option<mpsc::Sender<WsOutbound>> {
        let guard = self.inner.lock();
        if guard.closed {
            return None;
        }
        guard.pty_tx.as_ref().and_then(mpsc::WeakSender::upgrade)
    }

    pub(crate) fn set_thread_task(&self, thread_id: String, handle: JoinHandle<()>, req_seq: u64) {
        let abort_target = {
            let mut guard = self.inner.lock();
            let closed = guard.closed;
            guard.threads.set(thread_id, handle, req_seq, closed)
        };
        if let Some(task) = abort_target {
            task.abort();
        }
    }

    pub(crate) fn remove_thread_task(&self, thread_id: &str, req_seq: u64) -> bool {
        let removed = {
            let mut guard = self.inner.lock();
            guard.threads.remove(thread_id, req_seq)
        };
        match removed {
            Some(handle) => {
                handle.abort();
                true
            }
            None => false,
        }
    }

    pub(crate) fn set_global_task(&self, handle: JoinHandle<()>, req_seq: u64) {
        let abort_target = {
            let mut guard = self.inner.lock();
            let closed = guard.closed;
            guard.global.set(handle, req_seq, closed)
        };
        if let Some(task) = abort_target {
            task.abort();
        }
    }

    pub(crate) fn set_git_task(
        &self,
        state: &DaemonState,
        cwd: String,
        watch_key: String,
        handle: JoinHandle<()>,
        req_seq: u64,
    ) {
        let cleanup = {
            let mut guard = self.inner.lock();
            let latest = match guard.git_seqs.get(&cwd) {
                Some(&seq) => seq,
                None => 0,
            };
            if guard.closed || req_seq < latest {
                Some((watch_key, handle))
            } else {
                guard.git_seqs.insert(cwd.clone(), req_seq);
                guard.git_tasks.insert(cwd, (watch_key, handle))
            }
        };
        if let Some((old_key, old_handle)) = cleanup {
            old_handle.abort();
            state.workspace_watcher.unwatch(&old_key);
        }
    }

    pub(crate) fn remove_git_task(&self, state: &DaemonState, cwd: &str, req_seq: u64) {
        let removed = {
            let mut guard = self.inner.lock();
            let latest = match guard.git_seqs.get(cwd) {
                Some(&seq) => seq,
                None => 0,
            };
            if req_seq < latest {
                None
            } else {
                guard.git_seqs.insert(cwd.to_string(), req_seq);
                guard.git_tasks.remove(cwd)
            }
        };
        if let Some((key, handle)) = removed {
            handle.abort();
            state.workspace_watcher.unwatch(&key);
        }
    }

    pub(crate) fn set_setup_task(&self, thread_id: String, handle: JoinHandle<()>, req_seq: u64) {
        let abort_target = {
            let mut guard = self.inner.lock();
            let closed = guard.closed;
            guard.setups.set(thread_id, handle, req_seq, closed)
        };
        if let Some(task) = abort_target {
            task.abort();
        }
    }

    pub(crate) fn set_clone_task(&self, handle: JoinHandle<()>, req_seq: u64) {
        let abort_target = {
            let mut guard = self.inner.lock();
            let closed = guard.closed;
            guard.clone.set(handle, req_seq, closed)
        };
        if let Some(task) = abort_target {
            task.abort();
        }
    }

    pub(crate) fn insert_pty_sub(
        &self,
        state: &DaemonState,
        pty_id: String,
        sub_id: u64,
        handles: PtySubHandles,
    ) {
        let cleanup = {
            let mut guard = self.inner.lock();
            if guard.closed {
                Some(handles)
            } else {
                guard.pty_subs.insert((pty_id.clone(), sub_id), handles)
            }
        };
        if let Some(sub) = cleanup {
            sub.output_task.abort();
            sub.event_task.abort();
            state.pty_manager.detach(&pty_id, sub_id, sub.is_attached);
        }
    }

    pub(crate) fn remove_pty_sub(&self, pty_id: &str, sub_id: u64) -> Option<PtySubHandles> {
        let mut guard = self.inner.lock();
        guard.pty_subs.remove(&(pty_id.to_string(), sub_id))
    }

    pub(crate) fn set_pty_metadata_task(&self, handle: JoinHandle<()>, req_seq: u64) {
        let abort_target = {
            let mut guard = self.inner.lock();
            let closed = guard.closed;
            guard.pty_metadata.set(handle, req_seq, closed)
        };
        if let Some(task) = abort_target {
            task.abort();
        }
    }

    pub(crate) fn remove_pty_metadata_task(&self, req_seq: u64) {
        let removed = {
            let mut guard = self.inner.lock();
            guard.pty_metadata.remove(req_seq)
        };
        if let Some(task) = removed {
            task.abort();
        }
    }

    pub(crate) fn set_local_servers_task(&self, handle: JoinHandle<()>, req_seq: u64) {
        let abort_target = {
            let mut guard = self.inner.lock();
            let closed = guard.closed;
            guard.local_servers.set(handle, req_seq, closed)
        };
        if let Some(task) = abort_target {
            task.abort();
        }
    }

    pub(crate) fn remove_local_servers_task(&self, req_seq: u64) {
        let removed = {
            let mut guard = self.inner.lock();
            guard.local_servers.remove(req_seq)
        };
        if let Some(task) = removed {
            task.abort();
        }
    }

    /// Holds the forwarder for `topic`, replacing (and stopping) only an earlier one of the
    /// same topic.
    pub(crate) fn set_topic_task(&self, topic: &str, handle: JoinHandle<()>, req_seq: u64) {
        let abort_target = {
            let mut guard = self.inner.lock();
            let closed = guard.closed;
            guard.topics.set(topic.to_string(), handle, req_seq, closed)
        };
        if let Some(task) = abort_target {
            task.abort();
        }
    }

    /// Stops and removes the forwarder for `topic`, returning `true` if one was active.
    pub(crate) fn remove_topic_task(&self, topic: &str, req_seq: u64) -> bool {
        let removed = {
            let mut guard = self.inner.lock();
            guard.topics.remove(topic, req_seq)
        };
        match removed {
            Some(handle) => {
                handle.abort();
                true
            }
            None => false,
        }
    }

    fn clear_all(&self, state: &DaemonState) {
        let (
            thread_tasks,
            global_task,
            git_tasks,
            setup_tasks,
            clone_task,
            pty_subs,
            pty_metadata_task,
            local_servers_task,
            topic_tasks,
        ) = {
            let mut guard = self.inner.lock();
            guard.closed = true;
            guard.pty_tx = None;
            (
                guard.threads.tasks.drain().collect::<Vec<_>>(),
                guard.global.handle.take(),
                guard.git_tasks.drain().collect::<Vec<_>>(),
                guard.setups.tasks.drain().collect::<Vec<_>>(),
                guard.clone.handle.take(),
                guard.pty_subs.drain().collect::<Vec<_>>(),
                guard.pty_metadata.handle.take(),
                guard.local_servers.handle.take(),
                guard.topics.tasks.drain().collect::<Vec<_>>(),
            )
        };

        for (_, handle) in thread_tasks {
            handle.abort();
        }
        if let Some(handle) = global_task {
            handle.abort();
        }
        for (_, (watch_key, handle)) in git_tasks {
            handle.abort();
            state.workspace_watcher.unwatch(&watch_key);
        }
        for (_, handle) in setup_tasks {
            handle.abort();
        }
        if let Some(handle) = clone_task {
            handle.abort();
        }
        for ((pty_id, subscriber_id), sub) in pty_subs {
            sub.output_task.abort();
            sub.event_task.abort();
            state
                .pty_manager
                .detach(&pty_id, subscriber_id, sub.is_attached);
        }
        if let Some(handle) = pty_metadata_task {
            handle.abort();
        }
        if let Some(handle) = local_servers_task {
            handle.abort();
        }
        for (_, handle) in topic_tasks {
            handle.abort();
        }
    }
}

async fn run_ws_writer<S, E>(
    mut ws_sink: S,
    mut out_rx: mpsc::Receiver<WsOutbound>,
    mut pty_rx: mpsc::Receiver<WsOutbound>,
    mut shutdown_rx: tokio::sync::oneshot::Receiver<Option<ServerFrame>>,
) where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    let mut pty_open = true;
    let mut terminal_frame = None;
    loop {
        let item = tokio::select! {
            biased;
            shutdown = &mut shutdown_rx => {
                terminal_frame = shutdown.ok().flatten();
                break;
            }
            maybe_item = out_rx.recv() => {
                match maybe_item {
                    Some(item) => item,
                    None => break,
                }
            }
            maybe_pty = pty_rx.recv(), if pty_open => {
                match maybe_pty {
                    Some(item) => item,
                    None => {
                        pty_open = false;
                        continue;
                    }
                }
            }
        };
        // Write this frame and any already queued behind it, then flush once, rather than
        // flushing the socket after every streamed delta.
        let mut batch = Vec::with_capacity(1);
        batch.push(item);
        while batch.len() < MAX_WS_WRITE_BATCH {
            match out_rx.try_recv() {
                Ok(next) => batch.push(next),
                Err(_) => break,
            }
        }
        while pty_open && batch.len() < MAX_WS_WRITE_BATCH {
            match pty_rx.try_recv() {
                Ok(next) => batch.push(next),
                Err(_) => break,
            }
        }
        let write_batch = async {
            for item in batch {
                let msg = match item {
                    WsOutbound::Text(frame) => {
                        let Ok(text) = serde_json::to_string(&frame) else {
                            continue;
                        };
                        Message::Text(text.into())
                    }
                    WsOutbound::Json(text) => Message::Text(text.into()),
                    WsOutbound::Binary(bytes) => Message::Binary(bytes.into()),
                };
                if let Err(err) = ws_sink.feed(msg).await {
                    return Err(err);
                }
            }
            ws_sink.flush().await
        };
        let send_result = tokio::select! {
            biased;
            shutdown = &mut shutdown_rx => {
                terminal_frame = shutdown.ok().flatten();
                break;
            }
            result = write_batch => result,
        };
        if send_result.is_err() {
            break;
        }
    }
    drop(out_rx);
    drop(pty_rx);

    // Preserve a terminal revoke error when possible, while reserving time for Close.
    let close_deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    if let Some(frame) = terminal_frame
        && let Ok(text) = serde_json::to_string(&frame)
    {
        let auth_err_deadline = close_deadline - Duration::from_millis(100);
        let _ =
            tokio::time::timeout_at(auth_err_deadline, ws_sink.send(Message::Text(text.into())))
                .await;
    }
    let _ = tokio::time::timeout_at(close_deadline, async {
        let _ = ws_sink.send(Message::Close(None)).await;
        let _ = ws_sink.close().await;
    })
    .await;
}

async fn authenticate_ws_token(
    state: &DaemonState,
    token: &str,
) -> Option<crate::auth::AuthContext> {
    if state.token.verify_constant_time(token) {
        return Some(crate::auth::AuthContext::owner());
    }
    let now_ms = crate::now_ms();
    if let Some(ctx) = state
        .auth
        .consume_ws_ticket(token, crate::auth::WsTicketUse::Rpc, now_ms)
    {
        if let Some(client_id) = ctx.client_id() {
            match state
                .store
                .find_active_auth_client_by_id(client_id, now_ms)
                .await
            {
                Ok(Some(_)) => return Some(ctx),
                Ok(None) | Err(_) => return None,
            }
        }
        return Some(ctx);
    }
    crate::auth::resolve_bearer(state, token).await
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

    let auth_ctx = match first_msg {
        Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
            Ok(ClientFrame::Auth { token }) => authenticate_ws_token(&state, &token).await,
            _ => None,
        },
        _ => None,
    };

    let Some(auth_ctx) = auth_ctx else {
        if let Ok(text) = serde_json::to_string(&ServerFrame::AuthErr {
            message: "Invalid authentication token".to_string(),
        }) {
            let _ = ws_sink.send(Message::Text(text.into())).await;
        }
        let _ = ws_sink.close().await;
        return;
    };

    let mut client_registration: Option<(String, u64)> = None;
    let mut kill_rx: Option<tokio::sync::oneshot::Receiver<()>> = None;
    if let Some(client_id) = auth_ctx.client_id().map(str::to_string) {
        let (conn_id, rx, became_connected) = state.auth.register_client_connection(&client_id);
        let now_ms = crate::now_ms();
        // Re-check DB after registration so a concurrent revoke cannot slip past `kick_client`.
        match state
            .store
            .find_active_auth_client_by_id(&client_id, now_ms)
            .await
        {
            Ok(Some(mut record)) => {
                state.auth.record_last_seen_now(&client_id, now_ms);
                let _ = state
                    .store
                    .touch_auth_client_last_seen(&client_id, now_ms)
                    .await;
                record.last_seen_at_ms = Some(now_ms);
                if became_connected {
                    state.auth.publish_access_change(
                        crate::auth::AuthAccessChangeKind::ClientUpserted {
                            record,
                            connected: true,
                        },
                    );
                }
                client_registration = Some((client_id, conn_id));
                kill_rx = Some(rx);
            }
            Ok(None) | Err(_) => {
                state.auth.unregister_client_connection(&client_id, conn_id);
                if let Ok(text) = serde_json::to_string(&ServerFrame::AuthErr {
                    message: "Session revoked".to_string(),
                }) {
                    let _ = ws_sink.send(Message::Text(text.into())).await;
                }
                let _ = ws_sink.close().await;
                return;
            }
        }
    }

    if let Ok(text) = serde_json::to_string(&ServerFrame::AuthOk {
        protocol_version: PROTOCOL_VERSION,
    }) && ws_sink.send(Message::Text(text.into())).await.is_err()
    {
        if let Some((ref client_id, conn_id)) = client_registration {
            let became_disconnected = state.auth.unregister_client_connection(client_id, conn_id);
            if became_disconnected
                && let Ok(Some(record)) = state
                    .store
                    .find_active_auth_client_by_id(client_id, crate::now_ms())
                    .await
            {
                state.auth.publish_access_change(
                    crate::auth::AuthAccessChangeKind::ClientUpserted {
                        record,
                        connected: false,
                    },
                );
            }
        }
        return;
    }

    let (out_tx, out_rx) = mpsc::channel::<WsOutbound>(WS_MAIN_OUTBOUND_CAPACITY);
    let (pty_tx, pty_rx) = mpsc::channel::<WsOutbound>(WS_PTY_OUTBOUND_CAPACITY);
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
    let writer_task = tokio::spawn(run_ws_writer(ws_sink, out_rx, pty_rx, shutdown_rx));

    let subs = ConnectionSubscriptions::with_pty_sender(pty_tx.downgrade());
    let expires_at_ms = auth_ctx.expires_at_ms;
    let session_expiry = async move {
        match expires_at_ms {
            Some(expires_at_ms) => {
                let remaining_ms = expires_at_ms.saturating_sub(crate::now_ms()).max(0);
                tokio::time::sleep(Duration::from_millis(remaining_ms as u64)).await;
            }
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(session_expiry);
    let auth_ctx = Arc::new(auth_ctx);
    let mut next_req_seq: u64 = 0;
    let mut terminal_frame = None;

    loop {
        let next_msg = tokio::select! {
            biased;
            _ = async {
                match kill_rx.as_mut() {
                    Some(rx) => { let _ = rx.await; }
                    None => std::future::pending::<()>().await,
                }
            } => {
                terminal_frame = Some(ServerFrame::AuthErr {
                    message: "Session revoked".to_string(),
                });
                break;
            }
            _ = &mut session_expiry => break,
            maybe_msg = ws_stream.next() => maybe_msg,
        };
        let Some(msg_res) = next_msg else {
            break;
        };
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
                        let _ = out_tx.try_send(WsOutbound::text(ServerFrame::AuthErr {
                            message: "Already authenticated".to_string(),
                        }));
                    }
                    ClientFrame::Req { id, method, params } => {
                        next_req_seq = next_req_seq.saturating_add(1);
                        let req_seq = next_req_seq;
                        let state = Arc::clone(&state);
                        let auth_ctx = Arc::clone(&auth_ctx);
                        let subs = subs.clone();
                        // Weak so an in-flight RPC does not keep a closed socket's writer alive.
                        let reply_tx = out_tx.downgrade();
                        tokio::spawn(async move {
                            let diagnostics_dir = state.store.data_dir().join("diagnostics");
                            let (post_response_tx, post_response_rx) =
                                tokio::sync::oneshot::channel::<()>();
                            let response = crate::diagnostics::watch_rpc(
                                &method,
                                &diagnostics_dir,
                                dispatch_rpc_inner(
                                    &state,
                                    &auth_ctx,
                                    &method,
                                    params,
                                    &reply_tx,
                                    &subs,
                                    req_seq,
                                    Some(post_response_rx),
                                ),
                            )
                            .await;
                            if let Some(tx) = reply_tx.upgrade() {
                                // Serialize here, in parallel with other requests, not on the
                                // writer. A frame that fails to serialize is dropped, as before.
                                if let Ok(json) =
                                    serde_json::to_string(&response_frame(id, response))
                                {
                                    let _ = tx.send(WsOutbound::Json(json)).await;
                                }
                            }
                            let _ = post_response_tx.send(());
                        });
                    }
                }
            }
            Message::Close(_) => break,
            Message::Binary(bytes) => {
                if auth_ctx.has(crate::auth_scope::AuthScope::TerminalOperate)
                    && let Some((pty_id, payload)) = decode_pty_binary_frame(&bytes)
                {
                    let _ = state.pty_manager.write_bytes(pty_id, payload.to_vec());
                }
                continue;
            }
            Message::Ping(_) | Message::Pong(_) => continue,
        }
    }

    let _ = shutdown_tx.send(terminal_frame);
    drop(ws_stream);
    subs.clear_all(&state);
    if let Some((client_id, conn_id)) = client_registration {
        let became_disconnected = state.auth.unregister_client_connection(&client_id, conn_id);
        if became_disconnected
            && let Ok(Some(record)) = state
                .store
                .find_active_auth_client_by_id(&client_id, crate::now_ms())
                .await
        {
            state
                .auth
                .publish_access_change(crate::auth::AuthAccessChangeKind::ClientUpserted {
                    record,
                    connected: false,
                });
        }
    }
    drop(out_tx);
    drop(pty_tx);
    let _ = writer_task.await;
}

pub(crate) async fn dispatch_rpc(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    subs: &ConnectionSubscriptions,
    req_seq: u64,
) -> Result<Value, RpcError> {
    let owner = crate::auth::AuthContext::owner();
    dispatch_rpc_inner(state, &owner, method, params, reply_tx, subs, req_seq, None).await
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_rpc_inner(
    state: &Arc<DaemonState>,
    auth: &crate::auth::AuthContext,
    method: &str,
    params: Value,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    subs: &ConnectionSubscriptions,
    req_seq: u64,
    start_after: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<Value, RpcError> {
    if state.shutting_down.load(Ordering::SeqCst) {
        return Err(RpcError {
            code: "shutting_down".to_string(),
            message: "Daemon is shutting down".to_string(),
        });
    }

    if !auth.is_owner() {
        let required = crate::auth_scope::required_scope_for_method(method);
        if !auth.has(required) {
            return Err(RpcError {
                code: "forbidden".to_string(),
                message: format!("This client lacks the {} permission", required.as_str()),
            });
        }
    }

    match method {
        "peerLinks.subscribeThread" => {
            crate::peer_links::subscribe(state, params, reply_tx, subs, req_seq, start_after).await
        }
        "peerLinks.list"
        | "peerLinks.names"
        | "peerLinks.link"
        | "peerLinks.unlink"
        | "peerLinks.answerRequest"
        | "peerLinks.threadHistoryPage"
        | "peerLinks.threadItem"
        | "peerLinks.pairClient"
        | "peerLinks.pairLink"
        | "peerLinks.unsubscribeThread" => {
            crate::peer_links::dispatch(state, auth, method, params, subs, req_seq).await
        }
        other if crate::automation_rpc::handles(other) => {
            crate::automation_rpc::dispatch(state, other, params, reply_tx, req_seq, subs).await
        }
        other if crate::notifications::handles(other) => {
            crate::notifications::dispatch(state, other, params, reply_tx, req_seq, subs).await
        }
        other if crate::bot_rpc::handles(other) => {
            crate::bot_rpc::dispatch(state, other, params, reply_tx, req_seq, subs).await
        }
        other if crate::exposure::handles(other) => {
            crate::exposure::dispatch(state, other, params).await
        }
        "system.info" => serialize_result(state.system_info()),
        // Cheap liveness check for the client's heartbeat. Browsers cannot send WebSocket
        // ping frames, so the client asks for a frame back and treats silence as a dead socket.
        "system.ping" => Ok(serde_json::json!({ "ok": true })),
        "usage.summary" => {
            let parsed: UsageSummaryParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let directories = UsageDirectories::from_env(&state.env_resolver.current_env())
                .with_subq_usage(&state.data_dir);
            match state.usage.summary(parsed, directories).await {
                Ok(summary) => serialize_result(summary),
                Err(UsageError::InvalidWindow(message)) => Err(RpcError {
                    code: "invalid_params".to_string(),
                    message,
                }),
                Err(UsageError::ScanFailed(message)) => Err(RpcError {
                    code: "internal_error".to_string(),
                    message,
                }),
            }
        }
        "usage.refresh_rates" => serialize_result(state.usage.refresh_rates().await),
        "system.env_health" => {
            let parsed: SystemEnvHealthParams = if params.is_null() {
                SystemEnvHealthParams::default()
            } else {
                match parse_params(params) {
                    Ok(p) => p,
                    Err(e) => return Err(e),
                }
            };
            let mut health = if parsed.refresh == Some(true) {
                state.env_resolver.refresh_now().await
            } else {
                state.env_resolver.current_health()
            };
            if let Some(cwd) = parsed.cwd.filter(|cwd| !cwd.trim().is_empty()) {
                let workspace = match crate::git_rpc::authorize_cwd(state, &cwd).await {
                    Ok(path) => path,
                    Err(e) => return Err(e),
                };
                health.claude_settings_sources = kingscode_env::inspect_claude_settings_sources(
                    kingscode_env::default_home_dir().as_deref(),
                    Some(&workspace),
                );
            }
            serialize_result(health)
        }
        "server.discover_source_control" => {
            let env_map = state.env_resolver.current_env();
            let discovery = kingscode_git::discover_source_control(&env_map).await;
            let gh_account = discovery.gh_account.map(|acc| GhAuthAccount {
                host: acc.host,
                login: acc.login,
                active: acc.active,
                protocol: acc.protocol,
            });
            serialize_result(SystemSourceControlDiscoveryResult {
                git_available: discovery.git_available,
                git_version: discovery.git_version,
                git_detail: discovery.git_detail,
                gh_available: discovery.gh_available,
                gh_version: discovery.gh_version,
                gh_detail: discovery.gh_detail,
                gh_authenticated: discovery.gh_authenticated,
                gh_account,
                gh_auth_detail: discovery.gh_auth_detail,
            })
        }
        "system.settings_get" => {
            let mut settings = match state.store.get_settings().await {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            redact_notification_destinations(auth, &mut settings);
            serialize_result(SystemSettingsGetResult { settings })
        }
        "system.settings_set" => {
            let has_notification_settings = has_notification_settings_param(&params);
            let mut parsed: SystemSettingsSetParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let previous = match state.store.get_settings().await {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            preserve_omitted_notification_settings(
                has_notification_settings,
                &mut parsed,
                &previous,
            );
            if let Err(err) =
                validate_notification_settings(&parsed.settings.outbound_notifications)
            {
                return Err(err);
            }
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
            crate::background::apply_ui_settings(state).await;
            serialize_result(SystemUiSettingsSetResult { settings: saved })
        }
        "storage.cleanup_run" => {
            serialize_result(crate::storage_cleanup::run_cleanup(state, "manual").await)
        }
        "storage.cleanup_report" => {
            serialize_result(crate::storage_cleanup::last_report(state).await)
        }
        "system.background_status" => {
            let policy = crate::background::UiSettingsView::load(&state.store)
                .await
                .background_policy();
            serialize_result(state.background.status(&policy, &state.sleep_inhibitor))
        }
        "system.host_resources" => {
            let data_dir = state.data_dir.clone();
            match tokio::task::spawn_blocking(move || crate::host_resources::sample(&data_dir))
                .await
            {
                Ok(result) => serialize_result(result),
                Err(err) => Err(RpcError {
                    code: "internal_error".to_string(),
                    message: format!("Reading host resources failed: {err}"),
                }),
            }
        }
        "telemetry.status" => serialize_result(state.telemetry.status()),
        "telemetry.set_consent" => {
            let parsed: TelemetrySetConsentParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            if matches!(parsed.consent, TelemetryConsent::Unset) {
                return Err(RpcError {
                    code: "invalid_params".to_string(),
                    message: "Telemetry consent must be opted_in or opted_out.".to_string(),
                });
            }
            let status = match state
                .telemetry
                .set_consent(&state.store, parsed.consent)
                .await
            {
                Ok(status) => status,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(TelemetrySetConsentResult { status })
        }
        "telemetry.track" => {
            let parsed: TelemetryTrackParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let accepted = state.telemetry.track_ui_event(
                parsed.event,
                parsed.step.as_deref(),
                parsed.mode.as_deref(),
            );
            serialize_result(TelemetryTrackResult { accepted })
        }
        "system.keybindings_get" => {
            let rules =
                match crate::keybindings_file::sync_rules(&state.store, &state.data_dir).await {
                    Ok(r) => r,
                    Err(err) => return Err(map_core_error(err)),
                };
            serialize_result(SystemKeybindingsGetResult { rules })
        }
        "system.keybindings_set" => {
            let parsed: SystemKeybindingsSetParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let rules = match state.store.set_keybindings(&parsed.rules).await {
                Ok(r) => r,
                Err(err) => return Err(map_core_error(err)),
            };
            crate::keybindings_file::write_rules(&state.data_dir, &rules);
            serialize_result(SystemKeybindingsSetResult { rules })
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
            // Adding a project is a write, not a read: a busy machine may take a while, and
            // the client keeps waiting (with a "taking longer" notice) instead of failing it.
            // `watch_rpc` logs it while it runs, so a hang still leaves evidence.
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
            let trust_requested = parsed.trust_claude_settings;
            let prev_trust = if trust_requested.is_some() {
                state
                    .store
                    .get_project(&parsed.project_id)
                    .await
                    .ok()
                    .map(|p| p.trust_claude_settings)
            } else {
                None
            };
            let project = match state.store.update_project(parsed).await {
                Ok(p) => p,
                Err(err) => return Err(map_core_error(err)),
            };
            if trust_requested.is_some() && prev_trust != Some(project.trust_claude_settings) {
                state
                    .agent_manager
                    .evict_project_sessions(&project.id)
                    .await;
            }
            serialize_result(ProjectUpdateResult { project })
        }
        "project.ensure_scratch" => {
            let scratch_root = crate::scratch::scratch_root(state.store.data_dir());
            let project = match state.store.ensure_scratch_project(&scratch_root).await {
                Ok(p) => p,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ProjectEnsureScratchResult { project })
        }
        "project.create_new" => {
            let parsed: ProjectCreateNewParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            create_new_project(state, parsed).await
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
        "thread.search_messages" => {
            let parsed: ThreadSearchMessagesParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let result = match state.store.search_thread_messages(&parsed).await {
                Ok(res) => res,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(result)
        }
        "thread.tool_output" => {
            let parsed: ThreadToolOutputParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let result = match state
                .store
                .read_tool_output(&parsed.thread_id, &parsed.call_id)
                .await
            {
                Ok(res) => res,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(result)
        }
        "thread.native_child_work" => {
            let parsed: kingscode_protocol::ThreadNativeChildWorkParams = match parse_params(params)
            {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let result =
                match crate::native_child_work::read_native_child_work(&state.store, &parsed).await
                {
                    Ok(res) => res,
                    Err(message) => {
                        return Err(RpcError {
                            code: "internal_error".to_string(),
                            message,
                        });
                    }
                };
            serialize_result(result)
        }
        "thread.create" => {
            let parsed: ThreadCreateParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let thread = match create_thread_internal(state, parsed, None).await {
                Ok(t) => t,
                Err(e) => return Err(e),
            };
            serialize_result(ThreadCreateResult { thread })
        }
        "thread.merge_back" => {
            let parsed: kingscode_protocol::ThreadMergeBackParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let source = match state.store.get_thread(&parsed.source_thread_id).await {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            // The fork's copied turns keep their original start times, so its own turns are
            // the ones that started after it was created.
            let transcript = match state
                .store
                .conversation_transcript_since(&source.id, Some(source.created_at_ms))
                .await
            {
                Ok(text) => text,
                Err(err) => return Err(map_core_error(err)),
            };
            let Some(message) = merge_back_message(&source.title, &transcript) else {
                return Err(RpcError {
                    code: "invalid_state".to_string(),
                    message: "This side chat has nothing to merge back yet.".to_string(),
                });
            };
            match state
                .agent_manager
                .queue_message(&parsed.target_thread_id, message)
                .await
            {
                Ok(result) => serialize_result(result),
                Err(err) => Err(map_agent_error(err)),
            }
        }
        "thread.retry_setup" => {
            let parsed: kingscode_protocol::ThreadRetrySetupParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let thread = match state.store.get_thread(&parsed.thread_id).await {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            if thread.status != ThreadStatus::SetupFailed {
                return Err(RpcError {
                    code: "invalid_state".to_string(),
                    message: "This thread's setup has not failed, so there is nothing to retry."
                        .to_string(),
                });
            }
            let project = match state.store.get_project(&thread.project_id).await {
                Ok(p) => p,
                Err(err) => return Err(map_core_error(err)),
            };
            let started = crate::git_rpc::maybe_start_worktree_setup(
                state,
                project,
                thread.id.clone(),
                thread.worktree_path.clone(),
                thread.branch.clone(),
                thread.base_ref.clone(),
                parsed.worktree_submodules,
            );
            // The script may have been removed since it failed; then there is nothing left to
            // run and the thread is ready.
            if !started
                && let Err(err) = state
                    .store
                    .update_thread_status(&thread.id, ThreadStatus::Idle, None)
                    .await
            {
                return Err(map_core_error(err));
            }
            serialize_result(kingscode_protocol::ThreadRetrySetupResult { thread })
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
            let pending_user_inputs = match state
                .store
                .list_pending_user_inputs(Some(&parsed.thread_id))
                .await
            {
                Ok(u) => u,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ThreadGetResult {
                thread,
                turns,
                pending_approvals,
                pending_user_inputs: if pending_user_inputs.is_empty() {
                    None
                } else {
                    Some(pending_user_inputs)
                },
            })
        }
        "thread.organize" => {
            let parsed: ThreadOrganizeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state
                .store
                .organize_thread(&parsed.thread_id, parsed.action)
                .await
            {
                Ok(thread) => serialize_result(ThreadOrganizeResult { thread }),
                Err(err) => Err(map_core_error(err)),
            }
        }
        "thread.limit_recovery" => {
            let parsed: ThreadLimitRecoveryParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state
                .store
                .set_limit_recovery(
                    &parsed.thread_id,
                    &parsed.turn_id,
                    parsed.reset_at_ms,
                    parsed.auto_resume,
                    parsed.snooze,
                )
                .await
            {
                Ok(thread) => serialize_result(ThreadLimitRecoveryResult { thread }),
                Err(err) => Err(map_core_error(err)),
            }
        }
        "thread.fork" => {
            let parsed: ThreadForkParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let source = match state.store.get_thread(&parsed.source_thread_id).await {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            let forked = match state
                .store
                .fork_thread(kingscode_core::ForkThreadRequest {
                    source_thread_id: parsed.source_thread_id,
                    target_thread_id: parsed.target_thread_id,
                    up_to_turn_id: parsed.up_to_turn_id,
                    up_to_turn_index: parsed.up_to_turn_index,
                    title: parsed.title,
                    side_chat: parsed.side_chat == Some(true),
                })
                .await
            {
                Ok(forked) => forked,
                Err(err) => return Err(map_core_error(err)),
            };
            // Native Claude Code can branch the source session itself (`--resume --fork-session`)
            // when the fork holds the whole conversation; every other agent starts a fresh
            // session and gets the copied conversation with its first prompt.
            let native_session = match source.provider_session_id.as_deref() {
                Some(session_id)
                    if source.provider == ProviderKind::ClaudeCode && forked.is_at_latest_turn =>
                {
                    Some(session_id.to_string())
                }
                _ => None,
            };
            let context_result = match native_session {
                Some(session_id) => {
                    match state
                        .store
                        .update_thread_provider_session_id(&forked.thread.id, &session_id)
                        .await
                    {
                        Ok(()) => {
                            state
                                .store
                                .set_thread_rollback_state(&forked.thread.id, None, true)
                                .await
                        }
                        Err(err) => Err(err),
                    }
                }
                None if forked.transcript.is_empty() => Ok(()),
                None => {
                    let note = format!(
                        "This thread was forked from the thread \"{}\". The conversation so far was:\n\n{}\n\nContinue from there.",
                        source.title.trim(),
                        forked.transcript
                    );
                    state
                        .store
                        .set_thread_rollback_state(&forked.thread.id, Some(&note), false)
                        .await
                }
            };
            if let Err(err) = context_result {
                return Err(map_core_error(err));
            }
            let _ = state
                .telemetry
                .track(crate::telemetry::TelemetryEvent::ThreadCreated {
                    workspace_mode: crate::telemetry::workspace_mode_str(
                        forked.thread.workspace_mode,
                    ),
                    provider_kind: crate::telemetry::provider_kind_str(forked.thread.provider),
                    agent_id: crate::telemetry::sanitize_agent_id(&forked.thread.provider_agent_id),
                    is_fork: true,
                    is_side_chat: forked.thread.side_chat,
                });
            serialize_result(ThreadForkResult {
                thread: forked.thread,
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
        "thread.update_workspace" => {
            let parsed: ThreadUpdateWorkspaceParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let branch = if parsed.clear_branch == Some(true) {
                Some(None)
            } else {
                parsed.branch.map(Some)
            };
            let worktree_path = if parsed.clear_worktree_path == Some(true) {
                Some(None)
            } else {
                parsed.worktree_path.map(Some)
            };
            let thread = match state
                .store
                .update_thread_workspace(&parsed.thread_id, branch, worktree_path)
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ThreadUpdateWorkspaceResult { thread })
        }
        "thread.generate_title" => dispatch_thread_generate_title(state, params).await,
        "thread.suggest_prompt" => dispatch_thread_suggest_prompt(state, params).await,
        "thread.generate_branch_name" => dispatch_thread_generate_branch_name(state, params).await,
        "thread.update_model" => {
            let parsed: ThreadUpdateModelParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let previous_agent_id = match state.store.get_thread(&parsed.thread_id).await {
                Ok(t) => t.provider_agent_id,
                Err(err) => return Err(map_core_error(err)),
            };
            let thread = match state
                .store
                .update_thread_model_selection(
                    &parsed.thread_id,
                    parsed.model.as_deref(),
                    parsed.provider_agent_id.as_deref(),
                )
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            if thread.provider_agent_id != previous_agent_id
                && let Err(err) = hand_thread_to_new_agent(state, &thread).await
            {
                return Err(err);
            }
            serialize_result(ThreadUpdateModelResult { thread })
        }
        "thread.set_runtime_mode" => {
            let parsed: ThreadSetRuntimeModeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let thread = match state
                .store
                .set_thread_runtime_mode(&parsed.thread_id, parsed.runtime_mode)
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ThreadSetRuntimeModeResult { thread })
        }
        "thread.set_interaction_mode" => {
            let parsed: ThreadSetInteractionModeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let thread = match state
                .store
                .set_thread_interaction_mode(&parsed.thread_id, parsed.interaction_mode)
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(ThreadSetInteractionModeResult { thread })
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
            // Stop the session first so a final post-turn checkpoint cannot recreate refs
            // after they are deleted below.
            state.agent_manager.evict_session(&parsed.thread_id).await;
            state.browser.close_tabs(&parsed.thread_id, None).await;
            let pre_delete = match state.store.get_thread(&parsed.thread_id).await {
                Ok(t) => state
                    .store
                    .get_project(&t.project_id)
                    .await
                    .ok()
                    .map(|p| (t, p)),
                Err(_) => None,
            };
            let deleted = match state.store.delete_thread(&parsed.thread_id).await {
                Ok(d) => d,
                Err(err) => return Err(map_core_error(err)),
            };
            subs.remove_thread_task(&parsed.thread_id, req_seq);
            let _ = state
                .pty_manager
                .close_for_thread(&parsed.thread_id, None)
                .await;
            let Some((thread, project)) = pre_delete.filter(|_| deleted) else {
                return serialize_result(ThreadDeleteResult { deleted });
            };
            let mut removed_worktree = false;
            if parsed.delete_worktree == Some(true)
                && thread.workspace_mode == WorkspaceMode::Worktree
                && let Some(ref wt_path) = thread.worktree_path
                && let Ok(occupants) = state.store.list_worktree_thread_ids(wt_path).await
                && occupants.is_empty()
            {
                let env_map = state.env_resolver.current_env();
                let branch_to_del = if parsed.delete_branch == Some(true) {
                    thread.branch.as_deref()
                } else {
                    None
                };
                if let Err(err) = kingscode_git::worktree::remove_worktree(
                    &state.git_runner,
                    std::path::Path::new(&project.root_path),
                    &env_map,
                    wt_path,
                    Some(&thread.id),
                    true,
                    branch_to_del,
                    parsed.force_delete_branch == Some(true),
                )
                .await
                {
                    return Err(crate::git_rpc::map_git_error(err));
                }
                // `remove_worktree` also deletes the thread's checkpoint refs.
                removed_worktree = true;
            }
            if !removed_worktree
                && let Err(err) = kingscode_git::delete_thread_checkpoint_refs(
                    &state.git_runner,
                    std::path::Path::new(&project.root_path),
                    &thread.id,
                )
                .await
            {
                debug!(thread_id = %thread.id, error = %err, "skipped checkpoint ref cleanup");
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
                .subscribe_thread_window(&parsed.thread_id, after_seq, parsed.tail_turns)
                .await
            {
                Ok(s) => s,
                Err(err) => return Err(map_core_error(err)),
            };
            if let Some(tx) = reply_tx.upgrade() {
                let handle = spawn_thread_forwarder(
                    parsed.thread_id.clone(),
                    sub.live_rx,
                    sub.initial.last_replayed_seq,
                    tx,
                    start_after,
                );
                subs.set_thread_task(parsed.thread_id, handle, req_seq);
            }
            serialize_result(sub.initial)
        }
        "thread.history_page" => {
            let parsed: ThreadHistoryPageParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            if let Err(err) = state.store.get_thread(&parsed.thread_id).await {
                return Err(map_core_error(err));
            }
            match state
                .store
                .read_thread_history_page(
                    &parsed.thread_id,
                    parsed.before_turn_index,
                    parsed.turn_count,
                )
                .await
            {
                Ok(page) => serialize_result(page),
                Err(err) => Err(map_core_error(err)),
            }
        }
        "thread.unsubscribe" => {
            let parsed: ThreadUnsubscribeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let unsubscribed = subs.remove_thread_task(&parsed.thread_id, req_seq);
            serialize_result(ThreadUnsubscribeResult { unsubscribed })
        }
        "threads.subscribe" => {
            let rx = state.store.subscribe_global_threads();
            let projects = match state.store.list_projects().await {
                Ok(list) => list,
                Err(err) => return Err(map_core_error(err)),
            };
            let threads = match state.store.list_threads(None, false).await {
                Ok(list) => list,
                Err(err) => return Err(map_core_error(err)),
            };
            let count = match state.store.count_pending_approvals().await {
                Ok(count) => count,
                Err(err) => return Err(map_core_error(err)),
            };
            if let Some(tx) = reply_tx.upgrade() {
                let handle = spawn_global_forwarder(rx, tx);
                subs.set_global_task(handle, req_seq);
            }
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
                .send_turn_on_agent(
                    &parsed.thread_id,
                    parsed.text,
                    attachments,
                    parsed.model,
                    config_values,
                    parsed.message_id,
                    parsed.provider_text,
                    parsed.context_json,
                    parsed.provider_agent_id,
                )
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(TurnSendResult { turn })
        }
        "turn.queue_add" | "turn.steer" => {
            let parsed: TurnSendParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let thread_id = parsed.thread_id;
            let message = NewQueuedMessage {
                text: parsed.text,
                attachments: match parsed.attachments {
                    Some(list) => list,
                    None => Vec::new(),
                },
                message_id: parsed.message_id,
                model: parsed.model,
                config_values: match parsed.config_values {
                    Some(list) => list,
                    None => Vec::new(),
                },
                provider_text: parsed.provider_text,
                context_json: parsed.context_json,
                provider_agent_id: parsed.provider_agent_id,
            };
            let result = if method == "turn.steer" {
                state.agent_manager.steer(&thread_id, message).await
            } else {
                state.agent_manager.queue_message(&thread_id, message).await
            };
            match result {
                Ok(result) => serialize_result(result),
                Err(err) => Err(map_agent_error(err)),
            }
        }
        "turn.queue_start" => {
            let parsed: TurnQueueStartParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let manager = Arc::clone(&state.agent_manager);
            let thread_id = parsed.thread_id;
            let queued_message_id = parsed.queued_message_id;
            // Launching the agent session can be slow (process start, checkpoints, a busy
            // workspace). Reply as soon as the turn row exists and let the rest finish in the
            // background, the way a dispatched command behaves.
            let (signal_tx, mut signal_rx) = mpsc::channel(1);
            tokio::spawn(async move {
                if let Err(err) = manager
                    .start_queued_signaled(
                        &thread_id,
                        queued_message_id.as_deref(),
                        Some(signal_tx.clone()),
                    )
                    .await
                {
                    // The caller may still be waiting; if the turn already exists this send is
                    // ignored and the failure only reaches the log.
                    warn!(thread_id = %thread_id, error = %err, "starting a queued message failed");
                    let _ = signal_tx.send(TurnStartSignal::Failed(err)).await;
                }
            });
            match signal_rx.recv().await {
                Some(TurnStartSignal::Turn(turn)) => serialize_result(TurnFollowUpResult {
                    turn: Some(turn),
                    queued: None,
                }),
                Some(TurnStartSignal::Queued(queued)) => serialize_result(TurnFollowUpResult {
                    turn: None,
                    queued: Some(queued),
                }),
                Some(TurnStartSignal::Failed(err)) => Err(map_agent_error(err)),
                None => Err(RpcError {
                    code: "internal_error".to_string(),
                    message: "starting the queued message ended before it began".to_string(),
                }),
            }
        }
        "turn.queue_cancel" => {
            let parsed: TurnQueueCancelParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state
                .store
                .remove_queued_message(&parsed.thread_id, &parsed.queued_message_id)
                .await
            {
                Ok(cancelled) => serialize_result(TurnQueueCancelResult { cancelled }),
                Err(err) => Err(map_core_error(err)),
            }
        }
        "turn.queue_reorder" => {
            let parsed: TurnQueueReorderParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state
                .store
                .move_queued_message(
                    &parsed.thread_id,
                    &parsed.queued_message_id,
                    parsed.before_queued_message_id.as_deref(),
                )
                .await
            {
                Ok(queued) => serialize_result(TurnQueueResult { queued }),
                Err(err) => Err(map_core_error(err)),
            }
        }
        "turn.queue_edit" => {
            let parsed: TurnQueueEditParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state
                .agent_manager
                .edit_queued(
                    &parsed.thread_id,
                    &parsed.queued_message_id,
                    &parsed.text,
                    parsed.attachments,
                    parsed.provider_text.as_deref(),
                    parsed.context_json.as_ref(),
                )
                .await
            {
                Ok(queued) => serialize_result(TurnQueueResult { queued }),
                Err(err) => Err(map_agent_error(err)),
            }
        }
        "turn.rollback" => {
            let parsed: TurnRollbackParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match rollback_thread(state, parsed).await {
                Ok(result) => {
                    let _ = state
                        .telemetry
                        .track(crate::telemetry::TelemetryEvent::FeatureUsed {
                            feature: "checkpoint_rollback",
                        });
                    serialize_result(result)
                }
                Err(e) => Err(e),
            }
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
        "turn.force_stop" => {
            let parsed: TurnForceStopParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state
                .agent_manager
                .force_stop_thread(&parsed.thread_id, parsed.turn_id.as_deref())
                .await
            {
                Ok(killed) => serialize_result(TurnForceStopResult { killed }),
                Err(err) => Err(map_agent_error(err)),
            }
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
        "secret_request.respond" => crate::mcp::respond_secret_rpc(state, params).await,
        "user_input.respond" => {
            let parsed: UserInputRespondParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            // Link-card answers must claim the separate request row before any exchange.
            if crate::peer_links::is_link_card_id(&parsed.request_id) {
                return Err(RpcError {
                    code: "invalid_params".to_string(),
                    message: "Use peerLinks.answerRequest for link requests".to_string(),
                });
            }
            let res = match state
                .agent_manager
                .respond_user_input(
                    &parsed.thread_id,
                    &parsed.request_id,
                    parsed.action,
                    parsed.content,
                )
                .await
            {
                Ok(r) => r,
                Err(err) => return Err(map_agent_error(err)),
            };
            serialize_result(UserInputRespondResult {
                user_input: res.user_input,
                already_resolved: res.already_resolved,
            })
        }
        "approval_rules.list" => {
            let parsed: ApprovalRulesListParams = if params.is_null() {
                ApprovalRulesListParams::default()
            } else {
                match parse_params(params) {
                    Ok(p) => p,
                    Err(e) => return Err(e),
                }
            };
            match state
                .store
                .list_approval_rules(parsed.project_id.as_deref())
                .await
            {
                Ok(rules) => serialize_result(ApprovalRulesListResult { rules }),
                Err(err) => Err(map_core_error(err)),
            }
        }
        "approval_rules.upsert" => {
            let parsed: ApprovalRulesUpsertParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state.store.upsert_approval_rule(&parsed).await {
                Ok(rule) => serialize_result(ApprovalRulesUpsertResult { rule }),
                Err(err) => Err(map_core_error(err)),
            }
        }
        "approval_rules.delete" => {
            let parsed: ApprovalRulesDeleteParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state.store.delete_approval_rule(&parsed.rule_id).await {
                Ok(deleted) => serialize_result(ApprovalRulesDeleteResult { deleted }),
                Err(err) => Err(map_core_error(err)),
            }
        }
        other if other.starts_with("agent.") => dispatch_agent_rpc(state, other, params).await,
        "blob.read" => {
            let parsed: BlobReadParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let offset = match parsed.offset {
                Some(n) => n,
                None => 0,
            };
            let requested_limit = match parsed.limit {
                Some(val) => match usize::try_from(val) {
                    Ok(n) => n,
                    Err(_) => MAX_BLOB_READ_RPC_BYTES,
                },
                None => MAX_BLOB_READ_RPC_BYTES,
            };
            let limit = requested_limit.clamp(1, MAX_BLOB_READ_RPC_BYTES);
            let (record, bytes) = match state
                .store
                .read_blob_range(&parsed.blob_id, offset, limit)
                .await
            {
                Ok(res) => res,
                Err(err) => return Err(map_core_error(err)),
            };
            let total = match u64::try_from(record.size_bytes.max(0)) {
                Ok(n) => n,
                Err(_) => 0,
            };
            let read_len = match u64::try_from(bytes.len()) {
                Ok(n) => n,
                Err(_) => 0,
            };
            let truncated = offset.saturating_add(read_len) < total;
            let data_base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            serialize_result(BlobReadResult {
                blob_id: record.id,
                mime_type: record.mime_type,
                total_bytes: record.size_bytes,
                offset,
                data_base64,
                truncated,
            })
        }
        "attachment.create_upload" => {
            let parsed: AttachmentCreateUploadParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let trimmed_name = parsed.name.trim();
            let trimmed_mime = parsed.mime_type.trim();
            if trimmed_name.is_empty()
                || trimmed_name.len() > 255
                || trimmed_mime.is_empty()
                || trimmed_mime.len() > 100
                || parsed.size_bytes == 0
            {
                return Err(RpcError {
                    code: "invalid_params".to_string(),
                    message: "Invalid attachment metadata".to_string(),
                });
            }
            let max_bytes = if parsed.attachment_type == "file" {
                crate::http::MAX_FILE_ATTACHMENT_BYTES
            } else {
                if !crate::http::is_supported_image_mime(trimmed_mime) {
                    return Err(RpcError {
                        code: "invalid_params".to_string(),
                        message: format!("Unsupported image MIME type '{trimmed_mime}'"),
                    });
                }
                crate::http::MAX_IMAGE_ATTACHMENT_BYTES
            };
            let size_usize = match usize::try_from(parsed.size_bytes) {
                Ok(n) => n,
                Err(_) => usize::MAX,
            };
            if size_usize > max_bytes {
                return Err(RpcError {
                    code: "invalid_params".to_string(),
                    message: format!("Attachment exceeds {max_bytes} byte limit"),
                });
            }

            let token = match crate::http::mint_random_token() {
                Ok(t) => t,
                Err(msg) => {
                    return Err(RpcError {
                        code: "internal_error".to_string(),
                        message: msg,
                    });
                }
            };
            let attachment_id = Uuid::new_v4().to_string();
            let now_ms = crate::http::now_epoch_ms();
            let expires_at_ms = now_ms.saturating_add(crate::http::CAPABILITY_TOKEN_TTL_MS);
            crate::http::insert_capability_token(
                &mut state.upload_tokens.lock(),
                token.clone(),
                crate::http::PendingUploadToken {
                    attachment_id: attachment_id.clone(),
                    name: trimmed_name.to_string(),
                    mime_type: trimmed_mime.to_string(),
                    max_bytes,
                    expires_at_ms,
                },
                now_ms,
            );
            serialize_result(AttachmentCreateUploadResult {
                attachment_id,
                relative_url: format!("/api/attachments/upload/{token}"),
                expires_at_ms,
            })
        }
        "attachment.delete" => {
            let parsed: AttachmentDeleteParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let deleted = match state.store.delete_unbound_blob(&parsed.attachment_id).await {
                Ok(d) => d,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize_result(AttachmentDeleteResult { deleted })
        }
        "attachment.persist_inline" => {
            let parsed: AttachmentPersistInlineParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            if let Err(err) = state.store.get_thread(&parsed.thread_id).await {
                return Err(map_core_error(err));
            }
            let mut total_image_bytes: usize = 0;
            let mut persisted = Vec::with_capacity(parsed.attachments.len());
            for item in parsed.attachments {
                let b64_payload = match item.data_base64.split_once(";base64,") {
                    Some((_, rest)) => rest.trim(),
                    None => item.data_base64.trim(),
                };
                let decoded = match base64::engine::general_purpose::STANDARD.decode(b64_payload) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        return Err(RpcError {
                            code: "invalid_params".to_string(),
                            message: format!("Invalid inline attachment base64 payload: {err}"),
                        });
                    }
                };
                let max_bytes = if item.attachment_type == "file" {
                    crate::http::MAX_FILE_ATTACHMENT_BYTES
                } else {
                    crate::http::MAX_IMAGE_ATTACHMENT_BYTES
                };
                if decoded.is_empty() || decoded.len() > max_bytes {
                    return Err(RpcError {
                        code: "invalid_params".to_string(),
                        message: format!(
                            "Inline attachment '{}' size {} out of range",
                            item.name,
                            decoded.len()
                        ),
                    });
                }
                if item.attachment_type != "file" {
                    total_image_bytes = total_image_bytes.saturating_add(decoded.len());
                    if total_image_bytes > MAX_TOTAL_IMAGE_BYTES_PER_TURN {
                        return Err(RpcError {
                            code: "invalid_params".to_string(),
                            message: "Total inline images exceed 80 MiB limit".to_string(),
                        });
                    }
                }
                let att_id = match item.id {
                    Some(ref raw) if !raw.trim().is_empty() => raw.trim().to_string(),
                    _ => Uuid::new_v4().to_string(),
                };
                let record = match state
                    .store
                    .store_blob_with_id(
                        &att_id,
                        Some(&parsed.thread_id),
                        "attachment",
                        item.mime_type.trim(),
                        &decoded,
                    )
                    .await
                {
                    Ok(rec) => rec,
                    Err(err) => return Err(map_core_error(err)),
                };
                let abs_path = state
                    .store
                    .blob_abs_path(&record)
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned());
                let size_bytes = match u64::try_from(record.size_bytes.max(0)) {
                    Ok(n) => n,
                    Err(_) => 0,
                };
                persisted.push(AttachmentRef {
                    id: record.id,
                    name: item.name.trim().to_string(),
                    mime_type: record.mime_type,
                    size_bytes,
                    path: abs_path,
                });
            }
            serialize_result(AttachmentPersistInlineResult {
                attachments: persisted,
            })
        }
        "attachment.create_asset_url" => {
            let parsed: AttachmentCreateAssetUrlParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let (target, default_name, source_path) = if let Some(blob_id) = parsed
                .attachment_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let record = match state.store.get_blob(blob_id).await {
                    Ok(rec) => rec,
                    Err(err) => return Err(map_core_error(err)),
                };
                (
                    crate::http::AssetTarget::Blob { blob_id: record.id },
                    "attachment.bin".to_string(),
                    None,
                )
            } else if let (Some(cwd), Some(path)) = (
                parsed
                    .cwd
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
                parsed
                    .path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
            ) {
                let cwd_owned = cwd.to_string();
                let path_owned = path.to_string();
                let validate_res = tokio::task::spawn_blocking(move || {
                    kingscode_git::workspace_fs::read_asset_file_bytes(&cwd_owned, &path_owned)
                })
                .await;
                let (abs_path, _, _) = match validate_res {
                    Ok(Ok(res)) => res,
                    Ok(Err(err)) => return Err(crate::git_rpc::map_git_error(err)),
                    Err(err) => {
                        return Err(RpcError {
                            code: "internal_error".to_string(),
                            message: format!("asset check failed: {err}"),
                        });
                    }
                };
                let fallback_name = match abs_path.file_name().and_then(|n| n.to_str()) {
                    Some(n) if !n.is_empty() => n.to_string(),
                    _ => "asset.bin".to_string(),
                };
                (
                    crate::http::AssetTarget::WorkspaceFile {
                        cwd: cwd.to_string(),
                        path: path.to_string(),
                    },
                    fallback_name,
                    Some(abs_path.to_string_lossy().into_owned()),
                )
            } else {
                return Err(RpcError {
                    code: "invalid_params".to_string(),
                    message: "attachmentId or (cwd and path) is required for asset URL creation"
                        .to_string(),
                });
            };

            let raw_name = match parsed.file_name.as_deref() {
                Some(name) if !name.trim().is_empty() => name,
                _ => default_name.as_str(),
            };
            let safe_name = crate::http::sanitize_url_filename(raw_name);
            let token = match crate::http::mint_random_token() {
                Ok(t) => t,
                Err(msg) => {
                    return Err(RpcError {
                        code: "internal_error".to_string(),
                        message: msg,
                    });
                }
            };
            let now_ms = crate::http::now_epoch_ms();
            let expires_at_ms = now_ms.saturating_add(crate::http::CAPABILITY_TOKEN_TTL_MS);
            crate::http::insert_capability_token(
                &mut state.asset_tokens.lock(),
                token.clone(),
                crate::http::AssetAccessToken {
                    target,
                    file_name: raw_name.trim().to_string(),
                    mime_type: parsed.mime_type,
                    disposition: parsed.disposition,
                    expires_at_ms,
                },
                now_ms,
            );
            serialize_result(AttachmentCreateAssetUrlResult {
                relative_url: format!("/api/assets/{token}/{safe_name}"),
                expires_at_ms,
                source_path,
            })
        }
        "local_servers.subscribe" => {
            let snapshot = state.local_servers.poll_once(state).await;
            if let Some(tx_clone) = reply_tx.upgrade() {
                let (mut sub, _) = state.local_servers.subscribe();
                let handle = tokio::spawn(async move {
                    loop {
                        match sub.rx.recv().await {
                            Ok(update) => {
                                if let Ok(payload) = serde_json::to_value(update)
                                    && tx_clone
                                        .send(WsOutbound::text(ServerFrame::TopicEvent {
                                            topic: "local_servers".to_string(),
                                            payload,
                                        }))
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
                });
                subs.set_local_servers_task(handle, req_seq);
            }
            serialize_result(snapshot)
        }
        "preview.open_tunnel" => {
            let parsed: kingscode_protocol::PreviewOpenTunnelParams = match parse_params(params) {
                Ok(parsed) => parsed,
                Err(error) => return Err(error),
            };
            match crate::preview::open(state, auth, parsed.port, parsed.host.as_deref()).await {
                Ok(result) => serialize_result(result),
                Err(error) => Err(error),
            }
        }
        "preview.close_tunnel" => {
            let parsed: kingscode_protocol::PreviewCloseTunnelParams = match parse_params(params) {
                Ok(parsed) => parsed,
                Err(error) => return Err(error),
            };
            state.auth.previews.close(auth, &parsed.token);
            serialize_result(kingscode_protocol::PreviewCloseTunnelResult {})
        }
        "local_servers.unsubscribe" => {
            subs.remove_local_servers_task(req_seq);
            Ok(serde_json::json!({ "unsubscribed": true }))
        }
        "gh.run" | "thread.set_links" => {
            crate::pr_rpc::dispatch_pr_rpc(state, method, params).await
        }
        other if crate::agent_sessions::handles(other) => {
            crate::agent_sessions::dispatch(state, other, params).await
        }
        other if other.starts_with("pty.") => {
            crate::pty_rpc::dispatch_pty_rpc(state, other, params, reply_tx, subs, req_seq).await
        }
        other if other.starts_with("preview.") => {
            crate::preview_rpc::dispatch_preview_rpc(state, other, params, reply_tx, subs, req_seq)
                .await
        }
        "auth.access_subscribe" => {
            subscribe_auth_access(state, auth, reply_tx, subs, req_seq, start_after).await
        }
        "auth.access_unsubscribe" => {
            let unsubscribed = subs.remove_topic_task("auth.access", req_seq);
            Ok(serde_json::json!({ "unsubscribed": unsubscribed }))
        }
        "filesystem.browse" => crate::filesystem_rpc::dispatch(params).await,
        other
            if other == "thread.worktree_occupants"
                || other.starts_with("workspace.")
                || other.starts_with("git.")
                || other.starts_with("worktree.") =>
        {
            crate::git_rpc::dispatch_workspace_or_git_rpc(
                state, other, params, reply_tx, subs, req_seq,
            )
            .await
        }
        other => Err(unknown_method(other)),
    }
}

async fn build_auth_access_snapshot(
    state: &DaemonState,
    revision: u64,
    subscriber_client_id: Option<&str>,
) -> Result<Value, RpcError> {
    let now_ms = crate::now_ms();
    let pairing_links = match state.store.list_active_auth_pairing_tokens(now_ms).await {
        Ok(list) => list,
        Err(err) => return Err(map_core_error(err)),
    };
    let client_sessions = match state.store.list_active_auth_clients(now_ms).await {
        Ok(list) => list,
        Err(err) => return Err(map_core_error(err)),
    };
    Ok(crate::auth::format_access_snapshot_event(
        revision,
        &pairing_links,
        &client_sessions,
        &state.auth,
        subscriber_client_id,
    ))
}

async fn subscribe_auth_access(
    state: &Arc<DaemonState>,
    auth: &crate::auth::AuthContext,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    subs: &ConnectionSubscriptions,
    req_seq: u64,
    start_after: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<Value, RpcError> {
    // Subscribe before loading the snapshot so concurrent mutations cannot fall between the two.
    let mut rx = state.auth.subscribe_access_changes();
    let snapshot_revision = state.auth.current_access_revision();
    let subscriber_client_id = auth.client_id().map(str::to_string);
    let initial_snapshot =
        match build_auth_access_snapshot(state, snapshot_revision, subscriber_client_id.as_deref())
            .await
        {
            Ok(payload) => payload,
            Err(err) => return Err(err),
        };

    if let Some(tx) = reply_tx.upgrade() {
        let weak_state = Arc::downgrade(state);
        let handle = tokio::spawn(async move {
            if let Some(gate) = start_after {
                let _ = gate.await;
            }
            if tx
                .send(WsOutbound::text(ServerFrame::TopicEvent {
                    topic: "auth.access".to_string(),
                    payload: initial_snapshot,
                }))
                .await
                .is_err()
            {
                return;
            }

            let mut last_revision = snapshot_revision;
            loop {
                match rx.recv().await {
                    Ok(change) => {
                        if change.revision <= last_revision {
                            continue;
                        }
                        last_revision = change.revision;
                        let Some(state) = weak_state.upgrade() else {
                            break;
                        };
                        let payload = crate::auth::format_access_change_event(
                            &change,
                            &state.auth,
                            subscriber_client_id.as_deref(),
                        );
                        if tx
                            .send(WsOutbound::text(ServerFrame::TopicEvent {
                                topic: "auth.access".to_string(),
                                payload,
                            }))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let Some(state) = weak_state.upgrade() else {
                            break;
                        };
                        let revision = state.auth.current_access_revision();
                        let Ok(payload) = build_auth_access_snapshot(
                            &state,
                            revision,
                            subscriber_client_id.as_deref(),
                        )
                        .await
                        else {
                            continue;
                        };
                        last_revision = revision;
                        if tx
                            .send(WsOutbound::text(ServerFrame::TopicEvent {
                                topic: "auth.access".to_string(),
                                payload,
                            }))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        subs.set_topic_task("auth.access", handle, req_seq);
    }

    Ok(serde_json::json!({ "subscribed": true }))
}

async fn create_new_project(
    state: &Arc<DaemonState>,
    params: ProjectCreateNewParams,
) -> Result<Value, RpcError> {
    let folder_name = match kingscode_git::validate_single_folder_segment(&params.name) {
        Ok(name) => name,
        Err(err) => {
            return Err(RpcError {
                code: "invalid_params".to_string(),
                message: err.to_string(),
            });
        }
    };
    let parent_raw = match params
        .parent_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let expanded = kingscode_git::workspace_fs::expand_tilde(raw);
            if !expanded.is_absolute() {
                return Err(rpc_error(
                    "invalid_params",
                    "parentPath must resolve to an absolute directory path",
                ));
            }
            expanded
        }
        None => crate::new_projects_root(),
    };
    if let Err(err) = tokio::fs::create_dir_all(&parent_raw).await {
        return Err(RpcError {
            code: "internal_error".to_string(),
            message: format!(
                "Failed to create projects parent directory {}: {err}",
                parent_raw.display()
            ),
        });
    }
    let parent_canon = match tokio::fs::canonicalize(&parent_raw).await {
        Ok(path) => path,
        Err(err) => {
            return Err(RpcError {
                code: "internal_error".to_string(),
                message: format!(
                    "Failed to resolve projects parent directory {}: {err}",
                    parent_raw.display()
                ),
            });
        }
    };
    let target_dir = parent_canon.join(&folder_name);
    let existed = target_dir.exists();
    if existed {
        if !target_dir.is_dir() {
            return Err(RpcError {
                code: "invalid_params".to_string(),
                message: format!(
                    "Destination '{}' already exists and is not a directory",
                    target_dir.display()
                ),
            });
        }
        let mut entries = match tokio::fs::read_dir(&target_dir).await {
            Ok(entries) => entries,
            Err(err) => {
                return Err(RpcError {
                    code: "internal_error".to_string(),
                    message: format!(
                        "Failed to inspect destination directory {}: {err}",
                        target_dir.display()
                    ),
                });
            }
        };
        match entries.next_entry().await {
            Ok(Some(_)) => {
                return Err(RpcError {
                    code: "invalid_params".to_string(),
                    message: format!(
                        "Destination '{}' already exists and is not empty",
                        target_dir.display()
                    ),
                });
            }
            Ok(None) => {}
            Err(err) => {
                return Err(RpcError {
                    code: "internal_error".to_string(),
                    message: format!(
                        "Failed to inspect destination directory {}: {err}",
                        target_dir.display()
                    ),
                });
            }
        }
    } else if let Err(err) = tokio::fs::create_dir_all(&target_dir).await {
        return Err(RpcError {
            code: "internal_error".to_string(),
            message: format!(
                "Failed to create project directory {}: {err}",
                target_dir.display()
            ),
        });
    }

    if params.init_git {
        let env_map = state.env_resolver.current_env();
        if let Err(err) =
            kingscode_git::diff::init_repo(&state.git_runner, &target_dir, &env_map).await
        {
            if !existed {
                let _ = tokio::fs::remove_dir_all(&target_dir).await;
            }
            return Err(crate::git_rpc::map_git_error(err));
        }
    }

    let project_name = match params
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(title) => title.to_string(),
        None => folder_name,
    };
    let project = match state
        .store
        .add_project(ProjectAddParams {
            id: None,
            root_path: target_dir.to_string_lossy().into_owned(),
            name: Some(project_name),
            setup_script: None,
        })
        .await
    {
        Ok(project) => project,
        Err(err) => {
            if !existed {
                let _ = tokio::fs::remove_dir_all(&target_dir).await;
            }
            return Err(map_core_error(err));
        }
    };

    serialize_result(ProjectCreateNewResult { project })
}

fn rpc_error(code: &str, message: impl Into<String>) -> RpcError {
    RpcError {
        code: code.to_string(),
        message: message.into(),
    }
}

/// `turn.rollback`: rewinds an idle thread to `target_turn_index` (0 = before the first turn).
/// Stops the live agent session, optionally restores files from the checkpoint after that
/// turn, marks later turns superseded, and leaves a note (and, for Claude Code, a session
/// fork) for the next turn. Returns `needs_confirmation` without changing anything when the
/// file restore needs an explicit `allow_*` flag.
async fn rollback_thread(
    state: &Arc<DaemonState>,
    params: TurnRollbackParams,
) -> Result<TurnRollbackResult, RpcError> {
    // Held for the whole rollback: no turn may start on this thread (`turn.send`,
    // `turn.queue_add`, `turn.steer`, queued starts) and no second rollback may run meanwhile.
    let _rollback_guard = match state.agent_manager.begin_rollback(&params.thread_id) {
        Ok(guard) => guard,
        Err(err) => return Err(map_agent_error(err)),
    };
    let thread = match state.store.get_thread(&params.thread_id).await {
        Ok(t) => t,
        Err(err) => return Err(map_core_error(err)),
    };
    if matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::WaitingApproval | ThreadStatus::SetupRunning
    ) {
        return Err(rpc_error(
            "thread_busy",
            "Stop the running turn before rolling back this thread",
        ));
    }
    if params.target_turn_index < 0 {
        return Err(rpc_error(
            "invalid_params",
            "targetTurnIndex must be 0 or greater",
        ));
    }
    let project = match state.store.get_project(&thread.project_id).await {
        Ok(p) => p,
        Err(err) => return Err(map_core_error(err)),
    };
    let turns = match state.store.list_turns(&thread.id).await {
        Ok(list) => list
            .into_iter()
            .filter(|turn| turn.status != TurnStatus::Superseded)
            .collect::<Vec<_>>(),
        Err(err) => return Err(map_core_error(err)),
    };
    let Some(boundary) = crate::git_rpc::turn_boundary(&turns, params.target_turn_index) else {
        return Err(rpc_error(
            "invalid_params",
            format!(
                "Turn {} does not exist or was already rolled back",
                params.target_turn_index
            ),
        ));
    };
    let cwd = match thread.worktree_path {
        Some(ref path) => std::path::PathBuf::from(path),
        None => std::path::PathBuf::from(&project.root_path),
    };
    // Rewinding only the conversation touches nothing other threads share. Restoring files
    // rewrites the whole folder, so it holds the folder against turns starting there and
    // refuses when it would undo another thread's work.
    let _restore_reservation = if params.restore_files {
        let reservation = state.agent_manager.reserve_workspace_restore(&cwd).await;
        let sharing = match threads_sharing_workspace(state, &thread.id, &cwd).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        if let Some(active) = sharing.iter().find(|other| {
            matches!(
                other.status,
                ThreadStatus::Running | ThreadStatus::WaitingApproval | ThreadStatus::SetupRunning
            )
        }) {
            return Err(rpc_error(
                "thread_busy",
                format!(
                    "\"{}\" is working in the same folder. Stop it before restoring files, or rewind the conversation without restoring files.",
                    active.title
                ),
            ));
        }
        let since_ms = checkpoint_taken_at_ms(&turns, params.target_turn_index);
        for other in &sharing {
            let other_turns = match state.store.list_turns(&other.id).await {
                Ok(list) => list,
                Err(err) => return Err(map_core_error(err)),
            };
            if worked_since(&other_turns, since_ms) {
                return Err(rpc_error(
                    "shared_workspace",
                    format!(
                        "\"{}\" has worked in this folder since that point, so restoring files would undo its changes too. Rewind the conversation without restoring files instead.",
                        other.title
                    ),
                ));
            }
        }
        Some(reservation)
    } else {
        None
    };

    state.agent_manager.evict_session(&thread.id).await;

    let mut safety_commit_sha = None;
    let mut head_drifted = false;
    let mut warning = None;
    if params.restore_files {
        let Some(target_commit_sha) = boundary.commit_sha else {
            return Err(rpc_error(
                "invalid_state",
                format!(
                    "No checkpoint was captured for turn {}, so files cannot be restored",
                    params.target_turn_index
                ),
            ));
        };
        let request = kingscode_git::RollbackRequest {
            repo_path: cwd,
            thread_id: thread.id.clone(),
            rollback_id: Uuid::new_v4().to_string(),
            trash_root: state.store.data_dir().join("trash"),
            target_commit_sha,
            target_head_sha: boundary.head_sha,
            target_index_sha: boundary.index_sha,
            restore_index: params.restore_index,
            allow_without_safety_snapshot: params.allow_without_safety_snapshot == Some(true),
            allow_large_delete: params.allow_large_delete == Some(true),
        };
        match kingscode_git::rollback_to_checkpoint(
            &state.git_runner,
            Some(&state.workspace_watcher),
            &request,
        )
        .await
        {
            Ok(kingscode_git::RollbackOutcome::RolledBack {
                safety_commit_sha: safety,
                head_drifted: drifted,
                warning: rollback_warning,
                ..
            }) => {
                safety_commit_sha = safety;
                head_drifted = drifted;
                warning = rollback_warning;
            }
            Ok(kingscode_git::RollbackOutcome::NeedsConfirmation {
                reason,
                message,
                affected_paths,
            }) => {
                let reason = match reason {
                    kingscode_git::RollbackConfirmationReason::SafetySnapshotAborted => {
                        "safety_snapshot_aborted"
                    }
                    kingscode_git::RollbackConfirmationReason::TooManyDeletions => {
                        "too_many_deletions"
                    }
                };
                return Ok(TurnRollbackResult {
                    status: "needs_confirmation".to_string(),
                    rolled_back_to_turn_index: params.target_turn_index,
                    superseded_turn_ids: Vec::new(),
                    safety_commit_sha: None,
                    head_drifted: false,
                    warning: Some(message),
                    confirmation_reason: Some(reason.to_string()),
                    affected_paths,
                });
            }
            Err(err) => return Err(crate::git_rpc::map_git_error(err)),
        }
    }

    let superseded_turn_ids = match state
        .store
        .supersede_turns_after(&thread.id, params.target_turn_index)
        .await
    {
        Ok(ids) => ids,
        Err(err) => return Err(map_core_error(err)),
    };
    let position = if params.target_turn_index == 0 {
        "before turn 1".to_string()
    } else {
        format!("after turn {}", params.target_turn_index)
    };
    let note = if params.restore_files {
        format!("Workspace files were rolled back to the state {position}.")
    } else {
        format!("Conversation was rewound to {position}; workspace files were left unchanged.")
    };
    let fork_session = match params.fork_session {
        Some(fork) => fork,
        None => thread.provider == ProviderKind::ClaudeCode,
    };
    if let Err(err) = state
        .store
        .set_thread_rollback_state(&thread.id, Some(&note), fork_session)
        .await
    {
        return Err(map_core_error(err));
    }
    if let Err(err) = state
        .store
        .append_durable_event(
            &thread.id,
            None,
            DurableEvent::ThreadRolledBack {
                thread_id: thread.id.clone(),
                target_turn_index: params.target_turn_index,
                superseded_turn_ids: superseded_turn_ids.clone(),
                restore_files: params.restore_files,
                head_drifted,
                warning: warning.clone(),
            },
        )
        .await
    {
        return Err(map_core_error(err));
    }
    Ok(TurnRollbackResult {
        status: "completed".to_string(),
        rolled_back_to_turn_index: params.target_turn_index,
        superseded_turn_ids,
        safety_commit_sha,
        head_drifted,
        warning,
        confirmation_reason: None,
        affected_paths: Vec::new(),
    })
}

/// Every other thread, archived ones included, whose workspace directory resolves to the same
/// place as `cwd`: local threads of a project sharing its folder, and shared worktrees.
async fn threads_sharing_workspace(
    state: &Arc<DaemonState>,
    thread_id: &str,
    cwd: &std::path::Path,
) -> Result<Vec<kingscode_protocol::Thread>, RpcError> {
    let target = canonical_or_raw(cwd);
    let threads = match state.store.list_threads(None, true).await {
        Ok(list) => list,
        Err(err) => return Err(map_core_error(err)),
    };
    let mut project_roots: std::collections::HashMap<String, std::path::PathBuf> =
        std::collections::HashMap::new();
    let mut sharing = Vec::new();
    for other in threads {
        if other.id == thread_id {
            continue;
        }
        let other_cwd = match other.worktree_path {
            Some(ref path) => std::path::PathBuf::from(path),
            None => match project_roots.get(&other.project_id) {
                Some(root) => root.clone(),
                None => match state.store.get_project(&other.project_id).await {
                    Ok(project) => {
                        let root = std::path::PathBuf::from(&project.root_path);
                        project_roots.insert(other.project_id.clone(), root.clone());
                        root
                    }
                    Err(err) => return Err(map_core_error(err)),
                },
            },
        };
        if canonical_or_raw(&other_cwd) == target {
            sharing.push(other);
        }
    }
    Ok(sharing)
}

/// When the checkpoint a rollback to `target_turn_index` restores was taken: before the first
/// turn for index 0, otherwise when that turn finished (or started, if it never finished).
fn checkpoint_taken_at_ms(turns: &[kingscode_protocol::Turn], target_turn_index: i64) -> i64 {
    if target_turn_index == 0 {
        return match turns.first() {
            Some(first) => first.started_at_ms,
            None => 0,
        };
    }
    match turns
        .iter()
        .find(|turn| turn.turn_index == target_turn_index)
    {
        Some(turn) => match turn.finished_at_ms {
            Some(finished) => finished,
            None => turn.started_at_ms,
        },
        None => 0,
    }
}

/// True when any of `turns` was still running at or after `since_ms`, so it may have changed
/// files a restore to that point would overwrite. Superseded turns count: a rewind that kept
/// files left their changes in place.
fn worked_since(turns: &[kingscode_protocol::Turn], since_ms: i64) -> bool {
    turns.iter().any(|turn| match turn.finished_at_ms {
        Some(finished) => finished >= since_ms,
        None => true,
    })
}

/// `path` with symlinks resolved, or as given when it cannot be resolved (e.g. missing).
fn canonical_or_raw(path: &std::path::Path) -> std::path::PathBuf {
    match std::fs::canonicalize(path) {
        Ok(resolved) => resolved,
        Err(_) => path.to_path_buf(),
    }
}

fn unknown_method(method: &str) -> RpcError {
    RpcError {
        code: "method_not_found".to_string(),
        message: format!("Unknown RPC method '{method}'"),
    }
}

async fn dispatch_thread_generate_title(
    state: &Arc<DaemonState>,
    params: Value,
) -> Result<Value, RpcError> {
    let parsed: ThreadGenerateTitleParams = match parse_params(params) {
        Ok(p) => p,
        Err(e) => return Err(e),
    };
    let agent_id = parsed.text_generation_agent_id.trim();
    if agent_id.is_empty() {
        return Err(rpc_error(
            "invalid_params",
            "textGenerationAgentId is required to generate a thread title",
        ));
    }
    let thread = match state.store.get_thread(&parsed.thread_id).await {
        Ok(thread) => thread,
        Err(err) => return Err(map_core_error(err)),
    };
    let project = match state.store.get_project(&thread.project_id).await {
        Ok(project) => project,
        Err(err) => return Err(map_core_error(err)),
    };
    let (first_user_message, first_assistant_reply) = match state
        .store
        .read_thread_title_context(&parsed.thread_id)
        .await
    {
        Ok(context) => context,
        Err(err) => return Err(map_core_error(err)),
    };
    let Some(user_message) = first_user_message else {
        return Err(rpc_error(
            "invalid_state",
            "Thread has no user message to generate a title from",
        ));
    };

    let cwd = match thread
        .worktree_path
        .as_deref()
        .map(std::path::PathBuf::from)
        .filter(|path| path.exists())
    {
        Some(path) => path,
        None => {
            let root = std::path::PathBuf::from(&project.root_path);
            if root.exists() {
                root
            } else {
                state.store.data_dir().to_path_buf()
            }
        }
    };

    let prompt = thread_title_prompt(
        &user_message,
        first_assistant_reply.as_deref(),
        parsed.instructions.as_deref(),
    );
    let generated_title = match state
        .agent_manager
        .generate_thread_title(
            agent_id,
            parsed.text_generation_model.as_deref(),
            match parsed.text_generation_config_values.as_deref() {
                Some(values) => values,
                None => &[],
            },
            &cwd,
            &prompt,
        )
        .await
    {
        Ok(title) => title,
        Err(err) => return Err(map_agent_error(err)),
    };

    if let Some(expected_title) = parsed.only_if_title_is.as_deref() {
        match state.store.get_thread(&parsed.thread_id).await {
            Ok(current) if current.title.trim() != expected_title.trim() => {
                return serialize_result(ThreadGenerateTitleResult { thread: current });
            }
            Ok(_) => {}
            Err(err) => return Err(map_core_error(err)),
        }
    }
    let updated = match state
        .store
        .rename_thread(&parsed.thread_id, &generated_title)
        .await
    {
        Ok(thread) => thread,
        Err(err) => return Err(map_core_error(err)),
    };
    serialize_result(ThreadGenerateTitleResult { thread: updated })
}

async fn dispatch_thread_suggest_prompt(
    state: &Arc<DaemonState>,
    params: Value,
) -> Result<Value, RpcError> {
    let parsed: ThreadSuggestPromptParams = match parse_params(params) {
        Ok(p) => p,
        Err(e) => return Err(e),
    };
    let agent_id = parsed.text_generation_agent_id.trim();
    if agent_id.is_empty() {
        return Err(rpc_error(
            "invalid_params",
            "textGenerationAgentId is required to suggest a follow-up prompt",
        ));
    }
    let thread = match state.store.get_thread(&parsed.thread_id).await {
        Ok(thread) => thread,
        Err(err) => return Err(map_core_error(err)),
    };
    let project = match state.store.get_project(&thread.project_id).await {
        Ok(project) => project,
        Err(err) => return Err(map_core_error(err)),
    };
    let (last_user_message, last_assistant_reply) = match state
        .store
        .read_thread_recent_exchange(&parsed.thread_id)
        .await
    {
        Ok(context) => context,
        Err(err) => return Err(map_core_error(err)),
    };
    let (Some(user_message), Some(assistant_reply)) = (last_user_message, last_assistant_reply)
    else {
        return serialize_result(ThreadSuggestPromptResult { suggestion: None });
    };

    let cwd = match thread
        .worktree_path
        .as_deref()
        .map(std::path::PathBuf::from)
        .filter(|path| path.exists())
    {
        Some(path) => path,
        None => {
            let root = std::path::PathBuf::from(&project.root_path);
            if root.exists() {
                root
            } else {
                state.store.data_dir().to_path_buf()
            }
        }
    };

    let prompt = prompt_suggestion_prompt(&user_message, &assistant_reply);
    let suggestion = match state
        .agent_manager
        .generate_prompt_suggestion(
            agent_id,
            parsed.text_generation_model.as_deref(),
            match parsed.text_generation_config_values.as_deref() {
                Some(values) => values,
                None => &[],
            },
            &cwd,
            &prompt,
        )
        .await
    {
        Ok(suggestion) => suggestion,
        Err(err) => return Err(map_agent_error(err)),
    };

    serialize_result(ThreadSuggestPromptResult { suggestion })
}

/// The branch `create_worktree` gives a worktree thread until it is named (`kc/<thread id>/…`).
fn is_temporary_thread_branch(branch: &str, thread_id: &str) -> bool {
    branch
        .strip_prefix("kc/")
        .and_then(|rest| rest.strip_prefix(thread_id))
        .is_some_and(|rest| rest.starts_with('/'))
}

async fn dispatch_thread_generate_branch_name(
    state: &Arc<DaemonState>,
    params: Value,
) -> Result<Value, RpcError> {
    let parsed: ThreadGenerateBranchNameParams = match parse_params(params) {
        Ok(p) => p,
        Err(e) => return Err(e),
    };
    let agent_id = parsed.text_generation_agent_id.trim();
    if agent_id.is_empty() {
        return Err(rpc_error(
            "invalid_params",
            "textGenerationAgentId is required to name a branch",
        ));
    }
    let thread = match state.store.get_thread(&parsed.thread_id).await {
        Ok(thread) => thread,
        Err(err) => return Err(map_core_error(err)),
    };
    let unchanged = |thread: kingscode_protocol::Thread| {
        serialize_result(ThreadGenerateBranchNameResult {
            thread,
            renamed: false,
        })
    };
    let (Some(branch), Some(worktree)) = (thread.branch.clone(), thread.worktree_path.clone())
    else {
        return unchanged(thread);
    };
    let worktree = std::path::PathBuf::from(worktree);
    if !is_temporary_thread_branch(&branch, &thread.id) || !worktree.exists() {
        return unchanged(thread);
    }
    let env_map = state.env_resolver.current_env();
    let upstream = state
        .git_runner
        .run(
            &worktree,
            &env_map,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
            true,
            kingscode_git::runner::DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await;
    if upstream.is_ok_and(|out| out.success) {
        return unchanged(thread);
    }
    let (first_user_message, _) = match state
        .store
        .read_thread_title_context(&parsed.thread_id)
        .await
    {
        Ok(context) => context,
        Err(err) => return Err(map_core_error(err)),
    };
    let Some(user_message) = first_user_message else {
        return unchanged(thread);
    };
    let mode = match parsed.mode {
        BranchNamingModeParam::Static => BranchNamingMode::Static,
        BranchNamingModeParam::Semantic => BranchNamingMode::Semantic,
        BranchNamingModeParam::Custom => BranchNamingMode::Custom,
    };
    let prompt = branch_name_prompt(&user_message, mode, parsed.instructions.as_deref());
    let prefix = match parsed.prefix.as_deref() {
        Some(prefix) => prefix,
        None => "",
    };
    let generated = match state
        .agent_manager
        .generate_branch_name(
            agent_id,
            parsed.text_generation_model.as_deref(),
            match parsed.text_generation_config_values.as_deref() {
                Some(values) => values,
                None => &[],
            },
            &worktree,
            &prompt,
            mode,
            prefix,
        )
        .await
    {
        Ok(name) => name,
        Err(err) => return Err(map_agent_error(err)),
    };
    let valid = match state
        .git_runner
        .validate_branch_name(&worktree, &env_map, &generated)
        .await
    {
        Ok(name) => name,
        Err(err) => return Err(crate::git_rpc::map_git_error(err)),
    };
    // Another branch may already hold the name; number the new one.
    let mut candidate = valid.clone();
    for suffix in 2..100 {
        let exists = state
            .git_runner
            .run(
                &worktree,
                &env_map,
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{candidate}"),
                ],
                true,
                kingscode_git::runner::DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            .is_ok_and(|out| out.success);
        if !exists {
            break;
        }
        candidate = format!("{valid}-{suffix}");
    }
    // The user may have switched or renamed the branch while the model was thinking.
    let current = match state.store.get_thread(&parsed.thread_id).await {
        Ok(current) => current,
        Err(err) => return Err(map_core_error(err)),
    };
    if current.branch.as_deref() != Some(branch.as_str()) {
        return unchanged(current);
    }
    if let Err(err) = state
        .git_runner
        .run_ok(
            &worktree,
            &env_map,
            &["branch", "-m", &branch, &candidate],
            false,
            kingscode_git::runner::DEFAULT_GIT_WRITE_TIMEOUT,
        )
        .await
    {
        return Err(crate::git_rpc::map_git_error(err));
    }
    let updated = match state
        .store
        .update_thread_workspace(&parsed.thread_id, Some(Some(candidate)), None)
        .await
    {
        Ok(thread) => thread,
        Err(err) => return Err(map_core_error(err)),
    };
    serialize_result(ThreadGenerateBranchNameResult {
        thread: updated,
        renamed: true,
    })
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
        "agent.list_skills" => {
            let parsed: kingscode_protocol::AgentListSkillsParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let cwd = parsed
                .cwd
                .as_deref()
                .map(std::path::PathBuf::from)
                .filter(|path| path.is_dir());
            let mut agents = Vec::new();
            for agent_id in parsed.agent_ids {
                if let Ok(skills) = state
                    .agent_manager
                    .list_skills(&agent_id, cwd.as_deref())
                    .await
                {
                    agents.push(kingscode_protocol::AgentSkillList { agent_id, skills });
                }
            }
            serialize_result(kingscode_protocol::AgentListSkillsResult { agents })
        }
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
        "agent.registry.search" => {
            let parsed: AgentRegistrySearchParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            // Matches the UI's own cap (`ACP_REGISTRY_MAX_AGENTS`).
            let limit = match parsed
                .limit
                .map(|limit| usize::try_from(limit.clamp(1, 512)))
            {
                Some(Ok(limit)) => limit,
                _ => 512,
            };
            match state
                .agent_manager
                .registry_search(&parsed.query, limit)
                .await
            {
                Ok(agents) => serialize_result(AgentRegistrySearchResult { agents }),
                Err(err) => Err(map_agent_error(err)),
            }
        }
        "agent.install.latest" => {
            let parsed: AgentInstallParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state.agent_manager.install_latest(&parsed.agent_id).await {
                Ok(latest) => serialize_result(latest),
                Err(err) => Err(map_agent_error(err)),
            }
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

#[cfg(test)]
mod stream_delta_merge_tests {
    use super::{EphemeralDelta, merge_stream_delta};

    fn text(message_id: &str, offset: u64, text: &str) -> EphemeralDelta {
        EphemeralDelta::TextDelta {
            thread_id: "t".to_string(),
            turn_id: "turn".to_string(),
            message_id: message_id.to_string(),
            content_index: 0,
            offset,
            text: text.to_string(),
        }
    }

    #[test]
    fn joins_consecutive_text_for_the_same_block_keeping_the_first_offset() {
        let mut delta = text("m1", 4, "Hel");
        assert!(merge_stream_delta(&mut delta, text("m1", 7, "lo")).is_none());
        match delta {
            EphemeralDelta::TextDelta { offset, text, .. } => {
                assert_eq!(offset, 4);
                assert_eq!(text, "Hello");
            }
            _ => panic!("merged delta changed kind"),
        }
    }

    #[test]
    fn leaves_other_blocks_and_kinds_unmerged() {
        let mut delta = text("m1", 0, "a");
        let other_message = merge_stream_delta(&mut delta, text("m2", 0, "b"));
        assert!(matches!(
            other_message,
            Some(EphemeralDelta::TextDelta { .. })
        ));
        let thinking = EphemeralDelta::ThinkingDelta {
            thread_id: "t".to_string(),
            turn_id: "turn".to_string(),
            message_id: "m1".to_string(),
            content_index: 0,
            offset: 1,
            text: "b".to_string(),
        };
        let other_kind = merge_stream_delta(&mut delta, thinking);
        assert!(matches!(
            other_kind,
            Some(EphemeralDelta::ThinkingDelta { .. })
        ));
    }

    #[test]
    fn stops_joining_at_the_size_cap() {
        let mut delta = text("m1", 0, &"a".repeat(super::MAX_MERGED_DELTA_BYTES));
        assert!(merge_stream_delta(&mut delta, text("m1", 0, "b")).is_some());
    }
}

#[cfg(test)]
mod branch_naming_tests {
    use super::is_temporary_thread_branch;

    #[test]
    fn only_the_daemon_generated_branch_is_temporary() {
        assert!(is_temporary_thread_branch("kc/t-1/abcd1234", "t-1"));
        assert!(!is_temporary_thread_branch("kc/t-10/abcd1234", "t-1"));
        assert!(!is_temporary_thread_branch("feat/add-search", "t-1"));
        assert!(!is_temporary_thread_branch("kc/t-1", "t-1"));
    }
}

/// Creates a thread (preparing scratch folder / managed worktree when requested), optionally
/// attaching persisted delegated subagent metadata from creation time.
pub(crate) async fn create_thread_internal(
    state: &Arc<DaemonState>,
    parsed: ThreadCreateParams,
    subagent: Option<kingscode_protocol::ThreadSubagentMeta>,
) -> Result<kingscode_protocol::Thread, RpcError> {
    create_thread_with_origin(state, parsed, subagent, None).await
}

/// Creates a peer thread with its credential owner and runtime ceiling on the initial row.
pub(crate) async fn create_peer_thread_internal(
    state: &Arc<DaemonState>,
    parsed: ThreadCreateParams,
    origin: kingscode_core::PeerThreadOrigin,
) -> Result<kingscode_protocol::Thread, RpcError> {
    create_thread_with_origin(state, parsed, None, Some(origin)).await
}

async fn create_thread_with_origin(
    state: &Arc<DaemonState>,
    mut parsed: ThreadCreateParams,
    subagent: Option<kingscode_protocol::ThreadSubagentMeta>,
    origin: Option<kingscode_core::PeerThreadOrigin>,
) -> Result<kingscode_protocol::Thread, RpcError> {
    let settings = match state.store.get_settings().await {
        Ok(s) => s,
        Err(err) => return Err(map_core_error(err)),
    };
    if let Err(e) = crate::scratch::prepare_scratch_folder_for_thread(state, &mut parsed).await {
        return Err(e);
    }
    let submodules = parsed.worktree_submodules;
    let (proj_opt, wt_tid_opt) =
        match crate::git_rpc::prepare_worktree_for_thread(state, &mut parsed).await {
            Ok(pair) => pair,
            Err(e) => return Err(e),
        };
    let created = match origin {
        Some(origin) => {
            state
                .store
                .create_peer_thread(parsed, &settings.default_agent_id, origin)
                .await
        }
        None => {
            state
                .store
                .create_thread_with_subagent(parsed, &settings.default_agent_id, subagent)
                .await
        }
    };
    let thread = match created {
        Ok(t) => t,
        Err(err) => return Err(map_core_error(err)),
    };
    if let (Some(project), Some(tid)) = (proj_opt, wt_tid_opt) {
        crate::git_rpc::maybe_start_worktree_setup(
            state,
            project,
            tid,
            thread.worktree_path.clone(),
            thread.branch.clone(),
            thread.base_ref.clone(),
            submodules,
        );
    }
    let _ = state
        .telemetry
        .track(crate::telemetry::TelemetryEvent::ThreadCreated {
            workspace_mode: crate::telemetry::workspace_mode_str(thread.workspace_mode),
            provider_kind: crate::telemetry::provider_kind_str(thread.provider),
            agent_id: crate::telemetry::sanitize_agent_id(&thread.provider_agent_id),
            is_fork: false,
            is_side_chat: thread.side_chat,
        });
    Ok(thread)
}

/// The message `thread.merge_back` sends the target thread: the side chat's conversation, shown
/// to the user and handed to the agent as context. `None` when the side chat has no turns yet.
pub(crate) fn merge_back_message(title: &str, transcript: &str) -> Option<NewQueuedMessage> {
    let transcript = transcript.trim();
    if transcript.is_empty() {
        return None;
    }
    let title = title.trim();
    let header = if title.is_empty() {
        "Merged back from a side chat.".to_string()
    } else {
        format!("Merged back from the side chat \u{201c}{title}\u{201d}.")
    };
    Some(NewQueuedMessage {
        text: format!("{header}\n\n{transcript}"),
        attachments: Vec::new(),
        message_id: None,
        model: None,
        config_values: Vec::new(),
        provider_text: Some(format!(
            "{header} The user discussed the following in a side conversation and wants you to \
             take it into account from now on. Acknowledge it briefly; do not act on it unless \
             it asks you to.\n\n{transcript}"
        )),
        context_json: None,
        provider_agent_id: None,
    })
}

#[cfg(test)]
mod merge_back_tests {
    use super::merge_back_message;

    #[test]
    fn merge_back_carries_the_side_chat_and_skips_empty_ones() {
        assert!(merge_back_message("Ideas", "  ").is_none());
        let message = match merge_back_message("Ideas", "User: try X\n\nAssistant: X works") {
            Some(message) => message,
            None => panic!("expected a message"),
        };
        assert!(
            message
                .text
                .starts_with("Merged back from the side chat \u{201c}Ideas\u{201d}.")
        );
        assert!(message.text.ends_with("Assistant: X works"));
        assert!(
            message
                .provider_text
                .is_some_and(|text| text.contains("User: try X"))
        );
    }
}

#[cfg(test)]
mod ws_writer_tests {
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll};
    use std::time::Duration;

    use axum::extract::ws::Message;
    use futures_util::Sink;
    use kingscode_protocol::{AppSettings, ServerFrame, SystemSettingsSetParams};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    use tokio::sync::{mpsc, oneshot};

    use crate::auth::{AuthContext, SessionMethod};
    use crate::auth_scope::AuthScope;

    use super::{
        ConnectionSubscriptions, WsOutbound, has_notification_settings_param, notification_url,
        preserve_omitted_notification_settings, redact_notification_destinations, run_ws_writer,
    };

    struct RecordingSink {
        sent_tx: mpsc::UnboundedSender<Message>,
        closed: Arc<AtomicBool>,
    }

    impl Sink<Message> for RecordingSink {
        type Error = ();

        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(self: Pin<&mut Self>, item: Message) -> Result<(), Self::Error> {
            let _ = self.sent_tx.send(item);
            Ok(())
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            self.closed.store(true, Ordering::SeqCst);
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn writer_prefers_main_channel_over_pty_binary_and_drains_pty_when_idle() {
        let (out_tx, out_rx) = mpsc::channel::<WsOutbound>(16);
        let (pty_tx, pty_rx) = mpsc::channel::<WsOutbound>(16);

        for idx in 0..4u8 {
            if pty_tx
                .send(WsOutbound::Binary(vec![1, 1, idx]))
                .await
                .is_err()
            {
                panic!("failed to enqueue binary frame");
            }
        }
        for id in ["main-1", "main-2"] {
            let frame = WsOutbound::text(ServerFrame::Res {
                id: id.to_string(),
                ok: true,
                result: None,
                error: None,
            });
            if out_tx.send(frame).await.is_err() {
                panic!("failed to enqueue text frame");
            }
        }

        let (sent_tx, mut sent_rx) = mpsc::unbounded_channel();
        let closed = Arc::new(AtomicBool::new(false));
        let sink = RecordingSink {
            sent_tx,
            closed: Arc::clone(&closed),
        };
        let (_shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let handle = tokio::spawn(run_ws_writer(sink, out_rx, pty_rx, shutdown_rx));

        let mut received = Vec::with_capacity(6);
        for _ in 0..6 {
            match sent_rx.recv().await {
                Some(msg) => received.push(msg),
                None => panic!("writer closed before draining all frames"),
            }
        }

        assert!(matches!(received.first(), Some(Message::Text(_))));
        assert!(matches!(received.get(1), Some(Message::Text(_))));
        for idx in 2..6 {
            assert!(matches!(received.get(idx), Some(Message::Binary(_))));
        }

        drop(out_tx);
        drop(pty_tx);
        if handle.await.is_err() {
            panic!("writer task panicked");
        }
        assert!(closed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn writer_exits_when_main_channel_closes_even_if_pty_sender_is_open() {
        let (out_tx, out_rx) = mpsc::channel::<WsOutbound>(8);
        let (_pty_tx, pty_rx) = mpsc::channel::<WsOutbound>(8);
        drop(out_tx);

        let (sent_tx, _sent_rx) = mpsc::unbounded_channel();
        let closed = Arc::new(AtomicBool::new(false));
        let sink = RecordingSink {
            sent_tx,
            closed: Arc::clone(&closed),
        };
        let (_shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        run_ws_writer(sink, out_rx, pty_rx, shutdown_rx).await;

        assert!(closed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn writer_keeps_draining_main_channel_after_pty_channel_closes() {
        let (out_tx, out_rx) = mpsc::channel::<WsOutbound>(8);
        let (pty_tx, pty_rx) = mpsc::channel::<WsOutbound>(8);
        drop(pty_tx);

        let (sent_tx, mut sent_rx) = mpsc::unbounded_channel();
        let closed = Arc::new(AtomicBool::new(false));
        let sink = RecordingSink {
            sent_tx,
            closed: Arc::clone(&closed),
        };
        let (_shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let handle = tokio::spawn(run_ws_writer(sink, out_rx, pty_rx, shutdown_rx));

        let frame = WsOutbound::text(ServerFrame::Res {
            id: "after-pty-close".to_string(),
            ok: true,
            result: None,
            error: None,
        });
        if out_tx.send(frame).await.is_err() {
            panic!("main channel should still be open");
        }
        drop(out_tx);

        if handle.await.is_err() {
            panic!("writer task panicked");
        }

        assert!(closed.load(Ordering::SeqCst));
        assert!(matches!(sent_rx.recv().await, Some(Message::Text(_))));
        assert!(matches!(sent_rx.recv().await, Some(Message::Close(_))));
        assert!(sent_rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn revoke_drops_non_reading_peer_with_full_send_buffer() {
        let (mut transport, mut peer) = duplex(1);
        assert!(transport.write_all(b"x").await.is_ok());
        let (write_started_tx, write_started_rx) = oneshot::channel();
        let sink = Box::pin(futures_util::sink::unfold(
            (transport, Some(write_started_tx)),
            |(mut transport, write_started_tx), _message: Message| async move {
                if let Some(started) = write_started_tx {
                    let _ = started.send(());
                }
                transport.write_all(b"x").await.map(|()| (transport, None))
            },
        ));

        let (out_tx, out_rx) = mpsc::channel::<WsOutbound>(2);
        let (pty_tx, pty_rx) = mpsc::channel::<WsOutbound>(1);
        for bytes in [vec![1], vec![2]] {
            assert!(out_tx.try_send(WsOutbound::Binary(bytes)).is_ok());
        }
        assert!(pty_tx.try_send(WsOutbound::Binary(vec![3])).is_ok());
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let writer = tokio::spawn(run_ws_writer(sink, out_rx, pty_rx, shutdown_rx));
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), write_started_rx).await,
            Ok(Ok(()))
        ));
        assert!(
            shutdown_tx
                .send(Some(ServerFrame::AuthErr {
                    message: "Session revoked".to_string(),
                }))
                .is_ok()
        );

        assert!(matches!(
            tokio::time::timeout(Duration::from_millis(1500), writer).await,
            Ok(Ok(()))
        ));
        assert!(out_tx.is_closed());
        assert!(pty_tx.is_closed());
        let mut buffered = Vec::new();
        assert!(peer.read_to_end(&mut buffered).await.is_ok());
        assert_eq!(buffered, b"x");
    }

    #[tokio::test]
    async fn revoke_terminal_error_bypasses_queued_frames_before_close() {
        let (out_tx, out_rx) = mpsc::channel::<WsOutbound>(1);
        let (pty_tx, pty_rx) = mpsc::channel::<WsOutbound>(1);
        assert!(out_tx.try_send(WsOutbound::Binary(vec![1])).is_ok());
        assert!(pty_tx.try_send(WsOutbound::Binary(vec![2])).is_ok());

        let (sent_tx, mut sent_rx) = mpsc::unbounded_channel();
        let sink = RecordingSink {
            sent_tx,
            closed: Arc::new(AtomicBool::new(false)),
        };
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        assert!(
            shutdown_tx
                .send(Some(ServerFrame::AuthErr {
                    message: "Session revoked".to_string(),
                }))
                .is_ok()
        );
        run_ws_writer(sink, out_rx, pty_rx, shutdown_rx).await;

        let Some(Message::Text(text)) = sent_rx.recv().await else {
            panic!("expected the terminal error");
        };
        assert!(matches!(
            serde_json::from_str::<ServerFrame>(&text),
            Ok(ServerFrame::AuthErr { message }) if message == "Session revoked"
        ));
        assert!(matches!(sent_rx.recv().await, Some(Message::Close(_))));
        assert!(sent_rx.recv().await.is_none());
    }

    #[test]
    fn subscriptions_hold_weak_pty_binary_sender() {
        let (pty_tx, pty_rx) = mpsc::channel::<WsOutbound>(8);
        let subs = ConnectionSubscriptions::with_pty_sender(pty_tx.downgrade());
        assert!(subs.upgrade_pty_sender().is_some());

        drop(pty_tx);
        assert!(subs.upgrade_pty_sender().is_none());
        assert!(pty_rx.is_closed());
    }

    #[test]
    fn notification_urls_enforce_gateway_origin_and_webhook_destination_rules() {
        assert!(notification_url("", true).is_none());
        assert!(notification_url("https://gateway.example", true).is_some());
        assert!(notification_url("https://gateway.example/", true).is_some());
        assert!(notification_url("http://gateway.example", true).is_none());
        assert!(notification_url("https://user:secret@gateway.example", true).is_none());
        assert!(notification_url("https://@gateway.example", true).is_none());
        assert!(notification_url("https://gateway.example/path", true).is_none());
        assert!(notification_url("https://gateway.example/?token=secret", true).is_none());
        assert!(notification_url("https://hooks.example/path", false).is_some());
        assert!(notification_url("http://hooks.example/path", false).is_some());
        assert!(notification_url("https://user:secret@hooks.example/path", false).is_none());
        assert!(notification_url("https://@hooks.example/path", false).is_none());
        assert!(notification_url("https://hooks.example/path#secret", false).is_none());
        assert!(notification_url("ftp://hooks.example/path", false).is_none());
    }

    #[test]
    fn legacy_settings_set_preserves_persisted_notification_settings() {
        let mut persisted = AppSettings::default();
        persisted.outbound_notifications.gateway_url = "https://gateway.example".to_string();
        persisted.outbound_notifications.webhook_url =
            "https://ntfy.example/private-topic".to_string();
        persisted.outbound_notifications.turn_failed = false;

        let old_payload = serde_json::json!({
            "settings": { "defaultAgentId": "opencode", "worktreesDir": null, "acpAgents": [] }
        });
        assert!(!has_notification_settings_param(&old_payload));
        let mut requested = SystemSettingsSetParams {
            settings: AppSettings::default(),
        };
        preserve_omitted_notification_settings(
            has_notification_settings_param(&old_payload),
            &mut requested,
            &persisted,
        );
        assert_eq!(
            requested.settings.outbound_notifications,
            persisted.outbound_notifications
        );

        let new_payload = serde_json::json!({
            "settings": { "outboundNotifications": {} }
        });
        assert!(has_notification_settings_param(&new_payload));
    }

    #[test]
    fn settings_read_hides_notification_destinations_without_settings_write() {
        let mut settings = AppSettings::default();
        settings.outbound_notifications.gateway_url = "https://gateway.example".to_string();
        settings.outbound_notifications.webhook_url =
            "https://ntfy.example/private-topic".to_string();
        let read_only = AuthContext::client(
            "client".to_string(),
            SessionMethod::Bearer,
            vec![AuthScope::OrchestrationRead],
            None,
        );
        redact_notification_destinations(&read_only, &mut settings);
        assert!(settings.outbound_notifications.gateway_url.is_empty());
        assert!(settings.outbound_notifications.webhook_url.is_empty());

        settings.outbound_notifications.webhook_url =
            "https://ntfy.example/private-topic".to_string();
        let writer = AuthContext::client(
            "client".to_string(),
            SessionMethod::Bearer,
            vec![AuthScope::SettingsWrite],
            None,
        );
        redact_notification_destinations(&writer, &mut settings);
        assert_eq!(
            settings.outbound_notifications.webhook_url,
            "https://ntfy.example/private-topic"
        );
    }
}
