//! Usage-limit state on a thread: recorded with the failed turn, chosen recovery, cleared by a new
//! turn, kept across a reload, and left correct by crash reconciliation.

use std::fmt::Debug;

use kingscode_core::{CoreDb, CoreError, CoreStore, reconcile_on_startup};
use kingscode_protocol::{
    DurableEvent, ProjectAddParams, Thread, ThreadCreateParams, TurnFailureClass, TurnStatus,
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

async fn store_with_thread(
    data_dir: &tempfile::TempDir,
    proj_dir: &tempfile::TempDir,
) -> (CoreStore, Thread) {
    let store = open_store(data_dir).await;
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
    (store, thread)
}

/// Starts a turn and ends it with a failure; returns the turn id.
async fn fail_turn(
    store: &CoreStore,
    thread_id: &str,
    failure_class: Option<TurnFailureClass>,
    reset_at_ms: Option<i64>,
) -> String {
    let turn = ok_or_panic(store.create_turn(thread_id).await, "create_turn");
    ok_or_panic(
        store
            .finish_turn(&turn.id, TurnStatus::Failed, None, None, None)
            .await,
        "finish_turn",
    );
    ok_or_panic(
        store
            .append_durable_event(
                thread_id,
                Some(&turn.id),
                DurableEvent::TurnFailed {
                    thread_id: thread_id.to_string(),
                    turn_id: turn.id.clone(),
                    message: "You've hit your limit".to_string(),
                    auth_required: false,
                    failure_class,
                    usage_limit_reset_at_ms: reset_at_ms,
                    finished_at_ms: 1,
                },
            )
            .await,
        "append TurnFailed",
    );
    turn.id
}

async fn complete_turn(store: &CoreStore, thread_id: &str) {
    let turn = ok_or_panic(store.create_turn(thread_id).await, "create_turn");
    ok_or_panic(
        store
            .finish_turn(&turn.id, TurnStatus::Completed, None, None, None)
            .await,
        "finish_turn",
    );
    ok_or_panic(
        store
            .append_durable_event(
                thread_id,
                Some(&turn.id),
                DurableEvent::TurnCompleted {
                    thread_id: thread_id.to_string(),
                    turn_id: turn.id.clone(),
                    stop_reason: "end_turn".to_string(),
                    finished_at_ms: 1,
                },
            )
            .await,
        "append TurnCompleted",
    );
}

async fn reload(store: &CoreStore, thread_id: &str) -> Thread {
    ok_or_panic(store.get_thread(thread_id).await, "get_thread")
}

const RESET_AT_MS: i64 = 4_102_444_800_000; // 2100-01-01, always in the future.

#[tokio::test]
async fn usage_limit_failure_records_the_limit_and_a_plain_failure_does_not() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;

    fail_turn(&store, &thread.id, None, None).await;
    assert_eq!(reload(&store, &thread.id).await.usage_limit, None);

    let turn_id = fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;
    let limited = reload(&store, &thread.id).await;
    let Some(limit) = limited.usage_limit else {
        panic!("the thread should be limited");
    };
    assert_eq!(limit.turn_id, turn_id);
    assert_eq!(limit.reset_at_ms, Some(RESET_AT_MS));
    assert_eq!(limit.auto_resume, None);
    assert!(!limit.snooze);
    assert_eq!(limit.resume_attempts, 0);
}

#[tokio::test]
async fn a_limit_without_a_known_reset_is_still_recorded() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;
    fail_turn(&store, &thread.id, Some(TurnFailureClass::UsageLimit), None).await;
    let Some(limit) = reload(&store, &thread.id).await.usage_limit else {
        panic!("the thread should be limited");
    };
    assert_eq!(limit.reset_at_ms, None);
}

#[tokio::test]
async fn a_new_turn_clears_the_limit_and_the_snooze_it_set() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;
    let turn_id = fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;
    let snoozed = ok_or_panic(
        store
            .set_limit_recovery(&thread.id, &turn_id, RESET_AT_MS, Some(true), Some(true))
            .await,
        "set_limit_recovery",
    );
    assert_eq!(
        snoozed
            .organization
            .as_deref()
            .and_then(|o| o.snoozed_until_ms),
        Some(RESET_AT_MS)
    );

    ok_or_panic(store.create_turn(&thread.id).await, "manual turn");
    let after = reload(&store, &thread.id).await;
    assert_eq!(after.usage_limit, None);
    assert_eq!(
        after
            .organization
            .as_deref()
            .and_then(|o| o.snoozed_until_ms),
        None
    );
}

