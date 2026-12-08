//! Integration tests for preview RPCs, the loopback tunnel, and the sandboxed proxy.

use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::OriginalUri;
use axum::extract::ws::{WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use kingscode_core::NewAuthClient;
use kingscode_daemon::auth::{generate_random_hex_256, sha256_hex};
use kingscode_daemon::exposure::ExposureMode;
use kingscode_daemon::local_servers::{
    AttributionRoots, KINGSCODE_DEV_UI_PORT, RawTcpListener, attribute_listeners,
};
use kingscode_daemon::{DaemonConfig, DaemonHandle, build_router};
use kingscode_protocol::{
    ClientFrame, DiscoveredLocalServerInfo, PreviewOpenTunnelResult, RpcError, ServerFrame,
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use tower::ServiceExt;

const TEST_ORIGIN: &str = "tauri://localhost";
const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);
const REVOCATION_TIMEOUT: Duration = Duration::from_secs(1);
const TUNNEL_BYTES: &[u8] = b"\x00preview\xff\r\n";
const PROXY_MESSAGE: &str = "preview proxy websocket echo";

type ClientSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn ok_or_panic<T, E: Debug>(result: Result<T, E>, context: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{context}: {error:?}"),
    }
}

fn some_or_panic<T>(value: Option<T>, context: &str) -> T {
    match value {
        Some(value) => value,
        None => panic!("{context}: unexpected None"),
    }
}

async fn bind_loopback() -> (TcpListener, u16) {
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind loopback");
    let port = ok_or_panic(listener.local_addr(), "get loopback address").port();
    (listener, port)
}

fn attribute_test_listeners(
    addresses: impl IntoIterator<Item = SocketAddr>,
) -> Vec<DiscoveredLocalServerInfo> {
    let pid = 4242;
    let roots = AttributionRoots {
        pty_by_pid: HashMap::from([(pid, ("preview-thread".to_string(), "terminal".to_string()))]),
        ..AttributionRoots::default()
    };
    let listeners: Vec<_> = addresses
        .into_iter()
        .map(|address| RawTcpListener {
            pid,
            process_name: None,
            address: address.ip().to_string(),
            port: address.port(),
        })
        .collect();
    attribute_listeners(&listeners, &HashMap::new(), &roots, &HashSet::new(), 1)
}

fn discover_ipv4_ports(handle: &DaemonHandle, ports: &[u16]) {
    let addresses = ports
        .iter()
        .map(|port| SocketAddr::from((Ipv4Addr::LOCALHOST, *port)));
    handle
        .state()
        .set_preview_servers_for_tests(attribute_test_listeners(addresses));
}

async fn start_test_daemon() -> (tempfile::TempDir, Arc<DaemonHandle>) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "create daemon data directory");
    let (listener, _) = bind_loopback().await;
    let config = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    let handle = ok_or_panic(DaemonHandle::start(listener, config).await, "start daemon");
    (data_dir, handle)
}

async fn insert_paired_client(handle: &DaemonHandle, id: &str, scope: &str) -> String {
    insert_paired_client_with_expiry(handle, id, scope, None).await
}

async fn insert_paired_client_with_expiry(
    handle: &DaemonHandle,
    id: &str,
    scope: &str,
    expires_at_ms: Option<i64>,
) -> String {
    let token = ok_or_panic(generate_random_hex_256(), "generate client token");
    ok_or_panic(
        handle
            .state()
            .store
            .insert_auth_client(NewAuthClient {
                id: id.to_string(),
                label: id.to_string(),
                client_surface: "remote-desktop".to_string(),
                token_hash: sha256_hex(&token),
                scopes_json: json!([scope]).to_string(),
                peer_environment_id: None,
                mcp_access_json: None,
                created_at_ms: 0,
                expires_at_ms,
            })
            .await,
        "insert paired client",
    );
    token
}

async fn connect_websocket(
    handle: &DaemonHandle,
    path: &str,
    origin: Option<&str>,
    bearer: Option<&str>,
) -> Result<ClientSocket, Box<WsError>> {
    let url = format!("ws://{}{}", handle.state().expected_host, path);
    let mut request = ok_or_panic(url.into_client_request(), "build WebSocket upgrade");
    if let Some(origin) = origin {
        request.headers_mut().insert(
            header::ORIGIN,
            ok_or_panic(HeaderValue::from_str(origin), "build Origin header"),
        );
    }
    if let Some(token) = bearer {
        request.headers_mut().insert(
            header::AUTHORIZATION,
            ok_or_panic(
                HeaderValue::from_str(&format!("Bearer {token}")),
                "build Authorization header",
            ),
        );
    }

    ok_or_panic(
        timeout(SOCKET_TIMEOUT, connect_async(request)).await,
        "complete WebSocket upgrade",
    )
    .map(|(socket, _)| socket)
    .map_err(Box::new)
}

