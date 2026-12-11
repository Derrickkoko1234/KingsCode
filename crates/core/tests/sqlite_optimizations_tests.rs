use std::borrow::Cow;
use std::collections::HashSet;
use std::time::Duration;

use kingscode_core::db::DB_FILENAME;
use kingscode_core::{CoreDb, CoreStore};
use kingscode_protocol::{
    DurableEvent, PendingRequestKind, ProjectAddParams, ThreadCreateParams,
    ThreadSearchMessagesParams, ToolOutputImageRef, TurnStatus,
};
use serde_json::json;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

fn ok_or_panic<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) -> T {
    match result {
        Ok(value) => value,
        Err(err) => panic!("{context}: {err}"),
    }
}

fn some_or_panic<T>(option: Option<T>, context: &str) -> T {
    match option {
        Some(value) => value,
        None => panic!("{context}: expected Some"),
    }
}

#[tokio::test]
async fn sqlite_pragmas_and_passive_checkpoint_apply_to_both_pools() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "open CoreDb");

    for (label, pool, expected_cache_size) in [
        ("writer", db.writer(), -16000_i64),
        ("reader", db.reader(), -4000_i64),
    ] {
        let cache_size: i64 = ok_or_panic(
            sqlx::query_scalar("PRAGMA cache_size;")
                .fetch_one(pool)
                .await,
            &format!("{label} cache_size"),
        );
        assert_eq!(cache_size, expected_cache_size, "{label} cache_size");

        let temp_store: i64 = ok_or_panic(
            sqlx::query_scalar("PRAGMA temp_store;")
                .fetch_one(pool)
                .await,
            &format!("{label} temp_store"),
        );
        assert_eq!(temp_store, 2, "{label} temp_store must be MEMORY (2)");

        let mmap_size: i64 = ok_or_panic(
            sqlx::query_scalar("PRAGMA mmap_size;")
                .fetch_one(pool)
                .await,
            &format!("{label} mmap_size"),
        );
        assert_eq!(mmap_size, 67_108_864, "{label} mmap_size");
    }

    ok_or_panic(
        db.passive_checkpoint_and_optimize().await,
        "passive_checkpoint_and_optimize",
    );
    db.close().await;
}

