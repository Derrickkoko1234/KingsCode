//! Integration tests for the native Claude Code session actor using `fake-claude-cli`.

use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kingscode_agents::network_retry::NetworkRetryPolicy;
use kingscode_agents::{
    AgentManager, CheckpointFuture, PostCheckpointOutcome, PreCheckpointOutcome, TurnCheckpointHook,
};
use kingscode_core::queue::NewQueuedMessage;
use kingscode_core::{CoreDb, CoreStore, ThreadBroadcastItem};
use kingscode_env::EnvResolver;
#[cfg(unix)]
use kingscode_protocol::ProjectUpdateParams;
use kingscode_protocol::{
    AgentAuthMethodKind, AgentAuthState, AgentConfigValue, AppSettings, ApprovalDecision,
    ApprovalRuleDecision, ApprovalRulesUpsertParams, ApprovalStatus, CheckpointFileSummary,
    ContextBreakdown, DurableEvent, EphemeralDelta, InteractionMode, PendingRequestKind,
    ProjectAddParams, ProviderKind, ProviderRetryStatus, RuntimeMode, ThreadCreateParams,
    ThreadStatus, TurnStatus, UserInputAction, UserInputStatus,
};
use kingscode_test_fixtures::fake_claude_cli_bin_path;
use parking_lot::Mutex;
use serde_json::{Value, json};

const AGENT_ID: &str = "claude-code";

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

/// Collects broadcast items until a durable event matches `predicate`; returns them all with
/// the matching event last.
async fn collect_until<F>(
    rx: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
    predicate: F,
) -> Vec<ThreadBroadcastItem>
where
    F: Fn(&DurableEvent) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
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

fn completed_text(event: &DurableEvent) -> Option<&str> {
    match event {
        DurableEvent::MessageCompleted { text, .. } => Some(text.as_str()),
        _ => None,
    }
}

fn is_turn_end(event: &DurableEvent) -> bool {
    matches!(
        event,
        DurableEvent::TurnCompleted { .. }
            | DurableEvent::TurnInterrupted { .. }
            | DurableEvent::TurnFailed { .. }
    )
}

struct Fixture {
    _data_dir: tempfile::TempDir,
    _proj_dir: tempfile::TempDir,
    store: CoreStore,
    manager: Arc<AgentManager>,
    project_id: String,
    thread_id: String,
}

async fn setup(hook: Option<Arc<dyn TurnCheckpointHook>>) -> Fixture {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);
    let env_resolver = EnvResolver::new(
        data_dir.path().to_path_buf(),
        AppSettings::default().acp_agents,
    );
    let mut manager = AgentManager::new(store.clone(), env_resolver, None);
    if let Some(hook) = hook {
        manager = manager.with_checkpoint_hook(hook);
    }
    let fake_bin = ok_or_panic(fake_claude_cli_bin_path(), "build fake-claude-cli");
    manager.set_agent_override(
        AGENT_ID,
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("ClaudeRepo".to_string()),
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
                    title: Some("Claude Test".to_string()),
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
    assert_eq!(thread.provider, ProviderKind::ClaudeCode);
    Fixture {
        _data_dir: data_dir,
        _proj_dir: proj_dir,
        store,
        manager,
        project_id: project.id,
        thread_id: thread.id,
    }
}

impl Fixture {
    async fn send(&self, text: &str) {
        self.send_full(text, None, None, None, Vec::new()).await;
    }

    async fn send_full(
        &self,
        text: &str,
        provider_text: Option<&str>,
        context_json: Option<Value>,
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
                    provider_text.map(str::to_string),
                    context_json,
                )
                .await,
            "send_turn",
        );
    }

    /// Sends `report_args` and returns the fake CLI's parsed report.
    async fn report_args(
        &self,
        rx: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
        model: Option<&str>,
        config_values: Vec<AgentConfigValue>,
    ) -> Value {
        self.send_full("report_args", None, None, model, config_values)
            .await;
        let items = collect_until(rx, is_turn_end).await;
        let events = durable_events(&items);
        assert!(matches!(
            events.last(),
            Some(DurableEvent::TurnCompleted { .. })
        ));
        let Some(text) = events.iter().find_map(|ev| completed_text(ev)) else {
            panic!("report_args produced no message: {events:#?}");
        };
        ok_or_panic(serde_json::from_str(text), "parse report")
    }

    async fn session_id(&self) -> Option<String> {
        ok_or_panic(self.store.get_thread(&self.thread_id).await, "get_thread").provider_session_id
    }
}

