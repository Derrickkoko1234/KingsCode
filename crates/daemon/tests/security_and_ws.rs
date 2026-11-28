//! Security, locking, and end-to-end WebSocket RPC integration tests for `kingscode-daemon`.

use std::fmt::Debug;

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use kingscode_daemon::{DaemonConfig, DaemonError, DaemonHandle, build_router};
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
        assert_eq!(
            descriptor.get("environmentId").and_then(Value::as_str),
            Some("kingscode-local")
        );
        assert_eq!(
            descriptor.get("label").and_then(Value::as_str),
            Some("KingsCode Local")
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

    // Rejected origins/hosts get 403 and no Access-Control-Allow-Origin header.
    let rejected_cases = [
        (expected_host.as_str(), Some("https://evil.example")),
        (expected_host.as_str(), Some("null")),
        (expected_host.as_str(), None),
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
            ServerFrame::Event { seq, event, .. } => buffered_events.push((seq, event)),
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
            events.push((seq, event));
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
            events.push((seq, event));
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
