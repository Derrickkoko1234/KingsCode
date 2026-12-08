//! Integration tests for KingsCode's daemon-hosted server browser:
//! - MCP `preview_*` tools over `POST /mcp` (including multi-part `image/png` snapshots)
//! - Media ticket minting (`POST /api/auth/websocket-ticket/media`)
//! - Live screencast & control handoff over `GET /api/preview-stream/ws`

use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use kingscode_browser::discover_local_browser;
use kingscode_daemon::{DaemonConfig, DaemonHandle, build_router};
use kingscode_protocol::{ProjectAddParams, RuntimeMode, ThreadCreateParams};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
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

struct BrowserHarness {
    _data_dir: tempfile::TempDir,
    proj_dir: tempfile::TempDir,
    handle: Arc<DaemonHandle>,
    app: Router,
}

impl BrowserHarness {
    async fn start() -> Self {
        let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
        let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
        let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind");
        let cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
        let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
        let app = build_router(handle.state().clone());
        Self {
            _data_dir: data_dir,
            proj_dir,
            handle,
            app,
        }
    }

    async fn create_thread(&self) -> String {
        let dir = self.proj_dir.path().join("app");
        ok_or_panic(std::fs::create_dir_all(&dir), "create project dir");
        let project = ok_or_panic(
            self.handle
                .state()
                .store
                .add_project(ProjectAddParams {
                    id: None,
                    root_path: dir.to_string_lossy().into_owned(),
                    name: Some("BrowserApp".to_string()),
                    setup_script: None,
                })
                .await,
            "add project",
        );
        let thread = ok_or_panic(
            self.handle
                .state()
                .store
                .create_thread(
                    ThreadCreateParams {
                        id: None,
                        project_id: project.id,
                        title: Some("Browser Test".to_string()),
                        provider: None,
                        provider_agent_id: None,
                        model: None,
                        workspace_mode: None,
                        runtime_mode: Some(RuntimeMode::FullAccess),
                        interaction_mode: None,
                        branch: None,
                        base_ref: None,
                        worktree_path: None,
                        start_from_origin: None,
                        initial_message: None,
                        worktree_submodules: None,
                    },
                    "claude",
                )
                .await,
            "create thread",
        );
        thread.id
    }

    async fn grant_mcp_token(&self, thread_id: &str) -> String {
        let grant = some_or_panic(
            self.handle
                .state()
                .mcp
                .provider()
                .grant(thread_id.to_string(), "claude".to_string())
                .await,
            "mcp grant",
        );
        grant.token
    }

    async fn mcp_rpc(&self, token: &str, method: &str, params: Value) -> Value {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let req = ok_or_panic(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, &self.handle.state().expected_host)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string())),
            "build mcp req",
        );
        let resp = ok_or_panic(self.app.clone().oneshot(req).await, "mcp oneshot");
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = ok_or_panic(to_bytes(resp.into_body(), 16 * 1024 * 1024).await, "body");
        ok_or_panic(serde_json::from_slice(&bytes), "parse mcp json")
    }

    async fn mint_media_ticket(&self) -> String {
        let req = ok_or_panic(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/websocket-ticket/media")
                .header(header::HOST, &self.handle.state().expected_host)
                .header(header::ORIGIN, "tauri://localhost")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", self.handle.state().token.as_str()),
                )
                .body(Body::empty()),
            "build ticket req",
        );
        let resp = ok_or_panic(self.app.clone().oneshot(req).await, "ticket oneshot");
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = ok_or_panic(to_bytes(resp.into_body(), 64 * 1024).await, "ticket body");
        let json: Value = ok_or_panic(serde_json::from_slice(&bytes), "parse ticket json");
        some_or_panic(
            json.get("ticket").and_then(Value::as_str).map(String::from),
            "ticket string",
        )
    }
}

async fn spawn_test_page_server() -> (u16, tokio::task::JoinHandle<()>) {
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind test page");
    let port = ok_or_panic(listener.local_addr(), "test page addr").port();
    let handle = tokio::spawn(async move {
        let html = r#"<!doctype html>
<html>
<head><title>KingsCode MCP Browser</title></head>
<body>
  <h1>MCP Preview</h1>
  <input id="q" type="text" placeholder="Search query" />
  <button id="run" onclick="document.getElementById('status').textContent = 'Ran: ' + document.getElementById('q').value;">Run</button>
  <div id="status">Ready</div>
</body>
</html>"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        loop {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        }
    });
    (port, handle)
}

