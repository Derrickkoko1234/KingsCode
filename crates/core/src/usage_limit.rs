//! A turn stopped by an agent usage limit: the limit and its reset time recorded on the thread
//! when the failed turn is stored, the user's recovery choice (resume at the reset, snooze until
//! it), and the bookkeeping the daemon's auto-resume needs. A new turn clears the limit.

use kingscode_protocol::{DurableEvent, Thread, ThreadUsageLimit, TurnFailureClass};
use sqlx::SqliteConnection;
use sqlx::sqlite::SqliteRow;

use crate::CoreError;
use crate::store::{CoreStore, db_err, now_epoch_ms, row_i64, row_opt_i64, row_opt_str};

/// Reads a thread row's usage-limit columns; `None` while the thread is not limited.
pub(crate) fn row_to_thread_usage_limit(
    row: &SqliteRow,
) -> Result<Option<Box<ThreadUsageLimit>>, CoreError> {
    let turn_id = match row_opt_str(row, "usage_limit_turn_id") {
        Ok(Some(turn_id)) => turn_id,
        Ok(None) => return Ok(None),
        Err(err) => return Err(err),
    };
    let reset_at_ms = match row_opt_i64(row, "usage_limit_reset_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let auto_resume = match row_opt_i64(row, "limit_auto_resume") {
        Ok(value) => value.map(|flag| flag != 0),
        Err(err) => return Err(err),
    };
    let snooze = match row_i64(row, "limit_snooze") {
        Ok(value) => value != 0,
        Err(err) => return Err(err),
    };
    let resume_attempts = match row_i64(row, "limit_resume_attempts") {
        Ok(value) => match u32::try_from(value.max(0)) {
            Ok(attempts) => attempts,
            Err(_) => u32::MAX,
        },
        Err(err) => return Err(err),
    };
    Ok(Some(Box::new(ThreadUsageLimit {
        turn_id,
        reset_at_ms,
        auto_resume,
        snooze,
        resume_attempts,
    })))
}

/// Applies a stored turn-ending event to the thread's limit columns, inside the transaction that
/// stores the event. A usage-limit failure records the limit; a turn that ends any other way
/// ends the chain of automatic resumes. Returns whether the thread became limited.
pub(crate) async fn project_turn_end(
    tx: &mut SqliteConnection,
    thread_id: &str,
    event: &DurableEvent,
) -> Result<bool, CoreError> {
    match event {
        DurableEvent::TurnFailed {
            turn_id,
            failure_class: Some(TurnFailureClass::UsageLimit),
            usage_limit_reset_at_ms,
            ..
        } => {
            // The user's choice and the attempt count stay: they belong to the resume chain
            // this limit may continue.
            match sqlx::query(
                "UPDATE threads SET usage_limit_turn_id = ?, usage_limit_reset_at_ms = ?, \
                 limit_snooze = 0, limit_resume_pending = 0 WHERE id = ?",
            )
            .bind(turn_id)
            .bind(usage_limit_reset_at_ms)
            .bind(thread_id)
            .execute(&mut *tx)
            .await
            {
                Ok(_) => Ok(true),
                Err(err) => Err(db_err("record usage limit", err)),
            }
        }
        DurableEvent::TurnCompleted { .. }
        | DurableEvent::TurnInterrupted { .. }
        | DurableEvent::TurnFailed { .. } => {
            match sqlx::query(
                "UPDATE threads SET limit_resume_attempts = 0, limit_auto_resume = NULL \
                 WHERE id = ? AND limit_resume_attempts > 0",
            )
            .bind(thread_id)
            .execute(&mut *tx)
            .await
            {
                Ok(_) => Ok(false),
                Err(err) => Err(db_err("end usage limit resume chain", err)),
            }
        }
        _ => Ok(false),
    }
}

/// SQL run when a new turn starts: the limit is over. The resume that is in flight
/// (`limit_resume_pending`) keeps its chain; any other turn starts a fresh one. A snooze the
/// recovery set (until the reset) ends with it; `create_turn` wakes the thread either way.
pub(crate) const CLEAR_LIMIT_FOR_NEW_TURN_SQL: &str = "UPDATE threads SET \
     usage_limit_turn_id = NULL, usage_limit_reset_at_ms = NULL, limit_snooze = 0, \
     limit_auto_resume = CASE WHEN limit_resume_pending = 1 THEN limit_auto_resume ELSE NULL END, \
     limit_resume_attempts = CASE WHEN limit_resume_pending = 1 THEN limit_resume_attempts ELSE 0 END, \
     limit_resume_pending = 0 WHERE id = ?";

