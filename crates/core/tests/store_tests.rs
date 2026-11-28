//! Integration tests for `kingscode-core` SQLite persistence, event-bus sequencing,
//! idempotent approvals, crash reconciliation, and file permissions.

use std::fmt::Debug;

use kingscode_core::{CoreDb, CoreStore, reconcile_on_startup};
use kingscode_protocol::{
    AppSettings, ApprovalDecision, ApprovalStatus, DurableEvent, EphemeralDelta, ProjectAddParams,
    ThreadCreateParams, ThreadStatus, TurnStatus,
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
async fn saved_settings_gain_missing_default_agents() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    // Settings saved before Codex and Antigravity were built in: one edited, disabled agent.
    let mut saved = AppSettings::default();
    saved.acp_agents.retain(|agent| agent.id == "opencode");
    for agent in &mut saved.acp_agents {
        agent.enabled = false;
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
        vec![
            "opencode",
            "claude-agent-acp",
            "codex-acp",
            "antigravity-acp"
        ]
    );
    assert!(
        loaded
            .acp_agents
            .iter()
            .any(|agent| agent.id == "opencode" && !agent.enabled),
        "saved agents keep their edits"
    );

    db.close().await;
}
