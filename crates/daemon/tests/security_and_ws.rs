//! Security, locking, and end-to-end WebSocket RPC integration tests for `kingscode-daemon`.

use std::fmt::Debug;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use kingscode_core::NewAuthClient;
use kingscode_daemon::auth::{generate_random_hex_256, sha256_hex};
use kingscode_daemon::{DaemonConfig, DaemonError, DaemonHandle, MachineKind, build_router};
use kingscode_protocol::{
    ApprovalDecision, ClientFrame, DurableEvent, ServerFrame, ThreadSubscribeResult,
};
use kingscode_test_fixtures::fake_acp_agent_bin_path;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tower::ServiceExt;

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

async fn start_test_daemon(
    ws_auth_timeout_ms: u64,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    std::sync::Arc<DaemonHandle>,
) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind listener");
    let mut cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    cfg.ws_auth_timeout_ms = ws_auth_timeout_ms;
    let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");

    let fake_bin = ok_or_panic(fake_acp_agent_bin_path(), "fake-acp-agent");
    handle.state().agent_manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );

    (data_dir, proj_dir, handle)
}

#[tokio::test]
async fn daemon_lock_prevents_second_instance() {
    let (_data_dir, _proj_dir, handle) = start_test_daemon(5_000).await;
    let listener2 = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind second");
    let cfg2 = DaemonConfig::new(handle.state().data_dir.clone(), "0.1.0-test");
    let second = DaemonHandle::start(listener2, cfg2).await;
    assert!(matches!(second, Err(DaemonError::AlreadyRunning(_))));
    handle.shutdown().await;
}

#[tokio::test]
async fn middleware_enforces_host_origin_and_bearer_auth() {
    let (_data_dir, _proj_dir, handle) = start_test_daemon(5_000).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let expected_host = state.expected_host.clone();
    let bearer = format!("Bearer {}", state.token.as_str());

    // Wrong Host (DNS rebinding) -> 403
    let req_bad_host = ok_or_panic(
        Request::builder()
            .uri("/api/health")
            .header(header::HOST, "evil.com")
            .header(header::ORIGIN, "tauri://localhost")
            .header(header::AUTHORIZATION, &bearer)
            .body(Body::empty()),
        "build req",
    );
    let res = ok_or_panic(app.clone().oneshot(req_bad_host).await, "oneshot");
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Origin: null -> 403
    let req_null_origin = ok_or_panic(
        Request::builder()
            .uri("/api/health")
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "null")
            .header(header::AUTHORIZATION, &bearer)
            .body(Body::empty()),
        "build req",
    );
    let res = ok_or_panic(app.clone().oneshot(req_null_origin).await, "oneshot");
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Foreign Origin -> 403
    let req_foreign_origin = ok_or_panic(
        Request::builder()
            .uri("/api/health")
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "https://evil.example")
            .header(header::AUTHORIZATION, &bearer)
            .body(Body::empty()),
        "build req",
    );
    let res = ok_or_panic(app.clone().oneshot(req_foreign_origin).await, "oneshot");
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Wrong Bearer token -> 401
    let req_bad_auth = ok_or_panic(
        Request::builder()
            .uri("/api/health")
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "tauri://localhost")
            .header(header::AUTHORIZATION, "Bearer wrong-token")
            .body(Body::empty()),
        "build req",
    );
    let res = ok_or_panic(app.clone().oneshot(req_bad_auth).await, "oneshot");
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Valid Host + Origin + Bearer -> 200 with CORS headers
    let req_ok = ok_or_panic(
        Request::builder()
            .uri("/api/health")
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "tauri://localhost")
            .header(header::AUTHORIZATION, &bearer)
            .body(Body::empty()),
        "build req",
    );
    let res = ok_or_panic(app.oneshot(req_ok).await, "oneshot");
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("tauri://localhost")
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn environment_descriptor_and_cors_preflight() {
    let (_data_dir, _proj_dir, handle) = start_test_daemon(5_000).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let expected_host = state.expected_host.clone();

    let mut allowed_origins = vec!["tauri://localhost"];
    if cfg!(debug_assertions) || cfg!(feature = "test-bootstrap") {
        allowed_origins.push("http://127.0.0.1:5733");
    }

    for origin in allowed_origins {
        let req = ok_or_panic(
            Request::builder()
                .method(Method::GET)
                .uri("/.well-known/t3/environment")
                .header(header::HOST, &expected_host)
                .header(header::ORIGIN, origin)
                .body(Body::empty()),
            "build descriptor req",
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "descriptor oneshot");
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(origin)
        );
        let has_vary_origin = res
            .headers()
            .get_all(header::VARY)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|token| token.trim().eq_ignore_ascii_case("origin"));
        assert!(has_vary_origin, "expected Vary header to contain Origin");

        let body_bytes = ok_or_panic(to_bytes(res.into_body(), 64 * 1024).await, "read body");
        let descriptor: Value =
            ok_or_panic(serde_json::from_slice(&body_bytes), "parse descriptor");
        let sys_info = state.system_info();
        assert!(
            !sys_info.environment_id.is_empty(),
            "system_info environment_id must not be empty"
        );
        assert_ne!(sys_info.environment_id, "kingscode-local");
        assert_eq!(
            descriptor.get("environmentId").and_then(Value::as_str),
            Some(sys_info.environment_id.as_str())
        );
        assert!(
            !state.environment_label.is_empty(),
            "environment_label must not be empty"
        );
        assert_eq!(
            descriptor.get("label").and_then(Value::as_str),
            Some(state.environment_label.as_str())
        );
        assert_eq!(
            descriptor
                .get("orchestrationProtocolVersion")
                .and_then(Value::as_i64),
            Some(2)
        );
        let os = descriptor.pointer("/platform/os").and_then(Value::as_str);
        assert!(
            matches!(os, Some("darwin" | "linux" | "windows" | "unknown")),
            "unexpected platform.os: {os:?}"
        );
        let arch = descriptor.pointer("/platform/arch").and_then(Value::as_str);
        assert!(
            matches!(arch, Some("arm64" | "x64" | "other")),
            "unexpected platform.arch: {arch:?}"
        );
        assert_eq!(
            descriptor
                .pointer("/platform/machine")
                .and_then(Value::as_str),
            Some("desktop")
        );
        assert_eq!(
            descriptor.get("serverVersion").and_then(Value::as_str),
            Some("0.1.0-test")
        );
        assert_eq!(
            descriptor
                .pointer("/capabilities/connectionProbe")
                .and_then(Value::as_bool),
            Some(true)
        );

        let preflight = ok_or_panic(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/.well-known/t3/environment")
                .header(header::HOST, &expected_host)
                .header(header::ORIGIN, origin)
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "traceparent, b3")
                .body(Body::empty()),
            "build descriptor preflight",
        );
        let preflight_res = ok_or_panic(app.clone().oneshot(preflight).await, "preflight oneshot");
        assert_eq!(preflight_res.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            preflight_res
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(origin)
        );
        let allow_methods = preflight_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_METHODS)
            .and_then(|v| v.to_str().ok());
        assert!(
            allow_methods.is_some_and(|v| v.contains("GET") && v.contains("OPTIONS")),
            "unexpected Access-Control-Allow-Methods: {allow_methods:?}"
        );
        assert_eq!(
            preflight_res
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
                .and_then(|v| v.to_str().ok()),
            Some("traceparent, b3")
        );
    }

    // Preflight to /api/health without Authorization succeeds before bearer_auth_guard.
    let api_preflight = ok_or_panic(
        Request::builder()
            .method(Method::OPTIONS)
            .uri("/api/health")
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "tauri://localhost")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .body(Body::empty()),
        "build api preflight",
    );
    let api_preflight_res = ok_or_panic(app.clone().oneshot(api_preflight).await, "api preflight");
    assert_eq!(api_preflight_res.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        api_preflight_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("tauri://localhost")
    );

    let unregister_preflight = ok_or_panic(
        Request::builder()
            .method(Method::OPTIONS)
            .uri("/api/auth/push-token")
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "tauri://localhost")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "DELETE")
            .header(
                header::ACCESS_CONTROL_REQUEST_HEADERS,
                "authorization, content-type",
            )
            .body(Body::empty()),
        "build push token preflight",
    );
    let unregister_preflight_res = ok_or_panic(
        app.clone().oneshot(unregister_preflight).await,
        "push token preflight",
    );
    assert_eq!(unregister_preflight_res.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        unregister_preflight_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_METHODS)
            .and_then(|value| value.to_str().ok()),
        Some("POST, DELETE, OPTIONS")
    );

    // Rejected origins/hosts get 403 and no Access-Control-Allow-Origin header.
    let rejected_cases = [
        (expected_host.as_str(), Some("https://evil.example")),
        (expected_host.as_str(), Some("null")),
        ("evil.com", Some("tauri://localhost")),
    ];
    for (host, origin) in rejected_cases {
        for method in [Method::GET, Method::OPTIONS] {
            let mut builder = Request::builder()
                .method(method)
                .uri("/.well-known/t3/environment")
                .header(header::HOST, host);
            if let Some(origin_val) = origin {
                builder = builder.header(header::ORIGIN, origin_val);
            }
            let req = ok_or_panic(builder.body(Body::empty()), "build rejected req");
            let res = ok_or_panic(app.clone().oneshot(req).await, "rejected oneshot");
            assert_eq!(res.status(), StatusCode::FORBIDDEN);
            assert!(
                res.headers()
                    .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                    .is_none(),
                "rejected response must not set Access-Control-Allow-Origin"
            );
        }
    }

    // Missing Origin on a protected endpoint reaches the auth layer (401 without credentials)
    // and never receives CORS headers.
    let missing_origin_health = ok_or_panic(
        Request::builder()
            .method(Method::GET)
            .uri("/api/health")
            .header(header::HOST, &expected_host)
            .body(Body::empty()),
        "build missing origin health req",
    );
    let missing_origin_res = ok_or_panic(
        app.clone().oneshot(missing_origin_health).await,
        "missing origin health oneshot",
    );
    assert_eq!(missing_origin_res.status(), StatusCode::UNAUTHORIZED);
    assert!(
        missing_origin_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none(),
        "missing-Origin response must not set Access-Control-Allow-Origin"
    );

    handle.shutdown().await;
}