#[tokio::test]
async fn claude_streams_thinking_and_text_persists_session_and_survives_drift() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("hello claude").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    // The `--replay-user-messages` echo must not add a second user message.
    let user_messages = events
        .iter()
        .filter(|ev| matches!(ev, DurableEvent::UserMessage { .. }))
        .count();
    assert_eq!(user_messages, 1);
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::ThinkingCompleted { text, .. } if text == "Analyzing request..."
    )));
    let Some(DurableEvent::MessageCompleted {
        message_id: final_id,
        text,
        ..
    }) = events
        .iter()
        .find(|ev| matches!(ev, DurableEvent::MessageCompleted { .. }))
        .copied()
    else {
        panic!("no MessageCompleted: {events:#?}");
    };
    assert_eq!(text, "fake-claude: hello claude");
    // Streamed deltas and the final message share an id so the UI swaps buffer for text.
    let delta_ids: Vec<&str> = items
        .iter()
        .filter_map(|item| match item {
            ThreadBroadcastItem::Delta(EphemeralDelta::TextDelta { message_id, .. }) => {
                Some(message_id.as_str())
            }
            _ => None,
        })
        .collect();
    assert!(!delta_ids.is_empty());
    assert!(delta_ids.iter().all(|id| *id == final_id.as_str()));
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::ContextUsage { used: 120, cost_usd: Some(cost), .. } if (*cost - 0.0042).abs() < 1e-9
    )));
    // `get_context_usage`: the system prompt, tools and skills (100) are the instructions, the
    // rest of the 120 the conversation; the autocompact buffer is reserved.
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            DurableEvent::ContextUsage {
                used: 120,
                breakdown: Some(ContextBreakdown {
                    instructions: 100,
                    conversation: 20,
                    reserved: 33_000,
                    estimated: false,
                }),
                ..
            }
        )),
        "{events:#?}"
    );
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    let first_sid = fx.session_id().await;
    assert!(
        first_sid
            .as_deref()
            .is_some_and(|sid| sid.starts_with("claude-sess-")),
        "unexpected session id {first_sid:?}"
    );
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(thread.status, ThreadStatus::Idle);
    assert_eq!(thread.latest_turn_status, Some(TurnStatus::Completed));

    // The same process serves the next turn with the expected launch flags.
    let report = fx.report_args(&mut sub.live_rx, None, Vec::new()).await;
    assert_eq!(report.get("resume"), Some(&Value::Null));
    assert_eq!(report.get("permission_mode"), Some(&json!("default")));
    assert_eq!(report.get("permission_prompt_tool"), Some(&json!("stdio")));
    assert_eq!(
        report.get("session_id").and_then(Value::as_str),
        first_sid.as_deref()
    );

    // Malformed NDJSON and unknown frame types are skipped.
    fx.send("trigger_malformed").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events
            .iter()
            .any(|ev| completed_text(ev) == Some("recovered"))
    );
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    // Unknown control requests get an error response instead of deadlocking the CLI.
    fx.send("trigger_unknown_control").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events
            .iter()
            .any(|ev| completed_text(ev) == Some("unknown_control_handled"))
    );
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    // An error result fails the turn and flags sign-in problems.
    fx.send("trigger_auth_required").await;
    let failed = wait_for_event(&mut sub.live_rx, is_turn_end).await;
    assert!(matches!(
        failed,
        DurableEvent::TurnFailed {
            auth_required: true,
            ..
        }
    ));

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_background_wake_opens_a_continuation_turn() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("trigger_background_wake").await;
    let first_items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let first_events = durable_events(&first_items);
    let first_turn_id = match first_events.iter().find_map(|event| match event {
        DurableEvent::TurnStarted { turn_id, .. } => Some(turn_id.clone()),
        _ => None,
    }) {
        Some(turn_id) => turn_id,
        None => panic!("first turn started"),
    };
    assert!(matches!(
        first_events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));
    assert_eq!(
        first_events
            .iter()
            .filter(|event| matches!(event, DurableEvent::UserMessage { .. }))
            .count(),
        1,
        "the user prompt is recorded once"
    );

    // The CLI wakes itself after the background command finishes. Its output is a new turn,
    // not part of the completed turn and not dropped.
    let wake_items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let wake_events = durable_events(&wake_items);
    let wake_turn_id = match wake_events.iter().find_map(|event| match event {
        DurableEvent::TurnStarted { turn_id, .. } => Some(turn_id.clone()),
        _ => None,
    }) {
        Some(turn_id) => turn_id,
        None => panic!("continuation turn started"),
    };
    assert_ne!(wake_turn_id, first_turn_id);
    assert!(
        wake_events.iter().any(|event| matches!(
            event,
            DurableEvent::ToolCallStarted { call_id, .. } if call_id == "toolu_bg_wake_check"
        )),
        "the wake turn's tool call is recorded: {wake_events:#?}"
    );
    assert!(
        wake_events.iter().any(|event| matches!(
            event,
            DurableEvent::ToolCallFinished { call_id, status, .. }
                if call_id == "toolu_bg_wake_check" && status == "completed"
        )),
        "the wake turn's tool result is recorded: {wake_events:#?}"
    );
    assert!(
        wake_events
            .iter()
            .any(|event| completed_text(event) == Some("woke after background task")),
        "the wake turn's answer is recorded: {wake_events:#?}"
    );
    assert!(
        !wake_events
            .iter()
            .any(|event| matches!(event, DurableEvent::UserMessage { .. })),
        "a CLI-started turn has no user prompt"
    );
    assert!(matches!(
        wake_events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    let turns = ok_or_panic(fx.store.list_turns(&fx.thread_id).await, "list_turns");
    let turn_ids: Vec<&str> = turns.iter().map(|turn| turn.id.as_str()).collect();
    assert_eq!(
        turn_ids,
        vec![first_turn_id.as_str(), wake_turn_id.as_str()]
    );
    assert_eq!(
        turns.last().map(|turn| turn.status),
        Some(TurnStatus::Completed)
    );
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(thread.status, ThreadStatus::Idle);
    assert_eq!(thread.latest_turn_status, Some(TurnStatus::Completed));

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_task_notification_clears_the_finished_background_task() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("trigger_background_notification_only").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let published: Vec<usize> = items
        .iter()
        .filter_map(|item| match item {
            ThreadBroadcastItem::Delta(EphemeralDelta::BackgroundTasksChanged {
                tasks, ..
            }) => Some(tasks.len()),
            _ => None,
        })
        .collect();
    assert_eq!(
        published,
        vec![1, 0],
        "the task is shown, then cleared by its notification"
    );

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_turn_end_closes_tool_calls_left_without_a_result() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("trigger_unfinished_tool").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events.iter().any(|event| matches!(
            event,
            DurableEvent::ToolCallFinished { call_id, status, .. }
                if call_id == "toolu_unfinished" && status == "interrupted"
        )),
        "the open call is closed before the turn ends: {events:#?}"
    );
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_output_after_a_plain_turn_does_not_open_a_continuation() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("trigger_stray_after_result").await;
    let first_items = collect_until(&mut sub.live_rx, is_turn_end).await;
    assert!(matches!(
        durable_events(&first_items).last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    // Without background work the stray frame is dropped, so the next prompt runs normally
    // instead of being rejected by a continuation turn that never ends.
    fx.send("hello again").await;
    let second_items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let second_events = durable_events(&second_items);
    assert!(
        !second_events
            .iter()
            .any(|event| completed_text(event) == Some("stray after result")),
        "stray output is not recorded: {second_events:#?}"
    );
    assert!(
        matches!(
            second_events.last(),
            Some(DurableEvent::TurnCompleted { .. })
        ),
        "the next prompt completes: {second_events:#?}"
    );

    let turns = ok_or_panic(fx.store.list_turns(&fx.thread_id).await, "list_turns");
    assert_eq!(turns.len(), 2, "no continuation turn was opened");

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_foreground_subagent_does_not_leak_wake_pending() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("trigger_foreground_subagent_with_stray").await;
    let first_items = collect_until(&mut sub.live_rx, is_turn_end).await;
    assert!(matches!(
        durable_events(&first_items).last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    // Give any stray post-result frame time to arrive, then confirm the thread stays idle and
    // accepts immediate feedback as turn #2 rather than opening a stuck continuation turn.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(thread.status, ThreadStatus::Idle);

    fx.send("feedback after foreground subagent").await;
    let second_items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let second_events = durable_events(&second_items);
    assert!(matches!(
        second_events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    let turns = ok_or_panic(fx.store.list_turns(&fx.thread_id).await, "list_turns");
    assert_eq!(turns.len(), 2, "no spurious continuation turn was opened");

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_background_subagent_frames_do_not_open_stuck_continuation_turn() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("trigger_background_subagent_frames_while_idle")
        .await;
    let first_items = collect_until(&mut sub.live_rx, is_turn_end).await;
    assert!(matches!(
        durable_events(&first_items).last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    // Wait until the background subagent clears from the live set.
    let cleared = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match sub.live_rx.recv().await {
                Ok(ThreadBroadcastItem::Delta(EphemeralDelta::BackgroundTasksChanged {
                    tasks,
                    ..
                })) if tasks.is_empty() => return true,
                Ok(_) => continue,
                Err(_) => return false,
            }
        }
    })
    .await;
    assert_eq!(cleared, Ok(true), "background subagent cleared");

    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(
        thread.status,
        ThreadStatus::Idle,
        "subagent frames while idle must not leave the main thread stuck in Running"
    );

    // Follow-up feedback starts immediately as turn #2 instead of queueing/failing.
    fx.send("feedback after background subagent").await;
    let second_items = collect_until(&mut sub.live_rx, is_turn_end).await;
    assert!(matches!(
        durable_events(&second_items).last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    let turns = ok_or_panic(fx.store.list_turns(&fx.thread_id).await, "list_turns");
    assert_eq!(turns.len(), 2, "subagent frames did not open a main turn");

    fx.manager.shutdown_all().await;
}

async fn wait_for_permission(
    rx: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
) -> (
    String,
    Option<kingscode_protocol::ApprovalRuleCandidate>,
    String,
) {
    match wait_for_event(rx, |ev| {
        matches!(ev, DurableEvent::PermissionRequested { .. })
    })
    .await
    {
        DurableEvent::PermissionRequested {
            approval_id,
            rule_candidate,
            tool_name,
            ..
        } => (approval_id, rule_candidate, tool_name),
        other => panic!("unexpected event {other:?}"),
    }
}

#[tokio::test]
async fn claude_permissions_allow_deny_project_rule_and_git_always_asks() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    let prompt = "trigger_permission_cmd:cargo test";

    // Allow once.
    fx.send(prompt).await;
    let (approval_id, candidate, tool_name) = wait_for_permission(&mut sub.live_rx).await;
    assert_eq!(tool_name, "Bash");
    let candidate = match candidate {
        Some(candidate) => candidate,
        None => panic!("expected a rule candidate for a plain command"),
    };
    assert_eq!(candidate.tool_kind, "execute");
    assert_eq!(candidate.pattern, "cargo test");
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(thread.status, ThreadStatus::WaitingApproval);
    ok_or_panic(
        fx.manager
            .respond_approval(&approval_id, ApprovalDecision::AllowOnce)
            .await,
        "allow once",
    );
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events
            .iter()
            .any(|ev| completed_text(ev) == Some("permission_allowed"))
    );
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::ToolCallFinished { status, .. } if status == "completed"
    )));
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    // Deny.
    fx.send(prompt).await;
    let (approval_id, _, _) = wait_for_permission(&mut sub.live_rx).await;
    ok_or_panic(
        fx.manager
            .respond_approval(&approval_id, ApprovalDecision::Deny)
            .await,
        "deny",
    );
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events
            .iter()
            .any(|ev| completed_text(ev) == Some("permission_denied"))
    );
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::ToolCallFinished { status, .. } if status == "failed"
    )));

    // Always allow in project, then the same command is allowed without asking.
    fx.send(prompt).await;
    let (approval_id, _, _) = wait_for_permission(&mut sub.live_rx).await;
    ok_or_panic(
        fx.manager
            .respond_approval(&approval_id, ApprovalDecision::AllowProject)
            .await,
        "allow project",
    );
    collect_until(&mut sub.live_rx, is_turn_end).await;
    fx.send(prompt).await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, DurableEvent::PermissionRequested { .. })),
        "rule-approved request should still record PermissionRequested: {events:#?}"
    );
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            DurableEvent::PermissionResolved {
                status: ApprovalStatus::Approved,
                decision: Some(ApprovalDecision::AllowOnce),
                ..
            }
        )),
        "rule-approved request should record PermissionResolved(AllowOnce): {events:#?}"
    );
    let pending = ok_or_panic(
        fx.store.list_pending_approvals(Some(&fx.thread_id)).await,
        "list pending",
    );
    assert!(pending.is_empty());
    assert!(
        events
            .iter()
            .any(|ev| completed_text(ev) == Some("permission_allowed"))
    );

    // A wildcard edit rule never covers `.git`: the user is still asked.
    ok_or_panic(
        fx.store
            .upsert_approval_rule(&ApprovalRulesUpsertParams {
                project_id: Some(fx.project_id.clone()),
                provider_agent_id: AGENT_ID.to_string(),
                tool_kind: "edit".to_string(),
                pattern: "**".to_string(),
                decision: ApprovalRuleDecision::Allow,
            })
            .await,
        "upsert wildcard rule",
    );
    fx.send("trigger_permission_git").await;
    let (approval_id, candidate, tool_name) = wait_for_permission(&mut sub.live_rx).await;
    assert_eq!(tool_name, "Edit");
    assert_eq!(candidate, None);
    ok_or_panic(
        fx.manager
            .respond_approval(&approval_id, ApprovalDecision::Deny)
            .await,
        "deny git edit",
    );
    collect_until(&mut sub.live_rx, is_turn_end).await;

    fx.manager.shutdown_all().await;
}

