//! Integration tests for the native SubQ Session Actor against a local mock of SubQ's
//! streaming Chat Completions API.

use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use kingscode_agents::{AgentManager, McpGrant, McpGrantFuture, McpSessionProvider};
use kingscode_core::{CoreDb, CoreStore, ThreadBroadcastItem};
use kingscode_env::EnvResolver;
use kingscode_protocol::{
    AcpAgentConfig, AcpAgentEnvVar, AgentConfigValue, AppSettings, ApprovalDecision, DurableEvent,
    ProjectAddParams, ProviderKind, Thread, ThreadCreateParams,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

/// A one-shot HTTP server that answers each Chat Completions request with the next canned SSE
/// body and records every request body.
struct MockSubq {
    base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

/// Suffix that makes the mock stall after sending the rest of a response.
const HANG: &str = "<hang>";

fn sse(chunks: &[Value]) -> String {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str(&format!("data: {chunk}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    body
}

async fn mock_subq(responses: Vec<String>) -> MockSubq {
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind mock");
    let addr = ok_or_panic(listener.local_addr(), "mock addr");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&requests);
    tokio::spawn(async move {
        for response in responses {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut raw = Vec::new();
            let mut buf = [0_u8; 8192];
            // Headers, then a Content-Length body.
            let (header_end, content_length) = loop {
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                raw.extend_from_slice(buf.get(..n).map_or(&[][..], |b| b));
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(raw.get(..pos).map_or(&[][..], |b| b))
                        .to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|value| value.trim().parse::<usize>().ok());
                    let length = match length {
                        Some(length) => length,
                        None => 0,
                    };
                    break (pos + 4, length);
                }
            };
            while raw.len() < header_end + content_length {
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(buf.get(..n).map_or(&[][..], |b| b));
            }
            let body = raw.get(header_end..).map_or(&[][..], |b| b);
            if let Ok(value) = serde_json::from_slice::<Value>(body) {
                recorded.lock().push(value);
            }
            // A body ending in HANG sends what comes before it, then stalls like a model
            // that is still thinking.
            let (body, hang) = match response.strip_suffix(HANG) {
                Some(prefix) => (prefix.to_string(), true),
                None => (response, false),
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
            );
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.flush().await;
            if hang {
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            let _ = socket.shutdown().await;
        }
    });
    MockSubq {
        base_url: format!("http://{addr}/v1"),
        requests,
    }
}

async fn wait_for_event<F>(
    rx: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
    seen: &mut Vec<DurableEvent>,
    predicate: F,
) -> DurableEvent
where
    F: Fn(&DurableEvent) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            panic!("timed out waiting for an event; saw {seen:#?}");
        }
        match tokio::time::timeout(deadline - now, rx.recv()).await {
            Ok(Ok(ThreadBroadcastItem::Durable(rec))) => {
                seen.push(rec.event.clone());
                if predicate(&rec.event) {
                    return rec.event;
                }
            }
            Ok(Ok(ThreadBroadcastItem::Delta(_))) => {}
            Ok(Err(err)) => panic!("broadcast error: {err}"),
            Err(_) => panic!("timed out waiting for an event; saw {seen:#?}"),
        }
    }
}

struct Harness {
    data_dir: tempfile::TempDir,
    proj_dir: tempfile::TempDir,
    store: CoreStore,
    manager: Arc<AgentManager>,
    thread: Thread,
}

async fn harness(env: Vec<AcpAgentEnvVar>) -> Harness {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);
    let mut settings = AppSettings::default();
    settings.acp_agents.push(AcpAgentConfig {
        id: "subq".to_string(),
        display_name: "SubQ".to_string(),
        command: "subq".to_string(),
        args: Vec::new(),
        default_model: Some("subq-savant-latest".to_string()),
        enabled: true,
        provider: ProviderKind::Subq,
        env,
    });
    ok_or_panic(store.set_settings(&settings).await, "set_settings");
    let env_resolver = EnvResolver::new(data_dir.path().to_path_buf(), settings.acp_agents);
    let manager = AgentManager::new(store.clone(), env_resolver, None);
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("SubqRepo".to_string()),
                setup_script: None,
            })
            .await,
        "add_project",
    );
    let thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("SubQ Test".to_string()),
                    provider: None,
                    provider_agent_id: None,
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
                "subq",
            )
            .await,
        "create_thread",
    );
    assert_eq!(thread.provider, ProviderKind::Subq);
    Harness {
        data_dir,
        proj_dir,
        store,
        manager,
        thread,
    }
}

