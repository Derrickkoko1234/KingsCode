//! WebSocket integration tests for the `bots.*` RPCs: the whole create/edit/delete lifecycle,
//! the home folder and its files, and the hidden preamble a bot chat's first turn receives.

use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::http::header;
use futures_util::{SinkExt, StreamExt};
use kingscode_daemon::{DaemonConfig, DaemonHandle};
use kingscode_protocol::{ClientFrame, ServerFrame, ThreadStatus, TurnStatus};
use kingscode_test_fixtures::fake_claude_cli_bin_path;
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

/// A string field of a JSON object, with the context to name it in a panic.
fn str_field<'a>(value: &'a Value, field: &str, ctx: &str) -> &'a str {
    some_or_panic(
        value.get(field).and_then(Value::as_str),
        &format!("{ctx}.{field}"),
    )
}

fn bool_field(value: &Value, field: &str, ctx: &str) -> bool {
    some_or_panic(
        value.get(field).and_then(Value::as_bool),
        &format!("{ctx}.{field}"),
    )
}

async fn start_daemon() -> (tempfile::TempDir, Arc<DaemonHandle>) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind listener");
    let cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
    let fake_bin = ok_or_panic(fake_claude_cli_bin_path(), "fake-claude-cli");
    handle.state().agent_manager.set_agent_override(
        "claude-code",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );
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

/// Waits until the thread is idle again and returns the latest turn's status.
async fn wait_for_turn_end(handle: &DaemonHandle, thread_id: &str) -> TurnStatus {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let thread = ok_or_panic(handle.state().store.get_thread(thread_id).await, "thread");
        if thread.status != ThreadStatus::Running
            && thread.status != ThreadStatus::WaitingApproval
            && let Some(status) = thread.latest_turn_status
            && status != TurnStatus::Running
        {
            return status;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "turn did not finish: {thread:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The single entry of `bots/.deleted`, or `None` when the folder is missing or empty.
fn retired_home(data_dir: &Path) -> Option<PathBuf> {
    let mut entries = match std::fs::read_dir(data_dir.join("bots").join(".deleted")) {
        Ok(entries) => entries,
        Err(_) => return None,
    };
    match entries.next() {
        Some(Ok(entry)) => Some(entry.path()),
        _ => None,
    }
}

#[tokio::test]
async fn bot_create_update_home_and_delete() {
    let (data_dir, handle) = start_daemon().await;
    let mut ws = connect(&handle).await;

    let created = call_ok(
        &mut ws,
        "bots.create",
        json!({ "name": "PR Reviewer", "modelSelection": { "agentId": "claude-code" } }),
    )
    .await;
    let bot = some_or_panic(created.get("bot"), "created bot");
    let bot_id = str_field(bot, "id", "created").to_string();
    let home_thread_id = str_field(bot, "homeThreadId", "created").to_string();
    assert_eq!(str_field(bot, "slug", "created"), "pr-reviewer");
    assert!(bool_field(bot, "firstRun", "created"));

    let home = data_dir.path().join("bots").join("pr-reviewer");
    assert!(home.join("SOUL.md").is_file(), "SOUL.md should exist");
    assert!(home.join("MEMORY.md").is_file(), "MEMORY.md should exist");

    let chats = call_ok(&mut ws, "bots.chats.list", json!({ "id": bot_id })).await;
    assert_eq!(
        chats.get("homeThreadId").and_then(Value::as_str),
        Some(home_thread_id.as_str())
    );
    let threads = some_or_panic(chats.get("threads").and_then(Value::as_array), "threads");
    assert_eq!(threads.len(), 1);
    let thread = some_or_panic(threads.first(), "first chat");
    assert_eq!(str_field(thread, "botId", "chat"), bot_id);
    assert_eq!(
        str_field(thread, "worktreePath", "chat"),
        home.to_string_lossy()
    );

    let soul = "# PR Reviewer\n\n## Purpose\nReview pull requests.\n";
    call_ok(
        &mut ws,
        "bots.writeHome",
        json!({ "id": bot_id, "file": "soul", "content": soul }),
    )
    .await;
    let read_back = call_ok(
        &mut ws,
        "bots.readHome",
        json!({ "id": bot_id, "file": "soul" }),
    )
    .await;
    assert_eq!(read_back.get("content").and_then(Value::as_str), Some(soul));

    let subscribed = call_ok(&mut ws, "bots.subscribe", Value::Null).await;
    let bots = some_or_panic(
        subscribed.get("bots").and_then(Value::as_array),
        "bots snapshot",
    );
    let listed = some_or_panic(bots.first(), "subscribed bot");
    assert!(!bool_field(listed, "firstRun", "subscribed"));

    let updated = call_ok(
        &mut ws,
        "bots.update",
        json!({ "id": bot_id, "name": "Reviewer" }),
    )
    .await;
    let bot = some_or_panic(updated.get("bot"), "updated bot");
    assert_eq!(str_field(bot, "name", "updated"), "Reviewer");
    assert_eq!(str_field(bot, "slug", "updated"), "pr-reviewer");

    let paused = call_ok(
        &mut ws,
        "bots.setPaused",
        json!({ "id": bot_id, "paused": true }),
    )
    .await;
    assert!(bool_field(
        some_or_panic(paused.get("bot"), "paused bot"),
        "paused",
        "paused"
    ));

    let second = call_ok(&mut ws, "bots.chats.new", json!({ "id": bot_id })).await;
    let second_thread = some_or_panic(second.get("thread"), "new chat");
    assert_ne!(str_field(second_thread, "id", "new chat"), home_thread_id);
    let chats = call_ok(&mut ws, "bots.chats.list", json!({ "id": bot_id })).await;
    assert_eq!(
        chats.get("threads").and_then(Value::as_array).map(Vec::len),
        Some(2)
    );

    let deleted = call_ok(&mut ws, "bots.delete", json!({ "id": bot_id })).await;
    assert_eq!(
        deleted.get("id").and_then(Value::as_str),
        Some(bot_id.as_str())
    );

    let subscribed = call_ok(&mut ws, "bots.subscribe", Value::Null).await;
    assert_eq!(
        subscribed
            .get("bots")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0)
    );
    assert!(!home.exists(), "the home folder should be retired");
    let retired = some_or_panic(retired_home(data_dir.path()), "retired home");
    let name = match retired.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => panic!("retired home has no file name"),
    };
    assert!(name.starts_with("pr-reviewer-"), "{name}");
}