#[tokio::test]
async fn upgrade_from_0025_backfills_summaries_fts_and_call_id_and_matches_legacy_queries() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let project_dir = ok_or_panic(tempfile::tempdir(), "project tempdir");
    let db_path = data_dir.path().join(DB_FILENAME);

    // 1. Build a pre-0026 database running only migrations 0001..=0025.
    let opts = SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5))
        .journal_mode(SqliteJournalMode::Wal);
    let raw_pool = ok_or_panic(
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await,
        "open raw pre-0026 pool",
    );

    let mut pre_migrator = sqlx::migrate!("./migrations");
    let up_to_25: Vec<sqlx::migrate::Migration> = pre_migrator
        .migrations
        .iter()
        .filter(|migration| migration.version <= 25)
        .cloned()
        .collect();
    assert_eq!(up_to_25.len(), 25, "expected 25 migrations through 0025");
    pre_migrator.migrations = Cow::Owned(up_to_25);
    ok_or_panic(pre_migrator.run(&raw_pool).await, "run migrations <= 25");

    // 2. Populate realistic pre-existing data before migrations 0026 and 0027.
    let now_ms = 1_700_000_000_000_i64;
    ok_or_panic(
        sqlx::query(
            "INSERT INTO projects (id, name, root_path, default_branch, created_at_ms, updated_at_ms) \
             VALUES ('proj-1', 'Demo', ?, 'main', ?, ?)",
        )
        .bind(project_dir.path().to_string_lossy().as_ref())
        .bind(now_ms)
        .bind(now_ms)
        .execute(&raw_pool)
        .await,
        "insert project",
    );

    // Three threads:
    // - t-both: two turns, one pending approval AND one pending user input -> 'permission'
    // - t-input: one turn, resolved approval + pending user input -> 'user_input'
    // - t-empty: zero turns, zero pending requests -> None
    for (thread_id, title, last_seq, updated_at) in [
        ("t-both", "Thread Both", 6_i64, now_ms + 300),
        ("t-input", "Thread Input", 3_i64, now_ms + 200),
        ("t-empty", "Thread Empty", 0_i64, now_ms + 100),
    ] {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO threads (id, project_id, title, provider, provider_agent_id, \
                 workspace_mode, status, archived, last_seq, created_at_ms, updated_at_ms) \
                 VALUES (?, 'proj-1', ?, 'acp', 'opencode', 'local', 'idle', 0, ?, ?, ?)",
            )
            .bind(thread_id)
            .bind(title)
            .bind(last_seq)
            .bind(now_ms)
            .bind(updated_at)
            .execute(&raw_pool)
            .await,
            "insert pre-existing thread",
        );
    }

    // Turns (insert turn 2 before turn 1 on t-both to ensure MAX(turn_index) wins over rowid).
    for (turn_id, thread_id, turn_index, status, started, finished) in [
        (
            "turn-both-2",
            "t-both",
            2_i64,
            "completed",
            now_ms + 20,
            Some(now_ms + 25),
        ),
        (
            "turn-both-1",
            "t-both",
            1_i64,
            "completed",
            now_ms + 10,
            Some(now_ms + 15),
        ),
        (
            "turn-input-1",
            "t-input",
            1_i64,
            "running",
            now_ms + 30,
            None,
        ),
    ] {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO turns (id, thread_id, turn_index, status, started_at_ms, finished_at_ms) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(turn_id)
            .bind(thread_id)
            .bind(turn_index)
            .bind(status)
            .bind(started)
            .bind(finished)
            .execute(&raw_pool)
            .await,
            "insert pre-existing turn",
        );
    }

    // Pending approvals and user inputs.
    ok_or_panic(
        sqlx::query(
            "INSERT INTO pending_approvals \
             (id, thread_id, turn_id, tool_name, summary, payload_json, status, created_at_ms) \
             VALUES \
             ('pa-1', 't-both', 'turn-both-2', 'bash', 'run cmd', '{}', 'pending', ?), \
             ('pa-2', 't-input', 'turn-input-1', 'bash', 'old', '{}', 'approved', ?)",
        )
        .bind(now_ms)
        .bind(now_ms)
        .execute(&raw_pool)
        .await,
        "insert pre-existing approvals",
    );
    ok_or_panic(
        sqlx::query(
            "INSERT INTO pending_user_inputs \
             (id, thread_id, turn_id, message, requested_schema_json, status, created_at_ms) \
             VALUES \
             ('ui-1', 't-both', 'turn-both-2', 'choose', '{}', 'pending', ?), \
             ('ui-2', 't-input', 'turn-input-1', 'confirm', '{}', 'pending', ?)",
        )
        .bind(now_ms)
        .bind(now_ms)
        .execute(&raw_pool)
        .await,
        "insert pre-existing user inputs",
    );

    // Pre-existing message and tool events.
    let pre_events: Vec<(&str, i64, &str, &str, serde_json::Value)> = vec![
        (
            "t-both",
            1,
            "turn-both-1",
            "user_message",
            json!({
                "kind": "user_message",
                "thread_id": "t-both",
                "turn_id": "turn-both-1",
                "message_id": "m-user-1",
                "text": "Investigating PreNeedlePost with quote \"foo\" and café 日本語 in go",
                "attachments": []
            }),
        ),
        (
            "t-both",
            2,
            "turn-both-1",
            "tool_call_started",
            json!({
                "kind": "tool_call_started",
                "thread_id": "t-both",
                "turn_id": "turn-both-1",
                "call_id": "call-alpha",
                "title": "Run alpha",
                "tool_kind": "command",
                "raw_input": {}
            }),
        ),
        (
            "t-both",
            3,
            "turn-both-1",
            "tool_call_updated",
            json!({
                "kind": "tool_call_updated",
                "thread_id": "t-both",
                "turn_id": "turn-both-1",
                "call_id": "call-alpha",
                "status": "running",
                "title": null,
                "output": "partial alpha",
                "raw_output": null
            }),
        ),
        (
            "t-both",
            4,
            "turn-both-1",
            "tool_call_finished",
            json!({
                "kind": "tool_call_finished",
                "thread_id": "t-both",
                "turn_id": "turn-both-1",
                "call_id": "call-alpha",
                "status": "completed",
                "output": "final alpha output",
                "raw_output": {"exit": 0}
            }),
        ),
        (
            "t-both",
            5,
            "turn-both-1",
            "tool_call_finished",
            json!({
                "kind": "tool_call_finished",
                "thread_id": "t-both",
                "turn_id": "turn-both-1",
                "call_id": "call-beta",
                "status": "completed",
                "output": "beta output only",
                "raw_output": null
            }),
        ),
        (
            "t-both",
            6,
            "turn-both-2",
            "message_completed",
            json!({
                "kind": "message_completed",
                "thread_id": "t-both",
                "turn_id": "turn-both-2",
                "message_id": "m-asst-1",
                "content_index": 0,
                "text": "Resolved using NOT AND OR * (paren) a:b syntax."
            }),
        ),
        (
            "t-input",
            1,
            "turn-input-1",
            "user_message",
            json!({
                "kind": "user_message",
                "thread_id": "t-input",
                "turn_id": "turn-input-1",
                "message_id": "m-input-1",
                "text": "Only short go token here",
                "attachments": []
            }),
        ),
    ];

    for (thread_id, seq, turn_id, kind, payload) in &pre_events {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO thread_events (thread_id, seq, turn_id, kind, payload_json, created_at_ms) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(thread_id)
            .bind(seq)
            .bind(turn_id)
            .bind(kind)
            .bind(payload.to_string())
            .bind(now_ms + seq)
            .execute(&raw_pool)
            .await,
            "insert pre-existing event",
        );
    }

    // Capture legacy correlated-subquery results BEFORE upgrading.
    let legacy_thread_rows = ok_or_panic(
        sqlx::query(
            "SELECT t.id, turn.id AS latest_turn_id, turn.status AS latest_turn_status, \
                    CASE \
                      WHEN EXISTS (SELECT 1 FROM pending_user_inputs ui WHERE ui.thread_id = t.id AND ui.status = 'pending') \
                       AND NOT EXISTS (SELECT 1 FROM pending_approvals pa WHERE pa.thread_id = t.id AND pa.status = 'pending') \
                      THEN 'user_input' \
                      WHEN EXISTS (SELECT 1 FROM pending_approvals pa WHERE pa.thread_id = t.id AND pa.status = 'pending') \
                      THEN 'permission' \
                      ELSE NULL \
                    END AS pending_request_kind \
             FROM threads AS t LEFT JOIN turns AS turn ON turn.thread_id = t.id \
             AND turn.turn_index = (SELECT MAX(turn_index) FROM turns WHERE thread_id = t.id) \
             ORDER BY t.updated_at_ms DESC",
        )
        .fetch_all(&raw_pool)
        .await,
        "legacy thread query",
    );
    struct LegacyThreadSummary {
        id: String,
        latest_turn_id: Option<String>,
        latest_turn_status: Option<String>,
        pending_request_kind: Option<String>,
    }
    let mut legacy_summary: Vec<LegacyThreadSummary> = Vec::new();
    for row in &legacy_thread_rows {
        legacy_summary.push(LegacyThreadSummary {
            id: ok_or_panic(row.try_get("id"), "legacy id"),
            latest_turn_id: ok_or_panic(row.try_get("latest_turn_id"), "legacy latest_turn_id"),
            latest_turn_status: ok_or_panic(
                row.try_get("latest_turn_status"),
                "legacy latest_turn_status",
            ),
            pending_request_kind: ok_or_panic(
                row.try_get("pending_request_kind"),
                "legacy pending_request_kind",
            ),
        });
    }

    raw_pool.close().await;

    // 3. Upgrade cleanly via CoreDb::open (runs 0026 + 0027 with backfills).
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "upgrade CoreDb");
    let store = CoreStore::new(db);

    // Verify upgraded `list_threads` matches legacy correlated-subquery results identically.
    let upgraded_threads = ok_or_panic(store.list_threads(None, true).await, "list_threads");
    assert_eq!(upgraded_threads.len(), legacy_summary.len());
    for (thread, expected) in upgraded_threads.iter().zip(legacy_summary.iter()) {
        assert_eq!(thread.id, expected.id);
        assert_eq!(thread.latest_turn_id, expected.latest_turn_id);
        let actual_turn_status = thread.latest_turn_status.map(|status| match status {
            TurnStatus::Running => "running",
            TurnStatus::Completed => "completed",
            TurnStatus::Failed => "failed",
            TurnStatus::Interrupted => "interrupted",
            TurnStatus::Superseded => "superseded",
        });
        assert_eq!(actual_turn_status, expected.latest_turn_status.as_deref());
        let actual_pending = thread.pending_request_kind.map(|kind| match kind {
            PendingRequestKind::Permission => "permission",
            PendingRequestKind::UserInput => "user_input",
        });
        assert_eq!(actual_pending, expected.pending_request_kind.as_deref());
    }

    // Verify live trigger maintenance when resolving/adding/deleting approvals, user inputs, and turns.
    ok_or_panic(
        sqlx::query("UPDATE pending_approvals SET status = 'approved' WHERE id = 'pa-1'")
            .execute(store.db().writer())
            .await,
        "resolve pa-1",
    );
    let t_both = ok_or_panic(store.get_thread("t-both").await, "get t-both");
    assert_eq!(
        t_both.pending_request_kind,
        Some(PendingRequestKind::UserInput),
        "once pa-1 resolves, ui-1 should surface as user_input"
    );

    ok_or_panic(
        sqlx::query("DELETE FROM pending_user_inputs WHERE id = 'ui-1'")
            .execute(store.db().writer())
            .await,
        "delete ui-1",
    );
    let t_both = ok_or_panic(
        store.get_thread("t-both").await,
        "get t-both after ui delete",
    );
    assert_eq!(t_both.pending_request_kind, None);

    ok_or_panic(
        sqlx::query("DELETE FROM turns WHERE id = 'turn-both-2'")
            .execute(store.db().writer())
            .await,
        "delete newest turn",
    );
    let t_both = ok_or_panic(
        store.get_thread("t-both").await,
        "get t-both after turn delete",
    );
    assert_eq!(
        t_both.latest_turn_id.as_deref(),
        Some("turn-both-1"),
        "deleting newest turn falls back to previous highest turn_index"
    );

    // 4. Verify backfilled FTS5 search: substring, quotes, FTS metachars, Unicode, 2-char fallback.
    let sub_res = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "needle".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "search substring needle",
    );
    assert_eq!(sub_res.matches.len(), 1);
    assert_eq!(
        sub_res
            .matches
            .first()
            .and_then(|m| m.message_id.as_deref()),
        Some("m-user-1")
    );

    let quote_unicode_res = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "\"foo\" CAFÉ 日本語".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "search quoted + unicode",
    );
    assert_eq!(quote_unicode_res.matches.len(), 1);
    assert_eq!(
        quote_unicode_res
            .matches
            .first()
            .and_then(|m| m.message_id.as_deref()),
        Some("m-user-1")
    );

    let fts_meta_res = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "NOT AND (paren) a:b".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "search FTS metacharacters safely",
    );
    assert_eq!(fts_meta_res.matches.len(), 1);
    assert_eq!(
        fts_meta_res
            .matches
            .first()
            .and_then(|m| m.message_id.as_deref()),
        Some("m-asst-1")
    );

    // 2-character token fallback (below trigram length 3) matches both threads.
    let short_token_res = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "go".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "search 2-char token",
    );
    let short_msg_ids: HashSet<String> = short_token_res
        .matches
        .iter()
        .filter_map(|m| m.message_id.clone())
        .collect();
    assert!(short_msg_ids.contains("m-user-1"));
    assert!(short_msg_ids.contains("m-input-1"));

    // Mixed 3+ char token and 2-char token uses FTS5 + residual filter.
    let mixed_len_res = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "go needle".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "search mixed length tokens",
    );
    assert_eq!(mixed_len_res.matches.len(), 1);
    assert_eq!(
        mixed_len_res
            .matches
            .first()
            .and_then(|m| m.message_id.as_deref()),
        Some("m-user-1")
    );

    // 5. Verify backfilled call_id index + read_tool_output matches only the requested call.
    let alpha_output = ok_or_panic(
        store.read_tool_output("t-both", "call-alpha").await,
        "read call-alpha",
    );
    assert!(alpha_output.found);
    assert_eq!(alpha_output.output.as_deref(), Some("final alpha output"));
    assert_eq!(alpha_output.raw_output, Some(json!({"exit": 0})));

    let beta_output = ok_or_panic(
        store.read_tool_output("t-both", "call-beta").await,
        "read call-beta",
    );
    assert!(beta_output.found);
    assert_eq!(beta_output.output.as_deref(), Some("beta output only"));

    let missing_output = ok_or_panic(
        store
            .read_tool_output("t-both", "call-does-not-exist")
            .await,
        "read missing call",
    );
    assert!(!missing_output.found);

    // 6. Verify query plans use the new indexes and have no correlated subqueries.
    let call_plan_rows = ok_or_panic(
        sqlx::query(
            "EXPLAIN QUERY PLAN \
             SELECT thread_id, seq, turn_id, payload_json, created_at_ms \
             FROM thread_events \
             WHERE thread_id = 't-both' AND call_id = 'call-alpha' AND call_id IS NOT NULL \
               AND kind IN ('tool_call_started', 'tool_call_updated', 'tool_call_finished') \
             ORDER BY seq ASC",
        )
        .fetch_all(store.db().reader())
        .await,
        "explain call_id query",
    );
    let call_plan_details: Vec<String> = call_plan_rows
        .iter()
        .map(|row| ok_or_panic(row.try_get::<String, _>("detail"), "plan detail"))
        .collect();
    assert!(
        call_plan_details
            .iter()
            .any(|detail| detail.contains("idx_thread_events_thread_call_id")),
        "expected call_id query to use idx_thread_events_thread_call_id, got: {call_plan_details:?}"
    );

    let thread_plan_rows = ok_or_panic(
        sqlx::query(
            "EXPLAIN QUERY PLAN \
             SELECT t.id, turn.id \
             FROM threads AS t LEFT JOIN turns AS turn ON turn.id = t.latest_turn_id \
             WHERE t.archived = 0 ORDER BY t.updated_at_ms DESC",
        )
        .fetch_all(store.db().reader())
        .await,
        "explain thread query",
    );
    let thread_plan_details: Vec<String> = thread_plan_rows
        .iter()
        .map(|row| ok_or_panic(row.try_get::<String, _>("detail"), "thread plan detail"))
        .collect();
    assert!(
        !thread_plan_details
            .iter()
            .any(|detail| detail.contains("CORRELATED SCALAR SUBQUERY")),
        "expected no correlated subquery in thread query, got: {thread_plan_details:?}"
    );

    let fts_plan_rows = ok_or_panic(
        sqlx::query(
            "EXPLAIN QUERY PLAN \
             SELECT te.thread_id, te.kind, json_extract(te.payload_json, '$.text') AS text \
             FROM thread_events_fts \
             JOIN thread_message_fts_map AS m ON m.id = thread_events_fts.rowid \
             JOIN thread_events AS te ON te.thread_id = m.thread_id AND te.seq = m.seq \
             JOIN threads AS t ON t.id = te.thread_id \
             WHERE thread_events_fts MATCH '\"needle\"' \
               AND te.kind IN ('user_message', 'message_completed') \
               AND t.archived = 0 \
             ORDER BY te.created_at_ms DESC, te.seq DESC LIMIT 2000",
        )
        .fetch_all(store.db().reader())
        .await,
        "explain fts query",
    );
    let fts_plan_details: Vec<String> = fts_plan_rows
        .iter()
        .map(|row| ok_or_panic(row.try_get::<String, _>("detail"), "fts plan detail"))
        .collect();
    assert!(
        fts_plan_details
            .iter()
            .any(|detail| detail.contains("thread_events_fts VIRTUAL TABLE")),
        "expected search query to use thread_events_fts virtual table, got: {fts_plan_details:?}"
    );

    // 7. Verify FTS survives thread deletion (cascade deletes map + FTS) and VACUUM INTO snapshot.
    ok_or_panic(store.delete_thread("t-input").await, "delete t-input");
    let map_remaining_for_deleted: i64 = ok_or_panic(
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM thread_message_fts_map WHERE thread_id = 't-input'",
        )
        .fetch_one(store.db().reader())
        .await,
        "count fts map for deleted thread",
    );
    assert_eq!(map_remaining_for_deleted, 0);

    // Update a message text in place and verify the UPDATE trigger refreshes FTS cleanly.
    ok_or_panic(
        sqlx::query(
            "UPDATE thread_events \
             SET payload_json = json_set(payload_json, '$.text', 'UpdatedUniquePhrase after edit') \
             WHERE thread_id = 't-both' AND seq = 6",
        )
        .execute(store.db().writer())
        .await,
        "update message text",
    );
    let updated_res = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "updateduniquephrase".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "search updated message",
    );
    assert_eq!(updated_res.matches.len(), 1);
    let old_phrase_res = ok_or_panic(
        store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "(paren)".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "search removed phrase",
    );
    assert!(old_phrase_res.matches.is_empty());

    // Snapshot via VACUUM INTO and verify FTS still finds messages in the compacted snapshot.
    let snap_dir = ok_or_panic(tempfile::tempdir(), "snapshot tempdir");
    let snap_db_path = snap_dir.path().join(DB_FILENAME);
    ok_or_panic(
        CoreDb::snapshot_into(store.db().db_path(), &snap_db_path).await,
        "snapshot_into",
    );
    let snap_db = ok_or_panic(CoreDb::open(snap_dir.path()).await, "open snapshot db");
    let snap_store = CoreStore::new(snap_db);
    let snap_search = ok_or_panic(
        snap_store
            .search_thread_messages(&ThreadSearchMessagesParams {
                query: "needle".to_string(),
                project_ids: None,
                limit: None,
                titles_only: None,
            })
            .await,
        "search snapshot db",
    );
    assert_eq!(snap_search.matches.len(), 1);
    assert_eq!(
        snap_search
            .matches
            .first()
            .and_then(|m| m.message_id.as_deref()),
        Some("m-user-1")
    );
}

