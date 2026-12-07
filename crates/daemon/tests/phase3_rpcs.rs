//! WebSocket integration tests for Phase 3 RPCs: `approval_rules.*`, `turn.rollback`,
//! `git.turn_diff`, `git.pr_status`, `system.env_health` with `cwd`, and checkpoint ref cleanup
//! on `thread.delete`, driven by the native Claude Code adapter and `fake-claude-cli`.

use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use axum::http::header;
use futures_util::{SinkExt, StreamExt};
use kingscode_daemon::{DaemonConfig, DaemonHandle};
use kingscode_protocol::{ClientFrame, DurableEvent, ServerFrame, ThreadStatus, TurnStatus};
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

async fn start_daemon() -> (tempfile::TempDir, tempfile::TempDir, Arc<DaemonHandle>) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind listener");
    let cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
    let fake_bin = ok_or_panic(fake_claude_cli_bin_path(), "fake-claude-cli");
    handle.state().agent_manager.set_agent_override(
        "claude-code",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );
    (data_dir, proj_dir, handle)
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

fn git(dir: &Path, args: &[&str]) -> String {
    let output = ok_or_panic(
        Command::new("git")
            .args([
                "-c",
                "user.name=KingsCode Test",
                "-c",
                "user.email=test@kingscode.local",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output(),
        "run git",
    );
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

async fn create_claude_thread(ws: &mut WsStream, root: &Path) -> (String, String) {
    let project = call_ok(
        ws,
        "project.add",
        json!({ "rootPath": root.to_string_lossy(), "name": "Phase3" }),
    )
    .await;
    let project_id = some_or_panic(
        project.pointer("/project/id").and_then(Value::as_str),
        "project id",
    )
    .to_string();
    let thread = call_ok(
        ws,
        "thread.create",
        json!({ "projectId": project_id, "providerAgentId": "claude-code", "title": "P3" }),
    )
    .await;
    let thread_id = some_or_panic(
        thread.pointer("/thread/id").and_then(Value::as_str),
        "thread id",
    )
    .to_string();
    (project_id, thread_id)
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

async fn send_and_wait(ws: &mut WsStream, handle: &DaemonHandle, thread_id: &str, text: &str) {
    call_ok(
        ws,
        "turn.send",
        json!({ "threadId": thread_id, "text": text }),
    )
    .await;
    assert_eq!(
        wait_for_turn_end(handle, thread_id).await,
        TurnStatus::Completed
    );
}

#[tokio::test]
async fn approval_rules_rpcs_list_upsert_and_delete() {
    let (_data_dir, proj_dir, handle) = start_daemon().await;
    let mut ws = connect(&handle).await;
    let (project_id, _) = create_claude_thread(&mut ws, proj_dir.path()).await;

    let upserted = call_ok(
        &mut ws,
        "approval_rules.upsert",
        json!({
            "projectId": project_id,
            "providerAgentId": "claude-code",
            "toolKind": "execute",
            "pattern": "cargo   test",
            "decision": "allow"
        }),
    )
    .await;
    let rule_id = some_or_panic(
        upserted.pointer("/rule/id").and_then(Value::as_str),
        "rule id",
    )
    .to_string();
    assert_eq!(
        upserted.pointer("/rule/pattern").and_then(Value::as_str),
        Some("cargo test")
    );

    let listed = call_ok(
        &mut ws,
        "approval_rules.list",
        json!({ "projectId": project_id }),
    )
    .await;
    let rules = some_or_panic(listed.get("rules").and_then(Value::as_array), "rules");
    assert_eq!(rules.len(), 1);
    let all = call_ok(&mut ws, "approval_rules.list", Value::Null).await;
    assert_eq!(
        all.get("rules").and_then(Value::as_array).map(Vec::len),
        Some(1)
    );

    let rejected = call(
        &mut ws,
        "approval_rules.upsert",
        json!({
            "projectId": project_id,
            "providerAgentId": "claude-code",
            "toolKind": "execute",
            "pattern": "rm -rf / && echo",
            "decision": "allow"
        }),
    )
    .await;
    assert!(
        matches!(rejected, Err((ref code, _)) if code == "invalid_params"),
        "{rejected:?}"
    );

    let deleted = call_ok(
        &mut ws,
        "approval_rules.delete",
        json!({ "ruleId": rule_id }),
    )
    .await;
    assert_eq!(deleted.get("deleted"), Some(&json!(true)));
    let deleted_again = call_ok(
        &mut ws,
        "approval_rules.delete",
        json!({ "ruleId": rule_id }),
    )
    .await;
    assert_eq!(deleted_again.get("deleted"), Some(&json!(false)));
    handle.shutdown().await;
}

#[tokio::test]
async fn rollback_turn_diff_env_health_pr_status_and_ref_cleanup() {
    let (_data_dir, proj_dir, handle) = start_daemon().await;
    let root = proj_dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    // Windows runners set core.autocrlf=true globally, which would rewrite these LF fixtures.
    git(root, &["config", "core.autocrlf", "false"]);
    ok_or_panic(std::fs::write(root.join("a.txt"), "v1\n"), "write a.txt");
    git(root, &["add", "a.txt"]);
    git(root, &["commit", "-q", "-m", "init"]);

    let mut ws = connect(&handle).await;
    let (_, thread_id) = create_claude_thread(&mut ws, root).await;

    send_and_wait(&mut ws, &handle, &thread_id, "first").await;
    // Changes made between turns land in turn 2's pre-turn checkpoint.
    ok_or_panic(std::fs::write(root.join("a.txt"), "v2\n"), "write v2");
    ok_or_panic(std::fs::create_dir(root.join("gen")), "mkdir gen");
    for i in 0..201 {
        ok_or_panic(
            std::fs::write(root.join("gen").join(format!("f{i}.txt")), "x"),
            "write gen file",
        );
    }
    send_and_wait(&mut ws, &handle, &thread_id, "second").await;

    let got = call_ok(&mut ws, "thread.get", json!({ "threadId": thread_id })).await;
    let turns = some_or_panic(got.get("turns").and_then(Value::as_array), "turns");
    assert_eq!(turns.len(), 2);
    for turn in turns {
        assert!(turn.get("preTurnCommitSha").is_some_and(Value::is_string));
        assert!(turn.get("postTurnCommitSha").is_some_and(Value::is_string));
    }
    let turn2_id = some_or_panic(
        turns
            .get(1)
            .and_then(|turn| turn.get("id"))
            .and_then(Value::as_str),
        "turn 2 id",
    )
    .to_string();

    // git.turn_diff across both turns shows the between-turn edit.
    let diff = call_ok(
        &mut ws,
        "git.turn_diff",
        json!({ "threadId": thread_id, "fromTurnIndex": 0, "toTurnIndex": 2 }),
    )
    .await;
    let diff_text = some_or_panic(diff.get("diff").and_then(Value::as_str), "diff");
    assert!(
        diff_text.contains("a.txt") && diff_text.contains("+v2"),
        "{diff_text}"
    );
    assert_eq!(diff.get("truncated"), Some(&json!(false)));
    let same = call_ok(
        &mut ws,
        "git.turn_diff",
        json!({ "threadId": thread_id, "fromTurnIndex": 1, "toTurnIndex": 1 }),
    )
    .await;
    assert_eq!(same.get("diff"), Some(&json!("")));
    let backwards = call(
        &mut ws,
        "git.turn_diff",
        json!({ "threadId": thread_id, "fromTurnIndex": 2, "toTurnIndex": 1 }),
    )
    .await;
    assert!(matches!(backwards, Err((ref code, _)) if code == "invalid_params"));

    // Restoring would trash 201 new files, so the first attempt asks for confirmation.
    let needs = call_ok(
        &mut ws,
        "turn.rollback",
        json!({ "threadId": thread_id, "targetTurnIndex": 1, "restoreFiles": true }),
    )
    .await;
    assert_eq!(needs.get("status"), Some(&json!("needs_confirmation")));
    assert_eq!(
        needs.get("confirmationReason"),
        Some(&json!("too_many_deletions"))
    );
    assert!(
        needs
            .get("affectedPaths")
            .and_then(Value::as_array)
            .is_some_and(|paths| !paths.is_empty())
    );
    let still_live = ok_or_panic(handle.state().store.list_turns(&thread_id).await, "turns");
    assert!(
        still_live
            .iter()
            .all(|turn| turn.status == TurnStatus::Completed)
    );

    let rolled = call_ok(
        &mut ws,
        "turn.rollback",
        json!({
            "threadId": thread_id,
            "targetTurnIndex": 1,
            "restoreFiles": true,
            "allowLargeDelete": true
        }),
    )
    .await;
    assert_eq!(rolled.get("status"), Some(&json!("completed")));
    assert_eq!(rolled.get("supersededTurnIds"), Some(&json!([turn2_id])));
    assert_eq!(
        ok_or_panic(std::fs::read_to_string(root.join("a.txt")), "read a.txt"),
        "v1\n"
    );
    assert!(!root.join("gen").join("f0.txt").exists());
    let after = ok_or_panic(handle.state().store.list_turns(&thread_id).await, "turns");
    assert_eq!(
        after.iter().map(|turn| turn.status).collect::<Vec<_>>(),
        vec![TurnStatus::Completed, TurnStatus::Superseded]
    );

    // The next turn carries the rollback note to the agent but not to the timeline.
    send_and_wait(&mut ws, &handle, &thread_id, "continue").await;
    let sub = ok_or_panic(
        handle.state().store.subscribe_thread(&thread_id, 0).await,
        "subscribe",
    );
    let events: Vec<&DurableEvent> = sub.initial.events.iter().map(|rec| &rec.event).collect();
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::ThreadRolledBack {
            target_turn_index: 1,
            restore_files: true,
            ..
        }
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::UserMessage { text, .. } if text == "continue"
    )));
    let expected = "fake-claude: [System note: Workspace files were rolled back to the state after turn 1.]\n\ncontinue";
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::MessageCompleted { text, .. } if text == expected
    )));

    // A busy thread cannot be rolled back.
    call_ok(
        &mut ws,
        "turn.send",
        json!({ "threadId": thread_id, "text": "trigger_slow" }),
    )
    .await;
    let busy = call(
        &mut ws,
        "turn.rollback",
        json!({ "threadId": thread_id, "targetTurnIndex": 0, "restoreFiles": false }),
    )
    .await;
    assert!(
        matches!(busy, Err((ref code, _)) if code == "thread_busy"),
        "{busy:?}"
    );
    call_ok(&mut ws, "turn.interrupt", json!({ "threadId": thread_id })).await;
    assert_eq!(
        wait_for_turn_end(&handle, &thread_id).await,
        TurnStatus::Interrupted
    );

    // system.env_health inspects the workspace's Claude settings; foreign paths are refused.
    let health = call_ok(
        &mut ws,
        "system.env_health",
        json!({ "cwd": root.to_string_lossy() }),
    )
    .await;
    let scopes: Vec<&str> = some_or_panic(
        health
            .get("claudeSettingsSources")
            .and_then(Value::as_array),
        "settings sources",
    )
    .iter()
    .filter_map(|source| source.get("scope").and_then(Value::as_str))
    .collect();
    assert!(scopes.contains(&"project"), "{scopes:?}");
    let outside = call(&mut ws, "system.env_health", json!({ "cwd": "/" })).await;
    assert!(matches!(outside, Err((ref code, _)) if code == "outside_root"));

    // No upstream branch means no pull request (and no `gh` call).
    let pr = call_ok(
        &mut ws,
        "git.pr_status",
        json!({ "cwd": root.to_string_lossy() }),
    )
    .await;
    assert_eq!(pr.get("pr"), Some(&Value::Null));
    let pr_outside = call(&mut ws, "git.pr_status", json!({ "cwd": "/" })).await;
    assert!(matches!(pr_outside, Err((ref code, _)) if code == "outside_root"));

    // Deleting the thread removes its checkpoint refs.
    let ref_prefix = format!("refs/kingscode/checkpoints/{thread_id}/");
    assert!(!git(root, &["for-each-ref", &ref_prefix]).trim().is_empty());
    call_ok(&mut ws, "thread.delete", json!({ "threadId": thread_id })).await;
    assert!(git(root, &["for-each-ref", &ref_prefix]).trim().is_empty());

    handle.shutdown().await;
}

