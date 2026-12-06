//! Retention pruning for append-only history tables (scheduled task runs and webhook deliveries,
//! automation runs, workflow runs and steps, bot runs, bot items, and bot item events).

use sqlx::{Sqlite, Transaction};

use crate::CoreError;
use crate::store::{CoreStore, db_err, row_str};

/// Default retention window (30 days in milliseconds) for append-only history tables.
pub const DEFAULT_HISTORY_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Default number of most-recent rows retained per parent entity regardless of age.
pub const DEFAULT_HISTORY_KEEP_LATEST_PER_PARENT: i64 = 50;

/// Chunk size for `IN (?, ?, ...)` deletes so pruning never hits SQLite's bind-variable limit.
const DELETE_ID_CHUNK_SIZE: usize = 500;

/// Per-table deleted row counts returned by [`CoreStore::prune_history_older_than`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryPruneReport {
    pub scheduled_task_runs: u64,
    pub scheduled_task_webhook_deliveries: u64,
    pub automation_runs: u64,
    pub workflow_run_steps: u64,
    pub workflow_runs: u64,
    pub bot_runs: u64,
    pub bot_item_events: u64,
    pub bot_items: u64,
}

impl HistoryPruneReport {
    /// Total rows removed across all pruned history tables.
    pub fn total_deleted(&self) -> u64 {
        self.scheduled_task_runs
            .saturating_add(self.scheduled_task_webhook_deliveries)
            .saturating_add(self.automation_runs)
            .saturating_add(self.workflow_run_steps)
            .saturating_add(self.workflow_runs)
            .saturating_add(self.bot_runs)
            .saturating_add(self.bot_item_events)
            .saturating_add(self.bot_items)
    }
}

async fn delete_by_id_column_chunked(
    tx: &mut Transaction<'_, Sqlite>,
    table: &str,
    column: &str,
    ids: &[String],
    label: &str,
) -> Result<u64, CoreError> {
    let mut total_deleted: u64 = 0;
    for chunk in ids.chunks(DELETE_ID_CHUNK_SIZE) {
        if chunk.is_empty() {
            continue;
        }
        let placeholders = vec!["?"; chunk.len()].join(", ");
        let sql = format!("DELETE FROM {table} WHERE {column} IN ({placeholders})");
        // `table` and `column` are compile-time names from callers; ids are bound.
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
        for id in chunk {
            query = query.bind(id);
        }
        match query.execute(&mut **tx).await {
            Ok(res) => {
                total_deleted = total_deleted.saturating_add(res.rows_affected());
            }
            Err(err) => return Err(db_err(label, err)),
        }
    }
    Ok(total_deleted)
}

impl CoreStore {
    /// Deletes old completed history rows older than `cutoff_ms` from append-only tables:
    /// `scheduled_task_runs`, `scheduled_task_webhook_deliveries`, `automation_runs`,
    /// `workflow_run_steps`, `workflow_runs`, `bot_runs`, `bot_item_events`, and `bot_items`.
    ///
    /// Guarantees:
    /// - Runs inside a single SQLite transaction in child-first foreign-key order.
    /// - Never deletes rows for runs or bot items that are still in progress (or workflow runs
    ///   linked to an in-progress parent/child workflow run).
    /// - Retains the newest `keep_latest_per_parent` rows per natural parent entity (defaults to
    ///   [`DEFAULT_HISTORY_KEEP_LATEST_PER_PARENT`] when `None`).
    pub async fn prune_history_older_than(
        &self,
        cutoff_ms: i64,
        keep_latest_per_parent: Option<i64>,
    ) -> Result<HistoryPruneReport, CoreError> {
        let keep_latest = match keep_latest_per_parent {
            Some(count) => count.max(0),
            None => DEFAULT_HISTORY_KEEP_LATEST_PER_PARENT,
        };

        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin prune_history_older_than tx", err)),
        };

        // 1. scheduled_task_runs (parent: task_id)
        let scheduled_task_runs = match sqlx::query(
            "DELETE FROM scheduled_task_runs \
             WHERE id IN ( \
                 SELECT id FROM ( \
                     SELECT id, status, finished_at_ms, \
                            COALESCE(finished_at_ms, started_at_ms, scheduled_for_ms) AS effective_ts, \
                            ROW_NUMBER() OVER ( \
                                PARTITION BY task_id \
                                ORDER BY COALESCE(started_at_ms, scheduled_for_ms) DESC, id DESC \
                            ) AS row_num \
                     FROM scheduled_task_runs \
                 ) \
                 WHERE row_num > ? \
                   AND effective_ts < ? \
                   AND status IN ('succeeded', 'failed') \
                   AND finished_at_ms IS NOT NULL \
             )",
        )
        .bind(keep_latest)
        .bind(cutoff_ms)
        .execute(&mut *tx)
        .await
        {
            Ok(res) => res.rows_affected(),
            Err(err) => return Err(db_err("prune scheduled_task_runs", err)),
        };

