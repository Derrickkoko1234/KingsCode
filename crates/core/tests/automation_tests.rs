//! Scheduled tasks, automations, and workflow runs: saved, listed, claimed exactly once, and
//! recovered after a crash.

use std::fmt::Debug;

use kingscode_core::{CoreDb, CoreStore};
use kingscode_protocol::{
    AutomationAction, AutomationCondition, AutomationRunStatus, AutomationTrigger, InteractionMode,
    ProjectAddParams, RuntimeMode, ScheduledTaskRunStatus, ScheduledTaskSchedule,
    TaskModelSelection, TaskThreadMode,
};

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

async fn open_store(data_dir: &tempfile::TempDir) -> CoreStore {
    CoreStore::new(ok_or_panic(
        CoreDb::open(data_dir.path()).await,
        "CoreDb::open",
    ))
}

async fn project(store: &CoreStore, dir: &tempfile::TempDir) -> String {
    ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: dir.path().to_string_lossy().into_owned(),
                name: None,
                setup_script: None,
            })
            .await,
        "add_project",
    )
    .id
}

fn model() -> TaskModelSelection {
    TaskModelSelection {
        agent_id: "opencode".to_string(),
        instance_id: None,
        model: None,
        options: None,
    }
}

async fn save_task(
    store: &CoreStore,
    project_id: &str,
    title: &str,
    next_run_at_ms: Option<i64>,
) -> kingscode_core::ScheduledTaskRecord {
    ok_or_panic(
        store
            .upsert_scheduled_task(
                None,
                project_id,
                title,
                "prompt",
                true,
                &ScheduledTaskSchedule::Interval { every_ms: 60_000 },
                None,
                TaskThreadMode::NewThread,
                &serde_json::json!({ "type": "worktree", "baseRef": "main" }),
                &model(),
                RuntimeMode::FullAccess,
                InteractionMode::Default,
                "user",
                "web",
                next_run_at_ms,
                None,
                None,
                None,
            )
            .await,
        "upsert",
    )
}

#[tokio::test]
async fn a_saved_task_lists_with_its_schedule_and_next_run() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;

    let saved = save_task(&store, &project_id, "Nightly", Some(1_000)).await;
    assert_eq!(saved.task.title, "Nightly");
    assert_eq!(saved.next_run_at_ms, Some(1_000));
    assert_eq!(saved.task.last_run_status, ScheduledTaskRunStatus::Never);

    let listed = ok_or_panic(store.list_scheduled_tasks().await, "list");
    assert_eq!(listed.len(), 1);
    let first = match listed.first() {
        Some(first) => first,
        None => panic!("the saved task is listed"),
    };
    assert_eq!(first.task.id, saved.task.id);
    assert_eq!(
        ok_or_panic(store.next_scheduled_run_at().await, "next"),
        Some(1_000)
    );
}

#[tokio::test]
async fn an_occurrence_is_claimed_once_and_the_schedule_moves() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;
    let saved = save_task(&store, &project_id, "Every minute", Some(5_000)).await;

    let first = ok_or_panic(
        store
            .claim_scheduled_task_occurrence(&saved.task.id, 5_000, Some(65_000), None)
            .await,
        "claim",
    );
    assert!(first.is_some());
    // A second claim of the same occurrence sees the moved schedule and does nothing.
    let second = ok_or_panic(
        store
            .claim_scheduled_task_occurrence(&saved.task.id, 5_000, Some(65_000), None)
            .await,
        "claim again",
    );
    assert!(second.is_none());
    assert_eq!(
        ok_or_panic(store.next_scheduled_run_at().await, "next"),
        Some(65_000)
    );
}

