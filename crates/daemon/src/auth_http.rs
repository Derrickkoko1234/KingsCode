//! HTTP endpoints for remote-control authentication, OAuth token exchange,
//! browser cookie sessions, WebSocket ticket minting, and pairing/client management.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::body::to_bytes;
use axum::extract::{ConnectInfo, Path as AxumPath, Request, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use kingscode_core::{
    AuthPairingTokenRecord, CoreError, NewAuthClient, NewAuthPairingToken, NewPushTokenRegistration,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::DaemonState;
use crate::auth::{
    ACCESS_TOKEN_TTL_MS, ACCESS_TOKEN_TTL_SECS, AuthAccessChangeKind, AuthContext, AuthResolution,
    MEDIA_TICKET_TTL_MS, PAIRING_TOKEN_TTL_MS, PairingAttempt, SESSION_COOKIE_NAME, WsTicketUse,
    auth_invalid_response, constant_time_eq, format_client_sessions_json, generate_pairing_code,
    generate_random_hex_256, iso_utc_from_ms, legacy_scopes_for, normalize_pairing_code,
    parse_stored_scopes, resolve_request_auth, serialize_stored_scopes, sha256_hex,
};
use crate::auth_scope::{AuthScope, format_scope_list, parse_scope_list};
pub use crate::peer_access::PeerAccess;
use crate::peer_access::{PeerAuthError, PeerGrant, PeerWorkspace, authenticate_peer};

const MAX_AUTH_BODY_BYTES: usize = 64 * 1024;
const MIN_PAIRING_TTL_MS: i64 = 60 * 1_000;
const MAX_PAIRING_TTL_MS: i64 = 24 * 60 * 60 * 1_000;
const AUTH_TOKEN_EXCHANGE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const AUTH_ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";
const AUTH_ENVIRONMENT_BOOTSTRAP_TOKEN_TYPE: &str =
    "urn:t3:params:oauth:token-type:environment-bootstrap";

fn request_invalid_response(reason: &'static str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "_tag": "EnvironmentRequestInvalidError",
            "code": "invalid_request",
            "reason": reason,
            "traceId": Uuid::new_v4().to_string(),
        })),
    )
        .into_response()
}

fn operation_forbidden_response(reason: &'static str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "_tag": "EnvironmentOperationForbiddenError",
            "code": "operation_forbidden",
            "reason": reason,
            "traceId": Uuid::new_v4().to_string(),
        })),
    )
        .into_response()
}

fn rate_limited_response(retry_after_seconds: u64) -> Response {
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(json!({
            "_tag": "EnvironmentRateLimitedError",
            "code": "rate_limited",
            "retryAfterSeconds": retry_after_seconds,
            "message": "Too many failed pairing attempts. Try again later.",
            "traceId": Uuid::new_v4().to_string(),
        })),
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(&retry_after_seconds.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

fn internal_error_response(reason: &'static str, detail: Option<String>) -> Response {
    let mut object = serde_json::Map::new();
    object.insert("_tag".to_string(), json!("EnvironmentInternalError"));
    object.insert("code".to_string(), json!("internal_error"));
    object.insert("reason".to_string(), json!(reason));
    if let Some(text) = detail {
        object.insert("detail".to_string(), json!(text));
    }
    object.insert("traceId".to_string(), json!(Uuid::new_v4().to_string()));
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(Value::Object(object)),
    )
        .into_response()
}

fn peer_ip_key(extensions: &Extensions) -> String {
    match extensions.get::<ConnectInfo<SocketAddr>>() {
        Some(ConnectInfo(addr)) => addr.ip().to_string(),
        None => "unknown".to_string(),
    }
}

fn is_https_request(headers: &HeaderMap, uri: &Uri, extensions: &Extensions) -> bool {
    if uri
        .scheme_str()
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https"))
    {
        return true;
    }
    // A page loaded over HTTPS (including Tailscale Serve) sends an HTTPS Origin.
    if headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|origin| origin.trim().to_ascii_lowercase().starts_with("https://"))
    {
        return true;
    }
    // Only trust `X-Forwarded-Proto` from a loopback proxy such as Tailscale Serve; otherwise a
    // plain-http LAN peer could talk us into a Secure cookie the browser will drop.
    let from_loopback_peer = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(addr)| addr.ip().is_loopback());
    if !from_loopback_peer {
        return false;
    }
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .is_some_and(|first| first.trim().eq_ignore_ascii_case("https"))
}

fn build_session_cookie_header(raw_token: &str, max_age_secs: i64, is_https: bool) -> String {
    let secure_attr = if is_https { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE_NAME}={raw_token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age_secs}{secure_attr}"
    )
}

fn server_auth_descriptor(state: &DaemonState) -> Value {
    let policy = if state.machine_kind == "desktop" {
        "desktop-managed-local"
    } else {
        "remote-reachable"
    };
    json!({
        "policy": policy,
        "bootstrapMethods": ["desktop-bootstrap", "one-time-token"],
        "sessionMethods": ["bearer-access-token", "browser-session-cookie"],
        "sessionCookieName": SESSION_COOKIE_NAME,
        "serverUpdateScope": AuthScope::EnvironmentMaintain.as_str(),
    })
}

fn map_client_surface(client_device_type: Option<&str>) -> &'static str {
    match client_device_type {
        Some("desktop") => "desktop",
        Some("ios" | "android") => "mobile-app",
        Some("mobile" | "tablet") => "mobile-web",
        Some("bot") => "cli",
        _ => "web",
    }
}

async fn read_body_bytes(
    request: Request,
) -> Result<(HeaderMap, Uri, Extensions, Vec<u8>), Box<Response>> {
    let (parts, body) = request.into_parts();
    let bytes = match to_bytes(body, MAX_AUTH_BODY_BYTES).await {
        Ok(bytes) => bytes.to_vec(),
        Err(_) => return Err(Box::new(request_invalid_response("invalid_command"))),
    };
    Ok((parts.headers, parts.uri, parts.extensions, bytes))
}

#[derive(Default, Deserialize)]
struct TokenExchangeBody {
    grant_type: Option<String>,
    subject_token: Option<String>,
    subject_token_type: Option<String>,
    requested_token_type: Option<String>,
    #[serde(default)]
    scope: ExchangeScope,
    peer_environment_id: Option<String>,
    expected_environment_id: Option<String>,
    peer_access: Option<String>,
    client_label: Option<String>,
    client_device_type: Option<String>,
    #[allow(dead_code)]
    client_os: Option<String>,
}