async fn connect_ws_authenticated(
    ws_url: &str,
    token: &str,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let mut request = ok_or_panic(ws_url.into_client_request(), "ws request");
    request.headers_mut().insert(
        header::ORIGIN,
        ok_or_panic(
            header::HeaderValue::from_str("tauri://localhost"),
            "origin hdr",
        ),
    );

    let (mut ws, _) = ok_or_panic(
        tokio_tungstenite::connect_async(request).await,
        "connect ws",
    );

    let auth_txt = ok_or_panic(
        serde_json::to_string(&ClientFrame::Auth {
            token: token.to_string(),
        }),
        "serialize auth",
    );
    ok_or_panic(ws.send(WsMessage::Text(auth_txt.into())).await, "send auth");

    let first = some_or_panic(ws.next().await, "read auth_ok");
    let first_msg = ok_or_panic(first, "auth_ok ws msg");
    let WsMessage::Text(txt) = first_msg else {
        panic!("expected text auth_ok frame");
    };
    let parsed: ServerFrame = ok_or_panic(serde_json::from_str(&txt), "parse auth_ok");
    assert!(matches!(
        parsed,
        ServerFrame::AuthOk {
            protocol_version: 1
        }
    ));
    ws
}

#[tokio::test]
async fn authenticated_websocket_closes_when_client_session_expires() {
    let (_data_dir, _proj_dir, handle) = start_test_daemon(5_000).await;
    let token = ok_or_panic(generate_random_hex_256(), "generate client token");
    let now_ms = jiff::Timestamp::now().as_millisecond();
    let expires_at_ms = now_ms + 1_000;
    ok_or_panic(
        handle
            .state()
            .store
            .insert_auth_client(NewAuthClient {
                id: "expiring-client".to_string(),
                label: "Expiring test client".to_string(),
                client_surface: "remote-desktop".to_string(),
                token_hash: sha256_hex(&token),
                scopes_json: r#"["orchestration:read"]"#.to_string(),
                peer_environment_id: None,
                mcp_access_json: None,
                created_at_ms: now_ms,
                expires_at_ms: Some(expires_at_ms),
            })
            .await,
        "insert expiring client",
    );

    let mut ws = connect_ws_authenticated(&handle.bootstrap().ws_url, &token).await;
    let frame = ok_or_panic(
        tokio::time::timeout(Duration::from_secs(2), ws.next()).await,
        "wait for session expiry",
    );
    assert!(matches!(frame, Some(Ok(WsMessage::Close(_)))));
    assert!(jiff::Timestamp::now().as_millisecond() >= expires_at_ms);

    drop(ws);
    handle.shutdown().await;
}