#[tokio::test]
async fn recovery_choices_persist_validate_and_undo_only_their_own_snooze() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;
    let turn_id = fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;

    // A change for another turn or reset time is stale.
    for (turn, reset) in [
        ("other-turn", RESET_AT_MS),
        (turn_id.as_str(), RESET_AT_MS + 1),
    ] {
        let stale = store
            .set_limit_recovery(&thread.id, turn, reset, Some(true), None)
            .await;
        assert!(
            matches!(stale, Err(CoreError::InvalidState(_))),
            "{stale:?}"
        );
    }
    let resumed = ok_or_panic(
        store
            .set_limit_recovery(&thread.id, &turn_id, RESET_AT_MS, Some(true), None)
            .await,
        "auto-resume",
    );
    assert_eq!(
        resumed.usage_limit.as_deref().map(|l| l.auto_resume),
        Some(Some(true))
    );

    ok_or_panic(
        store
            .set_limit_recovery(&thread.id, &turn_id, RESET_AT_MS, None, Some(true))
            .await,
        "snooze",
    );
    // A different snooze the user set later is not undone by waking the recovery's snooze.
    ok_or_panic(
        store
            .organize_thread(
                &thread.id,
                kingscode_protocol::ThreadOrganizeAction::Snooze {
                    snoozed_until_ms: RESET_AT_MS + 5,
                },
            )
            .await,
        "custom snooze",
    );
    let woken = ok_or_panic(
        store
            .set_limit_recovery(&thread.id, &turn_id, RESET_AT_MS, None, Some(false))
            .await,
        "wake",
    );
    assert_eq!(
        woken
            .organization
            .as_deref()
            .and_then(|o| o.snoozed_until_ms),
        Some(RESET_AT_MS + 5)
    );
    assert_eq!(woken.usage_limit.as_deref().map(|l| l.snooze), Some(false));
    // The auto-resume choice survived the snooze changes.
    assert_eq!(
        woken.usage_limit.as_deref().map(|l| l.auto_resume),
        Some(Some(true))
    );
}

#[tokio::test]
async fn snoozing_until_a_reset_that_has_passed_is_refused() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;
    let turn_id = fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(1_000),
    )
    .await;
    let refused = store
        .set_limit_recovery(&thread.id, &turn_id, 1_000, None, Some(true))
        .await;
    assert!(
        matches!(refused, Err(CoreError::InvalidInput(_))),
        "{refused:?}"
    );
    // Resuming is still allowed: that is how "Resume now" works.
    assert!(
        store
            .set_limit_recovery(&thread.id, &turn_id, 1_000, Some(true), None)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn the_limit_and_the_choice_survive_a_reload_of_the_database() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let thread_id = {
        let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;
        let turn_id = fail_turn(
            &store,
            &thread.id,
            Some(TurnFailureClass::UsageLimit),
            Some(RESET_AT_MS),
        )
        .await;
        ok_or_panic(
            store
                .set_limit_recovery(&thread.id, &turn_id, RESET_AT_MS, Some(true), None)
                .await,
            "auto-resume",
        );
        thread.id
    };
    let store = open_store(&data_dir).await;
    let Some(limit) = reload(&store, &thread_id).await.usage_limit else {
        panic!("the limit should survive a reopen");
    };
    assert_eq!(limit.reset_at_ms, Some(RESET_AT_MS));
    assert_eq!(limit.auto_resume, Some(true));
}