#[tokio::test]
async fn a_skipped_claim_leaves_the_last_run_status_unchanged() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;
    let saved = save_task(&store, &project_id, "Task", Some(0)).await;

    // A successful occurrence first, so the task has a real last outcome.
    let claim = ok_or_panic(
        store
            .claim_scheduled_task_occurrence(&saved.task.id, 0, Some(60_000), None)
            .await,
        "claim",
    );
    let Some(claim) = claim else {
        panic!("the first claim wins");
    };
    ok_or_panic(
        store
            .finish_scheduled_task_run(&claim.run_id, &saved.task.id, None, true, None)
            .await,
        "finish",
    );
    let before = ok_or_panic(store.get_scheduled_task(&saved.task.id).await, "get");
    assert_eq!(
        before.task.last_run_status,
        ScheduledTaskRunStatus::Succeeded
    );

    let skipped = ok_or_panic(
        store
            .claim_scheduled_task_occurrence(
                &saved.task.id,
                60_000,
                Some(120_000),
                Some("previous run still going"),
            )
            .await,
        "claim skipped",
    );
    assert!(skipped.is_some());
    let after = ok_or_panic(store.get_scheduled_task(&saved.task.id).await, "get");
    assert_eq!(
        after.task.last_run_status,
        ScheduledTaskRunStatus::Succeeded
    );
    assert_eq!(after.task.last_run_error, None);
    assert_eq!(after.task.run_count, 1);
}

#[tokio::test]
async fn a_claim_marks_the_task_running_and_a_crash_reconciles_it() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;
    let saved = save_task(&store, &project_id, "Task", Some(0)).await;

    assert!(
        ok_or_panic(
            store
                .claim_scheduled_task_occurrence(&saved.task.id, 0, Some(60_000), None)
                .await,
            "claim"
        )
        .is_some()
    );
    let claimed = ok_or_panic(store.get_scheduled_task(&saved.task.id).await, "get");
    assert_eq!(
        claimed.task.last_run_status,
        ScheduledTaskRunStatus::Running
    );

    let stranded = ok_or_panic(store.reconcile_scheduled_runs().await, "reconcile");
    assert_eq!(stranded, 1);
    let reconciled = ok_or_panic(store.get_scheduled_task(&saved.task.id).await, "get");
    assert_eq!(
        reconciled.task.last_run_status,
        ScheduledTaskRunStatus::Failed
    );
    assert!(!ok_or_panic(
        store.scheduled_task_has_running_run(&saved.task.id).await,
        "busy"
    ));
}

#[tokio::test]
async fn a_finished_run_records_its_thread_and_counts() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;
    let saved = save_task(&store, &project_id, "Task", Some(0)).await;
    let claim = ok_or_panic(
        store
            .claim_scheduled_task_occurrence(&saved.task.id, 0, Some(60_000), None)
            .await,
        "claim",
    );
    let Some(claim) = claim else {
        panic!("the first claim wins");
    };
    let thread = ok_or_panic(
        store
            .create_thread(
                kingscode_protocol::ThreadCreateParams {
                    id: None,
                    project_id: project_id.clone(),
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
    assert!(ok_or_panic(
        store.scheduled_task_has_running_run(&saved.task.id).await,
        "busy"
    ));
    ok_or_panic(
        store
            .finish_scheduled_task_run(&claim.run_id, &saved.task.id, Some(&thread.id), true, None)
            .await,
        "finish",
    );
    let reloaded = ok_or_panic(store.get_scheduled_task(&saved.task.id).await, "get");
    assert_eq!(reloaded.task.run_count, 1);
    assert_eq!(
        reloaded.task.last_run_status,
        ScheduledTaskRunStatus::Succeeded
    );
    assert_eq!(reloaded.task.thread_id.as_deref(), Some(thread.id.as_str()));
    assert!(!ok_or_panic(
        store.scheduled_task_has_running_run(&saved.task.id).await,
        "busy"
    ));
}

#[tokio::test]
async fn a_crashed_run_is_reconciled_as_failed() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;
    let saved = save_task(&store, &project_id, "Task", Some(0)).await;
    assert!(
        ok_or_panic(
            store
                .claim_scheduled_task_occurrence(&saved.task.id, 0, Some(60_000), None)
                .await,
            "claim"
        )
        .is_some()
    );
    let stranded = ok_or_panic(store.reconcile_scheduled_runs().await, "reconcile");
    assert_eq!(stranded, 1);
    assert!(!ok_or_panic(
        store.scheduled_task_has_running_run(&saved.task.id).await,
        "busy"
    ));
}

#[tokio::test]
async fn an_automation_run_is_keyed_once() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let saved = ok_or_panic(
        store
            .upsert_automation(
                None,
                None,
                "On failure",
                true,
                &AutomationTrigger::TurnEnded {
                    outcome: Some("failed".to_string()),
                },
                &[AutomationCondition::DetailContains {
                    text: "limit".to_string(),
                }],
                &[AutomationAction::Notify {
                    message: "A turn failed".to_string(),
                }],
                None,
            )
            .await,
        "upsert_automation",
    );
    let event = serde_json::json!({"kind": "turn_ended"});
    let first = ok_or_panic(
        store
            .begin_automation_run(&saved.automation.id, "turn_ended:t1:r1", &event)
            .await,
        "begin",
    );
    assert!(first.is_some());
    // The same event again is refused by the key.
    let second = ok_or_panic(
        store
            .begin_automation_run(&saved.automation.id, "turn_ended:t1:r1", &event)
            .await,
        "begin again",
    );
    assert!(second.is_none());
    let Some(run) = first else {
        panic!("the first run exists");
    };
    ok_or_panic(
        store
            .finish_automation_run(
                &run.id,
                &saved.automation.id,
                AutomationRunStatus::Succeeded,
                Some("notified"),
                None,
            )
            .await,
        "finish",
    );
    let reloaded = ok_or_panic(store.get_automation(&saved.automation.id).await, "get");
    assert_eq!(reloaded.automation.run_count, 1);
    assert_eq!(reloaded.automation.consecutive_failures, 0);
    let runs = ok_or_panic(
        store
            .list_automation_runs(Some(&saved.automation.id), 10)
            .await,
        "runs",
    );
    assert_eq!(runs.len(), 1);
}

