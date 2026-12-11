use kingscode_core::{CoreDb, CoreStore};
use kingscode_protocol::{
    DurableEvent, InteractionMode, ProjectAddParams, RuntimeMode, ThreadCreateParams,
    ThreadSubagentMeta, WorkspaceMode,
};
use tempfile::TempDir;

fn ok<T, E: std::fmt::Display>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(v) => v,
        Err(err) => panic!("{ctx}: {err}"),
    }
}

#[tokio::test]
async fn persists_subagent_lineage_and_claims_completion_once() {
    let dir = ok(TempDir::new(), "tempdir");
    let db = ok(
        CoreDb::open(&dir.path().join("state.sqlite")).await,
        "open db",
    );
    let store = CoreStore::new(db);

    let project_root = dir.path().join("repo");
    ok(std::fs::create_dir_all(&project_root), "mkdir repo");
    let project = ok(
        store
            .add_project(ProjectAddParams {
                id: None,
                name: Some("Repo".to_string()),
                root_path: project_root.to_string_lossy().to_string(),
                setup_script: None,
            })
            .await,
        "add project",
    );

    let parent = ok(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Parent".to_string()),
                    provider: None,
                    provider_agent_id: Some("opencode".to_string()),
                    model: None,
                    workspace_mode: Some(WorkspaceMode::Local),
                    runtime_mode: Some(RuntimeMode::ApprovalRequired),
                    interaction_mode: Some(InteractionMode::Default),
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
        "create parent",
    );

    let meta = ThreadSubagentMeta {
        parent_thread_id: parent.id.clone(),
        task_id: "task-abc-123".to_string(),
        parent_turn_id: Some("turn-parent-1".to_string()),
        prompt: "Audit the auth module".to_string(),
        role: Some("research".to_string()),
        result_summary: None,
    };

    let child = ok(
        store
            .create_thread_with_subagent(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Auth audit".to_string()),
                    provider: None,
                    provider_agent_id: Some("opencode".to_string()),
                    model: Some("gpt-5".to_string()),
                    workspace_mode: Some(WorkspaceMode::Local),
                    runtime_mode: Some(RuntimeMode::ApprovalRequired),
                    interaction_mode: Some(InteractionMode::Default),
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                },
                "opencode",
                Some(meta.clone()),
            )
            .await,
        "create child",
    );

    assert_eq!(child.subagent.as_deref(), Some(&meta));

    let reloaded = ok(store.get_thread(&child.id).await, "reload child");
    assert_eq!(reloaded.subagent.as_deref(), Some(&meta));

    let by_task = ok(
        store.get_thread_by_delegated_task_id("task-abc-123").await,
        "lookup by task_id",
    );
    assert_eq!(
        by_task.as_ref().map(|t| t.id.as_str()),
        Some(child.id.as_str())
    );

    let children = ok(
        store.list_subagent_children(&parent.id).await,
        "list children",
    );
    assert_eq!(children.len(), 1);
    assert_eq!(
        children.first().map(|t| t.id.as_str()),
        Some(child.id.as_str())
    );

    let turn = ok(store.create_turn(&child.id).await, "create turn");
    ok(
        store
            .append_durable_event(
                &child.id,
                Some(&turn.id),
                DurableEvent::MessageCompleted {
                    thread_id: child.id.clone(),
                    turn_id: turn.id.clone(),
                    message_id: "msg-1".to_string(),
                    content_index: 0,
                    text: "Found 2 auth edge cases.".to_string(),
                },
            )
            .await,
        "append message",
    );
    let latest_text = ok(
        store.latest_assistant_message_text(&child.id).await,
        "latest assistant message",
    );
    assert_eq!(latest_text.as_deref(), Some("Found 2 auth edge cases."));

    let first_claim = ok(
        store
            .claim_delegated_completion(&child.id, Some("Found 2 auth edge cases."))
            .await,
        "first claim",
    );
    let claimed = match first_claim {
        Some(t) => t,
        None => panic!("expected first claim to succeed"),
    };
    assert_eq!(
        claimed
            .subagent
            .as_deref()
            .and_then(|s| s.result_summary.as_deref()),
        Some("Found 2 auth edge cases.")
    );

    let second_claim = ok(
        store
            .claim_delegated_completion(&child.id, Some("Updated summary"))
            .await,
        "second claim",
    );
    assert!(
        second_claim.is_none(),
        "completion should be delivered once"
    );

    let after = ok(
        store.get_thread(&child.id).await,
        "reload after second claim",
    );
    assert_eq!(
        after
            .subagent
            .as_deref()
            .and_then(|s| s.result_summary.as_deref()),
        Some("Updated summary")
    );

    // An unchanged summary must not re-publish ThreadUpdated: the completion watcher reacts to
    // that event, so publishing it again would loop forever.
    let mut global_rx = store.subscribe_global_threads();
    let repeat_claim = ok(
        store
            .claim_delegated_completion(&child.id, Some("Updated summary"))
            .await,
        "repeat claim with unchanged summary",
    );
    assert!(repeat_claim.is_none());
    assert!(
        global_rx.try_recv().is_err(),
        "unchanged summary should not publish ThreadUpdated"
    );

    // When the subagent runs again, its next result must reach the parent too.
    let rearmed = ok(
        store.rearm_delegated_completion(&child.id).await,
        "re-arm after a new run",
    );
    assert!(rearmed, "a delivered completion should be re-armed");
    assert!(
        global_rx.try_recv().is_err(),
        "re-arming should not publish events the completion watcher reacts to"
    );
    let rearmed_again = ok(
        store.rearm_delegated_completion(&child.id).await,
        "re-arm twice",
    );
    assert!(!rearmed_again, "an armed completion has nothing to clear");
    let next_run_claim = ok(
        store
            .claim_delegated_completion(&child.id, Some("Second run result"))
            .await,
        "claim after re-arm",
    );
    assert!(
        next_run_claim.is_some(),
        "the next run's completion should be delivered"
    );

    // Re-arming only applies to delegated subagents, never to the parent thread.
    let parent_rearmed = ok(
        store.rearm_delegated_completion(&parent.id).await,
        "re-arm a non-subagent thread",
    );
    assert!(!parent_rearmed);
}