#[derive(Default)]
enum ExchangeScope {
    #[default]
    Omitted,
    Present(Option<String>),
}

impl ExchangeScope {
    fn as_deref(&self) -> Option<&str> {
        match self {
            Self::Omitted => None,
            Self::Present(value) => value.as_deref(),
        }
    }
}

impl<'de> Deserialize<'de> for ExchangeScope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::<String>::deserialize(deserializer).map(Self::Present)
    }
}

fn parse_token_exchange_body(headers: &HeaderMap, bytes: &[u8]) -> Result<TokenExchangeBody, ()> {
    let is_json_content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));

    if is_json_content_type {
        return serde_json::from_slice(bytes).map_err(|_| ());
    }

    let mut body = TokenExchangeBody::default();
    let mut saw_any = false;
    for (key, value) in url::form_urlencoded::parse(bytes) {
        saw_any = true;
        match key.as_ref() {
            "grant_type" => body.grant_type = Some(value.into_owned()),
            "subject_token" => body.subject_token = Some(value.into_owned()),
            "subject_token_type" => body.subject_token_type = Some(value.into_owned()),
            "requested_token_type" => body.requested_token_type = Some(value.into_owned()),
            "scope" => body.scope = ExchangeScope::Present(Some(value.into_owned())),
            "peer_environment_id" => body.peer_environment_id = Some(value.into_owned()),
            "expected_environment_id" => body.expected_environment_id = Some(value.into_owned()),
            "peer_access" => body.peer_access = Some(value.into_owned()),
            "client_label" => body.client_label = Some(value.into_owned()),
            "client_device_type" => body.client_device_type = Some(value.into_owned()),
            "client_os" => body.client_os = Some(value.into_owned()),
            _ => {}
        }
    }

    // Fallback to JSON if a caller omitted `Content-Type: application/json` but sent JSON.
    let trimmed = bytes
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace());
    if (!saw_any || body.grant_type.is_none())
        && trimmed == Some(b'{')
        && let Ok(parsed) = serde_json::from_slice::<TokenExchangeBody>(bytes)
    {
        return Ok(parsed);
    }

    Ok(body)
}

