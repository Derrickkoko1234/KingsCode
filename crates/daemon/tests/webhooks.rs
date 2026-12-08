//! Webhook intake end to end: `POST /hooks/scheduled-tasks/{token}` through the real router and
//! middleware, against a real daemon.

use std::fmt::Debug;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use kingscode_daemon::{DaemonConfig, DaemonHandle, build_router};
use kingscode_protocol::{
    InteractionMode, ProjectAddParams, RuntimeMode, ScheduledTaskSchedule,
    ScheduledTaskWebhookSignature, TaskModelSelection, TaskThreadMode,
};
use kingscode_test_fixtures::fake_acp_agent_bin_path;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tower::ServiceExt;

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

fn hmac_hex(key: &[u8], message: &[u8]) -> String {
    let mut block = [0u8; 64];
    for (slot, byte) in block.iter_mut().zip(key) {
        *slot = *byte;
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|byte| byte ^ 0x36));
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(block.map(|byte| byte ^ 0x5c));
    outer.update(inner.finalize());
    outer
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

struct Fixture {
    _data: tempfile::TempDir,
    _proj: tempfile::TempDir,
    handle: Arc<DaemonHandle>,
    task_id: String,
    path: String,
}

/// A daemon with one signed, filtered webhook task.
async fn fixture() -> Fixture {
    let data = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind");
    let cfg = DaemonConfig::new(data.path().to_path_buf(), "0.1.0-test");
    let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
    let fake_bin = ok_or_panic(fake_acp_agent_bin_path(), "fake-acp-agent");
    handle.state().agent_manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );
    let state = handle.state().clone();
    let project = ok_or_panic(
        state
            .store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj.path().to_string_lossy().into_owned(),
                name: None,
                setup_script: None,
            })
            .await,
        "add project",
    );
    let schedule = ScheduledTaskSchedule::Webhook {
        signature: Some(ScheduledTaskWebhookSignature {
            header: "x-hub-signature-256".to_string(),
            encoding: "hex".to_string(),
            prefix: "sha256=".to_string(),
        }),
        max_delivery_age_minutes: None,
        dedupe: Some(json!({ "replayKey": "{{headers.x-delivery}}" })),
        filters: Some(json!([{ "path": "body.action", "op": "equals", "value": "closed" }])),
    };
    let record = ok_or_panic(
        state
            .store
            .upsert_scheduled_task(
                None,
                &project.id,
                "On PR close",
                "Review {{body.pr.title}}",
                true,
                &schedule,
                None,
                TaskThreadMode::NewThread,
                &json!({ "type": "root" }),
                &TaskModelSelection {
                    agent_id: "opencode".to_string(),
                    instance_id: None,
                    model: None,
                    options: None,
                },
                RuntimeMode::FullAccess,
                InteractionMode::Default,
                "user",
                "web",
                None,
                None,
                None,
                None,
            )
            .await,
        "upsert",
    );
    let task = ok_or_panic(
        kingscode_daemon::webhooks::sync_after_save(
            &state,
            &record.task.id,
            Some(Some("s3cret".to_string())),
        )
        .await,
        "sync webhook",
    );
    let Some(webhook) = task.webhook else {
        panic!("a webhook task gets a URL");
    };
    assert!(webhook.has_secret);
    Fixture {
        _data: data,
        _proj: proj,
        handle,
        task_id: task.id,
        path: webhook.path,
    }
}

async fn post(
    fixture: &Fixture,
    path: &str,
    body: &str,
    headers: &[(&str, String)],
) -> (StatusCode, Value) {
    let state = fixture.handle.state().clone();
    let app = build_router(state.clone());
    let mut builder = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::HOST, &state.expected_host)
        .header(header::CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    let request = ok_or_panic(builder.body(Body::from(body.to_string())), "build request");
    let response = ok_or_panic(app.oneshot(request).await, "oneshot");
    let status = response.status();
    let bytes = ok_or_panic(to_bytes(response.into_body(), 1 << 20).await, "body");
    let value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(_) => Value::Null,
    };
    (status, value)
}