async fn ws_rpc(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    req_id: &str,
    method: &str,
    params: Value,
    buffered_events: &mut Vec<(i64, DurableEvent)>,
) -> Value {
    let frame = ClientFrame::Req {
        id: req_id.to_string(),
        method: method.to_string(),
        params,
    };
    let raw = ok_or_panic(serde_json::to_string(&frame), "serialize req");
    ok_or_panic(ws.send(WsMessage::Text(raw.into())).await, "send req");

    loop {
        let msg = ok_or_panic(some_or_panic(ws.next().await, "ws next"), "ws msg");
        let WsMessage::Text(txt) = msg else {
            continue;
        };
        let parsed: ServerFrame = ok_or_panic(serde_json::from_str(&txt), "parse frame");
        match parsed {
            ServerFrame::Res {
                id,
                ok,
                result,
                error,
            } if id == req_id => {
                if !ok {
                    panic!("RPC {method} failed: {error:?}");
                }
                return match result {
                    Some(v) => v,
                    None => Value::Null,
                };
            }
            ServerFrame::Event { seq, event, .. } => buffered_events.push((seq, *event)),
            ServerFrame::Delta { .. } | ServerFrame::Res { .. } => continue,
            other => panic!("unexpected server frame: {other:?}"),
        }
    }
}

#[tokio::test]
async fn ws_auth_timeout_and_full_e2e_turn_approval_reconnect() {
    let (_data_dir, proj_dir, handle) = start_test_daemon(200).await;
    let bootstrap = handle.bootstrap();

    // 1. Verify WS auth timeout closes unauthenticated socket
    let mut bad_req = ok_or_panic(bootstrap.ws_url.clone().into_client_request(), "ws req");
    bad_req.headers_mut().insert(
        header::ORIGIN,
        ok_or_panic(header::HeaderValue::from_str("tauri://localhost"), "origin"),
    );
    let (mut unauth_ws, _) = ok_or_panic(
        tokio_tungstenite::connect_async(bad_req).await,
        "connect unauth ws",
    );
    let timeout_frame = ok_or_panic(
        some_or_panic(unauth_ws.next().await, "read timeout"),
        "ws msg",
    );
    if let WsMessage::Text(txt) = timeout_frame {
        let parsed: ServerFrame = ok_or_panic(serde_json::from_str(&txt), "parse AuthErr");
        assert!(matches!(parsed, ServerFrame::AuthErr { .. }));
    } else {
        panic!("expected AuthErr text frame");
    }

    // 2. Full authenticated E2E RPC flow
    let mut ws = connect_ws_authenticated(&bootstrap.ws_url, &bootstrap.token).await;
    let mut events = Vec::new();

    // Agent RPCs, both background (probe, login.start) and inline (the rest).
    let probe = ws_rpc(
        &mut ws,
        "probe",
        "agent.probe",
        json!({ "agentId": "opencode" }),
        &mut events,
    )
    .await;
    assert_eq!(
        probe.pointer("/probe/authState").and_then(Value::as_str),
        Some("authenticated")
    );
    let started = ws_rpc(
        &mut ws,
        "login-start",
        "agent.login.start",
        json!({ "agentId": "opencode" }),
        &mut events,
    )
    .await;
    let login_id = some_or_panic(
        started.pointer("/login/loginId").and_then(Value::as_str),
        "login id",
    );
    for (method, params) in [
        ("agent.login.status", json!({ "loginId": login_id })),
        (
            "agent.login.input",
            json!({ "loginId": login_id, "data": "" }),
        ),
    ] {
        let reply = ws_rpc(&mut ws, method, method, params, &mut events).await;
        assert_eq!(
            reply.pointer("/login/phase").and_then(Value::as_str),
            Some("running")
        );
    }
    let cancelled = ws_rpc(
        &mut ws,
        "login-cancel",
        "agent.login.cancel",
        json!({ "loginId": login_id }),
        &mut events,
    )
    .await;
    assert_eq!(
        cancelled.pointer("/login/phase").and_then(Value::as_str),
        Some("cancelled")
    );
    let signed_out = ws_rpc(
        &mut ws,
        "logout",
        "agent.logout",
        json!({ "agentId": "opencode" }),
        &mut events,
    )
    .await;
    assert!(signed_out.pointer("/probe/agentId").is_some());

    let proj_res = ws_rpc(
        &mut ws,
        "1",
        "project.add",
        json!({ "rootPath": proj_dir.path().to_string_lossy() }),
        &mut events,
    )
    .await;
    let Some(project_id) = proj_res.pointer("/project/id").and_then(Value::as_str) else {
        panic!("expected /project/id in project.add response: {proj_res:?}");
    };
    let project_id = project_id.to_string();

    let thread_res = ws_rpc(
        &mut ws,
        "2",
        "thread.create",
        json!({ "projectId": project_id, "title": "WS E2E" }),
        &mut events,
    )
    .await;
    let Some(thread_id) = thread_res.pointer("/thread/id").and_then(Value::as_str) else {
        panic!("expected /thread/id in thread.create response: {thread_res:?}");
    };
    let thread_id = thread_id.to_string();

    let _ = ws_rpc(
        &mut ws,
        "3",
        "thread.subscribe",
        json!({ "threadId": thread_id, "afterSeq": 0 }),
        &mut events,
    )
    .await;

    let _ = ws_rpc(
        &mut ws,
        "4",
        "turn.send",
        json!({ "threadId": thread_id, "text": "trigger_permission" }),
        &mut events,
    )
    .await;

    let approval_id = loop {
        if let Some((_, DurableEvent::PermissionRequested { approval_id, .. })) = events
            .iter()
            .find(|(_, e)| matches!(e, DurableEvent::PermissionRequested { .. }))
        {
            break approval_id.clone();
        }
        let msg = ok_or_panic(some_or_panic(ws.next().await, "ws next"), "ws msg");
        if let WsMessage::Text(txt) = msg
            && let Ok(ServerFrame::Event { seq, event, .. }) = serde_json::from_str(&txt)
        {
            events.push((seq, *event));
        }
    };

    // Respond twice to verify idempotency over WS
    let r1 = ws_rpc(
        &mut ws,
        "5",
        "approval.respond",
        json!({ "approvalId": approval_id, "decision": ApprovalDecision::AllowOnce }),
        &mut events,
    )
    .await;
    assert_eq!(
        r1.get("alreadyResolved").and_then(Value::as_bool),
        Some(false)
    );

    let r2 = ws_rpc(
        &mut ws,
        "6",
        "approval.respond",
        json!({ "approvalId": approval_id, "decision": ApprovalDecision::Deny }),
        &mut events,
    )
    .await;
    assert_eq!(
        r2.get("alreadyResolved").and_then(Value::as_bool),
        Some(true)
    );

    loop {
        if events
            .iter()
            .any(|(_, e)| matches!(e, DurableEvent::TurnCompleted { .. }))
        {
            break;
        }
        let msg = ok_or_panic(some_or_panic(ws.next().await, "ws next"), "ws msg");
        if let WsMessage::Text(txt) = msg
            && let Ok(ServerFrame::Event { seq, event, .. }) = serde_json::from_str(&txt)
        {
            events.push((seq, *event));
        }
    }

    // Reconnect on a second WS client and replay after seq 2
    let mut ws2 = connect_ws_authenticated(&bootstrap.ws_url, &bootstrap.token).await;
    let mut events2 = Vec::new();
    let sub2_val = ws_rpc(
        &mut ws2,
        "7",
        "thread.subscribe",
        json!({ "threadId": thread_id, "afterSeq": 2 }),
        &mut events2,
    )
    .await;
    let sub2: ThreadSubscribeResult = ok_or_panic(serde_json::from_value(sub2_val), "parse sub2");
    assert!(sub2.events.iter().all(|ev| ev.seq > 2));
    assert!(!sub2.events.is_empty());

    handle.shutdown().await;
}