#[tokio::test]
async fn mcp_preview_tools_and_live_stream_control_handoff() {
    let probe_tmp = ok_or_panic(tempfile::tempdir(), "probe tempdir");
    if discover_local_browser(probe_tmp.path()).is_none() {
        return;
    }

    let h = BrowserHarness::start().await;
    let thread_id = h.create_thread().await;
    let mcp_token = h.grant_mcp_token(&thread_id).await;
    let (page_port, page_server) = spawn_test_page_server().await;

    // 1. Verify preview tools appear in tools/list.
    let listed = h.mcp_rpc(&mcp_token, "tools/list", json!({})).await;
    let tools = some_or_panic(
        listed.pointer("/result/tools").and_then(Value::as_array),
        "tools",
    );
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    for expected in [
        "preview_status",
        "preview_open",
        "preview_navigate",
        "preview_snapshot",
        "preview_act",
        "preview_evaluate",
        "preview_wait_for",
        "preview_resize",
        "preview_set_appearance",
        "preview_dialog",
        "t3_preview_close",
    ] {
        assert!(names.contains(&expected), "missing MCP tool {expected}");
    }

    // 2. Open a blank tab and navigate via `environment-port`.
    let opened = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({ "name": "preview_open", "arguments": {} }),
        )
        .await;
    assert_eq!(opened.pointer("/result/isError"), Some(&json!(false)));
    let open_text = some_or_panic(
        opened
            .pointer("/result/content/0/text")
            .and_then(Value::as_str),
        "open text",
    );
    let open_payload: Value = ok_or_panic(serde_json::from_str(open_text), "open json");
    let tab_id = some_or_panic(
        open_payload
            .get("tabId")
            .and_then(Value::as_str)
            .map(String::from),
        "tabId",
    );

    let nav = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({
                "name": "preview_navigate",
                "arguments": {
                    "tabId": tab_id,
                    "target": { "kind": "environment-port", "port": page_port, "path": "/" }
                }
            }),
        )
        .await;
    assert_eq!(nav.pointer("/result/isError"), Some(&json!(false)));

    // 3. Type into input, click Run, wait for updated text, evaluate JS, and take snapshot with PNG.
    let typed = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({
                "name": "preview_act",
                "arguments": {
                    "action": "type",
                    "locator": "placeholder=Search query",
                    "text": "KingsCode",
                    "clear": true
                }
            }),
        )
        .await;
    assert_eq!(typed.pointer("/result/isError"), Some(&json!(false)));

    let clicked = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({
                "name": "preview_act",
                "arguments": {
                    "action": "click",
                    "locator": "role=button[name=\"Run\"]"
                }
            }),
        )
        .await;
    assert_eq!(clicked.pointer("/result/isError"), Some(&json!(false)));

    let waited = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({
                "name": "preview_wait_for",
                "arguments": { "text": "Ran: KingsCode", "timeoutMs": 5000 }
            }),
        )
        .await;
    assert_eq!(waited.pointer("/result/isError"), Some(&json!(false)));

    let eval = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({
                "name": "preview_evaluate",
                "arguments": { "expression": "document.getElementById('status').textContent" }
            }),
        )
        .await;
    assert_eq!(eval.pointer("/result/isError"), Some(&json!(false)));
    let eval_text = some_or_panic(
        eval.pointer("/result/content/0/text")
            .and_then(Value::as_str),
        "eval text",
    );
    let eval_payload: Value = ok_or_panic(serde_json::from_str(eval_text), "eval json");
    assert_eq!(eval_payload.get("value"), Some(&json!("Ran: KingsCode")));

    let snap = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({ "name": "preview_snapshot", "arguments": {} }),
        )
        .await;
    assert_eq!(snap.pointer("/result/isError"), Some(&json!(false)));
    let content = some_or_panic(
        snap.pointer("/result/content").and_then(Value::as_array),
        "snapshot content",
    );
    assert_eq!(content.len(), 2, "expected text + image blocks");
    let img_block = some_or_panic(content.get(1), "image block");
    assert_eq!(img_block.get("type"), Some(&json!("image")));
    assert_eq!(img_block.get("mimeType"), Some(&json!("image/png")));
    let img_b64 = some_or_panic(img_block.get("data").and_then(Value::as_str), "image data");
    assert!(img_b64.len() > 100);

    // 4. Connect a live viewer over `/api/preview-stream/ws`, receive initial JPEG + control state,
    //    take control as human, verify agent mutation gets blocked, release control, and close.
    let ticket = h.mint_media_ticket().await;
    let ws_url = format!(
        "ws://{}/api/preview-stream/ws?threadId={}&tabId={}&maxWidth=800&maxHeight=600&wsTicket={}",
        h.handle.state().expected_host,
        thread_id,
        tab_id,
        ticket,
    );
    let mut ws_req = ok_or_panic(ws_url.into_client_request(), "ws request");
    ws_req.headers_mut().insert(
        header::ORIGIN,
        ok_or_panic("tauri://localhost".parse(), "origin header"),
    );
    let (mut ws_stream, _) = ok_or_panic(
        tokio_tungstenite::connect_async(ws_req).await,
        "connect preview stream",
    );

    let mut saw_frame = false;
    let mut saw_agent_control = false;
    for _ in 0..8 {
        match tokio::time::timeout(Duration::from_secs(3), ws_stream.next()).await {
            Ok(Some(Ok(Message::Binary(bytes)))) if !bytes.is_empty() => {
                saw_frame = true;
                let _ = ws_stream
                    .send(Message::Text(json!({ "type": "ack" }).to_string().into()))
                    .await;
            }
            Ok(Some(Ok(Message::Text(text)))) => {
                if let Ok(val) = serde_json::from_str::<Value>(text.as_str())
                    && val.get("type") == Some(&json!("control"))
                    && val.get("controller") == Some(&json!("agent"))
                {
                    saw_agent_control = true;
                }
            }
            _ => break,
        }
        if saw_frame && saw_agent_control {
            break;
        }
    }
    assert!(saw_frame, "viewer should receive an initial JPEG frame");
    assert!(
        saw_agent_control,
        "viewer should see agent currently owns control"
    );

    // Human clicks "Take control" -> agent clicks should now fail with control conflict.
    let _ = ws_stream
        .send(Message::Text(
            json!({ "type": "takeControl" }).to_string().into(),
        ))
        .await;
    let mut saw_human_control = false;
    for _ in 0..8 {
        match tokio::time::timeout(Duration::from_secs(2), ws_stream.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => {
                if let Ok(val) = serde_json::from_str::<Value>(text.as_str())
                    && val.get("type") == Some(&json!("control"))
                    && val.get("controller") == Some(&json!("you"))
                {
                    saw_human_control = true;
                    break;
                }
            }
            Ok(Some(Ok(_))) => continue,
            _ => break,
        }
    }
    assert!(saw_human_control, "human should gain control");

    let blocked = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({
                "name": "preview_act",
                "arguments": { "action": "click", "locator": "role=button[name=\"Run\"]" }
            }),
        )
        .await;
    assert_eq!(blocked.pointer("/result/isError"), Some(&json!(true)));

    // Release control -> agent can act again and close the tab cleanly.
    let _ = ws_stream
        .send(Message::Text(
            json!({ "type": "releaseControl" }).to_string().into(),
        ))
        .await;
    tokio::time::sleep(Duration::from_millis(80)).await;

    let unblocked = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({
                "name": "preview_act",
                "arguments": { "action": "click", "locator": "role=button[name=\"Run\"]" }
            }),
        )
        .await;
    assert_eq!(unblocked.pointer("/result/isError"), Some(&json!(false)));

    let closed = h
        .mcp_rpc(
            &mcp_token,
            "tools/call",
            json!({ "name": "t3_preview_close", "arguments": { "tabId": tab_id } }),
        )
        .await;
    assert_eq!(closed.pointer("/result/isError"), Some(&json!(false)));
    assert!(
        h.handle
            .state()
            .browser
            .list_tabs(&thread_id)
            .sessions
            .is_empty()
    );

    let _ = ws_stream.close(None).await;
    page_server.abort();
    h.handle.shutdown().await;
}
