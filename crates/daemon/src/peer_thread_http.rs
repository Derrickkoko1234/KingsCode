//! Scoped thread snapshots, history, item hydration, and delegated pairing for inbound peers.

use std::convert::Infallible;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::to_bytes;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use kingscode_core::{CoreError, ThreadBroadcastItem, ThreadSubscription};
use kingscode_protocol::{
    Thread, ThreadEventRecord, ThreadSubscribeResult, ThreadToolOutputResult, Turn,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::DaemonState;
use crate::auth::{AuthContext, SessionMethod};
use crate::auth_http::{CreatePairingTokenError, CreatePairingTokenInput, create_pairing_token};
use crate::auth_scope::AuthScope;
use crate::peer_access::{
    PeerAccess, PeerAuthError, PeerConnection, PeerPrincipal, PeerWorkspace, authenticate_peer,
    recheck_peer_thread, register_peer_connection, require_peer_thread,
};

const HISTORY_TURNS: u32 = 20;
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Clone, Copy)]
enum PeerHttpError {
    Auth(PeerAuthError),
    BadInput,
}

impl From<PeerAuthError> for PeerHttpError {
    fn from(error: PeerAuthError) -> Self {
        Self::Auth(error)
    }
}

impl From<CoreError> for PeerHttpError {
    fn from(error: CoreError) -> Self {
        match error {
            CoreError::NotFound(_) => PeerAuthError::ThreadNotFound.into(),
            _ => PeerAuthError::Internal.into(),
        }
    }
}

impl PeerHttpError {
    fn payload(self) -> (StatusCode, Value) {
        let (status, reason, message) = match self {
            Self::BadInput => (StatusCode::BAD_REQUEST, "rejected", "Invalid peer request."),
            Self::Auth(PeerAuthError::Unauthorized) => (
                StatusCode::UNAUTHORIZED,
                "rejected",
                "The peer session is invalid, revoked, or expired.",
            ),
            Self::Auth(PeerAuthError::Forbidden) => (
                StatusCode::FORBIDDEN,
                "rejected",
                "The peer session cannot use this route.",
            ),
            Self::Auth(PeerAuthError::ThreadNotFound) => (
                StatusCode::NOT_FOUND,
                "thread_not_found",
                "The thread was not found.",
            ),
            Self::Auth(PeerAuthError::Internal) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "unreachable",
                "The daemon could not complete the peer request.",
            ),
        };
        (status, json!({"reason": reason, "message": message}))
    }
}

impl IntoResponse for PeerHttpError {
    fn into_response(self) -> Response {
        let (status, value) = self.payload();
        no_store((status, Json(value)))
    }
}