#[derive(Deserialize)]
struct BrowserSessionBody {
    credential: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegisterPushTokenBody {
    platform: String,
    token: String,
    label: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UnregisterPushTokenBody {
    platform: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegisterLiveActivityBody {
    thread_id: String,
    activity_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UnregisterLiveActivityBody {
    thread_id: String,
}

fn is_valid_apns_token(token: &str) -> bool {
    (32..=512).contains(&token.len())
        && token.len().is_multiple_of(2)
        && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_push_registration(
    input: RegisterPushTokenBody,
) -> Result<(String, String, Option<String>), &'static str> {
    let token = &input.token;
    // APNs tokens are variable-length bytes encoded as hex. FCM tokens are opaque ASCII.
    let valid_token = match input.platform.as_str() {
        "apns" => is_valid_apns_token(token),
        "fcm" => {
            (16..=4096).contains(&token.len())
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
        }
        _ => return Err("invalid_push_platform"),
    };
    if !valid_token {
        return Err("invalid_push_token");
    }
    let label = match input.label {
        Some(value) => {
            let value = value.trim();
            if value.is_empty()
                || value.chars().count() > 120
                || value.chars().any(char::is_control)
            {
                return Err("invalid_push_label");
            }
            Some(value.to_string())
        }
        None => None,
    };
    Ok((input.platform, input.token, label))
}

/// Request parameters for minting a one-time pairing credential.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePairingTokenInput {
    pub label: Option<String>,
    pub scopes: Option<Vec<String>>,
    pub access: Option<String>,
    pub purpose: Option<String>,
    pub ttl_ms: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreatePeerGrantInput {
    project_ids: Option<Vec<String>>,
    #[serde(default)]
    workspace: PeerWorkspace,
    #[serde(default)]
    allow_client_pairing: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreatePairingTokenRequest {
    #[serde(flatten)]
    input: CreatePairingTokenInput,
    peer_grant: Option<CreatePeerGrantInput>,
}

/// Result of minting a one-time pairing credential.
#[derive(Clone)]
pub struct CreatedPairingToken {
    pub id: String,
    pub credential: String,
    pub label: Option<String>,
    pub expires_at_ms: i64,
    pub expires_at: String,
    pub purpose: Option<&'static str>,
    pub access: Option<String>,
}

impl std::fmt::Debug for CreatedPairingToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CreatedPairingToken")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// Errors returned when creating a pairing token.
#[derive(Debug, Clone)]
pub enum CreatePairingTokenError {
    InvalidRequest(&'static str),
    Internal(&'static str),
}

/// Resolves an optional pairing TTL in milliseconds, clamping supplied values to `[1 min, 24 h]`.
pub fn resolve_pairing_ttl_ms(ttl_ms: Option<i64>) -> i64 {
    match ttl_ms {
        Some(raw) => raw.clamp(MIN_PAIRING_TTL_MS, MAX_PAIRING_TTL_MS),
        None => PAIRING_TOKEN_TTL_MS,
    }
}

#[derive(Debug, Deserialize)]
struct RevokePairingLinkBody {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeClientSessionBody {
    session_id: String,
}

/// `GET /api/auth/session` — returns the daemon's auth descriptor and, if the caller
/// presents a valid Bearer token or `kingscode_session` cookie, the caller's scopes and session.
pub async fn session_handler(State(state): State<Arc<DaemonState>>, request: Request) -> Response {
    let auth_descriptor = server_auth_descriptor(&state);
    match resolve_request_auth(&state, request.headers()).await {
        AuthResolution::Authenticated(ctx) => {
            let scopes = legacy_scopes_for(&ctx.scopes);
            let mut body = serde_json::Map::new();
            body.insert("authenticated".to_string(), json!(true));
            body.insert("auth".to_string(), auth_descriptor);
            body.insert("scopes".to_string(), json!(scopes));
            body.insert("permissions".to_string(), json!(ctx.scopes));
            body.insert(
                "sessionMethod".to_string(),
                json!(ctx.session_method().as_str()),
            );
            if let Some(client_id) = ctx.client_id() {
                body.insert("sessionId".to_string(), json!(client_id));
            }
            if let Some(expires_at_ms) = ctx.expires_at_ms {
                body.insert(
                    "expiresAt".to_string(),
                    json!(iso_utc_from_ms(expires_at_ms)),
                );
            }
            (StatusCode::OK, Json(Value::Object(body))).into_response()
        }
        AuthResolution::MissingCredential | AuthResolution::InvalidCredential => (
            StatusCode::OK,
            Json(json!({
                "authenticated": false,
                "auth": auth_descriptor,
            })),
        )
            .into_response(),
    }
}

/// `POST /oauth/token` — exchanges a one-time pairing code (`environment-bootstrap`) for a
/// persistent scoped Bearer access token. Rejects DPoP and access-token renewal requests.
pub async fn oauth_token_handler(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let (headers, _uri, extensions, bytes) = match read_body_bytes(request).await {
        Ok(parts) => parts,
        Err(resp) => return *resp,
    };

    if headers.contains_key("dpop") {
        return request_invalid_response("invalid_command");
    }

    let body = match parse_token_exchange_body(&headers, &bytes) {
        Ok(parsed) => parsed,
        Err(()) => return request_invalid_response("invalid_command"),
    };

    if body.grant_type.as_deref() != Some(AUTH_TOKEN_EXCHANGE_GRANT_TYPE) {
        return request_invalid_response("invalid_command");
    }
    if body.requested_token_type.as_deref() != Some(AUTH_ACCESS_TOKEN_TYPE) {
        return request_invalid_response("invalid_command");
    }
    match body.subject_token_type.as_deref() {
        Some(AUTH_ENVIRONMENT_BOOTSTRAP_TOKEN_TYPE) => {}
        // DPoP / access-token self-renewal is intentionally unsupported on KingsCode.
        Some(AUTH_ACCESS_TOKEN_TYPE) | Some(_) | None => {
            return request_invalid_response("invalid_command");
        }
    }

    let raw_subject_token = match body
        .subject_token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(token) => token,
        None => return auth_invalid_response("missing_credential"),
    };

    let requested_scopes = match body
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw_scope) => {
            let parsed = parse_scope_list([raw_scope]);
            if parsed.is_empty() {
                return request_invalid_response("invalid_scope");
            }
            Some(parsed)
        }
        None => None,
    };

    let peer_key = peer_ip_key(&extensions);
    let now_ms = crate::now_ms();
    let mut attempt = match state.auth.reserve_pairing_attempt(peer_key, now_ms) {
        Ok(attempt) => attempt,
        Err(retry_after_secs) => return rate_limited_response(retry_after_secs),
    };

    let normalized_code = normalize_pairing_code(raw_subject_token);
    let code_hash = sha256_hex(&normalized_code);

    // Check pairing token and scope intersection before atomically consuming so a bad scope
    // request does not burn a valid one-time pairing code.
    let candidate = match state
        .store
        .find_active_auth_pairing_token_by_hash(&code_hash, now_ms)
        .await
    {
        Ok(Some(record)) if constant_time_eq(&record.token_hash, &code_hash) => record,
        Ok(_) => {
            attempt.fail(crate::now_ms());
            return auth_invalid_response("invalid_credential");
        }
        Err(_) => return internal_error_response("bootstrap_validation_failed", None),
    };

    if candidate.client_kind == "peer_link" {
        if headers.contains_key(header::ORIGIN) {
            return operation_forbidden_response("invalid_origin");
        }
        return redeem_peer_token(&state, &body, candidate, &code_hash, attempt).await;
    }
    if body.peer_environment_id.is_some()
        || body.expected_environment_id.is_some()
        || body.peer_access.is_some()
    {
        attempt.fail(crate::now_ms());
        return auth_invalid_response("invalid_credential");
    }

    let pairing_scopes = parse_stored_scopes(&candidate.scopes_json);
    let granted_scopes: Vec<AuthScope> = match requested_scopes {
        Some(requested) => {
            let intersection: Vec<AuthScope> = pairing_scopes
                .iter()
                .copied()
                .filter(|scope| requested.contains(scope))
                .collect();
            if intersection.is_empty() {
                return request_invalid_response("scope_not_granted");
            }
            intersection
        }
        None => pairing_scopes,
    };
    if granted_scopes.is_empty() {
        return request_invalid_response("scope_not_granted");
    }

    let raw_access_token = match generate_random_hex_256() {
        Ok(token) => token,
        Err(_) => return internal_error_response("access_token_issuance_failed", None),
    };
    let scopes_json = match serialize_stored_scopes(&granted_scopes) {
        Ok(json_str) => json_str,
        Err(_) => return internal_error_response("access_token_issuance_failed", None),
    };

    let client_id = Uuid::new_v4().to_string();
    let label = match body
        .client_label
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(label) => label.to_string(),
        None => {
            let pairing_label = candidate.label.trim();
            if pairing_label.is_empty() {
                "Remote client".to_string()
            } else {
                pairing_label.to_string()
            }
        }
    };
    let client_surface = map_client_surface(body.client_device_type.as_deref().map(str::trim));
    let expires_at_ms = now_ms.saturating_add(ACCESS_TOKEN_TTL_MS);

    let (consumed, client_record) = match state
        .store
        .redeem_pairing_token(
            &code_hash,
            crate::now_ms(),
            NewAuthClient {
                id: client_id,
                label,
                client_surface: client_surface.to_string(),
                token_hash: sha256_hex(&raw_access_token),
                scopes_json,
                peer_environment_id: None,
                mcp_access_json: None,
                created_at_ms: now_ms,
                expires_at_ms: Some(expires_at_ms),
            },
        )
        .await
    {
        Ok(Some(records)) => records,
        Ok(None) => {
            attempt.fail(crate::now_ms());
            return auth_invalid_response("invalid_credential");
        }
        Err(_) => return internal_error_response("access_token_issuance_failed", None),
    };

    attempt.succeed();
    if consumed.use_count >= consumed.max_uses {
        state
            .auth
            .publish_access_change(AuthAccessChangeKind::PairingLinkRemoved { id: consumed.id });
    }
    state
        .auth
        .publish_access_change(AuthAccessChangeKind::ClientUpserted {
            record: client_record,
            connected: false,
        });

    (
        StatusCode::OK,
        Json(json!({
            "access_token": raw_access_token,
            "issued_token_type": AUTH_ACCESS_TOKEN_TYPE,
            "token_type": "Bearer",
            "expires_in": ACCESS_TOKEN_TTL_SECS,
            "scope": format_scope_list(&granted_scopes),
        })),
    )
        .into_response()
}

async fn redeem_peer_token(
    state: &DaemonState,
    body: &TokenExchangeBody,
    candidate: AuthPairingTokenRecord,
    code_hash: &str,
    mut attempt: PairingAttempt<'_>,
) -> Response {
    let mut reject = || {
        attempt.fail(crate::now_ms());
        auth_invalid_response("invalid_credential")
    };
    if matches!(body.scope, ExchangeScope::Present(_)) {
        return request_invalid_response("invalid_scope");
    }
    let Some(peer_environment_id) = body.peer_environment_id.as_deref().filter(|id| {
        !id.is_empty() && id.trim() == *id && id.len() <= 128 && *id != state.environment_id
    }) else {
        return reject();
    };
    let Some(grant_json) = candidate.peer_access_json else {
        return reject();
    };
    let grant: PeerGrant = match serde_json::from_str(&grant_json) {
        Ok(grant) => grant,
        Err(_) => return reject(),
    };
    if body.expected_environment_id.as_deref() != Some(state.environment_id.as_str())
        || body.peer_access.as_deref().and_then(PeerAccess::parse) != Some(grant.access)
    {
        return reject();
    }

    let bearer = match generate_random_hex_256() {
        Ok(token) => token,
        Err(_) => return internal_error_response("access_token_issuance_failed", None),
    };
    let scopes = grant.access.scopes();
    let scopes_json = match serialize_stored_scopes(&scopes) {
        Ok(json) => json,
        Err(_) => return internal_error_response("access_token_issuance_failed", None),
    };
    let label = match body
        .client_label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
    {
        Some(label) => label.to_string(),
        None if !candidate.label.trim().is_empty() => candidate.label,
        None => "Linked environment".to_string(),
    };
    let session_id = Uuid::new_v4().to_string();
    let now_ms = crate::now_ms();
    let expires_at_ms = now_ms.saturating_add(ACCESS_TOKEN_TTL_MS);
    let (consumed, record) = match state
        .store
        .redeem_pairing_token(
            code_hash,
            now_ms,
            NewAuthClient {
                id: session_id.clone(),
                label,
                client_surface: "peer".to_string(),
                token_hash: sha256_hex(&bearer),
                scopes_json,
                peer_environment_id: Some(peer_environment_id.to_string()),
                mcp_access_json: Some(grant_json),
                created_at_ms: now_ms,
                expires_at_ms: Some(expires_at_ms),
            },
        )
        .await
    {
        Ok(Some(records)) => records,
        Ok(None) => return reject(),
        Err(_) => return internal_error_response("access_token_issuance_failed", None),
    };
    attempt.succeed();
    if consumed.use_count >= consumed.max_uses {
        state
            .auth
            .publish_access_change(AuthAccessChangeKind::PairingLinkRemoved { id: consumed.id });
    }
    state
        .auth
        .publish_access_change(AuthAccessChangeKind::ClientUpserted {
            record,
            connected: false,
        });
    let mut response = Json(json!({
        "access_token": bearer,
        "issued_token_type": AUTH_ACCESS_TOKEN_TYPE,
        "token_type": "Bearer",
        "expires_in": ACCESS_TOKEN_TTL_SECS,
        "scope": format_scope_list(&scopes),
        "session_id": session_id,
        "environment_id": state.environment_id,
        "expires_at_ms": expires_at_ms,
        "peer_grant": grant,
        "peerPublicKey": state.peer_identity.public_key(),
    }))
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `POST /api/auth/browser-session` — exchanges a one-time pairing code for an HttpOnly
/// `kingscode_session` cookie and returns `AuthBrowserSessionResult`.
pub async fn browser_session_handler(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let (headers, uri, extensions, bytes) = match read_body_bytes(request).await {
        Ok(parts) => parts,
        Err(resp) => return *resp,
    };

    let body: BrowserSessionBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => return auth_invalid_response("missing_credential"),
    };
    let trimmed_credential = body.credential.trim();
    if trimmed_credential.is_empty() {
        return auth_invalid_response("missing_credential");
    }

    let peer_key = peer_ip_key(&extensions);
    let now_ms = crate::now_ms();
    let mut attempt = match state.auth.reserve_pairing_attempt(peer_key, now_ms) {
        Ok(attempt) => attempt,
        Err(retry_after_secs) => return rate_limited_response(retry_after_secs),
    };

    let normalized_code = normalize_pairing_code(trimmed_credential);
    let code_hash = sha256_hex(&normalized_code);
    let candidate = match state
        .store
        .find_active_auth_pairing_token_by_hash(&code_hash, now_ms)
        .await
    {
        Ok(Some(record)) if record.client_kind == "client" => record,
        Ok(_) => {
            attempt.fail(crate::now_ms());
            return auth_invalid_response("invalid_credential");
        }
        Err(_) => return internal_error_response("bootstrap_validation_failed", None),
    };

    let granted_scopes = parse_stored_scopes(&candidate.scopes_json);
    let scopes_json = match serialize_stored_scopes(&granted_scopes) {
        Ok(json_str) => json_str,
        Err(_) => return internal_error_response("browser_session_issuance_failed", None),
    };
    let raw_token = match generate_random_hex_256() {
        Ok(token) => token,
        Err(_) => return internal_error_response("browser_session_issuance_failed", None),
    };

    let client_id = Uuid::new_v4().to_string();
    let label = {
        let pairing_label = candidate.label.trim();
        if pairing_label.is_empty() {
            "Browser".to_string()
        } else {
            pairing_label.to_string()
        }
    };
    let client_surface = "web";
    let expires_at_ms = now_ms.saturating_add(ACCESS_TOKEN_TTL_MS);

    let (consumed, client_record) = match state
        .store
        .redeem_pairing_token(
            &code_hash,
            crate::now_ms(),
            NewAuthClient {
                id: client_id.clone(),
                label,
                client_surface: client_surface.to_string(),
                token_hash: sha256_hex(&raw_token),
                scopes_json,
                peer_environment_id: None,
                mcp_access_json: None,
                created_at_ms: now_ms,
                expires_at_ms: Some(expires_at_ms),
            },
        )
        .await
    {
        Ok(Some(records)) => records,
        Ok(None) => {
            attempt.fail(crate::now_ms());
            return auth_invalid_response("invalid_credential");
        }
        Err(_) => return internal_error_response("browser_session_issuance_failed", None),
    };

    attempt.succeed();
    state.auth.mark_browser_session(&client_id);
    if consumed.use_count >= consumed.max_uses {
        state
            .auth
            .publish_access_change(AuthAccessChangeKind::PairingLinkRemoved { id: consumed.id });
    }
    state
        .auth
        .publish_access_change(AuthAccessChangeKind::ClientUpserted {
            record: client_record,
            connected: false,
        });

    let cookie_str = build_session_cookie_header(
        &raw_token,
        ACCESS_TOKEN_TTL_SECS,
        is_https_request(&headers, &uri, &extensions),
    );
    let cookie_header = match HeaderValue::from_str(&cookie_str) {
        Ok(value) => value,
        Err(_) => return internal_error_response("browser_session_cookie_failed", None),
    };

    let scopes = legacy_scopes_for(&granted_scopes);
    let mut response = (
        StatusCode::OK,
        Json(json!({
            "authenticated": true,
            "scopes": scopes,
            "permissions": granted_scopes,
            "sessionMethod": "browser-session-cookie",
            "expiresAt": iso_utc_from_ms(expires_at_ms),
        })),
    )
        .into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie_header);
    response
}

/// `POST /api/auth/logout` — revokes the caller's client session (no-op for Owner), clears
/// the `kingscode_session` cookie, and immediately disconnects any open WebSockets.
pub async fn logout_handler(State(state): State<Arc<DaemonState>>, request: Request) -> Response {
    let headers = request.headers().clone();
    let uri = request.uri().clone();
    let extensions = request.extensions().clone();

    let client_id = match resolve_request_auth(&state, &headers).await {
        AuthResolution::Authenticated(ctx) => ctx.client_id().map(str::to_string),
        AuthResolution::InvalidCredential
            if headers.contains_key(header::AUTHORIZATION)
                && !headers.contains_key(header::ORIGIN) =>
        {
            match authenticate_peer(&state, &headers).await {
                Ok(peer) => Some(peer.client_id),
                Err(PeerAuthError::Internal) => {
                    return internal_error_response("client_session_revoke_failed", None);
                }
                Err(_) => return auth_invalid_response("invalid_credential"),
            }
        }
        _ => None,
    };
    if let Some(client_id) = client_id {
        let now_ms = crate::now_ms();
        let revoked = match state.store.revoke_auth_client(&client_id, now_ms).await {
            Ok(flag) => flag,
            Err(_) => return internal_error_response("client_session_revoke_failed", None),
        };
        state.auth.unmark_browser_session(&client_id);
        state.auth.kick_client(&client_id);
        if revoked {
            state
                .auth
                .publish_access_change(AuthAccessChangeKind::ClientRemoved {
                    session_id: client_id,
                });
        }
    }

    let clear_cookie =
        build_session_cookie_header("", 0, is_https_request(&headers, &uri, &extensions));
    let mut response = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    if let Ok(cookie_header) = HeaderValue::from_str(&clear_cookie) {
        response
            .headers_mut()
            .append(header::SET_COOKIE, cookie_header);
    }
    response
}

fn mint_ws_ticket(
    state: &DaemonState,
    extensions: &Extensions,
    ticket_use: Option<WsTicketUse>,
) -> Response {
    let Some(ctx) = extensions.get::<AuthContext>() else {
        return auth_invalid_response("missing_credential");
    };
    let now_ms = crate::now_ms();
    let issued = if ticket_use == Some(WsTicketUse::Media) {
        state
            .auth
            .issue_ws_ticket_with_ttl(ctx, ticket_use, now_ms, MEDIA_TICKET_TTL_MS)
    } else {
        state.auth.issue_ws_ticket(ctx, ticket_use, now_ms)
    };
    match issued {
        Ok((ticket, expires_at_ms)) => (
            StatusCode::OK,
            Json(json!({
                "ticket": ticket,
                "expiresAt": iso_utc_from_ms(expires_at_ms),
            })),
        )
            .into_response(),
        Err(_) => internal_error_response("websocket_ticket_issuance_failed", None),
    }
}

/// `POST /api/auth/websocket-ticket` — mints an unbound single-use 30s WebSocket ticket.
pub async fn websocket_ticket_handler(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    mint_ws_ticket(&state, request.extensions(), None)
}

/// `POST /api/auth/websocket-ticket/{use}` — mints a single-use 30s WebSocket ticket bound to
/// `rpc` or `media`. Media tickets last 10 minutes and are reusable (see
/// [`crate::auth::AuthRuntime::peek_media_ticket`]).
pub async fn websocket_ticket_for_use_handler(
    State(state): State<Arc<DaemonState>>,
    AxumPath(raw_use): AxumPath<String>,
    request: Request,
) -> Response {
    let Some(ticket_use) = WsTicketUse::parse(&raw_use) else {
        return request_invalid_response("invalid_command");
    };
    mint_ws_ticket(&state, request.extensions(), Some(ticket_use))
}

/// Mints and persists a single-use pairing code whose scopes are a subset of `ctx.scopes`.
///
/// Used by both `POST /api/auth/pairing-token` and in-process CLI bootstrap token minting.
pub async fn create_pairing_token(
    state: &DaemonState,
    ctx: &AuthContext,
    input: CreatePairingTokenInput,
) -> Result<CreatedPairingToken, CreatePairingTokenError> {
    create_pairing_token_with_peer_grant(state, ctx, input, None).await
}

async fn create_pairing_token_with_peer_grant(
    state: &DaemonState,
    ctx: &AuthContext,
    input: CreatePairingTokenInput,
    peer_grant: Option<CreatePeerGrantInput>,
) -> Result<CreatedPairingToken, CreatePairingTokenError> {
    let purpose = match input
        .purpose
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some("peer-link") => Some("peer-link"),
        Some(_) => return Err(CreatePairingTokenError::InvalidRequest("invalid_command")),
        None => None,
    };

    let access_choice = match input
        .access
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw_access) => match PeerAccess::parse(raw_access) {
            Some(access) => Some(access),
            None => return Err(CreatePairingTokenError::InvalidRequest("invalid_command")),
        },
        None => None,
    };