fn follow_up(text: &str) -> NewQueuedMessage {
    NewQueuedMessage {
        text: text.to_string(),
        ..NewQueuedMessage::default()
    }
}

#[tokio::test]
async fn claude_native_steer_and_interrupts() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    // Steering goes straight into the running turn instead of interrupting it.
    fx.send("trigger_mid_turn").await;
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    let running_turn_id = thread.latest_turn_id.clone();
    let steered = ok_or_panic(
        fx.manager
            .steer(&fx.thread_id, follow_up("steered text"))
            .await,
        "steer",
    );
    assert!(steered.queued.is_none());
    assert_eq!(steered.turn.map(|turn| turn.id), running_turn_id);
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::UserMessage { text, turn_id, .. }
            if text == "steered text" && Some(turn_id) == running_turn_id.as_ref()
    )));
    assert!(
        events
            .iter()
            .any(|ev| completed_text(ev) == Some("mid_turn_ok:steered text"))
    );
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));
    let queue = ok_or_panic(fx.store.list_queued_messages(&fx.thread_id).await, "queue");
    assert!(queue.is_empty());

    // Interrupting while a permission is pending cancels the approval first.
    fx.send("trigger_permission_cmd:ls").await;
    let (approval_id, _, _) = wait_for_permission(&mut sub.live_rx).await;
    assert!(ok_or_panic(
        fx.manager.interrupt_turn(&fx.thread_id).await,
        "interrupt"
    ));
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    let resolved_at = events.iter().position(|ev| {
        matches!(ev, DurableEvent::PermissionResolved { status: ApprovalStatus::Cancelled, approval_id: id, .. } if *id == approval_id)
    });
    assert!(resolved_at.is_some(), "approval not cancelled: {events:#?}");
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnInterrupted { .. })
    ));
    let approval = ok_or_panic(fx.store.get_approval(&approval_id).await, "get_approval");
    assert_eq!(approval.status, ApprovalStatus::Cancelled);

    // Interrupting a streaming turn flushes the partial thinking and ends it interrupted.
    fx.send("trigger_slow").await;
    collect_until(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::ThinkingCompleted { .. })
    })
    .await;
    assert!(ok_or_panic(
        fx.manager.interrupt_turn(&fx.thread_id).await,
        "interrupt slow"
    ));
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events
            .iter()
            .any(|ev| completed_text(ev) == Some("working..."))
    );
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnInterrupted { .. })
    ));
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(thread.status, ThreadStatus::Idle);

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_rollback_note_fork_session_provider_text_and_model_respawn() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("hello").await;
    collect_until(&mut sub.live_rx, is_turn_end).await;
    let original_sid = match fx.session_id().await {
        Some(sid) => sid,
        None => panic!("no session id after first turn"),
    };

    // What `turn.rollback` leaves behind: no live session, a note and a fork request.
    fx.manager.evict_session(&fx.thread_id).await;
    let note = "Conversation was rewound to after turn 0; workspace files were left unchanged.";
    ok_or_panic(
        fx.store
            .set_thread_rollback_state(&fx.thread_id, Some(note), true)
            .await,
        "set rollback state",
    );
    fx.send("after rollback").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::UserMessage { text, .. } if text == "after rollback"
    )));
    let expected = format!("fake-claude: [System note: {note}]\n\nafter rollback");
    assert!(
        events
            .iter()
            .any(|ev| completed_text(ev) == Some(expected.as_str())),
        "note missing from prompt: {events:#?}"
    );

    let report = fx.report_args(&mut sub.live_rx, None, Vec::new()).await;
    assert_eq!(report.get("resume"), Some(&json!(original_sid)));
    assert_eq!(report.get("fork_session"), Some(&json!(true)));
    let forked_sid = match fx.session_id().await {
        Some(sid) => sid,
        None => panic!("no session id after fork"),
    };
    assert!(forked_sid.starts_with(&format!("forked-{original_sid}-")));
    // The note is consumed by one turn only.
    let (note_after, fork_after) = ok_or_panic(
        fx.store.take_thread_rollback_state(&fx.thread_id).await,
        "take rollback state",
    );
    assert_eq!((note_after, fork_after), (None, false));

    // The agent gets `provider_text`; the timeline keeps the clean text and its context.
    let context = json!({ "diffComments": [{ "path": "src/lib.rs", "line": 3 }] });
    fx.send_full(
        "visible text",
        Some("expanded prompt"),
        Some(context.clone()),
        None,
        Vec::new(),
    )
    .await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::UserMessage { text, context_json: Some(ctx), .. }
            if text == "visible text" && *ctx == context
    )));
    assert!(
        events
            .iter()
            .any(|ev| completed_text(ev) == Some("fake-claude: expanded prompt"))
    );

    // Changing model or effort restarts the CLI on the same (forked) session.
    let report = fx
        .report_args(
            &mut sub.live_rx,
            Some("sonnet"),
            vec![AgentConfigValue {
                config_id: "effort".to_string(),
                value: "high".to_string(),
            }],
        )
        .await;
    assert_eq!(report.get("model"), Some(&json!("sonnet")));
    assert_eq!(report.get("effort"), Some(&json!("high")));
    assert_eq!(report.get("resume"), Some(&json!(forked_sid)));
    assert_eq!(report.get("fork_session"), Some(&json!(false)));

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_probe_reports_models_effort_commands_account_and_logout() {
    let fx = setup(None).await;
    let fake_bin = ok_or_panic(fake_claude_cli_bin_path(), "fake bin")
        .to_string_lossy()
        .into_owned();
    let probe = ok_or_panic(fx.manager.probe(AGENT_ID, true).await, "probe");
    assert_eq!(probe.error, None);
    assert_eq!(probe.agent_version.as_deref(), Some("2.1.332"));
    assert_eq!(probe.auth_state, AgentAuthState::Authenticated);
    let account = probe.account.as_ref().map(|a| {
        (
            a.label.as_str(),
            a.organization.as_deref(),
            a.plan.as_deref(),
        )
    });
    assert_eq!(
        account,
        Some(("dev@kingscode.test", Some("KingsCode Test"), Some("max")))
    );
    let option_ids: Vec<&str> = probe.config_options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(option_ids, ["model", "effort"]);
    let models: Vec<&str> = probe
        .config_options
        .iter()
        .take(1)
        .flat_map(|o| o.choices.iter().map(|c| c.value.as_str()))
        .collect();
    assert_eq!(models, ["default", "sonnet"]);
    let efforts: Vec<&str> = probe
        .config_options
        .iter()
        .skip(1)
        .flat_map(|o| o.choices.iter().map(|c| c.value.as_str()))
        .collect();
    assert_eq!(efforts, ["low", "medium", "high", "xhigh", "max"]);
    let commands: Vec<(&str, Option<&str>)> = probe
        .slash_commands
        .iter()
        .map(|c| (c.name.as_str(), c.input_hint.as_deref()))
        .collect();
    assert_eq!(
        commands,
        [("review", None), ("compact", Some("[instructions]"))]
    );
    let methods: Vec<(&str, AgentAuthMethodKind, &str, Vec<&str>)> = probe
        .auth_methods
        .iter()
        .map(|m| {
            (
                m.id.as_str(),
                m.kind,
                m.command.as_str(),
                m.args.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        methods,
        [(
            "claude-auth-login",
            AgentAuthMethodKind::Terminal,
            fake_bin.as_str(),
            vec!["auth", "login"]
        )]
    );
    assert!(probe.can_logout);

    let after_logout = ok_or_panic(fx.manager.logout(AGENT_ID).await, "logout");
    assert_eq!(after_logout.error, None);
    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_probe_waits_for_a_slow_cold_start() {
    let fx = setup(None).await;
    let fake_bin = ok_or_panic(fake_claude_cli_bin_path(), "fake bin");
    // Just past the old 8 s limit, as seen on Windows with antivirus scanning the CLI.
    fx.manager.set_agent_override(
        AGENT_ID,
        fake_bin.to_string_lossy().into_owned(),
        vec!["--fake-startup-delay-ms".to_string(), "9000".to_string()],
    );
    let probe = ok_or_panic(fx.manager.probe(AGENT_ID, true).await, "probe");
    assert_eq!(probe.error, None);
    assert_eq!(probe.agent_version.as_deref(), Some("2.1.332"));
    let option_ids: Vec<&str> = probe.config_options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(option_ids, ["model", "effort"]);
    fx.manager.shutdown_all().await;
}

/// Records hook calls and returns fixed checkpoint outcomes.
#[derive(Default)]
struct RecordingHook {
    calls: Mutex<Vec<String>>,
}

const PRE_SHA: &str = "1111111111111111111111111111111111111111";
const POST_SHA: &str = "2222222222222222222222222222222222222222";

impl TurnCheckpointHook for RecordingHook {
    fn before_turn(
        &self,
        _thread_id: String,
        turn_id: String,
        _cwd: PathBuf,
    ) -> CheckpointFuture<PreCheckpointOutcome> {
        self.calls.lock().push(format!("pre:{turn_id}"));
        Box::pin(async move {
            Some(PreCheckpointOutcome {
                head_sha: None,
                pre_commit_sha: Some(PRE_SHA.to_string()),
                pre_index_sha: None,
                pre_ref: Some(format!("refs/kingscode/checkpoints/t/{turn_id}/pre")),
                status: "captured".to_string(),
                warning: None,
            })
        })
    }

    fn after_turn(
        &self,
        _thread_id: String,
        turn_id: String,
        _cwd: PathBuf,
        pre_commit_sha: Option<String>,
    ) -> CheckpointFuture<PostCheckpointOutcome> {
        self.calls.lock().push(format!(
            "post:{turn_id}:{}",
            pre_commit_sha.is_some_and(|sha| sha == PRE_SHA)
        ));
        Box::pin(async move {
            Some(PostCheckpointOutcome {
                post_commit_sha: Some(POST_SHA.to_string()),
                post_ref: None,
                files: vec![CheckpointFileSummary {
                    path: "a.txt".to_string(),
                    kind: "modified".to_string(),
                    additions: 1,
                    deletions: 1,
                }],
                status: "captured".to_string(),
                warning: None,
            })
        })
    }
}

#[tokio::test]
async fn claude_turn_runs_checkpoint_hooks_before_reporting_the_end() {
    let hook = Arc::new(RecordingHook::default());
    let fx = setup(Some(hook.clone())).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("checkpointed").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    let stages: Vec<&str> = events
        .iter()
        .filter_map(|ev| match ev {
            DurableEvent::CheckpointCaptured { stage, .. } => Some(stage.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(stages, ["pre", "post"]);
    // The post-turn checkpoint is stored before the turn is reported finished.
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    let Some(turn_id) = thread.latest_turn_id else {
        panic!("no turn");
    };
    let turn = match ok_or_panic(fx.store.get_turn(&turn_id).await, "get_turn") {
        Some(turn) => turn,
        None => panic!("turn missing"),
    };
    assert_eq!(turn.pre_turn_commit_sha.as_deref(), Some(PRE_SHA));
    assert_eq!(turn.post_turn_commit_sha.as_deref(), Some(POST_SHA));
    assert_eq!(turn.checkpoint_files.len(), 1);
    assert_eq!(
        hook.calls.lock().clone(),
        vec![format!("pre:{turn_id}"), format!("post:{turn_id}:true")]
    );
    fx.manager.shutdown_all().await;
}

/// Points the manager at a shell wrapper that records the CLI arguments and its own pid
/// (kept by `exec`) before running `fake-claude-cli`. Returns `(args file, pid file)`.
#[cfg(unix)]
fn install_recording_wrapper(fx: &Fixture, dir: &std::path::Path) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let fake_bin = ok_or_panic(fake_claude_cli_bin_path(), "build fake-claude-cli");
    let args_file = dir.join("args.txt");
    let pid_file = dir.join("pid.txt");
    let script = dir.join("claude-wrapper.sh");
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho $$ > '{}'\nexec '{}' \"$@\"\n",
        args_file.display(),
        pid_file.display(),
        fake_bin.display()
    );
    ok_or_panic(std::fs::write(&script, body), "write wrapper");
    ok_or_panic(
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)),
        "chmod wrapper",
    );
    fx.manager
        .set_agent_override(AGENT_ID, script.to_string_lossy().into_owned(), Vec::new());
    (args_file, pid_file)
}

/// H2 + M2: sessions load only user settings, and a CLI that dies while an approval is
/// pending leaves no approval row stuck in `pending`.
#[cfg(unix)]
#[tokio::test]
async fn claude_uses_user_settings_only_and_crash_cancels_pending_approvals() {
    let fx = setup(None).await;
    let wrapper_dir = ok_or_panic(tempfile::tempdir(), "wrapper tempdir");
    let (args_file, pid_file) = install_recording_wrapper(&fx, wrapper_dir.path());
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    fx.send("trigger_permission_cmd:ls").await;
    let (approval_id, _, _) = wait_for_permission(&mut sub.live_rx).await;
    let args = ok_or_panic(std::fs::read_to_string(&args_file), "read args");
    let lines: Vec<&str> = args.lines().collect();
    let position = lines.iter().position(|arg| *arg == "--setting-sources");
    assert_eq!(
        position.and_then(|index| lines.get(index + 1)).copied(),
        Some("user"),
        "{lines:?}"
    );

    let pid = ok_or_panic(std::fs::read_to_string(&pid_file), "read pid");
    let killed = ok_or_panic(
        std::process::Command::new("kill")
            .args(["-9", pid.trim()])
            .status(),
        "kill fake cli",
    );
    assert!(killed.success());
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(events.iter().any(|ev| matches!(
        ev,
        DurableEvent::PermissionResolved { status: ApprovalStatus::Cancelled, approval_id: id, decision: None, .. }
            if *id == approval_id
    )), "{events:#?}");
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnFailed { .. })
    ));
    let approval = ok_or_panic(fx.store.get_approval(&approval_id).await, "get_approval");
    assert_eq!(approval.status, ApprovalStatus::Cancelled);
    let pending = ok_or_panic(
        fx.store.list_pending_approvals(Some(&fx.thread_id)).await,
        "list pending",
    );
    assert!(pending.is_empty(), "{pending:?}");

    fx.manager.shutdown_all().await;
}

