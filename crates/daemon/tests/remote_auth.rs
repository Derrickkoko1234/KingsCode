//! Integration tests for remote-control pairing, OAuth token exchange, browser
//! cookie sessions, brute-force rate limiting, scoped HTTP/WS authorization,
//! single-use WebSocket tickets, instant socket kill on revoke, and `auth.access` streaming.

use std::fmt::Debug;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use kingscode_core::NewAuthPairingToken;
use kingscode_daemon::auth::{AuthContext, WsTicketUse, normalize_pairing_code, sha256_hex};
use kingscode_daemon::{DaemonConfig, DaemonHandle, build_router};
use kingscode_protocol::{ClientFrame, RpcError, ServerFrame};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tower::ServiceExt;

const TEST_ORIGIN: &str = "tauri://localhost";
const GRANT_TYPE_EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const TOKEN_TYPE_BOOTSTRAP: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";
const TOKEN_TYPE_ACCESS: &str = "urn:ietf:params:oauth:token-type:access_token";

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

fn some_or_panic<T>(opt: Option<T>, ctx: &str) -> T {
    match opt {
        Some(val) => val,
        None => panic!("{ctx}: unexpected None"),
    }
}

async fn start_test_daemon() -> (tempfile::TempDir, Arc<DaemonHandle>) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind listener");
    let cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
    (data_dir, handle)
}

fn peer_addr(last_octet: u8) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, last_octet)), 40_000)
}

#[allow(clippy::too_many_arguments)]
async fn send_json_request(
    app: &axum::Router,
    host: &str,
    method: Method,
    uri: &str,
    bearer: Option<&str>,
    cookie: Option<&str>,
    peer: Option<SocketAddr>,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, host)
        .header(header::ORIGIN, TEST_ORIGIN);
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(cookie_value) = cookie {
        builder = builder.header(header::COOKIE, cookie_value);
    }
    let payload = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            ok_or_panic(serde_json::to_vec(&value), "serialize json body")
        }
        None => Vec::new(),
    };
    let mut request = ok_or_panic(builder.body(Body::from(payload)), "build request");
    if let Some(addr) = peer {
        request.extensions_mut().insert(ConnectInfo(addr));
    }
    let response = ok_or_panic(app.clone().oneshot(request).await, "oneshot");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = ok_or_panic(
        to_bytes(response.into_body(), 1024 * 1024).await,
        "read body",
    );
    let json_body = if bytes.is_empty() {
        Value::Null
    } else {
        ok_or_panic(serde_json::from_slice(&bytes), "parse response json")
    };
    (status, headers, json_body)
}

async fn send_oauth_form_exchange(
    app: &axum::Router,
    host: &str,
    peer: SocketAddr,
    params: &[(&str, &str)],
    extra_headers: &[(&str, &str)],
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in params {
        serializer.append_pair(key, value);
    }
    let encoded = serializer.finish();

    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/oauth/token")
        .header(header::HOST, host)
        .header(header::ORIGIN, TEST_ORIGIN)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    for (name, value) in extra_headers {
        builder = builder.header(*name, *value);
    }
    let mut request = ok_or_panic(builder.body(Body::from(encoded)), "build oauth request");
    request.extensions_mut().insert(ConnectInfo(peer));
    let response = ok_or_panic(app.clone().oneshot(request).await, "oauth oneshot");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = ok_or_panic(
        to_bytes(response.into_body(), 1024 * 1024).await,
        "read oauth body",
    );
    let json_body = ok_or_panic(serde_json::from_slice(&bytes), "parse oauth response json");
    (status, headers, json_body)
}

async fn connect_ws_expect_result(
    ws_url: &str,
    token: &str,
) -> (
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    ServerFrame,
) {
    let mut request = ok_or_panic(ws_url.into_client_request(), "ws request");
    request.headers_mut().insert(
        header::ORIGIN,
        ok_or_panic(header::HeaderValue::from_str(TEST_ORIGIN), "origin header"),
    );
    let (mut ws, _) = ok_or_panic(
        tokio_tungstenite::connect_async(request).await,
        "connect ws",
    );
    let auth_frame = ok_or_panic(
        serde_json::to_string(&ClientFrame::Auth {
            token: token.to_string(),
        }),
        "serialize auth frame",
    );
    ok_or_panic(
        ws.send(WsMessage::Text(auth_frame.into())).await,
        "send auth",
    );

    let first_msg = ok_or_panic(
        some_or_panic(ws.next().await, "wait for auth reply"),
        "ws auth reply error",
    );
    let WsMessage::Text(txt) = first_msg else {
        panic!("expected text auth reply frame");
    };
    let parsed: ServerFrame = ok_or_panic(serde_json::from_str(&txt), "parse auth reply");
    (ws, parsed)
}

async fn connect_ws_authenticated(
    ws_url: &str,
    token: &str,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let (ws, frame) = connect_ws_expect_result(ws_url, token).await;
    assert!(
        matches!(frame, ServerFrame::AuthOk { .. }),
        "expected AuthOk, got {frame:?}"
    );
    ws
}

async fn ws_rpc_raw(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    req_id: &str,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    let raw = ok_or_panic(
        serde_json::to_string(&ClientFrame::Req {
            id: req_id.to_string(),
            method: method.to_string(),
            params,
        }),
        "serialize rpc req",
    );
    ok_or_panic(ws.send(WsMessage::Text(raw.into())).await, "send rpc req");

    loop {
        let msg = ok_or_panic(some_or_panic(ws.next().await, "ws next"), "ws read error");
        let WsMessage::Text(txt) = msg else {
            continue;
        };
        let frame: ServerFrame = ok_or_panic(serde_json::from_str(&txt), "parse server frame");
        if let ServerFrame::Res {
            id,
            ok,
            result,
            error,
        } = frame
            && id == req_id
        {
            if ok {
                return Ok(match result {
                    Some(v) => v,
                    None => Value::Null,
                });
            }
            return Err(some_or_panic(error, "expected RpcError on !ok response"));
        }
    }
}