    let peer_access_json = if purpose == Some("peer-link") {
        let Some(access) = access_choice else {
            return Err(CreatePairingTokenError::InvalidRequest("invalid_command"));
        };
        if input.scopes.is_some() {
            return Err(CreatePairingTokenError::InvalidRequest("invalid_scope"));
        }
        if !ctx.has(AuthScope::AccessWrite) {
            return Err(CreatePairingTokenError::InvalidRequest("scope_not_granted"));
        }

        let peer_grant = match peer_grant {
            Some(grant) => grant,
            None => CreatePeerGrantInput::default(),
        };
        let project_ids = if let Some(ids) = peer_grant.project_ids {
            if ids.is_empty() {
                return Err(CreatePairingTokenError::InvalidRequest("invalid_command"));
            }
            let mut unique = Vec::new();
            for id in ids {
                if id.is_empty() || id.trim() != id || id.len() > 128 {
                    return Err(CreatePairingTokenError::InvalidRequest("invalid_command"));
                }
                if !unique.contains(&id) {
                    match state.store.get_project(&id).await {
                        Ok(_) => unique.push(id),
                        Err(CoreError::NotFound(_)) => {
                            return Err(CreatePairingTokenError::InvalidRequest("invalid_command"));
                        }
                        Err(_) => {
                            return Err(CreatePairingTokenError::Internal(
                                "pairing_credential_issuance_failed",
                            ));
                        }
                    }
                }
            }
            Some(unique)
        } else {
            None
        };

        let grant = PeerGrant {
            access,
            project_ids,
            workspace: peer_grant.workspace,
            allow_client_pairing: peer_grant.allow_client_pairing,
        };
        match serde_json::to_string(&grant) {
            Ok(json) => Some(json),
            Err(_) => {
                return Err(CreatePairingTokenError::Internal(
                    "pairing_credential_issuance_failed",
                ));
            }
        }
    } else if peer_grant.is_some() {
        return Err(CreatePairingTokenError::InvalidRequest("invalid_command"));
    } else {
        None
    };

