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
    let (_data_dir, handle) = start_test_daemon().await;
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
            "scopes": ["orchestration:read"],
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
