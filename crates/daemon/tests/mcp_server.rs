//! Integration tests for the loopback MCP server: protocol handling, auth, origin rules, and
//! each tool's success and error paths against a real daemon (in-process router).

use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use kingscode_core::ThreadBroadcastItem;
use kingscode_daemon::{DaemonConfig, DaemonHandle, DaemonState, build_router};
use kingscode_protocol::{
    AgentBackgroundTask, DurableEvent, EphemeralDelta, ProjectAddParams, RuntimeMode, Thread,
    ThreadCreateParams, ThreadStatus,
};
use kingscode_test_fixtures::fake_acp_agent_bin_path;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt;

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

/// Parses a response body, or `Null` when it is not JSON (for example an empty 202).
fn json_or_null(bytes: &[u8]) -> Value {
    match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(_) => Value::Null,
    }
}

fn some_or_panic<T>(opt: Option<T>, ctx: &str) -> T {
    match opt {
        Some(val) => val,
        None => panic!("{ctx}: unexpected None"),
    }
}

struct Harness {
    _data_dir: tempfile::TempDir,
    proj_dir: tempfile::TempDir,
    handle: Arc<DaemonHandle>,
    app: Router,
}

impl Harness {
    async fn start() -> Self {
        let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
        let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
        let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind");
        let cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
        let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
        let fake_bin = ok_or_panic(fake_acp_agent_bin_path(), "fake-acp-agent");
        handle.state().agent_manager.set_agent_override(
            "opencode",
            fake_bin.to_string_lossy().into_owned(),
            Vec::new(),
        );
        let app = build_router(handle.state().clone());
        Self {
            _data_dir: data_dir,
            proj_dir,
            handle,
            app,
        }
    }

    fn state(&self) -> &Arc<DaemonState> {
        self.handle.state()
    }

    fn use_fake_claude(&self) {
        let fake = ok_or_panic(
            kingscode_test_fixtures::fake_claude_cli_bin_path(),
            "Claude fixture",
        );
        self.state().agent_manager.set_agent_override(
            "claude-code",
            fake.to_string_lossy().into_owned(),
            Vec::new(),
        );
    }

    async fn add_project(&self, name: &str) -> String {
        let dir = self.proj_dir.path().join(name);
        ok_or_panic(std::fs::create_dir_all(&dir), "project dir");
        ok_or_panic(
            self.state()
                .store
                .add_project(ProjectAddParams {
                    id: None,
                    root_path: dir.to_string_lossy().into_owned(),
                    name: Some(name.to_string()),
                    setup_script: None,
                })
                .await,
            "add_project",
        )
        .id
    }

    async fn add_thread(&self, project_id: &str, runtime_mode: Option<RuntimeMode>) -> Thread {
        ok_or_panic(
            self.state()
                .store
                .create_thread(
                    ThreadCreateParams {
                        id: None,
                        project_id: project_id.to_string(),
                        title: Some("Thread".to_string()),
                        provider: None,
                        provider_agent_id: None,
                        model: None,
                        workspace_mode: None,
                        runtime_mode,
                        interaction_mode: None,
                        branch: None,
                        base_ref: None,
                        worktree_path: None,
                        start_from_origin: None,
                        initial_message: None,
                        worktree_submodules: None,
                    },
                    "opencode",
                )
                .await,
            "create_thread",
        )
    }

    /// A bearer token for a session of `thread_id`, as the agent manager would issue.
    async fn token_for(&self, thread_id: &str) -> String {
        let provider = self.state().mcp.provider();
        let grant = some_or_panic(
            provider
                .grant(thread_id.to_string(), "opencode".to_string())
                .await,
            "grant",
        );
        grant.token
    }

    /// POSTs to `/mcp` as an agent would; returns status and the JSON body (or `Null`).
    async fn post(
        &self,
        token: Option<&str>,
        origin: Option<&str>,
        body: Vec<u8>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, &self.state().expected_host)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream");
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        let response = ok_or_panic(
            self.app
                .clone()
                .oneshot(ok_or_panic(builder.body(Body::from(body)), "request"))
                .await,
            "oneshot",
        );
        let status = response.status();
        let bytes = ok_or_panic(to_bytes(response.into_body(), 1 << 20).await, "body");
        (status, json_or_null(&bytes))
    }

    async fn rpc(&self, token: &str, method: &str, params: Value) -> (StatusCode, Value) {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        self.post(Some(token), None, body.to_string().into_bytes())
            .await
    }

    /// Calls a tool and returns `(is_error, parsed JSON result or the error text)`.
    async fn call_tool(&self, token: &str, name: &str, args: Value) -> (bool, Value) {
        let (status, body) = self
            .rpc(
                token,
                "tools/call",
                json!({ "name": name, "arguments": args }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "tools/call HTTP status: {body}");
        let result = some_or_panic(body.get("result"), "tools/call result");
        let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
        let text = some_or_panic(
            result.pointer("/content/0/text").and_then(Value::as_str),
            "result text",
        );
        let value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(_) => json!(text),
        };
        (is_error, value)
    }
}

async fn wait_until<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..100 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

