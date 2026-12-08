//! Async multiplexed Chrome DevTools Protocol (CDP) WebSocket client.
//!
//! One `CdpClient` connects to Chromium's browser-level WebSocket endpoint and multiplexes
//! commands across the browser target and any number of flattened page sessions (`sessionId`).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, warn};

const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
const EVENT_CHANNEL_CAPACITY: usize = 512;

/// One CDP event broadcast from Chromium.
#[derive(Debug, Clone)]
pub struct CdpEvent {
    pub session_id: Option<String>,
    pub method: String,
    pub params: Value,
}

/// Errors produced by CDP transport or protocol calls.
#[derive(Debug, Clone, thiserror::Error)]
pub enum CdpError {
    #[error("CDP connection failed: {0}")]
    Connect(String),
    #[error("CDP connection closed")]
    Closed,
    #[error("CDP command `{method}` timed out after {timeout_ms}ms")]
    Timeout { method: String, timeout_ms: u64 },
    #[error("CDP protocol error for `{method}` (code {code}): {message}")]
    Protocol {
        method: String,
        code: i64,
        message: String,
    },
}

type PendingMap = Mutex<HashMap<u64, oneshot::Sender<Result<Value, CdpError>>>>;

/// Shared handle to a connected Chromium browser CDP endpoint.
pub struct CdpClient {
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    outgoing_tx: mpsc::UnboundedSender<String>,
    pending: Arc<PendingMap>,
    events_tx: broadcast::Sender<CdpEvent>,
    reader_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    writer_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for CdpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CdpClient")
            .field("alive", &self.alive.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl CdpClient {
    /// Connects to a Chromium DevTools WebSocket URL (`ws://127.0.0.1:<port>/devtools/browser/...`).
    pub async fn connect(ws_url: &str) -> Result<Arc<Self>, CdpError> {
        let (ws_stream, _) = match tokio_tungstenite::connect_async(ws_url).await {
            Ok(pair) => pair,
            Err(err) => {
                return Err(CdpError::Connect(format!("{ws_url}: {err}")));
            }
        };

        let (mut ws_sink, mut ws_source) = ws_stream.split();
        let (outgoing_tx, mut outgoing_rx) = mpsc::unbounded_channel::<String>();
        let (events_tx, _) = broadcast::channel::<CdpEvent>(EVENT_CHANNEL_CAPACITY);
        let pending: Arc<PendingMap> = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));

        let writer_alive = Arc::clone(&alive);
        let writer_pending = Arc::clone(&pending);
        let writer_task = tokio::spawn(async move {
            while let Some(text) = outgoing_rx.recv().await {
                if let Err(err) = ws_sink.send(Message::Text(text.into())).await {
                    debug!(error = %err, "CDP writer stopped");
                    break;
                }
            }
            writer_alive.store(false, Ordering::SeqCst);
            fail_all_pending(&writer_pending);
        });

        let reader_alive = Arc::clone(&alive);
        let reader_pending = Arc::clone(&pending);
        let reader_events = events_tx.clone();
        let reader_task = tokio::spawn(async move {
            while let Some(frame) = ws_source.next().await {
                match frame {
                    Ok(Message::Text(text)) => {
                        handle_incoming_json(text.as_str(), &reader_pending, &reader_events);
                    }
                    Ok(Message::Close(_)) => {
                        debug!("CDP socket closed by Chromium");
                        break;
                    }
                    Ok(
                        Message::Ping(_)
                        | Message::Pong(_)
                        | Message::Binary(_)
                        | Message::Frame(_),
                    ) => {}
                    Err(err) => {
                        warn!(error = %err, "CDP reader error");
                        break;
                    }
                }
            }
            reader_alive.store(false, Ordering::SeqCst);
            fail_all_pending(&reader_pending);
        });

        Ok(Arc::new(Self {
            next_id: AtomicU64::new(1),
            alive,
            outgoing_tx,
            pending,
            events_tx,
            reader_task: Mutex::new(Some(reader_task)),
            writer_task: Mutex::new(Some(writer_task)),
        }))
    }