impl CoreStore {
    /// Applies the user's recovery choice for the thread's current limit and broadcasts the
    /// updated thread. Choosing to resume restarts the attempt count.
    ///
    /// # Errors
    /// `NotFound` for an unknown thread; `InvalidState` when the thread is no longer stopped by
    /// that turn's limit; `InvalidInput` when snoozing past a reset that has already happened.
    pub async fn set_limit_recovery(
        &self,
        thread_id: &str,
        turn_id: &str,
        reset_at_ms: i64,
        auto_resume: Option<bool>,
        snooze: Option<bool>,
    ) -> Result<Thread, CoreError> {
        let thread = match self.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        let current = thread
            .usage_limit
            .as_deref()
            .filter(|limit| limit.turn_id == turn_id && limit.reset_at_ms == Some(reset_at_ms));
        if current.is_none() {
            return Err(CoreError::InvalidState(
                "The usage limit changed; reload the thread.".to_string(),
            ));
        }
        let now_ms = now_epoch_ms();
        if snooze == Some(true) && reset_at_ms <= now_ms {
            return Err(CoreError::InvalidInput(
                "The reset time has passed. Retry the thread manually.".to_string(),
            ));
        }
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin set_limit_recovery tx", err)),
        };
        if let Some(choice) = auto_resume
            && let Err(err) = sqlx::query(
                "UPDATE threads SET limit_auto_resume = ?, limit_resume_attempts = 0 WHERE id = ?",
            )
            .bind(choice)
            .bind(thread_id)
            .execute(&mut *tx)
            .await
        {
            return Err(db_err("set limit auto-resume", err));
        }
        let snooze_result = match snooze {
            Some(true) => Some(
                sqlx::query(
                    "UPDATE threads SET limit_snooze = 1, snoozed_until_ms = ?, snoozed_at_ms = ? \
                     WHERE id = ?",
                )
                .bind(reset_at_ms)
                .bind(now_ms)
                .bind(thread_id),
            ),
            // Waking only undoes the snooze this recovery set (until the reset).
            Some(false) => Some(
                sqlx::query(
                    "UPDATE threads SET limit_snooze = 0, \
                     snoozed_until_ms = CASE WHEN snoozed_until_ms = ?1 THEN NULL ELSE snoozed_until_ms END, \
                     snoozed_at_ms = CASE WHEN snoozed_until_ms = ?1 THEN NULL ELSE snoozed_at_ms END \
                     WHERE id = ?2",
                )
                .bind(reset_at_ms)
                .bind(thread_id),
            ),
            None => None,
        };
        if let Some(query) = snooze_result
            && let Err(err) = query.execute(&mut *tx).await
        {
            return Err(db_err("set limit snooze", err));
        }
        if let Err(err) = sqlx::query("UPDATE threads SET updated_at_ms = ? WHERE id = ?")
            .bind(now_ms)
            .bind(thread_id)
            .execute(&mut *tx)
            .await
        {
            return Err(db_err("touch thread for limit recovery", err));
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("commit set_limit_recovery tx", err));
        }
        self.publish_thread_updated(thread_id).await
    }

    /// Marks an automatic resume of the thread's limited turn as started: one more attempt in the
    /// chain, and the next new turn continues it. `false` when the thread is no longer stopped by
    /// that turn's limit (another resume, or the user, got there first).
    pub async fn begin_usage_limit_resume(
        &self,
        thread_id: &str,
        turn_id: &str,
    ) -> Result<bool, CoreError> {
        match sqlx::query(
            "UPDATE threads SET limit_resume_attempts = limit_resume_attempts + 1, \
             limit_resume_pending = 1 WHERE id = ? AND usage_limit_turn_id = ?",
        )
        .bind(thread_id)
        .bind(turn_id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected() == 1),
            Err(err) => Err(db_err("begin usage limit resume", err)),
        }
    }

    /// Undoes `begin_usage_limit_resume` for a resume that could not start. `refund_attempt` gives
    /// the attempt back, for a failure that says nothing about the limit (the thread was busy).
    pub async fn abort_usage_limit_resume(
        &self,
        thread_id: &str,
        refund_attempt: bool,
    ) -> Result<(), CoreError> {
        match sqlx::query(
            "UPDATE threads SET limit_resume_pending = 0, limit_resume_attempts = \
             CASE WHEN ? AND limit_resume_attempts > 0 THEN limit_resume_attempts - 1 \
             ELSE limit_resume_attempts END WHERE id = ?",
        )
        .bind(refund_attempt)
        .bind(thread_id)
        .execute(self.db().writer())
        .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("abort usage limit resume", err)),
        }
    }

    /// Clears resumes marked in flight by a daemon that stopped before their turn started.
    pub async fn reset_usage_limit_resume_pending(&self) -> Result<u64, CoreError> {
        match sqlx::query(
            "UPDATE threads SET limit_resume_pending = 0 WHERE limit_resume_pending = 1",
        )
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected()),
            Err(err) => Err(db_err("reset pending usage limit resumes", err)),
        }
    }

    /// Runs once a usage limit is recorded: snoozes the thread until the reset when the user
    /// turned on "Snooze until limits reset" (the UI's `snoozeLimitedThreads` setting), then
    /// broadcasts the thread. The snooze is applied here, once, so waking the thread later is
    /// not undone.
    pub(crate) async fn after_usage_limit_recorded(&self, thread_id: &str) {
        let snooze_enabled = match self.get_ui_settings().await {
            Ok(Some(settings)) => {
                settings
                    .get("snoozeLimitedThreads")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
            }
            Ok(None) => false,
            Err(err) => {
                tracing::warn!(error = %err, "could not read UI settings for a usage limit");
                false
            }
        };
        if snooze_enabled && let Ok(thread) = self.get_thread(thread_id).await {
            let limit = thread.usage_limit.as_deref();
            if let Some(limit) = limit
                && let Some(reset_at_ms) = limit.reset_at_ms
                && reset_at_ms > now_epoch_ms()
            {
                match self
                    .set_limit_recovery(thread_id, &limit.turn_id, reset_at_ms, None, Some(true))
                    .await
                {
                    Ok(_) => return,
                    Err(err) => {
                        tracing::warn!(thread_id, error = %err, "could not snooze a limited thread");
                    }
                }
            }
        }
        if let Err(err) = self.publish_thread_updated(thread_id).await {
            tracing::warn!(thread_id, error = %err, "could not broadcast the thread's usage limit");
        }
    }

    /// Reads the thread and broadcasts it as updated.
    pub(crate) async fn publish_thread_updated(
        &self,
        thread_id: &str,
    ) -> Result<Thread, CoreError> {
        let thread = match self.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        self.bus().publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(thread)
    }
}