#[tokio::test]
async fn pairing_exchange_session_inspection_and_replay_or_expired_rejection() {
    let (_data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();
    let owner_token = state.token.as_str().to_string();

    // Unauthenticated session endpoint returns descriptor with authenticated: false.
    let (status, _, session_anon) = send_json_request(
        &app,
        &host,
        Method::GET,
        "/api/auth/session",
        None,
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        session_anon.get("authenticated").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        session_anon
            .pointer("/auth/sessionCookieName")
            .and_then(Value::as_str),
        Some("kingscode_session")
    );

    // Owner creates a scoped pairing code.
    let (status, _, created) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/pairing-token",
        Some(&owner_token),
        None,
        None,
        Some(json!({
            "label": "Remote Laptop",
            "scopes": ["orchestration:read", "diagnostics:read"],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let raw_code = some_or_panic(
        created.get("credential").and_then(Value::as_str),
        "credential",
    )
    .to_string();
    assert_eq!(raw_code.len(), 12);

    // Format with dashes and lowercase to verify case-insensitive/separator normalization.
    let formatted_code = format!(
        "{}-{}-{}",
        some_or_panic(raw_code.get(0..4), "code slice 1").to_ascii_lowercase(),
        some_or_panic(raw_code.get(4..8), "code slice 2").to_ascii_lowercase(),
        some_or_panic(raw_code.get(8..12), "code slice 3").to_ascii_lowercase(),
    );

    // DPoP header and access_token renewal must be rejected as unsupported (400).
    let (dpop_status, _, dpop_err) = send_oauth_form_exchange(
        &app,
        &host,
        peer_addr(10),
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", &formatted_code),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
        ],
        &[("dpop", "fake-dpop-proof")],
    )
    .await;
    assert_eq!(dpop_status, StatusCode::BAD_REQUEST);
    assert_eq!(
        dpop_err.get("_tag").and_then(Value::as_str),
        Some("EnvironmentRequestInvalidError")
    );

    let (renew_status, _, _) = send_oauth_form_exchange(
        &app,
        &host,
        peer_addr(10),
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", "some-token"),
            ("subject_token_type", TOKEN_TYPE_ACCESS),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
        ],
        &[],
    )
    .await;
    assert_eq!(renew_status, StatusCode::BAD_REQUEST);

    // Valid form-urlencoded token exchange succeeds.
    let (exchange_status, _, token_res) = send_oauth_form_exchange(
        &app,
        &host,
        peer_addr(10),
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", &formatted_code),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
            ("client_device_type", "desktop"),
        ],
        &[],
    )
    .await;
    assert_eq!(exchange_status, StatusCode::OK);
    let access_token = some_or_panic(
        token_res.get("access_token").and_then(Value::as_str),
        "access_token",
    )
    .to_string();
    assert_eq!(
        token_res.get("token_type").and_then(Value::as_str),
        Some("Bearer")
    );
    assert_eq!(
        token_res.get("issued_token_type").and_then(Value::as_str),
        Some(TOKEN_TYPE_ACCESS)
    );
    assert_eq!(
        token_res.get("scope").and_then(Value::as_str),
        Some("orchestration:read diagnostics:read")
    );

    // `/api/auth/session` with the new bearer token reports authenticated + scopes + permissions.
    let (sess_status, _, sess_json) = send_json_request(
        &app,
        &host,
        Method::GET,
        "/api/auth/session",
        Some(&access_token),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(sess_status, StatusCode::OK);
    assert_eq!(
        sess_json.get("authenticated").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        sess_json.get("sessionMethod").and_then(Value::as_str),
        Some("bearer-access-token")
    );
    assert!(sess_json.get("sessionId").and_then(Value::as_str).is_some());
    assert!(sess_json.get("expiresAt").and_then(Value::as_str).is_some());
    assert_eq!(
        sess_json.get("scopes"),
        Some(&json!(["orchestration:read"]))
    );
    assert_eq!(
        sess_json.get("permissions"),
        Some(&json!(["orchestration:read", "diagnostics:read"]))
    );

    // Replaying the already-used pairing code must fail with 401.
    let (replay_status, _, replay_body) = send_oauth_form_exchange(
        &app,
        &host,
        peer_addr(11),
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", &raw_code),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
        ],
        &[],
    )
    .await;
    assert_eq!(replay_status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        replay_body.get("_tag").and_then(Value::as_str),
        Some("EnvironmentAuthInvalidError")
    );
    assert_eq!(
        replay_body.get("reason").and_then(Value::as_str),
        Some("invalid_credential")
    );

    // Expired pairing code must be rejected with 401.
    let expired_code = "ABCD2345EFGH";
    let past_ms = 1_000_000i64;
    ok_or_panic(
        state
            .store
            .insert_auth_pairing_token(NewAuthPairingToken {
                id: "expired-pair".to_string(),
                token_hash: sha256_hex(&normalize_pairing_code(expired_code)),
                label: "Expired".to_string(),
                scopes_json: r#"["orchestration:read"]"#.to_string(),
                client_kind: "client".to_string(),
                peer_access_json: None,
                max_uses: 1,
                expires_at_ms: past_ms,
                created_at_ms: past_ms - 60_000,
            })
            .await,
        "insert expired pairing token",
    );
    let (exp_status, _, exp_body) = send_oauth_form_exchange(
        &app,
        &host,
        peer_addr(12),
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", expired_code),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
        ],
        &[],
    )
    .await;
    assert_eq!(exp_status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        exp_body.get("reason").and_then(Value::as_str),
        Some("invalid_credential")
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn concurrent_pairing_exchanges_share_the_tcp_peer_budget() {
    let (_data_dir, handle) = start_test_daemon().await;
    let state = handle.state();
    let app = build_router(Arc::clone(state));
    let host = state.expected_host.as_str();
    let app = &app;
    let attempts = (0..30).map(|index| async move {
        // Distinct source ports still belong to the same TCP peer IP budget.
        let mut peer = peer_addr(52);
        peer.set_port(peer.port() + index);
        if index % 2 == 0 {
            send_oauth_form_exchange(
                app,
                host,
                peer,
                &[
                    ("grant_type", GRANT_TYPE_EXCHANGE),
                    ("subject_token", "ZZZZZZZZZZZZ"),
                    ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
                    ("requested_token_type", TOKEN_TYPE_ACCESS),
                ],
                &[],
            )
            .await
            .0
        } else {
            send_json_request(
                app,
                host,
                Method::POST,
                "/api/auth/browser-session",
                None,
                None,
                Some(peer),
                Some(json!({"credential": "ZZZZZZZZZZZZ"})),
            )
            .await
            .0
        }
    });
    let statuses = futures_util::future::join_all(attempts).await;
    assert_eq!(
        statuses
            .iter()
            .filter(|&&status| status == StatusCode::UNAUTHORIZED)
            .count(),
        10
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|&&status| status == StatusCode::TOO_MANY_REQUESTS)
            .count(),
        20
    );
    handle.shutdown().await;
}

#[tokio::test]
async fn pairing_brute_force_returns_429_on_eleventh_attempt_per_ip() {
    let (_data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();

    let attacker_ip = peer_addr(50);
    for attempt in 1..=10 {
        let (status, _, body) = send_oauth_form_exchange(
            &app,
            &host,
            attacker_ip,
            &[
                ("grant_type", GRANT_TYPE_EXCHANGE),
                ("subject_token", "ZZZZZZZZZZZZ"),
                ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
                ("requested_token_type", TOKEN_TYPE_ACCESS),
            ],
            &[],
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "attempt {attempt} should be 401"
        );
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("invalid_credential")
        );
    }

    // 11th attempt from the same IP is locked out with 429 + Retry-After.
    let (locked_status, locked_headers, _) = send_oauth_form_exchange(
        &app,
        &host,
        attacker_ip,
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", "ZZZZZZZZZZZZ"),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
        ],
        &[],
    )
    .await;
    assert_eq!(locked_status, StatusCode::TOO_MANY_REQUESTS);
    assert!(locked_headers.get(header::RETRY_AFTER).is_some());

    // A distinct IP is not blocked by the first IP's lockout.
    let (other_status, _, _) = send_oauth_form_exchange(
        &app,
        &host,
        peer_addr(51),
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", "YYYYYYYYYYYY"),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
        ],
        &[],
    )
    .await;
    assert_eq!(other_status, StatusCode::UNAUTHORIZED);

    handle.shutdown().await;
}