/// M3: a steer the session no longer accepts (no turn running in the CLI) is queued instead
/// of being recorded and dropped.
#[tokio::test]
async fn claude_rejected_mid_turn_input_falls_back_to_the_queue() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("first").await;
    collect_until(&mut sub.live_rx, is_turn_end).await;

    // The session is alive but idle while the stored status still says `running`, as in the
    // window right after the CLI's final result.
    ok_or_panic(
        fx.store
            .update_thread_status(&fx.thread_id, ThreadStatus::Running, None)
            .await,
        "mark running",
    );
    let result = ok_or_panic(
        fx.manager
            .steer(&fx.thread_id, follow_up("late steer"))
            .await,
        "steer",
    );
    let Some(queued) = result.queued else {
        panic!("rejected steer must be queued, got {result:?}");
    };
    assert_eq!(queued.text, "late steer");
    let queue = ok_or_panic(fx.store.list_queued_messages(&fx.thread_id).await, "queue");
    assert_eq!(queue.len(), 1);
    let replay = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "replay events",
    );
    assert!(
        !replay.initial.events.iter().any(|rec| matches!(
            &rec.event,
            DurableEvent::UserMessage { text, .. } if text == "late steer"
        )),
        "an undelivered steer must not be recorded as sent"
    );

    fx.manager.shutdown_all().await;
}

