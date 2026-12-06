//! KingsCode's own MCP server, offered to every agent session so agents can use app tools
//! (ask the user for a secret, message the user, work with other threads).
//!
//! It is MCP Streamable HTTP on the daemon's existing loopback listener at `POST /mcp`, answering
//! with plain `application/json` (no SSE). A dedicated listener would add a second port to
//! protect for no gain: the daemon already enforces the exact loopback `Host` there, and MCP
//! requests are told apart from the UI by carrying no `Origin` header. Browsers always send
//! `Origin` on cross-origin POSTs, so any request with one is refused.
//!
//! Auth is a per-agent-session bearer token ([`sessions`]), never the UI's launch token. Agents
//! get it from a `0600` file (Claude, and ACP agents through the stdio bridge) or the
//! `session/new` body (ACP agents with HTTP MCP), and it dies with the agent process.

mod protocol;
pub mod sessions;
pub mod tools;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, post};
use kingscode_agents::acp::SecretReplyError;
use kingscode_agents::mcp_stdio_bridge::StdioBridgeCommand;
use kingscode_agents::{McpGrant, McpGrantFuture, McpSessionProvider};
use kingscode_core::CoreStore;
use kingscode_protocol::{EphemeralDelta, RpcError, ThreadStatus};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, warn};

use self::sessions::{McpSessionInfo, McpSessions};
use self::tools::{AnswerError, BackgroundTaskRegistry, SecretAnswer, SecretRequests, ToolContext};
use crate::DaemonState;

/// Largest request body: a message, a prompt, or one batch of them.
const MAX_REQUEST_BYTES: usize = 256 * 1024;

/// Everything the MCP server keeps in memory.
pub struct McpHub {
    pub sessions: Arc<McpSessions>,
    pub secrets: SecretRequests,
    /// Background tasks agents reported through `report_background_task`, per thread. Cleared
    /// with the reporting session, never on turn end.
    pub background_tasks: Arc<BackgroundTaskRegistry>,
    provider: Arc<McpProvider>,
}

impl McpHub {
    /// Builds the hub for a daemon listening on `port`. Leftover config files and secret files
    /// from a previous run are deleted: their tokens died with that run anyway. `stdio_bridge`
    /// is how ACP agents without HTTP MCP reach the server.
    pub fn new(
        port: u16,
        data_dir: &std::path::Path,
        store: CoreStore,
        stdio_bridge: Option<StdioBridgeCommand>,
    ) -> Self {
        let config_dir = data_dir.join("mcp");
        if let Err(err) = std::fs::remove_dir_all(&config_dir)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            warn!(error = %err, "failed to clear leftover MCP config files");
        }
        let sessions = Arc::new(McpSessions::default());
        let background_tasks = Arc::new(BackgroundTaskRegistry::default());
        let provider = Arc::new(McpProvider {
            sessions: Arc::clone(&sessions),
            background_tasks: Arc::clone(&background_tasks),
            store,
            url: format!("http://127.0.0.1:{port}/mcp"),
            config_dir,
            stdio_bridge,
        });
        Self {
            sessions,
            secrets: SecretRequests::new(data_dir.join("mcp-secrets")),
            background_tasks,
            provider,
        }
    }

    /// What the agent manager asks for a token when it starts an agent process.
    pub fn provider(&self) -> Arc<dyn McpSessionProvider> {
        Arc::clone(&self.provider) as Arc<dyn McpSessionProvider>
    }
}

/// Issues tokens for agent sessions, tied to their thread's project and agent.
struct McpProvider {
    sessions: Arc<McpSessions>,
    background_tasks: Arc<BackgroundTaskRegistry>,
    store: CoreStore,
    url: String,
    config_dir: PathBuf,
    stdio_bridge: Option<StdioBridgeCommand>,
}

impl McpSessionProvider for McpProvider {
    fn grant(&self, thread_id: String, provider_agent_id: String) -> McpGrantFuture {
        let sessions = Arc::clone(&self.sessions);
        let store = self.store.clone();
        let url = self.url.clone();
        Box::pin(async move {
            let thread = match store.get_thread(&thread_id).await {
                Ok(thread) => thread,
                Err(err) => {
                    warn!(error = %err, "no MCP access for an unknown thread");
                    return None;
                }
            };
            let info = McpSessionInfo {
                thread_id,
                project_id: thread.project_id,
                agent_id: provider_agent_id,
            };
            match sessions.issue(info) {
                Ok(token) => Some(McpGrant { url, token }),
                Err(err) => {
                    warn!(error = %err, "failed to issue an MCP token");
                    None
                }
            }
        })
    }

    fn revoke(&self, token: &str) {
        let Some(info) = self.sessions.revoke(token) else {
            return;
        };
        // The session's agent process ended, so the work it reported ended with it. Clearing
        // lets the thread's bar go idle; a session that reported nothing changes nothing.
        if self.background_tasks.clear_thread(&info.thread_id) {
            self.store.publish_ephemeral_delta(
                &info.thread_id,
                EphemeralDelta::BackgroundTasksChanged {
                    thread_id: info.thread_id.clone(),
                    tasks: Vec::new(),
                },
            );
        }
    }

    fn config_dir(&self) -> PathBuf {
        self.config_dir.clone()
    }

    fn stdio_bridge(&self) -> Option<StdioBridgeCommand> {
        self.stdio_bridge.clone()
    }
}

/// The `/mcp` route: `POST` only (there is no server-initiated stream to open with `GET`).
pub fn route() -> MethodRouter<Arc<DaemonState>> {
    post(mcp_post)
        .get(method_not_allowed)
        .delete(method_not_allowed)
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
}