async fn send_frame(socket: &mut ClientSocket, frame: ClientFrame) {
    let text = ok_or_panic(serde_json::to_string(&frame), "serialize RPC frame");
    let sent = ok_or_panic(
        timeout(SOCKET_TIMEOUT, socket.send(WsMessage::Text(text.into()))).await,
        "wait to send RPC frame",
    );
    ok_or_panic(sent, "send RPC frame");
}

async fn read_message(socket: &mut ClientSocket) -> WsMessage {
    let message = ok_or_panic(
        timeout(SOCKET_TIMEOUT, socket.next()).await,
        "read WebSocket",
    );
    ok_or_panic(
        some_or_panic(message, "WebSocket message"),
        "receive WebSocket message",
    )
}

async fn read_server_frame(socket: &mut ClientSocket) -> ServerFrame {
    let WsMessage::Text(text) = read_message(socket).await else {
        panic!("expected a text RPC frame");
    };
    ok_or_panic(serde_json::from_str(&text), "decode server frame")
}

async fn connect_rpc(handle: &DaemonHandle, token: &str) -> ClientSocket {
    let mut socket = ok_or_panic(
        connect_websocket(handle, "/ws", Some(TEST_ORIGIN), None).await,
        "connect RPC WebSocket",
    );
    send_frame(
        &mut socket,
        ClientFrame::Auth {
            token: token.to_string(),
        },
    )
    .await;
    let response = read_server_frame(&mut socket).await;
    assert!(
        matches!(response, ServerFrame::AuthOk { .. }),
        "{response:?}"
    );
    socket
}

async fn preview_rpc(
    socket: &mut ClientSocket,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    send_frame(
        socket,
        ClientFrame::Req {
            id: method.to_string(),
            method: method.to_string(),
            params,
        },
    )
    .await;

    ok_or_panic(
        timeout(SOCKET_TIMEOUT, async {
            loop {
                if let ServerFrame::Res {
                    id,
                    ok,
                    result,
                    error,
                } = read_server_frame(socket).await
                {
                    assert_eq!(id, method);
                    return if ok {
                        Ok(some_or_panic(result, "successful preview RPC result"))
                    } else {
                        Err(some_or_panic(error, "failed preview RPC error"))
                    };
                }
            }
        })
        .await,
        "wait for preview RPC response",
    )
}

async fn open_preview(socket: &mut ClientSocket, port: u16) -> PreviewOpenTunnelResult {
    open_preview_at(socket, port, None).await
}

async fn open_preview_at(
    socket: &mut ClientSocket,
    port: u16,
    host: Option<&str>,
) -> PreviewOpenTunnelResult {
    let params = match host {
        Some(host) => json!({ "port": port, "host": host }),
        None => json!({ "port": port }),
    };
    let result = ok_or_panic(
        preview_rpc(socket, "preview.open_tunnel", params).await,
        "open preview tunnel",
    );
    let opened: PreviewOpenTunnelResult = ok_or_panic(
        serde_json::from_value(result),
        "decode preview tunnel result",
    );
    assert!(!opened.token.is_empty());
    assert_eq!(opened.port, port);
    assert_eq!(
        opened.tunnel_path,
        format!("/api/preview-tunnel/{}", opened.token)
    );
    assert!(
        proxy_token(&opened) != opened.token,
        "preview grants share a token"
    );
    opened
}

fn proxy_token(preview: &PreviewOpenTunnelResult) -> &str {
    let token = some_or_panic(
        preview
            .proxy_path
            .strip_prefix("/api/preview-proxy/")
            .and_then(|path| path.strip_suffix('/')),
        "extract proxy token",
    );
    assert!(!token.is_empty() && !token.contains('/'));
    token
}

async fn close_preview(socket: &mut ClientSocket, token: &str) {
    assert_eq!(
        ok_or_panic(
            preview_rpc(socket, "preview.close_tunnel", json!({ "token": token })).await,
            "close preview tunnel",
        ),
        json!({})
    );
}

fn assert_rpc_error(result: Result<Value, RpcError>, code: &str) {
    match result {
        Err(error) => assert_eq!(error.code, code),
        Ok(value) => panic!("expected RPC error {code}, got {value:?}"),
    }
}