#[tokio::test]
async fn a_stranded_automation_run_is_reconciled_as_failed() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let saved = ok_or_panic(
        store
            .upsert_automation(
                None,
                None,
                "On end",
                true,
                &AutomationTrigger::Manual,
                &[],
                &[],
                None,
            )
            .await,
        "upsert_automation",
    );
    let event = serde_json::json!({"kind": "manual"});
    let started = ok_or_panic(
        store
            .begin_automation_run(&saved.automation.id, "manual:1", &event)
            .await,
        "begin",
    );
    let Some(run) = started else {
        panic!("the run starts");
    };

    let stranded = ok_or_panic(store.reconcile_automation_runs().await, "reconcile");
    assert_eq!(stranded, 1);
    let runs = ok_or_panic(
        store
            .list_automation_runs(Some(&saved.automation.id), 10)
            .await,
        "runs",
    );
    let reconciled = match runs.first() {
        Some(run) => run,
        None => panic!("the run is listed"),
    };
    assert_eq!(reconciled.id, run.id);
    assert_eq!(reconciled.status, AutomationRunStatus::Failed);
    assert_eq!(reconciled.detail.as_deref(), Some("interrupted by restart"));
    assert!(reconciled.finished_at.is_some());
    // Nothing is left running, so a second pass finds nothing.
    assert_eq!(
        ok_or_panic(store.reconcile_automation_runs().await, "reconcile again"),
        0
    );
}

