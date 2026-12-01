//! Paged reads of a thread's recent conversation (user and assistant messages), for tools that
//! let one agent look at another thread without loading its whole event log.

use kingscode_protocol::DurableEvent;

use crate::CoreError;
use crate::store::{CoreStore, db_err, row_to_event_record};

/// Largest page a caller can ask for.
pub const MAX_THREAD_MESSAGES_PAGE: usize = 50;

/// One message of a thread's conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadMessage {
    /// Position in the thread's event log; pass the oldest `seq` of a page as `before_seq` to
    /// read the page before it.
    pub seq: i64,
    pub turn_id: Option<String>,
    /// `user` or `assistant`.
    pub role: &'static str,
    pub text: String,
    pub created_at_ms: i64,
}

impl CoreStore {
    /// The newest `limit` messages (at most [`MAX_THREAD_MESSAGES_PAGE`]) of `thread_id`, oldest
    /// first, skipping turns that were rolled back. With `before_seq`, only messages older than
    /// that position, to page backwards.
    ///
    /// # Errors
    /// Database errors.
    pub async fn recent_thread_messages(
        &self,
        thread_id: &str,
        before_seq: Option<i64>,
        limit: usize,
    ) -> Result<Vec<ThreadMessage>, CoreError> {
        let page = limit.clamp(1, MAX_THREAD_MESSAGES_PAGE);
        let page = match i64::try_from(page) {
            Ok(page) => page,
            Err(_) => 1,
        };
        let rows = match sqlx::query(
            "SELECT thread_id, seq, turn_id, payload_json, created_at_ms FROM thread_events \
             WHERE thread_id = ?1 AND kind IN ('user_message', 'message_completed') \
             AND (?2 IS NULL OR seq < ?2) \
             AND (turn_id IS NULL OR turn_id NOT IN \
                  (SELECT id FROM turns WHERE thread_id = ?1 AND status = 'superseded')) \
             ORDER BY seq DESC LIMIT ?3",
        )
        .bind(thread_id)
        .bind(before_seq)
        .bind(page)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("read recent thread messages", err)),
        };
        let mut messages = Vec::with_capacity(rows.len());
        for row in &rows {
            let record = match row_to_event_record(row) {
                Ok(record) => record,
                Err(err) => return Err(err),
            };
            let (role, text) = match record.event {
                DurableEvent::UserMessage { text, .. } => ("user", text),
                DurableEvent::MessageCompleted { text, .. } => ("assistant", text),
                _ => continue,
            };
            messages.push(ThreadMessage {
                seq: record.seq,
                turn_id: record.turn_id,
                role,
                text,
                created_at_ms: record.created_at_ms,
            });
        }
        messages.reverse();
        Ok(messages)
    }
}
