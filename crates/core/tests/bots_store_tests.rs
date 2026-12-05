//! Integration tests for bot and notification persistence in `kingscode-core`.

use std::fmt::Debug;

use kingscode_core::bots::bot_slug_from_name;
use kingscode_core::{BotPatch, CoreDb, CoreError, CoreStore, NewBot, NewNotification};
use kingscode_protocol::{
    BotAvatar, BotRunStatus, BotTools, NotificationAction, NotificationLevel,
    NotificationSourceKind, Project, ProjectAddParams, RuntimeMode, TaskModelSelection, Thread,
    ThreadCreateParams,
};

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

fn new_bot(name: &str, home_root: &std::path::Path) -> NewBot {
    NewBot {
        name: name.to_string(),
        purpose: "Reviews pull requests".to_string(),
        avatar: None,
        project_ids: Vec::new(),
        model_selection: TaskModelSelection {
            agent_id: "opencode".to_string(),
            instance_id: None,
            model: None,
            options: None,
        },
        runtime_mode: RuntimeMode::Auto,
        home_root: home_root.to_path_buf(),
    }
}

async fn add_project_and_thread(store: &CoreStore) -> (Project, Thread) {
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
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
    (project, thread)
}

#[test]
fn slugs_lowercase_collapse_separators_and_cap() {
    assert_eq!(bot_slug_from_name("PR Reviewer!"), "pr-reviewer");
    assert_eq!(bot_slug_from_name("  "), "bot");
    assert_eq!(bot_slug_from_name(""), "bot");
    assert_eq!(bot_slug_from_name("---"), "bot");
    assert_eq!(bot_slug_from_name("Already_slugged"), "already-slugged");
    let long = bot_slug_from_name(&"a".repeat(60));
    assert_eq!(long.chars().count(), 40);
}

#[tokio::test]
async fn duplicate_names_get_numbered_slugs() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let first = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create first bot",
    );
    let second = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create second bot",
    );
    let third = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create third bot",
    );

    assert_eq!(first.slug, "pr-reviewer");
    assert_eq!(second.slug, "pr-reviewer-2");
    assert_eq!(third.slug, "pr-reviewer-3");
    assert_eq!(
        first.home_path,
        home_root
            .path()
            .join("pr-reviewer")
            .to_string_lossy()
            .into_owned()
    );
    assert_eq!(first.name, "PR Reviewer!");

    // A full-length slug is shortened so the numbered copy still fits in 40 characters.
    let long_name = "b".repeat(60);
    let long_first = ok_or_panic(
        store
            .create_bot(new_bot(&long_name, home_root.path()))
            .await,
        "create long bot",
    );
    let long_second = ok_or_panic(
        store
            .create_bot(new_bot(&long_name, home_root.path()))
            .await,
        "create second long bot",
    );
    assert_eq!(long_first.slug, "b".repeat(40));
    assert_eq!(long_second.slug, format!("{}-2", "b".repeat(38)));

    db.close().await;
}

#[tokio::test]
async fn update_bot_only_changes_given_fields() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let mut input = new_bot("PR Reviewer!", home_root.path());
    input.avatar = Some(BotAvatar {
        emoji: "🤖".to_string(),
        color: "#123456".to_string(),
    });
    let bot = ok_or_panic(store.create_bot(input).await, "create_bot");

    let renamed = ok_or_panic(
        store
            .update_bot(
                &bot.id,
                BotPatch {
                    name: Some("Reviewer".to_string()),
                    ..BotPatch::default()
                },
                home_root.path(),
            )
            .await,
        "update name",
    );
    assert_eq!(renamed.name, "Reviewer");
    assert_eq!(renamed.slug, "pr-reviewer");
    assert_eq!(renamed.purpose, "Reviews pull requests");
    assert_eq!(renamed.avatar, bot.avatar);
    assert_eq!(renamed.runtime_mode, RuntimeMode::Auto);

    let cleared = ok_or_panic(
        store
            .update_bot(
                &bot.id,
                BotPatch {
                    avatar: Some(None),
                    sidebar_order: Some(Some(3)),
                    ..BotPatch::default()
                },
                home_root.path(),
            )
            .await,
        "clear avatar",
    );
    assert_eq!(cleared.avatar, None);
    assert_eq!(cleared.sidebar_order, Some(3));
    assert_eq!(cleared.name, "Reviewer");

    let mut tools = BotTools::default();
    tools.github.write = true;
    let with_tools = ok_or_panic(
        store
            .update_bot(
                &bot.id,
                BotPatch {
                    tools: Some(tools),
                    sidebar_order: Some(None),
                    ..BotPatch::default()
                },
                home_root.path(),
            )
            .await,
        "update tools",
    );
    assert!(with_tools.tools.github.write);
    assert!(with_tools.tools.network);
    assert_eq!(with_tools.sidebar_order, None);

    match store
        .update_bot(
            &bot.id,
            BotPatch {
                name: Some("   ".to_string()),
                ..BotPatch::default()
            },
            home_root.path(),
        )
        .await
    {
        Err(CoreError::InvalidInput(_)) => {}
        Ok(_) => panic!("expected a blank name to be rejected"),
        Err(err) => panic!("expected InvalidInput, got: {err}"),
    }

    db.close().await;
}