    let requested_scopes: Vec<AuthScope> = match input.scopes {
        Some(raw_scopes) => {
            if raw_scopes.is_empty() {
                return Err(CreatePairingTokenError::InvalidRequest("invalid_scope"));
            }
            let mut parsed = Vec::with_capacity(raw_scopes.len());
            for raw in &raw_scopes {
                match AuthScope::parse(raw.trim()) {
                    Some(scope) => {
                        if !parsed.contains(&scope) {
                            parsed.push(scope);
                        }
                    }
                    None => return Err(CreatePairingTokenError::InvalidRequest("invalid_scope")),
                }
            }
            parsed.sort_unstable();
            if let Some(access) = access_choice {
                let access_scopes = access.scopes();
                parsed.retain(|scope| access_scopes.contains(scope));
                if parsed.is_empty() {
                    return Err(CreatePairingTokenError::InvalidRequest("invalid_scope"));
                }
            }
            parsed
        }
        None => match access_choice {
            Some(access) => access.scopes(),
            None => ctx.scopes.clone(),
        },
    };

    if requested_scopes.is_empty() {
        return Err(CreatePairingTokenError::InvalidRequest("invalid_scope"));
    }
    for scope in &requested_scopes {
        if !ctx.has(*scope) {
            return Err(CreatePairingTokenError::InvalidRequest("scope_not_granted"));
        }
    }

