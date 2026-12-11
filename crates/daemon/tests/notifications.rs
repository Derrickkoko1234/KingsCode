//! WebSocket integration test for the `notifications.*` RPCs: the inbox snapshot, acting on
//! one notification's action, and marking notifications read.

use std::fmt::Debug;
use std::sync::Arc;

use axum::http::header;
use futures_util::{SinkExt, StreamExt};
use kingscode_core::NewNotification;
use kingscode_daemon::{DaemonConfig, DaemonHandle};
use kingscode_protocol::{
    ClientFrame, NotificationAction, NotificationLevel, NotificationSourceKind, ServerFrame,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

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

async fn start_daemon() -> (tempfile::TempDir, Arc<DaemonHandle>) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind listener");
    let cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
    (data_dir, handle)
}

async fn connect(handle: &DaemonHandle) -> WsStream {
    let bootstrap = handle.bootstrap();
    let mut request = ok_or_panic(bootstrap.ws_url.as_str().into_client_request(), "ws req");
    request.headers_mut().insert(
        header::ORIGIN,
        ok_or_panic(header::HeaderValue::from_str("tauri://localhost"), "origin"),
    );
    let (mut ws, _) = ok_or_panic(tokio_tungstenite::connect_async(request).await, "connect");
    let auth = ok_or_panic(
        serde_json::to_string(&ClientFrame::Auth {
            token: bootstrap.token,
        }),
        "serialize auth",
    );
    ok_or_panic(ws.send(WsMessage::Text(auth.into())).await, "send auth");
    let first = ok_or_panic(some_or_panic(ws.next().await, "auth_ok"), "auth_ok msg");
    let WsMessage::Text(txt) = first else {
        panic!("expected text auth_ok frame");
    };
    let parsed: ServerFrame = ok_or_panic(serde_json::from_str(&txt), "parse auth_ok");
    assert!(matches!(parsed, ServerFrame::AuthOk { .. }));
    ws
}

/// Sends one RPC and returns its result, or the `(code, message)` of its error.
async fn call(ws: &mut WsStream, method: &str, params: Value) -> Result<Value, (String, String)> {
    let req_id = uuid::Uuid::new_v4().to_string();
    let frame = ClientFrame::Req {
        id: req_id.clone(),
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
        if let ServerFrame::Res {
            id,
            ok,
            result,
            error,
        } = parsed
            && id == req_id
        {
            if ok {
                return Ok(match result {
                    Some(value) => value,
                    None => Value::Null,
                });
            }
            let error = some_or_panic(error, "error payload");
            return Err((error.code, error.message));
        }
    }
}

async fn call_ok(ws: &mut WsStream, method: &str, params: Value) -> Value {
    match call(ws, method, params).await {
        Ok(value) => value,
        Err(err) => panic!("RPC {method} failed: {err:?}"),
    }
}

fn notification(title: &str, actions: Vec<NotificationAction>) -> NewNotification {
    NewNotification {
        source_kind: NotificationSourceKind::Automation,
        source_id: None,
        level: NotificationLevel::Info,
        title: title.to_string(),
        body: None,
        actions,
        sound: None,
    }
}

fn unread_of(snapshot: &Value) -> i64 {
    some_or_panic(snapshot.get("unread").and_then(Value::as_i64), "unread")
}

fn notification_count(snapshot: &Value) -> usize {
    some_or_panic(
        snapshot
            .get("notifications")
            .and_then(Value::as_array)
            .map(Vec::len),
        "notifications",
    )
}