        // 2. scheduled_task_webhook_deliveries (parent: task_id)
        let scheduled_task_webhook_deliveries = match sqlx::query(
            "DELETE FROM scheduled_task_webhook_deliveries \
             WHERE id IN ( \
                 SELECT id FROM ( \
                     SELECT id, received_at_ms, \
                            ROW_NUMBER() OVER ( \
                                PARTITION BY task_id \
                                ORDER BY received_at_ms DESC, id DESC \
                            ) AS row_num \
                     FROM scheduled_task_webhook_deliveries \
                 ) \
                 WHERE row_num > ? \
                   AND received_at_ms < ? \
             )",
        )
        .bind(keep_latest)
        .bind(cutoff_ms)
        .execute(&mut *tx)
        .await
        {
            Ok(res) => res.rows_affected(),
            Err(err) => return Err(db_err("prune scheduled_task_webhook_deliveries", err)),
        };

        // 3. automation_runs (parent: automation_id)
        let automation_runs = match sqlx::query(
            "DELETE FROM automation_runs \
             WHERE id IN ( \
                 SELECT id FROM ( \
                     SELECT id, status, finished_at_ms, \
                            COALESCE(finished_at_ms, started_at_ms) AS effective_ts, \
                            ROW_NUMBER() OVER ( \
                                PARTITION BY automation_id \
                                ORDER BY started_at_ms DESC, id DESC \
                            ) AS row_num \
                     FROM automation_runs \
                 ) \
                 WHERE row_num > ? \
                   AND effective_ts < ? \
                   AND status IN ('succeeded', 'failed', 'skipped') \
                   AND finished_at_ms IS NOT NULL \
             )",
        )
        .bind(keep_latest)
        .bind(cutoff_ms)
        .execute(&mut *tx)
        .await
        {
            Ok(res) => res.rows_affected(),
            Err(err) => return Err(db_err("prune automation_runs", err)),
        };