fn assert_upgrade_rejected(result: Result<ClientSocket, Box<WsError>>, status: StatusCode) {
    let Err(error) = result else {
        panic!("expected WebSocket upgrade to be rejected");
    };
    match *error {
        WsError::Http(response) => assert_eq!(response.status(), status, "{response:?}"),
        error => panic!("expected HTTP rejection of WebSocket upgrade, got {error:?}"),
    }
}

async fn assert_socket_closed(socket: &mut ClientSocket) {
    let message = ok_or_panic(
        timeout(REVOCATION_TIMEOUT, socket.next()).await,
        "wait for preview socket to close",
    );
    assert!(
        matches!(message, None | Some(Ok(WsMessage::Close(_))) | Some(Err(_))),
        "expected preview socket to close, got {message:?}",
    );
}

async fn assert_tunnel_echo(socket: &mut ClientSocket) {
    ok_or_panic(
        timeout(SOCKET_TIMEOUT, async {
            ok_or_panic(
                socket
                    .send(WsMessage::Binary(Bytes::from_static(TUNNEL_BYTES)))
                    .await,
                "send tunnel bytes",
            );
            let mut echoed = Vec::new();
            // TCP may split the bytes across multiple binary WebSocket frames.
            while echoed.len() < TUNNEL_BYTES.len() {
                let WsMessage::Binary(bytes) = read_message(socket).await else {
                    panic!("expected binary tunnel data");
                };
                echoed.extend_from_slice(&bytes);
            }
            assert_eq!(echoed, TUNNEL_BYTES);
        })
        .await,
        "round trip through TCP tunnel",
    );
}

async fn assert_proxy_echo(socket: &mut ClientSocket) {
    let sent = ok_or_panic(
        timeout(
            SOCKET_TIMEOUT,
            socket.send(WsMessage::Text(PROXY_MESSAGE.into())),
        )
        .await,
        "wait to send proxy WebSocket message",
    );
    ok_or_panic(sent, "send proxy WebSocket message");
    assert_eq!(
        read_message(socket).await,
        WsMessage::Text(PROXY_MESSAGE.into())
    );
}

async fn echo_tcp_connection(listener: TcpListener) {
    let (stream, _) = ok_or_panic(listener.accept().await, "accept TCP tunnel connection");
    echo_tcp_stream(stream).await;
}

async fn echo_tcp_stream(mut stream: TcpStream) {
    let (mut reader, mut writer) = stream.split();
    ok_or_panic(
        tokio::io::copy(&mut reader, &mut writer).await,
        "echo tunnel TCP bytes",
    );
}

async fn echo_websocket(mut socket: WebSocket) {
    while let Some(Ok(message)) = socket.recv().await {
        if socket.send(message).await.is_err() {
            break;
        }
    }
}

async fn inspect_proxy_request(
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let observations = json!({
        "upstreamUri": uri.to_string(),
        "method": method.as_str(),
        "body": String::from_utf8_lossy(&body),
        "sawCookie": headers.contains_key(header::COOKIE),
        "sawAuthorization": headers.contains_key(header::AUTHORIZATION),
        "host": headers.get(header::HOST).and_then(|value| value.to_str().ok()),
    });
    (
        [
            (header::CONTENT_TYPE, "text/html"),
            (header::SET_COOKIE, "upstream=secret; Path=/"),
            (
                header::CONTENT_SECURITY_POLICY,
                "sandbox allow-scripts allow-same-origin",
            ),
        ],
        observations.to_string(),
    )
        .into_response()
}

async fn start_proxy_upstream() -> (u16, tokio::task::JoinHandle<()>) {
    let (listener, port) = bind_loopback().await;
    let app = Router::new()
        .route(
            "/echo-ws",
            get(|upgrade: WebSocketUpgrade| async move { upgrade.on_upgrade(echo_websocket) }),
        )
        .route(
            "/stream",
            get(|| async {
                let first = futures_util::stream::iter([Ok::<_, std::io::Error>(
                    Bytes::from_static(b"preview body"),
                )]);
                Body::from_stream(first.chain(futures_util::stream::pending()))
            }),
        )
        .fallback(inspect_proxy_request);
    let app = [
        (
            "/redirect",
            format!("http://127.0.0.1:{port}/landing?via=preview#target"),
        ),
        ("/nested/relative", "landing?via=preview#target".to_string()),
        (
            "/nested/root-relative",
            "/landing?via=preview#target".to_string(),
        ),
        ("/external", "//example.test/landing".to_string()),
        ("/other-port", "http://127.0.0.1:0/landing".to_string()),
        ("/other-family", format!("http://[::1]:{port}/landing")),
    ]
    .into_iter()
    .fold(app, |app, (path, location)| {
        app.route(
            path,
            get(move || async move { (StatusCode::FOUND, [(header::LOCATION, location)]) }),
        )
    });
    let task = tokio::spawn(async move {
        ok_or_panic(axum::serve(listener, app).await, "serve preview upstream");
    });
    (port, task)
}

