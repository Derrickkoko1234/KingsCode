//! RPC dispatchers and WebSocket stream forwarders for PTY terminal sessions.

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine;
use kingscode_protocol::{
    PtyAttachParams, PtyAttachResult, PtyClearParams, PtyCloseParams, PtyCreditParams,
    PtyDetachParams, PtyLifecycleEvent, PtyListResult, PtyMetadataEvent, PtyObserveParams,
    PtyOpenParams, PtyResizeParams, PtySessionSnapshot, PtySummary, PtyWriteParams, RpcError,
    ServerFrame,
};
use kingscode_pty::{
    PtyAttachHandle, PtyError, PtyLifecycleUpdate, PtyMetadataUpdate, PtySessionConfig,
    PtySnapshot, PtySummary as CorePtySummary,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::warn;

use crate::DaemonState;
use crate::ws::{ConnectionSubscriptions, PtySubHandles, WsOutbound, encode_pty_binary_frame};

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

pub(crate) fn map_pty_error(err: PtyError) -> RpcError {
    let code = match err {
        PtyError::NotFound(_) => "not_found",
        PtyError::InvalidInput(_) => "invalid_params",
        PtyError::CwdNotFound(_) => "cwd_not_found",
        PtyError::CwdNotDirectory(_) => "cwd_not_directory",
        PtyError::SpawnFailed(_) => "spawn_failed",
        PtyError::Io(_) => "io_error",
        PtyError::ShuttingDown => "shutting_down",
    };
    RpcError {
        code: code.to_string(),
        message: err.to_string(),
    }
}

fn snapshot_to_protocol(s: PtySnapshot) -> PtySessionSnapshot {
    PtySessionSnapshot {
        pty_id: s.pty_id,
        thread_id: s.thread_id,
        terminal_id: s.terminal_id,
        cwd: s.cwd,
        worktree_path: s.worktree_path,
        status: s.status,
        pid: s.pid,
        history_base64: base64::engine::general_purpose::STANDARD.encode(&s.history),
        exit_code: s.exit_code,
        exit_signal: s.exit_signal,
        label: s.label,
        updated_at_ms: s.updated_at_ms,
        sequence: s.sequence,
        cols: s.cols,
        rows: s.rows,
        has_running_subprocess: s.has_running_subprocess,
        error: s.error,
    }
}

fn summary_to_protocol(s: CorePtySummary) -> PtySummary {
    PtySummary {
        pty_id: s.pty_id,
        thread_id: s.thread_id,
        terminal_id: s.terminal_id,
        cwd: s.cwd,
        worktree_path: s.worktree_path,
        status: s.status,
        pid: s.pid,
        exit_code: s.exit_code,
        exit_signal: s.exit_signal,
        has_running_subprocess: s.has_running_subprocess,
        label: s.label,
        updated_at_ms: s.updated_at_ms,
    }
}

fn lifecycle_to_protocol(ev: PtyLifecycleUpdate) -> PtyLifecycleEvent {
    match ev {
        PtyLifecycleUpdate::Restarted { snapshot } => {
            let proto = snapshot_to_protocol(snapshot);
            PtyLifecycleEvent {
                kind: "restarted".to_string(),
                pty_id: proto.pty_id.clone(),
                thread_id: proto.thread_id.clone(),
                terminal_id: proto.terminal_id.clone(),
                sequence: proto.sequence,
                snapshot: Some(proto),
                exit_code: None,
                exit_signal: None,
                message: None,
                has_running_subprocess: None,
                label: None,
                cols: None,
                rows: None,
            }
        }
        PtyLifecycleUpdate::Cleared {
            pty_id,
            thread_id,
            terminal_id,
            sequence,
        } => PtyLifecycleEvent {
            kind: "cleared".to_string(),
            pty_id,
            thread_id,
            terminal_id,
            sequence,
            snapshot: None,
            exit_code: None,
            exit_signal: None,
            message: None,
            has_running_subprocess: None,
            label: None,
            cols: None,
            rows: None,
        },
        PtyLifecycleUpdate::Exited {
            pty_id,
            thread_id,
            terminal_id,
            sequence,
            exit_code,
            exit_signal,
        } => PtyLifecycleEvent {
            kind: "exited".to_string(),
            pty_id,
            thread_id,
            terminal_id,
            sequence,
            snapshot: None,
            exit_code,
            exit_signal,
            message: None,
            has_running_subprocess: None,
            label: None,
            cols: None,
            rows: None,
        },
        PtyLifecycleUpdate::Closed {
            pty_id,
            thread_id,
            terminal_id,
            sequence,
        } => PtyLifecycleEvent {
            kind: "closed".to_string(),
            pty_id,
            thread_id,
            terminal_id,
            sequence,
            snapshot: None,
            exit_code: None,
            exit_signal: None,
            message: None,
            has_running_subprocess: None,
            label: None,
            cols: None,
            rows: None,
        },
        PtyLifecycleUpdate::Activity {
            pty_id,
            thread_id,
            terminal_id,
            sequence,
            has_running_subprocess,
            label,
            cols,
            rows,
        } => PtyLifecycleEvent {
            kind: "activity".to_string(),
            pty_id,
            thread_id,
            terminal_id,
            sequence,
            snapshot: None,
            exit_code: None,
            exit_signal: None,
            message: None,
            has_running_subprocess: Some(has_running_subprocess),
            label: Some(label),
            cols: Some(cols),
            rows: Some(rows),
        },
        PtyLifecycleUpdate::Error {
            pty_id,
            thread_id,
            terminal_id,
            sequence,
            message,
        } => PtyLifecycleEvent {
            kind: "error".to_string(),
            pty_id,
            thread_id,
            terminal_id,
            sequence,
            snapshot: None,
            exit_code: None,
            exit_signal: None,
            message: Some(message),
            has_running_subprocess: None,
            label: None,
            cols: None,
            rows: None,
        },
    }
}

fn spawn_attach_forwarders(
    state: &DaemonState,
    handle: PtyAttachHandle,
    subs: &ConnectionSubscriptions,
) -> PtyAttachResult {
    let pty_id = handle.pty_id;
    let sub_id = handle.subscriber_id;
    let is_attached = handle.is_attached;
    let mut output_rx = handle.output_rx;
    let mut event_rx = handle.event_rx;
    let snapshot = snapshot_to_protocol(handle.snapshot);

    // Output and lifecycle events share the connection's PTY queue so a `cleared`, `restarted`
    // or `exited` event never overtakes output produced before it, while thread events and RPC
    // replies on the main queue still go first.
    let Some(pty_tx) = subs.upgrade_pty_sender() else {
        state.pty_manager.detach(&pty_id, sub_id, is_attached);
        return PtyAttachResult {
            snapshot,
            subscriber_id: sub_id,
        };
    };

    let out_tx_ev = pty_tx.clone();
    let bin_pty_id = pty_id.clone();
    let out_handle: JoinHandle<()> = tokio::spawn(async move {
        while let Some(chunk) = output_rx.recv().await {
            if let Some(frame) = encode_pty_binary_frame(&bin_pty_id, &chunk)
                && pty_tx.send(WsOutbound::Binary(frame)).await.is_err()
            {
                break;
            }
        }
    });

    let ev_topic = format!("pty_event:{pty_id}");
    let ev_handle: JoinHandle<()> = tokio::spawn(async move {
        loop {
            match event_rx.recv().await {
                Ok(ev) => {
                    let dto = lifecycle_to_protocol(ev);
                    if let Ok(payload) = serde_json::to_value(dto)
                        && out_tx_ev
                            .send(WsOutbound::text(ServerFrame::TopicEvent {
                                topic: ev_topic.clone(),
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

    subs.insert_pty_sub(
        state,
        pty_id,
        sub_id,
        PtySubHandles {
            is_attached,
            output_task: out_handle,
            event_task: ev_handle,
        },
    );

    PtyAttachResult {
        snapshot,
        subscriber_id: sub_id,
    }
}

/// Resolves the project's configured environment variables for `thread_id` and overlays any
/// explicit caller-provided variables on top so per-command overrides win.
async fn merged_pty_env(
    state: &DaemonState,
    thread_id: &str,
    explicit: Option<BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    let mut env_map = match state.store.get_thread(thread_id).await {
        Ok(thread) => match state.store.get_project(&thread.project_id).await {
            Ok(project) => project.env_vars,
            Err(_) => BTreeMap::new(),
        },
        Err(_) => BTreeMap::new(),
    };
    if let Some(overrides) = explicit {
        for (key, value) in overrides {
            env_map.insert(key, value);
        }
    }
    env_map
}

/// Dispatches `pty.*` WebSocket RPCs.
pub(crate) async fn dispatch_pty_rpc(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    subs: &ConnectionSubscriptions,
    req_seq: u64,
) -> Result<Value, RpcError> {
    match method {
        "pty.open" => {
            let parsed: PtyOpenParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = merged_pty_env(state, &parsed.thread_id, parsed.env).await;
            let snap = match state
                .pty_manager
                .open_or_get(PtySessionConfig {
                    thread_id: parsed.thread_id,
                    terminal_id: parsed.terminal_id,
                    cwd: parsed.cwd,
                    worktree_path: parsed.worktree_path,
                    cols: match parsed.cols {
                        Some(c) => c,
                        None => 80,
                    },
                    rows: match parsed.rows {
                        Some(r) => r,
                        None => 24,
                    },
                    env: env_map,
                    label: None,
                })
                .await
            {
                Ok(s) => s,
                Err(err) => return Err(map_pty_error(err)),
            };
            let _ = state
                .telemetry
                .track(crate::telemetry::TelemetryEvent::FeatureUsed {
                    feature: "terminal_opened",
                });
            serialize_result(snapshot_to_protocol(snap))
        }
        "pty.attach" => {
            let parsed: PtyAttachParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = merged_pty_env(state, &parsed.thread_id, parsed.env).await;
            let max_history = parsed
                .max_history_bytes
                .and_then(|v| usize::try_from(v).ok());
            let handle = match state
                .pty_manager
                .attach(
                    PtySessionConfig {
                        thread_id: parsed.thread_id,
                        terminal_id: parsed.terminal_id,
                        cwd: match parsed.cwd {
                            Some(c) => c,
                            None => String::new(),
                        },
                        worktree_path: parsed.worktree_path,
                        cols: match parsed.cols {
                            Some(c) => c,
                            None => 80,
                        },
                        rows: match parsed.rows {
                            Some(r) => r,
                            None => 24,
                        },
                        env: env_map,
                        label: None,
                    },
                    parsed.restart_if_not_running == Some(true),
                    max_history,
                )
                .await
            {
                Ok(h) => h,
                Err(err) => return Err(map_pty_error(err)),
            };
            let result = spawn_attach_forwarders(state, handle, subs);
            serialize_result(result)
        }
        "pty.observe" => {
            let parsed: PtyObserveParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let max_history = parsed
                .max_history_bytes
                .and_then(|v| usize::try_from(v).ok());
            let handle =
                match state
                    .pty_manager
                    .observe(&parsed.thread_id, &parsed.terminal_id, max_history)
                {
                    Ok(h) => h,
                    Err(err) => return Err(map_pty_error(err)),
                };
            let result = spawn_attach_forwarders(state, handle, subs);
            serialize_result(result)
        }
        "pty.detach" => {
            let parsed: PtyDetachParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            if let Some(sub) = subs.remove_pty_sub(&parsed.pty_id, parsed.subscriber_id) {
                sub.output_task.abort();
                sub.event_task.abort();
                state
                    .pty_manager
                    .detach(&parsed.pty_id, parsed.subscriber_id, sub.is_attached);
            } else {
                state
                    .pty_manager
                    .detach(&parsed.pty_id, parsed.subscriber_id, parsed.is_attached);
            }
            Ok(json!({ "detached": true }))
        }
        "pty.write" => {
            let parsed: PtyWriteParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let bytes = match base64::engine::general_purpose::STANDARD.decode(&parsed.data_base64)
            {
                Ok(b) => b,
                Err(err) => {
                    return Err(RpcError {
                        code: "invalid_params".to_string(),
                        message: format!("Invalid base64 data: {err}"),
                    });
                }
            };
            if let Err(err) = state.pty_manager.write_bytes(&parsed.pty_id, bytes) {
                return Err(map_pty_error(err));
            }
            Ok(json!({ "written": true }))
        }
        "pty.resize" => {
            let parsed: PtyResizeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            if let Err(err) = state
                .pty_manager
                .resize(&parsed.pty_id, parsed.cols, parsed.rows)
            {
                return Err(map_pty_error(err));
            }
            Ok(json!({ "resized": true }))
        }
        "pty.clear" => {
            let parsed: PtyClearParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            if let Err(err) = state.pty_manager.clear(&parsed.pty_id) {
                return Err(map_pty_error(err));
            }
            Ok(json!({ "cleared": true }))
        }
        "pty.close" => {
            let parsed: PtyCloseParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            if let Err(err) = state
                .pty_manager
                .close_for_thread(&parsed.thread_id, parsed.terminal_id.as_deref())
                .await
            {
                return Err(map_pty_error(err));
            }
            Ok(json!({ "closed": true }))
        }
        "pty.credit" => {
            let parsed: PtyCreditParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let bytes = match usize::try_from(parsed.bytes) {
                Ok(n) => n,
                Err(_) => usize::MAX,
            };
            if let Err(err) = state.pty_manager.credit(&parsed.pty_id, bytes) {
                return Err(map_pty_error(err));
            }
            Ok(json!({ "credited": true }))
        }
        "pty.list" => {
            let list: Vec<PtySummary> = state
                .pty_manager
                .list_summaries()
                .into_iter()
                .map(summary_to_protocol)
                .collect();
            serialize_result(PtyListResult { terminals: list })
        }
        "pty.subscribe_metadata" => {
            let rx_opt = reply_tx
                .upgrade()
                .map(|tx| (tx, state.pty_manager.subscribe_metadata()));
            if let Some((tx_clone, mut rx)) = rx_opt {
                let handle = tokio::spawn(async move {
                    loop {
                        match rx.recv().await {
                            Ok(update) => {
                                let ev = match update {
                                    PtyMetadataUpdate::Upsert(sum) => PtyMetadataEvent {
                                        kind: "upsert".to_string(),
                                        terminals: None,
                                        terminal: Some(summary_to_protocol(sum)),
                                        thread_id: None,
                                        terminal_id: None,
                                    },
                                    PtyMetadataUpdate::Remove {
                                        thread_id,
                                        terminal_id,
                                    } => PtyMetadataEvent {
                                        kind: "remove".to_string(),
                                        terminals: None,
                                        terminal: None,
                                        thread_id: Some(thread_id),
                                        terminal_id: Some(terminal_id),
                                    },
                                };
                                if let Ok(payload) = serde_json::to_value(ev)
                                    && tx_clone
                                        .send(WsOutbound::text(ServerFrame::TopicEvent {
                                            topic: "pty_metadata".to_string(),
                                            payload,
                                        }))
                                        .await
                                        .is_err()
                                {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                warn!(skipped, "pty metadata subscriber lagged");
                                continue;
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                subs.set_pty_metadata_task(handle, req_seq);
            }
            let list: Vec<PtySummary> = state
                .pty_manager
                .list_summaries()
                .into_iter()
                .map(summary_to_protocol)
                .collect();
            serialize_result(PtyListResult { terminals: list })
        }
        "pty.unsubscribe_metadata" => {
            subs.remove_pty_metadata_task(req_seq);
            Ok(json!({ "unsubscribed": true }))
        }
        other => Err(RpcError {
            code: "method_not_found".to_string(),
            message: format!("Unknown RPC method '{other}'"),
        }),
    }
}
