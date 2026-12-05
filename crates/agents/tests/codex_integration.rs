//! Integration tests for the native Codex driver (`codex app-server`) using a scripted fake
//! app-server. Unix only: the fake is a Python script installed as an executable named `codex`.
#![cfg(unix)]

use std::fmt::Debug;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kingscode_agents::AgentManager;
use kingscode_core::queue::NewQueuedMessage;
use kingscode_core::{CoreDb, CoreStore, ThreadBroadcastItem};
use kingscode_env::EnvResolver;
use kingscode_protocol::{
    AgentAuthState, AgentConfigValue, AppSettings, ApprovalDecision, DurableEvent, EphemeralDelta,
    ProjectAddParams, ProviderKind, ThreadCreateParams, ThreadStatus, TurnFailureClass, TurnStatus,
    UserInputAction,
};
use serde_json::{Value, json};

const AGENT_ID: &str = "codex-acp";
const FAKE_SERVER: &str = include_str!("fixtures/fake_codex_app_server.py");

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

async fn collect_until<F>(
    rx: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
    predicate: F,
) -> Vec<ThreadBroadcastItem>
where
    F: Fn(&DurableEvent) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut items = Vec::new();
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(item)) => {
                let is_match =
                    matches!(&item, ThreadBroadcastItem::Durable(rec) if predicate(&rec.event));
                items.push(item);
                if is_match {
                    return items;
                }
            }
            Ok(Err(err)) => panic!("broadcast error: {err}"),
            Err(_) => panic!("timed out waiting for expected DurableEvent; got {items:#?}"),
        }
    }
}

async fn wait_for_event<F>(
    rx: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
    predicate: F,
) -> DurableEvent
where
    F: Fn(&DurableEvent) -> bool,
{
    let items = collect_until(rx, &predicate).await;
    match items.into_iter().last() {
        Some(ThreadBroadcastItem::Durable(rec)) => rec.event,
        _ => panic!("expected a durable event"),
    }
}

fn durable_events(items: &[ThreadBroadcastItem]) -> Vec<&DurableEvent> {
    items
        .iter()
        .filter_map(|item| match item {
            ThreadBroadcastItem::Durable(rec) => Some(&rec.event),
            ThreadBroadcastItem::Delta(_) => None,
        })
        .collect()
}

fn completed_texts<'a>(events: &[&'a DurableEvent]) -> Vec<&'a str> {
    events
        .iter()
        .filter_map(|event| match event {
            DurableEvent::MessageCompleted { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn is_turn_end(event: &DurableEvent) -> bool {
    matches!(
        event,
        DurableEvent::TurnCompleted { .. }
            | DurableEvent::TurnInterrupted { .. }
            | DurableEvent::TurnFailed { .. }
    )
}

/// Requests the driver sent to the fake server, in order.
fn sent_requests(bin_dir: &Path) -> Vec<Value> {
    let log = match std::fs::read_to_string(bin_dir.join("requests.jsonl")) {
        Ok(log) => log,
        Err(_) => String::new(),
    };
    log.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn requests_named<'a>(requests: &'a [Value], method: &str) -> Vec<&'a Value> {
    requests
        .iter()
        .filter(|request| request.get("method").and_then(Value::as_str) == Some(method))
        .collect()
}

struct Fixture {
    _data_dir: tempfile::TempDir,
    _proj_dir: tempfile::TempDir,
    bin_dir: tempfile::TempDir,
    store: CoreStore,
    manager: Arc<AgentManager>,
    thread_id: String,
    project_root: PathBuf,
}

async fn setup() -> Fixture {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let bin_dir = ok_or_panic(tempfile::tempdir(), "bin tempdir");
    let codex = bin_dir.path().join("codex");
    ok_or_panic(std::fs::write(&codex, FAKE_SERVER), "write fake codex");
    ok_or_panic(
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)),
        "chmod fake codex",
    );

    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);
    let env_resolver = EnvResolver::new(
        data_dir.path().to_path_buf(),
        AppSettings::default().acp_agents,
    );
    let manager = AgentManager::new(store.clone(), env_resolver, None);
    // Pointing the Codex agent at the `codex` CLI selects the app-server driver.
    manager.set_agent_override(AGENT_ID, codex.to_string_lossy().into_owned(), Vec::new());

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("CodexRepo".to_string()),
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
                    title: Some("Codex Test".to_string()),
                    provider: None,
                    provider_agent_id: Some(AGENT_ID.to_string()),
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
                AGENT_ID,
            )
            .await,
        "create_thread",
    );
    assert_eq!(thread.provider, ProviderKind::Acp);
    Fixture {
        project_root: proj_dir.path().to_path_buf(),
        _data_dir: data_dir,
        _proj_dir: proj_dir,
        bin_dir,
        store,
        manager,
        thread_id: thread.id,
    }
}