fn tool_names(list: &Value) -> Vec<String> {
    list.pointer("/result/tools")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |tools| {
            tools
                .iter()
                .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
}

#[tokio::test]
async fn initialize_negotiates_the_protocol_version_and_lists_tools() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;

    for (asked, expected) in [
        ("2025-06-18", "2025-06-18"),
        ("2025-03-26", "2025-03-26"),
        ("2024-11-05", "2024-11-05"),
        ("1999-01-01", "2025-06-18"),
    ] {
        let (status, body) = h
            .rpc(
                &token,
                "initialize",
                json!({ "protocolVersion": asked, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"} }),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body.pointer("/result/protocolVersion")
                .and_then(Value::as_str),
            Some(expected)
        );
        assert_eq!(
            body.pointer("/result/serverInfo/name")
                .and_then(Value::as_str),
            Some("kingscode")
        );
        assert!(body.pointer("/result/capabilities/tools").is_some());
    }

    let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let (status, _) = h
        .post(Some(&token), None, notification.to_string().into_bytes())
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let (status, body) = h.rpc(&token, "ping", json!({})).await;
    assert_eq!(
        (status, body.get("result")),
        (StatusCode::OK, Some(&json!({})))
    );

    let (_, list) = h.rpc(&token, "tools/list", json!({})).await;
    let names = tool_names(&list);
    for expected in [
        "request_secret",
        "send_to_user",
        "thread_list",
        "thread_read",
        "thread_launch",
        "thread_send",
        "thread_interrupt",
        "orchestrator_capabilities",
        "delegate_task",
        "task_status",
        "task_cancel",
        "report_background_task",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "missing {expected}: {names:?}"
        );
    }
    // Nothing that deletes.
    assert!(names.iter().all(|name| !name.contains("delete")));

    let (status, body) = h.rpc(&token, "resources/list", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body.pointer("/error/code").and_then(Value::as_i64),
        Some(-32601)
    );
    h.handle.shutdown().await;
}

#[tokio::test]
async fn bad_json_unknown_tools_and_bad_arguments_fail_cleanly() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;

    let (status, body) = h.post(Some(&token), None, b"{not json".to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body.pointer("/error/code").and_then(Value::as_i64),
        Some(-32700)
    );

    let (status, body) = h
        .rpc(
            &token,
            "tools/call",
            json!({ "name": "format_disk", "arguments": {} }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body.pointer("/error/code").and_then(Value::as_i64),
        Some(-32602)
    );

    let (status, body) = h
        .rpc(
            &token,
            "tools/call",
            json!({ "name": "send_to_user", "arguments": "no" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body.pointer("/error/code").and_then(Value::as_i64),
        Some(-32602)
    );

    let wrong_version = json!({ "jsonrpc": "1.0", "id": 5, "method": "ping" });
    let (_, body) = h
        .post(Some(&token), None, wrong_version.to_string().into_bytes())
        .await;
    assert_eq!(
        body.pointer("/error/code").and_then(Value::as_i64),
        Some(-32600)
    );

    // Invalid tool input is a tool error the agent can read, not a protocol error.
    let (is_error, text) = h
        .call_tool(&token, "send_to_user", json!({ "message": "  " }))
        .await;
    assert!(is_error);
    assert!(text.as_str().is_some_and(|text| text.contains("message")));
    let (is_error, _) = h
        .call_tool(
            &token,
            "send_to_user",
            json!({ "message": "x".repeat(4_001) }),
        )
        .await;
    assert!(is_error);
    h.handle.shutdown().await;
}

#[tokio::test]
async fn auth_origin_and_host_rules_protect_the_endpoint() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" })
        .to_string()
        .into_bytes();

    // Missing, wrong and UI-token credentials are all rejected.
    let ui_token = h.state().token.as_str().to_string();
    for bad in [None, Some("nope"), Some(ui_token.as_str())] {
        let (status, _) = h.post(bad, None, ping.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "token {bad:?}");
    }

    // A valid token works with no Origin, but never from a browser origin, even an allowed one.
    let (status, _) = h.post(Some(&token), None, ping.clone()).await;
    assert_eq!(status, StatusCode::OK);
    for origin in ["tauri://localhost", "https://evil.example", "null"] {
        let (status, _) = h.post(Some(&token), Some(origin), ping.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "origin {origin}");
    }

    // The exact loopback Host is still required (DNS rebinding).
    let request = ok_or_panic(
        Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, "evil.example")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::from(ping.clone())),
        "request",
    );
    let response = ok_or_panic(h.app.clone().oneshot(request).await, "oneshot");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // There is no server-initiated stream.
    let request = ok_or_panic(
        Request::builder()
            .method(Method::GET)
            .uri("/mcp")
            .header(header::HOST, &h.state().expected_host)
            .body(Body::empty()),
        "request",
    );
    let response = ok_or_panic(h.app.clone().oneshot(request).await, "oneshot");
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);

    // Once the session ends, the same token fails.
    h.state().mcp.provider().revoke(&token);
    let (status, _) = h.post(Some(&token), None, ping).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(h.state().mcp.sessions.is_empty());
    h.handle.shutdown().await;
}

#[tokio::test]
async fn send_to_user_returns_the_message_for_the_timeline() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;
    let (is_error, result) = h
        .call_tool(
            &token,
            "send_to_user",
            json!({ "message": "**Done** building" }),
        )
        .await;
    assert!(!is_error);
    assert_eq!(result.get("sentMessage"), Some(&json!("**Done** building")));
    h.handle.shutdown().await;
}

/// The next live item must be the thread's new background-task set.
fn assert_background_delta(
    live: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
    expected: &[AgentBackgroundTask],
) {
    match live.try_recv() {
        Ok(ThreadBroadcastItem::Delta(EphemeralDelta::BackgroundTasksChanged {
            tasks, ..
        })) => {
            assert_eq!(tasks, expected.to_vec());
        }
        other => panic!("expected a background-tasks delta, got {other:?}"),
    }
}

/// The live channel is quiet: nothing was published.
fn assert_no_delta(live: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>) {
    assert!(
        matches!(
            live.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ),
        "nothing should have been published"
    );
}

fn agent_task(
    task_id: &str,
    task_type: &str,
    description: &str,
    command: Option<&str>,
    call_id: Option<&str>,
) -> AgentBackgroundTask {
    AgentBackgroundTask {
        task_id: task_id.to_string(),
        task_type: task_type.to_string(),
        description: description.to_string(),
        command: command.map(str::to_string),
        parent_task_id: None,
        call_id: call_id.map(str::to_string),
    }
}