/// M4: while a rollback holds the thread, `turn.send`, `turn.queue_add` and a second
/// `turn.rollback` are rejected; a file restore is also refused while another thread in the same
/// workspace is active (here: running its setup script), though a conversation rewind is not.
#[tokio::test]
async fn rollback_guard_rejects_concurrent_turns_and_shared_workspace_activity() {
    let (_data_dir, proj_dir, handle) = start_daemon().await;
    let root = proj_dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    ok_or_panic(std::fs::write(root.join("a.txt"), "v1\n"), "write a.txt");
    git(root, &["add", "a.txt"]);
    git(root, &["commit", "-q", "-m", "init"]);
    let mut ws = connect(&handle).await;
    let (project_id, thread_id) = create_claude_thread(&mut ws, root).await;
    send_and_wait(&mut ws, &handle, &thread_id, "first").await;

    let guard = ok_or_panic(
        handle.state().agent_manager.begin_rollback(&thread_id),
        "begin rollback",
    );
    for (method, params) in [
        (
            "turn.send",
            json!({ "threadId": thread_id, "text": "racing" }),
        ),
        (
            "turn.queue_add",
            json!({ "threadId": thread_id, "text": "racing" }),
        ),
        (
            "turn.rollback",
            json!({ "threadId": thread_id, "targetTurnIndex": 0, "restoreFiles": false }),
        ),
    ] {
        match call(&mut ws, method, params).await {
            Err((code, _)) => assert_eq!(code, "thread_busy", "{method}"),
            Ok(value) => panic!("{method} should be rejected during a rollback: {value}"),
        }
    }
    drop(guard);

    let other = call_ok(
        &mut ws,
        "thread.create",
        json!({ "projectId": project_id, "providerAgentId": "claude-code", "title": "Other" }),
    )
    .await;
    let other_id = some_or_panic(
        other.pointer("/thread/id").and_then(Value::as_str),
        "other thread id",
    )
    .to_string();
    ok_or_panic(
        handle
            .state()
            .store
            .update_thread_status(&other_id, ThreadStatus::SetupRunning, None)
            .await,
        "mark setup running",
    );
    // Restoring files would rewrite the folder under it; rewinding the conversation would not.
    match call(
        &mut ws,
        "turn.rollback",
        json!({ "threadId": thread_id, "targetTurnIndex": 0, "restoreFiles": true }),
    )
    .await
    {
        Err((code, message)) => {
            assert_eq!(code, "thread_busy");
            assert!(message.contains("\"Other\""), "{message}");
        }
        Ok(value) => panic!("file restore should be refused while {other_id} is active: {value}"),
    }
    let rolled = call_ok(
        &mut ws,
        "turn.rollback",
        json!({ "threadId": thread_id, "targetTurnIndex": 0, "restoreFiles": false }),
    )
    .await;
    assert_eq!(rolled.get("status"), Some(&json!("completed")));
    handle.shutdown().await;
}