#[tokio::test]
async fn append_durable_events_batches_atomically_and_updates_read_tool_output() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let project_dir = ok_or_panic(tempfile::tempdir(), "project tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "open db");
    let store = CoreStore::new(db);

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: project_dir.path().to_string_lossy().into_owned(),
                name: Some("BatchProj".to_string()),
                setup_script: None,
            })
            .await,
        "add project",
    );
    let thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Batch Thread".to_string()),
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
        "create thread",
    );
    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create turn");

    let mut sub = ok_or_panic(store.subscribe_thread(&thread.id, 0).await, "subscribe");

    let empty = ok_or_panic(
        store.append_durable_events(&thread.id, Vec::new()).await,
        "empty batch",
    );
    assert!(empty.is_empty());

    let batch = vec![
        (
            Some(turn.id.clone()),
            DurableEvent::ToolCallStarted {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                call_id: "call-batch-1".to_string(),
                title: "Step 1".to_string(),
                tool_kind: "command".to_string(),
                raw_input: json!({"cmd": "echo hi"}),
                parent_call_id: None,
            },
        ),
        (
            Some(turn.id.clone()),
            DurableEvent::ToolCallFinished {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                call_id: "call-batch-1".to_string(),
                status: "completed".to_string(),
                output: Some("batch output".to_string()),
                raw_output: Some(json!({"ok": true})),
                images: vec![ToolOutputImageRef {
                    blob_id: "img-1".to_string(),
                    mime_type: "image/png".to_string(),
                    byte_size: 42,
                }],
            },
        ),
        (
            Some(turn.id.clone()),
            DurableEvent::ContextUsage {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                used: 1200,
                size: 8000,
                cost_usd: Some(0.05),
                auto_compact_threshold: None,
                breakdown: None,
            },
        ),
    ];

    let records = ok_or_panic(
        store.append_durable_events(&thread.id, batch).await,
        "append batch",
    );
    assert_eq!(records.len(), 3);
    let seqs: Vec<i64> = records.iter().map(|r| r.seq).collect();
    assert_eq!(seqs, vec![1, 2, 3]);

    // Subscribers receive every batched event in order after commit.
    for expected_seq in [1_i64, 2, 3] {
        let item = ok_or_panic(sub.live_rx.recv().await, "recv live event");
        match item {
            kingscode_core::ThreadBroadcastItem::Durable(rec) => {
                assert_eq!(rec.seq, expected_seq);
            }
            kingscode_core::ThreadBroadcastItem::Delta(_) => {
                panic!("expected committed durable event");
            }
        }
    }

    // Tool output query finds the batched call directly via generated call_id index.
    let tool_out = ok_or_panic(
        store.read_tool_output(&thread.id, "call-batch-1").await,
        "read batched tool output",
    );
    assert!(tool_out.found);
    assert_eq!(tool_out.output.as_deref(), Some("batch output"));
    assert_eq!(tool_out.images.len(), 1);

    // ContextUsage projection ran inside the batch transaction.
    let updated_turn = some_or_panic(
        ok_or_panic(store.get_turn(&turn.id).await, "get turn"),
        "turn exists",
    );
    assert_eq!(updated_turn.context_used_tokens, Some(1200));
    assert_eq!(updated_turn.context_window_tokens, Some(8000));
}

