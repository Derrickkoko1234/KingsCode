//! Integration tests for bot and notification persistence in `kingscode-core`.

use std::fmt::Debug;

use kingscode_core::bots::bot_slug_from_name;
use kingscode_core::{
    BotItemPatch, BotPatch, CoreDb, CoreError, CoreStore, NewBot, NewBotItem, NewNotification,
};
use kingscode_protocol::{
    BotAvatar, BotAvatarFinish, BotAvatarShape, BotAvatarStyle, BotFallback, BotItemLink,
    BotItemQuestion, BotItemStatus, BotNotificationTone, BotRunStatus, BotTools,
    NotificationAction, NotificationLevel, NotificationSourceKind, Project, ProjectAddParams,
    RuntimeMode, TaskModelSelection, Thread, ThreadCreateParams,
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
        template_id: None,
        project_ids: Vec::new(),
        model_selection: TaskModelSelection {
            agent_id: "opencode".to_string(),
            instance_id: None,
            model: None,
            options: None,
        },
        fallback: BotFallback::default(),
        runtime_mode: RuntimeMode::Auto,
        home_root: home_root.to_path_buf(),
    }
}

fn new_item(title: &str) -> NewBotItem {
    NewBotItem {
        title: title.to_string(),
        done_means: None,
        status: BotItemStatus::Planned,
        question: None,
        links: Vec::new(),
    }
}

fn new_question(ask: &str, options: &[&str], recommended: Option<&str>) -> BotItemQuestion {
    BotItemQuestion {
        ask: ask.to_string(),
        options: options.iter().map(|option| option.to_string()).collect(),
        recommended: recommended.map(|value| value.to_string()),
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
        style: BotAvatarStyle::Face,
        color: "#123456".to_string(),
        seed: 7,
        bot_shape: Some(BotAvatarShape::NekoCore),
        finish: Some(BotAvatarFinish::PearlWhite),
    });
    let bot = ok_or_panic(store.create_bot(input).await, "create_bot");
    assert_eq!(
        bot.avatar.as_ref().and_then(|avatar| avatar.bot_shape),
        Some(BotAvatarShape::NekoCore)
    );
    assert_eq!(
        bot.avatar.as_ref().and_then(|avatar| avatar.finish),
        Some(BotAvatarFinish::PearlWhite)
    );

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
                sound: None,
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
                sound: None,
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
                sound: None,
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
            sound: None,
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

#[tokio::test]
async fn bot_item_numbers_are_per_bot_and_read_back_by_number() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let first_bot = ok_or_panic(
        store
            .create_bot(new_bot("PR Reviewer!", home_root.path()))
            .await,
        "create first bot",
    );
    let second_bot = ok_or_panic(
        store
            .create_bot(new_bot("Issue Triager!", home_root.path()))
            .await,
        "create second bot",
    );

    let first = ok_or_panic(
        store
            .create_bot_item(&first_bot.id, new_item("  First item  "), "bot")
            .await,
        "create first item",
    );
    assert_eq!(first.number, 1);
    assert_eq!(first.version, 1);
    assert_eq!(first.bot_id, first_bot.id);
    assert_eq!(first.title, "First item");
    assert_eq!(first.done_means, None);
    assert_eq!(first.status, BotItemStatus::Planned);
    assert_eq!(first.question, None);
    assert!(first.links.is_empty());
    assert_eq!(first.created_at, first.updated_at);

    let second = ok_or_panic(
        store
            .create_bot_item(&first_bot.id, new_item("Second item"), "bot")
            .await,
        "create second item",
    );
    let other_bot_item = ok_or_panic(
        store
            .create_bot_item(&second_bot.id, new_item("Other bot item"), "bot")
            .await,
        "create item for the other bot",
    );
    assert_eq!(second.number, 2);
    assert_eq!(other_bot_item.number, 1);

    let by_number = ok_or_panic(
        store.get_bot_item_by_number(&first_bot.id, 2).await,
        "get by number",
    );
    assert_eq!(by_number.id, second.id);

    match store.get_bot_item_by_number(&first_bot.id, 9).await {
        Err(CoreError::NotFound(_)) => {}
        Ok(_) => panic!("expected an unknown number to be not found"),
        Err(err) => panic!("expected NotFound, got: {err}"),
    }

    db.close().await;
}

