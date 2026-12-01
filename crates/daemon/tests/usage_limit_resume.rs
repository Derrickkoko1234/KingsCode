//! Auto-resume of threads a usage limit stopped, end to end against `fake-claude-cli`, with the
//! clock injected so no test sleeps until a reset.

use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use kingscode_agents::AgentManager;
use kingscode_core::{CoreDb, CoreStore, ThreadBroadcastItem};
use kingscode_daemon::usage_limit_resume::{ResumeScheduler, ResumeTiming};
use kingscode_env::EnvResolver;
use kingscode_protocol::{
    AppSettings, DurableEvent, ProjectAddParams, ThreadCreateParams, ThreadOrganizeAction,
};
use kingscode_test_fixtures::fake_claude_cli_bin_path;
use tokio::sync::broadcast::Receiver;

/// What `fake-claude-cli` reports as the reset for `trigger_usage_limit`: 2100-01-01.
const RESET_AT_MS: i64 = 4_102_444_800_000;
const GRACE_MS: i64 = 30_000;
const AGENT_ID: &str = "claude-code";

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

struct Fixture {
    proj_dir: tempfile::TempDir,
    _data_dir: tempfile::TempDir,
    store: CoreStore,
    manager: Arc<AgentManager>,
    scheduler: ResumeScheduler,
    thread_id: String,
    live: Receiver<ThreadBroadcastItem>,
}

/// A Claude Code thread the fake CLI has just stopped with a usage limit resetting at
/// `RESET_AT_MS`.
async fn limited_thread() -> Fixture {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);
    let env_resolver = EnvResolver::new(
        data_dir.path().to_path_buf(),
        AppSettings::default().acp_agents,
    );
    let manager = AgentManager::new(store.clone(), env_resolver, None);
    let fake_bin = ok_or_panic(fake_claude_cli_bin_path(), "fake-claude-cli");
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
                    project_id: project.id,
                    title: None,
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
    let sub = ok_or_panic(store.subscribe_thread(&thread.id, 0).await, "subscribe");
    let timing = ResumeTiming {
        reset_grace_ms: GRACE_MS,
        startup_delay_ms: 0,
        ..ResumeTiming::default()
    };
    let scheduler = ResumeScheduler::new(store.clone(), Arc::clone(&manager), timing, 0);
    let mut fixture = Fixture {
        proj_dir,
        _data_dir: data_dir,
        store,
        manager,
        scheduler,
        thread_id: thread.id,
        live: sub.live_rx,
    };
    ok_or_panic(
        fixture
            .manager
            .send_turn(
                &fixture.thread_id,
                "trigger_usage_limit".to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await,
        "send_turn",
    );
    fixture.next_turn_end().await;
    fixture
}

impl Fixture {
    /// Waits for the next turn to end and returns its event.
    async fn next_turn_end(&mut self) -> DurableEvent {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            match tokio::time::timeout_at(deadline, self.live.recv()).await {
                Ok(Ok(ThreadBroadcastItem::Durable(rec)))
                    if matches!(
                        rec.event,
                        DurableEvent::TurnCompleted { .. } | DurableEvent::TurnFailed { .. }
                    ) =>
                {
                    return rec.event;
                }
                Ok(Ok(_)) => continue,
                Ok(Err(err)) => panic!("broadcast error: {err}"),
                Err(_) => panic!("timed out waiting for a turn to end"),
            }
        }
    }

    async fn turn_count(&self) -> usize {
        ok_or_panic(self.store.list_turns(&self.thread_id).await, "list_turns").len()
    }

    async fn choose_auto_resume(&self) {
        let thread = ok_or_panic(self.store.get_thread(&self.thread_id).await, "get_thread");
        let Some(limit) = thread.usage_limit else {
            panic!("the thread should be limited");
        };
        ok_or_panic(
            self.store
                .set_limit_recovery(
                    &self.thread_id,
                    &limit.turn_id,
                    RESET_AT_MS,
                    Some(true),
                    None,
                )
                .await,
            "choose auto-resume",
        );
    }
}