#[tokio::test]
async fn an_automatic_resume_keeps_its_chain_and_any_other_turn_starts_a_new_one() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;
    let first = fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;
    ok_or_panic(
        store
            .set_limit_recovery(&thread.id, &first, RESET_AT_MS, Some(true), None)
            .await,
        "auto-resume",
    );

    // The resume claims the limited turn once.
    assert!(ok_or_panic(
        store.begin_usage_limit_resume(&thread.id, &first).await,
        "begin"
    ));
    ok_or_panic(store.create_turn(&thread.id).await, "resume turn");
    // It ran into the limit again: the choice and attempt count carried over.
    let second_turn = ok_or_panic(store.get_thread(&thread.id).await, "get").latest_turn_id;
    let Some(second) = second_turn else {
        panic!("the resume turn exists");
    };
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&second),
                DurableEvent::TurnFailed {
                    thread_id: thread.id.clone(),
                    turn_id: second.clone(),
                    message: "limit".to_string(),
                    auth_required: false,
                    failure_class: Some(TurnFailureClass::UsageLimit),
                    usage_limit_reset_at_ms: Some(RESET_AT_MS + 10),
                    finished_at_ms: 2,
                },
            )
            .await,
        "second limit",
    );
    let Some(limit) = reload(&store, &thread.id).await.usage_limit else {
        panic!("limited again");
    };
    assert_eq!(limit.turn_id, second);
    assert_eq!(limit.resume_attempts, 1);
    assert_eq!(limit.auto_resume, Some(true));
    // The first turn's claim is gone: it cannot be claimed twice.
    assert!(!ok_or_panic(
        store.begin_usage_limit_resume(&thread.id, &first).await,
        "begin again"
    ));

    // A turn the user starts is a fresh start.
    ok_or_panic(store.create_turn(&thread.id).await, "manual turn");
    complete_turn(&store, &thread.id).await;
    fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;
    let Some(fresh) = reload(&store, &thread.id).await.usage_limit else {
        panic!("limited again");
    };
    assert_eq!(fresh.resume_attempts, 0);
    assert_eq!(fresh.auto_resume, None);
}

#[tokio::test]
async fn a_completed_resume_ends_the_chain() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;
    let first = fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;
    assert!(ok_or_panic(
        store.begin_usage_limit_resume(&thread.id, &first).await,
        "begin"
    ));
    complete_turn(&store, &thread.id).await;
    // Limited again later: no leftover attempts or choice from the finished chain.
    fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;
    let Some(limit) = reload(&store, &thread.id).await.usage_limit else {
        panic!("limited");
    };
    assert_eq!(limit.resume_attempts, 0);
}

#[tokio::test]
async fn aborting_a_resume_can_refund_the_attempt_and_reconcile_clears_in_flight_marks() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;
    let turn_id = fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;

    ok_or_panic(
        store.begin_usage_limit_resume(&thread.id, &turn_id).await,
        "begin",
    );
    ok_or_panic(
        store.abort_usage_limit_resume(&thread.id, true).await,
        "refund",
    );
    let Some(refunded) = reload(&store, &thread.id).await.usage_limit else {
        panic!("still limited");
    };
    assert_eq!(refunded.resume_attempts, 0);

    ok_or_panic(
        store.begin_usage_limit_resume(&thread.id, &turn_id).await,
        "begin",
    );
    ok_or_panic(
        store.abort_usage_limit_resume(&thread.id, false).await,
        "keep",
    );
    let Some(kept) = reload(&store, &thread.id).await.usage_limit else {
        panic!("still limited");
    };
    assert_eq!(kept.resume_attempts, 1);

    // A crash after `begin` but before the turn started leaves the mark set; reconcile clears
    // it without touching the limit itself.
    ok_or_panic(
        store.begin_usage_limit_resume(&thread.id, &turn_id).await,
        "begin",
    );
    ok_or_panic(reconcile_on_startup(&store).await, "reconcile");
    let after = reload(&store, &thread.id).await;
    let Some(limit) = after.usage_limit else {
        panic!("reconcile must keep the limit");
    };
    assert_eq!(limit.turn_id, turn_id);
    assert_eq!(limit.resume_attempts, 2);
    // A turn the user starts now is not mistaken for the cut-short resume.
    ok_or_panic(store.create_turn(&thread.id).await, "manual turn");
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                None,
                DurableEvent::TurnFailed {
                    thread_id: thread.id.clone(),
                    turn_id: "t".to_string(),
                    message: "limit".to_string(),
                    auth_required: false,
                    failure_class: Some(TurnFailureClass::UsageLimit),
                    usage_limit_reset_at_ms: None,
                    finished_at_ms: 2,
                },
            )
            .await,
        "limit again",
    );
    let Some(limit) = reload(&store, &thread.id).await.usage_limit else {
        panic!("limited again");
    };
    assert_eq!(limit.resume_attempts, 0);
}

