//! Outbound peer credentials, identity-checked transport, and linked-thread subscriptions.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{StatusCode, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{StreamExt, future::join_all, stream};
use kingscode_core::{PeerLinkRecord, PeerLinkRequestStatus};
use kingscode_protocol::{
    EphemeralDelta, RpcError, RuntimeMode, ThreadEventRecord, ThreadSubscribeResult,
};
use reqwest::{Client, RequestBuilder, Response, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::time::{sleep, timeout};
use url::Host;
use uuid::Uuid;

use crate::DaemonState;
use crate::auth::{AuthContext, iso_utc_from_ms};
use crate::peer_access::{PeerAccess, PeerGrant, PeerWorkspace};
use crate::peer_identity::{generate_challenge, verify_proof};
use crate::ws::{ConnectionSubscriptions, WsOutbound};

const MAX_ORIGINS: usize = 8;
const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
const DESCRIPTOR_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MUTATION_TIMEOUT: Duration = Duration::from_secs(60);
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(40);
const ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";
const CARD_PREFIX: &str = "item-peer-link-";
const LINK_REQUEST_KIND: &str = "kingscode.peer-link";

/// Serializes credential-generation changes and signals streams after a commit.
pub(crate) struct PeerLinks {
    client: Option<Client>,
    change_lock: Mutex<()>,
    changed: watch::Sender<()>,
}

impl PeerLinks {
    /// Initializes one pooled, redirect-free peer HTTP client for this daemon.
    pub(crate) fn new() -> Self {
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        let client = Client::builder()
            // An origin must not redirect or proxy even an unauthenticated descriptor probe.
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(2))
            // Treat the conventional loopback hostname as explicitly loopback, independent of DNS.
            .resolve("localhost", SocketAddr::from(([127, 0, 0, 1], 0)))
            .build()
            .ok();
        let (changed, _) = watch::channel(());
        Self {
            client,
            change_lock: Mutex::new(()),
            changed,
        }
    }

    /// Returns the daemon's pooled direct HTTP transport with redirects and automatic retries off.
    pub(crate) fn client(&self) -> Result<&Client, PeerLinkFailure> {
        match self.client.as_ref() {
            Some(client) => Ok(client),
            None => Err(UNREACHABLE),
        }
    }
}

/// A sanitized peer failure. Transport details can contain credentials and stay private.
#[derive(Clone, Copy)]
pub(crate) struct PeerLinkFailure {
    reason: &'static str,
    message: &'static str,
    created_thread_id: Option<Uuid>,
}

const fn failure(reason: &'static str, message: &'static str) -> PeerLinkFailure {
    PeerLinkFailure {
        reason,
        message,
        created_thread_id: None,
    }
}

const UNREACHABLE: PeerLinkFailure =
    failure("unreachable", "Could not reach the linked environment.");
const INCOMPATIBLE: PeerLinkFailure = failure(
    "incompatible",
    "The environment does not support KingsCode peer links.",
);
const DESCRIPTOR: PeerLinkFailure = failure(
    "not_a_t3_environment",
    "The address did not serve a KingsCode environment descriptor.",
);
const IDENTITY_MISMATCH: PeerLinkFailure = failure(
    "identity_mismatch",
    "Peer identity mismatch at the linked address.",
);
const RELINK: PeerLinkFailure = failure(
    "relink_required",
    "Re-link this environment to establish its peer identity.",
);
const UNKNOWN: PeerLinkFailure = failure("unknown_link", "This environment is not linked.");
const EXPIRED: PeerLinkFailure = failure("expired", "This link has expired.");
const STORAGE: PeerLinkFailure = failure(
    "storage",
    "Could not access the peer link in local storage.",
);
const SELF_LINK: PeerLinkFailure = failure("self", "An environment cannot link to itself.");
const REJECTED: PeerLinkFailure = failure(
    "rejected",
    "The linked environment refused the request or the link was revoked.",
);
const THREAD_MISSING: PeerLinkFailure = failure(
    "thread_not_found",
    "The thread was not found in the linked environment.",
);
const INVALID_RESPONSE: PeerLinkFailure = failure(
    "incompatible",
    "The linked environment returned an invalid response.",
);
const RESPONSE_TOO_LARGE: PeerLinkFailure = failure(
    "incompatible",
    "The linked environment returned a response larger than 16 MiB.",
);
const PAIRING_REJECTED: PeerLinkFailure = failure(
    "pairing_rejected",
    "The environment refused the pairing code or returned an invalid credential.",
);

impl PeerLinkFailure {
    /// Converts this failure to sanitized MCP text, with a thread ID after partial launch.
    pub(crate) fn tool_message(self) -> String {
        match self.created_thread_id {
            Some(id) => format!("Created thread {id} but could not start its first turn."),
            None => self.message.to_string(),
        }
    }

    fn link_rpc(self, answered_as: Option<&str>) -> RpcError {
        let body = match answered_as {
            Some(label) => json!({"message": self.message, "answeredAs": label}),
            None => json!({"message": self.message}),
        };
        RpcError {
            code: format!("peer_link:{}", self.reason),
            message: body.to_string(),
        }
    }

    fn thread_error(self, label: Option<&str>) -> Value {
        let reason = match self.reason {
            "unknown_link" | "expired" | "rejected" | "unreachable" | "thread_not_found"
            | "incompatible" => self.reason,
            "not_a_t3_environment" | "self" | "identity_mismatch" | "relink_required" => {
                "incompatible"
            }
            _ => "unreachable",
        };
        json!({"reason": reason, "message": self.message, "label": label})
    }