#[tokio::test]
async fn attachment_upload_asset_urls_and_blob_range_endpoints_enforce_security_and_work() {
    let (_data_dir, proj_dir, handle) = start_test_daemon(5_000).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let expected_host = state.expected_host.clone();
    let bootstrap = state.bootstrap();
    let bearer = format!("Bearer {}", state.token.as_str());

    let mut ws = connect_ws_authenticated(&bootstrap.ws_url, &bootstrap.token).await;
    let mut events = Vec::new();

    // 1. Create capability upload URL over WS.
    let upload_meta = ws_rpc(
        &mut ws,
        "att-1",
        "attachment.create_upload",
        json!({
            "attachmentType": "image",
            "name": "shot.png",
            "mimeType": "image/png",
            "sizeBytes": 16,
        }),
        &mut events,
    )
    .await;
    let attachment_id = some_or_panic(
        upload_meta.get("attachmentId").and_then(Value::as_str),
        "attachmentId",
    )
    .to_string();
    let upload_url = some_or_panic(
        upload_meta.get("relativeUrl").and_then(Value::as_str),
        "upload relativeUrl",
    )
    .to_string();
    assert!(upload_url.starts_with("/api/attachments/upload/"));

    // 2. Disallowed origin cannot POST to upload URL.
    let bad_upload_req = ok_or_panic(
        Request::builder()
            .method(Method::POST)
            .uri(&upload_url)
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "https://evil.example")
            .body(Body::from(b"0123456789abcdef".to_vec())),
        "bad upload req",
    );
    let bad_upload_res = ok_or_panic(app.clone().oneshot(bad_upload_req).await, "bad upload");
    assert_eq!(bad_upload_res.status(), StatusCode::FORBIDDEN);

    // 3. Allowed origin can upload without Bearer token, single-use.
    let upload_req = ok_or_panic(
        Request::builder()
            .method(Method::POST)
            .uri(&upload_url)
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "tauri://localhost")
            .header(header::CONTENT_TYPE, "image/png")
            .body(Body::from(b"0123456789abcdef".to_vec())),
        "upload req",
    );
    let upload_res = ok_or_panic(app.clone().oneshot(upload_req).await, "upload");
    assert_eq!(upload_res.status(), StatusCode::OK);

    // Replay of same upload token must fail (single-use).
    let replay_req = ok_or_panic(
        Request::builder()
            .method(Method::POST)
            .uri(&upload_url)
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "tauri://localhost")
            .body(Body::from(b"0123456789abcdef".to_vec())),
        "replay req",
    );
    let replay_res = ok_or_panic(app.clone().oneshot(replay_req).await, "replay");
    assert_eq!(replay_res.status(), StatusCode::NOT_FOUND);

    // 4. Mint asset URL and fetch without Origin (<img> behavior) while enforcing Host + nosniff.
    let asset_meta = ws_rpc(
        &mut ws,
        "att-2",
        "attachment.create_asset_url",
        json!({
            "attachmentId": attachment_id,
            "fileName": "my shot?.png",
            "mimeType": "image/png",
            "disposition": "inline",
        }),
        &mut events,
    )
    .await;
    let asset_url = some_or_panic(
        asset_meta.get("relativeUrl").and_then(Value::as_str),
        "asset relativeUrl",
    )
    .to_string();
    assert!(asset_url.starts_with("/api/assets/"));

    let asset_req = ok_or_panic(
        Request::builder()
            .method(Method::GET)
            .uri(&asset_url)
            .header(header::HOST, &expected_host)
            .body(Body::empty()),
        "asset req",
    );
    let asset_res = ok_or_panic(app.clone().oneshot(asset_req).await, "asset get");
    assert_eq!(asset_res.status(), StatusCode::OK);
    assert_eq!(
        asset_res
            .headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    let cd = some_or_panic(
        asset_res
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok()),
        "content-disposition",
    )
    .to_string();
    assert!(cd.starts_with("inline;"));
    let body_bytes = ok_or_panic(to_bytes(asset_res.into_body(), 1024).await, "asset body");
    assert_eq!(body_bytes.as_ref(), b"0123456789abcdef");

    // 5. Bearer GET /api/blobs/{id} supports byte Range requests, and /blobs/{id} rejects missing Bearer.
    let unauth_blob = ok_or_panic(
        Request::builder()
            .uri(format!("/blobs/{attachment_id}"))
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "tauri://localhost")
            .body(Body::empty()),
        "unauth blob",
    );
    assert_eq!(
        ok_or_panic(app.clone().oneshot(unauth_blob).await, "unauth").status(),
        StatusCode::UNAUTHORIZED
    );

    let range_blob_req = ok_or_panic(
        Request::builder()
            .uri(format!("/api/blobs/{attachment_id}"))
            .header(header::HOST, &expected_host)
            .header(header::ORIGIN, "tauri://localhost")
            .header(header::AUTHORIZATION, &bearer)
            .header(header::RANGE, "bytes=4-9")
            .body(Body::empty()),
        "range blob",
    );
    let range_res = ok_or_panic(app.clone().oneshot(range_blob_req).await, "range blob res");
    assert_eq!(range_res.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_res
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok()),
        Some("bytes 4-9/16")
    );
    let slice_bytes = ok_or_panic(to_bytes(range_res.into_body(), 1024).await, "range body");
    assert_eq!(slice_bytes.as_ref(), b"456789");

    // 6. Unsafe MIME (SVG) served via asset endpoint MUST force attachment disposition.
    let proj_val = ws_rpc(
        &mut ws,
        "att-3",
        "project.add",
        json!({ "rootPath": proj_dir.path().to_string_lossy().into_owned(), "name": "SvgRepo" }),
        &mut events,
    )
    .await;
    let project_id = some_or_panic(
        proj_val.pointer("/project/id").and_then(Value::as_str),
        "pid",
    );
    let thread_val = ws_rpc(
        &mut ws,
        "att-4",
        "thread.create",
        json!({ "projectId": project_id, "providerAgentId": "opencode" }),
        &mut events,
    )
    .await;
    let thread_id = some_or_panic(
        thread_val.pointer("/thread/id").and_then(Value::as_str),
        "tid",
    );

    // Inline base64 persist for SVG
    let svg_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b"<svg/>");
    let persisted = ws_rpc(
        &mut ws,
        "att-5",
        "attachment.persist_inline",
        json!({
            "threadId": thread_id,
            "attachments": [{
                "id": "svg-blob-1",
                "attachmentType": "image",
                "name": "evil.svg",
                "mimeType": "image/svg+xml",
                "dataBase64": svg_b64,
            }]
        }),
        &mut events,
    )
    .await;
    assert_eq!(
        persisted
            .pointer("/attachments/0/id")
            .and_then(Value::as_str),
        Some("svg-blob-1")
    );

    let svg_asset_meta = ws_rpc(
        &mut ws,
        "att-6",
        "attachment.create_asset_url",
        json!({
            "attachmentId": "svg-blob-1",
            "fileName": "evil.svg",
            "mimeType": "image/svg+xml",
            "disposition": "inline",
        }),
        &mut events,
    )
    .await;
    let svg_url = some_or_panic(
        svg_asset_meta.get("relativeUrl").and_then(Value::as_str),
        "svg asset url",
    );
    let svg_req = ok_or_panic(
        Request::builder()
            .uri(svg_url)
            .header(header::HOST, &expected_host)
            .body(Body::empty()),
        "svg req",
    );
    let svg_res = ok_or_panic(app.clone().oneshot(svg_req).await, "svg get");
    let svg_cd = some_or_panic(
        svg_res
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok()),
        "svg cd",
    );
    assert!(
        svg_cd.starts_with("attachment;"),
        "unsafe SVG must not be inline: {svg_cd}"
    );

    // 7. Delete attachment removes blob.
    let del = ws_rpc(
        &mut ws,
        "att-7",
        "attachment.delete",
        json!({ "attachmentId": attachment_id }),
        &mut events,
    )
    .await;
    assert_eq!(del.get("deleted").and_then(Value::as_bool), Some(true));
    assert!(state.store.get_blob(&attachment_id).await.is_err());

    handle.shutdown().await;
}