    let generated = if peer_access_json.is_some() {
        generate_random_hex_256().map(|code| code.to_ascii_uppercase())
    } else {
        generate_pairing_code()
    };
    let raw_code = match generated {
        Ok(code) => code,
        Err(_) => {
            return Err(CreatePairingTokenError::Internal(
                "pairing_credential_issuance_failed",
            ));
        }
    };
    let scopes_json = match serialize_stored_scopes(&requested_scopes) {
        Ok(json_str) => json_str,
        Err(_) => {
            return Err(CreatePairingTokenError::Internal(
                "pairing_credential_issuance_failed",
            ));
        }
    };

    let id = Uuid::new_v4().to_string();
    let now_ms = crate::now_ms();
    let ttl_ms = resolve_pairing_ttl_ms(input.ttl_ms);
    let expires_at_ms = now_ms.saturating_add(ttl_ms);
    let label_trimmed = input
        .label
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let client_kind = if purpose == Some("peer-link") {
        "peer_link"
    } else {
        "client"
    };

    let record = match state
        .store
        .insert_auth_pairing_token(NewAuthPairingToken {
            id: id.clone(),
            token_hash: sha256_hex(&normalize_pairing_code(&raw_code)),
            label: match &label_trimmed {
                Some(label) => label.clone(),
                None => String::new(),
            },
            scopes_json,
            client_kind: client_kind.to_string(),
            peer_access_json,
            max_uses: 1,
            expires_at_ms,
            created_at_ms: now_ms,
        })
        .await
    {
        Ok(record) => record,
        Err(_) => {
            return Err(CreatePairingTokenError::Internal(
                "pairing_credential_issuance_failed",
            ));
        }
    };

    state
        .auth
        .publish_access_change(AuthAccessChangeKind::PairingLinkUpserted(record));

    Ok(CreatedPairingToken {
        id,
        credential: raw_code,
        label: label_trimmed,
        expires_at_ms,
        expires_at: iso_utc_from_ms(expires_at_ms),
        purpose,
        access: access_choice.map(|access| access.as_str().to_string()),
    })
}

/// `POST /api/auth/pairing-token` — creates a single-use pairing code whose scopes are a subset
/// of the caller's scopes (requires `access:write`). Defaults to 10 minutes; optional `ttlMs` is
/// clamped to 1 minute – 24 hours.
pub async fn create_pairing_token_handler(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let (_headers, _uri, extensions, bytes) = match read_body_bytes(request).await {
        Ok(parts) => parts,
        Err(resp) => return *resp,
    };
    let Some(ctx) = extensions.get::<AuthContext>().cloned() else {
        return auth_invalid_response("missing_credential");
    };

    let input: CreatePairingTokenRequest = if bytes.iter().all(u8::is_ascii_whitespace) {
        CreatePairingTokenRequest::default()
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(parsed) => parsed,
            Err(_) => return request_invalid_response("invalid_command"),
        }
    };

    let created =
        match create_pairing_token_with_peer_grant(&state, &ctx, input.input, input.peer_grant)
            .await
        {
            Ok(created) => created,
            Err(CreatePairingTokenError::InvalidRequest(reason)) => {
                return request_invalid_response(reason);
            }
            Err(CreatePairingTokenError::Internal(reason)) => {
                return internal_error_response(reason, None);
            }
        };

    let mut response_body = serde_json::Map::new();
    response_body.insert("id".to_string(), json!(created.id));
    response_body.insert("credential".to_string(), json!(created.credential));
    if let Some(label) = created.label {
        response_body.insert("label".to_string(), json!(label));
    }
    response_body.insert("expiresAt".to_string(), json!(created.expires_at));
    if let Some(purpose_value) = created.purpose {
        response_body.insert("purpose".to_string(), json!(purpose_value));
    }
    if let Some(access_label) = created.access {
        response_body.insert("access".to_string(), json!(access_label));
    }
    (StatusCode::OK, Json(Value::Object(response_body))).into_response()
}