#[tokio::test]
async fn report_background_task_shows_running_work_until_the_session_ends() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let other = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;
    let other_token = h.token_for(&other.id).await;

    // The channel the background-work bar listens on.
    let mut live = match h.state().store.subscribe_thread(&thread.id, 0).await {
        Ok(subscription) => subscription.live_rx,
        Err(err) => panic!("subscribe: {err:?}"),
    };

    // An OpenCode-style report: a CI watch left running, with its command for the details.
    let (is_error, result) = h
        .call_tool(
            &token,
            "report_background_task",
            json!({
                "action": "start", "taskId": "watch-1", "taskType": "monitor",
                "description": "Watch CI", "command": "gh run watch 1234", "callId": "toolu_1",
            }),
        )
        .await;
    assert!(!is_error, "{result}");
    assert_eq!(result.get("action").and_then(Value::as_str), Some("start"));
    assert_background_delta(
        &mut live,
        &[agent_task(
            "watch-1",
            "monitor",
            "Watch CI",
            Some("gh run watch 1234"),
            Some("toolu_1"),
        )],
    );

    // A second task publishes the full set, never just the new one.
    let (is_error, _) = h
        .call_tool(
            &token,
            "report_background_task",
            json!({ "action": "start", "taskId": "bash-1", "taskType": "local_bash",
                    "description": "Dev server" }),
        )
        .await;
    assert!(!is_error);
    assert_background_delta(
        &mut live,
        &[
            agent_task(
                "watch-1",
                "monitor",
                "Watch CI",
                Some("gh run watch 1234"),
                Some("toolu_1"),
            ),
            agent_task("bash-1", "local_bash", "Dev server", None, None),
        ],
    );

    // A reconnecting client sees the same set in its thread.subscribe snapshot.
    let snapshot = match h.state().store.subscribe_thread(&thread.id, 0).await {
        Ok(subscription) => subscription.initial.in_flight.background_tasks,
        Err(err) => panic!("subscribe: {err:?}"),
    };
    assert_eq!(
        snapshot,
        Some(vec![
            agent_task(
                "watch-1",
                "monitor",
                "Watch CI",
                Some("gh run watch 1234"),
                Some("toolu_1"),
            ),
            agent_task("bash-1", "local_bash", "Dev server", None, None),
        ])
    );

    // Updates merge into the running task and publish the full set again.
    let (is_error, result) = h
        .call_tool(
            &token,
            "report_background_task",
            json!({ "action": "update", "taskId": "watch-1", "description": "Watch main CI" }),
        )
        .await;
    assert!(!is_error, "{result}");
    assert_background_delta(
        &mut live,
        &[
            agent_task(
                "watch-1",
                "monitor",
                "Watch main CI",
                Some("gh run watch 1234"),
                Some("toolu_1"),
            ),
            agent_task("bash-1", "local_bash", "Dev server", None, None),
        ],
    );

    // Another thread's session only ever sees and touches its own tasks.
    let (is_error, result) = h
        .call_tool(
            &other_token,
            "report_background_task",
            json!({ "action": "list" }),
        )
        .await;
    assert!(!is_error, "{result}");
    assert_eq!(result.get("runningTasks"), Some(&json!([])));
    let (is_error, result) = h
        .call_tool(
            &other_token,
            "report_background_task",
            json!({ "action": "finish", "taskId": "bash-1" }),
        )
        .await;
    assert!(!is_error, "{result}");
    assert_eq!(result.get("finished").and_then(Value::as_bool), Some(false));
    assert_no_delta(&mut live);

    // Finish removes one task; the other keeps running.
    let (is_error, result) = h
        .call_tool(
            &token,
            "report_background_task",
            json!({ "action": "finish", "taskId": "watch-1" }),
        )
        .await;
    assert!(!is_error, "{result}");
    assert_eq!(result.get("finished").and_then(Value::as_bool), Some(true));
    assert_background_delta(
        &mut live,
        &[agent_task("bash-1", "local_bash", "Dev server", None, None)],
    );

    // Finishing again is idempotent and publishes nothing.
    let (is_error, result) = h
        .call_tool(
            &token,
            "report_background_task",
            json!({ "action": "finish", "taskId": "watch-1" }),
        )
        .await;
    assert!(!is_error, "{result}");
    assert_eq!(result.get("finished").and_then(Value::as_bool), Some(false));
    assert_no_delta(&mut live);

    // The agent process ends: its MCP session is revoked and the bar goes idle, however long
    // after the turn that started the work.
    h.state().mcp.provider().revoke(&token);
    assert_background_delta(&mut live, &[]);
    let snapshot = match h.state().store.subscribe_thread(&thread.id, 0).await {
        Ok(subscription) => subscription.initial.in_flight.background_tasks,
        Err(err) => panic!("subscribe: {err:?}"),
    };
    assert_eq!(snapshot, None);

    // Revoking a session that reported nothing publishes nothing.
    h.state().mcp.provider().revoke(&other_token);
    assert_no_delta(&mut live);
    h.handle.shutdown().await;
}

#[tokio::test]
async fn report_background_task_rejects_calls_it_cannot_understand() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;

    for (args, what) in [
        (json!({}), "no action"),
        (
            json!({ "action": "restart", "taskId": "x", "taskType": "monitor" }),
            "an unknown action",
        ),
        (json!({ "action": "start" }), "no task id"),
        (json!({ "action": "start", "taskId": "x" }), "no task type"),
        (
            json!({ "action": "start", "taskId": "x", "taskType": "monitor", "status": "up" }),
            "an unknown argument",
        ),
        (
            json!({ "action": "start", "taskId": "x", "taskType": "monitor",
                    "command": "c".repeat(4_001) }),
            "a command over the length limit",
        ),
    ] {
        let (is_error, result) = h.call_tool(&token, "report_background_task", args).await;
        assert!(is_error, "{what} should fail: {result}");
    }

    // None of it reached the bar.
    let mut live = match h.state().store.subscribe_thread(&thread.id, 0).await {
        Ok(subscription) => subscription.live_rx,
        Err(err) => panic!("subscribe: {err:?}"),
    };
    assert_no_delta(&mut live);
    h.handle.shutdown().await;
}

async fn pending_secret_id(h: &Harness, thread_id: &str) -> Option<String> {
    match h
        .state()
        .store
        .list_pending_user_inputs(Some(thread_id))
        .await
    {
        Ok(pending) => pending.first().map(|input| input.id.clone()),
        Err(_) => None,
    }
}