fn no_store(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn decode_query<T: DeserializeOwned>(uri: &Uri) -> Result<T, PeerHttpError> {
    Query::try_from_uri(uri)
        .map(|Query(params)| params)
        .map_err(|_| PeerHttpError::BadInput)
}

fn is_valid_id(id: &str, max_len: usize) -> bool {
    !id.is_empty() && id.len() <= max_len && id.trim() == id && !id.chars().any(char::is_control)
}

async fn register_thread_read(
    state: &Arc<DaemonState>,
    headers: &HeaderMap,
) -> Result<(PeerPrincipal, PeerConnection), PeerHttpError> {
    let principal = match authenticate_peer(state, headers).await {
        Ok(principal) => principal,
        Err(error) => return Err(error.into()),
    };
    if !principal.has(AuthScope::OrchestrationRead) {
        return Err(PeerAuthError::Forbidden.into());
    }
    register_peer_connection(state, &principal)
        .await
        .map(|connection| (principal, connection))
        .map_err(PeerHttpError::from)
}

async fn until_cancelled<T>(
    connection: &mut PeerConnection,
    operation: impl Future<Output = Result<T, PeerHttpError>>,
) -> Result<T, PeerHttpError> {
    tokio::select! {
        biased;
        _ = connection.cancelled() => Err(PeerAuthError::Unauthorized.into()),
        result = operation => result,
    }
}

// Preserve the Rust wire shapes while removing data that resolves only on the source daemon.
fn scrub_peer_payload(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            if fields.get("type").and_then(Value::as_str) == Some("image") {
                *value = Value::Null;
                return;
            }
            for (key, child) in fields {
                match key.as_str() {
                    "providerSessionId"
                    | "provider_session_id"
                    | "worktreePath"
                    | "worktree_path"
                    | "faviconPath"
                    | "favicon_path"
                    | "setupScript"
                    | "setup_script" => *child = Value::Null,
                    "rootPath" | "root_path" => *child = json!(""),
                    "envVars" | "env_vars" => *child = json!({}),
                    "attachments" | "images" | "trackedFolders" | "tracked_folders" => {
                        *child = json!([])
                    }
                    _ => scrub_peer_payload(child),
                }
            }
        }
        Value::Array(items) => {
            items.retain(|item| !matches!(item.get("type").and_then(Value::as_str), Some("image")));
            for item in items {
                scrub_peer_payload(item);
            }
        }
        Value::String(text) => {
            // Structured tool payloads frequently include absolute paths as standalone values.
            if text.starts_with('/') && !text.starts_with("/api/")
                || text.starts_with("file://")
                || text.starts_with("\\\\")
                || text
                    .as_bytes()
                    .get(1..3)
                    .is_some_and(|prefix| matches!(prefix, b":/" | b":\\"))
            {
                *text = "[local path]".to_string();
            } else {
                for prefix in [
                    "/api/assets/",
                    "/api/attachments/upload/",
                    "/api/preview-tunnel/",
                    "/api/preview-proxy/",
                ] {
                    let mut search_start = 0;
                    while let Some(start) =
                        text.get(search_start..).and_then(|rest| rest.find(prefix))
                    {
                        let start = search_start + start;
                        let end = match text.get(start..) {
                            Some(rest) => match rest.find(|ch: char| {
                                ch.is_whitespace()
                                    || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']' | '`')
                            }) {
                                Some(offset) => start + offset,
                                None => text.len(),
                            },
                            None => break,
                        };
                        let replacement = "[local asset]";
                        text.replace_range(start..end, replacement);
                        search_start = start + replacement.len();
                    }
                }
                if let Some(start) = text.rfind("\n...[truncated; full output in blob ") {
                    text.truncate(start);
                    text.push_str("\n...[truncated]");
                }
            }
        }
        _ => {}
    }
}