#[tokio::test]
async fn resuming_a_bot_clears_its_failures() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create_bot",
    );
    // No store method records bot failures yet, so seed the chain directly.
    ok_or_panic(
        sqlx::query(
            "UPDATE bots SET consecutive_failures = 3, disabled_reason = 'failures' WHERE id = ?",
        )
        .bind(&bot.id)
        .execute(db.writer())
        .await,
        "seed failures",
    );

    let paused = ok_or_panic(
        store.set_bot_paused(&bot.id, true, home_root.path()).await,
        "pause bot",
    );
    assert!(paused.paused);
    assert_eq!(paused.consecutive_failures, 3);
    assert_eq!(paused.disabled_reason.as_deref(), Some("failures"));

    let resumed = ok_or_panic(
        store.set_bot_paused(&bot.id, false, home_root.path()).await,
        "resume bot",
    );
    assert!(!resumed.paused);
    assert_eq!(resumed.consecutive_failures, 0);
    assert_eq!(resumed.disabled_reason, None);

    db.close().await;
}

#[tokio::test]
async fn bot_threads_and_preamble() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create_bot",
    );
    let (_project, first) = add_project_and_thread(&store).await;
    let (_project, second) = add_project_and_thread(&store).await;
    let (_project, other) = add_project_and_thread(&store).await;

    let assigned = ok_or_panic(
        store
            .assign_thread_to_bot(&first.id, &bot.id, Some("You are the reviewer."))
            .await,
        "assign first thread",
    );
    assert_eq!(assigned.bot_id.as_deref(), Some(bot.id.as_str()));

    ok_or_panic(
        store.assign_thread_to_bot(&second.id, &bot.id, None).await,
        "assign second thread",
    );

    let threads = ok_or_panic(store.list_bot_threads(&bot.id).await, "list_bot_threads");
    assert_eq!(threads.len(), 2);
    let ids: Vec<&str> = threads.iter().map(|thread| thread.id.as_str()).collect();
    assert!(ids.contains(&first.id.as_str()));
    assert!(ids.contains(&second.id.as_str()));
    assert!(!ids.contains(&other.id.as_str()));

    let preamble = ok_or_panic(
        store.take_thread_pending_preamble(&first.id).await,
        "take preamble",
    );
    assert_eq!(preamble.as_deref(), Some("You are the reviewer."));
    let again = ok_or_panic(
        store.take_thread_pending_preamble(&first.id).await,
        "take preamble again",
    );
    assert_eq!(again, None);

    ok_or_panic(
        store
            .set_thread_pending_preamble(&first.id, Some("  "))
            .await,
        "set blank preamble",
    );
    let blank = ok_or_panic(
        store.take_thread_pending_preamble(&first.id).await,
        "take blank preamble",
    );
    assert_eq!(blank, None);

    db.close().await;
}