#[tokio::test]
async fn request_secret_stores_the_value_in_a_private_file_and_never_in_events() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;
    let secret = "sk-test-SUPERSECRET-123";
    // A running thread shows as waiting on the user while the card is open.
    ok_or_panic(
        h.state()
            .store
            .update_thread_status(&thread.id, ThreadStatus::Running, None)
            .await,
        "status",
    );

    let call = {
        let (token, h_app, host) = (
            token.clone(),
            h.app.clone(),
            h.state().expected_host.clone(),
        );
        tokio::spawn(async move {
            let body = json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": { "name": "request_secret", "arguments": {
                    "label": "API key", "reason": "to call the API",
                    "url": "https://example.com/keys" } }
            });
            let request = Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, host)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::from(body.to_string()));
            let response = match request {
                Ok(request) => h_app.oneshot(request).await,
                Err(err) => panic!("request: {err}"),
            };
            let bytes = match response {
                Ok(response) => to_bytes(response.into_body(), 1 << 20).await,
                Err(err) => panic!("oneshot: {err}"),
            };
            match bytes {
                Ok(bytes) => json_or_null(&bytes),
                Err(err) => panic!("body: {err}"),
            }
        })
    };

    let mut request_id = None;
    for _ in 0..100 {
        request_id = pending_secret_id(&h, &thread.id).await;
        if request_id.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let request_id = some_or_panic(request_id, "pending secret request");
    wait_until("thread waiting on the secret card", || {
        let (state, thread_id) = (Arc::clone(h.state()), thread.id.clone());
        async move {
            matches!(
                state.store.get_thread(&thread_id).await,
                Ok(thread) if thread.status == ThreadStatus::WaitingApproval
            )
        }
    })
    .await;

    // The card is stored and announced with its label and the secret marker, nothing else.
    let stored = ok_or_panic(
        h.state().store.get_user_input(&request_id).await,
        "get_user_input",
    );
    assert_eq!(
        stored.requested_schema.pointer("/x-kingscode-secret/label"),
        Some(&json!("API key"))
    );

    // Someone else's thread cannot answer it.
    let denied = kingscode_daemon::mcp::respond_secret_rpc(
        h.state(),
        json!({ "threadId": "other", "requestId": request_id, "action": "save", "values": { "": secret } }),
    )
    .await;
    assert!(denied.is_err());
    // Wrong shape: the card has a single input.
    let mismatch = kingscode_daemon::mcp::respond_secret_rpc(
        h.state(),
        json!({ "threadId": thread.id, "requestId": request_id, "action": "save", "values": { "x": secret } }),
    )
    .await;
    assert!(mismatch.is_err());

    ok_or_panic(
        kingscode_daemon::mcp::respond_secret_rpc(
            h.state(),
            json!({ "threadId": thread.id, "requestId": request_id, "action": "save", "values": { "": secret } }),
        )
        .await,
        "answer",
    );
    let reply = ok_or_panic(call.await, "tool call task");
    let text = some_or_panic(
        reply
            .pointer("/result/content/0/text")
            .and_then(Value::as_str),
        "result text",
    );
    assert!(
        !text.contains(secret),
        "the value must not be in the tool output"
    );
    let result: Value = ok_or_panic(serde_json::from_str(text), "result json");
    assert_eq!(result.get("status"), Some(&json!("saved")));
    let path = std::path::PathBuf::from(some_or_panic(
        result.get("path").and_then(Value::as_str),
        "path",
    ));
    assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), Some(secret));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = ok_or_panic(std::fs::metadata(&path), "metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let dir = some_or_panic(path.parent(), "parent");
        let dir_mode = ok_or_panic(std::fs::metadata(dir), "dir metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    }

    // Events and SQLite hold the card and its outcome, never the value.
    let subscription = ok_or_panic(
        h.state().store.subscribe_thread(&thread.id, 0).await,
        "subscribe",
    );
    let events = ok_or_panic(
        serde_json::to_string(&subscription.initial.events),
        "events json",
    );
    assert!(!events.contains(secret));
    assert!(events.contains("user_input_resolved"));
    let resolved = ok_or_panic(
        h.state().store.get_user_input(&request_id).await,
        "get_user_input",
    );
    // Accepted with no content at all: an empty object, never the value.
    assert_eq!(resolved.content, Some(json!({})));
    assert_eq!(format!("{:?}", resolved.status), "Answered");

    // The files outlive the turn, so later turns can reuse them...
    ok_or_panic(
        h.state()
            .store
            .update_thread_status(&thread.id, ThreadStatus::Idle, None)
            .await,
        "status",
    );
    assert!(path.exists(), "secret file kept after the turn");
    // ...and go away with the thread.
    ok_or_panic(
        h.state().store.delete_thread(&thread.id).await,
        "delete thread",
    );
    wait_until("secret file cleanup", || {
        let path = path.clone();
        async move { !path.exists() }
    })
    .await;
    h.handle.shutdown().await;
}

#[tokio::test]
async fn request_secret_decline_cancel_and_hangup_close_the_card() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;
    let args = json!({ "label": "Token", "reason": "deploy" });

    // Declined.
    let call = {
        let (h_app, host, token, args) = (
            h.app.clone(),
            h.state().expected_host.clone(),
            token.clone(),
            args.clone(),
        );
        tokio::spawn(async move {
            let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "request_secret", "arguments": args } });
            let request = Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, host)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::from(body.to_string()));
            match request {
                Ok(request) => match h_app.oneshot(request).await {
                    Ok(response) => to_bytes(response.into_body(), 1 << 20).await.ok(),
                    Err(err) => panic!("oneshot: {err}"),
                },
                Err(err) => panic!("request: {err}"),
            }
        })
    };
    wait_until("pending request", || async {
        pending_secret_id(&h, &thread.id).await.is_some()
    })
    .await;
    let request_id = some_or_panic(pending_secret_id(&h, &thread.id).await, "request id");
    ok_or_panic(
        kingscode_daemon::mcp::respond_secret_rpc(
            h.state(),
            json!({ "threadId": thread.id, "requestId": request_id, "action": "decline" }),
        )
        .await,
        "decline",
    );
    let bytes = some_or_panic(ok_or_panic(call.await, "task"), "body");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    assert!(text.contains("declined"), "{text}");
    let stored = ok_or_panic(h.state().store.get_user_input(&request_id).await, "get");
    assert_eq!(format!("{:?}", stored.status), "Declined");

    // The agent hangs up (the handler future is dropped): the card is cancelled, not stuck.
    let hung_up = {
        let (h_app, host, token, args) = (
            h.app.clone(),
            h.state().expected_host.clone(),
            token.clone(),
            args.clone(),
        );
        tokio::spawn(async move {
            let body = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "request_secret", "arguments": args } });
            let request = Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, host)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::from(body.to_string()));
            if let Ok(request) = request {
                let _ = h_app.oneshot(request).await;
            }
        })
    };
    wait_until("second request", || async {
        pending_secret_id(&h, &thread.id).await.is_some()
    })
    .await;
    let second_id = some_or_panic(pending_secret_id(&h, &thread.id).await, "second id");
    hung_up.abort();
    wait_until("hang-up cleanup", || async {
        match h.state().store.get_user_input(&second_id).await {
            Ok(input) => format!("{:?}", input.status) == "Cancelled",
            Err(_) => false,
        }
    })
    .await;

    // Revoking the session (the agent process ended) resolves a waiting request as cancelled.
    let (is_error, result) = {
        let waiting = {
            let (h_app, host, token) = (
                h.app.clone(),
                h.state().expected_host.clone(),
                token.clone(),
            );
            tokio::spawn(async move {
                let body = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                    "params": { "name": "request_secret", "arguments": { "label": "A", "reason": "b" } } });
                let request = Request::builder()
                    .method(Method::POST)
                    .uri("/mcp")
                    .header(header::HOST, host)
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::from(body.to_string()));
                match request {
                    Ok(request) => match h_app.oneshot(request).await {
                        Ok(response) => to_bytes(response.into_body(), 1 << 20).await.ok(),
                        Err(err) => panic!("oneshot: {err}"),
                    },
                    Err(err) => panic!("request: {err}"),
                }
            })
        };
        wait_until("third request", || async {
            pending_secret_id(&h, &thread.id).await.is_some()
        })
        .await;
        h.state().mcp.provider().revoke(&token);
        let bytes = some_or_panic(ok_or_panic(waiting.await, "task"), "body");
        let parsed: Value = ok_or_panic(serde_json::from_slice(&bytes), "json");
        let text = some_or_panic(
            parsed
                .pointer("/result/content/0/text")
                .and_then(Value::as_str),
            "text",
        );
        (false, json_or_null(text.as_bytes()))
    };
    assert!(!is_error);
    assert_eq!(result.get("status"), Some(&json!("cancelled")));
    h.handle.shutdown().await;
}

#[tokio::test]
async fn request_secret_rejects_invalid_input_before_creating_a_card() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;
    for bad in [
        json!({ "reason": "r" }),
        json!({ "label": "l", "reason": "r", "url": "file:///etc/passwd" }),
        json!({ "label": "l", "reason": "r", "fields": [{ "name": "a/b", "label": "x" }] }),
        json!({ "label": "l".repeat(500), "reason": "r" }),
    ] {
        let (is_error, _) = h.call_tool(&token, "request_secret", bad).await;
        assert!(is_error);
    }
    assert!(pending_secret_id(&h, &thread.id).await.is_none());
    h.handle.shutdown().await;
}

