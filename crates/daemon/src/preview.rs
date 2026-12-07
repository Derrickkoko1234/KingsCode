//! Short-lived capabilities for discovered loopback dev servers and their preview transports.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::extract::ws::{CloseFrame, Message, WebSocket, close_code};
use axum::extract::{Extension, Path, Request, State, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, Version, header};
use axum::response::{IntoResponse, Response};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use hyper::client::conn::http1;
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use kingscode_protocol::{DiscoveredLocalServerInfo, PreviewOpenTunnelResult, RpcError};
use parking_lot::Mutex;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use crate::DaemonState;
use crate::auth::{AuthContext, SessionMethod, auth_invalid_response, sha256_hex};
use crate::local_servers::KINGSCODE_DEV_UI_PORT;

const TUNNEL_PREFIX: &str = "/api/preview-tunnel/";
const PROXY_PREFIX: &str = "/api/preview-proxy/";
/// Matched route for the root document of a browser preview.
pub(crate) const PROXY_ROOT_PATTERN: &str = "/api/preview-proxy/{token}/";
/// Matched route for a subresource or WebSocket of a browser preview.
pub(crate) const PROXY_PATH_PATTERN: &str = "/api/preview-proxy/{token}/{*rest}";

const IDLE_TTL: Duration = Duration::from_secs(30 * 60);
const ABSOLUTE_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_FRAME_BYTES: usize = 1024 * 1024;
const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
// Keep untrusted documents in an opaque origin even though their URL is on the daemon origin.
const SANDBOX: &str = "sandbox allow-scripts allow-forms allow-popups allow-modals allow-downloads";

/// Capability hashes and their cancellation senders, owned by the auth revocation path.
#[derive(Default)]
pub(crate) struct PreviewRegistry {
    tokens: Mutex<HashMap<String, PreviewToken>>,
    discovered_servers_for_tests: Mutex<Option<Vec<DiscoveredLocalServerInfo>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewTransport {
    Tunnel,
    Proxy,
}

struct PreviewToken {
    transport: PreviewTransport,
    target: Arc<PreviewTarget>,
    cancel: watch::Sender<()>,
}

struct PreviewTarget {
    client_id: Option<String>,
    addr: SocketAddr,
    absolute_deadline: Instant,
    last_used_at: Mutex<Instant>,
}

impl PreviewTarget {
    fn deadline(&self) -> Instant {
        self.absolute_deadline
            .min(*self.last_used_at.lock() + IDLE_TTL)
    }

    fn touch(&self) {
        let mut last_used = self.last_used_at.lock();
        let now = Instant::now();
        // Traffic arriving after an idle deadline must never bring the token back to life.
        if now < *last_used + IDLE_TTL {
            *last_used = now;
        }
    }
}

#[derive(Clone)]
struct PreviewLease {
    target: Arc<PreviewTarget>,
    canceled: watch::Receiver<()>,
}

impl PreviewLease {
    async fn ended(&self) {
        let mut canceled = self.canceled.clone();
        loop {
            let deadline = self.target.deadline();
            if deadline <= Instant::now() {
                return;
            }
            tokio::select! {
                _ = canceled.changed() => return,
                () = sleep_until(deadline) => {}
            }
        }
    }
}

impl PreviewRegistry {
    /// Drops every capability minted by a revoked paired client and wakes its open streams.
    pub(crate) fn revoke_client(&self, client_id: &str) {
        self.tokens
            .lock()
            .retain(|_, token| token.target.client_id.as_deref() != Some(client_id));
    }

    /// Cancels all preview streams while the daemon shuts down.
    pub(crate) fn clear(&self) {
        self.tokens.lock().clear();
    }

    /// Drops expired capabilities and signals any streams still using them.
    pub(crate) fn sweep(&self) {
        let now = Instant::now();
        self.tokens
            .lock()
            .retain(|_, token| token.target.deadline() > now);
    }

    /// Removes both grants for a preview only when the caller is its minting principal.
    pub(crate) fn close(&self, auth: &AuthContext, raw_token: &str) {
        let hash = sha256_hex(raw_token);
        let mut tokens = self.tokens.lock();
        if let Some(target) = tokens
            .get(&hash)
            .filter(|token| token.target.client_id.as_deref() == auth.client_id())
            .map(|token| Arc::clone(&token.target))
        {
            tokens.retain(|_, token| !Arc::ptr_eq(&token.target, &target));
        }
    }