/// M4: while a rollback holds the thread, no turn can start and no second rollback begins.
#[tokio::test]
async fn claude_rollback_guard_blocks_turns_until_dropped() {
    let fx = setup(None).await;
    let guard = ok_or_panic(fx.manager.begin_rollback(&fx.thread_id), "begin rollback");
    assert!(matches!(
        fx.manager.begin_rollback(&fx.thread_id),
        Err(kingscode_agents::AgentError::ThreadBusy)
    ));
    let send = fx
        .manager
        .send_turn(
            &fx.thread_id,
            "blocked".to_string(),
            Vec::new(),
            None,
            Vec::new(),
            None,
            None,
            None,
        )
        .await;
    assert!(
        matches!(send, Err(kingscode_agents::AgentError::ThreadBusy)),
        "{send:?}"
    );
    for result in [
        fx.manager
            .queue_message(&fx.thread_id, follow_up("blocked"))
            .await,
        fx.manager.steer(&fx.thread_id, follow_up("blocked")).await,
    ] {
        assert!(
            matches!(result, Err(kingscode_agents::AgentError::ThreadBusy)),
            "{result:?}"
        );
    }
    drop(guard);

    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("after rollback").await;
    collect_until(&mut sub.live_rx, is_turn_end).await;
    fx.manager.shutdown_all().await;
}