fn thread_ids(result: &Value) -> Vec<String> {
    result
        .get("threads")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |threads| {
            threads
                .iter()
                .filter_map(|thread| thread.get("threadId").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
}

#[tokio::test]
async fn thread_tools_are_scoped_to_the_callers_project() {
    let h = Harness::start().await;
    let project = h.add_project("mine").await;
    let other_project = h.add_project("other").await;
    let me = h.add_thread(&project, None).await;
    let sibling = h.add_thread(&project, None).await;
    let stranger = h.add_thread(&other_project, None).await;
    let token = h.token_for(&me.id).await;

    let (is_error, listed) = h.call_tool(&token, "thread_list", json!({})).await;
    assert!(!is_error);
    let ids = thread_ids(&listed);
    assert!(ids.contains(&me.id) && ids.contains(&sibling.id));
    assert!(!ids.contains(&stranger.id), "other projects stay hidden");
    let (is_error, limited) = h
        .call_tool(&token, "thread_list", json!({ "limit": 1 }))
        .await;
    assert!(!is_error);
    assert_eq!(thread_ids(&limited).len(), 1);
    let (is_error, _) = h
        .call_tool(&token, "thread_list", json!({ "limit": 0 }))
        .await;
    assert!(is_error);

    // Out-of-project threads look like missing ones for every thread tool.
    for (tool, args) in [
        ("thread_read", json!({ "threadId": stranger.id })),
        (
            "thread_send",
            json!({ "threadId": stranger.id, "message": "hi" }),
        ),
        ("thread_interrupt", json!({ "threadId": stranger.id })),
        ("thread_read", json!({ "threadId": "no-such-thread" })),
    ] {
        let (is_error, text) = h.call_tool(&token, tool, args).await;
        assert!(is_error, "{tool} must refuse");
        assert!(
            text.as_str()
                .is_some_and(|text| text.contains("does not exist"))
        );
    }

    // A thread cannot message or interrupt itself.
    let (is_error, _) = h
        .call_tool(
            &token,
            "thread_send",
            json!({ "threadId": me.id, "message": "hi" }),
        )
        .await;
    assert!(is_error);
    let (is_error, _) = h
        .call_tool(&token, "thread_interrupt", json!({ "threadId": me.id }))
        .await;
    assert!(is_error);
    h.handle.shutdown().await;
}

#[tokio::test]
async fn thread_read_pages_recent_messages() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let me = h.add_thread(&project, None).await;
    let other = h.add_thread(&project, None).await;
    let turn = ok_or_panic(h.state().store.create_turn(&other.id).await, "turn");
    for index in 0..4 {
        ok_or_panic(
            h.state()
                .store
                .append_durable_event(
                    &other.id,
                    Some(&turn.id),
                    DurableEvent::MessageCompleted {
                        thread_id: other.id.clone(),
                        turn_id: turn.id.clone(),
                        message_id: format!("m{index}"),
                        content_index: 0,
                        text: format!("message {index}"),
                    },
                )
                .await,
            "append",
        );
    }
    let token = h.token_for(&me.id).await;
    let (is_error, page) = h
        .call_tool(
            &token,
            "thread_read",
            json!({ "threadId": other.id, "limit": 2 }),
        )
        .await;
    assert!(!is_error);
    let texts: Vec<&str> =
        page.get("messages")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |messages| {
                messages
                    .iter()
                    .filter_map(|message| message.get("text").and_then(Value::as_str))
                    .collect()
            });
    assert_eq!(texts, ["message 2", "message 3"]);
    let before = some_or_panic(page.get("nextBeforeSeq").and_then(Value::as_i64), "cursor");
    let (_, older) = h
        .call_tool(
            &token,
            "thread_read",
            json!({ "threadId": other.id, "beforeSeq": before }),
        )
        .await;
    let texts: Vec<&str> =
        older
            .get("messages")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |messages| {
                messages
                    .iter()
                    .filter_map(|message| message.get("text").and_then(Value::as_str))
                    .collect()
            });
    assert_eq!(texts, ["message 0", "message 1"]);
    h.handle.shutdown().await;
}

#[tokio::test]
async fn thread_launch_send_and_interrupt_drive_other_threads() {
    let h = Harness::start().await;
    let project = h.add_project("p").await;
    // The launcher is in a worktree-less project, with a restricted runtime mode.
    let me = h
        .add_thread(&project, Some(RuntimeMode::ApprovalRequired))
        .await;
    let token = h.token_for(&me.id).await;

    // Input checks come before anything is created.
    let (is_error, text) = h
        .call_tool(
            &token,
            "thread_launch",
            json!({ "prompt": "hi", "agentId": "no-such-agent" }),
        )
        .await;
    assert!(is_error);
    assert!(
        text.as_str()
            .is_some_and(|text| text.contains("not an enabled agent"))
    );
    let (is_error, _) = h
        .call_tool(&token, "thread_launch", json!({ "prompt": "" }))
        .await;
    assert!(is_error);

    let (is_error, launched) = h
        .call_tool(
            &token,
            "thread_launch",
            json!({ "prompt": "say hello", "title": "Child", "agentId": "opencode" }),
        )
        .await;
    assert!(!is_error, "{launched}");
    let child_id = some_or_panic(
        launched.get("threadId").and_then(Value::as_str),
        "child thread id",
    )
    .to_string();
    let child = ok_or_panic(h.state().store.get_thread(&child_id).await, "child thread");
    assert_eq!(child.project_id, project);
    assert_eq!(child.title, "Child");
    assert_eq!(
        child.runtime_mode,
        RuntimeMode::ApprovalRequired,
        "no escalation"
    );

    // While the child runs a local turn, a second local launch is refused with advice.
    wait_until("child to be running", || async {
        match h.state().store.get_thread(&child_id).await {
            Ok(thread) => thread.status == ThreadStatus::Running,
            Err(_) => true,
        }
    })
    .await;

    // Sending to a busy thread queues; to an idle one starts a turn.
    let (is_error, sent) = h
        .call_tool(
            &token,
            "thread_send",
            json!({ "threadId": child_id, "message": "and again" }),
        )
        .await;
    assert!(!is_error, "{sent}");
    assert!(matches!(
        sent.get("delivery").and_then(Value::as_str),
        Some("queued" | "started")
    ));

    let (is_error, interrupted) = h
        .call_tool(&token, "thread_interrupt", json!({ "threadId": child_id }))
        .await;
    assert!(!is_error, "{interrupted}");
    h.handle.shutdown().await;
}

/// Runs one turn on `thread_id` and returns the agent's reply text once the turn ends.
async fn run_turn(h: &Harness, thread_id: &str, text: &str) -> String {
    let mut sub = ok_or_panic(
        h.state().store.subscribe_thread(thread_id, 0).await,
        "subscribe",
    );
    ok_or_panic(
        h.state()
            .agent_manager
            .send_turn(
                thread_id,
                text.to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send_turn",
    );
    let mut reply = String::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(30), sub.live_rx.recv()).await {
            Ok(Ok(kingscode_core::ThreadBroadcastItem::Durable(rec))) => match rec.event {
                DurableEvent::MessageCompleted { text, .. } => reply = text,
                DurableEvent::TurnCompleted { .. } => return reply,
                DurableEvent::TurnFailed { message, .. } => panic!("turn failed: {message}"),
                _ => {}
            },
            Ok(Ok(_)) => {}
            Ok(Err(err)) => panic!("broadcast error: {err}"),
            Err(_) => panic!("timed out waiting for the turn"),
        }
    }
}