#[tokio::test]
async fn resumes_once_after_the_reset_and_not_before() {
    let mut fx = limited_thread().await;
    fx.choose_auto_resume().await;
    assert_eq!(fx.turn_count().await, 1);

    // An hour before the reset: nothing happens, and the next look is at the reset plus grace.
    let next = fx.scheduler.tick(RESET_AT_MS - 3_600_000, false).await;
    assert_eq!(next, Some(RESET_AT_MS + GRACE_MS));
    assert_eq!(fx.turn_count().await, 1);

    // Past the reset: one continuation turn runs and clears the limit.
    fx.scheduler.tick(RESET_AT_MS + GRACE_MS + 1, false).await;
    let ended = fx.next_turn_end().await;
    assert!(
        matches!(ended, DurableEvent::TurnCompleted { .. }),
        "{ended:?}"
    );
    assert_eq!(fx.turn_count().await, 2);
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    assert_eq!(thread.usage_limit, None);

    // Looking again, now or later, never resumes it a second time.
    for now_ms in [RESET_AT_MS + GRACE_MS + 2, RESET_AT_MS + 86_400_000] {
        assert_eq!(fx.scheduler.tick(now_ms, true).await, None);
    }
    assert_eq!(fx.turn_count().await, 2);
    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn a_thread_without_a_choice_follows_the_global_setting() {
    let mut fx = limited_thread().await;
    let after_reset = RESET_AT_MS + GRACE_MS + 1;

    assert_eq!(fx.scheduler.tick(after_reset, false).await, None);
    assert_eq!(fx.turn_count().await, 1);

    fx.scheduler.tick(after_reset, true).await;
    fx.next_turn_end().await;
    assert_eq!(fx.turn_count().await, 2);
    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn an_archived_thread_is_not_resumed() {
    let mut fx = limited_thread().await;
    fx.choose_auto_resume().await;
    ok_or_panic(
        fx.store.archive_thread(&fx.thread_id, true).await,
        "archive_thread",
    );
    assert_eq!(
        fx.scheduler.tick(RESET_AT_MS + 86_400_000, true).await,
        None
    );
    assert_eq!(fx.turn_count().await, 1);
    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn a_snooze_past_the_reset_holds_the_resume_until_it_ends() {
    let mut fx = limited_thread().await;
    fx.choose_auto_resume().await;
    let snoozed_until_ms = RESET_AT_MS + 3_600_000;
    ok_or_panic(
        fx.store
            .organize_thread(
                &fx.thread_id,
                ThreadOrganizeAction::Snooze { snoozed_until_ms },
            )
            .await,
        "snooze",
    );

    let next = fx.scheduler.tick(RESET_AT_MS + GRACE_MS + 1, false).await;
    assert_eq!(next, Some(snoozed_until_ms));
    assert_eq!(fx.turn_count().await, 1);

    fx.scheduler.tick(snoozed_until_ms + 1, false).await;
    fx.next_turn_end().await;
    assert_eq!(fx.turn_count().await, 2);
    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn a_repeated_limit_backs_off_and_stops_at_the_cap() {
    let mut fx = limited_thread().await;
    fx.choose_auto_resume().await;
    // The account stays limited, so every resume hits the limit again.
    ok_or_panic(
        std::fs::write(fx.proj_dir.path().join(".fake-still-limited"), "1"),
        "write marker",
    );

    // Resume 1 at the reset plus grace.
    fx.scheduler.tick(RESET_AT_MS + GRACE_MS + 1, false).await;
    let ended = fx.next_turn_end().await;
    assert!(
        matches!(ended, DurableEvent::TurnFailed { .. }),
        "{ended:?}"
    );
    assert_eq!(fx.turn_count().await, 2);

    // The limit came back with the same reset: the next resume waits one more grace.
    let next = fx.scheduler.tick(RESET_AT_MS + GRACE_MS + 2, false).await;
    assert_eq!(next, Some(RESET_AT_MS + 2 * GRACE_MS));
    assert_eq!(fx.turn_count().await, 2, "too soon to try again");

    // Resume 2, then resume 3 after a longer wait.
    fx.scheduler
        .tick(RESET_AT_MS + 2 * GRACE_MS + 1, false)
        .await;
    fx.next_turn_end().await;
    assert_eq!(fx.turn_count().await, 3);
    let next = fx
        .scheduler
        .tick(RESET_AT_MS + 2 * GRACE_MS + 2, false)
        .await;
    assert_eq!(next, Some(RESET_AT_MS + GRACE_MS + 4 * GRACE_MS));

    fx.scheduler
        .tick(RESET_AT_MS + 5 * GRACE_MS + 1, false)
        .await;
    fx.next_turn_end().await;
    assert_eq!(fx.turn_count().await, 4);

    // Three automatic resumes ended in a limit again: it stops trying.
    assert_eq!(
        fx.scheduler.tick(RESET_AT_MS + 86_400_000, false).await,
        None
    );
    assert_eq!(fx.turn_count().await, 4);
    let thread = ok_or_panic(fx.store.get_thread(&fx.thread_id).await, "get_thread");
    let Some(limit) = thread.usage_limit else {
        panic!("the thread stays limited for a manual resume");
    };
    assert_eq!(limit.resume_attempts, 3);
    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn nothing_resumes_during_the_startup_delay() {
    let mut fx = limited_thread().await;
    fx.choose_auto_resume().await;
    let timing = ResumeTiming {
        reset_grace_ms: GRACE_MS,
        startup_delay_ms: 10_000,
        ..ResumeTiming::default()
    };
    // The daemon launched at RESET + 1h; the reset passed while it was closed.
    let launched_at_ms = RESET_AT_MS + 3_600_000;
    let mut scheduler = ResumeScheduler::new(
        fx.store.clone(),
        Arc::clone(&fx.manager),
        timing,
        launched_at_ms,
    );

    let next = scheduler.tick(launched_at_ms + 1, false).await;
    assert_eq!(next, Some(launched_at_ms + 10_000));
    assert_eq!(fx.turn_count().await, 1);

    scheduler.tick(launched_at_ms + 10_001, false).await;
    fx.next_turn_end().await;
    assert_eq!(fx.turn_count().await, 2);
    fx.manager.shutdown_all().await;
}