    fn acquire(
        &self,
        state: &DaemonState,
        raw_token: &str,
        transport: PreviewTransport,
        auth: Option<&AuthContext>,
    ) -> Option<PreviewLease> {
        let mut tokens = self.tokens.lock();
        let hash = sha256_hex(raw_token);
        let Some(token) = tokens.get(&hash) else {
            return None;
        };
        if token.target.deadline() <= Instant::now()
            || is_reserved_port(state, token.target.addr.port())
        {
            let target = Arc::clone(&token.target);
            tokens.retain(|_, token| !Arc::ptr_eq(&token.target, &target));
            return None;
        }
        if token.transport != transport
            || auth.is_some_and(|auth| auth.client_id() != token.target.client_id.as_deref())
        {
            return None;
        }
        token.target.touch();
        Some(PreviewLease {
            target: Arc::clone(&token.target),
            canceled: token.cancel.subscribe(),
        })
    }

    /// Supplies test discovery data without introducing an RPC or HTTP entry point.
    pub(crate) fn set_discovered_for_tests(&self, servers: Vec<DiscoveredLocalServerInfo>) {
        *self.discovered_servers_for_tests.lock() = Some(servers);
    }
}

fn is_reserved_port(state: &DaemonState, port: u16) -> bool {
    port == 0
        || port == state.port
        || port == KINGSCODE_DEV_UI_PORT
        || state.exposure.uses_lan_port(port)
}

async fn discover_target(
    state: &DaemonState,
    port: u16,
    host: Option<IpAddr>,
) -> Option<SocketAddr> {
    if let Some(servers) = state
        .auth
        .previews
        .discovered_servers_for_tests
        .lock()
        .as_deref()
    {
        return select_target(servers, port, host);
    }
    // Discovery sleeps when no one is subscribed, so a previous snapshot can be arbitrarily old.
    let snapshot = state.local_servers.poll_once(state).await;
    select_target(&snapshot.servers, port, host)
}

fn select_target(
    servers: &[DiscoveredLocalServerInfo],
    port: u16,
    host: Option<IpAddr>,
) -> Option<SocketAddr> {
    let discovered = |host| {
        servers
            .iter()
            .any(|server| server.port == port && server.host == host)
    };
    let ipv4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let ipv6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
    match host {
        None if discovered("127.0.0.1") => Some(SocketAddr::new(ipv4, port)),
        None if discovered("[::1]") => Some(SocketAddr::new(ipv6, port)),
        Some(addr) if addr == ipv4 && discovered("127.0.0.1") => Some(SocketAddr::new(addr, port)),
        Some(addr) if addr == ipv6 && discovered("[::1]") => Some(SocketAddr::new(addr, port)),
        _ => None,
    }
}

fn target_not_allowed() -> RpcError {
    RpcError {
        code: "preview_target_not_allowed".to_string(),
        message: "The port is not an eligible discovered dev server".to_string(),
    }
}

/// Mints separate transport grants for a discovered target and the authenticated principal.
pub(crate) async fn open(
    state: &DaemonState,
    auth: &AuthContext,
    port: u16,
    host: Option<&str>,
) -> Result<PreviewOpenTunnelResult, RpcError> {
    if is_reserved_port(state, port) {
        return Err(target_not_allowed());
    }
    let host = match host {
        None | Some("localhost") => None,
        Some("127.0.0.1") => Some(Ipv4Addr::LOCALHOST.into()),
        Some("[::1]" | "::1") => Some(Ipv6Addr::LOCALHOST.into()),
        Some(_) => return Err(target_not_allowed()),
    };
    let Some(addr) = discover_target(state, port, host).await else {
        return Err(target_not_allowed());
    };
    if is_reserved_port(state, port) {
        return Err(target_not_allowed());
    }

    let mut random = [0_u8; 64];
    if getrandom::fill(&mut random).is_err() {
        return Err(RpcError {
            code: "internal_error".to_string(),
            message: "Failed to generate a preview token".to_string(),
        });
    }
    let (tunnel_bytes, proxy_bytes) = random.split_at(32);
    let token = URL_SAFE_NO_PAD.encode(tunnel_bytes);
    let proxy_token = URL_SAFE_NO_PAD.encode(proxy_bytes);
    let now = Instant::now();
    let remaining = auth.expires_at_ms.map_or(ABSOLUTE_TTL, |expires_at_ms| {
        Duration::from_millis(
            expires_at_ms
                .saturating_sub(crate::now_ms())
                .max(0)
                .unsigned_abs(),
        )
        .min(ABSOLUTE_TTL)
    });
    let target = Arc::new(PreviewTarget {
        client_id: auth.client_id().map(str::to_owned),
        addr,
        absolute_deadline: now + remaining,
        last_used_at: Mutex::new(now),
    });
    {
        let mut tokens = state.auth.previews.tokens.lock();
        if state
            .shutting_down
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(RpcError {
                code: "shutting_down".to_string(),
                message: "Daemon is shutting down".to_string(),
            });
        }
        for (raw, transport) in [
            (&token, PreviewTransport::Tunnel),
            (&proxy_token, PreviewTransport::Proxy),
        ] {
            let (cancel, _) = watch::channel(());
            tokens.insert(
                sha256_hex(raw),
                PreviewToken {
                    transport,
                    target: Arc::clone(&target),
                    cancel,
                },
            );
        }
    }