#[tokio::test]
async fn a_question_forces_needs_you_and_another_status_clears_it() {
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

    let mut input = new_item("Ask about the merge");
    input.status = BotItemStatus::Working;
    input.question = Some(new_question(
        "Merge now or wait for CI?",
        &["Merge now", "Wait for CI"],
        Some("Wait for CI"),
    ));
    let asked = ok_or_panic(
        store.create_bot_item(&bot.id, input, "bot").await,
        "create item with a question",
    );
    assert_eq!(asked.status, BotItemStatus::NeedsYou);
    let question = match &asked.question {
        Some(question) => question,
        None => panic!("expected the question to be kept"),
    };
    assert_eq!(question.ask, "Merge now or wait for CI?");
    assert_eq!(question.options.len(), 2);
    assert_eq!(question.recommended.as_deref(), Some("Wait for CI"));

    let working = ok_or_panic(
        store
            .update_bot_item(
                &asked.id,
                BotItemPatch {
                    status: Some(BotItemStatus::Working),
                    ..BotItemPatch::default()
                },
                None,
                "user",
            )
            .await,
        "move to working",
    );
    assert_eq!(working.status, BotItemStatus::Working);
    assert_eq!(working.question, None);
    assert_eq!(working.version, 2);

    db.close().await;
}

#[tokio::test]
async fn bot_item_validation_rejects_bad_input() {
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

    match store.create_bot_item(&bot.id, new_item("   "), "bot").await {
        Err(CoreError::InvalidInput(_)) => {}
        Ok(_) => panic!("expected a blank title to be rejected"),
        Err(err) => panic!("expected InvalidInput, got: {err}"),
    }

    match store
        .create_bot_item(&bot.id, new_item(&"t".repeat(201)), "bot")
        .await
    {
        Err(CoreError::InvalidInput(_)) => {}
        Ok(_) => panic!("expected a long title to be rejected"),
        Err(err) => panic!("expected InvalidInput, got: {err}"),
    }

    let mut needs_question = new_item("Blocked");
    needs_question.status = BotItemStatus::NeedsYou;
    match store.create_bot_item(&bot.id, needs_question, "bot").await {
        Err(CoreError::InvalidInput(_)) => {}
        Ok(_) => panic!("expected needs_you without a question to be rejected"),
        Err(err) => panic!("expected InvalidInput, got: {err}"),
    }

    let mut wrong_recommendation = new_item("Pick one");
    wrong_recommendation.question = Some(new_question(
        "Which one?",
        &["Left", "Right"],
        Some("Middle"),
    ));
    match store
        .create_bot_item(&bot.id, wrong_recommendation, "bot")
        .await
    {
        Err(CoreError::InvalidInput(_)) => {}
        Ok(_) => panic!("expected a recommended option outside the options to be rejected"),
        Err(err) => panic!("expected InvalidInput, got: {err}"),
    }

    let mut too_many_options = new_item("Too many choices");
    too_many_options.question = Some(new_question(
        "Which one?",
        &["one", "two", "three", "four", "five", "six", "seven"],
        None,
    ));
    match store
        .create_bot_item(&bot.id, too_many_options, "bot")
        .await
    {
        Err(CoreError::InvalidInput(_)) => {}
        Ok(_) => panic!("expected seven options to be rejected"),
        Err(err) => panic!("expected InvalidInput, got: {err}"),
    }

    let mut too_many_links = new_item("Too many links");
    too_many_links.links = (0..21)
        .map(|index| BotItemLink::Url {
            url: format!("https://example.com/{index}"),
        })
        .collect();
    match store.create_bot_item(&bot.id, too_many_links, "bot").await {
        Err(CoreError::InvalidInput(_)) => {}
        Ok(_) => panic!("expected 21 links to be rejected"),
        Err(err) => panic!("expected InvalidInput, got: {err}"),
    }

    let mut duplicate_links = new_item("One link, twice");
    duplicate_links.links = vec![
        BotItemLink::Thread {
            thread_id: "t1".to_string(),
        },
        BotItemLink::Thread {
            thread_id: "t1".to_string(),
        },
    ];
    let deduplicated = ok_or_panic(
        store.create_bot_item(&bot.id, duplicate_links, "bot").await,
        "create item with duplicate links",
    );
    assert_eq!(deduplicated.links.len(), 1);

    db.close().await;
}