#[tokio::test]
async fn a_claude_session_calls_kingscode_tools_over_its_mcp_config_end_to_end() {
    let h = Harness::start().await;
    h.use_fake_claude();
    let project = h.add_project("p").await;
    let thread = ok_or_panic(
        h.state()
            .store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.clone(),
                    title: None,
                    provider: None,
                    provider_agent_id: Some("claude-code".to_string()),
                    model: None,
                    workspace_mode: None,
                    runtime_mode: None,
                    interaction_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                },
                "claude-code",
            )
            .await,
        "create_thread",
    );

    // The real session token (issued when the CLI started) works against the real endpoint.
    let reply = run_turn(
        &h,
        &thread.id,
        r#"kingscode_tool:send_to_user:{"message":"hello from the agent"}"#,
    )
    .await;
    assert!(reply.starts_with("200 "), "{reply}");
    assert!(
        reply.contains("hello from the agent") && reply.contains("sentMessage"),
        "{reply}"
    );
    assert_eq!(
        h.state().mcp.sessions.len(),
        1,
        "one live session while the CLI runs"
    );

    // request_secret blocks the agent until the user answers; the value reaches only the file.
    let secret = "ghp_e2e_SECRET_value";
    let state = Arc::clone(h.state());
    let thread_id = thread.id.clone();
    let answerer = tokio::spawn(async move {
        for _ in 0..200 {
            let pending = match state.store.list_pending_user_inputs(Some(&thread_id)).await {
                Ok(pending) => pending,
                Err(_) => Vec::new(),
            };
            if let Some(request) = pending.first() {
                return kingscode_daemon::mcp::respond_secret_rpc(
                    &state,
                    json!({ "threadId": thread_id, "requestId": request.id,
                            "action": "save", "values": { "": secret } }),
                )
                .await
                .is_ok();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    });
    let reply = run_turn(
        &h,
        &thread.id,
        r#"kingscode_tool:request_secret:{"label":"GitHub token","reason":"push"}"#,
    )
    .await;
    assert!(
        ok_or_panic(answerer.await, "answerer"),
        "the card was answered"
    );
    assert!(
        reply.starts_with("200 ") && reply.contains("\\\"status\\\":\\\"saved\\\""),
        "{reply}"
    );
    assert!(!reply.contains(secret), "{reply}");
    let subscription = ok_or_panic(
        h.state().store.subscribe_thread(&thread.id, 0).await,
        "subscribe",
    );
    let events = ok_or_panic(
        serde_json::to_string(&subscription.initial.events),
        "events",
    );
    assert!(!events.contains(secret));

    // Ending the session revokes the token: the same endpoint then refuses it.
    h.state().agent_manager.shutdown_all().await;
    assert!(h.state().mcp.sessions.is_empty());
    h.handle.shutdown().await;
}

#[tokio::test]
async fn delegation_tools_expose_capabilities_and_enforce_permission_cap() {
    let h = Harness::start().await;
    let project = h.add_project("repo").await;
    let parent = h
        .add_thread(&project, Some(RuntimeMode::ApprovalRequired))
        .await;
    let token = h.token_for(&parent.id).await;

    let (caps_err, caps) = h
        .call_tool(&token, "orchestrator_capabilities", json!({}))
        .await;
    assert!(!caps_err, "capabilities failed: {caps}");
    assert_eq!(
        caps.pointer("/features/appOwnedSubagents")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        caps.get("threadId").and_then(Value::as_str),
        Some(parent.id.as_str())
    );

    // Each agent lists the model ids and option values it offers.
    let providers = some_or_panic(caps.get("providers").and_then(Value::as_array), "providers");
    let opencode = some_or_panic(
        providers
            .iter()
            .find(|provider| provider.get("agentId") == Some(&json!("opencode"))),
        "opencode provider",
    );
    let model_ids: Vec<&str> = some_or_panic(
        opencode.get("models").and_then(Value::as_array),
        "opencode models",
    )
    .iter()
    .filter_map(|model| model.get("id").and_then(Value::as_str))
    .collect();
    assert_eq!(model_ids, vec!["default", "opus"], "{opencode}");
    assert_eq!(opencode.get("currentModel"), Some(&json!("default")));
    let effort = some_or_panic(
        opencode
            .get("options")
            .and_then(Value::as_array)
            .and_then(|options| {
                options
                    .iter()
                    .find(|option| option.get("id") == Some(&json!("effort")))
            }),
        "effort option",
    );
    assert_eq!(
        effort.get("values"),
        Some(&json!(["medium", "high", "rejected", "stall"]))
    );

    // A model or option value the agent does not offer is refused, naming the real ids.
    let (model_err, model_msg) = h
        .call_tool(
            &token,
            "delegate_task",
            json!({
                "task": "Check files",
                "target": { "agentId": "opencode", "model": "gpt-6.2-sol/high" },
            }),
        )
        .await;
    assert!(model_err, "expected an unknown-model error: {model_msg}");
    assert!(
        model_msg
            .as_str()
            .is_some_and(|msg| msg.contains("`opus` (Opus)")),
        "{model_msg}"
    );
    let (option_err, option_msg) = h
        .call_tool(
            &token,
            "thread_launch",
            json!({
                "prompt": "hi",
                "agentId": "opencode",
                "model": "opus",
                "options": { "effort": "extreme" },
            }),
        )
        .await;
    assert!(option_err, "expected an unknown-value error: {option_msg}");
    assert!(
        option_msg
            .as_str()
            .is_some_and(|msg| msg.contains("`medium` (Medium)")),
        "{option_msg}"
    );

    // A model named by its display name resolves to its id, and the options are applied.
    let (launch_err, launched) = h
        .call_tool(
            &token,
            "thread_launch",
            json!({
                "prompt": "hi",
                "agentId": "opencode",
                "model": "Opus",
                "options": { "effort": "High" },
            }),
        )
        .await;
    assert!(!launch_err, "{launched}");
    assert_eq!(launched.get("model"), Some(&json!("opus")));
    assert_eq!(launched.get("options"), Some(&json!({ "effort": "high" })));
    let launched_id = some_or_panic(
        launched.get("threadId").and_then(Value::as_str),
        "launched thread id",
    );
    let launched_thread = ok_or_panic(
        h.state().store.get_thread(launched_id).await,
        "launched thread",
    );
    assert_eq!(launched_thread.model.as_deref(), Some("opus"));

    // A child cannot escalate above the parent's runtimeMode.
    let (cap_err, cap_msg) = h
        .call_tool(
            &token,
            "delegate_task",
            json!({
                "task": "Check files",
                "runtimeMode": "full-access",
            }),
        )
        .await;
    assert!(cap_err, "expected permission cap error: {cap_msg}");

    // Unknown taskId fails cleanly on task_status and task_cancel.
    let (status_err, _) = h
        .call_tool(&token, "task_status", json!({ "taskId": "task-missing" }))
        .await;
    assert!(status_err);
    let (cancel_err, _) = h
        .call_tool(&token, "task_cancel", json!({ "taskId": "task-missing" }))
        .await;
    assert!(cancel_err);

    h.handle.shutdown().await;
}

/// A native provider (SubQ) reaches the same tools over real HTTP through `KingsCodeTools`:
/// it lists them under Claude Code's names, delegates a subagent, and its token dies with it.
#[tokio::test]
async fn a_native_provider_session_delegates_through_kingscode_tools() {
    use kingscode_agents::native_mcp::KingsCodeTools;
    use tokio_util::sync::CancellationToken;

    let h = Harness::start().await;
    let project = h.add_project("repo").await;
    let parent = h
        .add_thread(&project, Some(RuntimeMode::ApprovalRequired))
        .await;
    let provider = h.state().mcp.provider();
    let tools = some_or_panic(
        KingsCodeTools::connect(&provider, &parent.id, "opencode").await,
        "connect",
    );
    let names: Vec<String> = tools
        .openai_functions(false)
        .iter()
        .filter_map(|f| f.pointer("/function/name").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    for expected in [
        "mcp__kingscode__delegate_task",
        "mcp__kingscode__task_status",
        "mcp__kingscode__task_cancel",
        "mcp__kingscode__send_to_user",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "{expected} missing from {names:?}"
        );
    }
    // Plan mode only offers tools that read.
    let plan_names: Vec<Value> = tools
        .openai_functions(true)
        .iter()
        .filter_map(|f| f.pointer("/function/name").cloned())
        .collect();
    assert!(plan_names.contains(&json!("mcp__kingscode__task_status")));
    assert!(!plan_names.contains(&json!("mcp__kingscode__delegate_task")));
    assert!(tools.owns("mcp__kingscode__delegate_task"));
    assert!(!tools.owns("delegate_task"));
    assert!(!tools.owns("mcp__kingscode__no_such_tool"));

    let cancel = CancellationToken::new();
    let caps = tools
        .call(
            "mcp__kingscode__orchestrator_capabilities",
            json!({}),
            &cancel,
        )
        .await;
    assert!(!caps.is_error, "capabilities failed: {}", caps.text);
    let caps: Value = ok_or_panic(serde_json::from_str(&caps.text), "capabilities JSON");
    assert_eq!(
        caps.get("threadId").and_then(Value::as_str),
        Some(parent.id.as_str())
    );

    let delegated = tools
        .call(
            "mcp__kingscode__delegate_task",
            json!({ "task": "Say hello", "title": "Hello child" }),
            &cancel,
        )
        .await;
    assert!(
        !delegated.is_error,
        "delegate_task failed: {}",
        delegated.text
    );
    let delegated: Value = ok_or_panic(serde_json::from_str(&delegated.text), "delegate JSON");
    let task_id = some_or_panic(
        delegated.get("taskId").and_then(Value::as_str),
        "taskId in delegate_task result",
    )
    .to_string();
    let status = tools
        .call(
            "mcp__kingscode__task_status",
            json!({ "taskId": task_id }),
            &cancel,
        )
        .await;
    assert!(!status.is_error, "task_status failed: {}", status.text);

    // Errors from the server come back as tool errors, not panics or protocol failures.
    let escalate = tools
        .call(
            "mcp__kingscode__delegate_task",
            json!({ "task": "x", "runtimeMode": "full-access" }),
            &cancel,
        )
        .await;
    assert!(
        escalate.is_error,
        "expected the permission cap: {}",
        escalate.text
    );

    // Dropping the session revokes its token.
    let grant_count_before = h.state().mcp.sessions.len();
    drop(tools);
    assert_eq!(h.state().mcp.sessions.len() + 1, grant_count_before);

    h.handle.shutdown().await;
}

/// Blocking `delegate_task(mode = "wait")` returns the child's result directly to the parent's
/// active turn, so `subagent_completion` must not also enqueue a duplicate wake message onto the
/// parent thread.
#[tokio::test]
async fn delegate_task_wait_mode_does_not_queue_duplicate_completion_on_parent() {
    let h = Harness::start().await;
    let project = h.add_project("repo").await;
    let parent = h
        .add_thread(&project, Some(RuntimeMode::ApprovalRequired))
        .await;
    let token = h.token_for(&parent.id).await;

    // Simulate an active parent turn executing the blocking `delegate_task` tool call.
    ok_or_panic(
        h.state()
            .store
            .update_thread_status(&parent.id, ThreadStatus::Running, None)
            .await,
        "mark parent running",
    );

    let (is_err, result) = h
        .call_tool(
            &token,
            "delegate_task",
            json!({
                "task": "Return inline without duplicate wake",
                "title": "Inline wait child",
                "mode": "wait",
                "timeoutMs": 10_000,
            }),
        )
        .await;
    assert!(!is_err, "delegate_task(mode = wait) failed: {result}");
    assert_eq!(
        result.get("status").and_then(Value::as_str),
        Some("completed"),
        "expected child to complete during wait: {result}"
    );

    // Give the global completion watcher time to observe the child's settled status events.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let queued = ok_or_panic(
        h.state().store.list_queued_messages(&parent.id).await,
        "list parent queued messages",
    );
    assert!(
        queued.is_empty(),
        "blocking delegate_task(mode = wait) must not enqueue a duplicate completion wake: {queued:#?}"
    );

    h.handle.shutdown().await;
}