#[tokio::test]
async fn turn_failed_events_stored_before_failure_classes_still_decode() {
    let old = r#"{"kind":"turn_failed","thread_id":"t","turn_id":"u","message":"m","auth_required":false,"finished_at_ms":3}"#;
    let event: DurableEvent = ok_or_panic(serde_json::from_str(old), "decode old TurnFailed");
    assert!(matches!(
        event,
        DurableEvent::TurnFailed {
            failure_class: None,
            usage_limit_reset_at_ms: None,
            ..
        }
    ));
}

#[tokio::test]
async fn the_snooze_setting_snoozes_a_thread_when_it_becomes_limited_and_waking_sticks() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;

    // Off by default: the limit is recorded without a snooze.
    fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;
    let plain = reload(&store, &thread.id).await;
    assert_eq!(
        plain
            .organization
            .as_deref()
            .and_then(|o| o.snoozed_until_ms),
        None
    );

    ok_or_panic(
        store
            .set_ui_settings(&serde_json::json!({ "snoozeLimitedThreads": true }))
            .await,
        "set_ui_settings",
    );
    let turn_id = fail_turn(
        &store,
        &thread.id,
        Some(TurnFailureClass::UsageLimit),
        Some(RESET_AT_MS),
    )
    .await;
    let snoozed = reload(&store, &thread.id).await;
    assert_eq!(
        snoozed
            .organization
            .as_deref()
            .and_then(|o| o.snoozed_until_ms),
        Some(RESET_AT_MS)
    );
    assert_eq!(snoozed.usage_limit.as_deref().map(|l| l.snooze), Some(true));

    // The user wakes it: the snooze is not applied again.
    ok_or_panic(
        store
            .set_limit_recovery(&thread.id, &turn_id, RESET_AT_MS, None, Some(false))
            .await,
        "wake",
    );
    let woken = reload(&store, &thread.id).await;
    assert_eq!(
        woken
            .organization
            .as_deref()
            .and_then(|o| o.snoozed_until_ms),
        None
    );
    assert_eq!(woken.usage_limit.as_deref().map(|l| l.snooze), Some(false));

    // A limit with no known reset has nothing to snooze until.
    fail_turn(&store, &thread.id, Some(TurnFailureClass::UsageLimit), None).await;
    let unknown = reload(&store, &thread.id).await;
    assert_eq!(
        unknown
            .organization
            .as_deref()
            .and_then(|o| o.snoozed_until_ms),
        None
    );
}

#[tokio::test]
async fn the_migration_leaves_existing_threads_unlimited() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let (store, thread) = store_with_thread(&data_dir, &proj_dir).await;

    // A row as it is after `ALTER TABLE ... ADD COLUMN`: every new column at its default.
    let row = ok_or_panic(
        sqlx::query(
            "SELECT usage_limit_turn_id, usage_limit_reset_at_ms, limit_auto_resume, limit_snooze, \
             limit_resume_attempts, limit_resume_pending FROM threads WHERE id = ?",
        )
        .bind(&thread.id)
        .fetch_one(store.db().reader())
        .await,
        "read the new columns",
    );
    use sqlx::Row;
    assert_eq!(
        ok_or_panic(row.try_get::<Option<String>, _>(0), "turn id"),
        None
    );
    assert_eq!(ok_or_panic(row.try_get::<Option<i64>, _>(1), "reset"), None);
    assert_eq!(
        ok_or_panic(row.try_get::<Option<i64>, _>(2), "auto resume"),
        None
    );
    assert_eq!(ok_or_panic(row.try_get::<i64, _>(3), "snooze"), 0);
    assert_eq!(ok_or_panic(row.try_get::<i64, _>(4), "attempts"), 0);
    assert_eq!(ok_or_panic(row.try_get::<i64, _>(5), "pending"), 0);
    assert_eq!(reload(&store, &thread.id).await.usage_limit, None);
}