#[tokio::test]
async fn a_workflow_run_saves_its_state_and_question() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let run_id = ok_or_panic(
        store
            .create_workflow_run("release", 1, "Release", "{\"cursor\":0}", None, None)
            .await,
        "create",
    );
    ok_or_panic(
        store
            .update_workflow_run(
                &run_id,
                kingscode_protocol::WorkflowRunStatus::Waiting,
                Some("waiting for an answer"),
                None,
                "{\"cursor\":1}",
                0,
                None,
            )
            .await,
        "update",
    );
    let run = ok_or_panic(store.get_workflow_run(&run_id).await, "get");
    assert_eq!(run.status, kingscode_protocol::WorkflowRunStatus::Waiting);
    let state = ok_or_panic(store.get_workflow_run_state(&run_id).await, "state");
    assert_eq!(state, serde_json::json!({"cursor": 1}));

    let request = serde_json::json!({"title": "Ship it?", "choices": []});
    assert!(ok_or_panic(
        store
            .ask_workflow_question(&run_id, "ship", &request, None, None)
            .await,
        "ask"
    ));
    // Asking again is not a new question.
    assert!(!ok_or_panic(
        store
            .ask_workflow_question(&run_id, "ship", &request, None, None)
            .await,
        "ask again"
    ));
    assert_eq!(
        ok_or_panic(store.open_workflow_questions().await, "open").len(),
        1
    );
    assert!(ok_or_panic(
        store
            .answer_workflow_question(&run_id, "ship", &serde_json::json!({"choice": "yes"}))
            .await,
        "answer"
    ));
    assert_eq!(
        ok_or_panic(store.open_workflow_questions().await, "open").len(),
        0
    );
    assert_eq!(
        ok_or_panic(
            store.workflow_question_answer(&run_id, "ship").await,
            "read"
        ),
        Some(serde_json::json!({"choice": "yes"}))
    );
}

#[tokio::test]
async fn counts_add_up_paused_runs_and_open_questions() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let paused = ok_or_panic(
        store
            .create_workflow_run("w", 1, "W", "{}", None, None)
            .await,
        "create",
    );
    ok_or_panic(
        store
            .update_workflow_run(
                &paused,
                kingscode_protocol::WorkflowRunStatus::Paused,
                Some("step failed"),
                None,
                "{}",
                1,
                None,
            )
            .await,
        "update",
    );
    let done = ok_or_panic(
        store
            .create_workflow_run("w", 1, "W", "{}", None, None)
            .await,
        "create",
    );
    ok_or_panic(
        store
            .update_workflow_run(
                &done,
                kingscode_protocol::WorkflowRunStatus::Completed,
                None,
                Some(&serde_json::json!({"ok": true})),
                "{}",
                0,
                None,
            )
            .await,
        "update",
    );
    let counts = ok_or_panic(store.workflow_run_counts().await, "counts");
    assert_eq!(counts.needs_you, 1);
    assert_eq!(counts.active, 1);
    assert_eq!(counts.total, 2);
}

#[tokio::test]
async fn a_manual_run_leaves_the_schedule_and_refuses_to_overlap() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;
    // Disabled tasks have no next run; a manual run still works on them.
    let saved = save_task(&store, &project_id, "Manual", None).await;

    let claim = ok_or_panic(
        store.claim_manual_scheduled_task_run(&saved.task.id).await,
        "manual claim",
    );
    let Some(claim) = claim else {
        panic!("a manual run starts on a task with no next run");
    };
    assert!(claim.manual);
    assert_eq!(claim.task.next_run_at_ms, None);
    assert_eq!(
        claim.task.task.last_run_status,
        ScheduledTaskRunStatus::Running
    );

    // While it is going, another manual run is refused.
    let again = ok_or_panic(
        store.claim_manual_scheduled_task_run(&saved.task.id).await,
        "manual claim again",
    );
    assert!(again.is_none());

    ok_or_panic(
        store
            .finish_scheduled_task_run(&claim.run_id, &saved.task.id, None, true, None)
            .await,
        "finish",
    );
    let after = ok_or_panic(
        store.claim_manual_scheduled_task_run(&saved.task.id).await,
        "manual claim after finish",
    );
    assert!(after.is_some());

    // A missing task is an error, not "busy".
    assert!(
        store
            .claim_manual_scheduled_task_run("missing")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_task_keeps_its_workspace_strategy() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;
    let saved = save_task(&store, &project_id, "Worktree", Some(1_000)).await;
    let expected = serde_json::json!({ "type": "worktree", "baseRef": "main" });
    assert_eq!(saved.workspace_strategy, expected);
    assert_eq!(saved.task.workspace_strategy, expected);

    let reloaded = ok_or_panic(store.get_scheduled_task(&saved.task.id).await, "get");
    assert_eq!(reloaded.task.thread_id, None);
}