#[tokio::test]
async fn workspace_git_worktree_and_asset_file_rpcs_work_end_to_end() {
    let (_data_dir, proj_dir, handle) = start_test_daemon(5_000).await;
    let wt_base = ok_or_panic(tempfile::tempdir(), "wt base");
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let expected_host = state.expected_host.clone();
    let bootstrap = state.bootstrap();

    // Initialize a Git repo in proj_dir.
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.email", "dev@kingscode.local"],
        vec!["config", "user.name", "KingsCode Dev"],
    ] {
        let out = ok_or_panic(
            std::process::Command::new("git")
                .arg("-C")
                .arg(proj_dir.path())
                .args(&args)
                .output(),
            "git setup",
        );
        assert!(out.status.success());
    }
    ok_or_panic(
        std::fs::write(proj_dir.path().join("README.md"), "# KingsCode\n"),
        "write README",
    );
    let _ = std::process::Command::new("git")
        .arg("-C")
        .arg(proj_dir.path())
        .args(["add", "."])
        .output();
    let _ = std::process::Command::new("git")
        .arg("-C")
        .arg(proj_dir.path())
        .args(["commit", "-m", "init"])
        .output();

    let mut ws = connect_ws_authenticated(&bootstrap.ws_url, &bootstrap.token).await;
    let mut events = Vec::new();
    let cwd = proj_dir.path().to_string_lossy().into_owned();

    // Write & read & search workspace file.
    let _ = ws_rpc(
        &mut ws,
        "git-1",
        "workspace.write_file",
        json!({ "cwd": cwd, "relativePath": "notes/hello.txt", "contents": "needle in haystack\n" }),
        &mut events,
    )
    .await;
    let read_res = ws_rpc(
        &mut ws,
        "git-2",
        "workspace.read_file",
        json!({ "cwd": cwd, "relativePath": "notes/hello.txt" }),
        &mut events,
    )
    .await;
    assert_eq!(
        read_res.get("contents").and_then(Value::as_str),
        Some("needle in haystack\n")
    );
    let search_res = ws_rpc(
        &mut ws,
        "git-3",
        "workspace.search_contents",
        json!({
            "cwd": cwd,
            "query": "needle",
            "limit": 20,
            "caseSensitive": false,
            "wholeWord": true,
            "useRegex": false
        }),
        &mut events,
    )
    .await;
    assert_eq!(
        search_res
            .pointer("/matches/0/path")
            .and_then(Value::as_str),
        Some("notes/hello.txt")
    );

    // Asset URL for confined workspace file.
    let ws_asset = ws_rpc(
        &mut ws,
        "git-4",
        "attachment.create_asset_url",
        json!({ "cwd": cwd, "path": "README.md", "fileName": "README.md" }),
        &mut events,
    )
    .await;
    let ws_asset_url = some_or_panic(
        ws_asset.get("relativeUrl").and_then(Value::as_str),
        "ws asset url",
    );
    let asset_res = ok_or_panic(
        app.clone()
            .oneshot(ok_or_panic(
                Request::builder()
                    .uri(ws_asset_url)
                    .header(header::HOST, &expected_host)
                    .body(Body::empty()),
                "ws asset req",
            ))
            .await,
        "ws asset get",
    );
    assert_eq!(asset_res.status(), StatusCode::OK);
    let readme_bytes = ok_or_panic(to_bytes(asset_res.into_body(), 1024).await, "readme body");
    assert_eq!(readme_bytes.as_ref(), b"# KingsCode\n");

    // Git status & diff preview show untracked notes/hello.txt.
    let st = ws_rpc(
        &mut ws,
        "git-5",
        "git.status",
        json!({ "cwd": cwd }),
        &mut events,
    )
    .await;
    assert_eq!(st.get("isRepo").and_then(Value::as_bool), Some(true));
    assert_eq!(
        st.get("hasWorkingTreeChanges").and_then(Value::as_bool),
        Some(true)
    );
    let diff = ws_rpc(
        &mut ws,
        "git-6",
        "git.diff_preview",
        json!({ "cwd": cwd, "sourceKind": "working-tree" }),
        &mut events,
    )
    .await;
    assert!(
        diff.pointer("/sources/0/diff")
            .and_then(Value::as_str)
            .is_some_and(|d| d.contains("needle in haystack"))
    );

    // Worktree create, occupants query, and remove via explicit path in temp dir.
    let wt_path = wt_base.path().join("wt-ws-1");
    let wt_created = ws_rpc(
        &mut ws,
        "git-7",
        "git.worktree_create",
        json!({
            "cwd": cwd,
            "refName": "main",
            "newRefName": "feat/ws-wt",
            "path": wt_path.to_string_lossy().into_owned(),
            "threadId": "ws-wt-thread",
        }),
        &mut events,
    )
    .await;
    let actual_wt = some_or_panic(wt_created.get("path").and_then(Value::as_str), "wt path");
    assert!(std::path::Path::new(actual_wt).exists());

    let proj = ws_rpc(
        &mut ws,
        "git-8",
        "project.add",
        json!({ "rootPath": cwd, "name": "GitProj" }),
        &mut events,
    )
    .await;
    let pid = some_or_panic(proj.pointer("/project/id").and_then(Value::as_str), "pid");
    let wt_thread = ws_rpc(
        &mut ws,
        "git-9",
        "thread.create",
        json!({
            "id": "ws-wt-thread",
            "projectId": pid,
            "workspaceMode": "worktree",
            "worktreePath": actual_wt,
            "branch": "feat/ws-wt",
            "baseRef": "main",
        }),
        &mut events,
    )
    .await;
    let wt_tid = some_or_panic(
        wt_thread.pointer("/thread/id").and_then(Value::as_str),
        "tid",
    );

    let occ = ws_rpc(
        &mut ws,
        "git-10",
        "thread.worktree_occupants",
        json!({ "worktreePath": actual_wt }),
        &mut events,
    )
    .await;
    assert_eq!(
        occ.pointer("/threadIds/0").and_then(Value::as_str),
        Some(wt_tid)
    );

    let _ = ws_rpc(
        &mut ws,
        "git-11",
        "thread.delete",
        json!({
            "threadId": wt_tid,
            "deleteWorktree": true,
            "deleteBranch": true,
            "forceDeleteBranch": false,
        }),
        &mut events,
    )
    .await;
    assert!(!std::path::Path::new(actual_wt).exists());

    handle.shutdown().await;
}