fn subq_env(base_url: &str) -> Vec<AcpAgentEnvVar> {
    vec![
        AcpAgentEnvVar {
            name: "SUBQ_API_KEY".to_string(),
            value: "sk-test".to_string(),
        },
        AcpAgentEnvVar {
            name: "SUBQ_BASE_URL".to_string(),
            value: base_url.to_string(),
        },
    ]
}

#[tokio::test]
async fn subq_turn_streams_reasoning_runs_a_tool_and_finishes() {
    let mock = mock_subq(vec![
        sse(&[
            json!({"choices":[{"delta":{"reasoning":"Checking the notes."}}]}),
            json!({"choices":[{"delta":{"content":"Let me read it."}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read_file","arguments":"{\"file_path\":"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"notes.txt\"}"}}]}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":{"prompt_tokens":1200,"completion_tokens":80}}),
        ]),
        sse(&[
            json!({"choices":[{"delta":{"content":"The note says: remember the milk."}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
        ]),
    ])
    .await;
    // The mock has no auth; the key only has to be present.
    let h = harness(subq_env(&mock.base_url)).await;
    ok_or_panic(
        std::fs::write(h.proj_dir.path().join("notes.txt"), "remember the milk\n"),
        "write notes",
    );
    let mut sub = ok_or_panic(h.store.subscribe_thread(&h.thread.id, 0).await, "subscribe");
    let mut seen = Vec::new();

    ok_or_panic(
        h.manager
            .send_turn(
                &h.thread.id,
                "What do my notes say?".to_string(),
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
    let completed = wait_for_event(&mut sub.live_rx, &mut seen, |ev| {
        matches!(
            ev,
            DurableEvent::TurnCompleted { .. } | DurableEvent::TurnFailed { .. }
        )
    })
    .await;
    match completed {
        DurableEvent::TurnCompleted { stop_reason, .. } => assert_eq!(stop_reason, "end_turn"),
        other => panic!("turn did not complete: {other:?}\n{seen:#?}"),
    }

    assert!(seen.iter().any(|ev| matches!(ev,
        DurableEvent::ThinkingCompleted { text, .. } if text == "Checking the notes.")));
    assert!(seen.iter().any(|ev| matches!(ev,
        DurableEvent::ToolCallStarted { tool_kind, title, call_id, .. }
            if tool_kind == "read" && title == "Read notes.txt" && call_id == "call_1")));
    assert!(seen.iter().any(|ev| matches!(ev,
        DurableEvent::ToolCallFinished { status, output: Some(output), .. }
            if status == "completed" && output.contains("remember the milk"))));
    assert!(seen.iter().any(|ev| matches!(ev,
        DurableEvent::MessageCompleted { text, .. } if text == "The note says: remember the milk.")));
    assert!(seen.iter().any(|ev| matches!(
        ev,
        DurableEvent::ContextUsage {
            used: 1280,
            size: 4_000_000,
            ..
        }
    )));
    // Reading inside the project never asks.
    assert!(
        !seen
            .iter()
            .any(|ev| matches!(ev, DurableEvent::PermissionRequested { .. }))
    );

    let requests = mock.requests.lock().clone();
    assert_eq!(requests.len(), 2);
    let Some(first) = requests.first() else {
        panic!("no first request");
    };
    assert_eq!(first.get("model"), Some(&json!("subq-savant-latest")));
    assert_eq!(first.get("reasoning_effort"), Some(&json!("high")));
    assert_eq!(first.get("tool_choice"), Some(&json!("auto")));
    // Savant rejects these, so they must never be sent.
    assert!(first.get("temperature").is_none());
    assert!(first.get("max_completion_tokens").is_none());
    assert_eq!(first.pointer("/messages/0/role"), Some(&json!("system")));
    assert_eq!(
        first.pointer("/messages/1/content"),
        Some(&json!("What do my notes say?"))
    );
    let Some(second) = requests.get(1) else {
        panic!("no second request");
    };
    let Some(messages) = second.get("messages").and_then(Value::as_array) else {
        panic!("second request has no messages");
    };
    let Some(assistant) = messages.get(2) else {
        panic!("missing assistant message");
    };
    assert_eq!(
        assistant.pointer("/tool_calls/0/function/arguments"),
        Some(&json!("{\"file_path\":\"notes.txt\"}"))
    );
    let Some(tool) = messages.get(3) else {
        panic!("missing tool result");
    };
    assert_eq!(tool.get("tool_call_id"), Some(&json!("call_1")));
    assert!(
        tool.get("content")
            .and_then(Value::as_str)
            .is_some_and(|content| content.contains("remember the milk"))
    );

    // The session is saved so the thread can continue after a restart.
    let thread = ok_or_panic(h.store.get_thread(&h.thread.id).await, "get_thread");
    let Some(session_id) = thread.provider_session_id else {
        panic!("no session id stored");
    };
    assert!(session_id.starts_with("subq-"));
    let saved = h
        .data_dir
        .path()
        .join("subq-sessions")
        .join(format!("{session_id}.json"));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !saved.exists() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let history: Vec<Value> = ok_or_panic(
        serde_json::from_slice(&ok_or_panic(std::fs::read(&saved), "read session")),
        "parse session",
    );
    assert_eq!(
        history.len(),
        4,
        "user, assistant+tool call, tool, assistant"
    );

    // The first request's usage is in the ledger the Usage page scans, with no prompt text.
    let ledger = h
        .data_dir
        .path()
        .join("subq-usage")
        .join(format!("{session_id}.jsonl"));
    let lines: Vec<Value> = ok_or_panic(std::fs::read_to_string(&ledger), "read ledger")
        .lines()
        .map(|line| ok_or_panic(serde_json::from_str(line), "parse ledger line"))
        .collect();
    assert_eq!(lines.len(), 1);
    let Some(entry) = lines.first() else {
        panic!("no ledger entry");
    };
    assert_eq!(entry.get("model"), Some(&json!("subq-savant-latest")));
    assert_eq!(entry.get("prompt_tokens"), Some(&json!(1200)));
    assert_eq!(entry.get("completion_tokens"), Some(&json!(80)));
    let encoded = entry.to_string();
    assert!(!encoded.contains("What do my notes say?"));
    assert!(!encoded.contains("remember the milk"));
}

#[tokio::test]
async fn subq_commands_wait_for_approval_and_use_the_chosen_model_and_effort() {
    let mock = mock_subq(vec![
        sse(&[
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_run","function":{"name":"run_command","arguments":"{\"command\":\"echo approved-run\"}"}}]},"finish_reason":"tool_calls"}]}),
        ]),
        sse(&[json!({"choices":[{"delta":{"content":"Ran it."},"finish_reason":"stop"}]})]),
    ])
    .await;
    let h = harness(subq_env(&mock.base_url)).await;
    let mut sub = ok_or_panic(h.store.subscribe_thread(&h.thread.id, 0).await, "subscribe");
    let mut seen = Vec::new();

    ok_or_panic(
        h.manager
            .send_turn(
                &h.thread.id,
                "Run the thing".to_string(),
                Vec::new(),
                Some("subq-savant-1.4".to_string()),
                vec![AgentConfigValue {
                    config_id: "effort".to_string(),
                    value: "max".to_string(),
                }],
                None,
                None,
                None,
            )
            .await,
        "send_turn",
    );
    let requested = wait_for_event(&mut sub.live_rx, &mut seen, |ev| {
        matches!(ev, DurableEvent::PermissionRequested { .. })
    })
    .await;
    let DurableEvent::PermissionRequested {
        approval_id,
        tool_name,
        ..
    } = requested
    else {
        panic!("expected a permission request");
    };
    assert_eq!(tool_name, "execute");
    ok_or_panic(
        h.manager
            .respond_approval(&approval_id, ApprovalDecision::AllowOnce)
            .await,
        "respond_approval",
    );
    let finished = wait_for_event(&mut sub.live_rx, &mut seen, |ev| {
        matches!(ev, DurableEvent::ToolCallFinished { .. })
    })
    .await;
    match finished {
        DurableEvent::ToolCallFinished {
            status,
            output: Some(output),
            ..
        } => {
            assert_eq!(status, "completed", "{output}");
            assert!(output.contains("approved-run"), "{output}");
        }
        other => panic!("unexpected {other:?}"),
    }
    wait_for_event(&mut sub.live_rx, &mut seen, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    let requests = mock.requests.lock().clone();
    let Some(first) = requests.first() else {
        panic!("no request");
    };
    assert_eq!(first.get("model"), Some(&json!("subq-savant-1.4")));
    assert_eq!(first.get("reasoning_effort"), Some(&json!("max")));
}

#[tokio::test]
async fn subq_turns_fail_with_sign_in_required_without_an_api_key() {
    // Blank overrides any key in the developer's own shell environment.
    let h = harness(vec![AcpAgentEnvVar {
        name: "SUBQ_API_KEY".to_string(),
        value: "  ".to_string(),
    }])
    .await;
    let mut sub = ok_or_panic(h.store.subscribe_thread(&h.thread.id, 0).await, "subscribe");
    let mut seen = Vec::new();
    ok_or_panic(
        h.manager
            .send_turn(
                &h.thread.id,
                "hello".to_string(),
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
    let failed = wait_for_event(&mut sub.live_rx, &mut seen, |ev| {
        matches!(ev, DurableEvent::TurnFailed { .. })
    })
    .await;
    match failed {
        DurableEvent::TurnFailed {
            message,
            auth_required,
            ..
        } => {
            assert!(auth_required);
            assert!(message.contains("SUBQ_API_KEY"), "{message}");
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn subq_interrupt_stops_a_streaming_turn_and_keeps_the_partial_text() {
    let stalled = format!(
        "data: {}\n\n{HANG}",
        json!({"choices":[{"delta":{"content":"Working on it"}}]})
    );
    let mock = mock_subq(vec![stalled]).await;
    let h = harness(subq_env(&mock.base_url)).await;
    let mut sub = ok_or_panic(h.store.subscribe_thread(&h.thread.id, 0).await, "subscribe");
    let mut seen = Vec::new();
    ok_or_panic(
        h.manager
            .send_turn(
                &h.thread.id,
                "Take your time".to_string(),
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
    // Wait until the partial text has streamed before interrupting.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match tokio::time::timeout_at(deadline, sub.live_rx.recv()).await {
            Ok(Ok(ThreadBroadcastItem::Delta(_))) => break,
            Ok(Ok(ThreadBroadcastItem::Durable(rec))) => seen.push(rec.event),
            Ok(Err(err)) => panic!("broadcast error: {err}"),
            Err(_) => panic!("no text streamed; saw {seen:#?}"),
        }
    }
    let interrupted = ok_or_panic(h.manager.interrupt_turn(&h.thread.id).await, "interrupt");
    assert!(interrupted);
    let ended = wait_for_event(&mut sub.live_rx, &mut seen, |ev| {
        matches!(
            ev,
            DurableEvent::TurnInterrupted { .. } | DurableEvent::TurnFailed { .. }
        )
    })
    .await;
    assert!(
        matches!(ended, DurableEvent::TurnInterrupted { .. }),
        "{ended:?}"
    );
    assert!(seen.iter().any(|ev| matches!(ev,
        DurableEvent::MessageCompleted { text, .. } if text == "Working on it")));
}

/// Grants tokens for a mock KingsCode MCP server and remembers which were revoked.
struct StubMcpProvider {
    url: String,
    config_dir: std::path::PathBuf,
    granted: Mutex<Vec<(String, String)>>,
    revoked: Mutex<Vec<String>>,
}

impl McpSessionProvider for StubMcpProvider {
    fn grant(&self, thread_id: String, provider_agent_id: String) -> McpGrantFuture {
        let token = format!("native-token-{}", self.granted.lock().len());
        self.granted.lock().push((thread_id, provider_agent_id));
        let url = self.url.clone();
        Box::pin(async move { Some(McpGrant { url, token }) })
    }
    fn revoke(&self, token: &str) {
        self.revoked.lock().push(token.to_string());
    }
    fn config_dir(&self) -> std::path::PathBuf {
        self.config_dir.clone()
    }
}

fn rpc_result(id: u64, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

#[tokio::test]
async fn subq_sessions_get_kingscode_tools_and_call_them_over_mcp() {
    // KingsCode's MCP server: initialize, the initialized notification, tools/list, one call.
    let mcp = mock_subq(vec![
        rpc_result(1, json!({ "protocolVersion": "2025-06-18", "capabilities": { "tools": {} } })),
        String::new(),
        rpc_result(2, json!({ "tools": [
            { "name": "delegate_task", "description": "Delegate a subtask.",
              "inputSchema": { "type": "object", "properties": { "task": { "type": "string" } }, "required": ["task"] } },
            { "name": "task_status", "description": "Check a task.",
              "inputSchema": { "type": "object", "properties": { "taskId": { "type": "string" } } } },
        ]})),
        rpc_result(3, json!({
            "content": [{ "type": "text", "text": "{\"taskId\":\"task-7\",\"status\":\"completed\"}" }],
            "isError": false,
        })),
    ])
    .await;
    let model = mock_subq(vec![
        sse(&[
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_k","type":"function","function":{"name":"mcp__kingscode__task_status","arguments":"{\"taskId\":\"task-7\"}"}}]}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
        ]),
        sse(&[
            json!({"choices":[{"delta":{"content":"The subagent finished."}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
        ]),
    ])
    .await;
    let h = harness(subq_env(&model.base_url)).await;
    let provider = Arc::new(StubMcpProvider {
        url: mcp.base_url.trim_end_matches("/v1").to_string() + "/mcp",
        config_dir: h.data_dir.path().join("mcp"),
        granted: Mutex::new(Vec::new()),
        revoked: Mutex::new(Vec::new()),
    });
    h.manager.set_mcp_provider(provider.clone());
    let mut sub = ok_or_panic(h.store.subscribe_thread(&h.thread.id, 0).await, "subscribe");
    let mut seen = Vec::new();

    ok_or_panic(
        h.manager
            .send_turn(
                &h.thread.id,
                "How is the subagent doing?".to_string(),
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
    let completed = wait_for_event(&mut sub.live_rx, &mut seen, |ev| {
        matches!(
            ev,
            DurableEvent::TurnCompleted { .. } | DurableEvent::TurnFailed { .. }
        )
    })
    .await;
    assert!(
        matches!(completed, DurableEvent::TurnCompleted { .. }),
        "turn did not complete: {completed:?}\n{seen:#?}"
    );

    // The session was granted for its own thread and agent.
    assert_eq!(
        provider.granted.lock().as_slice(),
        [(h.thread.id.clone(), "subq".to_string())]
    );

    // The model was offered the tools under Claude Code's names, and told how to delegate.
    let requests = model.requests.lock().clone();
    let Some(first) = requests.first() else {
        panic!("no model request");
    };
    let Some(tools) = first.get("tools").and_then(Value::as_array) else {
        panic!("no tools offered: {first}");
    };
    let offered: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool.pointer("/function/name").and_then(Value::as_str))
        .collect();
    assert!(offered.contains(&"read_file"), "{offered:?}");
    assert!(
        offered.contains(&"mcp__kingscode__delegate_task"),
        "{offered:?}"
    );
    assert!(
        offered.contains(&"mcp__kingscode__task_status"),
        "{offered:?}"
    );
    let Some(system) = first.pointer("/messages/0/content").and_then(Value::as_str) else {
        panic!("no system prompt: {first}");
    };
    assert!(system.contains("mcp__kingscode__delegate_task"), "{system}");

    // The call ran on the server without asking, shown under the name the UI recognises.
    assert!(seen.iter().any(|ev| matches!(ev,
        DurableEvent::ToolCallStarted { title, tool_kind, .. }
            if title == "mcp__kingscode__task_status" && tool_kind == "read")));
    assert!(seen.iter().any(|ev| matches!(ev,
        DurableEvent::ToolCallFinished { status, output: Some(output), .. }
            if status == "completed" && output.contains("task-7"))));
    assert!(
        !seen
            .iter()
            .any(|ev| matches!(ev, DurableEvent::PermissionRequested { .. }))
    );
    let mcp_requests = mcp.requests.lock().clone();
    let methods: Vec<&str> = mcp_requests
        .iter()
        .filter_map(|req| req.get("method").and_then(Value::as_str))
        .collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/call"
        ]
    );
    assert_eq!(
        mcp_requests
            .last()
            .and_then(|req| req.pointer("/params/name")),
        Some(&json!("task_status"))
    );
    // The model got the server's answer back.
    let Some(second) = requests.get(1) else {
        panic!("no second model request");
    };
    assert!(second.to_string().contains("task-7"));

    // The token ends with the session.
    assert!(provider.revoked.lock().is_empty());
    h.manager.shutdown_all().await;
    assert_eq!(
        provider.revoked.lock().as_slice(),
        ["native-token-0".to_string()]
    );
}

#[tokio::test]
async fn subq_stop_cuts_short_a_hung_kingscode_tools_connection() {
    // The MCP server accepts `initialize` and never answers.
    let mcp = mock_subq(vec![HANG.to_string()]).await;
    let model = mock_subq(Vec::new()).await;
    let h = harness(subq_env(&model.base_url)).await;
    let provider = Arc::new(StubMcpProvider {
        url: mcp.base_url.trim_end_matches("/v1").to_string() + "/mcp",
        config_dir: h.data_dir.path().join("mcp"),
        granted: Mutex::new(Vec::new()),
        revoked: Mutex::new(Vec::new()),
    });
    h.manager.set_mcp_provider(provider.clone());
    let mut sub = ok_or_panic(h.store.subscribe_thread(&h.thread.id, 0).await, "subscribe");
    let mut seen = Vec::new();
    ok_or_panic(
        h.manager
            .send_turn(
                &h.thread.id,
                "Delegate something".to_string(),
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
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while provider.granted.lock().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the session never asked for a grant"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Stop works well inside the 15s setup timeout, and the abandoned token is revoked.
    let stopped_at = tokio::time::Instant::now();
    let interrupted = ok_or_panic(h.manager.interrupt_turn(&h.thread.id).await, "interrupt");
    assert!(interrupted);
    let ended = wait_for_event(&mut sub.live_rx, &mut seen, |ev| {
        matches!(
            ev,
            DurableEvent::TurnInterrupted { .. }
                | DurableEvent::TurnFailed { .. }
                | DurableEvent::TurnCompleted { .. }
        )
    })
    .await;
    assert!(
        matches!(ended, DurableEvent::TurnInterrupted { .. }),
        "{ended:?}"
    );
    assert!(stopped_at.elapsed() < Duration::from_secs(3));
    assert_eq!(
        provider.revoked.lock().as_slice(),
        ["native-token-0".to_string()]
    );
    // The model was never called.
    assert!(model.requests.lock().is_empty());
}