    /// Returns true while the WebSocket transport is still connected.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Subscribes to all CDP events emitted by Chromium across every attached session.
    pub fn subscribe_events(&self) -> broadcast::Receiver<CdpEvent> {
        self.events_tx.subscribe()
    }

    /// Sends a browser-level or target-session CDP command with the default timeout.
    pub async fn send(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        self.send_with_timeout(session_id, method, params, DEFAULT_COMMAND_TIMEOUT)
            .await
    }

    /// Sends a CDP command with an explicit timeout.
    pub async fn send_with_timeout(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        if !self.is_alive() {
            return Err(CdpError::Closed);
        }

        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.pending.lock();
            guard.insert(id, tx);
        }

        let payload = match session_id {
            Some(sid) => json!({
                "id": id,
                "method": method,
                "params": params,
                "sessionId": sid,
            }),
            None => json!({
                "id": id,
                "method": method,
                "params": params,
            }),
        };

        if self.outgoing_tx.send(payload.to_string()).is_err() {
            self.pending.lock().remove(&id);
            return Err(CdpError::Closed);
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result.map_err(|err| match err {
                CdpError::Protocol { code, message, .. } => CdpError::Protocol {
                    method: method.to_string(),
                    code,
                    message,
                },
                other => other,
            }),
            Ok(Err(_)) => Err(CdpError::Closed),
            Err(_) => {
                self.pending.lock().remove(&id);
                let timeout_ms = match u64::try_from(timeout.as_millis()) {
                    Ok(ms) => ms,
                    Err(_) => u64::MAX,
                };
                Err(CdpError::Timeout {
                    method: method.to_string(),
                    timeout_ms,
                })
            }
        }
    }

    /// Closes the transport tasks and fails any pending calls.
    pub fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        if let Some(handle) = self.reader_task.lock().take() {
            handle.abort();
        }
        if let Some(handle) = self.writer_task.lock().take() {
            handle.abort();
        }
        fail_all_pending(&self.pending);
    }
}

impl Drop for CdpClient {
    fn drop(&mut self) {
        self.close();
    }
}

fn fail_all_pending(pending: &PendingMap) {
    let drained: Vec<_> = {
        let mut guard = pending.lock();
        guard.drain().collect()
    };
    for (_, tx) in drained {
        let _ = tx.send(Err(CdpError::Closed));
    }
}

fn handle_incoming_json(raw: &str, pending: &PendingMap, events_tx: &broadcast::Sender<CdpEvent>) {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(val) => val,
        Err(err) => {
            debug!(error = %err, "ignoring malformed CDP JSON message");
            return;
        }
    };

    if let Some(id) = parsed.get("id").and_then(Value::as_u64) {
        let waiter = pending.lock().remove(&id);
        let Some(tx) = waiter else {
            return;
        };
        if let Some(err_obj) = parsed.get("error") {
            let code = match err_obj.get("code").and_then(Value::as_i64) {
                Some(c) => c,
                None => -1,
            };
            let message = match err_obj.get("message").and_then(Value::as_str) {
                Some(m) => m.to_string(),
                None => "unknown CDP error".to_string(),
            };
            let _ = tx.send(Err(CdpError::Protocol {
                method: String::new(),
                code,
                message,
            }));
        } else {
            let result = match parsed.get("result") {
                Some(res) => res.clone(),
                None => json!({}),
            };
            let _ = tx.send(Ok(result));
        }
        return;
    }

    if let Some(method) = parsed.get("method").and_then(Value::as_str) {
        let session_id = parsed
            .get("sessionId")
            .and_then(Value::as_str)
            .map(String::from);
        let params = match parsed.get("params") {
            Some(p) => p.clone(),
            None => json!({}),
        };
        let _ = events_tx.send(CdpEvent {
            session_id,
            method: method.to_string(),
            params,
        });
    }
}