#[tokio::test]
async fn prune_history_older_than_prunes_only_old_completed_rows_beyond_keep_latest() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let project_dir = ok_or_panic(tempfile::tempdir(), "project tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "open db");
    let store = CoreStore::new(db);
    let writer = store.db().writer();

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: project_dir.path().to_string_lossy().into_owned(),
                name: Some("RetentionProj".to_string()),
                setup_script: None,
            })
            .await,
        "add project",
    );

    let cutoff_ms: i64 = 1_000_000;
    let old_1 = cutoff_ms - 500_000;
    let old_2 = cutoff_ms - 400_000;
    let old_3 = cutoff_ms - 300_000;
    let old_4 = cutoff_ms - 200_000;
    let fresh = cutoff_ms + 100_000;

    // Seed parent entities: scheduled_task, automation, bot.
    ok_or_panic(
        sqlx::query(
            "INSERT INTO scheduled_tasks (id, project_id, title, prompt, enabled, schedule_kind, \
             schedule_json, thread_mode, model_selection_json, runtime_mode, interaction_mode, \
             created_by, creation_source, created_at_ms, updated_at_ms) \
             VALUES ('task-1', ?, 'Task 1', 'do it', 1, 'interval', '{}', 'new_thread', '{}', \
             'auto', 'default', 'user', 'ui', ?, ?)",
        )
        .bind(&project.id)
        .bind(old_1)
        .bind(old_1)
        .execute(writer)
        .await,
        "insert scheduled_task",
    );
    ok_or_panic(
        sqlx::query(
            "INSERT INTO automations (id, project_id, name, enabled, trigger_kind, trigger_json, \
             actions_json, created_at_ms, updated_at_ms) \
             VALUES ('auto-1', ?, 'Auto 1', 1, 'event', '{}', '[]', ?, ?)",
        )
        .bind(&project.id)
        .bind(old_1)
        .bind(old_1)
        .execute(writer)
        .await,
        "insert automation",
    );
    ok_or_panic(
        sqlx::query(
            "INSERT INTO bots (id, slug, name, purpose, agent_id, model_selection_json, \
             runtime_mode, tools_json, notification_json, limits_json, created_at_ms, updated_at_ms) \
             VALUES ('bot-1', 'helper', 'Helper', '', 'opencode', '{}', 'auto', '{}', '{}', '{}', ?, ?)",
        )
        .bind(old_1)
        .bind(old_1)
        .execute(writer)
        .await,
        "insert bot",
    );

    // 1. scheduled_task_runs: keep_latest = 2.
    //    4 old finished (old_1..old_4), 1 old running (must NOT delete), 1 fresh finished.
    //    Newest 2 overall are fresh + old_4; old_3, old_2, old_1 are beyond keep_latest=2 and finished -> delete 3!
    //    Wait: old running has started_at_ms = old_1 (oldest), so row_num > 2, still MUST NOT be deleted!
    for (id, sched, start, fin, status) in [
        (
            "str-old-1",
            old_1,
            Some(old_1),
            Some(old_1 + 10),
            "succeeded",
        ),
        ("str-old-2", old_2, Some(old_2), Some(old_2 + 10), "failed"),
        (
            "str-old-3",
            old_3,
            Some(old_3),
            Some(old_3 + 10),
            "succeeded",
        ),
        (
            "str-old-4",
            old_4,
            Some(old_4),
            Some(old_4 + 10),
            "succeeded",
        ),
        (
            "str-old-running",
            old_1 + 1,
            Some(old_1 + 1),
            None,
            "running",
        ),
        (
            "str-fresh",
            fresh,
            Some(fresh),
            Some(fresh + 10),
            "succeeded",
        ),
    ] {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO scheduled_task_runs \
                 (id, task_id, scheduled_for_ms, started_at_ms, finished_at_ms, status) \
                 VALUES (?, 'task-1', ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(sched)
            .bind(start)
            .bind(fin)
            .bind(status)
            .execute(writer)
            .await,
            "insert scheduled_task_run",
        );
    }

    // 2. scheduled_task_webhook_deliveries: 3 old + 1 fresh -> keep fresh + old_3, delete old_1 & old_2 (2).
    for (id, ts) in [
        ("wh-old-1", old_1),
        ("wh-old-2", old_2),
        ("wh-old-3", old_3),
        ("wh-fresh", fresh),
    ] {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO scheduled_task_webhook_deliveries \
                 (id, task_id, received_at_ms, method, body_bytes, outcome, signature_verified) \
                 VALUES (?, 'task-1', ?, 'POST', 10, 'accepted', 1)",
            )
            .bind(id)
            .bind(ts)
            .execute(writer)
            .await,
            "insert webhook delivery",
        );
    }

    // 3. automation_runs: 3 old finished + 1 old pending + 1 fresh -> keep fresh, old_3, old_pending; delete old_1 & old_2 (2).
    for (id, key, status, start, fin) in [
        ("ar-old-1", "k1", "succeeded", old_1, Some(old_1 + 5)),
        ("ar-old-2", "k2", "skipped", old_2, Some(old_2 + 5)),
        ("ar-old-3", "k3", "failed", old_3, Some(old_3 + 5)),
        ("ar-old-pending", "k4", "pending", old_1 + 1, None),
        ("ar-fresh", "k5", "succeeded", fresh, Some(fresh + 5)),
    ] {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO automation_runs \
                 (id, automation_id, idempotency_key, trigger_event_json, status, started_at_ms, finished_at_ms) \
                 VALUES (?, 'auto-1', ?, '{}', ?, ?, ?)",
            )
            .bind(id)
            .bind(key)
            .bind(status)
            .bind(start)
            .bind(fin)
            .execute(writer)
            .await,
            "insert automation_run",
        );
    }

    // 4. workflow_runs + workflow_run_steps + workflow_questions:
    //    - wf-old-1 (completed, 2 steps, 1 question) -> PRUNE
    //    - wf-old-2 (cancelled, 1 step) -> PRUNE
    //    - wf-old-waiting (waiting, 1 step) -> KEEP (in progress!)
    //    - wf-old-child-of-active (completed, parent=wf-old-waiting, 1 step) -> KEEP (parent active!)
    //    - wf-old-3 (completed, 1 step) -> KEEP (within keep_latest=2 alongside wf-fresh)
    //    - wf-fresh (completed, 1 step) -> KEEP (fresh + within keep_latest=2)
    for (id, status, parent_run_id, start, ended) in [
        ("wf-old-1", "completed", None, old_1, Some(old_1 + 10)),
        ("wf-old-2", "cancelled", None, old_2, Some(old_2 + 10)),
        ("wf-old-waiting", "waiting", None, old_1 + 1, None),
        (
            "wf-old-child-of-active",
            "completed",
            Some("wf-old-waiting"),
            old_1 + 2,
            Some(old_1 + 12),
        ),
        ("wf-old-3", "completed", None, old_3, Some(old_3 + 10)),
        ("wf-fresh", "completed", None, fresh, Some(fresh + 10)),
    ] {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO workflow_runs \
                 (id, workflow, version, title, status, parent_run_id, state_json, \
                  started_at_ms, updated_at_ms, ended_at_ms) \
                 VALUES (?, 'deploy', 1, 'Deploy', ?, ?, '{}', ?, ?, ?)",
            )
            .bind(id)
            .bind(status)
            .bind(parent_run_id)
            .bind(start)
            .bind(start)
            .bind(ended)
            .execute(writer)
            .await,
            "insert workflow_run",
        );
        ok_or_panic(
            sqlx::query(
                "INSERT INTO workflow_run_steps \
                 (run_id, position, name, kind, status, started_at_ms, ended_at_ms) \
                 VALUES (?, 0, 'step-0', 'task', 'completed', ?, ?)",
            )
            .bind(id)
            .bind(start)
            .bind(ended)
            .execute(writer)
            .await,
            "insert workflow_run_step 0",
        );
    }
    ok_or_panic(
        sqlx::query(
            "INSERT INTO workflow_run_steps \
             (run_id, position, name, kind, status, started_at_ms, ended_at_ms) \
             VALUES ('wf-old-1', 1, 'step-1', 'task', 'completed', ?, ?)",
        )
        .bind(old_1 + 5)
        .bind(old_1 + 10)
        .execute(writer)
        .await,
        "insert second step on wf-old-1",
    );
    ok_or_panic(
        sqlx::query(
            "INSERT INTO workflow_questions (run_id, name, request_json, asked_at_ms) \
             VALUES ('wf-old-1', 'q1', '{}', ?)",
        )
        .bind(old_1 + 2)
        .execute(writer)
        .await,
        "insert workflow_question on wf-old-1",
    );

    // 5. bot_runs: 3 old terminal + 1 old queued + 1 fresh -> delete old_1 & old_2 (2).
    for (id, status, start, fin) in [
        ("br-old-1", "done", old_1, Some(old_1 + 5)),
        ("br-old-2", "quiet", old_2, Some(old_2 + 5)),
        ("br-old-3", "failed", old_3, Some(old_3 + 5)),
        ("br-old-queued", "queued", old_1 + 1, None),
        ("br-fresh", "done", fresh, Some(fresh + 5)),
    ] {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO bot_runs (id, bot_id, status, started_at_ms, finished_at_ms) \
                 VALUES (?, 'bot-1', ?, ?, ?)",
            )
            .bind(id)
            .bind(status)
            .bind(start)
            .bind(fin)
            .execute(writer)
            .await,
            "insert bot_run",
        );
    }

    // 6. bot_items & bot_item_events:
    //    - bi-old-done-1 (done, old_1) -> PRUNE (with its 2 events)
    //    - bi-old-canceled (canceled, old_2) -> PRUNE (with its 1 event)
    //    - bi-old-working (working, old_1+1) -> KEEP (active! and keep ALL 4 of its old events!)
    //    - bi-old-done-retained (done, old_3) -> KEEP (within keep_latest=2 alongside bi-fresh);
    //      give it 4 old events -> keep newest 2, prune oldest 2!
    //    - bi-fresh (done, fresh) -> KEEP
    for (id, number, status, ts) in [
        ("bi-old-done-1", 1_i64, "done", old_1),
        ("bi-old-canceled", 2_i64, "canceled", old_2),
        ("bi-old-working", 3_i64, "working", old_1 + 1),
        ("bi-old-done-retained", 4_i64, "done", old_3),
        ("bi-fresh", 5_i64, "done", fresh),
    ] {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO bot_items (id, bot_id, number, title, status, created_at_ms, updated_at_ms) \
                 VALUES (?, 'bot-1', ?, 'Item', ?, ?, ?)",
            )
            .bind(id)
            .bind(number)
            .bind(status)
            .bind(ts)
            .bind(ts)
            .execute(writer)
            .await,
            "insert bot_item",
        );
    }
    for (event_id, item_id, ts) in [
        ("bie-p1", "bi-old-done-1", old_1),
        ("bie-p2", "bi-old-done-1", old_1 + 1),
        ("bie-p3", "bi-old-canceled", old_2),
        ("bie-w1", "bi-old-working", old_1),
        ("bie-w2", "bi-old-working", old_1 + 1),
        ("bie-w3", "bi-old-working", old_1 + 2),
        ("bie-w4", "bi-old-working", old_1 + 3),
        ("bie-r1", "bi-old-done-retained", old_1),
        ("bie-r2", "bi-old-done-retained", old_2),
        ("bie-r3", "bi-old-done-retained", old_3),
        ("bie-r4", "bi-old-done-retained", old_4),
    ] {
        ok_or_panic(
            sqlx::query(
                "INSERT INTO bot_item_events (id, item_id, actor, kind, body, created_at_ms) \
                 VALUES (?, ?, 'bot', 'comment', 'note', ?)",
            )
            .bind(event_id)
            .bind(item_id)
            .bind(ts)
            .execute(writer)
            .await,
            "insert bot_item_event",
        );
    }

    // Run retention pruning with keep_latest = 2.
    let report = ok_or_panic(
        store.prune_history_older_than(cutoff_ms, Some(2)).await,
        "prune_history_older_than",
    );

    assert_eq!(report.scheduled_task_runs, 3);
    assert_eq!(report.scheduled_task_webhook_deliveries, 2);
    assert_eq!(report.automation_runs, 2);
    assert_eq!(report.workflow_runs, 2);
    assert_eq!(report.workflow_run_steps, 3);
    assert_eq!(report.bot_runs, 2);
    assert_eq!(report.bot_items, 2);
    assert_eq!(report.bot_item_events, 5); // 3 from pruned items + 2 old events on retained done item
    assert_eq!(report.total_deleted(), 21);

    // Verify exact surviving rows in each table.
    let remaining_ids = |sql: &'static str| {
        let reader = store.db().reader();
        async move {
            let rows: Vec<String> =
                ok_or_panic(sqlx::query_scalar(sql).fetch_all(reader).await, sql);
            rows.into_iter().collect::<HashSet<String>>()
        }
    };

    assert_eq!(
        remaining_ids("SELECT id FROM scheduled_task_runs").await,
        HashSet::from([
            "str-old-4".to_string(),
            "str-old-running".to_string(),
            "str-fresh".to_string(),
        ])
    );
    assert_eq!(
        remaining_ids("SELECT id FROM scheduled_task_webhook_deliveries").await,
        HashSet::from(["wh-old-3".to_string(), "wh-fresh".to_string()])
    );
    assert_eq!(
        remaining_ids("SELECT id FROM automation_runs").await,
        HashSet::from([
            "ar-old-3".to_string(),
            "ar-old-pending".to_string(),
            "ar-fresh".to_string(),
        ])
    );
    assert_eq!(
        remaining_ids("SELECT id FROM workflow_runs").await,
        HashSet::from([
            "wf-old-waiting".to_string(),
            "wf-old-child-of-active".to_string(),
            "wf-old-3".to_string(),
            "wf-fresh".to_string(),
        ])
    );
    assert_eq!(
        remaining_ids("SELECT run_id FROM workflow_run_steps").await,
        HashSet::from([
            "wf-old-waiting".to_string(),
            "wf-old-child-of-active".to_string(),
            "wf-old-3".to_string(),
            "wf-fresh".to_string(),
        ])
    );
    let remaining_questions: i64 = ok_or_panic(
        sqlx::query_scalar("SELECT COUNT(*) FROM workflow_questions")
            .fetch_one(store.db().reader())
            .await,
        "count workflow_questions",
    );
    assert_eq!(remaining_questions, 0);

    assert_eq!(
        remaining_ids("SELECT id FROM bot_runs").await,
        HashSet::from([
            "br-old-3".to_string(),
            "br-old-queued".to_string(),
            "br-fresh".to_string(),
        ])
    );
    assert_eq!(
        remaining_ids("SELECT id FROM bot_items").await,
        HashSet::from([
            "bi-old-working".to_string(),
            "bi-old-done-retained".to_string(),
            "bi-fresh".to_string(),
        ])
    );
    assert_eq!(
        remaining_ids("SELECT id FROM bot_item_events").await,
        HashSet::from([
            "bie-w1".to_string(),
            "bie-w2".to_string(),
            "bie-w3".to_string(),
            "bie-w4".to_string(),
            "bie-r3".to_string(),
            "bie-r4".to_string(),
        ])
    );

    // Second run with the same cutoff is a no-op (idempotent).
    let second_report = ok_or_panic(
        store.prune_history_older_than(cutoff_ms, Some(2)).await,
        "second prune",
    );
    assert_eq!(second_report.total_deleted(), 0);
}