/// Reads the bridge's next output line as JSON.
async fn next_reply<R: tokio::io::AsyncBufRead + Unpin>(lines: &mut tokio::io::Lines<R>) -> Value {
    let line = match tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await {
        Ok(Ok(Some(line))) => line,
        Ok(Ok(None)) => panic!("the bridge closed its output"),
        Ok(Err(err)) => panic!("read bridge output: {err}"),
        Err(_) => panic!("timed out waiting for the bridge"),
    };
    ok_or_panic(serde_json::from_str(&line), "bridge reply json")
}

#[tokio::test]
async fn stdio_bridge_relays_messages_to_the_server_over_loopback() {
    use kingscode_daemon::mcp_stdio_bridge::{StdioBridgeConfig, serve};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let h = Harness::start().await;
    let project = h.add_project("p").await;
    let thread = h.add_thread(&project, None).await;
    let token = h.token_for(&thread.id).await;
    let config = StdioBridgeConfig {
        url: format!("http://{}/mcp", h.state().expected_host),
        token: token.clone(),
    };

    let (mut agent_out, bridge_in) = tokio::io::duplex(64 * 1024);
    let (bridge_out, agent_in) = tokio::io::duplex(64 * 1024);
    let bridge = tokio::spawn(serve(config, BufReader::new(bridge_in), bridge_out));
    let mut replies = BufReader::new(agent_in).lines();
    let mut send = async |message: Value| {
        let line = format!("{message}\n");
        ok_or_panic(
            agent_out.write_all(line.as_bytes()).await,
            "write to bridge",
        );
    };

    send(json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } },
    }))
    .await;
    let init = next_reply(&mut replies).await;
    assert_eq!(init.pointer("/id"), Some(&json!(1)));
    assert_eq!(
        init.pointer("/result/serverInfo/name")
            .and_then(Value::as_str),
        Some("kingscode")
    );

    // A notification gets no line back, so the next reply is the tool list.
    send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
    send(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).await;
    let list = next_reply(&mut replies).await;
    assert_eq!(list.pointer("/id"), Some(&json!(2)));
    assert!(
        tool_names(&list).contains(&"send_to_user".to_string()),
        "{list}"
    );

    // The server's own JSON-RPC errors pass through untouched (Antigravity probes with
    // `server/discover` before `initialize`).
    send(json!({ "jsonrpc": "2.0", "id": 3, "method": "server/discover" })).await;
    let unknown = next_reply(&mut replies).await;
    assert_eq!(unknown.pointer("/id"), Some(&json!(3)));
    assert_eq!(unknown.pointer("/error/code"), Some(&json!(-32601)));

    // Once the session ends, requests still get an answer rather than hanging.
    h.state().mcp.provider().revoke(&token);
    send(json!({ "jsonrpc": "2.0", "id": "p", "method": "ping" })).await;
    let ended = next_reply(&mut replies).await;
    assert_eq!(ended.pointer("/id"), Some(&json!("p")));
    assert_eq!(
        ended.pointer("/error/message").and_then(Value::as_str),
        Some("this KingsCode session has ended")
    );

    // Closing stdin ends the bridge.
    drop(send);
    drop(agent_out);
    let ended = ok_or_panic(
        ok_or_panic(
            tokio::time::timeout(Duration::from_secs(5), bridge).await,
            "bridge exit",
        ),
        "bridge task",
    );
    assert_eq!(ended, Ok(()));
}