#[tokio::test]
async fn bot_item_version_conflict_is_refused() {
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
    let item = ok_or_panic(
        store
            .create_bot_item(&bot.id, new_item("Versioned"), "bot")
            .await,
        "create item",
    );

    let patch = || BotItemPatch {
        title: Some("Renamed".to_string()),
        ..BotItemPatch::default()
    };

    match store
        .update_bot_item(&item.id, patch(), Some(item.version + 1), "user")
        .await
    {
        Err(CoreError::InvalidInput(_)) => {}
        Ok(_) => panic!("expected a stale version to be refused"),
        Err(err) => panic!("expected InvalidInput, got: {err}"),
    }

    let updated = ok_or_panic(
        store
            .update_bot_item(&item.id, patch(), Some(item.version), "user")
            .await,
        "update with the current version",
    );
    assert_eq!(updated.title, "Renamed");
    assert_eq!(updated.version, item.version + 1);

    db.close().await;
}

#[tokio::test]
async fn bot_items_list_orders_by_status_and_hides_closed_ones() {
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

    let statuses = [
        BotItemStatus::Planned,
        BotItemStatus::Planned,
        BotItemStatus::Working,
        BotItemStatus::Waiting,
        BotItemStatus::Done,
        BotItemStatus::Canceled,
    ];
    for (index, status) in statuses.iter().enumerate() {
        let mut input = new_item(&format!("Item {index}"));
        input.status = *status;
        ok_or_panic(
            store.create_bot_item(&bot.id, input, "bot").await,
            "create item",
        );
    }
    let mut blocked = new_item("Blocked");
    blocked.question = Some(new_question("Which way?", &["Left", "Right"], None));
    ok_or_panic(
        store.create_bot_item(&bot.id, blocked, "bot").await,
        "create blocked item",
    );

    let open = ok_or_panic(store.list_bot_items(&bot.id, false).await, "list open");
    let open_statuses: Vec<BotItemStatus> = open.iter().map(|item| item.status).collect();
    assert_eq!(
        open_statuses,
        vec![
            BotItemStatus::NeedsYou,
            BotItemStatus::Working,
            BotItemStatus::Waiting,
            BotItemStatus::Planned,
            BotItemStatus::Planned,
        ]
    );
    // Within a group the most recently changed item comes first; the second planned item
    // was created after the first.
    let planned_numbers: Vec<i64> = open
        .iter()
        .filter(|item| item.status == BotItemStatus::Planned)
        .map(|item| item.number)
        .collect();
    assert_eq!(planned_numbers, vec![2, 1]);

    let all = ok_or_panic(store.list_bot_items(&bot.id, true).await, "list all");
    let all_statuses: Vec<BotItemStatus> = all.iter().map(|item| item.status).collect();
    assert_eq!(
        all_statuses,
        vec![
            BotItemStatus::NeedsYou,
            BotItemStatus::Working,
            BotItemStatus::Waiting,
            BotItemStatus::Planned,
            BotItemStatus::Planned,
            BotItemStatus::Canceled,
            BotItemStatus::Done,
        ]
    );

    db.close().await;
}