/// `GET /api/auth/clients` — lists active paired client sessions as `AuthClientSession` objects
/// (requires `access:read`).
pub async fn list_clients_handler(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let Some(ctx) = request.extensions().get::<AuthContext>().cloned() else {
        return auth_invalid_response("missing_credential");
    };
    let now_ms = crate::now_ms();
    let client_sessions = match state.store.list_active_auth_clients(now_ms).await {
        Ok(list) => list,
        Err(_) => return internal_error_response("client_sessions_list_failed", None),
    };
    let sessions = format_client_sessions_json(&client_sessions, &state.auth, ctx.client_id());
    (StatusCode::OK, Json(json!({ "clientSessions": sessions }))).into_response()
}

/// `POST /api/auth/push-token` — register or replace this paired client's token for a platform.
/// Requires `access:read`; token text is never included in responses or logs.
pub async fn register_push_token(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let (_headers, _uri, extensions, bytes) = match read_body_bytes(request).await {
        Ok(parts) => parts,
        Err(resp) => return *resp,
    };
    let Some(ctx) = extensions.get::<AuthContext>().cloned() else {
        return auth_invalid_response("missing_credential");
    };
    if !ctx.has(AuthScope::AccessRead) {
        return crate::auth::scope_required_response(AuthScope::AccessRead);
    }
    let Some(client_id) = ctx.client_id().map(str::to_string) else {
        return operation_forbidden_response("paired_client_required");
    };
    let input: RegisterPushTokenBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => return request_invalid_response("invalid_command"),
    };
    let (platform, token, label) = match validate_push_registration(input) {
        Ok(values) => values,
        Err(reason) => return request_invalid_response(reason),
    };
    let now_ms = crate::now_ms();
    let registration = match state
        .store
        .register_push_token(NewPushTokenRegistration {
            id: Uuid::new_v4().to_string(),
            client_id,
            platform,
            token,
            label,
            now_ms,
        })
        .await
    {
        Ok(Some(registration)) => registration,
        Ok(None) => return auth_invalid_response("missing_credential"),
        Err(_) => return internal_error_response("push_token_registration_failed", None),
    };
    (
        StatusCode::OK,
        Json(json!({ "registered": true, "platform": registration.platform })),
    )
        .into_response()
}

/// `DELETE /api/auth/push-token` — unregister this client's token for a platform.
/// Requires `access:read`.
pub async fn unregister_push_token(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let (_headers, _uri, extensions, bytes) = match read_body_bytes(request).await {
        Ok(parts) => parts,
        Err(resp) => return *resp,
    };
    let Some(ctx) = extensions.get::<AuthContext>().cloned() else {
        return auth_invalid_response("missing_credential");
    };
    if !ctx.has(AuthScope::AccessRead) {
        return crate::auth::scope_required_response(AuthScope::AccessRead);
    }
    let Some(client_id) = ctx.client_id() else {
        return operation_forbidden_response("paired_client_required");
    };
    let input: UnregisterPushTokenBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => return request_invalid_response("invalid_command"),
    };
    let platform = input.platform.as_str();
    if !matches!(platform, "apns" | "fcm") {
        return request_invalid_response("invalid_push_platform");
    }
    let removed = match state
        .store
        .unregister_push_token(client_id, platform, crate::now_ms())
        .await
    {
        Ok(removed) => removed,
        Err(_) => return internal_error_response("push_token_unregistration_failed", None),
    };
    (StatusCode::OK, Json(json!({ "unregistered": removed }))).into_response()
}

/// `POST /api/auth/live-activity` — register or replace this paired client's token for a thread.
pub async fn register_live_activity(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let (_headers, _uri, extensions, bytes) = match read_body_bytes(request).await {
        Ok(parts) => parts,
        Err(resp) => return *resp,
    };
    let Some(ctx) = extensions.get::<AuthContext>() else {
        return auth_invalid_response("missing_credential");
    };
    if !ctx.has(AuthScope::AccessRead) {
        return crate::auth::scope_required_response(AuthScope::AccessRead);
    }
    let Some(client_id) = ctx.client_id() else {
        return operation_forbidden_response("paired_client_required");
    };
    let input: RegisterLiveActivityBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => return request_invalid_response("invalid_command"),
    };
    if Uuid::parse_str(&input.thread_id).is_err() {
        return request_invalid_response("invalid_thread_id");
    }
    // Android registers a random notification ID. The FCM credential stays device-scoped.
    let android = input.activity_token.strip_prefix("fcm:").is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    });
    if !android && !is_valid_apns_token(&input.activity_token) {
        return request_invalid_response("invalid_activity_token");
    }
    match state
        .store
        .register_live_activity(
            client_id,
            &input.thread_id,
            &input.activity_token,
            crate::now_ms(),
        )
        .await
    {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => auth_invalid_response("missing_credential"),
        Err(CoreError::NotFound(_)) => request_invalid_response("thread_not_found"),
        Err(_) => internal_error_response("live_activity_registration_failed", None),
    }
}

/// `DELETE /api/auth/live-activity` — remove this paired client's registration for a thread.
pub async fn unregister_live_activity(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let (_headers, _uri, extensions, bytes) = match read_body_bytes(request).await {
        Ok(parts) => parts,
        Err(resp) => return *resp,
    };
    let Some(ctx) = extensions.get::<AuthContext>() else {
        return auth_invalid_response("missing_credential");
    };
    if !ctx.has(AuthScope::AccessRead) {
        return crate::auth::scope_required_response(AuthScope::AccessRead);
    }
    let Some(client_id) = ctx.client_id() else {
        return operation_forbidden_response("paired_client_required");
    };
    let input: UnregisterLiveActivityBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => return request_invalid_response("invalid_command"),
    };
    if Uuid::parse_str(&input.thread_id).is_err() {
        return request_invalid_response("invalid_thread_id");
    }
    match state
        .store
        .unregister_live_activity(client_id, &input.thread_id)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => internal_error_response("live_activity_unregistration_failed", None),
    }
}