impl Fixture {
    async fn send(&self, text: &str) {
        self.send_with(text, None, Vec::new()).await;
    }

    async fn send_with(
        &self,
        text: &str,
        model: Option<&str>,
        config_values: Vec<AgentConfigValue>,
    ) {
        ok_or_panic(
            self.manager
                .send_turn(
                    &self.thread_id,
                    text.to_string(),
                    Vec::new(),
                    model.map(str::to_string),
                    config_values,
                    None,
                    None,
                    None,
                )
                .await,
            "send_turn",
        );
    }

    async fn thread_status(&self) -> ThreadStatus {
        ok_or_panic(self.store.get_thread(&self.thread_id).await, "get_thread").status
    }
}

#[tokio::test]
async fn codex_streams_reasoning_and_text_and_resumes_its_thread() {
    let fx = setup().await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send_with(
        "hello codex",
        Some("gpt-fake"),
        vec![AgentConfigValue {
            config_id: "reasoning_effort".to_string(),
            value: "high".to_string(),
        }],
    )
    .await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(events.iter().any(|event| matches!(
        event,
        DurableEvent::ThinkingCompleted { text, .. } if text == "Thinking hard"
    )));
    assert_eq!(completed_texts(&events), vec!["fake-codex: hello codex"]);
    let Some(DurableEvent::MessageCompleted { message_id, .. }) = events
        .iter()
        .find(|event| matches!(event, DurableEvent::MessageCompleted { .. }))
        .copied()
    else {
        panic!("no MessageCompleted: {events:#?}");
    };
    // Streamed chunks and the final message share an id so the UI swaps one for the other.
    let delta_ids: Vec<&str> = items
        .iter()
        .filter_map(|item| match item {
            ThreadBroadcastItem::Delta(EphemeralDelta::TextDelta { message_id, .. }) => {
                Some(message_id.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(delta_ids.len(), 2);
    assert!(delta_ids.iter().all(|id| *id == message_id.as_str()));
    assert!(events.iter().any(|event| matches!(
        event,
        DurableEvent::ContextUsage {
            used: 321,
            size: 200_000,
            ..
        }
    )));
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(thread.status, ThreadStatus::Idle);
    assert_eq!(thread.latest_turn_status, Some(TurnStatus::Completed));
    assert_eq!(thread.provider_session_id.as_deref(), Some("thr-fake-1"));

    let requests = sent_requests(fx.bin_dir.path());
    let starts = requests_named(&requests, "thread/start");
    let Some(start) = starts.first() else {
        panic!("no thread/start: {requests:#?}");
    };
    assert_eq!(
        start.pointer("/params/approvalPolicy"),
        Some(&json!("on-request"))
    );
    assert_eq!(
        start.pointer("/params/sandbox"),
        Some(&json!("workspace-write"))
    );
    assert_eq!(start.pointer("/params/model"), Some(&json!("gpt-fake")));
    let canonical = |path: &Path| match path.canonicalize() {
        Ok(path) => path,
        Err(_) => path.to_path_buf(),
    };
    assert_eq!(
        start
            .pointer("/params/cwd")
            .and_then(Value::as_str)
            .map(|cwd| canonical(Path::new(cwd))),
        Some(canonical(&fx.project_root))
    );
    let turns = requests_named(&requests, "turn/start");
    let Some(turn) = turns.first() else {
        panic!("no turn/start: {requests:#?}");
    };
    assert_eq!(turn.pointer("/params/effort"), Some(&json!("high")));
    assert_eq!(turn.pointer("/params/model"), Some(&json!("gpt-fake")));
    assert_eq!(
        turn.pointer("/params/input/0/text"),
        Some(&json!("hello codex"))
    );

    // After the process goes away, the next turn resumes the same Codex thread.
    fx.manager.evict_session(&fx.thread_id).await;
    fx.send("again").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    assert_eq!(
        completed_texts(&durable_events(&items)),
        vec!["fake-codex: again"]
    );
    let requests = sent_requests(fx.bin_dir.path());
    let resumes = requests_named(&requests, "thread/resume");
    assert_eq!(
        resumes.first().and_then(|r| r.pointer("/params/threadId")),
        Some(&json!("thr-fake-1"))
    );
    assert_eq!(requests_named(&requests, "thread/start").len(), 1);
}

#[tokio::test]
async fn codex_starts_a_new_thread_when_its_old_one_is_gone() {
    let fx = setup().await;
    ok_or_panic(
        fx.store
            .update_thread_provider_session_id(&fx.thread_id, "thr-deleted")
            .await,
        "set session id",
    );
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("hi").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    assert!(matches!(
        durable_events(&items).last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(thread.provider_session_id.as_deref(), Some("thr-fake-1"));
}

async fn wait_for_permission(
    rx: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
) -> (String, String, Option<String>) {
    match wait_for_event(rx, |event| {
        matches!(event, DurableEvent::PermissionRequested { .. })
    })
    .await
    {
        DurableEvent::PermissionRequested {
            approval_id,
            tool_name,
            rule_candidate,
            ..
        } => (
            approval_id,
            tool_name,
            rule_candidate.map(|candidate| candidate.pattern),
        ),
        other => panic!("unexpected event {other:?}"),
    }
}

#[tokio::test]
async fn codex_approvals_go_through_cards_and_answer_codex() {
    let fx = setup().await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("cmd:cargo test").await;
    let (approval_id, tool_name, pattern) = wait_for_permission(&mut sub.live_rx).await;
    assert_eq!(tool_name, "execute");
    assert_eq!(pattern.as_deref(), Some("cargo test"));
    assert_eq!(fx.thread_status().await, ThreadStatus::WaitingApproval);
    ok_or_panic(
        fx.manager
            .respond_approval(&approval_id, ApprovalDecision::AllowOnce)
            .await,
        "allow",
    );
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert_eq!(completed_texts(&events), vec!["decision:accept"]);
    assert!(events.iter().any(|event| matches!(
        event,
        DurableEvent::ToolCallFinished { status, output: Some(output), .. }
            if status == "completed" && output == "ran ok\n"
    )));

    fx.send("cmd:rm -rf build").await;
    let (approval_id, _, _) = wait_for_permission(&mut sub.live_rx).await;
    ok_or_panic(
        fx.manager
            .respond_approval(&approval_id, ApprovalDecision::Deny)
            .await,
        "deny",
    );
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert_eq!(completed_texts(&events), vec!["decision:decline"]);
    assert!(events.iter().any(|event| matches!(
        event,
        DurableEvent::ToolCallFinished { status, .. } if status == "failed"
    )));

    // File edits carry the paths from the item that asked.
    let target = fx.project_root.join("src.rs");
    fx.send(&format!("edit:{}", target.display())).await;
    let (approval_id, tool_name, _) = wait_for_permission(&mut sub.live_rx).await;
    assert_eq!(tool_name, "edit");
    ok_or_panic(
        fx.manager
            .respond_approval(&approval_id, ApprovalDecision::AllowOnce)
            .await,
        "allow edit",
    );
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    assert_eq!(
        completed_texts(&durable_events(&items)),
        vec!["decision:accept"]
    );
    assert_eq!(fx.thread_status().await, ThreadStatus::Idle);
}

#[tokio::test]
async fn codex_questions_become_forms() {
    let fx = setup().await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("ask").await;
    let request_id = match wait_for_event(&mut sub.live_rx, |event| {
        matches!(event, DurableEvent::UserInputRequested { .. })
    })
    .await
    {
        DurableEvent::UserInputRequested {
            request_id,
            message,
            requested_schema,
            ..
        } => {
            assert_eq!(message, "Pick a color");
            assert_eq!(
                requested_schema.pointer("/properties/color/oneOf/1/const"),
                Some(&json!("Blue"))
            );
            request_id
        }
        other => panic!("unexpected event {other:?}"),
    };
    assert_eq!(fx.thread_status().await, ThreadStatus::WaitingApproval);
    ok_or_panic(
        fx.manager
            .respond_user_input(
                &fx.thread_id,
                &request_id,
                UserInputAction::Accept,
                Some(json!({ "color": "Blue" })),
            )
            .await,
        "answer",
    );
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    assert_eq!(
        completed_texts(&durable_events(&items)),
        vec!["picked:Blue"]
    );
}

#[tokio::test]
async fn codex_steers_running_turns_and_interrupts() {
    let fx = setup().await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("wait_steer").await;
    wait_for_event(&mut sub.live_rx, |event| {
        matches!(event, DurableEvent::ThinkingCompleted { .. })
    })
    .await;
    let running_turn_id =
        ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread").latest_turn_id;
    let steered = ok_or_panic(
        fx.manager
            .steer(
                &fx.thread_id,
                NewQueuedMessage {
                    text: "go left".to_string(),
                    ..NewQueuedMessage::default()
                },
            )
            .await,
        "steer",
    );
    assert!(steered.queued.is_none());
    assert_eq!(steered.turn.map(|turn| turn.id), running_turn_id);
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(events.iter().any(|event| matches!(
        event,
        DurableEvent::UserMessage { text, turn_id, .. }
            if text == "go left" && Some(turn_id) == running_turn_id.as_ref()
    )));
    assert_eq!(completed_texts(&events), vec!["steered:go left"]);

    fx.send("hang").await;
    wait_for_event(&mut sub.live_rx, |event| {
        matches!(event, DurableEvent::ThinkingCompleted { .. })
    })
    .await;
    assert!(ok_or_panic(
        fx.manager.interrupt_turn(&fx.thread_id).await,
        "interrupt"
    ));
    let event = wait_for_event(&mut sub.live_rx, is_turn_end).await;
    assert!(matches!(event, DurableEvent::TurnInterrupted { .. }));
    let requests = sent_requests(fx.bin_dir.path());
    assert_eq!(
        requests_named(&requests, "turn/interrupt")
            .first()
            .and_then(|r| r.pointer("/params/turnId")),
        Some(&json!("turn-2"))
    );
}

#[tokio::test]
async fn codex_usage_limits_and_plans() {
    let fx = setup().await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("limit").await;
    match wait_for_event(&mut sub.live_rx, is_turn_end).await {
        DurableEvent::TurnFailed { failure_class, .. } => {
            assert_eq!(failure_class, Some(TurnFailureClass::UsageLimit));
        }
        other => panic!("expected TurnFailed, got {other:?}"),
    }

    fx.send("plan").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(events.iter().any(|event| matches!(
        event,
        DurableEvent::PlanUpdated { entries, .. }
            if entries.len() == 2
                && entries.first().is_some_and(|e| e.status == "completed")
                && entries.get(1).is_some_and(|e| e.status == "in_progress")
    )));
}

#[tokio::test]
async fn codex_probe_and_commit_messages_use_the_app_server() {
    let fx = setup().await;
    let probe = ok_or_panic(fx.manager.probe(AGENT_ID, true).await, "probe");
    assert_eq!(probe.error, None);
    assert_eq!(probe.auth_state, AgentAuthState::Authenticated);
    assert_eq!(
        probe.account.as_ref().and_then(|a| a.email.as_deref()),
        Some("dev@example.com")
    );
    let effort = probe
        .config_options
        .iter()
        .find(|option| option.category.as_deref() == Some("thought_level"));
    assert_eq!(
        effort.and_then(|option| option.current_value.as_deref()),
        Some("medium")
    );
    assert!(probe.model_config_options.contains_key("gpt-fake"));

    let message = ok_or_panic(
        fx.manager
            .generate_commit_message(
                AGENT_ID,
                None,
                &[],
                &fx.project_root,
                "describe the diff",
                &Default::default(),
            )
            .await,
        "commit message",
    );
    assert_eq!(message.subject, "Fix things");
    let requests = sent_requests(fx.bin_dir.path());
    let threads = requests_named(&requests, "thread/start");
    assert!(threads.iter().any(|thread| {
        thread.pointer("/params/ephemeral") == Some(&json!(true))
            && thread.pointer("/params/sandbox") == Some(&json!("read-only"))
    }));
    assert!(requests_named(&requests, "turn/start").iter().any(|turn| {
        turn.pointer("/params/effort") == Some(&json!("low"))
            && turn.pointer("/params/outputSchema").is_some()
    }));
}

/// Runs one short turn on the real `codex` CLI from `PATH` (needs a signed-in Codex):
/// `cargo test -p kingscode-agents --test codex_integration -- --ignored`.
#[tokio::test]
#[ignore = "talks to the real Codex service"]
async fn codex_live_turn() {
    let fx = setup().await;
    fx.manager
        .set_agent_override(AGENT_ID, "codex".to_string(), Vec::new());
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send_with(
        "Reply with exactly the word: pong",
        None,
        vec![AgentConfigValue {
            config_id: "reasoning_effort".to_string(),
            value: "low".to_string(),
        }],
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    let mut events = Vec::new();
    loop {
        match tokio::time::timeout_at(deadline, sub.live_rx.recv()).await {
            Ok(Ok(ThreadBroadcastItem::Durable(rec))) => {
                let done = is_turn_end(&rec.event);
                events.push(rec.event);
                if done {
                    break;
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(err)) => panic!("broadcast error: {err}"),
            Err(_) => panic!("timed out: {events:#?}"),
        }
    }
    println!("{events:#?}");
    let refs: Vec<&DurableEvent> = events.iter().collect();
    assert!(matches!(
        refs.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));
    assert!(
        completed_texts(&refs)
            .iter()
            .any(|text| text.to_ascii_lowercase().contains("pong"))
    );
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert!(thread.provider_session_id.is_some());
}