#[tokio::test]
async fn read_only_client_enforces_ws_and_http_scopes_and_instant_revoke_kills_socket() {
    let (_data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();
    let bootstrap = handle.bootstrap();
    let owner_token = state.token.as_str().to_string();

    // Create a read-only client via pairing code.
    let (status, _, created) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/pairing-token",
        Some(&owner_token),
        None,
        None,
        Some(json!({
            "label": "Read-only observer",
            "scopes": ["orchestration:read"],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let code = some_or_panic(created.get("credential").and_then(Value::as_str), "code").to_string();

    let (ex_status, _, ex_body) = send_oauth_form_exchange(
        &app,
        &host,
        peer_addr(20),
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", &code),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
        ],
        &[],
    )
    .await;
    assert_eq!(ex_status, StatusCode::OK);
    let ro_token = some_or_panic(
        ex_body.get("access_token").and_then(Value::as_str),
        "ro access_token",
    )
    .to_string();

    let (sess_status, _, sess_body) = send_json_request(
        &app,
        &host,
        Method::GET,
        "/api/auth/session",
        Some(&ro_token),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(sess_status, StatusCode::OK);
    let ro_session_id = some_or_panic(
        sess_body.get("sessionId").and_then(Value::as_str),
        "ro sessionId",
    )
    .to_string();

    // Read-only client gets 403 on `/api/auth/pairing-token` (needs access:write).
    let (forbid_status, _, forbid_body) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/pairing-token",
        Some(&ro_token),
        None,
        None,
        Some(json!({ "scopes": ["orchestration:read"] })),
    )
    .await;
    assert_eq!(forbid_status, StatusCode::FORBIDDEN);
    assert_eq!(
        forbid_body.get("_tag").and_then(Value::as_str),
        Some("EnvironmentScopeRequiredError")
    );
    assert_eq!(
        forbid_body.get("requiredScope").and_then(Value::as_str),
        Some("access:write")
    );

    // Open a real WebSocket as the read-only client.
    let mut ro_ws = connect_ws_authenticated(&bootstrap.ws_url, &ro_token).await;

    // `thread.list` succeeds (orchestration:read).
    let list_res = ws_rpc_raw(&mut ro_ws, "ro-1", "thread.list", json!({})).await;
    assert!(list_res.is_ok(), "thread.list should succeed: {list_res:?}");

    // `turn.send` returns forbidden RPC error (needs orchestration:operate).
    let send_res = ws_rpc_raw(
        &mut ro_ws,
        "ro-2",
        "turn.send",
        json!({ "threadId": "nonexistent", "text": "hello" }),
    )
    .await;
    match send_res {
        Err(err) => {
            assert_eq!(err.code, "forbidden");
            assert!(
                err.message.contains("orchestration:operate"),
                "unexpected message: {}",
                err.message
            );
        }
        Ok(val) => panic!("expected forbidden error on turn.send, got {val:?}"),
    }

    // Owner revokes the client -> open WS receives AuthErr("Session revoked") and closes within 1s.
    let (rev_status, _, rev_body) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/clients/revoke",
        Some(&owner_token),
        None,
        None,
        Some(json!({ "sessionId": ro_session_id })),
    )
    .await;
    assert_eq!(rev_status, StatusCode::OK);
    assert_eq!(rev_body.get("revoked").and_then(Value::as_bool), Some(true));

    let kill_frame = ok_or_panic(
        tokio::time::timeout(Duration::from_secs(1), ro_ws.next()).await,
        "timed out waiting for revoked WS kill frame",
    );
    let kill_msg = ok_or_panic(some_or_panic(kill_frame, "kill frame"), "ws kill msg");
    let WsMessage::Text(txt) = kill_msg else {
        panic!("expected AuthErr text frame on revoke, got {kill_msg:?}");
    };
    let parsed: ServerFrame = ok_or_panic(serde_json::from_str(&txt), "parse AuthErr");
    assert_eq!(
        parsed,
        ServerFrame::AuthErr {
            message: "Session revoked".to_string(),
        }
    );

    // Socket closes right after the AuthErr frame.
    let closed_next = ok_or_panic(
        tokio::time::timeout(Duration::from_secs(1), ro_ws.next()).await,
        "timed out waiting for WS close",
    );
    assert!(
        matches!(
            closed_next,
            None | Some(Ok(WsMessage::Close(_))) | Some(Err(_))
        ),
        "expected socket close after AuthErr, got {closed_next:?}"
    );

    // Revoked client's bearer token now gets 401 on HTTP endpoints.
    let (health_status, _, _) = send_json_request(
        &app,
        &host,
        Method::GET,
        "/api/health",
        Some(&ro_token),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(health_status, StatusCode::UNAUTHORIZED);

    handle.shutdown().await;
}

#[tokio::test]
async fn ws_tickets_are_single_use_respect_audience_and_expire() {
    let (_data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();
    let bootstrap = handle.bootstrap();
    let owner_token = state.token.as_str().to_string();

    // Mint an RPC ticket.
    let (status, _, body) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/websocket-ticket/rpc",
        Some(&owner_token),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let rpc_ticket =
        some_or_panic(body.get("ticket").and_then(Value::as_str), "ticket").to_string();
    assert!(body.get("expiresAt").and_then(Value::as_str).is_some());

    // First WS connection with the RPC ticket succeeds.
    let mut ws1 = connect_ws_authenticated(&bootstrap.ws_url, &rpc_ticket).await;
    let ping = ws_rpc_raw(&mut ws1, "p1", "system.ping", json!({})).await;
    assert!(ping.is_ok());

    // Second WS connection reusing the same ticket fails (single-use).
    let (_ws2, second_frame) = connect_ws_expect_result(&bootstrap.ws_url, &rpc_ticket).await;
    assert!(matches!(second_frame, ServerFrame::AuthErr { .. }));

    // A `media` ticket is rejected by the RPC WebSocket.
    let (media_status, _, media_body) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/websocket-ticket/media",
        Some(&owner_token),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(media_status, StatusCode::OK);
    let media_ticket = some_or_panic(
        media_body.get("ticket").and_then(Value::as_str),
        "media ticket",
    )
    .to_string();
    let (_ws_media, media_frame) = connect_ws_expect_result(&bootstrap.ws_url, &media_ticket).await;
    assert!(matches!(media_frame, ServerFrame::AuthErr { .. }));

    // An expired WS ticket is rejected.
    let (expired_ticket, _) = ok_or_panic(
        state.auth.issue_ws_ticket_with_ttl(
            &AuthContext::owner(),
            Some(WsTicketUse::Rpc),
            1_000,
            1,
        ),
        "issue expired ws ticket",
    );
    let (_ws_exp, exp_frame) = connect_ws_expect_result(&bootstrap.ws_url, &expired_ticket).await;
    assert!(matches!(exp_frame, ServerFrame::AuthErr { .. }));

    handle.shutdown().await;
}

#[tokio::test]
async fn revoke_others_keeps_caller_and_access_stream_pushes_snapshot_and_updates() {
    let (data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();
    let bootstrap = handle.bootstrap();
    let owner_token = state.token.as_str().to_string();

    // Subscribe to `auth.access` as owner before creating clients.
    let mut owner_ws = connect_ws_authenticated(&bootstrap.ws_url, &owner_token).await;
    let sub_res = ws_rpc_raw(&mut owner_ws, "sub-1", "auth.access_subscribe", json!({})).await;
    assert_eq!(
        ok_or_panic(sub_res, "auth.access_subscribe"),
        json!({ "subscribed": true })
    );

    // First topic frame must be a `snapshot`.
    let snap_msg = ok_or_panic(
        some_or_panic(
            ok_or_panic(
                tokio::time::timeout(Duration::from_secs(2), owner_ws.next()).await,
                "snapshot timeout",
            ),
            "snapshot frame",
        ),
        "snapshot ws error",
    );
    let WsMessage::Text(snap_txt) = snap_msg else {
        panic!("expected text TopicEvent snapshot");
    };
    let snap_frame: ServerFrame = ok_or_panic(serde_json::from_str(&snap_txt), "parse snapshot");
    let ServerFrame::TopicEvent { topic, payload } = snap_frame else {
        panic!("expected TopicEvent, got {snap_frame:?}");
    };
    assert_eq!(topic, "auth.access");
    assert_eq!(payload.get("version").and_then(Value::as_i64), Some(1));
    assert_eq!(
        payload.get("type").and_then(Value::as_str),
        Some("snapshot")
    );

    // Pair two clients: client_a (with access:write + orchestration:read) and client_b.
    let (_, _, p1) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/pairing-token",
        Some(&owner_token),
        None,
        None,
        Some(json!({
            "label": "Client A",
            "scopes": ["orchestration:read", "access:write"],
        })),
    )
    .await;
    let code_a = some_or_panic(p1.get("credential").and_then(Value::as_str), "code_a").to_string();
    let (_, _, t1) = send_oauth_form_exchange(
        &app,
        &host,
        peer_addr(30),
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", &code_a),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
        ],
        &[],
    )
    .await;
    let token_a =
        some_or_panic(t1.get("access_token").and_then(Value::as_str), "token_a").to_string();

    let (_, _, p2) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/pairing-token",
        Some(&owner_token),
        None,
        None,
        Some(json!({
            "label": "Client B",
            "scopes": ["orchestration:read", "access:read"],
        })),
    )
    .await;
    let code_b = some_or_panic(p2.get("credential").and_then(Value::as_str), "code_b").to_string();
    let (_, _, t2) = send_oauth_form_exchange(
        &app,
        &host,
        peer_addr(31),
        &[
            ("grant_type", GRANT_TYPE_EXCHANGE),
            ("subject_token", &code_b),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP),
            ("requested_token_type", TOKEN_TYPE_ACCESS),
        ],
        &[],
    )
    .await;
    let token_b =
        some_or_panic(t2.get("access_token").and_then(Value::as_str), "token_b").to_string();

    let register_push_token = || {
        send_json_request(
            &app,
            &host,
            Method::POST,
            "/api/auth/push-token",
            Some(&token_b),
            None,
            None,
            Some(json!({ "platform": "apns", "token": "a".repeat(64), "label": "Phone" })),
        )
    };
    let (status, _, registration) = register_push_token().await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        registration,
        json!({ "registered": true, "platform": "apns" })
    );
    assert_eq!(
        ok_or_panic(
            state.store.list_active_push_tokens(0).await,
            "registered tokens"
        )
        .len(),
        1,
    );

    let delete_push_token = |bearer| {
        send_json_request(
            &app,
            &host,
            Method::DELETE,
            "/api/auth/push-token",
            bearer,
            None,
            None,
            Some(json!({ "platform": "apns" })),
        )
    };
    let (status, _, _) = delete_push_token(None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, removal) = delete_push_token(Some(token_b.as_str())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(removal, json!({ "unregistered": true }));
    let (status, _, removal) = delete_push_token(Some(token_b.as_str())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(removal, json!({ "unregistered": false }));
    assert_eq!(register_push_token().await.0, StatusCode::OK);

    let thread = add_peer_test_thread(&state, data_dir.path(), "live-activity").await;
    let live_activity_request = |method, bearer, body| {
        send_json_request(
            &app,
            &host,
            method,
            "/api/auth/live-activity",
            bearer,
            None,
            None,
            Some(body),
        )
    };
    for body in [
        json!({ "threadId": "invalid", "activityToken": "a".repeat(64) }),
        json!({ "threadId": uuid::Uuid::new_v4(), "activityToken": "a".repeat(64) }),
        json!({ "threadId": thread.id, "activityToken": "a".repeat(33) }),
    ] {
        let (status, _, _) =
            live_activity_request(Method::POST, Some(token_b.as_str()), body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let register_live_activity = |token: &str| {
        live_activity_request(
            Method::POST,
            Some(token_b.as_str()),
            json!({ "threadId": thread.id, "activityToken": token }),
        )
    };
    let list_live_activities = || async {
        ok_or_panic(
            state.store.list_active_live_activities(&thread.id, 0).await,
            "list Live Activities",
        )
    };
    let first_token = "a".repeat(64);
    let (status, _, body) = register_live_activity(&first_token).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(body, Value::Null);
    let first = list_live_activities().await;
    let [first] = first.as_slice() else {
        panic!("expected one Live Activity registration");
    };
    ok_or_panic(
        state
            .store
            .record_live_activity_status(&first.id, "running")
            .await,
        "record accepted status",
    );
    assert_eq!(
        register_live_activity(&first_token).await.0,
        StatusCode::NO_CONTENT
    );
    assert!(matches!(
        list_live_activities().await.as_slice(),
        [duplicate] if duplicate.id == first.id && duplicate.last_status.as_deref() == Some("running")
    ));

    let replacement_token = "B".repeat(32);
    assert_eq!(
        register_live_activity(&replacement_token).await.0,
        StatusCode::NO_CONTENT
    );
    let replacement = list_live_activities().await;
    let [replacement] = replacement.as_slice() else {
        panic!("expected one replacement registration");
    };
    assert_ne!(replacement.id, first.id);
    assert_eq!(replacement.activity_token, replacement_token);
    assert_eq!(replacement.last_status, None);
    assert!(!ok_or_panic(
        state
            .store
            .is_active_live_activity_registration(&first.id, 0)
            .await,
        "check replaced generation",
    ));
    assert!(!ok_or_panic(
        state
            .store
            .remove_live_activity_registration(&first.id)
            .await,
        "remove replaced generation",
    ));

    let delete_live_activity =
        |bearer| live_activity_request(Method::DELETE, bearer, json!({ "threadId": thread.id }));
    assert_eq!(delete_live_activity(None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        delete_live_activity(Some(owner_token.as_str())).await.0,
        StatusCode::FORBIDDEN,
    );
    for _ in 0..2 {
        assert_eq!(
            delete_live_activity(Some(token_b.as_str())).await.0,
            StatusCode::NO_CONTENT,
        );
    }
    assert!(list_live_activities().await.is_empty());
    assert_eq!(
        register_live_activity(&replacement_token).await.0,
        StatusCode::NO_CONTENT
    );
    let reinserted = list_live_activities().await;
    let [reinserted] = reinserted.as_slice() else {
        panic!("expected one reinserted registration");
    };
    assert_ne!(reinserted.id, replacement.id);

    // Connect client B over WS so we can verify `revoke-others` kicks B while keeping A.
    let mut ws_b = connect_ws_authenticated(&bootstrap.ws_url, &token_b).await;

    // Client A calls `/api/auth/clients/revoke-others`.
    let (ro_status, _, ro_body) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/clients/revoke-others",
        Some(&token_a),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(ro_status, StatusCode::OK);
    assert_eq!(ro_body.get("revokedCount").and_then(Value::as_u64), Some(1));
    assert!(
        ok_or_panic(
            state.store.list_active_push_tokens(0).await,
            "remaining tokens"
        )
        .is_empty()
    );
    assert!(list_live_activities().await.is_empty());
    assert!(!ok_or_panic(
        state
            .store
            .remove_live_activity_registration(&reinserted.id)
            .await,
        "revocation already deleted Live Activity registration",
    ));

    // Client A still works; Client B gets 401 and its WS receives AuthErr("Session revoked").
    let (a_health, _, _) = send_json_request(
        &app,
        &host,
        Method::GET,
        "/api/health",
        Some(&token_a),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(a_health, StatusCode::OK);

    let (b_health, _, _) = send_json_request(
        &app,
        &host,
        Method::GET,
        "/api/health",
        Some(&token_b),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(b_health, StatusCode::UNAUTHORIZED);

    let b_kill = ok_or_panic(
        tokio::time::timeout(Duration::from_secs(1), ws_b.next()).await,
        "client B kill timeout",
    );
    let b_msg = ok_or_panic(some_or_panic(b_kill, "client B frame"), "client B ws err");
    let WsMessage::Text(b_txt) = b_msg else {
        panic!("expected text AuthErr for client B");
    };
    let b_frame: ServerFrame = ok_or_panic(serde_json::from_str(&b_txt), "parse client B AuthErr");
    assert_eq!(
        b_frame,
        ServerFrame::AuthErr {
            message: "Session revoked".to_string(),
        }
    );

    // Unsubscribe from `auth.access`.
    let unsub_res = ws_rpc_raw(
        &mut owner_ws,
        "unsub-1",
        "auth.access_unsubscribe",
        json!({}),
    )
    .await;
    assert_eq!(
        ok_or_panic(unsub_res, "auth.access_unsubscribe"),
        json!({ "unsubscribed": true })
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn browser_session_cookie_authenticates_and_logout_revokes_and_clears_cookie() {
    let (_data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();
    let owner_token = state.token.as_str().to_string();

    let (_, _, created) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/pairing-token",
        Some(&owner_token),
        None,
        None,
        Some(json!({
            "label": "Browser Client",
            "scopes": ["orchestration:read"],
        })),
    )
    .await;
    let code = some_or_panic(created.get("credential").and_then(Value::as_str), "code").to_string();

    let (login_status, login_headers, login_body) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/browser-session",
        None,
        None,
        Some(peer_addr(40)),
        Some(json!({ "credential": code })),
    )
    .await;
    assert_eq!(login_status, StatusCode::OK);
    assert_eq!(
        login_body.get("authenticated").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        login_body.get("sessionMethod").and_then(Value::as_str),
        Some("browser-session-cookie")
    );

    let set_cookie = some_or_panic(
        login_headers
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok()),
        "Set-Cookie header",
    )
    .to_string();
    assert!(set_cookie.starts_with("kingscode_session="));
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Strict"));
    let cookie_pair = some_or_panic(set_cookie.split(';').next(), "cookie pair").to_string();

    // Cookie authenticates `/api/health` and `/api/auth/session`.
    let (health_status, _, _) = send_json_request(
        &app,
        &host,
        Method::GET,
        "/api/health",
        None,
        Some(&cookie_pair),
        None,
        None,
    )
    .await;
    assert_eq!(health_status, StatusCode::OK);

    // Logout revokes the client and clears the cookie (`Max-Age=0`).
    let (logout_status, logout_headers, _) = send_json_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/logout",
        None,
        Some(&cookie_pair),
        None,
        None,
    )
    .await;
    assert_eq!(logout_status, StatusCode::OK);
    let clear_cookie = some_or_panic(
        logout_headers
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok()),
        "logout Set-Cookie",
    );
    assert!(clear_cookie.contains("Max-Age=0"));

    // Cookie is now rejected with 401.
    let (after_logout, _, _) = send_json_request(
        &app,
        &host,
        Method::GET,
        "/api/health",
        None,
        Some(&cookie_pair),
        None,
        None,
    )
    .await;
    assert_eq!(after_logout, StatusCode::UNAUTHORIZED);

    handle.shutdown().await;
}

fn peer_exchange(code: &str, environment_id: &str, access: &str) -> Value {
    json!({
        "grant_type": GRANT_TYPE_EXCHANGE,
        "subject_token": code,
        "subject_token_type": TOKEN_TYPE_BOOTSTRAP,
        "requested_token_type": TOKEN_TYPE_ACCESS,
        "client_label": "Another daemon",
        "peer_environment_id": "another-environment",
        "expected_environment_id": environment_id,
        "peer_access": access,
    })
}

async fn send_peer_request(
    app: &axum::Router,
    host: &str,
    method: Method,
    uri: &str,
    bearer: Option<&str>,
    origin: Option<&str>,
    body: Option<Value>,
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, host);
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    let body = match body {
        Some(body) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let request = ok_or_panic(builder.body(body), "build peer request");
    ok_or_panic(app.clone().oneshot(request).await, "send peer request")
}

async fn read_peer_response(response: axum::response::Response) -> Value {
    let bytes = ok_or_panic(
        to_bytes(response.into_body(), 1024 * 1024).await,
        "read peer response",
    );
    ok_or_panic(serde_json::from_slice(&bytes), "decode peer response")
}

fn response_string<'a>(value: &'a Value, field: &str) -> &'a str {
    some_or_panic(value.get(field).and_then(Value::as_str), field)
}

#[tokio::test]
async fn peer_exchange_is_one_use_and_isolated_from_browser_and_generic_auth() {
    let (_data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let (host, owner) = (state.expected_host.as_str(), state.token.as_str());

    let (_, _, minted) = send_json_request(
        &app,
        host,
        Method::POST,
        "/api/auth/pairing-token",
        Some(owner),
        None,
        None,
        Some(json!({"purpose": "peer-link", "access": "read-only"})),
    )
    .await;
    let code = response_string(&minted, "credential");
    assert_eq!(code.len(), 64);
    assert!(
        code.bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_lowercase())
    );
    let (status, _, _) = send_json_request(
        &app,
        host,
        Method::POST,
        "/api/auth/browser-session",
        None,
        None,
        None,
        Some(json!({"credential": code})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let exchange = |body| {
        send_peer_request(
            &app,
            host,
            Method::POST,
            "/oauth/token",
            None,
            None,
            Some(body),
        )
    };
    assert_eq!(
        exchange(peer_exchange(code, "wrong-environment", "read-only"))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        exchange(peer_exchange(code, &state.environment_id, "full-access"))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let payload = peer_exchange(code, &state.environment_id, "read-only");
    let mut with_scope = payload.clone();
    if let Some(fields) = with_scope.as_object_mut() {
        fields.insert("scope".to_string(), Value::Null);
    }
    assert_eq!(exchange(with_scope).await.status(), StatusCode::BAD_REQUEST);

    let (first, second) = tokio::join!(exchange(payload.clone()), exchange(payload));
    let (accepted, refused) = if first.status() == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(accepted.status(), StatusCode::OK);
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    let response = read_peer_response(accepted).await;
    assert_eq!(
        response.get("peer_grant"),
        Some(&json!({
            "access": "read-only", "projectIds": null, "workspace": "worktree-only", "allowClientPairing": false,
        }))
    );
    assert_eq!(
        response.get("environment_id").and_then(Value::as_str),
        Some(state.environment_id.as_str())
    );
    let bearer = response_string(&response, "access_token");
    let session = response_string(&response, "session_id");
    let expiry = some_or_panic(
        response.get("expires_at_ms").and_then(Value::as_i64),
        "expiry",
    );
    assert_eq!(bearer.len(), 64);
    let record = some_or_panic(
        ok_or_panic(
            state
                .store
                .find_active_auth_client_by_hash(&sha256_hex(bearer), expiry - 1)
                .await,
            "find hashed peer session",
        ),
        "hashed peer session",
    );
    assert_eq!(record.client_surface, "peer");
    assert_eq!(
        record.peer_environment_id.as_deref(),
        Some("another-environment")
    );
    assert!(record.token_hash != bearer);

    for route in ["/api/auth/clients", "/api/auth/websocket-ticket/rpc"] {
        let method = if route.ends_with("/rpc") {
            Method::POST
        } else {
            Method::GET
        };
        let response = send_peer_request(&app, host, method, route, Some(bearer), None, None).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let cookie = format!("kingscode_session={bearer}");
    let (_, _, cookie_session) = send_json_request(
        &app,
        host,
        Method::GET,
        "/api/auth/session",
        None,
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(cookie_session.get("authenticated"), Some(&json!(false)));

    let bootstrap = handle.bootstrap();
    let (socket, frame) = connect_ws_expect_result(&bootstrap.ws_url, bearer).await;
    assert!(matches!(frame, ServerFrame::AuthErr { .. }));
    drop(socket);
    // Even a ticket created by a privileged internal caller cannot promote a peer session.
    let (ticket, _) = ok_or_panic(
        state.auth.issue_ws_ticket(
            &AuthContext::client(
                session.to_string(),
                kingscode_daemon::auth::SessionMethod::Bearer,
                vec![kingscode_daemon::auth_scope::AuthScope::OrchestrationRead],
                Some(expiry),
            ),
            Some(WsTicketUse::Rpc),
            expiry - kingscode_daemon::auth::ACCESS_TOKEN_TTL_MS,
        ),
        "issue internal test ticket",
    );
    let (socket, frame) = connect_ws_expect_result(&bootstrap.ws_url, &ticket).await;
    assert!(matches!(frame, ServerFrame::AuthErr { .. }));
    drop(socket);
    let logout = send_peer_request(
        &app,
        host,
        Method::POST,
        "/api/auth/logout",
        Some(bearer),
        None,
        None,
    )
    .await;
    assert_eq!(logout.status(), StatusCode::OK);
    assert!(
        ok_or_panic(
            state
                .store
                .find_active_peer_client_by_id(session, expiry - 1)
                .await,
            "read revoked peer"
        )
        .is_none()
    );
    let logout_again = send_peer_request(
        &app,
        host,
        Method::POST,
        "/api/auth/logout",
        Some(bearer),
        None,
        None,
    )
    .await;
    assert_eq!(logout_again.status(), StatusCode::UNAUTHORIZED);
    handle.shutdown().await;
}

#[tokio::test]
async fn peer_exchange_rejects_wrong_kind_and_legacy_or_malformed_grants_without_consumption() {
    let (_data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.as_str();
    for (code, kind, grant) in [
        ("ordinary", "client", None),
        ("legacy-peer", "peer_link", None),
        (
            "invalid-grant",
            "peer_link",
            Some(r#"{"access":"read-only","projectIds":[],"workspace":"worktree-only"}"#),
        ),
        (
            "missing-project-policy",
            "peer_link",
            Some(r#"{"access":"read-only","workspace":"worktree-only"}"#),
        ),
    ] {
        let token_hash = sha256_hex(&normalize_pairing_code(code));
        ok_or_panic(
            state
                .store
                .insert_auth_pairing_token(NewAuthPairingToken {
                    id: code.to_string(),
                    token_hash: token_hash.clone(),
                    label: "fixture".to_string(),
                    scopes_json: r#"["orchestration:read"]"#.to_string(),
                    client_kind: kind.to_string(),
                    peer_access_json: grant.map(str::to_string),
                    max_uses: 1,
                    created_at_ms: 1,
                    expires_at_ms: i64::MAX,
                })
                .await,
            "seed pairing record",
        );
        let response = send_peer_request(
            &app,
            host,
            Method::POST,
            "/oauth/token",
            None,
            None,
            Some(peer_exchange(code, &state.environment_id, "read-only")),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(
            ok_or_panic(
                state
                    .store
                    .find_active_auth_pairing_token_by_hash(&token_hash, 2)
                    .await,
                "read pairing record"
            )
            .is_some_and(|token| token.use_count == 0)
        );
    }
    handle.shutdown().await;
}

async fn add_peer_test_thread(
    state: &kingscode_daemon::DaemonState,
    root: &std::path::Path,
    project_id: &str,
) -> kingscode_protocol::Thread {
    let project_path = root.join(project_id);
    ok_or_panic(
        std::fs::create_dir(&project_path),
        "create project directory",
    );
    ok_or_panic(
        state
            .store
            .add_project(kingscode_protocol::ProjectAddParams {
                id: Some(project_id.to_string()),
                root_path: project_path.to_string_lossy().into_owned(),
                name: Some(project_id.to_string()),
                setup_script: None,
            })
            .await,
        "add peer test project",
    );
    let params = ok_or_panic(
        serde_json::from_value(json!({
            "projectId": project_id, "provider": "acp",
        })),
        "thread params",
    );
    ok_or_panic(
        state.store.create_thread(params, "codex").await,
        "create peer test thread",
    )
}

#[tokio::test]
async fn peer_scoped_thread_routes_hide_other_projects_and_stop_a_pending_stream_on_revoke() {
    let (data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let (host, owner) = (state.expected_host.as_str(), state.token.as_str());
    let allowed = add_peer_test_thread(&state, data_dir.path(), "allowed").await;
    let denied = add_peer_test_thread(&state, data_dir.path(), "denied").await;
    let turn = ok_or_panic(
        state.store.create_turn(&allowed.id).await,
        "create test turn",
    );

    ok_or_panic(
        state
            .store
            .append_durable_event(
                &allowed.id,
                Some(&turn.id),
                kingscode_protocol::DurableEvent::ToolCallFinished {
                    thread_id: allowed.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "test-call".to_string(),
                    status: "completed".to_string(),
                    output: Some("visible output ".repeat(7000)),
                    raw_output: Some(json!({
                        "source": "/private/daemon/internal",
                        "assetUrl": "/api/assets/fake-capability/screenshot.png",
                        "previewUrl": "http://localhost/api/preview-proxy/fake-preview-capability/",
                    })),
                    images: vec![],
                },
            )
            .await,
        "store tool output",
    );

    let (status, _, minted) = send_json_request(
        &app,
        host,
        Method::POST,
        "/api/auth/pairing-token",
        Some(owner),
        None,
        None,
        Some(json!({
            "purpose": "peer-link", "access": "read-only",
            "peerGrant": {"projectIds": ["allowed", "allowed"], "workspace": "worktree-only"},
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let code = response_string(&minted, "credential");
    let redeemed = send_peer_request(
        &app,
        host,
        Method::POST,
        "/oauth/token",
        None,
        None,
        Some(peer_exchange(code, &state.environment_id, "read-only")),
    )
    .await;
    assert_eq!(redeemed.status(), StatusCode::OK);
    let session = read_peer_response(redeemed).await;
    assert_eq!(
        session.pointer("/peer_grant/projectIds"),
        Some(&json!(["allowed"]))
    );
    let bearer = response_string(&session, "access_token");
    let session_id = response_string(&session, "session_id");
    let get = |uri: String, origin: Option<&'static str>| {
        let app = &app;
        async move { send_peer_request(app, host, Method::GET, &uri, Some(bearer), origin, None).await }
    };
    let history_path =
        |id: &str| format!("/api/links/thread/history?threadId={id}&cursor=turns-before:2");
    let history = get(history_path(&allowed.id), None).await;
    assert_eq!(history.status(), StatusCode::OK);
    assert_eq!(
        history.headers().get(header::CACHE_CONTROL),
        Some(&header::HeaderValue::from_static("no-store"))
    );
    let history = read_peer_response(history).await;
    assert_eq!(history.pointer("/thread/worktreePath"), Some(&Value::Null));
    assert_eq!(history.get("historyStartTurnIndex"), Some(&Value::Null));

    let item = get(
        format!(
            "/api/links/thread/item?threadId={}&itemId=item-tool-test-call",
            allowed.id
        ),
        None,
    )
    .await;
    assert_eq!(item.status(), StatusCode::OK);
    let item = read_peer_response(item).await;
    assert!(
        item.pointer("/toolOutput/output")
            .and_then(Value::as_str)
            .is_some_and(|output| output.starts_with("visible output") && output.len() > 64 * 1024)
    );
    let item_text = item.to_string();
    assert!(!item_text.contains("fake-capability"));
    assert!(!item_text.contains("fake-preview-capability"));
    assert!(!item_text.contains("/private/daemon/internal"));

    for path in [
        history_path(&denied.id),
        history_path("absent"),
        format!("/api/links/thread/stream?threadId={}&afterSeq=5", denied.id),
        format!(
            "/api/links/thread/item?threadId={}&itemId=item-tool-test-call",
            denied.id
        ),
    ] {
        let response = get(path, None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            read_peer_response(response)
                .await
                .get("reason")
                .and_then(Value::as_str),
            Some("thread_not_found")
        );
    }
    assert_eq!(
        get(history_path(&allowed.id), Some(TEST_ORIGIN))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let denied_pairing = send_peer_request(
        &app,
        host,
        Method::POST,
        "/api/peer-link/client-pairing",
        Some(bearer),
        None,
        Some(json!({"clientLabel":"Client", "scopes":["orchestration:read"]})),
    )
    .await;
    assert_eq!(denied_pairing.status(), StatusCode::FORBIDDEN);

    let stream_path = format!(
        "/api/links/thread/stream?threadId={}&afterSeq=1",
        allowed.id
    );
    let stream = get(stream_path.clone(), None).await;
    assert_eq!(stream.status(), StatusCode::OK);
    let mut stream = stream.into_body().into_data_stream();
    let read_budget = Duration::from_secs(3);
    let snapshot = ok_or_panic(
        tokio::time::timeout(read_budget, stream.next()).await,
        "wait for snapshot",
    );
    let snapshot = ok_or_panic(
        some_or_panic(snapshot, "snapshot chunk"),
        "read snapshot chunk",
    );
    let snapshot = ok_or_panic(std::str::from_utf8(&snapshot), "SSE snapshot text");
    assert!(snapshot.starts_with("event: snapshot\n"));
    assert!(snapshot.contains(r#""events":[]"#));
    assert!(state.auth.is_client_connected(session_id));

    let mut next = Box::pin(stream.next());
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut next)
            .await
            .is_err()
    );
    let (status, _, _) = send_json_request(
        &app,
        host,
        Method::POST,
        "/api/auth/clients/revoke",
        Some(owner),
        None,
        None,
        Some(json!({"sessionId":session_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let terminal = ok_or_panic(
        tokio::time::timeout(read_budget, next).await,
        "wait for terminal error",
    );
    let terminal = ok_or_panic(
        some_or_panic(terminal, "terminal chunk"),
        "read terminal chunk",
    );
    let terminal = ok_or_panic(std::str::from_utf8(&terminal), "SSE terminal text");
    assert!(terminal.starts_with("event: error\n"));
    assert!(terminal.contains(r#""reason":"rejected""#));
    assert!(
        ok_or_panic(
            tokio::time::timeout(read_budget, stream.next()).await,
            "wait for SSE close"
        )
        .is_none()
    );
    assert!(!state.auth.is_client_connected(session_id));
    assert_eq!(
        get(stream_path, None).await.status(),
        StatusCode::UNAUTHORIZED
    );
    handle.shutdown().await;
}

#[tokio::test]
async fn explicitly_delegated_pairing_bounds_client_scopes_and_new_peer_grants() {
    let (_data_dir, handle) = start_test_daemon().await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let (host, owner) = (state.expected_host.as_str(), state.token.as_str());
    let (status, _, minted) = send_json_request(
        &app, host, Method::POST, "/api/auth/pairing-token", Some(owner), None, None,
        Some(json!({
            "purpose":"peer-link", "access":"full-access",
            "peerGrant":{"projectIds":null,"workspace":"local-and-worktree","allowClientPairing":true},
        })),
    ).await;
    assert_eq!(status, StatusCode::OK);
    let exchange = |body| {
        send_peer_request(
            &app,
            host,
            Method::POST,
            "/oauth/token",
            None,
            None,
            Some(body),
        )
    };
    let linked = read_peer_response(
        exchange(peer_exchange(
            response_string(&minted, "credential"),
            &state.environment_id,
            "full-access",
        ))
        .await,
    )
    .await;
    let bearer = response_string(&linked, "access_token");
    let delegated = |body| {
        send_peer_request(
            &app,
            host,
            Method::POST,
            "/api/peer-link/client-pairing",
            Some(bearer),
            None,
            Some(body),
        )
    };

    let response = delegated(json!({"scopes":["access:write"],"clientLabel":"Delegate"})).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = delegated(json!({
        "scopes":["orchestration:read","access:write"], "clientLabel":"Delegate",
    }))
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let credentials = read_peer_response(response).await;
    let response = exchange(json!({
        "grant_type": GRANT_TYPE_EXCHANGE,
        "subject_token": response_string(&credentials, "credential"),
        "subject_token_type": TOKEN_TYPE_BOOTSTRAP,
        "requested_token_type": TOKEN_TYPE_ACCESS,
    }))
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        read_peer_response(response)
            .await
            .get("scope")
            .and_then(Value::as_str),
        Some("orchestration:read")
    );

    let response = delegated(json!({
        "scopes":[], "clientLabel":"Second peer", "link":{"access":"auto-accept-edits"},
    }))
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let credentials = read_peer_response(response).await;
    let response = exchange(peer_exchange(
        response_string(&credentials, "credential"),
        &state.environment_id,
        "auto-accept-edits",
    ))
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        read_peer_response(response).await.get("peer_grant"),
        Some(&json!({
            "access":"auto-accept-edits", "projectIds":null, "workspace":"worktree-only", "allowClientPairing":false,
        }))
    );
    handle.shutdown().await;
}