#[tokio::test]
async fn allowlisted_preflight_to_unregistered_webhook_is_forbidden() {
    let data = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind");
    let config = DaemonConfig::new(data.path().to_path_buf(), "0.1.0-test");
    let handle = ok_or_panic(DaemonHandle::start(listener, config).await, "start daemon");
    let state = Arc::clone(handle.state());
    let request = ok_or_panic(
        Request::builder()
            .method("OPTIONS")
            .uri("/hooks/x")
            .header(header::HOST, &state.expected_host)
            .header(header::ORIGIN, "tauri://localhost")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .body(Body::empty()),
        "build webhook preflight",
    );
    let response = ok_or_panic(
        build_router(state).oneshot(request).await,
        "webhook preflight",
    );
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(
        !response
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
    );
    handle.shutdown().await;
}

fn outcome(reply: &Value) -> Option<&str> {
    reply.get("outcome").and_then(Value::as_str)
}

fn signed(body: &str, delivery: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "x-hub-signature-256",
            format!("sha256={}", hmac_hex(b"s3cret", body.as_bytes())),
        ),
        ("x-delivery", delivery.to_string()),
    ]
}

#[tokio::test]
async fn a_webhook_request_is_checked_recorded_and_runs_the_task() {
    let fixture = fixture().await;
    let state = fixture.handle.state().clone();

    // An unknown token is not found; a browser may not call a webhook at all.
    let (status, _) = post(&fixture, "/hooks/scheduled-tasks/nope", "{}", &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = post(
        &fixture,
        &fixture.path,
        "{}",
        &[("origin", "tauri://localhost".to_string())],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A missing or wrong signature is refused.
    let body = r#"{"action":"closed","pr":{"title":"Fix login"}}"#;
    let (status, reply) = post(&fixture, &fixture.path, body, &[]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(outcome(&reply), Some("rejected_signature"));

    // A signed request the filter does not match is recorded but runs nothing.
    let other = r#"{"action":"opened"}"#;
    let (status, reply) = post(&fixture, &fixture.path, other, &signed(other, "d0")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(outcome(&reply), Some("filtered"));

    // A signed, matching request starts a run with the prompt filled from the body.
    let (status, reply) = post(&fixture, &fixture.path, body, &signed(body, "d1")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{reply}");
    assert_eq!(outcome(&reply), Some("accepted"));
    let Some(delivery_id) = reply.get("deliveryId").and_then(Value::as_str) else {
        panic!("an accepted delivery has an id");
    };
    let delivery = ok_or_panic(
        state
            .store
            .get_webhook_delivery(&fixture.task_id, delivery_id)
            .await,
        "get delivery",
    );
    assert!(delivery.summary.signature_verified);
    assert_eq!(
        delivery.rendered_prompt.as_deref(),
        Some("Review Fix login")
    );

    // The same delivery again is a duplicate (its replay key was seen).
    let (status, reply) = post(&fixture, &fixture.path, body, &signed(body, "d1")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(outcome(&reply), Some("duplicate"));

    let deliveries = ok_or_panic(
        state
            .store
            .list_webhook_deliveries(&fixture.task_id, 50)
            .await,
        "list deliveries",
    );
    assert_eq!(deliveries.len(), 4);

    // A turned-off task refuses requests.
    ok_or_panic(
        state
            .store
            .set_scheduled_task_enabled(&fixture.task_id, false, None)
            .await,
        "disable",
    );
    let (status, reply) = post(&fixture, &fixture.path, body, &signed(body, "d2")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(outcome(&reply), Some("disabled"));

    // Rotating the token retires the old URL.
    let rotated = ok_or_panic(
        kingscode_daemon::webhooks::rotate_token(&state, &fixture.task_id).await,
        "rotate",
    );
    let Some(new_path) = rotated.webhook.map(|webhook| webhook.path) else {
        panic!("a rotated task keeps a URL");
    };
    assert_ne!(new_path, fixture.path);
    let (status, _) = post(&fixture, &fixture.path, body, &signed(body, "d3")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    fixture.handle.shutdown().await;
}