#[tokio::test]
async fn saving_a_task_without_a_thread_unbinds_it() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;
    let saved = save_task(&store, &project_id, "Bound", None).await;
    let thread = ok_or_panic(
        store
            .create_thread(
                kingscode_protocol::ThreadCreateParams {
                    id: None,
                    project_id: project_id.clone(),
                    title: Some("t".to_string()),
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
    ok_or_panic(
        store
            .bind_scheduled_task_thread_if_unset(&saved.task.id, &thread.id)
            .await,
        "bind",
    );
    let bound = ok_or_panic(store.get_scheduled_task(&saved.task.id).await, "get");
    assert_eq!(bound.task.thread_id.as_deref(), Some(thread.id.as_str()));

    // The RPC resolves "unbind" to no thread; the store must clear it, not keep the old one.
    let unbound = ok_or_panic(
        store
            .upsert_scheduled_task(
                Some(&saved.task.id),
                &project_id,
                "Bound",
                "prompt",
                true,
                &ScheduledTaskSchedule::Interval { every_ms: 60_000 },
                None,
                TaskThreadMode::Continue,
                &serde_json::json!({ "type": "root" }),
                &model(),
                RuntimeMode::FullAccess,
                InteractionMode::Default,
                "user",
                "web",
                None,
                None,
                None,
                None,
            )
            .await,
        "upsert unbind",
    );
    assert_eq!(unbound.task.thread_id, None);
}

#[tokio::test]
async fn a_cancelled_workflow_run_is_not_overwritten_and_drops_its_questions() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let run_id = ok_or_panic(
        store
            .create_workflow_run("w", 1, "W", "{}", None, None)
            .await,
        "create",
    );
    ok_or_panic(
        store
            .ask_workflow_question(&run_id, "ship", &serde_json::json!({}), None, None)
            .await,
        "ask",
    );
    ok_or_panic(store.cancel_workflow_run(&run_id, "stop").await, "cancel");

    // A pass that was on a step finishes afterwards and tries to record its outcome.
    ok_or_panic(
        store
            .update_workflow_run(
                &run_id,
                kingscode_protocol::WorkflowRunStatus::Completed,
                None,
                None,
                "{}",
                0,
                None,
            )
            .await,
        "late update",
    );
    let run = ok_or_panic(store.get_workflow_run(&run_id).await, "get");
    assert_eq!(run.status, kingscode_protocol::WorkflowRunStatus::Cancelled);
    assert_eq!(run.detail.as_deref(), Some("stop"));
    assert!(ok_or_panic(store.open_workflow_questions().await, "questions").is_empty());
    assert!(!ok_or_panic(store.active_workflow_run_ids().await, "active").contains(&run_id));

    // Cancelling a finished run leaves it alone; a missing run is an error.
    ok_or_panic(
        store.cancel_workflow_run(&run_id, "again").await,
        "cancel again",
    );
    let run = ok_or_panic(store.get_workflow_run(&run_id).await, "get again");
    assert_eq!(run.detail.as_deref(), Some("stop"));
    assert!(store.cancel_workflow_run("missing", "x").await.is_err());
}

#[tokio::test]
async fn a_user_message_leads_to_the_turn_it_started() {
    let data = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let proj = ok_or_panic(tempfile::TempDir::new(), "tempdir");
    let store = open_store(&data).await;
    let project_id = project(&store, &proj).await;
    let thread = ok_or_panic(
        store
            .create_thread(
                kingscode_protocol::ThreadCreateParams {
                    id: None,
                    project_id,
                    title: Some("t".to_string()),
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
        ok_or_panic(
            store.turn_for_user_message(&thread.id, "m1").await,
            "before"
        ),
        None
    );
    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                kingscode_protocol::DurableEvent::UserMessage {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    message_id: "m1".to_string(),
                    text: "hi".to_string(),
                    attachments: Vec::new(),
                    context_json: None,
                },
            )
            .await,
        "append",
    );
    assert_eq!(
        ok_or_panic(store.turn_for_user_message(&thread.id, "m1").await, "after"),
        Some(turn.id)
    );
    assert_eq!(
        ok_or_panic(
            store.turn_for_user_message(&thread.id, "other").await,
            "other"
        ),
        None
    );
}