/// Verifies per-project `trust_claude_settings` toggles `--setting-sources` between
/// `user` and `user,project,local` and that `evict_project_sessions` applies the change
/// to subsequent turns.
#[cfg(unix)]
#[tokio::test]
async fn claude_trust_claude_settings_controls_setting_sources_and_eviction() {
    let fx = setup(None).await;
    let wrapper_dir = ok_or_panic(tempfile::tempdir(), "wrapper tempdir");
    let (args_file, _pid_file) = install_recording_wrapper(&fx, wrapper_dir.path());
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    let read_setting_sources = || {
        let args = ok_or_panic(std::fs::read_to_string(&args_file), "read args");
        let lines: Vec<String> = args.lines().map(str::to_string).collect();
        let position = lines.iter().position(|arg| arg == "--setting-sources");
        position.and_then(|index| lines.get(index + 1).cloned())
    };

    // Untrusted by default -> user only.
    fx.send("first").await;
    collect_until(&mut sub.live_rx, is_turn_end).await;
    assert_eq!(read_setting_sources().as_deref(), Some("user"));

    // Enable trust + evict active project sessions -> next turn loads user,project,local.
    ok_or_panic(
        fx.store
            .update_project(ProjectUpdateParams {
                project_id: fx.project_id.clone(),
                name: None,
                setup_script: None,
                trust_claude_settings: Some(true),
                ..Default::default()
            })
            .await,
        "enable trust_claude_settings",
    );
    fx.manager.evict_project_sessions(&fx.project_id).await;
    fx.send("second").await;
    collect_until(&mut sub.live_rx, is_turn_end).await;
    assert_eq!(
        read_setting_sources().as_deref(),
        Some("user,project,local")
    );

    // Disable trust + evict again -> reverts to user only.
    ok_or_panic(
        fx.store
            .update_project(ProjectUpdateParams {
                project_id: fx.project_id.clone(),
                name: None,
                setup_script: None,
                trust_claude_settings: Some(false),
                ..Default::default()
            })
            .await,
        "disable trust_claude_settings",
    );
    fx.manager.evict_project_sessions(&fx.project_id).await;
    fx.send("third").await;
    collect_until(&mut sub.live_rx, is_turn_end).await;
    assert_eq!(read_setting_sources().as_deref(), Some("user"));

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_plan_mode_switches_permission_mode_and_intercepts_exit_plan_even_under_full_access()
{
    let fx = setup(None).await;
    ok_or_panic(
        fx.store
            .set_thread_runtime_mode(&fx.thread_id, RuntimeMode::FullAccess)
            .await,
        "set_thread_runtime_mode",
    );
    ok_or_panic(
        fx.store
            .set_thread_interaction_mode(&fx.thread_id, InteractionMode::Plan)
            .await,
        "set_thread_interaction_mode plan",
    );
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    // 1. Fresh Claude process enters plan permission mode and falls back to assistant text.
    fx.send("report_permission_mode").await;
    let items1 = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events1 = durable_events(&items1);
    assert!(events1.iter().any(|ev| matches!(
        ev,
        DurableEvent::MessageCompleted { text, .. } if text == "permission_mode=plan"
    )));
    assert!(events1.iter().any(|ev| matches!(
        ev,
        DurableEvent::ProposedPlan { markdown, .. } if markdown == "permission_mode=plan"
    )));

    // 2. ExitPlanMode in Plan mode under FullAccess captures ProposedPlan and denies without
    // interrupting the turn or creating a pending approval.
    fx.send("trigger_permission_exit_plan").await;
    let items2 = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events2 = durable_events(&items2);
    assert!(matches!(
        events2.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));
    assert!(events2.iter().any(|ev| matches!(
        ev,
        DurableEvent::ProposedPlan { markdown, .. }
            if markdown == "# Claude ExitPlanMode Plan\n1. Inspect\n2. Verify"
    )));
    assert!(events2.iter().any(|ev| matches!(
        ev,
        DurableEvent::MessageCompleted { text, .. } if text == "permission_denied"
    )));
    assert!(
        !events2
            .iter()
            .any(|ev| matches!(ev, DurableEvent::PermissionRequested { .. }))
    );

    // 3. Switching back to Default sends set_permission_mode("default") and emits no ProposedPlan.
    ok_or_panic(
        fx.store
            .set_thread_interaction_mode(&fx.thread_id, InteractionMode::Default)
            .await,
        "set_thread_interaction_mode default",
    );
    fx.send("report_permission_mode").await;
    let items3 = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events3 = durable_events(&items3);
    assert!(events3.iter().any(|ev| matches!(
        ev,
        DurableEvent::MessageCompleted { text, .. } if text == "permission_mode=default"
    )));
    assert!(
        !events3
            .iter()
            .any(|ev| matches!(ev, DurableEvent::ProposedPlan { .. }))
    );

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_ask_user_question_prompts_even_under_full_access_and_populates_answers() {
    let fx = setup(None).await;
    ok_or_panic(
        fx.store
            .set_thread_runtime_mode(&fx.thread_id, RuntimeMode::FullAccess)
            .await,
        "set_thread_runtime_mode",
    );
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );

    // 1. Accept AskUserQuestion -> updatedInput.answers maps question text -> chosen label.
    fx.send("trigger_ask_user_question").await;
    let request_id = match wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::UserInputRequested { .. })
    })
    .await
    {
        DurableEvent::UserInputRequested {
            request_id,
            message,
            requested_schema,
            ..
        } => {
            assert_eq!(message, "Which database should we use?");
            assert_eq!(
                requested_schema.pointer("/properties/question_0/oneOf/0/const"),
                Some(&json!("Postgres"))
            );
            assert!(
                requested_schema
                    .pointer("/properties/question_0_custom")
                    .is_some()
            );
            request_id
        }
        other => panic!("expected UserInputRequested, got {other:?}"),
    };

    let waiting = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(waiting.status, ThreadStatus::WaitingApproval);
    assert_eq!(
        waiting.pending_request_kind,
        Some(PendingRequestKind::UserInput)
    );

    let res = ok_or_panic(
        fx.manager
            .respond_user_input(
                &fx.thread_id,
                &request_id,
                UserInputAction::Accept,
                Some(json!({ "question_0": "Postgres" })),
            )
            .await,
        "respond accept",
    );
    assert!(!res.already_resolved);
    assert_eq!(res.user_input.status, UserInputStatus::Answered);

    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            DurableEvent::MessageCompleted { text, .. }
                if text == "ask_user_answers:{\"Which database should we use?\":\"Postgres\"}"
        )),
        "{events:#?}"
    );
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    // 2. Decline AskUserQuestion -> allow with empty answers.
    fx.send("trigger_ask_user_question").await;
    let request_id_2 = match wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::UserInputRequested { .. })
    })
    .await
    {
        DurableEvent::UserInputRequested { request_id, .. } => request_id,
        other => panic!("expected UserInputRequested, got {other:?}"),
    };
    ok_or_panic(
        fx.manager
            .respond_user_input(&fx.thread_id, &request_id_2, UserInputAction::Decline, None)
            .await,
        "respond decline",
    );
    let items2 = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events2 = durable_events(&items2);
    assert!(
        events2.iter().any(|ev| matches!(
            ev,
            DurableEvent::MessageCompleted { text, .. } if text == "ask_user_answers:{}"
        )),
        "{events2:#?}"
    );

    fx.manager.shutdown_all().await;
}