    // Register before checking SQLite, as the RPC socket does. A revoke during discovery
    // must either remove this capability via kick_client or cause this check to fail.
    if let Some(client_id) = auth.client_id()
        && !matches!(
            state
                .store
                .find_active_auth_client_by_id(client_id, crate::now_ms())
                .await,
            Ok(Some(_))
        )
    {
        state.auth.previews.close(auth, &token);
        return Err(RpcError {
            code: "forbidden".to_string(),
            message: "This client session is no longer active".to_string(),
        });
    }

    Ok(PreviewOpenTunnelResult {
        tunnel_path: format!("{TUNNEL_PREFIX}{token}"),
        proxy_path: format!("{PROXY_PREFIX}{proxy_token}/"),
        token,
        port,
    })
}

/// Authenticates a desktop byte tunnel before accepting its WebSocket upgrade.
pub(crate) async fn tunnel_handler(
    State(state): State<Arc<DaemonState>>,
    Extension(auth): Extension<AuthContext>,
    Path(token): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    if auth.session_method() != SessionMethod::Bearer {
        return auth_invalid_response("invalid_credential");
    }
    let Some(lease) =
        state
            .auth
            .previews
            .acquire(&state, &token, PreviewTransport::Tunnel, Some(&auth))
    else {
        return auth_invalid_response("invalid_credential");
    };

    ws.max_frame_size(MAX_FRAME_BYTES)
        .max_message_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| run_tunnel(socket, state, lease))
}

async fn connect_target(state: &DaemonState, addr: SocketAddr) -> std::io::Result<TcpStream> {
    let test_discovery = state
        .auth
        .previews
        .discovered_servers_for_tests
        .lock()
        .as_deref()
        .map(|servers| select_target(servers, addr.port(), Some(addr.ip())).is_some());
    let discovered = match test_discovery {
        Some(discovered) => discovered,
        None => state.local_servers.confirm_listener(addr).await,
    };
    // The port can become the LAN listener after minting, also when binding an ephemeral port.
    let _transition = state.exposure.transition_lock.lock().await;
    if !discovered || is_reserved_port(state, addr.port()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "ineligible preview target",
        ));
    }
    TcpStream::connect(addr).await
}

async fn run_tunnel(socket: WebSocket, state: Arc<DaemonState>, lease: PreviewLease) {
    let (mut outgoing, mut incoming) = socket.split();
    let upstream = tokio::select! {
        biased;
        () = lease.ended() => return,
        result = timeout(UPSTREAM_TIMEOUT, connect_target(&state, lease.target.addr)) => result,
    };
    let Ok(Ok(upstream)) = upstream else {
        let _ = timeout(
            Duration::from_millis(250),
            outgoing.send(Message::Close(None)),
        )
        .await;
        return;
    };
    let (mut reader, mut writer) = upstream.into_split();
    let target = &lease.target;
    let close = tokio::select! {
        biased;
        () = lease.ended() => None,
        close = async {
            while let Some(Ok(message)) = incoming.next().await {
                match message {
                    Message::Binary(bytes) => {
                        target.touch();
                        if writer.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                    Message::Text(_) => return Some(CloseFrame {
                        code: close_code::UNSUPPORTED,
                        reason: "Only binary messages carry tunnel data".into(),
                    }),
                    Message::Close(_) => break,
                    Message::Ping(_) | Message::Pong(_) => {}
                }
            }
            None
        } => close,
        () = async {
            let mut buffer = [0_u8; 16 * 1024];
            while let Ok(length) = reader.read(&mut buffer).await {
                if length == 0 {
                    break;
                }
                let Some(bytes) = buffer.get(..length) else { break };
                target.touch();
                if outgoing.send(Message::Binary(axum::body::Bytes::copy_from_slice(bytes))).await.is_err() {
                    break;
                }
            }
        } => None,
    };
    drop(reader);
    drop(writer);
    let _ = timeout(
        Duration::from_millis(250),
        outgoing.send(Message::Close(close)),
    )
    .await;
}

fn has_header_token(headers: &HeaderMap, name: HeaderName, token: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| value.trim().eq_ignore_ascii_case(token))
}

