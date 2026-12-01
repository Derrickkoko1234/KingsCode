//! WebSocket envelope frames and bootstrap payload exchanged between the
//! desktop WebView and the local Rust daemon.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::events::{DurableEvent, EphemeralDelta};

/// Bootstrap connection details returned by the desktop IPC command `get_daemon_bootstrap`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DaemonBootstrap {
    pub ws_url: String,
    pub http_url: String,
    pub token: String,
}

/// Structured RPC error payload returned on failed requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RpcError {
    pub code: String,
    pub message: String,
}

/// Frames sent from the TypeScript client to the Rust daemon over `/ws`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientFrame {
    Auth {
        token: String,
    },
    Req {
        id: String,
        method: String,
        params: serde_json::Value,
    },
}

/// Frames sent from the Rust daemon to the TypeScript client over `/ws`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    AuthOk {
        protocol_version: u32,
    },
    AuthErr {
        message: String,
    },
    Res {
        id: String,
        ok: bool,
        result: Option<serde_json::Value>,
        error: Option<RpcError>,
    },
    Event {
        topic: String,
        #[ts(type = "number")]
        seq: i64,
        /// Boxed so the frame enum stays small; the wire format is unchanged.
        event: Box<DurableEvent>,
    },
    Delta {
        topic: String,
        delta: EphemeralDelta,
    },
    TopicEvent {
        topic: String,
        payload: serde_json::Value,
    },
    ResyncRequired {
        thread_id: String,
        reason: String,
    },
    /// The `threads` stream dropped events; the client must call `threads.subscribe` again for
    /// a fresh snapshot.
    ThreadsResyncRequired {
        reason: String,
    },
}
