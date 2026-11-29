//! Integration tests for ACP session actor using `fake-acp-agent`.

use std::fmt::Debug;
use std::time::Duration;

use kingscode_agents::AgentManager;
use kingscode_agents::text_generation::{CommitStyle, commit_message_prompt};
use kingscode_core::queue::NewQueuedMessage;
use kingscode_core::{CoreDb, CoreStore, ThreadBroadcastItem};
use kingscode_env::EnvResolver;
use kingscode_protocol::{
    AgentAuthMethodKind, AgentAuthState, AgentConfigValue, AgentLogin, AgentLoginPhase,
    AppSettings, ApprovalDecision, ApprovalStatus, DurableEvent, ProjectAddParams,
    ThreadCreateParams, ThreadStatus, TurnStatus,
};
use kingscode_test_fixtures::fake_acp_agent_bin_path;

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

async fn wait_for_event<F>(
    rx: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
    predicate: F,
) -> DurableEvent
where
    F: Fn(&DurableEvent) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            panic!("timed out waiting for expected DurableEvent");
        }
        let rem = deadline - now;
        match tokio::time::timeout(rem, rx.recv()).await {
            Ok(Ok(ThreadBroadcastItem::Durable(rec))) => {
                if predicate(&rec.event) {
                    return rec.event;
                }
            }
            Ok(Ok(ThreadBroadcastItem::Delta(_))) => continue,
            Ok(Err(err)) => panic!("broadcast error waiting for event: {err}"),
            Err(_) => panic!("timed out waiting for expected DurableEvent"),
        }
    }
}

async fn setup_manager() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    CoreStore,
    std::sync::Arc<AgentManager>,
) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);
    let env_resolver = EnvResolver::new(
        data_dir.path().to_path_buf(),
        AppSettings::default().acp_agents,
    );
    let manager = AgentManager::new(store.clone(), env_resolver, None);
    let fake_bin = ok_or_panic(fake_acp_agent_bin_path(), "build fake-acp-agent");
    manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );
    (data_dir, proj_dir, store, manager)
}