/// `GET /api/exposure/endpoints` — returns the same `AdvertisedEndpointsResponse` JSON as the
/// `exposure.advertised_endpoints` RPC (requires `access:read`).
pub async fn exposure_endpoints_handler(State(state): State<Arc<DaemonState>>) -> Response {
    match crate::exposure::dispatch(&state, "exposure.advertised_endpoints", Value::Null).await {
        Ok(payload) => (StatusCode::OK, Json(payload)).into_response(),
        Err(err) => internal_error_response("exposure_endpoints_failed", Some(err.message)),
    }
}

/// `POST /api/auth/pairing-links/revoke` — revokes an unused pairing link by `id`
/// (requires `access:write`).
pub async fn revoke_pairing_link_handler(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let (_headers, _uri, _extensions, bytes) = match read_body_bytes(request).await {
        Ok(parts) => parts,
        Err(resp) => return *resp,
    };
    let input: RevokePairingLinkBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => return request_invalid_response("invalid_command"),
    };
    let id = input.id.trim();
    if id.is_empty() {
        return request_invalid_response("invalid_command");
    }

    let now_ms = crate::now_ms();
    let revoked = match state.store.revoke_auth_pairing_token(id, now_ms).await {
        Ok(flag) => flag,
        Err(_) => return internal_error_response("pairing_link_revoke_failed", None),
    };
    if revoked {
        state
            .auth
            .publish_access_change(AuthAccessChangeKind::PairingLinkRemoved { id: id.to_string() });
    }
    (StatusCode::OK, Json(json!({ "revoked": revoked }))).into_response()
}

/// `POST /api/auth/clients/revoke` — revokes a paired client session by `sessionId` and
/// immediately terminates its open WebSockets (requires `access:write`).
pub async fn revoke_client_handler(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let (_headers, _uri, extensions, bytes) = match read_body_bytes(request).await {
        Ok(parts) => parts,
        Err(resp) => return *resp,
    };
    let Some(ctx) = extensions.get::<AuthContext>().cloned() else {
        return auth_invalid_response("missing_credential");
    };
    let input: RevokeClientSessionBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => return request_invalid_response("invalid_command"),
    };
    let session_id = input.session_id.trim();
    if session_id.is_empty() {
        return request_invalid_response("invalid_command");
    }

    // Clients must use `/api/auth/logout` to end their own session.
    if ctx.client_id() == Some(session_id) {
        return operation_forbidden_response("current_session_revoke_not_allowed");
    }

    let now_ms = crate::now_ms();
    let revoked = match state.store.revoke_auth_client(session_id, now_ms).await {
        Ok(flag) => flag,
        Err(_) => return internal_error_response("client_session_revoke_failed", None),
    };
    state.auth.unmark_browser_session(session_id);
    state.auth.kick_client(session_id);
    if revoked {
        state
            .auth
            .publish_access_change(AuthAccessChangeKind::ClientRemoved {
                session_id: session_id.to_string(),
            });
    }
    (StatusCode::OK, Json(json!({ "revoked": revoked }))).into_response()
}

/// `POST /api/auth/clients/revoke-others` — revokes every active client session except the
/// caller's own session (or every client session when called by Owner) and kicks their sockets
/// (requires `access:write`).
pub async fn revoke_other_clients_handler(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let Some(ctx) = request.extensions().get::<AuthContext>().cloned() else {
        return auth_invalid_response("missing_credential");
    };
    let now_ms = crate::now_ms();
    let revoked_ids = match state
        .store
        .revoke_all_auth_clients_except(ctx.client_id(), now_ms)
        .await
    {
        Ok(ids) => ids,
        Err(_) => return internal_error_response("client_session_revoke_failed", None),
    };

    for session_id in &revoked_ids {
        state.auth.unmark_browser_session(session_id);
    }
    state.auth.kick_clients(&revoked_ids);
    for session_id in &revoked_ids {
        state
            .auth
            .publish_access_change(AuthAccessChangeKind::ClientRemoved {
                session_id: session_id.clone(),
            });
    }

    (
        StatusCode::OK,
        Json(json!({ "revokedCount": revoked_ids.len() })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::{RegisterPushTokenBody, map_client_surface, validate_push_registration};

    #[test]
    fn maps_native_mobile_device_types_without_changing_existing_surfaces() {
        for (device_type, surface) in [
            (Some("ios"), "mobile-app"),
            (Some("android"), "mobile-app"),
            (Some("desktop"), "desktop"),
            (Some("mobile"), "mobile-web"),
            (Some("tablet"), "mobile-web"),
            (Some("bot"), "cli"),
            (Some("unknown"), "web"),
            (None, "web"),
        ] {
            assert_eq!(map_client_surface(device_type), surface, "{device_type:?}");
        }
    }

    #[test]
    fn validates_push_token_platform_token_and_optional_label() {
        let accepted = validate_push_registration(RegisterPushTokenBody {
            platform: "apns".to_string(),
            token: "a".repeat(64),
            label: Some(" Phone ".to_string()),
        });
        assert_eq!(
            accepted,
            Ok((
                "apns".to_string(),
                "a".repeat(64),
                Some("Phone".to_string())
            ))
        );
        assert_eq!(
            validate_push_registration(RegisterPushTokenBody {
                platform: "web".to_string(),
                token: "token".to_string(),
                label: None,
            }),
            Err("invalid_push_platform")
        );
        assert!(
            validate_push_registration(RegisterPushTokenBody {
                platform: "fcm".to_string(),
                token: "asciitoken:with-_separator".to_string(),
                label: None,
            })
            .is_ok()
        );
        for (platform, token) in [
            ("apns", "a".repeat(63)),
            ("apns", "Z".repeat(64)),
            ("fcm", "x".repeat(4097)),
            ("fcm", "asciitoken:with a space".to_string()),
        ] {
            assert_eq!(
                validate_push_registration(RegisterPushTokenBody {
                    platform: platform.to_string(),
                    token,
                    label: None,
                }),
                Err("invalid_push_token")
            );
        }
        assert_eq!(
            validate_push_registration(RegisterPushTokenBody {
                platform: "apns".to_string(),
                token: "a".repeat(64),
                label: Some("  ".to_string()),
            }),
            Err("invalid_push_label")
        );
    }
}