#[tokio::test]
async fn pty_binary_websocket_frames_and_lifecycle_rpcs_work_end_to_end() {
    let (_data_dir, proj_dir, handle) = start_test_daemon(5_000).await;
    let bootstrap = handle.state().bootstrap();
    let cwd = proj_dir.path().to_string_lossy().into_owned();

    let mut ws = connect_ws_authenticated(&bootstrap.ws_url, &bootstrap.token).await;
    let mut events = Vec::new();

    let attach_val = ws_rpc(
        &mut ws,
        "pty-1",
        "pty.attach",
        json!({
            "threadId": "thread-pty-ws",
            "terminalId": "term-1",
            "cwd": cwd,
            "cols": 80,
            "rows": 24,
        }),
        &mut events,
    )
    .await;

    let pty_id = some_or_panic(
        attach_val
            .pointer("/snapshot/ptyId")
            .and_then(Value::as_str),
        "ptyId",
    )
    .to_string();

    // Send `[1][pty_id_len][pty_id][bytes]` binary input frames.
    let cmd: &[u8] = if cfg!(windows) {
        b"echo KINGSCODE_WS_PTY_OK\r\n"
    } else {
        b"echo KINGSCODE_WS_PTY_OK\n"
    };
    let pty_bytes = pty_id.as_bytes();
    let len_byte = match u8::try_from(pty_bytes.len()) {
        Ok(b) => b,
        Err(_) => panic!("pty_id too long"),
    };
    let input_frame = |bytes: &[u8]| {
        let mut frame = Vec::with_capacity(2 + pty_bytes.len() + bytes.len());
        frame.push(1u8);
        frame.push(len_byte);
        frame.extend_from_slice(pty_bytes);
        frame.extend_from_slice(bytes);
        WsMessage::Binary(frame.into())
    };
    ok_or_panic(ws.send(input_frame(cmd)).await, "send binary frame");

    // Read binary output frames until echo marker is observed.
    let mut out_text = String::new();
    let mut answered_query = false;
    // PowerShell can take well over 10 seconds to start on a busy Windows CI runner.
    let wait_secs = if cfg!(windows) { 45 } else { 10 };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(wait_secs);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(200), ws.next()).await {
            Ok(Some(Ok(WsMessage::Binary(buf)))) => {
                if buf.first().copied() == Some(1u8)
                    && let Some(&id_len) = buf.get(1)
                {
                    let start = 2usize + usize::from(id_len);
                    if buf.get(2..start) == Some(pty_bytes)
                        && let Some(payload) = buf.get(start..)
                    {
                        let text = String::from_utf8_lossy(payload).into_owned();
                        // Windows' ConPTY asks for the cursor position (`ESC[6n`) and holds the
                        // shell until it gets an answer, which the app's terminal normally sends.
                        // Answer it, then resend the command the held shell never saw.
                        if !answered_query && text.contains("\u{1b}[6n") {
                            answered_query = true;
                            ok_or_panic(
                                ws.send(input_frame(b"\x1b[1;1R")).await,
                                "answer cursor position query",
                            );
                            ok_or_panic(ws.send(input_frame(cmd)).await, "resend binary frame");
                        }
                        out_text.push_str(&text);
                        if out_text.contains("KINGSCODE_WS_PTY_OK") {
                            break;
                        }
                    }
                }
            }
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(err))) => panic!("ws read error: {err}"),
            Ok(None) => break,
            Err(_) => continue,
        }
    }
    assert!(
        out_text.contains("KINGSCODE_WS_PTY_OK"),
        "expected echo over binary WS, got: {out_text}"
    );

    let list_val = ws_rpc(&mut ws, "pty-2", "pty.list", json!({}), &mut events).await;
    assert_eq!(
        list_val
            .pointer("/terminals/0/ptyId")
            .and_then(Value::as_str),
        Some(pty_id.as_str())
    );

    let _ = ws_rpc(
        &mut ws,
        "pty-3",
        "pty.close",
        json!({ "threadId": "thread-pty-ws", "terminalId": "term-1" }),
        &mut events,
    )
    .await;

    handle.shutdown().await;
}