#[tokio::test]
async fn workspace_roots_list_project_roots_then_every_thread_worktree() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let project_dir = ok_or_panic(tempfile::tempdir(), "project tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "open db");
    let store = CoreStore::new(db);
    let project_root = project_dir.path().to_string_lossy().into_owned();

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: project_root.clone(),
                name: Some("Roots".to_string()),
                setup_script: None,
            })
            .await,
        "add project",
    );
    for worktree_path in [Some("/tmp/kc-worktree-a".to_string()), None] {
        ok_or_panic(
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
                        worktree_path,
                        start_from_origin: None,
                        initial_message: None,
                        worktree_submodules: None,
                    },
                    "opencode",
                )
                .await,
            "create thread",
        );
    }

    let roots = ok_or_panic(store.list_workspace_roots().await, "list roots");
    let projects = ok_or_panic(store.list_projects().await, "list projects");
    let threads = ok_or_panic(store.list_threads(None, true).await, "list threads");
    // Project roots come first; thread worktrees follow in no particular order.
    let project_roots: Vec<String> = projects
        .into_iter()
        .map(|project| project.root_path)
        .collect();
    assert_eq!(
        roots.get(..project_roots.len()),
        Some(project_roots.as_slice())
    );
    let mut thread_roots: Vec<String> = roots
        .get(project_roots.len()..)
        .map_or_else(Vec::new, <[String]>::to_vec);
    let mut expected: Vec<String> = threads
        .into_iter()
        .filter_map(|thread| thread.worktree_path)
        .collect();
    thread_roots.sort();
    expected.sort();
    assert_eq!(thread_roots, expected);
    assert!(expected.contains(&"/tmp/kc-worktree-a".to_string()));
    assert_eq!(
        ok_or_panic(store.count_pending_approvals().await, "count approvals"),
        0
    );
}