#[tokio::test]
async fn claude_delegation_can_explicitly_retry_in_scratch_when_parent_folder_is_unavailable() {
    let h = Harness::start().await;
    h.use_fake_claude();
    let project = h.add_project("repo").await;
    let parent = h
        .add_thread(&project, Some(RuntimeMode::ApprovalRequired))
        .await;
    let token = h.token_for(&parent.id).await;
    let missing = h.proj_dir.path().join("missing-worktree");
    ok_or_panic(
        h.state()
            .store
            .update_thread_workspace(
                &parent.id,
                None,
                Some(Some(missing.to_string_lossy().into_owned())),
            )
            .await,
        "set parent folder",
    );
    let args =
        json!({"task":"Review the supplied text", "target":{"agentId":"claude"}, "mode":"wait"});
    let (err, msg) = h.call_tool(&token, "delegate_task", args.clone()).await;
    assert!(
        err && msg
            .as_str()
            .is_some_and(|s| s.contains("missing-worktree") && s.contains("scratch")),
        "{msg}"
    );
    assert!(
        ok_or_panic(
            h.state().store.list_subagent_children(&parent.id).await,
            "children"
        )
        .is_empty()
    );

    let denied = json!({"task": "Review", "target": {"agentId": "claude"}, "isolation": "scratch", "runtimeMode": "full-access"});
    assert!(h.call_tool(&token, "delegate_task", denied).await.0);
    let args = json!({
        "task": "Review the supplied text",
        "target": {"agentId": "claude"},
        "mode": "wait",
        "isolation": "scratch",
    });
    let (err, result) = h.call_tool(&token, "delegate_task", args).await;
    assert!(!err, "{result}");
    assert_eq!(result.get("status"), Some(&json!("completed")), "{result}");
    assert!(
        result
            .get("summary")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("fresh scratch folder")
                && text.contains("Review the supplied text")),
        "{result}"
    );
    let folder = some_or_panic(
        result.get("scratchPath").and_then(Value::as_str),
        "scratch path",
    );
    let root = ok_or_panic(
        h._data_dir.path().join("scratch").canonicalize(),
        "scratch root",
    );
    assert_eq!(std::path::Path::new(folder).parent(), Some(root.as_path()));
    let child = ok_or_panic(
        h.state()
            .store
            .get_thread(some_or_panic(
                result.get("childThreadId").and_then(Value::as_str),
                "child id",
            ))
            .await,
        "child",
    );
    assert_eq!(child.project_id, project);
    assert_eq!(child.runtime_mode, RuntimeMode::ApprovalRequired);
    assert_eq!(child.worktree_path.as_deref(), Some(folder));
    assert!(!missing.exists());
    h.handle.shutdown().await;
}

#[tokio::test]
async fn claude_delegation_reports_cli_only_cwd_denial_without_forwarding_stderr() {
    let h = Harness::start().await;
    h.use_fake_claude();
    let project = h.add_project("repo").await;
    let parent = h.add_thread(&project, None).await;
    let token = h.token_for(&parent.id).await;
    ok_or_panic(
        std::fs::write(h.proj_dir.path().join("repo/.fake-deny-cwd"), ""),
        "simulate Claude-only denial",
    );
    let mut parent_events = ok_or_panic(
        h.state().store.subscribe_thread(&parent.id, 0).await,
        "parent subscription",
    );
    let (err, result) = h
        .call_tool(
            &token,
            "delegate_task",
            json!({"task":"Review", "target":{"agentId":"claude-code"}, "mode":"wait"}),
        )
        .await;
    assert!(!err, "{result}");
    assert_eq!(result.get("status"), Some(&json!("failed")), "{result}");
    let summary = some_or_panic(
        result.get("summary").and_then(Value::as_str),
        "failure explanation",
    );
    assert!(
        summary.contains("working directory") && summary.contains("scratch"),
        "{summary}"
    );
    assert!(!summary.contains("private stderr detail"));
    let (err, status) = h
        .call_tool(
            &token,
            "task_status",
            json!({"taskId":result.get("taskId")}),
        )
        .await;
    assert!(!err, "{status}");
    assert_eq!(
        status.get("latestTerminalSummary").and_then(Value::as_str),
        Some(summary)
    );
    let wake = ok_or_panic(
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let ThreadBroadcastItem::Durable(record) =
                    ok_or_panic(parent_events.live_rx.recv().await, "parent event")
                    && let DurableEvent::UserMessage { text, .. } = record.event
                {
                    break text;
                }
            }
        })
        .await,
        "parent wake",
    );
    assert!(wake.contains(summary), "{wake}");
    assert!(!wake.contains("private stderr detail"));
    h.handle.shutdown().await;
}