#[tokio::test]
async fn ws_slow_rpc_does_not_block_concurrent_rpcs() {
    let (_data_dir, proj_dir, handle) = start_test_daemon(5_000).await;
    let bootstrap = handle.state().bootstrap();

    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.email", "dev@kingscode.local"],
        vec!["config", "user.name", "KingsCode Dev"],
    ] {
        let out = ok_or_panic(
            std::process::Command::new("git")
                .arg("-C")
                .arg(proj_dir.path())
                .args(&args)
                .output(),
            "git setup",
        );
        assert!(out.status.success());
    }
    ok_or_panic(
        std::fs::write(proj_dir.path().join("README.md"), "# KingsCode\n"),
        "write README",
    );
    let add_out = ok_or_panic(
        std::process::Command::new("git")
            .arg("-C")
            .arg(proj_dir.path())
            .args(["add", "."])
            .output(),
        "git add",
    );
    assert!(add_out.status.success());
    let commit_out = ok_or_panic(
        std::process::Command::new("git")
            .arg("-C")
            .arg(proj_dir.path())
            .args(["commit", "-m", "init"])
            .output(),
        "git commit",
    );
    assert!(commit_out.status.success());

    let mut ws = connect_ws_authenticated(&bootstrap.ws_url, &bootstrap.token).await;
    let cwd = proj_dir.path().to_string_lossy().into_owned();

    // Hold the per-repo write mutex so `git.create_ref` blocks waiting for it.
    let repo_guard = handle.state().git_runner.lock_repo(proj_dir.path()).await;

    let slow_req = ok_or_panic(
        serde_json::to_string(&ClientFrame::Req {
            id: "slow-create-ref".to_string(),
            method: "git.create_ref".to_string(),
            params: json!({
                "cwd": cwd,
                "refName": "feat/concurrent-check",
                "switchRef": false,
            }),
        }),
        "serialize slow req",
    );
    ok_or_panic(
        ws.send(WsMessage::Text(slow_req.into())).await,
        "send slow req",
    );

    let fast_req = ok_or_panic(
        serde_json::to_string(&ClientFrame::Req {
            id: "fast-system-info".to_string(),
            method: "system.info".to_string(),
            params: json!({}),
        }),
        "serialize fast req",
    );
    ok_or_panic(
        ws.send(WsMessage::Text(fast_req.into())).await,
        "send fast req",
    );

    let mut fast_done = false;
    let fast_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while tokio::time::Instant::now() < fast_deadline {
        match tokio::time::timeout(std::time::Duration::from_secs(2), ws.next()).await {
            Ok(Some(Ok(WsMessage::Text(txt)))) => {
                let parsed: ServerFrame = ok_or_panic(serde_json::from_str(&txt), "parse frame");
                if let ServerFrame::Res { id, ok, .. } = parsed {
                    assert_eq!(id, "fast-system-info", "slow RPC must still be blocked");
                    assert!(ok, "system.info should succeed");
                    fast_done = true;
                    break;
                }
            }
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(err))) => panic!("ws read error: {err}"),
            Ok(None) => panic!("ws closed unexpectedly"),
            Err(_) => break,
        }
    }
    assert!(
        fast_done,
        "system.info should complete promptly while git.create_ref is blocked"
    );

    drop(repo_guard);

    let mut slow_ref_name: Option<String> = None;
    let slow_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < slow_deadline {
        match tokio::time::timeout(std::time::Duration::from_secs(5), ws.next()).await {
            Ok(Some(Ok(WsMessage::Text(txt)))) => {
                let parsed: ServerFrame = ok_or_panic(serde_json::from_str(&txt), "parse frame");
                if let ServerFrame::Res {
                    id,
                    ok,
                    result,
                    error,
                } = parsed
                    && id == "slow-create-ref"
                {
                    assert!(ok, "git.create_ref failed: {error:?}");
                    slow_ref_name = result
                        .as_ref()
                        .and_then(|val| val.get("refName"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    break;
                }
            }
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(err))) => panic!("ws read error: {err}"),
            Ok(None) => panic!("ws closed unexpectedly"),
            Err(_) => break,
        }
    }
    assert_eq!(slow_ref_name.as_deref(), Some("feat/concurrent-check"));

    handle.shutdown().await;
}