/// A long-idle session resuming: the CLI's `resume_return` dialog becomes a "Resume session"
/// question keyed by its text, and the answer goes back as the dialog's result.
#[tokio::test]
async fn claude_resume_return_dialog_asks_whether_to_compact() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    let question =
        "This session is 2h 14m old and uses 312,000 tokens. Compact it before continuing?";

    fx.send("trigger_resume_return").await;
    let request_id = match wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::UserInputRequested { .. })
    })
    .await
    {
        DurableEvent::UserInputRequested {
            request_id,
            message,
            requested_schema,
            ..
        } => {
            assert_eq!(message, question);
            let field = requested_schema
                .pointer("/properties")
                .and_then(|p| p.get(question));
            assert_eq!(
                field.and_then(|field| field.pointer("/oneOf/0/const")),
                Some(&json!("Compact and continue"))
            );
            request_id
        }
        other => panic!("expected UserInputRequested, got {other:?}"),
    };
    ok_or_panic(
        fx.manager
            .respond_user_input(
                &fx.thread_id,
                &request_id,
                UserInputAction::Accept,
                Some(json!({ question: "Compact and continue" })),
            )
            .await,
        "respond accept",
    );
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            DurableEvent::MessageCompleted { text, .. }
                if text == "resume_return:completed:compact"
        )),
        "{events:#?}"
    );

    // Declining keeps the full history.
    fx.send("trigger_resume_return").await;
    let request_id = match wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::UserInputRequested { .. })
    })
    .await
    {
        DurableEvent::UserInputRequested { request_id, .. } => request_id,
        other => panic!("expected UserInputRequested, got {other:?}"),
    };
    ok_or_panic(
        fx.manager
            .respond_user_input(&fx.thread_id, &request_id, UserInputAction::Decline, None)
            .await,
        "respond decline",
    );
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            DurableEvent::MessageCompleted { text, .. }
                if text == "resume_return:completed:continue"
        )),
        "{events:#?}"
    );

    fx.manager.shutdown_all().await;
}

/// With idle compaction off, the session never declares the dialog, so the CLI never asks.
#[tokio::test]
async fn claude_resume_return_dialog_is_not_declared_when_idle_compaction_is_off() {
    let fx = setup(None).await;
    ok_or_panic(
        fx.store
            .set_ui_settings(&json!({ "idleCompaction": "off" }))
            .await,
        "set_ui_settings",
    );
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("trigger_resume_return").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            DurableEvent::MessageCompleted { text, .. } if text == "resume_return:undeclared"
        )),
        "{events:#?}"
    );
    assert!(
        !events
            .iter()
            .any(|ev| matches!(ev, DurableEvent::UserInputRequested { .. })),
        "{events:#?}"
    );

    fx.manager.shutdown_all().await;
}