#[tokio::test]
async fn notifications_create_list_and_mark_read() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create_bot",
    );

    let first = ok_or_panic(
        store
            .create_notification(NewNotification {
                source_kind: NotificationSourceKind::Bot,
                source_id: Some(bot.id.clone()),
                level: NotificationLevel::Info,
                title: "  Reviewed a pull request  ".to_string(),
                body: None,
                actions: Vec::new(),
            })
            .await,
        "create first notification",
    );
    assert_eq!(first.title, "Reviewed a pull request");
    assert_eq!(first.read_at, None);

    let second = ok_or_panic(
        store
            .create_notification(NewNotification {
                source_kind: NotificationSourceKind::Automation,
                source_id: None,
                level: NotificationLevel::Error,
                title: "a".repeat(250),
                body: Some("b".repeat(5000)),
                actions: vec![NotificationAction::OpenThread {
                    thread_id: "t1".to_string(),
                }],
            })
            .await,
        "create second notification",
    );
    assert_eq!(second.title.chars().count(), 200);
    assert_eq!(
        second.body.as_deref().map(|body| body.chars().count()),
        Some(4000)
    );
    assert_eq!(second.actions.len(), 1);

    let listed = ok_or_panic(store.list_notifications(10).await, "list_notifications");
    assert_eq!(listed.len(), 2);
    assert_eq!(
        listed.first().map(|n| n.id.clone()),
        Some(second.id.clone())
    );

    assert_eq!(
        ok_or_panic(store.unread_notification_count().await, "unread"),
        2
    );
    assert_eq!(
        ok_or_panic(store.mark_notifications_read(&[]).await, "mark all"),
        0
    );
    let listed = ok_or_panic(store.list_notifications(10).await, "list after mark all");
    assert!(
        listed
            .iter()
            .all(|notification| notification.read_at.is_some())
    );

    let third = ok_or_panic(
        store
            .create_notification(NewNotification {
                source_kind: NotificationSourceKind::System,
                source_id: None,
                level: NotificationLevel::Success,
                title: "Done".to_string(),
                body: None,
                actions: Vec::new(),
            })
            .await,
        "create third notification",
    );
    assert_eq!(
        ok_or_panic(
            store.unread_notification_count().await,
            "unread after third"
        ),
        1
    );
    assert_eq!(
        ok_or_panic(
            store
                .mark_notifications_read(std::slice::from_ref(&third.id))
                .await,
            "mark one"
        ),
        0
    );
    let reread = ok_or_panic(
        store.get_notification(&third.id).await,
        "get third notification",
    );
    assert!(reread.read_at.is_some());

    match store
        .create_notification(NewNotification {
            source_kind: NotificationSourceKind::System,
            source_id: None,
            level: NotificationLevel::Info,
            title: "   ".to_string(),
            body: None,
            actions: Vec::new(),
        })
        .await
    {
        Err(CoreError::InvalidInput(_)) => {}
        Ok(_) => panic!("expected a blank title to be rejected"),
        Err(err) => panic!("expected InvalidInput, got: {err}"),
    }

    db.close().await;
}

#[tokio::test]
async fn bot_run_round_trip() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create_bot",
    );
    let (_project, thread) = add_project_and_thread(&store).await;

    let run = ok_or_panic(
        store
            .begin_bot_run(&bot.id, Some("automation-1"), Some("PR #12"))
            .await,
        "begin_bot_run",
    );
    assert_eq!(run.bot_id, bot.id);
    assert_eq!(run.automation_id.as_deref(), Some("automation-1"));
    assert_eq!(run.subject.as_deref(), Some("PR #12"));
    assert_eq!(run.thread_id, None);
    assert_eq!(run.status, BotRunStatus::Running);
    assert_eq!(run.finished_at, None);

    ok_or_panic(
        store.set_bot_run_thread(&run.id, &thread.id).await,
        "set_bot_run_thread",
    );

    let long_summary = "s".repeat(1200);
    let long_error = "e".repeat(2100);
    let finished = ok_or_panic(
        store
            .finish_bot_run(
                &run.id,
                BotRunStatus::Done,
                Some(&long_summary),
                Some(&long_error),
            )
            .await,
        "finish_bot_run",
    );
    assert_eq!(finished.status, BotRunStatus::Done);
    assert_eq!(finished.thread_id.as_deref(), Some(thread.id.as_str()));
    assert_eq!(
        finished.summary.as_deref().map(|text| text.chars().count()),
        Some(1000)
    );
    assert_eq!(
        finished.error.as_deref().map(|text| text.chars().count()),
        Some(2000)
    );
    assert!(finished.finished_at.is_some());

    let reread = ok_or_panic(store.get_bot_run(&run.id).await, "get_bot_run");
    assert_eq!(reread, finished);

    db.close().await;
}