#[tokio::test]
async fn bot_item_events_track_create_status_and_links() {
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
    let item = ok_or_panic(
        store
            .create_bot_item(&bot.id, new_item("Tracked"), "bot")
            .await,
        "create item",
    );

    let created_events = ok_or_panic(
        store.list_bot_item_events(&item.id).await,
        "list events after create",
    );
    assert_eq!(created_events.len(), 1);
    let created = match created_events.first() {
        Some(event) => event,
        None => panic!("expected the item's opening event"),
    };
    assert_eq!(created.kind, "status");
    assert_eq!(created.actor, "bot");
    assert_eq!(created.body.as_deref(), Some("planned"));

    // A title-only change records no status event.
    ok_or_panic(
        store
            .update_bot_item(
                &item.id,
                BotItemPatch {
                    title: Some("Tracked again".to_string()),
                    ..BotItemPatch::default()
                },
                None,
                "user",
            )
            .await,
        "rename item",
    );

    let thread_link = BotItemLink::Thread {
        thread_id: "t1".to_string(),
    };
    let url_link = BotItemLink::Url {
        url: "https://example.com/pr/1".to_string(),
    };
    ok_or_panic(
        store
            .update_bot_item(
                &item.id,
                BotItemPatch {
                    status: Some(BotItemStatus::Working),
                    add_links: vec![thread_link.clone(), url_link.clone()],
                    ..BotItemPatch::default()
                },
                None,
                "user",
            )
            .await,
        "move to working and add links",
    );

    // Re-adding a link the item already carries records no event.
    ok_or_panic(
        store
            .update_bot_item(
                &item.id,
                BotItemPatch {
                    add_links: vec![thread_link.clone()],
                    ..BotItemPatch::default()
                },
                None,
                "user",
            )
            .await,
        "re-add the same link",
    );

    ok_or_panic(
        store
            .add_bot_item_event(&item.id, "user", "comment", Some(&"c".repeat(5000)))
            .await,
        "add comment",
    );

    let events = ok_or_panic(store.list_bot_item_events(&item.id).await, "list events");
    let kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(kinds, vec!["status", "status", "link", "link", "comment"]);
    let bodies: Vec<Option<String>> = events.iter().map(|event| event.body.clone()).collect();
    assert_eq!(
        bodies,
        vec![
            Some("planned".to_string()),
            Some("working".to_string()),
            Some("t1".to_string()),
            Some("https://example.com/pr/1".to_string()),
            Some("c".repeat(4000)),
        ]
    );

    let reread = ok_or_panic(store.get_bot_item(&item.id).await, "get item");
    assert_eq!(reread.links.len(), 2);
    assert_eq!(reread.version, 4);

    db.close().await;
}

#[tokio::test]
async fn count_bot_items_needing_you_tracks_open_questions() {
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

    let mut first = new_item("First question");
    first.question = Some(new_question("Which way?", &["Left", "Right"], None));
    let first = ok_or_panic(
        store.create_bot_item(&bot.id, first, "bot").await,
        "create first question",
    );
    let mut second = new_item("Second question");
    second.question = Some(new_question("When?", &["Now", "Later"], None));
    ok_or_panic(
        store.create_bot_item(&bot.id, second, "bot").await,
        "create second question",
    );
    ok_or_panic(
        store
            .create_bot_item(&bot.id, new_item("No question"), "bot")
            .await,
        "create plain item",
    );

    assert_eq!(
        ok_or_panic(
            store.count_bot_items_needing_you(&bot.id).await,
            "count before"
        ),
        2
    );

    ok_or_panic(
        store
            .update_bot_item(
                &first.id,
                BotItemPatch {
                    status: Some(BotItemStatus::Working),
                    ..BotItemPatch::default()
                },
                None,
                "user",
            )
            .await,
        "answer the first question",
    );
    assert_eq!(
        ok_or_panic(
            store.count_bot_items_needing_you(&bot.id).await,
            "count after"
        ),
        1
    );

    db.close().await;
}

