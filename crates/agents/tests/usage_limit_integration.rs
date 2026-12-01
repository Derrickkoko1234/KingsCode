//! A turn stopped by a usage limit fails as one (class and reset time), is recorded on the
//! thread, and an ordinary rate limit does not; for the native Claude Code actor
//! (`fake-claude-cli`) and ACP agents (`fake-acp-agent`).

use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kingscode_agents::AgentManager;
use kingscode_core::{CoreDb, CoreStore, ThreadBroadcastItem};
use kingscode_env::EnvResolver;
use kingscode_protocol::{
    AppSettings, DurableEvent, ProjectAddParams, ThreadCreateParams, TurnFailureClass,
};
use kingscode_test_fixtures::{fake_acp_agent_bin_path, fake_claude_cli_bin_path};

/// 2100-01-01 in epoch ms: what `fake-claude-cli` reports as the reset.
const FAKE_CLAUDE_RESET_AT_MS: i64 = 4_102_444_800_000;

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

struct Fixture {
    _data_dir: tempfile::TempDir,
    _proj_dir: tempfile::TempDir,
    store: CoreStore,
    manager: Arc<AgentManager>,
    thread_id: String,
}

async fn setup(agent_id: &str, fake_bin: PathBuf) -> Fixture {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db);
    let env_resolver = EnvResolver::new(
        data_dir.path().to_path_buf(),
        AppSettings::default().acp_agents,
    );
    let manager = AgentManager::new(store.clone(), env_resolver, None);
    manager.set_agent_override(
        agent_id,
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("LimitRepo".to_string()),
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
                    provider_agent_id: Some(agent_id.to_string()),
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
                agent_id,
            )
            .await,
        "create_thread",
    );
    Fixture {
        _data_dir: data_dir,
        _proj_dir: proj_dir,
        store,
        manager,
        thread_id: thread.id,
    }
}

impl Fixture {
    /// Sends `text` and returns the `TurnFailed` it ends in.
    async fn send_and_fail(&self, text: &str) -> DurableEvent {
        let mut sub = ok_or_panic(
            self.store.subscribe_thread(&self.thread_id, 0).await,
            "subscribe",
        );
        ok_or_panic(
            self.manager
                .send_turn(
                    &self.thread_id,
                    text.to_string(),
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
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match tokio::time::timeout_at(deadline, sub.live_rx.recv()).await {
                Ok(Ok(ThreadBroadcastItem::Durable(rec)))
                    if matches!(rec.event, DurableEvent::TurnFailed { .. }) =>
                {
                    return rec.event;
                }
                Ok(Ok(_)) => continue,
                Ok(Err(err)) => panic!("broadcast error: {err}"),
                Err(_) => panic!("timed out waiting for the turn to fail"),
            }
        }
    }

    async fn usage_limit_reset_at_ms(&self) -> Option<Option<i64>> {
        let thread = ok_or_panic(self.store.get_thread(&self.thread_id).await, "get_thread");
        thread.usage_limit.map(|limit| limit.reset_at_ms)
    }
}

#[tokio::test]
async fn claude_usage_limit_fails_the_turn_as_a_limit_with_its_reset() {
    let fx = setup(
        "claude-code",
        ok_or_panic(fake_claude_cli_bin_path(), "fake-claude-cli"),
    )
    .await;

    let failed = fx.send_and_fail("trigger_usage_limit").await;
    let DurableEvent::TurnFailed {
        failure_class,
        usage_limit_reset_at_ms,
        auth_required,
        message,
        ..
    } = failed
    else {
        panic!("expected TurnFailed");
    };
    assert_eq!(failure_class, Some(TurnFailureClass::UsageLimit));
    assert_eq!(usage_limit_reset_at_ms, Some(FAKE_CLAUDE_RESET_AT_MS));
    assert!(!auth_required);
    assert!(
        message.starts_with("You've hit your 5-hour limit"),
        "{message}"
    );
    assert_eq!(
        fx.usage_limit_reset_at_ms().await,
        Some(Some(FAKE_CLAUDE_RESET_AT_MS))
    );

    // The next turn is ordinary, and clears the limited state.
    let failed = fx.send_and_fail("trigger_plain_rate_limit").await;
    assert!(matches!(
        failed,
        DurableEvent::TurnFailed {
            failure_class: None,
            usage_limit_reset_at_ms: None,
            ..
        }
    ));
    assert_eq!(fx.usage_limit_reset_at_ms().await, None);
    fx.manager.shutdown_all().await;
}

#[tokio::test]
async fn acp_usage_limit_fails_the_turn_as_a_limit_and_a_plain_rate_limit_does_not() {
    let fx = setup(
        "opencode",
        ok_or_panic(fake_acp_agent_bin_path(), "fake-acp-agent"),
    )
    .await;

    let failed = fx.send_and_fail("trigger_usage_limit").await;
    let DurableEvent::TurnFailed {
        failure_class,
        usage_limit_reset_at_ms,
        message,
        ..
    } = failed
    else {
        panic!("expected TurnFailed");
    };
    assert_eq!(failure_class, Some(TurnFailureClass::UsageLimit));
    // This error has no reset time and the agent is not Codex, so none is guessed.
    assert_eq!(usage_limit_reset_at_ms, None);
    assert!(
        message.starts_with("You've hit your usage limit."),
        "{message}"
    );
    assert_eq!(fx.usage_limit_reset_at_ms().await, Some(None));

    let failed = fx.send_and_fail("trigger_plain_rate_limit").await;
    assert!(matches!(
        failed,
        DurableEvent::TurnFailed {
            failure_class: None,
            ..
        }
    ));
    assert_eq!(fx.usage_limit_reset_at_ms().await, None);
    fx.manager.shutdown_all().await;
}