#[tokio::test]
async fn acp_happy_path_permission_interrupt_unknown_malformed_and_hang() {
    let (_data_dir, proj_dir, store, manager) = setup_manager().await;
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("AgentRepo".to_string()),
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
                    title: Some("ACP Test".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                },
                "opencode",
            )
            .await,
        "create_thread",
    );

    let mut sub = ok_or_panic(store.subscribe_thread(&thread.id, 0).await, "subscribe");

    // 1. Happy path streaming turn
    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "hello world".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                Some("client-message-1".to_string()),
                None,
                None,
            )
            .await,
        "send happy turn",
    );
    // The stored user message keeps the client's id so the UI can replace its own copy.
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::UserMessage { message_id, .. } if message_id == "client-message-1")
    })
    .await;
    let commands_ev = wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::AvailableCommandsUpdated { .. })
    })
    .await;
    if let DurableEvent::AvailableCommandsUpdated { commands, .. } = commands_ev {
        assert_eq!(commands.len(), 2);
        assert_eq!(commands.first().map(|c| c.name.as_str()), Some("help"));
        assert_eq!(commands.get(1).map(|c| c.name.as_str()), Some("plan"));
    }
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    // 2. Unknown agent->client JSON-RPC request (-32601)
    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "trigger_unknown_request".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send unknown req turn",
    );
    let msg_ev = wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::MessageCompleted { .. })
    })
    .await;
    if let DurableEvent::MessageCompleted { text, .. } = msg_ev {
        assert!(text.contains("-32601"));
    }
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    // 3. Malformed NDJSON + unknown sessionUpdate variant
    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "trigger_malformed".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send malformed turn",
    );
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    // 4. Interactive permission approval -> WaitingApproval -> AllowOnce -> TurnCompleted
    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "trigger_permission".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send perm turn",
    );
    let perm_ev = wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::PermissionRequested { .. })
    })
    .await;
    let approval_id = match perm_ev {
        DurableEvent::PermissionRequested { approval_id, .. } => approval_id,
        _ => panic!("expected PermissionRequested"),
    };
    let thread_waiting = ok_or_panic(store.get_thread(&thread.id).await, "get waiting thread");
    assert_eq!(thread_waiting.status, ThreadStatus::WaitingApproval);

    let res = ok_or_panic(
        manager
            .respond_approval(&approval_id, ApprovalDecision::AllowOnce)
            .await,
        "respond AllowOnce",
    );
    assert!(!res.already_resolved);
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    // 5. Interrupt during pending permission -> cancels pending approval first, then session/cancel -> TurnInterrupted
    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "trigger_permission".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send perm turn 2",
    );
    let perm_ev2 = wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::PermissionRequested { .. })
    })
    .await;
    let approval_id2 = match perm_ev2 {
        DurableEvent::PermissionRequested { approval_id, .. } => approval_id,
        _ => panic!("expected PermissionRequested"),
    };
    ok_or_panic(manager.interrupt_turn(&thread.id).await, "interrupt_turn");
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnInterrupted { .. })
    })
    .await;
    let cancelled_row = ok_or_panic(
        store.get_approval(&approval_id2).await,
        "get cancelled approval",
    );
    assert_eq!(cancelled_row.status, ApprovalStatus::Cancelled);

    // 5b. "Always allow in project" stores a rule, and the next identical request is approved
    // by that rule without waiting for the user.
    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "trigger_permission".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send perm turn 3",
    );
    let perm_ev3 = wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::PermissionRequested { .. })
    })
    .await;
    let approval_id3 = match perm_ev3 {
        DurableEvent::PermissionRequested {
            approval_id,
            rule_candidate,
            ..
        } => {
            assert_eq!(
                rule_candidate.map(|candidate| (candidate.tool_kind, candidate.pattern)),
                Some(("execute".to_string(), "echo hello".to_string()))
            );
            approval_id
        }
        _ => panic!("expected PermissionRequested"),
    };
    ok_or_panic(
        manager
            .respond_approval(&approval_id3, ApprovalDecision::AllowProject)
            .await,
        "respond AllowProject",
    );
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "trigger_permission".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send perm turn 4",
    );
    let resolved_ev = wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::PermissionResolved { .. })
    })
    .await;
    match resolved_ev {
        DurableEvent::PermissionResolved {
            status, decision, ..
        } => {
            assert_eq!(status, ApprovalStatus::Approved);
            assert_eq!(decision, Some(ApprovalDecision::AllowOnce));
        }
        _ => panic!("expected PermissionResolved"),
    }
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;
    let pending = ok_or_panic(
        store.list_pending_approvals(Some(&thread.id)).await,
        "list pending",
    );
    assert!(pending.is_empty());

    // 6. Hung agent ignoring session/cancel -> PGID escalation kills cleanly on shutdown_all
    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "trigger_hang".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send hang turn",
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    manager.shutdown_all().await;
    assert_eq!(manager.active_turn_count(), 0);
    let turns = ok_or_panic(store.list_turns(&thread.id).await, "list_turns");
    assert_eq!(
        turns.last().map(|t| t.status),
        Some(TurnStatus::Interrupted)
    );
}

#[tokio::test]
async fn acp_session_load_suppresses_duplicate_history_replay() {
    let (data_dir, proj_dir, store, manager) = setup_manager().await;
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("ResumeRepo".to_string()),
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
                    title: Some("Load Test".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                },
                "opencode",
            )
            .await,
        "create_thread",
    );
    // Simulate a previous provider_session_id stored in SQLite (forcing `session/load` on first spawn).
    ok_or_panic(
        store
            .update_thread_provider_session_id(&thread.id, "fake-session-1")
            .await,
        "seed provider_session_id",
    );

    let mut sub = ok_or_panic(store.subscribe_thread(&thread.id, 0).await, "subscribe");
    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "fresh prompt".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send turn after load",
    );
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    let final_sub = ok_or_panic(
        store.subscribe_thread(&thread.id, 0).await,
        "read all events",
    );
    let has_replayed_history = final_sub.initial.events.iter().any(|rec| {
        if let DurableEvent::MessageCompleted { text, .. } = &rec.event {
            text.contains("Historical message replayed on load")
        } else {
            false
        }
    });
    assert!(
        !has_replayed_history,
        "session/load history replay must NOT be persisted into thread_events"
    );

    manager.shutdown_all().await;
    drop(data_dir);
}