fn peer_payload(value: impl Serialize) -> Result<Value, PeerHttpError> {
    match serde_json::to_value(value) {
        Ok(mut value) => {
            scrub_peer_payload(&mut value);
            Ok(value)
        }
        Err(_) => Err(PeerAuthError::Internal.into()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamQuery {
    thread_id: String,
    #[serde(default)]
    after_seq: i64,
}

struct PeerStream {
    connection: PeerConnection,
    live: broadcast::Receiver<ThreadBroadcastItem>,
    snapshot: Option<Event>,
    last_seq: i64,
}

fn stream_error(error: PeerHttpError) -> Event {
    Event::default()
        .event("error")
        .data(error.payload().1.to_string())
}

impl PeerStream {
    async fn next_event(&mut self) -> (Event, bool) {
        if let Some(snapshot) = self.snapshot.take() {
            return tokio::select! {
                biased;
                _ = self.connection.cancelled() => (stream_error(PeerAuthError::Unauthorized.into()), true),
                () = std::future::ready(()) => (snapshot, false),
            };
        }
        loop {
            let item = tokio::select! {
                biased;
                _ = self.connection.cancelled() => {
                    return (stream_error(PeerAuthError::Unauthorized.into()), true);
                }
                item = self.live.recv() => item,
            };
            match item {
                Ok(ThreadBroadcastItem::Durable(record)) if record.seq > self.last_seq => {
                    self.last_seq = record.seq;
                    return match peer_payload(record) {
                        Ok(payload) => (
                            Event::default()
                                .event("durable")
                                .id(self.last_seq.to_string())
                                .data(payload.to_string()),
                            false,
                        ),
                        Err(error) => (stream_error(error), true),
                    };
                }
                Ok(ThreadBroadcastItem::Durable(_)) => {}
                Ok(ThreadBroadcastItem::Delta(delta)) => {
                    return match peer_payload(delta) {
                        Ok(payload) => (
                            Event::default().event("delta").data(payload.to_string()),
                            false,
                        ),
                        Err(error) => (stream_error(error), true),
                    };
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    return (
                        Event::default()
                            .event("resync")
                            .data(json!({"lastSeq": self.last_seq}).to_string()),
                        true,
                    );
                }
                Err(broadcast::error::RecvError::Closed) => {
                    return (stream_error(PeerAuthError::Internal.into()), true);
                }
            }
        }
    }
}

/// Serves a bounded initial replay and subsequent thread events on a revocable SSE stream.
pub async fn stream(State(state): State<Arc<DaemonState>>, request: Request) -> Response {
    let (principal, mut connection) = match register_thread_read(&state, request.headers()).await {
        Ok(read) => read,
        Err(error) => return error.into_response(),
    };
    let params: StreamQuery = match decode_query(request.uri()) {
        Ok(params) => params,
        Err(error) => return error.into_response(),
    };
    if !is_valid_id(&params.thread_id, 128) || !(0..=MAX_SAFE_INTEGER).contains(&params.after_seq) {
        return PeerHttpError::BadInput.into_response();
    }
    let opening = until_cancelled(&mut connection, async {
        if let Err(error) = require_peer_thread(&state, &principal, &params.thread_id).await {
            return Err(error.into());
        }
        let subscription = match state
            .store
            .subscribe_thread_window(&params.thread_id, params.after_seq, Some(HISTORY_TURNS))
            .await
        {
            Ok(subscription) => subscription,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) =
            recheck_peer_thread(&state, &principal, &subscription.initial.thread).await
        {
            return Err(error.into());
        }
        let ThreadSubscription { initial, live_rx } = subscription;
        let last_seq = initial.last_replayed_seq;
        peer_payload(initial).map(|snapshot| (live_rx, last_seq, snapshot))
    })
    .await;
    let (live, last_seq, snapshot) = match opening {
        Ok(opening) => opening,
        Err(error) => return error.into_response(),
    };
    let events = futures_util::stream::unfold(
        Some(PeerStream {
            connection,
            last_seq,
            live,
            snapshot: Some(
                Event::default()
                    .event("snapshot")
                    .data(snapshot.to_string()),
            ),
        }),
        |state| async move {
            let mut state = match state {
                Some(state) => state,
                None => return None,
            };
            let (event, terminal) = state.next_event().await;
            let next = if terminal { None } else { Some(state) };
            Some((Ok::<_, Infallible>(event), next))
        },
    );
    no_store(Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryQuery {
    thread_id: String,
    cursor: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PeerHistoryPage {
    thread: Thread,
    turns: Vec<Turn>,
    events: Vec<ThreadEventRecord>,
    history_start_turn_index: Option<i64>,
    snapshot_sequence: i64,
}

fn parse_history_cursor(cursor: &str) -> Option<i64> {
    cursor
        .strip_prefix("turns-before:")
        .filter(|index| !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|index| index.parse::<i64>().ok())
        .filter(|index| (1..=MAX_SAFE_INTEGER).contains(index))
}

/// Serves an older page of the authorized thread's durable history.
pub async fn history(State(state): State<Arc<DaemonState>>, request: Request) -> Response {
    let (principal, mut connection) = match register_thread_read(&state, request.headers()).await {
        Ok(read) => read,
        Err(error) => return error.into_response(),
    };
    let params: HistoryQuery = match decode_query(request.uri()) {
        Ok(params) => params,
        Err(error) => return error.into_response(),
    };
    let Some(before_turn_index) = parse_history_cursor(&params.cursor) else {
        return PeerHttpError::BadInput.into_response();
    };
    if !is_valid_id(&params.thread_id, 128) {
        return PeerHttpError::BadInput.into_response();
    }
    let result = until_cancelled(&mut connection, async {
        let thread = match require_peer_thread(&state, &principal, &params.thread_id).await {
            Ok(thread) => thread,
            Err(error) => return Err(error.into()),
        };
        let page = match state
            .store
            .read_thread_history_page(&params.thread_id, before_turn_index, Some(HISTORY_TURNS))
            .await
        {
            Ok(page) => page,
            Err(error) => return Err(error.into()),
        };
        let turns = match state.store.list_turns(&params.thread_id).await {
            Ok(turns) => turns,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = recheck_peer_thread(&state, &principal, &thread).await {
            return Err(error.into());
        }
        peer_payload(PeerHistoryPage {
            snapshot_sequence: thread.last_seq,
            thread,
            turns,
            events: page.events,
            history_start_turn_index: page.history_start_turn_index,
        })
    })
    .await;
    match result {
        Ok(payload) => no_store(Json(payload)),
        Err(error) => error.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemQuery {
    thread_id: String,
    item_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PeerThreadItem {
    snapshot: ThreadSubscribeResult,
    tool_output: Option<ThreadToolOutputResult>,
}

/// Serves a thread snapshot and any spilled text belonging to the requested thread and tool call.
pub async fn item(State(state): State<Arc<DaemonState>>, request: Request) -> Response {
    let (principal, mut connection) = match register_thread_read(&state, request.headers()).await {
        Ok(read) => read,
        Err(error) => return error.into_response(),
    };
    let params: ItemQuery = match decode_query(request.uri()) {
        Ok(params) => params,
        Err(error) => return error.into_response(),
    };
    if !is_valid_id(&params.thread_id, 128) || !is_valid_id(&params.item_id, 512) {
        return PeerHttpError::BadInput.into_response();
    }
    let result = until_cancelled(&mut connection, async {
        if let Err(error) = require_peer_thread(&state, &principal, &params.thread_id).await {
            return Err(error.into());
        }
        let snapshot = match state.store.subscribe_thread(&params.thread_id, 0).await {
            Ok(subscription) => subscription.initial,
            Err(error) => return Err(error.into()),
        };
        let tool_output = if let Some(call_id) = params
            .item_id
            .strip_prefix("item-tool-")
            .filter(|id| !id.is_empty())
        {
            match state
                .store
                .read_tool_output(&params.thread_id, call_id)
                .await
            {
                Ok(tool_output) if tool_output.found => Some(tool_output),
                Ok(_) => None,
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
        if let Err(error) = recheck_peer_thread(&state, &principal, &snapshot.thread).await {
            return Err(error.into());
        }
        peer_payload(PeerThreadItem {
            snapshot,
            tool_output,
        })
    })
    .await;
    match result {
        Ok(payload) => no_store(Json(payload)),
        Err(error) => error.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClientPairingRequest {
    scopes: Vec<AuthScope>,
    client_label: String,
    link: Option<LinkPairingRequest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkPairingRequest {
    access: PeerAccess,
}

/// Mints one new client or peer code when the inbound grant explicitly permits delegation.
pub async fn client_pairing(State(state): State<Arc<DaemonState>>, request: Request) -> Response {
    let principal = match authenticate_peer(&state, request.headers()).await {
        Ok(principal) => principal,
        Err(error) => return PeerHttpError::from(error).into_response(),
    };
    if principal.grant.access != PeerAccess::FullAccess
        || principal.grant.project_ids.is_some()
        || principal.grant.workspace != PeerWorkspace::LocalAndWorktree
        || !principal.grant.allow_client_pairing
    {
        return PeerHttpError::from(PeerAuthError::Forbidden).into_response();
    }
    let mut connection = match register_peer_connection(&state, &principal).await {
        Ok(connection) => connection,
        Err(error) => return PeerHttpError::from(error).into_response(),
    };
    let result = until_cancelled(&mut connection, async {
        let request: ClientPairingRequest = match to_bytes(request.into_body(), 64 * 1024).await {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(request) => request,
                Err(_) => return Err(PeerHttpError::BadInput),
            },
            Err(_) => return Err(PeerHttpError::BadInput),
        };
        let client_label = request.client_label.trim();
        if client_label.is_empty() {
            return Err(PeerHttpError::BadInput);
        }
        let mut input = CreatePairingTokenInput {
            label: Some(client_label.to_string()),
            ..Default::default()
        };
        if let Some(link) = request.link {
            let scopes = link.access.scopes();
            if !scopes.iter().all(|scope| principal.has(*scope)) {
                return Err(PeerAuthError::Forbidden.into());
            }
            input.access = Some(link.access.as_str().to_string());
            input.purpose = Some("peer-link".to_string());
        } else {
            let scopes: Vec<_> = principal
                .scopes
                .iter()
                .filter(|scope| request.scopes.contains(scope))
                .map(|scope| scope.as_str().to_string())
                .collect();
            if scopes.is_empty() {
                return Err(PeerAuthError::Forbidden.into());
            }
            input.scopes = Some(scopes);
        }
        // Grant access:write only for this mint after checking the dedicated delegation policy.
        let mut scopes = principal.scopes.clone();
        scopes.push(AuthScope::AccessWrite);
        let context = AuthContext::client(
            principal.client_id.clone(),
            SessionMethod::Bearer,
            scopes,
            Some(principal.expires_at_ms),
        );
        match create_pairing_token(&state, &context, input).await {
            Ok(created) => {
                Ok(json!({"credential": created.credential, "expiresAt": created.expires_at}))
            }
            Err(CreatePairingTokenError::InvalidRequest(_)) => Err(PeerAuthError::Forbidden.into()),
            Err(CreatePairingTokenError::Internal(_)) => Err(PeerAuthError::Internal.into()),
        }
    })
    .await;
    match result {
        Ok(payload) => no_store(Json(payload)),
        Err(error) => error.into_response(),
    }
}