#[tokio::test]
async fn filesystem_browse_rpc_returns_host_directories() {
    let (_data_dir, proj_dir, handle) = start_test_daemon(5_000).await;
    let child_dir = proj_dir.path().join("nested");
    ok_or_panic(std::fs::create_dir(&child_dir), "create nested folder");
    ok_or_panic(
        std::fs::write(proj_dir.path().join("notes.txt"), "not a folder"),
        "create notes file",
    );
    let parent_path = ok_or_panic(
        std::fs::canonicalize(proj_dir.path()),
        "canonicalize browse parent",
    )
    .to_string_lossy()
    .into_owned();
    let full_path = ok_or_panic(
        std::fs::canonicalize(&child_dir),
        "canonicalize browse child",
    )
    .to_string_lossy()
    .into_owned();
    let bootstrap = handle.state().bootstrap();
    let mut ws = connect_ws_authenticated(&bootstrap.ws_url, &bootstrap.token).await;
    let mut events = Vec::new();

    let result = ws_rpc(
        &mut ws,
        "filesystem-browse-1",
        "filesystem.browse",
        json!({ "partialPath": parent_path }),
        &mut events,
    )
    .await;

    assert_eq!(
        result.get("parentPath").and_then(Value::as_str),
        Some(parent_path.as_str())
    );
    let entries = some_or_panic(
        result.get("entries").and_then(Value::as_array),
        "browse entries",
    );
    assert_eq!(entries.len(), 1);
    let entry = some_or_panic(entries.first(), "browse entry");
    assert_eq!(entry.get("name").and_then(Value::as_str), Some("nested"));
    assert_eq!(
        entry.get("fullPath").and_then(Value::as_str),
        Some(full_path.as_str())
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn environment_id_persists_across_restarts_and_differs_per_data_dir() {
    let data_dir_a = ok_or_panic(tempfile::tempdir(), "data tempdir a");
    let data_dir_b = ok_or_panic(tempfile::tempdir(), "data tempdir b");

    // First boot on data_dir_a creates a persisted identity with the initial defaults.
    let listener1 = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind 1");
    let mut cfg1 = DaemonConfig::new(data_dir_a.path().to_path_buf(), "0.1.0-test");
    cfg1.machine_kind = MachineKind::Server;
    cfg1.label = Some("Build Box".to_string());
    let handle1 = ok_or_panic(DaemonHandle::start(listener1, cfg1).await, "start daemon 1");
    let id_a1 = handle1.state().environment_id.clone();
    assert!(!id_a1.is_empty());
    assert_eq!(handle1.state().system_info().environment_id, id_a1);
    assert_eq!(handle1.state().environment_label, "Build Box");
    assert_eq!(handle1.state().machine_kind, "server");
    handle1.shutdown().await;

    // Second boot on data_dir_a keeps the exact same identity and does not overwrite label/kind.
    let listener2 = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind 2");
    let mut cfg2 = DaemonConfig::new(data_dir_a.path().to_path_buf(), "0.1.0-test");
    cfg2.machine_kind = MachineKind::Desktop;
    cfg2.label = Some("Should Not Overwrite".to_string());
    let handle2 = ok_or_panic(DaemonHandle::start(listener2, cfg2).await, "start daemon 2");
    assert_eq!(handle2.state().environment_id, id_a1);
    assert_eq!(handle2.state().system_info().environment_id, id_a1);
    assert_eq!(handle2.state().environment_label, "Build Box");
    assert_eq!(handle2.state().machine_kind, "server");
    handle2.shutdown().await;

    // A separate data dir gets a distinct environment id.
    let listener3 = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind 3");
    let cfg3 = DaemonConfig::new(data_dir_b.path().to_path_buf(), "0.1.0-test");
    let handle3 = ok_or_panic(DaemonHandle::start(listener3, cfg3).await, "start daemon 3");
    assert!(!handle3.state().environment_id.is_empty());
    assert_ne!(handle3.state().environment_id, id_a1);
    assert_eq!(handle3.state().machine_kind, "desktop");
    handle3.shutdown().await;
}