async fn method_not_allowed() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response()
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    (status, axum::Json(body)).into_response()
}

async fn mcp_post(
    State(state): State<Arc<DaemonState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // Defense in depth; the origin guard already refuses these before they get here.
    if headers.contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "Browser origins may not use MCP").into_response();
    }
    if state
        .shutting_down
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return (StatusCode::SERVICE_UNAVAILABLE, "Daemon is shutting down").into_response();
    }
    let session = match headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| state.mcp.sessions.lookup_bearer(value))
    {
        Some(session) => session,
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer")],
                "Unauthorized",
            )
                .into_response();
        }
    };
    let message: Value = match serde_json::from_slice(&body) {
        Ok(message) => message,
        Err(_) => return json_response(StatusCode::BAD_REQUEST, &protocol::parse_error()),
    };
    let ctx = ToolContext {
        state: Arc::clone(&state),
        session: session.info,
        ended: session.ended,
    };
    match message {
        // Older clients may batch; answer each request in order.
        Value::Array(messages) if !messages.is_empty() => {
            let mut replies = Vec::new();
            for message in messages {
                if let Some(reply) = protocol::handle_message(&ctx, message).await {
                    replies.push(reply);
                }
            }
            if replies.is_empty() {
                StatusCode::ACCEPTED.into_response()
            } else {
                json_response(StatusCode::OK, &Value::Array(replies))
            }
        }
        message => match protocol::handle_message(&ctx, message).await {
            Some(reply) => json_response(StatusCode::OK, &reply),
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SecretAction {
    Save,
    Decline,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SecretRespondParams {
    thread_id: String,
    request_id: String,
    action: SecretAction,
    /// One value per card input (the field name, or `""` for a single secret).
    #[serde(default)]
    values: Option<HashMap<String, String>>,
}

fn rpc_error(code: &str, message: &str) -> RpcError {
    RpcError {
        code: code.to_string(),
        message: message.to_string(),
    }
}

/// `secret_request.respond`: the user's answer to a secret card. The values go straight to the
/// waiting tool call's memory and are never logged or stored in the event log.
pub async fn respond_secret_rpc(
    state: &Arc<DaemonState>,
    params: Value,
) -> Result<Value, RpcError> {
    let parsed: SecretRespondParams = match serde_json::from_value(params) {
        Ok(parsed) => parsed,
        // The message names the offending field type, never a value.
        Err(_) => {
            return Err(rpc_error(
                "invalid_params",
                "Invalid secret_request.respond parameters",
            ));
        }
    };
    let values = match parsed.action {
        SecretAction::Save => match parsed.values {
            Some(values) => Some(values),
            None => return Err(rpc_error("invalid_params", "Saving needs `values`")),
        },
        SecretAction::Decline => None,
    };
    // A card from KingsCode's own `request_secret` tool, else one an agent session asked for
    // itself (Codex's secret questions), whose values go straight to that session.
    if !state
        .mcp
        .secrets
        .is_pending(&parsed.thread_id, &parsed.request_id)
    {
        return match state
            .agent_manager
            .respond_secret(&parsed.thread_id, &parsed.request_id, values)
            .await
        {
            Ok(()) => Ok(json!({ "accepted": true })),
            Err(SecretReplyError::NotFound) => Err(rpc_error(
                "not_found",
                "This secret request no longer exists or was already answered.",
            )),
            Err(SecretReplyError::AgentStopped) => Err(rpc_error(
                "agent_stopped",
                "The agent that asked has stopped, so this secret can't be used.",
            )),
            Err(SecretReplyError::Invalid(message)) => Err(rpc_error("invalid_params", &message)),
        };
    }
    let answer = match values {
        Some(values) => SecretAnswer::Save(values),
        None => SecretAnswer::Decline,
    };
    match state
        .mcp
        .secrets
        .answer(&parsed.thread_id, &parsed.request_id, answer)
    {
        Ok(()) => Ok(json!({ "accepted": true })),
        Err(AnswerError::NotFound) => Err(rpc_error(
            "not_found",
            "This secret request no longer exists or was already answered.",
        )),
        Err(AnswerError::AgentStopped) => Err(rpc_error(
            "agent_stopped",
            "The agent that asked has stopped, so this secret can't be used.",
        )),
        Err(AnswerError::Invalid(message)) => Err(rpc_error("invalid_params", &message)),
    }
}

/// Ends a thread's open secret cards when the thread stops running (turn finished, interrupted or
/// failed), and deletes its secret files when the thread is deleted. Runs until the daemon's event
/// bus closes.
pub fn spawn_turn_end_watcher(state: Arc<DaemonState>) {
    let mut receiver = state.store.subscribe_global_threads();
    tokio::spawn(async move {
        loop {
            match receiver.recv().await {
                Ok(item) => {
                    if let kingscode_protocol::DurableEvent::ThreadDeleted { thread_id } =
                        &item.event
                    {
                        state.mcp.secrets.delete_thread_files(thread_id);
                        // The thread is gone, so its reported work is too. Turn ends never
                        // reach here: background work outlives the turn that started it.
                        state.mcp.background_tasks.clear_thread(thread_id);
                    }
                    if let kingscode_protocol::DurableEvent::ThreadStatusChanged {
                        thread_id,
                        status,
                        ..
                    } = item.event
                        && !matches!(
                            status,
                            ThreadStatus::Running
                                | ThreadStatus::WaitingApproval
                                | ThreadStatus::SetupRunning
                        )
                    {
                        state.mcp.secrets.end_thread(&thread_id);
                    }
                }
                Err(RecvError::Lagged(skipped)) => {
                    debug!(skipped, "MCP turn-end watcher lagged");
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
}