fn use_fake_agent_with_flag(manager: &AgentManager, flag: &str) {
    let fake_bin = ok_or_panic(fake_acp_agent_bin_path(), "build fake-acp-agent");
    manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        vec![flag.to_string()],
    );
}

async fn create_thread_in(store: &CoreStore, proj_dir: &tempfile::TempDir) -> String {
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("ConfigRepo".to_string()),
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
                    project_id: project.id,
                    title: Some("Config Test".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                },
                "opencode",
            )
            .await,
        "create_thread",
    );
    thread.id
}

fn config_value(config_id: &str, value: &str) -> AgentConfigValue {
    AgentConfigValue {
        config_id: config_id.to_string(),
        value: value.to_string(),
    }
}

/// Sends a `report_config` turn and returns the setting requests the agent saw
/// before the prompt.
async fn run_report_turn(
    manager: &AgentManager,
    rx: &mut tokio::sync::broadcast::Receiver<ThreadBroadcastItem>,
    thread_id: &str,
    model: &str,
    config_values: Vec<AgentConfigValue>,
) -> String {
    ok_or_panic(
        manager
            .send_turn(
                thread_id,
                "report_config".to_string(),
                Vec::new(),
                Some(model.to_string()),
                config_values,
                None,
                None,
                None,
            )
            .await,
        "send report turn",
    );
    let message =
        wait_for_event(rx, |ev| matches!(ev, DurableEvent::MessageCompleted { .. })).await;
    wait_for_event(rx, |ev| matches!(ev, DurableEvent::TurnCompleted { .. })).await;
    match message {
        DurableEvent::MessageCompleted { text, .. } => text,
        other => panic!("expected MessageCompleted, got {other:?}"),
    }
}