#[tokio::test]
async fn deleting_a_bot_removes_its_items() {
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
    let item = ok_or_panic(
        store
            .create_bot_item(&bot.id, new_item("Goes away"), "bot")
            .await,
        "create item",
    );

    ok_or_panic(store.delete_bot(&bot.id).await, "delete_bot");

    match store.get_bot_item(&item.id).await {
        Err(CoreError::NotFound(_)) => {}
        Ok(_) => panic!("expected the item to be deleted with its bot"),
        Err(err) => panic!("expected NotFound, got: {err}"),
    }
    let events = ok_or_panic(
        store.list_bot_item_events(&item.id).await,
        "list events of deleted item",
    );
    assert!(events.is_empty());

    db.close().await;
}

#[tokio::test]
async fn a_bot_keeps_its_backup_models_and_a_run_records_its_model() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store.create_bot(new_bot("Watcher", home_root.path())).await,
        "create_bot",
    );
    assert_eq!(bot.fallback, BotFallback::default());
    assert!(bot.fallback.wait_for_reset);

    let fallback = BotFallback {
        models: vec![TaskModelSelection {
            agent_id: "codex".to_string(),
            instance_id: None,
            model: Some("gpt-5".to_string()),
            options: Some(serde_json::json!([{ "id": "effort", "value": "high" }])),
        }],
        wait_for_reset: false,
    };
    let updated = ok_or_panic(
        store
            .update_bot(
                &bot.id,
                BotPatch {
                    fallback: Some(fallback.clone()),
                    ..BotPatch::default()
                },
                home_root.path(),
            )
            .await,
        "update fallback",
    );
    assert_eq!(updated.fallback, fallback);

    let renamed = ok_or_panic(
        store
            .update_bot(
                &bot.id,
                BotPatch {
                    name: Some("Deploy watcher".to_string()),
                    ..BotPatch::default()
                },
                home_root.path(),
            )
            .await,
        "rename",
    );
    assert_eq!(renamed.fallback, fallback);

    let run = ok_or_panic(
        store.begin_bot_run(&bot.id, None, None).await,
        "begin_bot_run",
    );
    assert_eq!(run.agent_id, None);
    assert!(!run.used_backup);
    ok_or_panic(
        store
            .set_bot_run_model(&run.id, "codex", Some("gpt-5"), true)
            .await,
        "set_bot_run_model",
    );
    let read = ok_or_panic(store.get_bot_run(&run.id).await, "get_bot_run");
    assert_eq!(read.agent_id.as_deref(), Some("codex"));
    assert_eq!(read.model.as_deref(), Some("gpt-5"));
    assert!(read.used_backup);
}

#[tokio::test]
async fn an_emoji_avatar_reads_as_an_orb_in_its_color() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let home_root = ok_or_panic(tempfile::tempdir(), "home root");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let bot = ok_or_panic(
        store.create_bot(new_bot("Old bot", home_root.path())).await,
        "create_bot",
    );
    // An avatar saved before avatars were drawn.
    ok_or_panic(
        sqlx::query("UPDATE bots SET avatar_json = ? WHERE id = ?")
            .bind(r##"{"emoji":"🤖","color":"#123456"}"##)
            .bind(&bot.id)
            .execute(db.writer())
            .await,
        "write legacy avatar",
    );
    let read = ok_or_panic(store.get_bot(&bot.id, home_root.path()).await, "get_bot");
    assert_eq!(
        read.avatar,
        Some(BotAvatar {
            style: BotAvatarStyle::Orb,
            color: "#123456".to_string(),
            seed: 0,
            bot_shape: None,
            finish: None,
        })
    );
}

#[tokio::test]
async fn a_notification_keeps_its_sound() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let loud = ok_or_panic(
        store
            .create_notification(NewNotification {
                source_kind: NotificationSourceKind::Bot,
                source_id: None,
                level: NotificationLevel::Info,
                title: "Done".to_string(),
                body: None,
                actions: Vec::new(),
                sound: Some(BotNotificationTone::Bell),
            })
            .await,
        "create loud notification",
    );
    assert_eq!(loud.sound, Some(BotNotificationTone::Bell));
    let listed = ok_or_panic(store.list_notifications(10).await, "list_notifications");
    assert_eq!(
        listed.first().and_then(|notification| notification.sound),
        Some(BotNotificationTone::Bell)
    );
}