#[tokio::test]
async fn list_bot_runs_orders_newest_first_and_clamps_limit() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create_bot",
    );

    let mut ids = Vec::new();
    for index in 0..3 {
        let run = ok_or_panic(
            store
                .begin_bot_run(&bot.id, None, Some(&format!("subject {index}")))
                .await,
            "begin_bot_run",
        );
        ids.push(run.id);
    }

    let newest_two = ok_or_panic(store.list_bot_runs(&bot.id, 2).await, "list limit 2");
    assert_eq!(newest_two.len(), 2);
    let newest: Vec<&str> = newest_two.iter().map(|run| run.id.as_str()).collect();
    let expected_newest: Vec<&str> = ids.iter().rev().take(2).map(String::as_str).collect();
    assert_eq!(newest, expected_newest);

    let all = ok_or_panic(store.list_bot_runs(&bot.id, 50).await, "list all");
    let listed: Vec<&str> = all.iter().map(|run| run.id.as_str()).collect();
    let expected_all: Vec<&str> = ids.iter().rev().map(String::as_str).collect();
    assert_eq!(listed, expected_all);

    // A limit below one still returns one run.
    let clamped = ok_or_panic(store.list_bot_runs(&bot.id, 0).await, "list limit 0");
    assert_eq!(clamped.len(), 1);

    db.close().await;
}

#[tokio::test]
async fn bot_run_counts_track_running_and_since() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create_bot",
    );

    let running = ok_or_panic(
        store.begin_bot_run(&bot.id, None, None).await,
        "begin running run",
    );
    let finished = ok_or_panic(
        store.begin_bot_run(&bot.id, None, None).await,
        "begin finished run",
    );
    ok_or_panic(
        store
            .finish_bot_run(&finished.id, BotRunStatus::Quiet, None, None)
            .await,
        "finish quiet run",
    );

    assert_eq!(
        ok_or_panic(store.count_running_bot_runs(&bot.id).await, "running"),
        1
    );
    assert_eq!(
        ok_or_panic(store.count_bot_runs_since(&bot.id, 0).await, "since 0"),
        2
    );
    assert_eq!(
        ok_or_panic(
            store.count_bot_runs_since(&bot.id, i64::MAX / 2).await,
            "since the future"
        ),
        0
    );

    ok_or_panic(
        store
            .finish_bot_run(&running.id, BotRunStatus::Failed, None, Some("boom"))
            .await,
        "finish failed run",
    );
    assert_eq!(
        ok_or_panic(
            store.count_running_bot_runs(&bot.id).await,
            "running after finish"
        ),
        0
    );

    db.close().await;
}

#[tokio::test]
async fn record_bot_run_result_pauses_at_the_limit() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create_bot",
    );

    let first = ok_or_panic(
        store.record_bot_run_result(&bot.id, true).await,
        "record first failure",
    );
    assert_eq!(first.consecutive_failures, 1);
    assert!(!first.paused_now);

    let second = ok_or_panic(
        store.record_bot_run_result(&bot.id, true).await,
        "record second failure",
    );
    assert_eq!(second.consecutive_failures, 2);
    assert!(!second.paused_now);

    let third = ok_or_panic(
        store.record_bot_run_result(&bot.id, true).await,
        "record third failure",
    );
    assert_eq!(third.consecutive_failures, 3);
    assert!(third.paused_now);

    let paused_bot = ok_or_panic(
        store.get_bot(&bot.id, home_root.path()).await,
        "get paused bot",
    );
    assert!(paused_bot.paused);
    assert_eq!(
        paused_bot.disabled_reason.as_deref(),
        Some("Paused after 3 failed runs in a row.")
    );

    let success = ok_or_panic(
        store.record_bot_run_result(&bot.id, false).await,
        "record success",
    );
    assert_eq!(success.consecutive_failures, 0);
    assert!(!success.paused_now);

    db.close().await;
}

#[tokio::test]
async fn reconcile_bot_runs_fails_a_running_run() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create_bot",
    );
    let run = ok_or_panic(
        store.begin_bot_run(&bot.id, None, None).await,
        "begin_bot_run",
    );

    assert_eq!(
        ok_or_panic(store.reconcile_bot_runs().await, "reconcile"),
        1
    );

    let stranded = ok_or_panic(store.get_bot_run(&run.id).await, "get stranded run");
    assert_eq!(stranded.status, BotRunStatus::Failed);
    assert_eq!(
        stranded.error.as_deref(),
        Some("KingsCode restarted during this run.")
    );
    assert!(stranded.finished_at.is_some());

    assert_eq!(
        ok_or_panic(store.reconcile_bot_runs().await, "reconcile again"),
        0
    );

    db.close().await;
}