#[tokio::test]
async fn notifications_subscribe_act_and_mark_read() {
    let (_data_dir, handle) = start_daemon().await;
    let mut ws = connect(&handle).await;

    let url = "https://example.com/run";
    let with_action = ok_or_panic(
        handle
            .state()
            .store
            .create_notification(notification(
                "Run finished",
                vec![NotificationAction::OpenUrl {
                    url: url.to_string(),
                }],
            ))
            .await,
        "create notification with action",
    );
    let plain = ok_or_panic(
        handle
            .state()
            .store
            .create_notification(notification("Build failed", Vec::new()))
            .await,
        "create notification without action",
    );

    let snapshot = call_ok(&mut ws, "notifications.subscribe", Value::Null).await;
    assert_eq!(notification_count(&snapshot), 2);
    assert_eq!(unread_of(&snapshot), 2);

    let acted = call_ok(
        &mut ws,
        "notifications.act",
        json!({ "id": with_action.id, "actionIndex": 0 }),
    )
    .await;
    assert_eq!(
        acted.get("action"),
        Some(&json!({ "type": "open_url", "url": url }))
    );

    let after_act = call_ok(&mut ws, "notifications.subscribe", Value::Null).await;
    assert_eq!(unread_of(&after_act), 1);

    let marked = call_ok(&mut ws, "notifications.markRead", json!({ "ids": [] })).await;
    assert_eq!(marked.get("unread").and_then(Value::as_i64), Some(0));

    let out_of_range = call_ok(
        &mut ws,
        "notifications.act",
        json!({ "id": plain.id, "actionIndex": 5 }),
    )
    .await;
    assert_eq!(out_of_range.get("action"), Some(&Value::Null));
}

#[tokio::test]
async fn committed_turn_alert_retries_ntfy_with_only_generic_metadata() {
    use axum::Router;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;
    use kingscode_protocol::{DurableEvent, ProjectAddParams, ThreadCreateParams};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let (_data_dir, handle) = start_daemon().await;
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind ntfy listener");
    let addr = ok_or_panic(listener.local_addr(), "ntfy address");
    let (received_tx, mut received_rx) = tokio::sync::mpsc::unbounded_channel();
    let first_attempt = Arc::new(AtomicBool::new(true));
    let router = Router::new().route(
        "/topic",
        post(move |headers: HeaderMap, body: String| {
            let received_tx = received_tx.clone();
            let first_attempt = Arc::clone(&first_attempt);
            async move {
                let _ = received_tx.send((headers, body));
                if first_attempt.swap(false, Ordering::Relaxed) {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::NO_CONTENT
                }
            }
        }),
    );
    let ntfy_task = tokio::spawn(async move { axum::serve(listener, router).await });

    let state = handle.state();
    let project_dir = ok_or_panic(tempfile::tempdir(), "project tempdir");
    let project = ok_or_panic(
        state
            .store
            .add_project(ProjectAddParams {
                id: None,
                root_path: project_dir.path().to_string_lossy().into_owned(),
                name: Some("Private project title".to_string()),
                setup_script: None,
            })
            .await,
        "add project",
    );
    let params: ThreadCreateParams = ok_or_panic(
        serde_json::from_value(json!({
            "projectId": project.id,
            "title": "Private thread title",
        })),
        "create thread params",
    );
    let thread = ok_or_panic(
        state.store.create_thread(params, "opencode").await,
        "create thread",
    );

    let mut settings = ok_or_panic(state.store.get_settings().await, "get settings");
    settings.outbound_notifications.webhook_url = format!("http://{addr}/topic");
    let mut ws = connect(&handle).await;
    call_ok(
        &mut ws,
        "system.settings_set",
        json!({ "settings": settings }),
    )
    .await;

    let terminal = DurableEvent::TurnFailed {
        thread_id: thread.id.clone(),
        turn_id: "internal-turn-id".to_string(),
        message: "Private failure output".to_string(),
        auth_required: false,
        failure_class: None,
        usage_limit_reset_at_ms: None,
        finished_at_ms: 1,
    };
    for event in [terminal.clone(), terminal] {
        ok_or_panic(
            state
                .store
                .append_durable_event(&thread.id, None, event)
                .await,
            "commit turn event",
        );
    }
    for _ in 0..2 {
        let (headers, body) = some_or_panic(
            ok_or_panic(
                tokio::time::timeout(Duration::from_secs(5), received_rx.recv()).await,
                "await ntfy publish",
            ),
            "ntfy publish",
        );
        assert_eq!(body, "Run failed");
        assert_eq!(
            headers.get("Title").and_then(|value| value.to_str().ok()),
            Some("Run failed")
        );
        assert_eq!(
            headers.get("Tags").and_then(|value| value.to_str().ok()),
            Some("turn_failed")
        );
        let link = format!("kingscode://thread/{}/{}", state.environment_id, thread.id);
        assert_eq!(
            headers.get("Click").and_then(|value| value.to_str().ok()),
            Some(link.as_str())
        );
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(150), received_rx.recv())
            .await
            .is_err()
    );
    handle.shutdown().await;
    ntfy_task.abort();
}