#[tokio::test]
async fn turn_applies_changed_model_and_config_values_before_prompt() {
    let (_data_dir, proj_dir, store, manager) = setup_manager().await;
    let thread_id = create_thread_in(&store, &proj_dir).await;
    let mut sub = ok_or_panic(store.subscribe_thread(&thread_id, 0).await, "subscribe");
    let rx = &mut sub.live_rx;

    let first = run_report_turn(
        &manager,
        rx,
        &thread_id,
        "opus",
        vec![
            config_value("effort", "high"),
            config_value("unknown-option", "x"),
        ],
    )
    .await;
    assert_eq!(first, "applied: model=opus,effort=high");

    // Unchanged values are not resent.
    let unchanged = run_report_turn(
        &manager,
        rx,
        &thread_id,
        "opus",
        vec![config_value("effort", "high")],
    )
    .await;
    assert_eq!(unchanged, "applied: ");

    // A model the agent does not offer is ignored, and a rejected value does not fail the turn.
    let rejected = run_report_turn(
        &manager,
        rx,
        &thread_id,
        "claude-sonnet-4-5",
        vec![
            config_value("effort", "rejected"),
            config_value("effort", "medium"),
        ],
    )
    .await;
    assert_eq!(rejected, "applied: effort=rejected,effort=medium");

    // Interrupting while a setting request is unanswered ends the turn without a prompt.
    ok_or_panic(
        manager
            .send_turn(
                &thread_id,
                "report_config".to_string(),
                Vec::new(),
                None,
                vec![config_value("effort", "stall")],
                None,
                None,
                None,
            )
            .await,
        "send stalled turn",
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    ok_or_panic(manager.interrupt_turn(&thread_id).await, "interrupt_turn");
    wait_for_event(rx, |ev| matches!(ev, DurableEvent::TurnInterrupted { .. })).await;
    let after_interrupt = run_report_turn(&manager, rx, &thread_id, "default", Vec::new()).await;
    assert_eq!(after_interrupt, "applied: effort=stall,model=default");

    manager.shutdown_all().await;
}

#[tokio::test]
async fn legacy_agent_changes_model_with_set_model() {
    let (_data_dir, proj_dir, store, manager) = setup_manager().await;
    use_fake_agent_with_flag(&manager, "--legacy-models");

    let probe = ok_or_panic(manager.probe("opencode", false).await, "probe");
    let Some(model_option) = probe.config_options.first() else {
        panic!("expected a synthetic model option: {probe:?}");
    };
    assert_eq!(model_option.category.as_deref(), Some("model"));
    assert_eq!(model_option.current_value.as_deref(), Some("small"));
    assert_eq!(model_option.choices.len(), 2);

    let thread_id = create_thread_in(&store, &proj_dir).await;
    let mut sub = ok_or_panic(store.subscribe_thread(&thread_id, 0).await, "subscribe");
    let applied =
        run_report_turn(&manager, &mut sub.live_rx, &thread_id, "large", Vec::new()).await;
    assert_eq!(applied, "applied: set_model=large");
    manager.shutdown_all().await;
}

#[tokio::test]
async fn probe_uses_auth_status_update_sent_after_the_status_reply() {
    let (_data_dir, _proj_dir, _store, manager) = setup_manager().await;
    use_fake_agent_with_flag(&manager, "--late-auth-status");

    let probe = ok_or_panic(manager.probe("opencode", false).await, "probe");
    assert_eq!(probe.error, None);
    assert_eq!(probe.auth_state, AgentAuthState::Authenticated);
    assert_eq!(
        probe.account.map(|account| account.label).as_deref(),
        Some("Late Account")
    );
    manager.shutdown_all().await;
}

#[tokio::test]
async fn signed_out_agent_reports_unauthenticated_and_each_turn_fails_cleanly() {
    let (_data_dir, proj_dir, store, manager) = setup_manager().await;
    use_fake_agent_with_flag(&manager, "--signed-out");

    let probe = ok_or_panic(manager.probe("opencode", false).await, "probe");
    assert_eq!(probe.error, None);
    assert_eq!(probe.auth_state, AgentAuthState::Unauthenticated);
    assert!(probe.config_options.is_empty());

    let thread_id = create_thread_in(&store, &proj_dir).await;
    let mut sub = ok_or_panic(store.subscribe_thread(&thread_id, 0).await, "subscribe");
    // The second turn must not hang on the process whose session/new failed.
    for _ in 0..2 {
        ok_or_panic(
            manager
                .send_turn(
                    &thread_id,
                    "hello".to_string(),
                    Vec::new(),
                    None,
                    Vec::new(),
                    None,
                    None,
                    None,
                )
                .await,
            "send signed-out turn",
        );
        let failed = wait_for_event(&mut sub.live_rx, |ev| {
            matches!(ev, DurableEvent::TurnFailed { .. })
        })
        .await;
        assert!(matches!(
            failed,
            DurableEvent::TurnFailed {
                auth_required: true,
                ..
            }
        ));
    }
    manager.shutdown_all().await;
}

#[tokio::test]
async fn probe_returns_models_account_and_sign_in_methods() {
    let (_data_dir, _proj_dir, _store, manager) = setup_manager().await;
    let fake_bin = ok_or_panic(fake_acp_agent_bin_path(), "fake bin")
        .to_string_lossy()
        .into_owned();

    let probe = ok_or_panic(manager.probe("opencode", false).await, "probe");
    assert_eq!(probe.error, None);
    assert_eq!(probe.agent_name.as_deref(), Some("fake-acp-agent"));
    assert_eq!(probe.agent_version.as_deref(), Some("9.9.9"));
    assert!(probe.can_logout);
    assert_eq!(probe.auth_state, AgentAuthState::Authenticated);
    let account = probe
        .account
        .as_ref()
        .map(|a| (a.label.as_str(), a.plan.as_deref(), a.email.as_deref()));
    assert_eq!(
        account,
        Some(("Fake Pro", Some("pro"), Some("dev@example.com")))
    );

    let option_ids: Vec<&str> = probe.config_options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(option_ids, ["model", "effort"]);
    let model_values: Vec<&str> = probe
        .config_options
        .iter()
        .take(1)
        .flat_map(|o| o.choices.iter().map(|c| c.value.as_str()))
        .collect();
    assert_eq!(model_values, ["default", "opus"]);

    let methods: Vec<(&str, &str, usize)> = probe
        .auth_methods
        .iter()
        .map(|m| (m.id.as_str(), m.command.as_str(), m.args.len()))
        .collect();
    assert_eq!(
        methods,
        [
            ("fake-login", "/bin/sh", 2),
            ("fake-console-login", fake_bin.as_str(), 1),
        ]
    );
    let slash_commands: Vec<(&str, Option<&str>, Option<&str>)> = probe
        .slash_commands
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.description.as_deref(),
                c.input_hint.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        slash_commands,
        [
            ("help", Some("Show available agent commands"), None),
            (
                "plan",
                Some("Create an implementation plan"),
                Some("<topic>")
            ),
        ]
    );

    let cached = ok_or_panic(manager.probe("opencode", false).await, "cached probe");
    assert_eq!(cached, probe);
    tokio::time::sleep(Duration::from_millis(5)).await;
    let refreshed = ok_or_panic(manager.probe("opencode", true).await, "refreshed probe");
    assert!(refreshed.probed_at_ms > probe.probed_at_ms);

    let signed_out = ok_or_panic(manager.logout("opencode").await, "logout");
    assert_eq!(signed_out.error, None);
    assert!(manager.probe("missing-agent", false).await.is_err());

    manager.set_agent_override("opencode", "/nonexistent/agent".to_string(), Vec::new());
    let broken = ok_or_panic(manager.probe("opencode", true).await, "broken probe");
    assert_eq!(broken.auth_state, AgentAuthState::Unknown);
    assert!(
        broken
            .error
            .is_some_and(|e| e.contains("failed to spawn ACP agent"))
    );
    manager.shutdown_all().await;
}