#[tokio::test]
async fn bot_chat_sends_preamble_once() {
    let (_data_dir, handle) = start_daemon().await;
    let mut ws = connect(&handle).await;

    let created = call_ok(
        &mut ws,
        "bots.create",
        json!({ "name": "PR Reviewer", "modelSelection": { "agentId": "claude-code" } }),
    )
    .await;
    let bot = some_or_panic(created.get("bot"), "created bot");
    let home_thread_id = str_field(bot, "homeThreadId", "created").to_string();

    call_ok(
        &mut ws,
        "turn.send",
        json!({ "threadId": home_thread_id, "text": "Say hello" }),
    )
    .await;
    assert_eq!(
        wait_for_turn_end(&handle, &home_thread_id).await,
        TurnStatus::Completed
    );

    let pending = match handle
        .state()
        .store
        .take_thread_pending_preamble(&home_thread_id)
        .await
    {
        Ok(pending) => pending,
        Err(err) => panic!("take_thread_pending_preamble failed: {err}"),
    };
    assert!(pending.is_none(), "the preamble should be consumed once");

    let reply = match handle
        .state()
        .store
        .latest_assistant_message_text(&home_thread_id)
        .await
    {
        Ok(reply) => reply,
        Err(err) => panic!("latest_assistant_message_text failed: {err}"),
    };
    let reply = some_or_panic(reply, "assistant reply");
    assert!(
        reply.contains("<kingscode-bot>"),
        "the prompt should carry the bot preamble, got: {reply}"
    );
}