    fn thread_rpc(self, label: Option<&str>) -> RpcError {
        let mut body = self.thread_error(label);
        let reason = match body
            .as_object_mut()
            .and_then(|object| object.remove("reason"))
        {
            Some(Value::String(reason)) => reason,
            _ => "unreachable".to_string(),
        };
        RpcError {
            code: format!("peer_thread:{reason}"),
            message: body.to_string(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Descriptor {
    environment_id: String,
    label: String,
    capabilities: DescriptorCapabilities,
    peer_identity_proof: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DescriptorCapabilities {
    kings_code_peer_link_protocol: Option<u32>,
    peer_public_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkInput {
    url: String,
    #[serde(default)]
    alternate_urls: Vec<String>,
    pairing_code: String,
    access: PeerAccess,
    expected_environment_id: Option<String>,
    expected_label: Option<String>,
}

#[derive(Deserialize)]
struct ExchangeReply {
    access_token: String,
    token_type: String,
    issued_token_type: String,
    session_id: String,
    environment_id: String,
    expires_at_ms: i64,
    peer_grant: PeerGrant,
    #[serde(rename = "peerPublicKey")]
    peer_public_key: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicLink {
    environment_id: String,
    label: String,
    urls: Vec<String>,
    access: PeerAccess,
    linked_at: String,
    expires_at: String,
    last_reached_at: Option<String>,
    last_error: Option<String>,
}

struct ProvenDescriptor {
    environment_id: String,
    label: String,
    peer_public_key: String,
}

struct VerifiedOrigins {
    descriptor: ProvenDescriptor,
    origins: Vec<String>,
}

fn normalize_origin(raw: &str) -> Result<String, PeerLinkFailure> {
    let invalid = failure(
        "not_a_t3_environment",
        "Supply an HTTP(S) origin without credentials, a path, a query, or a fragment.",
    );
    let raw = raw.trim();
    // Check the supplied authority too: URL normalization can erase empty userinfo and dot paths.
    let Some((_, authority)) = raw.split_once("://") else {
        return Err(invalid);
    };
    let authority = match authority.strip_suffix('/') {
        Some(authority) => authority,
        None => authority,
    };
    if authority.is_empty()
        || authority.contains(['@', '/', '\\', '?', '#'])
        || raw.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(invalid);
    }
    let Ok(url) = Url::parse(raw) else {
        return Err(invalid);
    };
    let loopback = match url.host() {
        Some(Host::Ipv4(host)) => host.is_loopback(),
        Some(Host::Ipv6(host)) => host.is_loopback(),
        Some(Host::Domain(host)) => host == "localhost",
        None => return Err(invalid),
    };
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        "http" => {
            return Err(failure(
                "incompatible",
                "Plain HTTP is allowed only at an explicitly supplied loopback origin. Use HTTPS to link a remote environment.",
            ));
        }
        _ => return Err(invalid),
    }
    Ok(url.origin().ascii_serialization())
}

async fn send(request: RequestBuilder) -> Result<Response, PeerLinkFailure> {
    request.send().await.map_err(|_| UNREACHABLE)
}

async fn read_json<T: DeserializeOwned>(mut response: Response) -> Result<T, PeerLinkFailure> {
    if response
        .content_length()
        .is_some_and(|len| len > MAX_JSON_BYTES as u64)
    {
        return Err(RESPONSE_TOO_LARGE);
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len().saturating_add(chunk.len()) > MAX_JSON_BYTES {
                    return Err(RESPONSE_TOO_LARGE);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return Err(UNREACHABLE),
        }
    }
    serde_json::from_slice(&body).map_err(|_| INVALID_RESPONSE)
}

fn json_post(client: &Client, url: String, value: &Value) -> RequestBuilder {
    client
        .post(url)
        .header(header::CONTENT_TYPE, "application/json")
        .body(value.to_string())
}

fn request_host(url: &Url) -> Option<String> {
    // Url retains IPv6 brackets in host_str and strips explicit scheme-default ports.
    let host = url.host_str();
    host.map(|host| match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

async fn probe(
    client: &Client,
    origin: &str,
    expected_key: Option<&str>,
) -> Result<ProvenDescriptor, PeerLinkFailure> {
    let Ok(url) = Url::parse(origin) else {
        return Err(DESCRIPTOR);
    };
    let Some(host) = request_host(&url) else {
        return Err(DESCRIPTOR);
    };
    let Ok(challenge) = generate_challenge() else {
        return Err(failure(
            "internal",
            "Could not generate a peer identity challenge.",
        ));
    };
    let challenge_param = URL_SAFE_NO_PAD.encode(challenge);
    let response = match send(
        client
            .get(with_query(
                origin,
                "/.well-known/t3/environment",
                &[("peerChallenge", &challenge_param)],
            ))
            .timeout(DESCRIPTOR_TIMEOUT),
    )
    .await
    {
        Ok(response) if response.status().is_success() => response,
        Ok(_) => return Err(DESCRIPTOR),
        Err(err) => return Err(err),
    };
    let descriptor: Descriptor = match read_json(response).await {
        Ok(descriptor) => descriptor,
        Err(err)
            if err.reason == INVALID_RESPONSE.reason && err.message == INVALID_RESPONSE.message =>
        {
            return Err(DESCRIPTOR);
        }
        Err(err) => return Err(err),
    };
    if descriptor.environment_id.trim().is_empty() || descriptor.label.trim().is_empty() {
        return Err(DESCRIPTOR);
    }
    if descriptor.capabilities.kings_code_peer_link_protocol != Some(1) {
        return Err(INCOMPATIBLE);
    }
    let (Some(peer_public_key), Some(proof)) = (
        descriptor.capabilities.peer_public_key,
        descriptor.peer_identity_proof,
    ) else {
        return Err(IDENTITY_MISMATCH);
    };
    if expected_key.is_some_and(|key| key != peer_public_key)
        || !verify_proof(
            expected_key.map_or(peer_public_key.as_str(), |key| key),
            &proof,
            &descriptor.environment_id,
            host.as_bytes(),
            &challenge,
        )
    {
        return Err(IDENTITY_MISMATCH);
    }
    Ok(ProvenDescriptor {
        environment_id: descriptor.environment_id,
        label: descriptor.label,
        peer_public_key,
    })
}

async fn verify_origins<'a>(
    state: &DaemonState,
    raw_origins: impl IntoIterator<Item = &'a str>,
    expected_environment_id: Option<&str>,
    expected_key: Option<&str>,
) -> Result<VerifiedOrigins, (PeerLinkFailure, Option<String>)> {
    if expected_environment_id == Some(state.environment_id.as_str()) {
        return Err((SELF_LINK, None));
    }
    let mut origins = Vec::new();
    let mut invalid = None;
    for raw in raw_origins {
        match normalize_origin(raw) {
            Ok(origin) if !origins.contains(&origin) => origins.push(origin),
            Ok(_) => {}
            Err(err) if invalid.is_none() => invalid = Some(err),
            Err(_) => {}
        }
        if origins.len() == MAX_ORIGINS {
            break;
        }
    }
    if origins.is_empty() {
        return Err((
            match invalid {
                Some(err) => err,
                None => UNREACHABLE,
            },
            None,
        ));
    }
    let client = match state.peer_links.client() {
        Ok(client) => client,
        Err(err) => return Err((err, None)),
    };
    let probes = join_all(
        origins
            .iter()
            .map(|origin| probe(client, origin, expected_key)),
    )
    .await;
    let mut selected: Option<VerifiedOrigins> = None;
    let mut mismatch = None;
    let mut self_link = false;
    let mut probe_failure = UNREACHABLE;
    for (origin, result) in origins.into_iter().zip(probes) {
        let descriptor = match result {
            Ok(descriptor) => descriptor,
            Err(err) => {
                if probe_failure.reason == "unreachable" || err.reason == IDENTITY_MISMATCH.reason {
                    probe_failure = err;
                }
                continue;
            }
        };
        if descriptor.environment_id == state.environment_id {
            self_link = true;
            continue;
        }
        if let Some(pinned) = expected_environment_id.or_else(|| {
            selected
                .as_ref()
                .map(|entry| entry.descriptor.environment_id.as_str())
        }) && pinned != descriptor.environment_id
        {
            if mismatch.is_none() {
                mismatch = Some(descriptor.label);
            }
            continue;
        }
        match &mut selected {
            Some(entry) if entry.descriptor.peer_public_key == descriptor.peer_public_key => {
                entry.origins.push(origin);
            }
            Some(_) => {}
            None => {
                selected = Some(VerifiedOrigins {
                    descriptor,
                    origins: vec![origin],
                })
            }
        }
    }
    match selected {
        Some(selected) => Ok(selected),
        None if mismatch.is_some() => Err((
            failure(
                "not_a_t3_environment",
                "The address answered as a different environment.",
            ),
            mismatch,
        )),
        None if self_link => Err((SELF_LINK, None)),
        None => Err((probe_failure, None)),
    }
}

fn active(record: PeerLinkRecord) -> Result<PeerLinkRecord, PeerLinkFailure> {
    if record.expires_at_ms <= crate::now_ms() {
        Err(EXPIRED)
    } else {
        Ok(record)
    }
}

async fn load_link(
    state: &DaemonState,
    environment_id: &str,
) -> Result<PeerLinkRecord, PeerLinkFailure> {
    match state.store.get_peer_link(environment_id).await {
        Ok(Some(record)) => Ok(record),
        Ok(None) => Err(UNKNOWN),
        Err(_) => Err(STORAGE),
    }
}

fn stored_urls(record: &PeerLinkRecord) -> Result<Vec<String>, PeerLinkFailure> {
    serde_json::from_str(&record.urls_json).map_err(|_| STORAGE)
}

fn stored_grant(record: &PeerLinkRecord) -> Result<PeerGrant, PeerLinkFailure> {
    PeerGrant::from_stored(&record.access_json).ok_or(STORAGE)
}

fn public_link(record: &PeerLinkRecord) -> Result<PublicLink, PeerLinkFailure> {
    let urls = match stored_urls(record) {
        Ok(urls) => urls,
        Err(err) => return Err(err),
    };
    let grant = match stored_grant(record) {
        Ok(grant) => grant,
        Err(err) => return Err(err),
    };
    Ok(PublicLink {
        environment_id: record.environment_id.clone(),
        label: record.label.clone(),
        urls,
        access: grant.access,
        linked_at: iso_utc_from_ms(record.linked_at_ms),
        expires_at: iso_utc_from_ms(record.expires_at_ms),
        last_reached_at: record.last_reached_at_ms.map(iso_utc_from_ms),
        last_error: record.last_error.clone(),
    })
}

async fn link(state: &Arc<DaemonState>, input: LinkInput) -> Result<PublicLink, RpcError> {
    let code = input.pairing_code.trim();
    if code.is_empty() || code.len() > 256 {
        return Err(PAIRING_REJECTED.link_rpc(None));
    }
    let candidates =
        std::iter::once(input.url.as_str()).chain(input.alternate_urls.iter().map(String::as_str));
    let guard = state.peer_links.change_lock.lock().await;
    let verified = match verify_origins(
        state,
        candidates,
        input.expected_environment_id.as_deref(),
        None,
    )
    .await
    {
        Ok(verified) => verified,
        Err((err, answered_as)) => {
            let mut rpc = err.link_rpc(answered_as.as_deref());
            if err.reason == "unreachable"
                && let Some(label) = input.expected_label.as_deref().map(str::trim)
                && !label.is_empty()
                && label.len() <= 120
                && !label.contains(code)
                && !label.chars().any(char::is_control)
            {
                rpc.message = json!({"message": format!("Could not reach {label}.")}).to_string();
            }
            return Err(rpc);
        }
    };
    let Some(origin) = verified.origins.first() else {
        return Err(UNREACHABLE.link_rpc(None));
    };
    let client = match state.peer_links.client() {
        Ok(client) => client,
        Err(err) => return Err(err.link_rpc(None)),
    };
    let environment_id = verified.descriptor.environment_id;
    let old = match state.store.get_peer_link(&environment_id).await {
        Ok(old) => old,
        Err(_) => return Err(STORAGE.link_rpc(None)),
    };
    // Never retry exchange, even for a transport failure. B may have consumed the code.
    let response = match send(
        json_post(
            client,
            format!("{origin}/oauth/token"),
            &json!({
                "grant_type": "urn:ietf:params:oauth:grant-type:token-exchange",
                "subject_token_type": "urn:t3:params:oauth:token-type:environment-bootstrap",
                "requested_token_type": ACCESS_TOKEN_TYPE,
                "subject_token": code,
                "client_label": state.environment_label,
                "peer_environment_id": state.environment_id,
                "expected_environment_id": environment_id,
                "peer_access": input.access,
            }),
        )
        .timeout(REQUEST_TIMEOUT),
    )
    .await
    {
        Ok(response) if response.status().is_success() => response,
        Ok(_) => return Err(PAIRING_REJECTED.link_rpc(None)),
        Err(err) => return Err(err.link_rpc(None)),
    };
    let reply: ExchangeReply = match read_json(response).await {
        Ok(reply) => reply,
        Err(err) if err.reason == "unreachable" => return Err(err.link_rpc(None)),
        Err(_) => return Err(PAIRING_REJECTED.link_rpc(None)),
    };
    if reply.peer_public_key != verified.descriptor.peer_public_key {
        return Err(IDENTITY_MISMATCH.link_rpc(None));
    }
    let now = crate::now_ms();
    if reply.environment_id != environment_id
        || reply.session_id.trim().is_empty()
        || reply.peer_grant.access != input.access
        || reply.expires_at_ms <= now
        || jiff::Timestamp::from_millisecond(reply.expires_at_ms).is_err()
        || reply.issued_token_type != ACCESS_TOKEN_TYPE
        || !reply.token_type.eq_ignore_ascii_case("Bearer")
        || reply.access_token.len() != 64
        || !reply
            .access_token
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(PAIRING_REJECTED.link_rpc(None));
    }
    let record = PeerLinkRecord {
        environment_id,
        label: verified.descriptor.label,
        urls_json: json!(verified.origins).to_string(),
        access_json: json!(reply.peer_grant).to_string(),
        bearer_token: reply.access_token,
        peer_public_key: Some(verified.descriptor.peer_public_key),
        issuer_session_id: reply.session_id,
        linked_at_ms: now,
        expires_at_ms: reply.expires_at_ms,
        last_reached_at_ms: Some(now),
        last_error: None,
    };
    if state.store.upsert_peer_link(&record).await.is_err() {
        let _ = logout(state, &record).await;
        return Err(STORAGE.link_rpc(None));
    }
    state.peer_links.changed.send_replace(());
    drop(guard);
    if let Some(old) = old.filter(|old| old.issuer_session_id != record.issuer_session_id) {
        let _ = logout(state, &old).await;
    }
    public_link(&record).map_err(|err| err.link_rpc(None))
}

async fn verified_link(
    state: &DaemonState,
    record: &PeerLinkRecord,
) -> Result<VerifiedOrigins, PeerLinkFailure> {
    let Some(peer_public_key) = record.peer_public_key.as_deref() else {
        return Err(RELINK);
    };
    let urls = match stored_urls(record) {
        Ok(urls) => urls,
        Err(err) => return Err(err),
    };
    verify_origins(
        state,
        urls.iter().map(String::as_str),
        Some(&record.environment_id),
        Some(peer_public_key),
    )
    .await
    .map_err(|(err, _)| err)
}

async fn logout(state: &DaemonState, record: &PeerLinkRecord) -> bool {
    let Ok(verified) = verified_link(state, record).await else {
        return false;
    };
    let (Ok(client), Some(origin)) = (state.peer_links.client(), verified.origins.first()) else {
        return false;
    };
    match send(
        client
            .post(format!("{origin}/api/auth/logout"))
            .bearer_auth(&record.bearer_token)
            .timeout(REQUEST_TIMEOUT),
    )
    .await
    {
        Ok(response) if response.status() == StatusCode::UNAUTHORIZED => true,
        Ok(response) if response.status().is_success() => {
            match read_json::<Value>(response).await {
                Ok(body) => body.get("ok").and_then(Value::as_bool) == Some(true),
                Err(_) => false,
            }
        }
        _ => false,
    }
}

async fn unlink(state: &DaemonState, id: &str) -> Result<Value, RpcError> {
    let _guard = state.peer_links.change_lock.lock().await;
    let record = match state.store.get_peer_link(id).await {
        Ok(Some(record)) => record,
        Ok(None) => return Ok(json!({"removed": false, "endedThere": false})),
        Err(_) => return Err(STORAGE.link_rpc(None)),
    };
    let ended_there = logout(state, &record).await;
    match state
        .store
        .remove_peer_link(id, &record.issuer_session_id)
        .await
    {
        Ok(removed) => {
            if removed {
                state.peer_links.changed.send_replace(());
            }
            Ok(json!({"removed": removed, "endedThere": ended_there}))
        }
        Err(_) => Err(STORAGE.link_rpc(None)),
    }
}

/// The exact runtime policy literals accepted on peer mutations.
pub(crate) fn mode_literal(mode: RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::ApprovalRequired => "approval-required",
        RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
    }
}

async fn mcp_request(
    state: &DaemonState,
    record: &PeerLinkRecord,
    method: &str,
    params: Value,
    mode_limit: Option<RuntimeMode>,
) -> Result<Value, PeerLinkFailure> {
    let verified = match verified_link(state, record).await {
        Ok(verified) => verified,
        Err(err) => return Err(err),
    };
    let client = match state.peer_links.client() {
        Ok(client) => client,
        Err(err) => return Err(err),
    };
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    for origin in verified.origins {
        let request =
            json_post(client, format!("{origin}/mcp"), &body).bearer_auth(&record.bearer_token);
        let request = match mode_limit {
            Some(mode) => request
                .header("T3-Mode-Limit", mode_literal(mode))
                .timeout(MUTATION_TIMEOUT),
            None => request.timeout(REQUEST_TIMEOUT),
        };
        let result = match send(request).await {
            Ok(response) if response.status().is_success() => read_json::<Value>(response).await,
            Ok(response) => Err(http_failure(response.status())),
            Err(err) => Err(err),
        };
        match result {
            Err(err) if err.reason == "unreachable" && mode_limit.is_none() => {}
            other => return other,
        }
    }
    Err(UNREACHABLE)
}

/// Calls one of the fixed tools on B and decodes the successful MCP text result.
pub(crate) async fn call_peer_mcp(
    state: &Arc<DaemonState>,
    environment_id: &str,
    tool: &str,
    arguments: Value,
    mode_limit: Option<RuntimeMode>,
) -> Result<Value, PeerLinkFailure> {
    match tool {
        "project_list" | "thread_list" | "thread_read" if mode_limit.is_none() => {}
        "thread_launch" | "thread_send" if mode_limit.is_some() => {}
        _ => return Err(failure("rejected", "This peer tool call is not permitted.")),
    }
    let record = match load_link(state, environment_id).await.and_then(active) {
        Ok(record) => record,
        Err(err) => return Err(err),
    };
    call_mcp_tool(state, &record, tool, arguments, mode_limit).await
}

async fn call_mcp_tool(
    state: &DaemonState,
    record: &PeerLinkRecord,
    tool: &str,
    arguments: Value,
    mode_limit: Option<RuntimeMode>,
) -> Result<Value, PeerLinkFailure> {
    let reply = match mcp_request(
        state,
        record,
        "tools/call",
        json!({"name": tool, "arguments": arguments}),
        mode_limit,
    )
    .await
    {
        Ok(reply) => reply,
        Err(err) => return Err(err),
    };
    if !is_mcp_reply(&reply) {
        return Err(INVALID_RESPONSE);
    }
    let text = reply
        .pointer("/result/content/0/text")
        .and_then(Value::as_str);
    match (
        reply.pointer("/result/isError").and_then(Value::as_bool),
        text,
    ) {
        (Some(false), Some(text)) => serde_json::from_str(text).map_err(|_| INVALID_RESPONSE),
        (Some(true), Some(text)) => {
            // Only forward a validated thread ID from the partial-launch failure.
            let mut err = failure(
                "rejected",
                "The linked environment refused or could not complete the tool call.",
            );
            if tool == "thread_launch" {
                err.created_thread_id = text
                    .strip_prefix("Created thread ")
                    .and_then(|text| text.strip_suffix(" but could not start its first turn."))
                    .and_then(|text| Uuid::parse_str(text).ok());
            }
            Err(err)
        }
        _ if reply.get("error").is_some() => Err(REJECTED),
        _ => Err(INVALID_RESPONSE),
    }
}

/// Discovers active links through the authenticated project catalogue.
pub(crate) async fn discover_peers(state: &Arc<DaemonState>) -> Result<Value, PeerLinkFailure> {
    let records = match state.store.list_peer_links().await {
        Ok(records) => records,
        Err(_) => return Err(STORAGE),
    };
    let mut checks = stream::iter(
        records
            .into_iter()
            .filter_map(|record| active(record).ok())
            .map(|record| async move {
                let grant = stored_grant(&record).ok();
                let Some(grant) = grant else {
                    return None;
                };
                match call_mcp_tool(state, &record, "project_list", json!({}), None).await {
                    Ok(mut value) => match value
                        .as_object_mut()
                        .and_then(|fields| fields.remove("projects"))
                    {
                        Some(projects @ Value::Array(_)) => Some(json!({
                            "environmentId": record.environment_id, "label": record.label,
                            "access": grant.access, "projects": projects,
                        })),
                        _ => None,
                    },
                    Err(_) => None,
                }
            }),
    )
    .buffered(4);
    let mut peers = Vec::new();
    while let Some(result) = checks.next().await {
        if let Some(peer) = result {
            peers.push(peer);
        }
    }
    Ok(json!({"peers": peers}))
}

fn is_mcp_reply(reply: &Value) -> bool {
    reply.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
        && reply.get("id").and_then(Value::as_u64) == Some(1)
}

fn http_failure(status: StatusCode) -> PeerLinkFailure {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => REJECTED,
        StatusCode::NOT_FOUND => THREAD_MISSING,
        StatusCode::BAD_REQUEST => failure(
            "rejected",
            "The linked environment rejected the request parameters.",
        ),
        _ => INVALID_RESPONSE,
    }
}

async fn refresh_link(
    state: &DaemonState,
    mut record: PeerLinkRecord,
) -> Result<Option<Value>, PeerLinkFailure> {
    let status = if record.expires_at_ms <= crate::now_ms() {
        "expired"
    } else {
        let check = match mcp_request(state, &record, "ping", json!({}), None).await {
            Ok(reply)
                if is_mcp_reply(&reply) && reply.get("result").is_some_and(Value::is_object) =>
            {
                Ok(())
            }
            Ok(_) => Err(INVALID_RESPONSE),
            Err(err) => Err(err),
        };
        let (reached, error) = match check {
            Ok(()) => (Some(crate::now_ms()), None),
            Err(err) => (None, Some(err.message)),
        };
        match state
            .store
            .record_peer_link_reachability(
                &record.environment_id,
                &record.issuer_session_id,
                reached,
                error,
            )
            .await
        {
            Ok(true) => {}
            // Never return stale health or a removed credential generation.
            Ok(false) => return Ok(None),
            Err(_) => return Err(STORAGE),
        }
        record.last_reached_at_ms = reached.or(record.last_reached_at_ms);
        record.last_error = error.map(str::to_string);
        if record.expires_at_ms <= crate::now_ms() {
            "expired"
        } else if reached.is_some() {
            "reachable"
        } else {
            "unreachable"
        }
    };
    let public = match public_link(&record)
        .and_then(|link| serde_json::to_value(link).map_err(|_| STORAGE))
    {
        Ok(public) => public,
        Err(err) => return Err(err),
    };
    let Value::Object(mut public) = public else {
        return Err(STORAGE);
    };
    public.insert("status".to_string(), json!(status));
    Ok(Some(Value::Object(public)))
}

async fn list(state: &DaemonState, names_only: bool) -> Result<Value, PeerLinkFailure> {
    let records = match state.store.list_peer_links().await {
        Ok(records) => records,
        Err(_) => return Err(STORAGE),
    };
    if names_only {
        let now = crate::now_ms();
        let names: Vec<_> = records
            .into_iter()
            .filter(|record| record.expires_at_ms > now)
            .map(|record| json!({"environmentId": record.environment_id, "label": record.label}))
            .collect();
        return Ok(json!({"links": names}));
    }
    let mut checks = stream::iter(
        records
            .into_iter()
            .map(|record| refresh_link(state, record)),
    )
    .buffered(4);
    let mut links = Vec::new();
    while let Some(check) = checks.next().await {
        match check {
            Ok(Some(link)) => links.push(link),
            Ok(None) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(json!({"links": links}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairingReply {
    credential: String,
    expires_at: String,
}

async fn pair_through(
    state: &DaemonState,
    auth: &AuthContext,
    id: &str,
    access: Option<PeerAccess>,
) -> Result<Value, RpcError> {
    if let Some(access) = access
        && access.scopes().iter().any(|scope| !auth.has(*scope))
    {
        return Err(RpcError {
            code: "forbidden".to_string(),
            message: "This client lacks the permissions requested for the new link".to_string(),
        });
    }
    let record = match load_link(state, id).await {
        Ok(record) => record,
        Err(err) => return Err(err.link_rpc(None)),
    };
    if record.peer_public_key.is_none() {
        return Err(RELINK.link_rpc(None));
    }
    let link = match public_link(&record) {
        Ok(link) => link,
        Err(err) => return Err(err.link_rpc(None)),
    };
    let unsupported = |reason| {
        json!({
            "type": "unsupported", "environmentId": link.environment_id, "label": link.label,
            "urls": link.urls, "reason": reason,
        })
    };
    let grant = match stored_grant(&record) {
        Ok(grant) => grant,
        Err(err) => return Err(err.link_rpc(None)),
    };
    if grant.access != PeerAccess::FullAccess
        || grant.project_ids.is_some()
        || grant.workspace != PeerWorkspace::LocalAndWorktree
    {
        return Ok(unsupported("link_access"));
    }
    if !grant.allow_client_pairing || record.expires_at_ms <= crate::now_ms() {
        return Ok(unsupported("refused"));
    }
    let scopes: Vec<_> = PeerAccess::FullAccess
        .scopes()
        .iter()
        .copied()
        .filter(|scope| auth.has(*scope))
        .collect();
    if scopes.is_empty() {
        return Ok(unsupported("refused"));
    }
    let label = if let Some(id) = auth.client_id() {
        match state
            .store
            .find_active_auth_client_by_id(id, crate::now_ms())
            .await
        {
            Ok(Some(client)) => client.label,
            Ok(None) => return Ok(unsupported("refused")),
            Err(_) => return Err(STORAGE.link_rpc(None)),
        }
    } else {
        state.environment_label.clone()
    };
    let verified = match verified_link(state, &record).await {
        Ok(verified) => verified,
        Err(err) if err.reason == "incompatible" => return Ok(unsupported("version")),
        Err(_) => return Ok(unsupported("unreachable")),
    };
    let (Ok(client), Some(origin)) = (state.peer_links.client(), verified.origins.first()) else {
        return Ok(unsupported("unreachable"));
    };
    let mut body = serde_json::Map::new();
    body.insert("scopes".to_string(), json!(scopes));
    body.insert("clientLabel".to_string(), json!(label));
    if let Some(access) = access {
        body.insert("link".to_string(), json!({"access": access}));
    }
    let response = match send(
        json_post(
            client,
            format!("{origin}/api/peer-link/client-pairing"),
            &Value::Object(body),
        )
        .bearer_auth(&record.bearer_token)
        .timeout(REQUEST_TIMEOUT),
    )
    .await
    {
        Ok(response) if response.status().is_success() => response,
        Ok(response)
            if matches!(
                response.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ) =>
        {
            return Ok(unsupported("version"));
        }
        Ok(_) => return Ok(unsupported("refused")),
        Err(_) => return Ok(unsupported("unreachable")),
    };
    let reply: PairingReply = match read_json(response).await {
        Ok(reply) => reply,
        Err(err) if err.reason == "unreachable" => return Ok(unsupported("unreachable")),
        Err(_) => return Ok(unsupported("refused")),
    };
    if reply.credential.trim().is_empty()
        || !reply
            .expires_at
            .parse::<jiff::Timestamp>()
            .is_ok_and(|ts| ts.as_millisecond() > crate::now_ms())
    {
        return Ok(unsupported("refused"));
    }
    Ok(json!({
        "type": "credential", "environmentId": link.environment_id, "label": link.label,
        "urls": verified.origins, "credential": reply.credential, "expiresAt": reply.expires_at,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerInput {
    thread_id: String,
    turn_item_id: String,
    answer: Answer,
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum Answer {
    Decline,
    UseExisting {
        environment_id: String,
    },
    Link {
        environment_id: Option<String>,
        label: Option<String>,
        urls: Vec<String>,
        access: PeerAccess,
        pairing_code: String,
    },
}

fn request_rpc(reason: &str, message: &str) -> RpcError {
    RpcError {
        code: format!("peer_request:{reason}"),
        message: json!({"message": message}).to_string(),
    }
}

fn linked_outcome(link: PublicLink) -> (PeerLinkRequestStatus, Value) {
    (
        PeerLinkRequestStatus::Linked,
        json!({
            "linkStatus": "linked", "linkedEnvironmentId": link.environment_id,
            "linkedLabel": link.label, "linkedAccess": link.access,
        }),
    )
}

fn failed_outcome(message: &str) -> (PeerLinkRequestStatus, Value) {
    (
        PeerLinkRequestStatus::Failed,
        json!({"linkStatus": "failed", "failure": message}),
    )
}

async fn answer_request(state: &Arc<DaemonState>, input: AnswerInput) -> Result<Value, RpcError> {
    let not_found = || request_rpc("not_found", "This link request no longer exists.");
    let already_answered = || {
        request_rpc(
            "already_answered",
            "This link request was already answered.",
        )
    };
    let record_failed = || request_rpc("record_failed", "Could not update the link request.");
    let Some(id) = input.turn_item_id.strip_prefix(CARD_PREFIX) else {
        return Err(not_found());
    };
    if !Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id) {
        return Err(not_found());
    }
    match state.store.get_peer_link_request(id).await {
        Ok(Some(record)) if record.thread_id == input.thread_id => {
            if record.status != PeerLinkRequestStatus::Pending {
                return Err(already_answered());
            }
        }
        Ok(_) => return Err(not_found()),
        Err(_) => {
            return Err(request_rpc(
                "load_failed",
                "Could not load the link request.",
            ));
        }
    };
    match state
        .store
        .claim_peer_link_request(id, &input.thread_id)
        .await
    {
        Ok(true) => {}
        Ok(false) => return Err(already_answered()),
        Err(_) => return Err(record_failed()),
    }
    let (status, content) = match input.answer {
        Answer::Decline => (
            PeerLinkRequestStatus::Declined,
            json!({"linkStatus": "declined"}),
        ),
        Answer::UseExisting { environment_id } => {
            match load_link(state, &environment_id)
                .await
                .and_then(active)
                .and_then(|record| public_link(&record))
            {
                Ok(link) => linked_outcome(link),
                Err(err) => failed_outcome(err.message),
            }
        }
        Answer::Link {
            environment_id,
            label,
            urls,
            access,
            pairing_code,
        } => {
            let mut urls = urls.into_iter();
            match urls.next() {
                Some(url) => match link(
                    state,
                    LinkInput {
                        url,
                        alternate_urls: urls.collect(),
                        pairing_code,
                        access,
                        expected_environment_id: environment_id,
                        expected_label: label,
                    },
                )
                .await
                {
                    Ok(link) => linked_outcome(link),
                    Err(err) => {
                        let message = serde_json::from_str::<Value>(&err.message).ok();
                        let message = message
                            .as_ref()
                            .and_then(|v| v.get("message"))
                            .and_then(Value::as_str);
                        failed_outcome(message.map_or(PAIRING_REJECTED.message, |text| text))
                    }
                },
                None => failed_outcome("Supply an address for the linked environment."),
            }
        }
    };
    match state
        .store
        .finish_peer_link_request(id, status, Some(content))
        .await
    {
        Ok(true) => Ok(Value::Null),
        _ => Err(record_failed()),
    }
}

/// Returns whether a user-input ID belongs to an independently claimed peer-link card.
pub(crate) fn is_link_card_id(id: &str) -> bool {
    id.starts_with(CARD_PREFIX)
}

/// Records a local agent's request without transacting or accepting any pairing credential.
pub(crate) async fn request_link(
    state: &DaemonState,
    thread_id: &str,
    turn_id: Option<&str>,
    reason: &str,
    mut schema: serde_json::Map<String, Value>,
) -> Result<Value, PeerLinkFailure> {
    if let Some(url) = schema.get("url").and_then(Value::as_str) {
        let origin = match normalize_origin(url) {
            Ok(origin) => origin,
            Err(err) => return Err(err),
        };
        schema.insert("url".to_string(), json!(origin));
    }
    schema.insert("kind".to_string(), json!(LINK_REQUEST_KIND));
    schema.insert("reason".to_string(), json!(reason));
    let id = Uuid::new_v4().to_string();
    match state
        .store
        .insert_peer_link_request(&id, thread_id, turn_id, reason, Value::Object(schema))
        .await
    {
        Ok(()) => Ok(
            json!({"threadId": thread_id, "turnItemId": format!("{CARD_PREFIX}{id}"), "status": "pending"}),
        ),
        Err(_) => Err(failure("storage", "Could not record the link request.")),
    }
}

fn with_query(origin: &str, path: &str, pairs: &[(&str, &str)]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.extend_pairs(pairs);
    format!("{origin}{path}?{}", query.finish())
}

const THREAD_STREAM: &str = "/api/links/thread/stream";
const THREAD_HISTORY: &str = "/api/links/thread/history";
const THREAD_ITEM: &str = "/api/links/thread/item";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnvironmentInput {
    environment_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairLinkInput {
    environment_id: String,
    access: PeerAccess,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadInput {
    environment_id: String,
    thread_id: String,
    cursor: Option<String>,
    item_id: Option<String>,
    subscription_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnsubscribeInput {
    subscription_id: String,
}

async fn thread_request(
    state: &DaemonState,
    input: &ThreadInput,
    path: &str,
    key: &str,
    extra: Option<&str>,
) -> Result<Value, RpcError> {
    let record = match load_link(state, &input.environment_id).await {
        Ok(record) => record,
        Err(err) => return Err(err.thread_rpc(None)),
    };
    let label = Some(record.label.as_str());
    if record.expires_at_ms <= crate::now_ms() {
        return Err(EXPIRED.thread_rpc(label));
    }
    let Some(extra) = extra else {
        return Err(invalid_params());
    };
    let verified = match verified_link(state, &record).await {
        Ok(verified) => verified,
        Err(err) => return Err(err.thread_rpc(label)),
    };
    let client = match state.peer_links.client() {
        Ok(client) => client,
        Err(err) => return Err(err.thread_rpc(label)),
    };
    for origin in verified.origins {
        let url = with_query(
            &origin,
            path,
            &[("threadId", input.thread_id.as_str()), (key, extra)],
        );
        let result = match send(
            client
                .get(url)
                .bearer_auth(&record.bearer_token)
                .timeout(REQUEST_TIMEOUT),
        )
        .await
        {
            Ok(response) if response.status().is_success() => read_json::<Value>(response).await,
            Ok(response) => Err(http_failure(response.status())),
            Err(err) => Err(err),
        };
        match result {
            Err(err) if err.reason == "unreachable" => {}
            other => return other.map_err(|err| err.thread_rpc(label)),
        }
    }
    Err(UNREACHABLE.thread_rpc(label))
}

fn invalid_params() -> RpcError {
    RpcError {
        code: "invalid_params".to_string(),
        message: "Invalid peer link parameters".to_string(),
    }
}

fn params<T: DeserializeOwned>(value: Value) -> Result<T, RpcError> {
    serde_json::from_value(value).map_err(|_| invalid_params())
}

fn peer_topic(subscription_id: &str) -> Result<String, RpcError> {
    if subscription_id.is_empty()
        || subscription_id.len() > 128
        || subscription_id.chars().any(char::is_whitespace)
    {
        return Err(invalid_params());
    }
    Ok(format!("peer-thread:{subscription_id}"))
}

/// Dispatches the public peer-link RPCs and the connection-scoped unsubscribe operation.
pub(crate) async fn dispatch(
    state: &Arc<DaemonState>,
    auth: &AuthContext,
    method: &str,
    value: Value,
    subscriptions: &ConnectionSubscriptions,
    seq: u64,
) -> Result<Value, RpcError> {
    match method {
        "peerLinks.list" | "peerLinks.names" => list(state, method == "peerLinks.names")
            .await
            .map_err(|err| err.link_rpc(None)),
        "peerLinks.link" => match params(value) {
            Ok(input) => link(state, input)
                .await
                .and_then(|link| serde_json::to_value(link).map_err(|_| STORAGE.link_rpc(None))),
            Err(err) => Err(err),
        },
        "peerLinks.unlink" => match params::<EnvironmentInput>(value) {
            Ok(input) => unlink(state, &input.environment_id).await,
            Err(err) => Err(err),
        },
        "peerLinks.answerRequest" => match params(value) {
            Ok(input) => answer_request(state, input).await,
            Err(err) => Err(err),
        },
        "peerLinks.threadHistoryPage" | "peerLinks.threadItem" => {
            let input: ThreadInput = match params(value) {
                Ok(input) => input,
                Err(err) => return Err(err),
            };
            if method == "peerLinks.threadHistoryPage" {
                thread_request(
                    state,
                    &input,
                    THREAD_HISTORY,
                    "cursor",
                    input.cursor.as_deref(),
                )
                .await
            } else {
                thread_request(
                    state,
                    &input,
                    THREAD_ITEM,
                    "itemId",
                    input.item_id.as_deref(),
                )
                .await
            }
        }
        "peerLinks.pairClient" => match params::<EnvironmentInput>(value) {
            Ok(input) => pair_through(state, auth, &input.environment_id, None).await,
            Err(err) => Err(err),
        },
        "peerLinks.pairLink" => match params::<PairLinkInput>(value) {
            Ok(input) => pair_through(state, auth, &input.environment_id, Some(input.access)).await,
            Err(err) => Err(err),
        },
        "peerLinks.unsubscribeThread" => match params::<UnsubscribeInput>(value)
            .and_then(|input| peer_topic(&input.subscription_id))
        {
            Ok(topic) => Ok(json!({"unsubscribed": subscriptions.remove_topic_task(&topic, seq)})),
            Err(err) => Err(err),
        },
        _ => Err(RpcError {
            code: "unknown_method".to_string(),
            message: "Unknown peer link method".to_string(),
        }),
    }
}

struct Sse {
    response: Response,
    chunk: Bytes,
}

impl Sse {
    async fn line(&mut self) -> Result<Vec<u8>, PeerLinkFailure> {
        let mut line = Vec::new();
        loop {
            if self.chunk.is_empty() {
                self.chunk = match timeout(STREAM_IDLE_TIMEOUT, self.response.chunk()).await {
                    Ok(Ok(Some(chunk))) => chunk,
                    _ => return Err(UNREACHABLE),
                };
            }
            let newline = self.chunk.iter().position(|byte| *byte == b'\n');
            let len = newline.map_or(self.chunk.len(), |pos| pos.saturating_add(1));
            if line.len().saturating_add(len) > MAX_JSON_BYTES.saturating_add(8) {
                return Err(RESPONSE_TOO_LARGE);
            }
            line.extend_from_slice(&self.chunk.split_to(len));
            if newline.is_some() {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(line);
            }
        }
    }

    async fn event(&mut self) -> Result<(String, Vec<u8>), PeerLinkFailure> {
        let mut event = String::new();
        let mut data = Vec::new();
        loop {
            let line = match self.line().await {
                Ok(line) => line,
                Err(err) => return Err(err),
            };
            if line.is_empty() && !data.is_empty() {
                return Ok((event, data));
            }
            if line.is_empty() {
                event.clear();
            } else if let Some(name) = line.strip_prefix(b"event:") {
                let name = name.strip_prefix(b" ").map_or(name, |name| name);
                if name.len() > 32 {
                    return Err(INVALID_RESPONSE);
                }
                event = match std::str::from_utf8(name) {
                    Ok(name) => name.to_string(),
                    Err(_) => return Err(INVALID_RESPONSE),
                };
            } else if let Some(chunk) = line.strip_prefix(b"data:") {
                let chunk = chunk.strip_prefix(b" ").map_or(chunk, |chunk| chunk);
                if !data.is_empty() {
                    data.push(b'\n');
                }
                if data.len().saturating_add(chunk.len()) > MAX_JSON_BYTES {
                    return Err(RESPONSE_TOO_LARGE);
                }
                data.extend_from_slice(chunk);
            }
        }
    }
}

fn event_json<T: DeserializeOwned>(data: &[u8]) -> Result<T, PeerLinkFailure> {
    serde_json::from_slice(data).map_err(|_| INVALID_RESPONSE)
}

fn stream_error(data: &[u8]) -> PeerLinkFailure {
    match event_json::<Value>(data) {
        Ok(value) if value.get("reason").and_then(Value::as_str) == Some("rejected") => REJECTED,
        _ => INVALID_RESPONSE,
    }
}

async fn open_stream_at(
    client: &Client,
    origin: &str,
    record: &PeerLinkRecord,
    thread_id: &str,
) -> Result<(Sse, ThreadSubscribeResult), PeerLinkFailure> {
    let url = with_query(origin, THREAD_STREAM, &[("threadId", thread_id)]);
    let response = match send(
        client
            .get(url)
            .header(header::ACCEPT, "text/event-stream")
            .bearer_auth(&record.bearer_token),
    )
    .await
    {
        Ok(response) if response.status().is_success() => response,
        Ok(response) => return Err(http_failure(response.status())),
        Err(err) => return Err(err),
    };
    if !response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|content_type| content_type.eq_ignore_ascii_case("text/event-stream"))
        })
    {
        return Err(INVALID_RESPONSE);
    }
    let mut sse = Sse {
        response,
        chunk: Bytes::new(),
    };
    match sse.event().await {
        Ok((event, data)) if event == "snapshot" => {
            match event_json::<ThreadSubscribeResult>(&data) {
                Ok(snapshot) if snapshot.thread.id == thread_id => Ok((sse, snapshot)),
                _ => Err(INVALID_RESPONSE),
            }
        }
        Ok((event, data)) if event == "error" => Err(stream_error(&data)),
        Ok(_) => Err(INVALID_RESPONSE),
        Err(err) => Err(err),
    }
}

async fn open_stream(
    state: &DaemonState,
    record: &PeerLinkRecord,
    thread_id: &str,
) -> Result<(Sse, ThreadSubscribeResult), PeerLinkFailure> {
    let verified = match verified_link(state, record).await {
        Ok(verified) => verified,
        Err(err) => return Err(err),
    };
    let client = match state.peer_links.client() {
        Ok(client) => client,
        Err(err) => return Err(err),
    };
    for origin in verified.origins {
        match timeout(
            REQUEST_TIMEOUT,
            open_stream_at(client, &origin, record, thread_id),
        )
        .await
        {
            Err(_) => {}
            Ok(Err(err)) if err.reason == "unreachable" => {}
            Ok(result) => return result,
        }
    }
    Err(UNREACHABLE)
}

async fn generation_ended(
    state: &DaemonState,
    record: &PeerLinkRecord,
    mut changed: watch::Receiver<()>,
) {
    let expiry_ms = record.expires_at_ms.saturating_sub(crate::now_ms()).max(0);
    let expiry = sleep(Duration::from_millis(expiry_ms.unsigned_abs()));
    tokio::pin!(expiry);
    loop {
        tokio::select! {
            biased;
            _ = &mut expiry => return,
            result = changed.changed() => {
                if result.is_err() {
                    return;
                }
                match load_link(state, &record.environment_id).await {
                    Ok(current) if current.issuer_session_id == record.issuer_session_id => {}
                    _ => return,
                }
            }
        }
    }
}

async fn push_topic(reply: &mpsc::WeakSender<WsOutbound>, topic: &str, payload: Value) -> bool {
    let Some(reply) = reply.upgrade() else {
        return false;
    };
    reply
        .send(WsOutbound::text(
            kingscode_protocol::ServerFrame::TopicEvent {
                topic: topic.to_string(),
                payload,
            },
        ))
        .await
        .is_ok()
}

async fn forward_stream(
    state: &DaemonState,
    record: &PeerLinkRecord,
    thread_id: &str,
    mut sse: Sse,
    reply: &mpsc::WeakSender<WsOutbound>,
    topic: &str,
) -> Option<PeerLinkFailure> {
    loop {
        let (event, data) = match sse.event().await {
            Ok(event) => event,
            Err(err) => return Some(err),
        };
        let payload = match event.as_str() {
            "durable" => event_json::<ThreadEventRecord>(&data)
                .map(|record| json!({"kind": "durable", "record": record})),
            "delta" => event_json::<EphemeralDelta>(&data)
                .map(|delta| json!({"kind": "delta", "delta": delta})),
            "resync" => {
                if !event_json::<Value>(&data)
                    .is_ok_and(|value| value.get("lastSeq").and_then(Value::as_u64).is_some())
                {
                    return Some(INVALID_RESPONSE);
                }
                // A fresh bounded snapshot repairs a gap without leaving the adapter unsynchronized.
                match open_stream(state, record, thread_id).await {
                    Ok((new_sse, snapshot)) => {
                        sse = new_sse;
                        Ok(json!({"kind": "snapshot", "snapshot": snapshot}))
                    }
                    Err(err) => Err(err),
                }
            }
            "error" => return Some(stream_error(&data)),
            _ => return Some(INVALID_RESPONSE),
        };
        match payload {
            Ok(payload) => {
                if !push_topic(reply, topic, payload).await {
                    return None;
                }
            }
            Err(err) => return Some(err),
        }
    }
}

/// Opens the stream inside its connection's cancellable topic task before returning the snapshot.
pub(crate) async fn subscribe(
    state: &Arc<DaemonState>,
    value: Value,
    reply: &mpsc::WeakSender<WsOutbound>,
    subscriptions: &ConnectionSubscriptions,
    seq: u64,
    response_gate: Option<oneshot::Receiver<()>>,
) -> Result<Value, RpcError> {
    let input: ThreadInput = match params(value) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let topic = match input.subscription_id.as_deref().map(peer_topic) {
        Some(Ok(topic)) => topic,
        _ => return Err(invalid_params()),
    };
    let topic_for_task = topic.clone();
    let state = Arc::clone(state);
    let reply = reply.clone();
    let (initial, ready) = oneshot::channel();
    let task = tokio::spawn(async move {
        // Install first so a removal racing with the initial DB read cannot go unnoticed.
        let changed = state.peer_links.changed.subscribe();
        let record = match load_link(&state, &input.environment_id).await {
            Ok(record) => record,
            Err(err) => {
                let _ = initial.send(Err(err.thread_rpc(None)));
                return;
            }
        };
        let label = Some(record.label.as_str());
        if record.expires_at_ms <= crate::now_ms() {
            let _ = initial.send(Err(EXPIRED.thread_rpc(label)));
            return;
        }
        let ended = generation_ended(&state, &record, changed);
        tokio::pin!(ended);
        let opened = tokio::select! {
            biased;
            _ = &mut ended => {
                let _ = initial.send(Err(REJECTED.thread_rpc(label)));
                return;
            }
            result = open_stream(&state, &record, &input.thread_id) => result,
        };
        let sse = match opened {
            Ok((sse, snapshot)) => {
                if initial.send(Ok(json!({"snapshot": snapshot}))).is_err() {
                    return;
                }
                sse
            }
            Err(err) => {
                let _ = initial.send(Err(err.thread_rpc(label)));
                return;
            }
        };
        if let Some(gate) = response_gate
            && gate.await.is_err()
        {
            return;
        }
        let terminal = tokio::select! {
            biased;
            _ = &mut ended => Some(REJECTED),
            result = forward_stream(&state, &record, &input.thread_id, sse, &reply, &topic_for_task) => result,
        };
        if let Some(err) = terminal {
            let _ = push_topic(
                &reply,
                &topic_for_task,
                json!({"kind": "error", "error": err.thread_error(label)}),
            )
            .await;
        }
    });
    subscriptions.set_topic_task(&topic, task, seq);
    match ready.await {
        Ok(result) => result,
        Err(_) => Err(REJECTED.thread_rpc(None)),
    }
}

#[cfg(test)]
mod peer_identity_tests {
    use super::*;

    #[test]
    fn canonical_host_for_peer_identity() {
        for (origin, expected) in [
            ("http://localhost:80", "localhost"),
            ("https://EXAMPLE.com:443", "example.com"),
            ("https://example.com:8443", "example.com:8443"),
            ("http://[0:0:0:0:0:0:0:1]:80", "[::1]"),
            ("http://[::1]:3773", "[::1]:3773"),
        ] {
            let Ok(url) = Url::parse(origin) else {
                panic!("parse test URL");
            };
            assert_eq!(request_host(&url).as_deref(), Some(expected));
        }
    }

    async fn echo_host(headers: axum::http::HeaderMap) -> String {
        match headers
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
        {
            Some(host) => host.to_string(),
            None => String::new(),
        }
    }

    #[tokio::test]
    async fn peer_identity_host_matches_reqwest_on_the_wire() {
        let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(err) => panic!("bind test listener: {err}"),
        };
        let Ok(addr) = listener.local_addr() else {
            panic!("read test listener address");
        };
        let server = tokio::spawn(async move {
            let app = axum::Router::new().route("/", axum::routing::get(echo_host));
            let _ = axum::serve(listener, app).await;
        });
        // Override resolution to exercise the default-port form without binding port 80.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let Ok(client) = Client::builder()
            .no_proxy()
            .resolve("localhost", addr)
            .build()
        else {
            panic!("build test client");
        };
        for origin in ["http://localhost:80".to_string(), format!("http://{addr}")] {
            let Ok(url) = Url::parse(&origin) else {
                panic!("parse test URL");
            };
            let response = match client
                .get(url.clone())
                .timeout(DESCRIPTOR_TIMEOUT)
                .send()
                .await
            {
                Ok(response) => response,
                Err(err) => panic!("send test request: {err}"),
            };
            let Ok(host) = response.text().await else {
                panic!("read echoed Host header");
            };
            assert_eq!(request_host(&url).as_deref(), Some(host.as_str()));
        }
        server.abort();
    }
}