async fn send_http_request(
    app: &Router,
    handle: &DaemonHandle,
    method: Method,
    path: &str,
    headers: &[(header::HeaderName, &str)],
    body: Body,
) -> Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, &handle.state().expected_host);
    for (name, value) in headers {
        builder = builder.header(name, *value);
    }
    let request = ok_or_panic(builder.body(body), "build HTTP request");
    ok_or_panic(
        ok_or_panic(
            timeout(SOCKET_TIMEOUT, app.clone().oneshot(request)).await,
            "handle HTTP request",
        ),
        "route HTTP request",
    )
}

async fn read_json_response(response: Response) -> Value {
    let bytes = ok_or_panic(
        ok_or_panic(
            timeout(SOCKET_TIMEOUT, to_bytes(response.into_body(), 64 * 1024)).await,
            "read HTTP response",
        ),
        "read HTTP response bytes",
    );
    ok_or_panic(serde_json::from_slice(&bytes), "decode HTTP response")
}

#[tokio::test]
async fn preview_rpcs_require_scope_and_a_discovered_port() {
    let (_data_dir, handle) = start_test_daemon().await;
    let (_upstream, port) = bind_loopback().await;
    let owner_token = handle.state().token.as_str();
    let scoped_token = insert_paired_client(&handle, "preview-client", "preview:operate").await;
    let unscoped_token =
        insert_paired_client(&handle, "orchestration-client", "orchestration:operate").await;
    let mut owner = connect_rpc(&handle, owner_token).await;
    let mut scoped = connect_rpc(&handle, &scoped_token).await;
    let mut unscoped = connect_rpc(&handle, &unscoped_token).await;

    assert_rpc_error(
        preview_rpc(&mut owner, "preview.open_tunnel", json!({ "port": port })).await,
        "preview_target_not_allowed",
    );

    let (_lan_listener, lan_port) = bind_loopback().await;
    let mut policy = handle.state().exposure.policy();
    policy.mode = ExposureMode::Lan;
    policy.lan_port = lan_port;
    handle.state().exposure.set_policy_for_tests(policy);
    for reserved_port in [handle.state().port, lan_port, KINGSCODE_DEV_UI_PORT] {
        discover_ipv4_ports(&handle, &[reserved_port]);
        assert_rpc_error(
            preview_rpc(
                &mut owner,
                "preview.open_tunnel",
                json!({ "port": reserved_port }),
            )
            .await,
            "preview_target_not_allowed",
        );
    }

    discover_ipv4_ports(&handle, &[port]);
    assert_rpc_error(
        preview_rpc(
            &mut unscoped,
            "preview.open_tunnel",
            json!({ "port": port }),
        )
        .await,
        "forbidden",
    );
    let owner_preview = open_preview(&mut owner, port).await;
    let scoped_preview = open_preview(&mut scoped, port).await;
    assert_ne!(owner_preview.token, scoped_preview.token);

    assert_rpc_error(
        preview_rpc(
            &mut unscoped,
            "preview.close_tunnel",
            json!({ "token": scoped_preview.token }),
        )
        .await,
        "forbidden",
    );
    close_preview(&mut scoped, &scoped_preview.token).await;
    close_preview(&mut scoped, &scoped_preview.token).await;
    close_preview(&mut owner, &owner_preview.token).await;

    drop((owner, scoped, unscoped));
    handle.shutdown().await;
}