/// An MCP screenshot's images become thread blobs, referenced from the finished call; the
/// base64 never reaches an event, and the SVG is refused with a note in the output.
#[tokio::test]
async fn claude_tool_result_images_are_stored_as_blobs_and_referenced_by_the_event() {
    use base64::Engine;

    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("trigger_tool_images").await;
    collect_until(&mut sub.live_rx, is_turn_end).await;

    let replay = ok_or_panic(fx.store.subscribe_thread(&fx.thread_id, 0).await, "replay");
    let png = ok_or_panic(
        base64::engine::general_purpose::STANDARD.decode(kingscode_test_fixtures::TINY_PNG_BASE64),
        "decode fixture png",
    );
    let Some((output, images)) = replay
        .initial
        .events
        .iter()
        .find_map(|rec| match &rec.event {
            DurableEvent::ToolCallFinished {
                call_id,
                output,
                images,
                ..
            } if call_id == "toolu_img_1" => Some((output.clone(), images.clone())),
            _ => None,
        })
    else {
        panic!("no finished screenshot call: {:#?}", replay.initial.events);
    };
    // The top-level PNG and the PNG nested in an inner content array; not the SVG.
    assert_eq!(images.len(), 2);
    assert_eq!(
        output.as_deref(),
        Some("Took a screenshot\n[image skipped: image/svg+xml is not a supported image type]")
    );
    for image in &images {
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(image.byte_size, png.len() as u64);
        let (record, bytes) = ok_or_panic(fx.store.read_blob_bytes(&image.blob_id).await, "blob");
        assert_eq!(record.thread_id.as_deref(), Some(fx.thread_id.as_str()));
        assert_eq!(record.mime_type, "image/png");
        assert_eq!(bytes, png);
    }
    let stored_events = ok_or_panic(serde_json::to_string(&replay.initial.events), "to json");
    assert!(!stored_events.contains(kingscode_test_fixtures::TINY_PNG_BASE64));

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_forwards_api_retry_system_event() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("trigger_api_retry").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    let retry_events: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            DurableEvent::ProviderRetryUpdated {
                status,
                attempt,
                max_attempts,
                retry_delay_ms,
                message,
                ..
            } => Some((
                *status,
                *attempt,
                *max_attempts,
                *retry_delay_ms,
                message.clone(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        retry_events,
        vec![
            (
                ProviderRetryStatus::Running,
                1,
                Some(5),
                Some(500),
                "Connection error (HTTP 503)".to_string(),
            ),
            (
                ProviderRetryStatus::Completed,
                1,
                Some(5),
                None,
                "Connection error (HTTP 503)".to_string(),
            ),
        ]
    );
    let completed: Vec<&str> = events.iter().filter_map(|ev| completed_text(ev)).collect();
    assert_eq!(completed, vec!["Recovered after api_retry."]);

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_context_usage_reports_the_last_main_request_not_the_turn_sum() {
    let fx = setup(None).await;
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("trigger_multi_request_usage").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    let usage: Vec<(u64, u64)> = events
        .iter()
        .filter_map(|ev| match ev {
            DurableEvent::ContextUsage { used, size, .. } => Some((*used, *size)),
            _ => None,
        })
        .collect();
    // The last main-thread request (2,000 + 41,000 + 100), not the result's turn-wide sum
    // or the subagent's own context.
    assert_eq!(usage, vec![(43_100, 1_000_000)]);

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_retries_transient_network_result_and_recovers() {
    let fx = setup(None).await;
    fx.manager.set_network_retry_policy(NetworkRetryPolicy {
        max_attempts: 3,
        initial_delay: Duration::from_millis(20),
        max_delay: Duration::from_millis(40),
        max_elapsed: Duration::from_secs(5),
    });
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("trigger_transient_network_result_once").await;
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let events = durable_events(&items);
    assert!(matches!(
        events.last(),
        Some(DurableEvent::TurnCompleted { .. })
    ));

    let retry_statuses: Vec<ProviderRetryStatus> = events
        .iter()
        .filter_map(|ev| match ev {
            DurableEvent::ProviderRetryUpdated { status, .. } => Some(*status),
            _ => None,
        })
        .collect();
    assert_eq!(
        retry_statuses,
        vec![ProviderRetryStatus::Running, ProviderRetryStatus::Completed]
    );
    let completed: Vec<&str> = events.iter().filter_map(|ev| completed_text(ev)).collect();
    assert_eq!(completed, vec!["Recovered after transient result."]);

    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn claude_interrupt_cancels_pending_network_retry_immediately() {
    let fx = setup(None).await;
    fx.manager.set_network_retry_policy(NetworkRetryPolicy {
        max_attempts: 5,
        initial_delay: Duration::from_secs(30),
        max_delay: Duration::from_secs(30),
        max_elapsed: Duration::from_secs(120),
    });
    let mut sub = ok_or_panic(
        fx.store.subscribe_thread(&fx.thread_id, 0).await,
        "subscribe",
    );
    fx.send("trigger_transient_network_result_always").await;
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(
            ev,
            DurableEvent::ProviderRetryUpdated {
                status: ProviderRetryStatus::Running,
                ..
            }
        )
    })
    .await;

    let started = std::time::Instant::now();
    ok_or_panic(fx.manager.interrupt_turn(&fx.thread_id).await, "interrupt");
    let items = collect_until(&mut sub.live_rx, is_turn_end).await;
    let live_events = durable_events(&items);
    assert!(matches!(
        live_events.last(),
        Some(DurableEvent::TurnInterrupted { .. })
    ));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "interrupt during retry wait took too long: {:?}",
        started.elapsed()
    );

    let replay = ok_or_panic(fx.store.subscribe_thread(&fx.thread_id, 0).await, "replay");
    let retry_statuses: Vec<ProviderRetryStatus> = replay
        .initial
        .events
        .iter()
        .filter_map(|rec| match rec.event {
            DurableEvent::ProviderRetryUpdated { status, .. } => Some(status),
            _ => None,
        })
        .collect();
    assert_eq!(
        retry_statuses,
        vec![
            ProviderRetryStatus::Running,
            ProviderRetryStatus::Interrupted
        ]
    );

    fx.manager.shutdown_all().await;
}