        // 4. workflow_run_steps -> workflow_questions -> workflow_runs (child-first; parent: workflow)
        let workflow_run_rows = match sqlx::query(
            "SELECT id FROM ( \
                 SELECT id, status, ended_at_ms, parent_run_id, \
                        COALESCE(ended_at_ms, updated_at_ms, started_at_ms) AS effective_ts, \
                        ROW_NUMBER() OVER ( \
                            PARTITION BY workflow \
                            ORDER BY started_at_ms DESC, id DESC \
                        ) AS row_num \
                 FROM workflow_runs \
             ) AS ranked \
             WHERE ranked.row_num > ? \
               AND ranked.effective_ts < ? \
               AND ranked.status IN ('completed', 'stopped', 'skipped', 'cancelled') \
               AND ranked.ended_at_ms IS NOT NULL \
               AND ( \
                   ranked.parent_run_id IS NULL \
                   OR NOT EXISTS ( \
                       SELECT 1 FROM workflow_runs AS parent \
                       WHERE parent.id = ranked.parent_run_id \
                         AND ( \
                             parent.status NOT IN ('completed', 'stopped', 'skipped', 'cancelled') \
                             OR parent.ended_at_ms IS NULL \
                         ) \
                   ) \
               ) \
               AND NOT EXISTS ( \
                   SELECT 1 FROM workflow_runs AS child \
                   WHERE child.parent_run_id = ranked.id \
                     AND ( \
                         child.status NOT IN ('completed', 'stopped', 'skipped', 'cancelled') \
                         OR child.ended_at_ms IS NULL \
                     ) \
               )",
        )
        .bind(keep_latest)
        .bind(cutoff_ms)
        .fetch_all(&mut *tx)
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("select prunable workflow_runs", err)),
        };

        let mut prunable_workflow_run_ids = Vec::with_capacity(workflow_run_rows.len());
        for row in &workflow_run_rows {
            match row_str(row, "id") {
                Ok(id) => prunable_workflow_run_ids.push(id),
                Err(err) => return Err(err),
            }
        }

        let mut workflow_run_steps: u64 = 0;
        let mut workflow_runs: u64 = 0;
        if !prunable_workflow_run_ids.is_empty() {
            workflow_run_steps = match delete_by_id_column_chunked(
                &mut tx,
                "workflow_run_steps",
                "run_id",
                &prunable_workflow_run_ids,
                "prune workflow_run_steps",
            )
            .await
            {
                Ok(count) => count,
                Err(err) => return Err(err),
            };
            if let Err(err) = delete_by_id_column_chunked(
                &mut tx,
                "workflow_questions",
                "run_id",
                &prunable_workflow_run_ids,
                "prune workflow_questions",
            )
            .await
            {
                return Err(err);
            }
            workflow_runs = match delete_by_id_column_chunked(
                &mut tx,
                "workflow_runs",
                "id",
                &prunable_workflow_run_ids,
                "prune workflow_runs",
            )
            .await
            {
                Ok(count) => count,
                Err(err) => return Err(err),
            };
        }

        // 5. bot_runs (parent: bot_id)
        let bot_runs = match sqlx::query(
            "DELETE FROM bot_runs \
             WHERE id IN ( \
                 SELECT id FROM ( \
                     SELECT id, status, finished_at_ms, \
                            COALESCE(finished_at_ms, started_at_ms) AS effective_ts, \
                            ROW_NUMBER() OVER ( \
                                PARTITION BY bot_id \
                                ORDER BY started_at_ms DESC, id DESC \
                            ) AS row_num \
                     FROM bot_runs \
                 ) \
                 WHERE row_num > ? \
                   AND effective_ts < ? \
                   AND status IN ('done', 'quiet', 'failed', 'cancelled') \
                   AND finished_at_ms IS NOT NULL \
             )",
        )
        .bind(keep_latest)
        .bind(cutoff_ms)
        .execute(&mut *tx)
        .await
        {
            Ok(res) => res.rows_affected(),
            Err(err) => return Err(db_err("prune bot_runs", err)),
        };

        // 6. bot_item_events -> bot_items (child-first; parent: bot_id)
        // Never prune the highest-numbered item per bot so `COALESCE(MAX(number), 0) + 1`
        // in `bots.rs` can never reuse a previously assigned item number.
        let prunable_bot_item_rows = match sqlx::query(
            "SELECT id FROM ( \
                 SELECT id, number, status, updated_at_ms, \
                        ROW_NUMBER() OVER ( \
                            PARTITION BY bot_id \
                            ORDER BY updated_at_ms DESC, id DESC \
                        ) AS row_num, \
                        MAX(number) OVER (PARTITION BY bot_id) AS max_number \
                 FROM bot_items \
             ) \
             WHERE row_num > ? \
               AND updated_at_ms < ? \
               AND status IN ('done', 'canceled') \
               AND number < max_number",
        )
        .bind(keep_latest)
        .bind(cutoff_ms)
        .fetch_all(&mut *tx)
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("select prunable bot_items", err)),
        };

        let mut prunable_bot_item_ids = Vec::with_capacity(prunable_bot_item_rows.len());
        for row in &prunable_bot_item_rows {
            match row_str(row, "id") {
                Ok(id) => prunable_bot_item_ids.push(id),
                Err(err) => return Err(err),
            }
        }

        let mut bot_item_events: u64 = 0;
        let mut bot_items: u64 = 0;
        if !prunable_bot_item_ids.is_empty() {
            let deleted_item_events = match delete_by_id_column_chunked(
                &mut tx,
                "bot_item_events",
                "item_id",
                &prunable_bot_item_ids,
                "prune bot_item_events for pruned items",
            )
            .await
            {
                Ok(count) => count,
                Err(err) => return Err(err),
            };
            bot_item_events = bot_item_events.saturating_add(deleted_item_events);

            bot_items = match delete_by_id_column_chunked(
                &mut tx,
                "bot_items",
                "id",
                &prunable_bot_item_ids,
                "prune bot_items",
            )
            .await
            {
                Ok(count) => count,
                Err(err) => return Err(err),
            };
        }

        // Also prune old events beyond `keep_latest` per item on retained terminal bot_items.
        let deleted_retained_item_events = match sqlx::query(
            "DELETE FROM bot_item_events \
             WHERE id IN ( \
                 SELECT id FROM ( \
                     SELECT e.id, e.created_at_ms, \
                            ROW_NUMBER() OVER ( \
                                PARTITION BY e.item_id \
                                ORDER BY e.created_at_ms DESC, e.id DESC \
                            ) AS row_num \
                     FROM bot_item_events AS e \
                     JOIN bot_items AS i ON i.id = e.item_id \
                     WHERE i.status IN ('done', 'canceled') \
                 ) \
                 WHERE row_num > ? \
                   AND created_at_ms < ? \
             )",
        )
        .bind(keep_latest)
        .bind(cutoff_ms)
        .execute(&mut *tx)
        .await
        {
            Ok(res) => res.rows_affected(),
            Err(err) => return Err(db_err("prune retained bot_item_events", err)),
        };
        bot_item_events = bot_item_events.saturating_add(deleted_retained_item_events);

        if let Err(err) = tx.commit().await {
            return Err(db_err("commit prune_history_older_than tx", err));
        }

        Ok(HistoryPruneReport {
            scheduled_task_runs,
            scheduled_task_webhook_deliveries,
            automation_runs,
            workflow_run_steps,
            workflow_runs,
            bot_runs,
            bot_item_events,
            bot_items,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Display;

    use crate::{CoreDb, CoreStore};

    fn ok_or_panic<T, E: Display>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(err) => panic!("{context}: {err}"),
        }
    }

    #[tokio::test]
    async fn prune_history_retains_highest_numbered_bot_item_to_prevent_number_reuse() {
        let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
        let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
        let store = CoreStore::new(db);
        let writer = store.db().writer();

        let old_ms = 1_000_000_i64;
        let cutoff_ms = 5_000_000_i64;
        let recent_ms = 6_000_000_i64;

        ok_or_panic(
            sqlx::query(
                "INSERT INTO bots (id, slug, name, purpose, agent_id, model_selection_json, \
                 runtime_mode, tools_json, notification_json, limits_json, created_at_ms, updated_at_ms) \
                 VALUES ('bot-1', 'helper', 'Helper', '', 'opencode', '{}', 'auto', '{}', '{}', '{}', ?, ?)",
            )
            .bind(old_ms)
            .bind(old_ms)
            .execute(writer)
            .await,
            "insert bot",
        );

        // Lower-numbered items (#1..#5) were updated more recently than cutoff.
        for num in 1_i64..=5 {
            let item_id = format!("item-{num}");
            let ts = recent_ms + num;
            ok_or_panic(
                sqlx::query(
                    "INSERT INTO bot_items (id, bot_id, number, title, status, created_at_ms, updated_at_ms) \
                     VALUES (?, 'bot-1', ?, 'Recent item', 'done', ?, ?)",
                )
                .bind(&item_id)
                .bind(num)
                .bind(ts)
                .bind(ts)
                .execute(writer)
                .await,
                "insert recent bot_item",
            );
        }

        // Old lower-numbered done item (#6) beyond keep_latest=5 should be pruned.
        ok_or_panic(
            sqlx::query(
                "INSERT INTO bot_items (id, bot_id, number, title, status, created_at_ms, updated_at_ms) \
                 VALUES ('item-6', 'bot-1', 6, 'Old prunable item', 'done', ?, ?)",
            )
            .bind(old_ms)
            .bind(old_ms)
            .execute(writer)
            .await,
            "insert old prunable bot_item",
        );

        // Highest-numbered item (#60) is done and older than cutoff; must still be retained.
        ok_or_panic(
            sqlx::query(
                "INSERT INTO bot_items (id, bot_id, number, title, status, created_at_ms, updated_at_ms) \
                 VALUES ('item-60', 'bot-1', 60, 'Highest numbered item', 'done', ?, ?)",
            )
            .bind(old_ms - 10)
            .bind(old_ms - 10)
            .execute(writer)
            .await,
            "insert highest-numbered bot_item",
        );

        let report = ok_or_panic(
            store.prune_history_older_than(cutoff_ms, Some(5)).await,
            "prune_history_older_than",
        );
        assert_eq!(report.bot_items, 1, "only item #6 should be pruned");

        let retained_60: Option<String> = ok_or_panic(
            sqlx::query_scalar("SELECT id FROM bot_items WHERE bot_id = 'bot-1' AND number = 60")
                .fetch_optional(store.db().reader())
                .await,
            "query item #60",
        );
        assert_eq!(retained_60.as_deref(), Some("item-60"));

        let max_number: Option<i64> = ok_or_panic(
            sqlx::query_scalar("SELECT MAX(number) FROM bot_items WHERE bot_id = 'bot-1'")
                .fetch_one(store.db().reader())
                .await,
            "query MAX(number)",
        );
        assert_eq!(max_number, Some(60));
    }
}