#[tokio::test]
async fn tcp_tunnel_requires_matching_auth_and_close_rpc_invalidates_token() {
    let (_data_dir, handle) = start_test_daemon().await;
    let app = build_router(Arc::clone(handle.state()));
    let (listener, port) = bind_loopback().await;
    discover_ipv4_ports(&handle, &[port]);
    let client_token = insert_paired_client(&handle, "tunnel-client", "preview:operate").await;
    let other_token =
        insert_paired_client(&handle, "other-preview-client", "preview:operate").await;
    let mut rpc = connect_rpc(&handle, &client_token).await;
    let preview = open_preview(&mut rpc, port).await;
    let proxy_with_tunnel_token = format!("/api/preview-proxy/{}/", preview.token);
    let crossed = send_http_request(
        &app,
        &handle,
        Method::GET,
        &proxy_with_tunnel_token,
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(crossed.status(), StatusCode::UNAUTHORIZED);
    let tunnel_with_proxy_token = format!("/api/preview-tunnel/{}", proxy_token(&preview));

    for (path, origin, credential, expected_status) in [
        (
            preview.tunnel_path.as_str(),
            TEST_ORIGIN,
            None,
            StatusCode::UNAUTHORIZED,
        ),
        (
            &preview.tunnel_path,
            TEST_ORIGIN,
            Some("invalid-bearer"),
            StatusCode::UNAUTHORIZED,
        ),
        (
            &preview.tunnel_path,
            TEST_ORIGIN,
            Some(other_token.as_str()),
            StatusCode::UNAUTHORIZED,
        ),
        (
            "/api/preview-tunnel/invalid-token",
            TEST_ORIGIN,
            Some(client_token.as_str()),
            StatusCode::UNAUTHORIZED,
        ),
        (
            &tunnel_with_proxy_token,
            TEST_ORIGIN,
            Some(client_token.as_str()),
            StatusCode::UNAUTHORIZED,
        ),
        (
            &preview.tunnel_path,
            "null",
            Some(client_token.as_str()),
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_upgrade_rejected(
            connect_websocket(&handle, path, Some(origin), credential).await,
            expected_status,
        );
    }

    let upstream_task = tokio::spawn(echo_tcp_connection(listener));
    let mut tunnel = ok_or_panic(
        connect_websocket(&handle, &preview.tunnel_path, None, Some(&client_token)).await,
        "connect preview tunnel",
    );
    assert_tunnel_echo(&mut tunnel).await;
    close_preview(&mut rpc, &preview.token).await;
    assert_socket_closed(&mut tunnel).await;
    assert_upgrade_rejected(
        connect_websocket(&handle, &preview.tunnel_path, None, Some(&client_token)).await,
        StatusCode::UNAUTHORIZED,
    );

    drop((rpc, tunnel));
    upstream_task.abort();
    handle.shutdown().await;
}

#[tokio::test]
async fn tcp_tunnel_uses_the_discovered_address_family() {
    let (_data_dir, handle) = start_test_daemon().await;
    let ipv6 = ok_or_panic(
        TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await,
        "bind IPv6 loopback",
    );
    let ipv6_addr = ok_or_panic(ipv6.local_addr(), "read IPv6 listener address");
    let port = ipv6_addr.port();
    let ipv4_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let ipv4 = ok_or_panic(
        TcpListener::bind(ipv4_addr).await,
        "bind IPv4 on the same port",
    );
    let owner = handle.state().token.as_str();
    let mut rpc = connect_rpc(&handle, owner).await;

    // Both sockets really listen throughout. When only IPv6 is tracked, the IPv4 socket
    // must get no connection. When both are tracked, the port-only RPC must prefer IPv4.
    for (addresses, hosts, requested, expected) in [
        (vec![ipv6_addr], vec!["[::1]"], None, &ipv6),
        (vec![ipv4_addr], vec!["127.0.0.1"], None, &ipv4),
        (
            vec![ipv6_addr, ipv4_addr],
            vec!["127.0.0.1", "[::1]"],
            Some("localhost"),
            &ipv4,
        ),
        (
            vec![ipv6_addr, ipv4_addr],
            vec!["127.0.0.1", "[::1]"],
            Some("[::1]"),
            &ipv6,
        ),
    ] {
        let servers = attribute_test_listeners(addresses);
        assert_eq!(
            servers
                .iter()
                .map(|server| server.host.as_str())
                .collect::<Vec<_>>(),
            hosts
        );
        handle.state().set_preview_servers_for_tests(servers);
        let preview = open_preview_at(&mut rpc, port, requested).await;
        let mut tunnel = ok_or_panic(
            connect_websocket(&handle, &preview.tunnel_path, None, Some(owner)).await,
            "connect address-family preview tunnel",
        );
        let accepted = ok_or_panic(
            timeout(SOCKET_TIMEOUT, expected.accept()).await,
            "wait for expected upstream listener",
        );
        let (stream, _) = ok_or_panic(accepted, "accept address-family connection");
        let echo = tokio::spawn(echo_tcp_stream(stream));
        assert_tunnel_echo(&mut tunnel).await;
        close_preview(&mut rpc, &preview.token).await;
        assert_socket_closed(&mut tunnel).await;
        echo.abort();
    }

    discover_ipv4_ports(&handle, &[port]);
    for host in ["[::1]", "0.0.0.0", "example.test"] {
        assert_rpc_error(
            preview_rpc(
                &mut rpc,
                "preview.open_tunnel",
                json!({ "port": port, "host": host }),
            )
            .await,
            "preview_target_not_allowed",
        );
    }

    drop(rpc);
    handle.shutdown().await;
}

#[tokio::test]
async fn listening_port_removed_from_discovery_is_rejected_by_both_transports() {
    let (_data_dir, handle) = start_test_daemon().await;
    let app = build_router(Arc::clone(handle.state()));
    let (listener, port) = bind_loopback().await;
    discover_ipv4_ports(&handle, &[port]);
    let owner = handle.state().token.as_str();
    let mut rpc = connect_rpc(&handle, owner).await;
    let preview = open_preview(&mut rpc, port).await;

    // Leave the socket bound to model an undiscovered service occupying the port.
    // Discovery can still contain that port on the other address family.
    handle
        .state()
        .set_preview_servers_for_tests(attribute_test_listeners([SocketAddr::from((
            Ipv6Addr::LOCALHOST,
            port,
        ))]));
    let response = send_http_request(
        &app,
        &handle,
        Method::GET,
        &preview.proxy_path,
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let mut tunnel = ok_or_panic(
        connect_websocket(&handle, &preview.tunnel_path, None, Some(owner)).await,
        "upgrade tunnel before attempting the upstream connection",
    );
    assert_socket_closed(&mut tunnel).await;
    assert!(
        timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );

    drop(rpc);
    handle.shutdown().await;
}

#[tokio::test]
async fn proxy_sends_the_pinned_ipv6_authority_as_host() {
    let (_data_dir, handle) = start_test_daemon().await;
    let app = build_router(Arc::clone(handle.state()));
    let listener = ok_or_panic(
        TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await,
        "bind IPv6 loopback",
    );
    let addr = ok_or_panic(listener.local_addr(), "read IPv6 address");
    handle
        .state()
        .set_preview_servers_for_tests(attribute_test_listeners([addr]));
    let upstream = tokio::spawn(async move {
        let router = Router::new().fallback(inspect_proxy_request);
        ok_or_panic(axum::serve(listener, router).await, "serve IPv6 upstream");
    });
    let mut rpc = connect_rpc(&handle, handle.state().token.as_str()).await;
    let preview = open_preview_at(&mut rpc, addr.port(), Some("[::1]")).await;
    let response = send_http_request(
        &app,
        &handle,
        Method::GET,
        &preview.proxy_path,
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        read_json_response(response).await.get("host"),
        Some(&json!(addr.to_string()))
    );

    drop(rpc);
    upstream.abort();
    handle.shutdown().await;
}

#[tokio::test]
async fn proxy_sandboxes_http_strips_credentials_and_rewrites_redirects() {
    let (_data_dir, handle) = start_test_daemon().await;
    let app = build_router(Arc::clone(handle.state()));
    let (port, upstream_task) = start_proxy_upstream().await;
    discover_ipv4_ports(&handle, &[port]);
    let owner_token = handle.state().token.as_str();
    let bearer = format!("Bearer {owner_token}");
    let mut rpc = connect_rpc(&handle, owner_token).await;
    let preview = open_preview(&mut rpc, port).await;

    let root = send_http_request(
        &app,
        &handle,
        Method::GET,
        &preview.proxy_path,
        &[(header::ORIGIN, "null")],
        Body::empty(),
    )
    .await;
    assert_eq!(root.status(), StatusCode::OK);
    assert_eq!(
        read_json_response(root).await.get("upstreamUri"),
        Some(&json!("/"))
    );

    let response = send_http_request(
        &app,
        &handle,
        Method::PATCH,
        &format!("{}inspect?q=preview", preview.proxy_path),
        &[
            (header::ORIGIN, "null"),
            (header::AUTHORIZATION, &bearer),
            (
                header::COOKIE,
                "kingscode_session=private; other=also-private",
            ),
        ],
        Body::from("preview request body"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    let sandbox = response
        .headers()
        .get_all(header::CONTENT_SECURITY_POLICY)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|policy| policy.split(';'))
        .any(|directive| {
            let mut words = directive.split_ascii_whitespace();
            words.next() == Some("sandbox") && !words.any(|word| word == "allow-same-origin")
        });
    assert!(
        sandbox,
        "missing isolated sandbox CSP: {:?}",
        response.headers()
    );
    assert_eq!(
        read_json_response(response).await,
        json!({
            "upstreamUri": "/inspect?q=preview",
            "method": "PATCH",
            "body": "preview request body",
            "sawCookie": false,
            "sawAuthorization": false,
            "host": format!("127.0.0.1:{port}"),
        }),
    );

    for (path, origin) in [
        ("/api/auth/clients", "null"),
        (preview.proxy_path.as_str(), "https://foreign.example"),
    ] {
        let response = send_http_request(
            &app,
            &handle,
            Method::GET,
            path,
            &[(header::ORIGIN, origin), (header::AUTHORIZATION, &bearer)],
            Body::empty(),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "{path} from {origin}"
        );
    }

    // Bypass client URL normalization so the router gets the traversal-shaped path as sent.
    let traversal_tail = "../../../api/auth/clients";
    let traversal_path = format!("{}{traversal_tail}", preview.proxy_path);
    let traversal = send_http_request(
        &app,
        &handle,
        Method::GET,
        &traversal_path,
        &[(header::ORIGIN, "null"), (header::AUTHORIZATION, &bearer)],
        Body::empty(),
    )
    .await;
    if traversal.status().is_success() {
        let body = read_json_response(traversal).await;
        assert!(
            body.get("upstreamUri").is_some(),
            "expected upstream response, got {body}"
        );
    } else {
        assert!(
            traversal.status().is_client_error(),
            "unexpected traversal response: {}",
            traversal.status()
        );
    }

    let invalid_path = format!("/api/preview-proxy/invalid-token/{traversal_tail}");
    let invalid = send_http_request(
        &app,
        &handle,
        Method::GET,
        &invalid_path,
        &[(header::ORIGIN, "null"), (header::AUTHORIZATION, &bearer)],
        Body::empty(),
    )
    .await;
    assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);

    for (path, destination) in [
        ("redirect", Some("landing?via=preview#target")),
        ("nested/relative", Some("nested/landing?via=preview#target")),
        ("nested/root-relative", Some("landing?via=preview#target")),
        ("external", None),
        ("other-port", None),
        ("other-family", None),
    ] {
        let redirect = send_http_request(
            &app,
            &handle,
            Method::GET,
            &format!("{}{path}", preview.proxy_path),
            &[(header::ORIGIN, "null")],
            Body::empty(),
        )
        .await;
        assert_eq!(redirect.status(), StatusCode::FOUND);
        let expected_location =
            destination.map(|destination| format!("{}{destination}", preview.proxy_path));
        assert_eq!(
            redirect
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            expected_location.as_deref(),
            "{path}"
        );
    }

    close_preview(&mut rpc, &preview.token).await;
    let closed = send_http_request(
        &app,
        &handle,
        Method::GET,
        &preview.proxy_path,
        &[(header::ORIGIN, "null")],
        Body::empty(),
    )
    .await;
    assert_eq!(closed.status(), StatusCode::UNAUTHORIZED);

    drop(rpc);
    upstream_task.abort();
    handle.shutdown().await;
}

#[tokio::test]
async fn proxy_response_body_outlives_header_timeout() {
    let (_data_dir, handle) = start_test_daemon().await;
    let app = build_router(Arc::clone(handle.state()));
    let (listener, port) = bind_loopback().await;
    let release_body = Arc::new(tokio::sync::Notify::new());
    let upstream_signal = Arc::clone(&release_body);
    let upstream = tokio::spawn(async move {
        let route = Router::new().route(
            "/",
            get(move || {
                let signal = Arc::clone(&upstream_signal);
                async move {
                    Body::from_stream(futures_util::stream::once(async move {
                        signal.notified().await;
                        Ok::<_, std::io::Error>(Bytes::from_static(b"late chunk"))
                    }))
                }
            }),
        );
        let _ = axum::serve(listener, route).await;
    });
    discover_ipv4_ports(&handle, &[port]);
    let mut rpc = connect_rpc(&handle, handle.state().token.as_str()).await;
    let preview = open_preview(&mut rpc, port).await;
    let response = send_http_request(
        &app,
        &handle,
        Method::GET,
        &preview.proxy_path,
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::task::yield_now().await;
    tokio::time::resume();
    release_body.notify_one();
    let bytes = ok_or_panic(
        to_bytes(response.into_body(), 64).await,
        "read delayed preview body",
    );
    assert_eq!(bytes.as_ref(), b"late chunk");

    drop(rpc);
    upstream.abort();
    handle.shutdown().await;
}

#[tokio::test]
async fn proxy_grant_stops_working_when_the_minting_session_expires() {
    let (_data_dir, handle) = start_test_daemon().await;
    let app = build_router(Arc::clone(handle.state()));
    let (port, upstream) = start_proxy_upstream().await;
    discover_ipv4_ports(&handle, &[port]);
    let expires_at_ms = jiff::Timestamp::now().as_millisecond() + 2_000;
    let client = insert_paired_client_with_expiry(
        &handle,
        "expiring-preview-client",
        "preview:operate",
        Some(expires_at_ms),
    )
    .await;
    let mut rpc = connect_rpc(&handle, &client).await;
    let preview = open_preview(&mut rpc, port).await;
    let response = send_http_request(
        &app,
        &handle,
        Method::GET,
        &preview.proxy_path,
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let remaining_ms = expires_at_ms.saturating_sub(jiff::Timestamp::now().as_millisecond());
    tokio::time::sleep(Duration::from_millis(
        remaining_ms.max(0).unsigned_abs() + 20,
    ))
    .await;
    let response = send_http_request(
        &app,
        &handle,
        Method::GET,
        &preview.proxy_path,
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    drop(rpc);
    upstream.abort();
    handle.shutdown().await;
}

#[tokio::test]
async fn revoking_client_closes_active_tunnel_and_proxy_streams_and_invalidates_tokens() {
    let (_data_dir, handle) = start_test_daemon().await;
    let app = build_router(Arc::clone(handle.state()));
    let (listener, tunnel_port) = bind_loopback().await;
    let (proxy_port, proxy_task) = start_proxy_upstream().await;
    discover_ipv4_ports(&handle, &[tunnel_port, proxy_port]);
    let client_id = "revocable-preview-client";
    let client_token = insert_paired_client(&handle, client_id, "preview:operate").await;
    let mut rpc = connect_rpc(&handle, &client_token).await;
    let tunnel_preview = open_preview(&mut rpc, tunnel_port).await;
    let proxy_preview = open_preview(&mut rpc, proxy_port).await;

    let tunnel_task = tokio::spawn(echo_tcp_connection(listener));
    let mut tunnel = ok_or_panic(
        connect_websocket(
            &handle,
            &tunnel_preview.tunnel_path,
            None,
            Some(&client_token),
        )
        .await,
        "connect client tunnel",
    );
    let proxy_ws_path = format!("{}echo-ws", proxy_preview.proxy_path);
    let mut proxy = ok_or_panic(
        connect_websocket(&handle, &proxy_ws_path, Some("null"), None).await,
        "connect client proxy WebSocket",
    );
    assert_tunnel_echo(&mut tunnel).await;
    assert_proxy_echo(&mut proxy).await;
    let response = send_http_request(
        &app,
        &handle,
        Method::GET,
        &format!("{}stream", proxy_preview.proxy_path),
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let first = ok_or_panic(
        timeout(SOCKET_TIMEOUT, body.next()).await,
        "wait for first body chunk",
    );
    assert_eq!(
        ok_or_panic(some_or_panic(first, "first body chunk"), "read body chunk"),
        b"preview body"[..]
    );

    let bearer = format!("Bearer {}", handle.state().token.as_str());
    let response = send_http_request(
        &app,
        &handle,
        Method::POST,
        "/api/auth/clients/revoke",
        &[
            (header::ORIGIN, TEST_ORIGIN),
            (header::AUTHORIZATION, &bearer),
            (header::CONTENT_TYPE, "application/json"),
        ],
        Body::from(json!({ "sessionId": client_id }).to_string()),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        read_json_response(response).await,
        json!({ "revoked": true })
    );

    tokio::join!(
        assert_socket_closed(&mut tunnel),
        assert_socket_closed(&mut proxy)
    );
    assert!(
        ok_or_panic(
            timeout(REVOCATION_TIMEOUT, body.next()).await,
            "stop revoked response body"
        )
        .is_none()
    );
    assert_upgrade_rejected(
        connect_websocket(
            &handle,
            &tunnel_preview.tunnel_path,
            None,
            Some(&client_token),
        )
        .await,
        StatusCode::UNAUTHORIZED,
    );
    assert_upgrade_rejected(
        connect_websocket(&handle, &proxy_ws_path, Some("null"), None).await,
        StatusCode::UNAUTHORIZED,
    );
    let response = send_http_request(
        &app,
        &handle,
        Method::GET,
        &tunnel_preview.proxy_path,
        &[(header::ORIGIN, "null")],
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    drop((rpc, tunnel, proxy));
    tunnel_task.abort();
    proxy_task.abort();
    handle.shutdown().await;
}