fn strip_hop_headers(headers: &mut HeaderMap) {
    let nominated: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .flat_map(|value| value.as_bytes().split(|byte| *byte == b','))
        .filter_map(|value| HeaderName::from_bytes(value.trim_ascii()).ok())
        .collect();
    for name in nominated {
        headers.remove(name);
    }
    for name in [
        header::CONNECTION,
        header::UPGRADE,
        header::TE,
        header::TRAILER,
        header::TRANSFER_ENCODING,
        header::PROXY_AUTHENTICATE,
        header::PROXY_AUTHORIZATION,
        HeaderName::from_static("keep-alive"),
        HeaderName::from_static("proxy-connection"),
    ] {
        headers.remove(name);
    }
}

fn sanitize_response(response: &mut Response) {
    let headers = response.headers_mut();
    // These headers can affect the daemon origin outside the sandboxed document.
    for name in [
        header::SET_COOKIE,
        HeaderName::from_static("clear-site-data"),
        header::STRICT_TRANSPORT_SECURITY,
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderName::from_static("alt-svc"),
        HeaderName::from_static("service-worker-allowed"),
    ] {
        headers.remove(name);
    }
    headers.append(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(SANDBOX),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

fn rewrite_location(headers: &mut HeaderMap, token: &str, upstream_url: &url::Url) {
    let Some(value) = headers.remove(header::LOCATION) else {
        return;
    };
    let Ok(value) = value.to_str() else {
        return;
    };
    let Ok(url) = upstream_url.join(value) else {
        return;
    };
    if url.scheme() != upstream_url.scheme()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.origin() != upstream_url.origin()
    {
        return;
    }
    let mut location = format!("{PROXY_PREFIX}{token}{}", url.path());
    if let Some(query) = url.query() {
        location.push('?');
        location.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        location.push('#');
        location.push_str(fragment);
    }
    if let Ok(value) = HeaderValue::from_str(&location) {
        headers.insert(header::LOCATION, value);
    }
}

/// Serves a browser preview using only the URL capability and sanitizes every response.
pub(crate) async fn proxy_handler(
    State(state): State<Arc<DaemonState>>,
    request: Request,
) -> Response {
    let mut response = handle_proxy(&state, request).await;
    sanitize_response(&mut response);
    response
}

async fn handle_proxy(state: &DaemonState, mut request: Request) -> Response {
    let Some((token, rest)) = request
        .uri()
        .path()
        .strip_prefix(PROXY_PREFIX)
        .and_then(|path| path.split_once('/'))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(lease) = state
        .auth
        .previews
        .acquire(state, token, PreviewTransport::Proxy, None)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    // Keep the raw encoded path and query in origin form. Absolute paths inside the dev app
    // still resolve outside this prefix. Use the desktop byte tunnel for full-fidelity previews.
    let mut upstream_path = format!("/{rest}");
    if let Some(query) = request.uri().query() {
        upstream_path.push('?');
        upstream_path.push_str(query);
    }
    let Ok(upstream_uri) = Uri::builder().path_and_query(upstream_path).build() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let token = token.to_owned();
    let is_websocket = request.method() == Method::GET
        && has_header_token(request.headers(), header::UPGRADE, "websocket")
        && has_header_token(request.headers(), header::CONNECTION, "upgrade")
        && request.headers().contains_key(header::SEC_WEBSOCKET_KEY)
        && request
            .headers()
            .get(header::SEC_WEBSOCKET_VERSION)
            .is_some_and(|value| value == "13");
    let browser_upgrade = is_websocket.then(|| hyper::upgrade::on(&mut request));
    let deadline = Instant::now() + UPSTREAM_TIMEOUT;
    tokio::select! {
        biased;
        () = lease.ended() => StatusCode::UNAUTHORIZED.into_response(),
        result = timeout_at(deadline, send_proxy(state, request, upstream_uri, &token, &lease, browser_upgrade)) => {
            match result {
                Ok(response) => response,
                Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
            }
        }
    }
}

async fn send_proxy(
    state: &DaemonState,
    request: Request,
    uri: Uri,
    token: &str,
    lease: &PreviewLease,
    browser_upgrade: Option<OnUpgrade>,
) -> Response {
    let (mut parts, body) = request.into_parts();
    let body = match to_bytes(body, MAX_REQUEST_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };
    let addr = lease.target.addr;
    let Ok(host) = HeaderValue::from_str(&addr.to_string()) else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let Ok(upstream_url) = url::Url::parse(&format!("http://{addr}{uri}")) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    strip_hop_headers(&mut parts.headers);
    parts.headers.remove(header::COOKIE);
    parts.headers.remove(header::AUTHORIZATION);
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.insert(header::HOST, host);
    if browser_upgrade.is_some() {
        set_upgrade_headers(&mut parts.headers);
    }
    parts.extensions.clear();
    parts.version = Version::HTTP_11;
    parts.uri = uri;

    // A direct HTTP/1 connection pins the destination and avoids redirects, DNS, and system proxies.
    let Ok(stream) = connect_target(state, addr).await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let Ok((mut sender, connection)) = http1::handshake(TokioIo::new(stream)).await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let connection_lease = lease.clone();
    tokio::spawn(async move {
        tokio::select! {
            biased;
            () = connection_lease.ended() => {}
            _ = connection.with_upgrades() => {}
        }
    });
    let Ok(mut upstream) = sender
        .send_request(Request::from_parts(parts, Body::from(body)))
        .await
    else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let upgrade = if upstream.status() == StatusCode::SWITCHING_PROTOCOLS {
        let Some(browser) = browser_upgrade else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        if !has_header_token(upstream.headers(), header::UPGRADE, "websocket")
            || !has_header_token(upstream.headers(), header::CONNECTION, "upgrade")
            || !upstream
                .headers()
                .contains_key(header::SEC_WEBSOCKET_ACCEPT)
        {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        Some((browser, hyper::upgrade::on(&mut upstream)))
    } else {
        None
    };
    let (mut parts, body) = upstream.into_parts();
    strip_hop_headers(&mut parts.headers);
    rewrite_location(&mut parts.headers, token, &upstream_url);
    if let Some((browser, upstream)) = upgrade {
        set_upgrade_headers(&mut parts.headers);
        tokio::spawn(run_proxy_socket(browser, upstream, lease.clone()));
        return Response::from_parts(parts, Body::empty());
    }
    // Forward data frames only. Upstream trailers must not bypass header sanitization.
    let lease = lease.clone();
    let target = Arc::clone(&lease.target);
    let stream = Body::new(body)
        .into_data_stream()
        .inspect(move |chunk| {
            if chunk.is_ok() {
                target.touch();
            }
        })
        .take_until(async move { lease.ended().await });
    Response::from_parts(parts, Body::from_stream(stream))
}

fn set_upgrade_headers(headers: &mut HeaderMap) {
    headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
}

async fn run_proxy_socket(browser: OnUpgrade, upstream: OnUpgrade, lease: PreviewLease) {
    tokio::select! {
        biased;
        () = lease.ended() => {}
        () = async {
            let Ok(Ok((browser, upstream))) = timeout(UPSTREAM_TIMEOUT, async {
                tokio::try_join!(browser, upstream)
            }).await else { return };
            let (browser_read, browser_write) = tokio::io::split(TokioIo::new(browser));
            let (upstream_read, upstream_write) = tokio::io::split(TokioIo::new(upstream));
            tokio::select! {
                () = pipe_bytes(browser_read, upstream_write, &lease.target) => {}
                () = pipe_bytes(upstream_read, browser_write, &lease.target) => {}
            }
        } => {}
    }
}

async fn pipe_bytes(
    mut reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    target: &PreviewTarget,
) {
    let mut buffer = [0_u8; 16 * 1024];
    while let Ok(length) = reader.read(&mut buffer).await {
        if length == 0 {
            break;
        }
        let Some(bytes) = buffer.get(..length) else {
            break;
        };
        target.touch();
        if writer.write_all(bytes).await.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_deadline_tracks_idle_use_and_caps_absolute_age() {
        let created_at = Instant::now();
        let target = PreviewTarget {
            client_id: None,
            addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 1)),
            absolute_deadline: created_at + ABSOLUTE_TTL,
            last_used_at: Mutex::new(created_at),
        };
        assert_eq!(target.deadline(), created_at + IDLE_TTL);
        *target.last_used_at.lock() = created_at + IDLE_TTL;
        assert_eq!(target.deadline(), created_at + IDLE_TTL * 2);
        *target.last_used_at.lock() = created_at + ABSOLUTE_TTL;
        assert_eq!(target.deadline(), created_at + ABSOLUTE_TTL);
    }
}