async fn wait_for_login(
    manager: &AgentManager,
    login_id: &str,
    predicate: impl Fn(&AgentLogin) -> bool,
) -> AgentLogin {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let login = ok_or_panic(manager.login_status(login_id), "login_status");
        if predicate(&login) {
            return login;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for login: {login:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn login_captures_output_and_url_accepts_input_and_can_be_cancelled() {
    let (_data_dir, _proj_dir, _store, manager) = setup_manager().await;

    let before = ok_or_panic(manager.probe("opencode", false).await, "probe");
    let started = ok_or_panic(manager.login_start("opencode", None).await, "login_start");
    assert_eq!(started.method_id, "fake-login");
    assert_eq!(started.phase, AgentLoginPhase::Running);
    let waiting = wait_for_login(&manager, &started.login_id, |l| {
        l.authorization_url.is_some()
    })
    .await;
    assert_eq!(
        waiting.authorization_url.as_deref(),
        Some("https://example.com/x")
    );
    ok_or_panic(
        manager.login_input(&started.login_id, "code-123\n".to_string()),
        "login_input",
    );
    let done = wait_for_login(&manager, &started.login_id, |l| {
        l.phase != AgentLoginPhase::Running
    })
    .await;
    assert_eq!(done.phase, AgentLoginPhase::Succeeded);
    assert_eq!(done.exit_code, Some(0));
    assert!(done.output.contains("got code-123"), "{}", done.output);
    assert!(
        manager
            .login_input(&started.login_id, "late\n".to_string())
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(5)).await;
    let after = ok_or_panic(manager.probe("opencode", false).await, "probe after login");
    assert!(
        after.probed_at_ms > before.probed_at_ms,
        "a successful sign-in must invalidate the cached probe"
    );

    let failing = ok_or_panic(manager.login_start("opencode", None).await, "failing login");
    ok_or_panic(
        manager.login_input(&failing.login_id, "fail\n".to_string()),
        "fail input",
    );
    let failed = wait_for_login(&manager, &failing.login_id, |l| {
        l.phase != AgentLoginPhase::Running
    })
    .await;
    assert_eq!(failed.phase, AgentLoginPhase::Failed);
    assert_eq!(failed.exit_code, Some(1));
    assert!(failed.message.is_some());

    let replaced = ok_or_panic(manager.login_start("opencode", None).await, "first login");
    let current = ok_or_panic(manager.login_start("opencode", None).await, "second login");
    let replaced_now = ok_or_panic(manager.login_status(&replaced.login_id), "replaced status");
    assert_eq!(replaced_now.phase, AgentLoginPhase::Cancelled);
    let cancelled = ok_or_panic(manager.login_cancel(&current.login_id).await, "cancel");
    assert_eq!(cancelled.phase, AgentLoginPhase::Cancelled);

    assert!(
        manager
            .login_start("opencode", Some("nope".to_string()))
            .await
            .is_err()
    );

    let running = ok_or_panic(
        manager.login_start("opencode", None).await,
        "shutdown login",
    );
    manager.shutdown_all().await;
    let stopped = ok_or_panic(manager.login_status(&running.login_id), "after shutdown");
    assert_eq!(stopped.phase, AgentLoginPhase::Cancelled);
    assert!(manager.login_start("opencode", None).await.is_err());
}

#[tokio::test]
async fn agent_auth_discovers_non_terminal_methods_and_handles_device_code_elicitation() {
    let (_data_dir, _proj_dir, _store, manager) = setup_manager().await;
    use_fake_agent_with_flag(&manager, "--agent-auth-only");

    let before = ok_or_panic(manager.probe("opencode", false).await, "probe");
    let methods: Vec<(&str, AgentAuthMethodKind)> = before
        .auth_methods
        .iter()
        .map(|m| (m.id.as_str(), m.kind))
        .collect();
    assert_eq!(
        methods,
        [
            ("chat-gpt", AgentAuthMethodKind::Agent),
            ("chat-gpt-device-code", AgentAuthMethodKind::Agent),
        ]
    );

    let started = ok_or_panic(
        manager
            .login_start("opencode", Some("chat-gpt-device-code".to_string()))
            .await,
        "agent login_start",
    );
    assert_eq!(started.method_id, "chat-gpt-device-code");
    assert!(
        manager
            .login_input(&started.login_id, "ignored\n".to_string())
            .is_err()
    );

    let done = wait_for_login(&manager, &started.login_id, |l| {
        l.phase != AgentLoginPhase::Running
    })
    .await;
    assert_eq!(done.phase, AgentLoginPhase::Succeeded);
    assert_eq!(
        done.authorization_url.as_deref(),
        Some("https://auth.example.com/device")
    );
    assert_eq!(done.user_code.as_deref(), Some("TEST-9876"));
    assert_eq!(done.exit_code, Some(0));

    tokio::time::sleep(Duration::from_millis(5)).await;
    let after = ok_or_panic(manager.probe("opencode", false).await, "probe after login");
    assert!(
        after.probed_at_ms > before.probed_at_ms,
        "a successful agent sign-in must invalidate the cached probe"
    );

    manager.shutdown_all().await;
}

#[tokio::test]
async fn acp_binds_uploaded_attachment_and_sends_image_content_block() {
    let (_data_dir, proj_dir, store, manager) = setup_manager().await;
    let fake_bin = ok_or_panic(fake_acp_agent_bin_path(), "fake-acp-agent");
    manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("AttRepo".to_string()),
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
                    title: Some("Attachment test".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                },
                "opencode",
            )
            .await,
        "create_thread",
    );

    let png_bytes = b"\x89PNG\r\n\x1a\nfake-png-payload";
    let blob = ok_or_panic(
        store
            .store_blob_with_id("att-img-1", None, "attachment", "image/png", png_bytes)
            .await,
        "store unbound blob",
    );
    assert!(blob.thread_id.is_none());

    let mut sub = ok_or_panic(store.subscribe_thread(&thread.id, 0).await, "subscribe");
    ok_or_panic(
        manager
            .send_turn(
                &thread.id,
                "Describe image".to_string(),
                vec![kingscode_protocol::AttachmentRef {
                    id: "att-img-1".to_string(),
                    name: "shot.png".to_string(),
                    mime_type: "image/png".to_string(),
                    size_bytes: 0,
                    path: None,
                }],
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send_turn with image attachment",
    );

    let bound = ok_or_panic(store.get_blob("att-img-1").await, "get bound blob");
    assert_eq!(bound.thread_id.as_deref(), Some(thread.id.as_str()));
    assert_eq!(
        bound.storage_relpath,
        format!("{}/att-img-1.blob", thread.id)
    );

    let msg_ev = wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::MessageCompleted { .. })
    })
    .await;
    match msg_ev {
        DurableEvent::MessageCompleted { text, .. } => {
            assert!(
                text.contains("Received 1 image(s)."),
                "expected agent to acknowledge inline image block, got: {text}"
            );
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let _ = wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;
    manager.shutdown_all().await;
}

#[tokio::test]
async fn local_mode_rejects_concurrent_turns_on_same_project_while_worktree_succeeds() {
    let (_data_dir, proj_dir, store, manager) = setup_manager().await;
    let wt_dir = ok_or_panic(tempfile::tempdir(), "wt tempdir");
    let fake_bin = ok_or_panic(fake_acp_agent_bin_path(), "fake-acp-agent");
    manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("ConcurrencyRepo".to_string()),
                setup_script: None,
            })
            .await,
        "add_project",
    );

    let local_a = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Local A".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                },
                "opencode",
            )
            .await,
        "create local_a",
    );
    let local_b = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Local B".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                },
                "opencode",
            )
            .await,
        "create local_b",
    );
    let worktree_c = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Worktree C".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: Some(kingscode_protocol::WorkspaceMode::Worktree),
                    branch: Some("feat/wt-c".to_string()),
                    base_ref: Some("main".to_string()),
                    worktree_path: Some(wt_dir.path().to_string_lossy().into_owned()),
                    start_from_origin: None,
                    initial_message: None,
                },
                "opencode",
            )
            .await,
        "create worktree_c",
    );

    let mut sub_a = ok_or_panic(store.subscribe_thread(&local_a.id, 0).await, "sub local_a");
    ok_or_panic(
        manager
            .send_turn(
                &local_a.id,
                "trigger_slow".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "start local_a slow turn",
    );

    // Wait briefly until local_a is actively running.
    let second_local = manager
        .send_turn(
            &local_b.id,
            "hello".to_string(),
            Vec::new(),
            None,
            Vec::new(),
            None,
            None,
            None,
        )
        .await;
    assert!(
        matches!(second_local, Err(kingscode_agents::AgentError::LocalWorkspaceBusy(ref id)) if id == &local_a.id),
        "expected LocalWorkspaceBusy referencing local_a, got: {second_local:?}"
    );

    // Worktree-mode thread in the same project can run concurrently!
    let mut sub_c = ok_or_panic(
        store.subscribe_thread(&worktree_c.id, 0).await,
        "sub worktree_c",
    );
    ok_or_panic(
        manager
            .send_turn(
                &worktree_c.id,
                "concurrent ok".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "worktree concurrent turn",
    );
    let _ = wait_for_event(&mut sub_c.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    let _ = manager.interrupt_turn(&local_a.id).await;
    let _ = wait_for_event(&mut sub_a.live_rx, |ev| {
        matches!(
            ev,
            DurableEvent::TurnInterrupted { .. } | DurableEvent::TurnCompleted { .. }
        )
    })
    .await;
    manager.shutdown_all().await;
}

fn follow_up(text: &str) -> NewQueuedMessage {
    NewQueuedMessage {
        text: text.to_string(),
        ..NewQueuedMessage::default()
    }
}

fn is_user_message(event: &DurableEvent, expected: &str) -> bool {
    matches!(event, DurableEvent::UserMessage { text, .. } if text == expected)
}

#[tokio::test]
async fn queue_drains_on_completion_pauses_on_interrupt_and_steers() {
    let (_data_dir, proj_dir, store, manager) = setup_manager().await;
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("QueueRepo".to_string()),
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
                    title: Some("Queue Test".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                },
                "opencode",
            )
            .await,
        "create_thread",
    );
    let mut sub = ok_or_panic(store.subscribe_thread(&thread.id, 0).await, "subscribe");
    let send_slow = || {
        manager.send_turn(
            &thread.id,
            "trigger_slow".to_string(),
            Vec::new(),
            None,
            Vec::new(),
            None,
            None,
            None,
        )
    };

    // 1. Queued follow-ups start one after another as each turn completes.
    ok_or_panic(send_slow().await, "send slow turn");
    let first = ok_or_panic(
        manager
            .queue_message(&thread.id, follow_up("first follow-up"))
            .await,
        "queue first",
    );
    assert!(first.turn.is_none() && first.queued.is_some());
    ok_or_panic(
        manager
            .queue_message(&thread.id, follow_up("second follow-up"))
            .await,
        "queue second",
    );
    wait_for_event(&mut sub.live_rx, |ev| {
        is_user_message(ev, "first follow-up")
    })
    .await;
    wait_for_event(&mut sub.live_rx, |ev| {
        is_user_message(ev, "second follow-up")
    })
    .await;
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;
    let queue = ok_or_panic(store.list_queued_messages(&thread.id).await, "list queue");
    assert!(queue.is_empty());

    // 2. With nothing running and nothing queued, a queued message starts right away.
    let immediate = ok_or_panic(
        manager
            .queue_message(&thread.id, follow_up("right away"))
            .await,
        "queue while idle",
    );
    assert!(immediate.turn.is_some() && immediate.queued.is_none());
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    // 3. An interrupted turn pauses the queue until the user resumes it.
    ok_or_panic(send_slow().await, "send slow turn 2");
    ok_or_panic(
        manager
            .queue_message(&thread.id, follow_up("held message"))
            .await,
        "queue held",
    );
    ok_or_panic(manager.interrupt_turn(&thread.id).await, "interrupt");
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnInterrupted { .. })
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let held = ok_or_panic(store.list_queued_messages(&thread.id).await, "list held");
    assert_eq!(held.len(), 1);
    let idle = ok_or_panic(store.get_thread(&thread.id).await, "get thread");
    assert_eq!(idle.status, ThreadStatus::Idle);
    let resumed = ok_or_panic(manager.start_queued(&thread.id, None).await, "resume");
    assert!(resumed.turn.is_some());
    wait_for_event(&mut sub.live_rx, |ev| is_user_message(ev, "held message")).await;
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;

    // 4. Steering interrupts the active turn and starts the steer message next, ahead of
    // anything already queued.
    ok_or_panic(send_slow().await, "send slow turn 3");
    ok_or_panic(
        manager
            .queue_message(&thread.id, follow_up("behind the steer"))
            .await,
        "queue behind steer",
    );
    let steered = ok_or_panic(
        manager.steer(&thread.id, follow_up("steer now")).await,
        "steer",
    );
    assert!(steered.queued.is_some());
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnInterrupted { .. })
    })
    .await;
    wait_for_event(&mut sub.live_rx, |ev| is_user_message(ev, "steer now")).await;
    wait_for_event(&mut sub.live_rx, |ev| {
        is_user_message(ev, "behind the steer")
    })
    .await;
    wait_for_event(&mut sub.live_rx, |ev| {
        matches!(ev, DurableEvent::TurnCompleted { .. })
    })
    .await;
    let drained = ok_or_panic(store.list_queued_messages(&thread.id).await, "list drained");
    assert!(drained.is_empty());

    manager.shutdown_all().await;
}

#[tokio::test]
async fn acp_agent_writes_a_commit_message_from_the_staged_changes() {
    let (_data_dir, proj_dir, _store, manager) = setup_manager().await;
    let message = ok_or_panic(
        manager
            .generate_commit_message(
                "opencode",
                None,
                proj_dir.path(),
                &commit_message_prompt(
                    Some("main"),
                    "A\thello.txt",
                    "+hello",
                    &CommitStyle::default(),
                ),
                &CommitStyle::default(),
            )
            .await,
        "generate commit message",
    );
    assert_eq!(
        message.to_git_message(),
        "Add greeting file\n\n- adds hello.txt"
    );

    let unknown = manager
        .generate_commit_message(
            "missing",
            None,
            proj_dir.path(),
            "",
            &CommitStyle::default(),
        )
        .await;
    assert!(unknown.is_err(), "unknown agents must fail: {unknown:?}");
    assert!(!manager.is_claude_agent("opencode").await);
    assert!(!manager.is_claude_agent("missing").await);
    manager.shutdown_all().await;
}