#[tokio::test]
async fn wave2_search_keybindings_scratch_and_project_trust_eviction_rpcs() {
    let (data_dir, proj_dir, handle) = start_daemon().await;
    let mut ws = connect(&handle).await;

    // 1. system.keybindings_get & system.keybindings_set
    let initial_kb = call_ok(&mut ws, "system.keybindings_get", Value::Null).await;
    assert_eq!(initial_kb.get("rules"), Some(&json!([])));

    let custom_rules = json!([
        { "key": "mod+k", "command": "commandPalette.toggle" },
        { "key": "mod+shift+f", "command": "thread.search" }
    ]);
    let saved_kb = call_ok(
        &mut ws,
        "system.keybindings_set",
        json!({ "rules": custom_rules }),
    )
    .await;
    assert_eq!(saved_kb.get("rules"), Some(&custom_rules));

    let loaded_kb = call_ok(&mut ws, "system.keybindings_get", Value::Null).await;
    assert_eq!(loaded_kb.get("rules"), Some(&custom_rules));

    // 2. project.ensure_scratch is idempotent and creates <data_dir>/scratch
    let scratch1 = call_ok(&mut ws, "project.ensure_scratch", Value::Null).await;
    let scratch_id = some_or_panic(
        scratch1.pointer("/project/id").and_then(Value::as_str),
        "scratch id",
    )
    .to_string();
    assert_eq!(
        scratch1.pointer("/project/name").and_then(Value::as_str),
        Some("Scratch")
    );
    assert_eq!(
        scratch1
            .pointer("/project/trustClaudeSettings")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(data_dir.path().join("scratch").is_dir());

    let scratch2 = call_ok(&mut ws, "project.ensure_scratch", Value::Null).await;
    assert_eq!(
        scratch2.pointer("/project/id").and_then(Value::as_str),
        Some(scratch_id.as_str())
    );

    // Each "No project" thread gets its own folder named from its first message.
    let scratch_thread = call_ok(
        &mut ws,
        "thread.create",
        json!({
            "projectId": scratch_id,
            "providerAgentId": "claude-code",
            "workspaceMode": "local",
            "initialMessage": "Plan my week, please!"
        }),
    )
    .await;
    let scratch_folder = PathBuf::from(some_or_panic(
        scratch_thread
            .pointer("/thread/worktreePath")
            .and_then(Value::as_str),
        "scratch thread folder",
    ));
    assert!(scratch_folder.is_dir());
    let canonical_scratch = ok_or_panic(
        std::fs::canonicalize(data_dir.path().join("scratch")),
        "canonical scratch root",
    );
    assert_eq!(scratch_folder.parent(), Some(canonical_scratch.as_path()));
    let folder_name = some_or_panic(
        scratch_folder.file_name().and_then(|name| name.to_str()),
        "folder name",
    );
    assert!(folder_name.contains("-plan-my-week-please-"));

    // 3. thread.search_messages searches messages and titles with project filter
    let (project_id, thread_id) = create_claude_thread(&mut ws, proj_dir.path()).await;
    send_and_wait(&mut ws, &handle, &thread_id, "findable-needle-alpha").await;

    let search = call_ok(
        &mut ws,
        "thread.search_messages",
        json!({
            "query": "findable-needle-alpha",
            "projectIds": [project_id]
        }),
    )
    .await;
    let matches = some_or_panic(search.get("matches").and_then(Value::as_array), "matches");
    assert!(
        matches
            .iter()
            .any(|m| m.get("threadId").and_then(Value::as_str) == Some(thread_id.as_str())),
        "{matches:?}"
    );
    let threads = some_or_panic(search.get("threads").and_then(Value::as_array), "threads");
    assert_eq!(threads.len(), 1);

    let title_search = call_ok(
        &mut ws,
        "thread.search_messages",
        json!({
            "query": "P3",
            "titlesOnly": true,
            "projectIds": [project_id]
        }),
    )
    .await;
    let title_matches = some_or_panic(
        title_search.get("matches").and_then(Value::as_array),
        "title matches",
    );
    assert_eq!(title_matches.len(), 1);

    // 4. project.update with trustClaudeSettings updates flag and evicts live sessions
    let updated = call_ok(
        &mut ws,
        "project.update",
        json!({
            "projectId": project_id,
            "trustClaudeSettings": true
        }),
    )
    .await;
    assert_eq!(
        updated
            .pointer("/project/trustClaudeSettings")
            .and_then(Value::as_bool),
        Some(true)
    );
    // Subsequent turn after eviction succeeds cleanly on the trusted session.
    send_and_wait(&mut ws, &handle, &thread_id, "after-trust-toggle").await;

    handle.shutdown().await;
}

#[tokio::test]
async fn usage_summary_rejects_invalid_windows() {
    let (_data_dir, _proj_dir, handle) = start_daemon().await;
    let mut ws = connect(&handle).await;

    let reversed = call(
        &mut ws,
        "usage.summary",
        json!({ "sinceDay": "2026-11-02", "untilDay": "2026-11-01", "timeZone": "UTC" }),
    )
    .await;
    assert!(matches!(reversed, Err((code, _)) if code == "invalid_params"));

    let long_hourly = call(
        &mut ws,
        "usage.summary",
        json!({
            "sinceDay": "2026-11-01",
            "untilDay": "2026-11-02",
            "timeZone": "UTC",
            "resolution": "hour",
            "sinceTime": "2026-11-01T00:00:00Z",
            "untilTime": "2026-11-02T01:00:00Z"
        }),
    )
    .await;
    assert!(matches!(long_hourly, Err((code, _)) if code == "invalid_params"));
}

#[tokio::test]
async fn thread_tool_output_resolves_spilled_blobs_and_context_usage_updates_turn_row() {
    let (_data_dir, proj_dir, handle) = start_daemon().await;
    let mut ws = connect(&handle).await;
    let (_project_id, thread_id) = create_claude_thread(&mut ws, proj_dir.path()).await;

    let turn = ok_or_panic(
        handle.state().store.create_turn(&thread_id).await,
        "create turn",
    );
    let big_output = (0..2500)
        .map(|i| format!("line-{i:04}: {}", "x".repeat(32)))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(big_output.len() > kingscode_core::BLOB_SPILL_THRESHOLD_BYTES);

    ok_or_panic(
        handle
            .state()
            .store
            .append_durable_event(
                &thread_id,
                Some(&turn.id),
                DurableEvent::ToolCallStarted {
                    thread_id: thread_id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call-spilled-text".to_string(),
                    title: "cargo test".to_string(),
                    tool_kind: "execute".to_string(),
                    raw_input: json!({ "command": "cargo test" }),
                    parent_call_id: None,
                },
            )
            .await,
        "append ToolCallStarted text",
    );
    let finished_text = ok_or_panic(
        handle
            .state()
            .store
            .append_durable_event(
                &thread_id,
                Some(&turn.id),
                DurableEvent::ToolCallFinished {
                    thread_id: thread_id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call-spilled-text".to_string(),
                    status: "completed".to_string(),
                    output: Some(big_output.clone()),
                    raw_output: None,
                    images: Vec::new(),
                },
            )
            .await,
        "append ToolCallFinished text",
    );
    assert!(matches!(
        finished_text.event,
        DurableEvent::ToolCallFinished { output: Some(ref s), .. } if s.contains("full output in blob ")
    ));

    let resolved_text = call_ok(
        &mut ws,
        "thread.tool_output",
        json!({ "threadId": thread_id, "callId": "call-spilled-text" }),
    )
    .await;
    assert_eq!(resolved_text.get("found"), Some(&json!(true)));
    assert_eq!(resolved_text.get("truncated"), Some(&json!(false)));
    assert_eq!(
        resolved_text.get("output").and_then(Value::as_str),
        Some(big_output.as_str())
    );

    let big_raw_payload = "R".repeat(80 * 1024);
    ok_or_panic(
        handle
            .state()
            .store
            .append_durable_event(
                &thread_id,
                Some(&turn.id),
                DurableEvent::ToolCallFinished {
                    thread_id: thread_id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call-spilled-raw".to_string(),
                    status: "completed".to_string(),
                    output: None,
                    raw_output: Some(json!({ "payload": big_raw_payload })),
                    images: Vec::new(),
                },
            )
            .await,
        "append ToolCallFinished raw",
    );
    let resolved_raw = call_ok(
        &mut ws,
        "thread.tool_output",
        json!({ "threadId": thread_id, "callId": "call-spilled-raw" }),
    )
    .await;
    assert_eq!(resolved_raw.get("found"), Some(&json!(true)));
    assert_eq!(resolved_raw.get("truncated"), Some(&json!(false)));
    assert_eq!(
        resolved_raw
            .pointer("/rawOutput/payload")
            .and_then(Value::as_str),
        Some(big_raw_payload.as_str())
    );

    let missing = call_ok(
        &mut ws,
        "thread.tool_output",
        json!({ "threadId": thread_id, "callId": "does-not-exist" }),
    )
    .await;
    assert_eq!(missing.get("found"), Some(&json!(false)));

    ok_or_panic(
        handle
            .state()
            .store
            .append_durable_event(
                &thread_id,
                Some(&turn.id),
                DurableEvent::ContextUsage {
                    thread_id: thread_id.clone(),
                    turn_id: turn.id.clone(),
                    used: 12_345,
                    size: 200_000,
                    cost_usd: Some(0.0125),
                    auto_compact_threshold: None,
                    breakdown: None,
                },
            )
            .await,
        "append ContextUsage",
    );
    let got = call_ok(&mut ws, "thread.get", json!({ "threadId": thread_id })).await;
    assert_eq!(
        got.pointer("/turns/0/contextUsedTokens")
            .and_then(Value::as_i64),
        Some(12_345)
    );
    assert_eq!(
        got.pointer("/turns/0/contextWindowTokens")
            .and_then(Value::as_i64),
        Some(200_000)
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn install_latest_and_agent_env_settings_rpcs() {
    let (_data_dir, _proj_dir, handle) = start_daemon().await;
    let mut ws = connect(&handle).await;

    // Native Claude Code has no managed install, so this answers without any network use.
    let latest = call_ok(
        &mut ws,
        "agent.install.latest",
        json!({ "agentId": "claude-code" }),
    )
    .await;
    assert_eq!(
        latest,
        json!({ "agentId": "claude-code", "latestVersion": null })
    );

    let mut settings = some_or_panic(
        call_ok(&mut ws, "system.settings_get", Value::Null)
            .await
            .get("settings")
            .cloned(),
        "settings",
    );
    let env = some_or_panic(settings.pointer_mut("/acpAgents/0/env"), "agent env");
    *env = json!([{ "name": "BAD NAME", "value": "x" }]);
    match call(
        &mut ws,
        "system.settings_set",
        json!({ "settings": settings }),
    )
    .await
    {
        Err((code, _)) => assert_eq!(code, "invalid_params"),
        Ok(saved) => panic!("expected invalid_params, got {saved}"),
    }
}

/// A screenshot returned by a tool reaches the client through `thread.tool_output` as blob
/// references, mints an authenticated asset URL, forks with the thread and goes with it.
#[tokio::test]
async fn tool_output_images_resolve_through_rpcs_fork_and_delete_with_the_thread() {
    let (_data_dir, proj_dir, handle) = start_daemon().await;
    let mut ws = connect(&handle).await;
    let (_project_id, thread_id) = create_claude_thread(&mut ws, proj_dir.path()).await;
    send_and_wait(&mut ws, &handle, &thread_id, "trigger_tool_images").await;

    let output = call_ok(
        &mut ws,
        "thread.tool_output",
        json!({ "threadId": thread_id, "callId": "toolu_img_1" }),
    )
    .await;
    assert_eq!(output.get("found"), Some(&json!(true)));
    let images = some_or_panic(output.get("images").and_then(Value::as_array), "images");
    assert_eq!(images.len(), 2);
    let blob_id = some_or_panic(
        images
            .first()
            .and_then(|image| image.get("blobId"))
            .and_then(Value::as_str),
        "first image blob id",
    )
    .to_string();
    assert_eq!(
        images.first().and_then(|image| image.get("mimeType")),
        Some(&json!("image/png"))
    );

    // The blob id mints an asset URL served inline by the daemon's asset route.
    let asset = call_ok(
        &mut ws,
        "attachment.create_asset_url",
        json!({ "attachmentId": blob_id, "disposition": "inline" }),
    )
    .await;
    let relative_url = some_or_panic(
        asset.get("relativeUrl").and_then(Value::as_str),
        "relativeUrl",
    );
    assert!(relative_url.starts_with("/api/assets/"), "{relative_url}");

    // A fork copies the image into its own blob.
    let forked = call_ok(
        &mut ws,
        "thread.fork",
        json!({ "sourceThreadId": thread_id }),
    )
    .await;
    let fork_id = some_or_panic(
        forked.pointer("/thread/id").and_then(Value::as_str),
        "fork thread id",
    )
    .to_string();
    let fork_output = call_ok(
        &mut ws,
        "thread.tool_output",
        json!({ "threadId": fork_id, "callId": "toolu_img_1" }),
    )
    .await;
    let fork_blob_id = some_or_panic(
        fork_output
            .pointer("/images/0/blobId")
            .and_then(Value::as_str),
        "fork image blob id",
    )
    .to_string();
    assert_ne!(fork_blob_id, blob_id);

    // Deleting the source thread removes its images and leaves the fork's.
    call_ok(&mut ws, "thread.delete", json!({ "threadId": thread_id })).await;
    assert!(handle.state().store.get_blob(&blob_id).await.is_err());
    assert!(handle.state().store.get_blob(&fork_blob_id).await.is_ok());
    handle.shutdown().await;
}

#[tokio::test]
async fn local_threads_share_the_project_folder_and_restores_protect_each_others_work() {
    let (_data_dir, proj_dir, handle) = start_daemon().await;
    let root = proj_dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "core.autocrlf", "false"]);
    ok_or_panic(std::fs::write(root.join("a.txt"), "v1\n"), "write a.txt");
    git(root, &["add", "a.txt"]);
    git(root, &["commit", "-q", "-m", "init"]);

    let mut ws = connect(&handle).await;
    let (project_id, thread_a) = create_claude_thread(&mut ws, root).await;
    let created = call_ok(
        &mut ws,
        "thread.create",
        json!({ "projectId": project_id, "providerAgentId": "claude-code", "title": "Other" }),
    )
    .await;
    let thread_b = some_or_panic(
        created.pointer("/thread/id").and_then(Value::as_str),
        "thread b id",
    )
    .to_string();

    send_and_wait(&mut ws, &handle, &thread_a, "first").await;

    // A second local thread runs in the same folder, and the first keeps working meanwhile.
    call_ok(
        &mut ws,
        "turn.send",
        json!({ "threadId": thread_b, "text": "trigger_slow" }),
    )
    .await;
    send_and_wait(&mut ws, &handle, &thread_a, "second").await;

    // Restoring files under a running thread is refused; rewinding the conversation is not.
    let busy = call(
        &mut ws,
        "turn.rollback",
        json!({ "threadId": thread_a, "targetTurnIndex": 1, "restoreFiles": true }),
    )
    .await;
    assert!(
        matches!(busy, Err((ref code, _)) if code == "thread_busy"),
        "{busy:?}"
    );

    call_ok(&mut ws, "turn.interrupt", json!({ "threadId": thread_b })).await;
    assert_eq!(
        wait_for_turn_end(&handle, &thread_b).await,
        TurnStatus::Interrupted
    );

    // The other thread worked in the folder after turn 1, so restoring to it would undo that.
    let shared = call(
        &mut ws,
        "turn.rollback",
        json!({ "threadId": thread_a, "targetTurnIndex": 1, "restoreFiles": true }),
    )
    .await;
    assert!(
        matches!(shared, Err((ref code, ref message)) if code == "shared_workspace" && message.contains("\"Other\"")),
        "{shared:?}"
    );
    let rewound = call_ok(
        &mut ws,
        "turn.rollback",
        json!({ "threadId": thread_a, "targetTurnIndex": 1, "restoreFiles": false }),
    )
    .await;
    assert_eq!(rewound.get("status"), Some(&json!("completed")));

    // A checkpoint taken after the other thread's last turn can still be restored.
    send_and_wait(&mut ws, &handle, &thread_a, "third").await;
    let got = call_ok(&mut ws, "thread.get", json!({ "threadId": thread_a })).await;
    let latest_index = some_or_panic(
        got.get("turns")
            .and_then(Value::as_array)
            .and_then(|turns| {
                turns
                    .iter()
                    .filter(|turn| turn.get("status") != Some(&json!("superseded")))
                    .filter_map(|turn| turn.get("turnIndex").and_then(Value::as_i64))
                    .max()
            }),
        "latest turn index",
    );
    let restored = call_ok(
        &mut ws,
        "turn.rollback",
        json!({ "threadId": thread_a, "targetTurnIndex": latest_index, "restoreFiles": true }),
    )
    .await;
    assert_eq!(
        restored.get("status"),
        Some(&json!("completed")),
        "{restored:?}"
    );
}
