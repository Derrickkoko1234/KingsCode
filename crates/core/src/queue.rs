//! Per-thread follow-up message queue.
//!
//! Every change appends a durable `QueueUpdated` event carrying the whole queue, so clients
//! rebuild it from thread replay like any other thread state. Draining (starting the next
//! message when a turn ends) is the agent manager's job; this module only stores.

use kingscode_protocol::{AgentConfigValue, AttachmentRef, DurableEvent, QueuedMessage};
use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use crate::CoreError;
use crate::store::{CoreStore, db_err, now_epoch_ms, row_i64, row_opt_str, row_str};

const QUEUE_COLUMNS: &str = "id, thread_id, position, prompt_text, attachments_json, message_id, \
                             model, config_values_json, created_at_ms, provider_text, context_json, \
                             provider_agent_id";

/// The content of a message to queue.
#[derive(Debug, Clone, Default)]
pub struct NewQueuedMessage {
    pub text: String,
    pub attachments: Vec<AttachmentRef>,
    pub message_id: Option<String>,
    pub model: Option<String>,
    pub config_values: Vec<AgentConfigValue>,
    /// Agent-facing prompt when it differs from the displayed `text`.
    pub provider_text: Option<String>,
    /// Structured client context (for example inline diff comments).
    pub context_json: Option<serde_json::Value>,
    /// The agent to run this message on when it differs from the thread's.
    pub provider_agent_id: Option<String>,
}

fn decode_json<T: serde::de::DeserializeOwned>(raw: &str, what: &str) -> Result<T, CoreError> {
    match serde_json::from_str::<T>(raw) {
        Ok(value) => Ok(value),
        Err(err) => Err(CoreError::Serialization(format!("decode {what}: {err}"))),
    }
}

fn encode_json<T: serde::Serialize>(value: &T, what: &str) -> Result<String, CoreError> {
    match serde_json::to_string(value) {
        Ok(json) => Ok(json),
        Err(err) => Err(CoreError::Serialization(format!("encode {what}: {err}"))),
    }
}

fn row_to_queued_message(row: &SqliteRow) -> Result<QueuedMessage, CoreError> {
    let attachments = match row_str(row, "attachments_json") {
        Ok(raw) => match decode_json::<Vec<AttachmentRef>>(&raw, "queued attachments") {
            Ok(list) => list,
            Err(err) => return Err(err),
        },
        Err(err) => return Err(err),
    };
    let config_values = match row_str(row, "config_values_json") {
        Ok(raw) => match decode_json::<Vec<AgentConfigValue>>(&raw, "queued config values") {
            Ok(list) => list,
            Err(err) => return Err(err),
        },
        Err(err) => return Err(err),
    };
    let context_json = match row_opt_str(row, "context_json") {
        Ok(Some(raw)) => match decode_json::<serde_json::Value>(&raw, "queued context") {
            Ok(value) => Some(value),
            Err(err) => return Err(err),
        },
        Ok(None) => None,
        Err(err) => return Err(err),
    };
    Ok(QueuedMessage {
        id: match row_str(row, "id") {
            Ok(v) => v,
            Err(err) => return Err(err),
        },
        thread_id: match row_str(row, "thread_id") {
            Ok(v) => v,
            Err(err) => return Err(err),
        },
        position: match row_i64(row, "position") {
            Ok(v) => v,
            Err(err) => return Err(err),
        },
        text: match row_str(row, "prompt_text") {
            Ok(v) => v,
            Err(err) => return Err(err),
        },
        attachments,
        message_id: match row_opt_str(row, "message_id") {
            Ok(v) => v,
            Err(err) => return Err(err),
        },
        model: match row_opt_str(row, "model") {
            Ok(v) => v,
            Err(err) => return Err(err),
        },
        config_values,
        provider_text: match row_opt_str(row, "provider_text") {
            Ok(v) => v,
            Err(err) => return Err(err),
        },
        context_json,
        provider_agent_id: match row_opt_str(row, "provider_agent_id") {
            Ok(v) => v,
            Err(err) => return Err(err),
        },
        created_at_ms: match row_i64(row, "created_at_ms") {
            Ok(v) => v,
            Err(err) => return Err(err),
        },
    })
}

/// Encodes optional client context for its JSON text column.
fn encode_context(context_json: Option<&serde_json::Value>) -> Result<Option<String>, CoreError> {
    match context_json {
        Some(value) => match encode_json(value, "queued context") {
            Ok(json) => Ok(Some(json)),
            Err(err) => Err(err),
        },
        None => Ok(None),
    }
}

fn not_found(queued_message_id: &str) -> CoreError {
    CoreError::NotFound(format!("queued message '{queued_message_id}'"))
}

impl CoreStore {
    /// The thread's queue in run order.
    pub async fn list_queued_messages(
        &self,
        thread_id: &str,
    ) -> Result<Vec<QueuedMessage>, CoreError> {
        let rows = match sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {QUEUE_COLUMNS} FROM queued_messages WHERE thread_id = ? \
             ORDER BY position ASC, created_at_ms ASC"
        )))
        .bind(thread_id)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list_queued_messages", err)),
        };
        let mut list = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_queued_message(row) {
                Ok(item) => list.push(item),
                Err(err) => return Err(err),
            }
        }
        Ok(list)
    }

    /// One queued message by ID, or the next to run when `queued_message_id` is `None`.
    pub async fn get_queued_message(
        &self,
        thread_id: &str,
        queued_message_id: Option<&str>,
    ) -> Result<Option<QueuedMessage>, CoreError> {
        let list = match self.list_queued_messages(thread_id).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        Ok(match queued_message_id {
            Some(id) => list.into_iter().find(|item| item.id == id),
            None => list.into_iter().next(),
        })
    }

    /// Adds a message at the end of the queue, or at the front when `at_front` is set (a steer).
    pub async fn enqueue_message(
        &self,
        thread_id: &str,
        message: NewQueuedMessage,
        at_front: bool,
    ) -> Result<QueuedMessage, CoreError> {
        let id = Uuid::new_v4().to_string();
        let attachments_json = match encode_json(&message.attachments, "queued attachments") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let config_values_json = match encode_json(&message.config_values, "queued config values") {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let context_json = match encode_context(message.context_json.as_ref()) {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let position_sql = if at_front {
            "(SELECT COALESCE(MIN(position), 1) - 1 FROM queued_messages WHERE thread_id = ?)"
        } else {
            "(SELECT COALESCE(MAX(position), 0) + 1 FROM queued_messages WHERE thread_id = ?)"
        };
        if let Err(err) = sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO queued_messages ({QUEUE_COLUMNS}) VALUES (?, ?, {position_sql}, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )))
        .bind(&id)
        .bind(thread_id)
        .bind(thread_id)
        .bind(&message.text)
        .bind(&attachments_json)
        .bind(&message.message_id)
        .bind(&message.model)
        .bind(&config_values_json)
        .bind(now_epoch_ms())
        .bind(&message.provider_text)
        .bind(&context_json)
        .bind(&message.provider_agent_id)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("enqueue_message", err));
        }

        let queue = match self.publish_queue(thread_id).await {
            Ok(queue) => queue,
            Err(err) => return Err(err),
        };
        match queue.into_iter().find(|item| item.id == id) {
            Some(item) => Ok(item),
            None => Err(not_found(&id)),
        }
    }

    /// Removes a queued message (cancelled, or started as a turn). Returns `false` if it was
    /// already gone.
    pub async fn remove_queued_message(
        &self,
        thread_id: &str,
        queued_message_id: &str,
    ) -> Result<bool, CoreError> {
        let result = match sqlx::query("DELETE FROM queued_messages WHERE id = ? AND thread_id = ?")
            .bind(queued_message_id)
            .bind(thread_id)
            .execute(self.db().writer())
            .await
        {
            Ok(result) => result,
            Err(err) => return Err(db_err("remove_queued_message", err)),
        };
        let removed = result.rows_affected() > 0;
        if removed && let Err(err) = self.publish_queue(thread_id).await {
            return Err(err);
        }
        Ok(removed)
    }

    /// Moves a queued message before `before_queued_message_id`, or to the end when `None`.
    pub async fn move_queued_message(
        &self,
        thread_id: &str,
        queued_message_id: &str,
        before_queued_message_id: Option<&str>,
    ) -> Result<Vec<QueuedMessage>, CoreError> {
        let mut order = match self.list_queued_messages(thread_id).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        let Some(from) = order.iter().position(|item| item.id == queued_message_id) else {
            return Err(not_found(queued_message_id));
        };
        if before_queued_message_id == Some(queued_message_id) {
            return Ok(order);
        }
        let moved = order.remove(from);
        let to = match before_queued_message_id {
            Some(before_id) => match order.iter().position(|item| item.id == before_id) {
                Some(index) => index,
                None => return Err(not_found(before_id)),
            },
            None => order.len(),
        };
        order.insert(to, moved);

        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin move_queued_message tx", err)),
        };
        for (position, item) in (1_i64..).zip(order.iter()) {
            if let Err(err) = sqlx::query(
                "UPDATE queued_messages SET position = ? WHERE id = ? AND thread_id = ?",
            )
            .bind(position)
            .bind(&item.id)
            .bind(thread_id)
            .execute(&mut *tx)
            .await
            {
                return Err(db_err("move_queued_message", err));
            }
        }
        if let Err(err) = tx.commit().await {
            return Err(db_err("commit move_queued_message tx", err));
        }
        self.publish_queue(thread_id).await
    }

    /// Replaces a queued message's text, and its attachments when `attachments` is given.
    ///
    /// `provider_text` and `context_json` are always replaced (cleared when `None`): they
    /// describe the old text and would be stale after an edit.
    pub async fn edit_queued_message(
        &self,
        thread_id: &str,
        queued_message_id: &str,
        text: &str,
        attachments: Option<&[AttachmentRef]>,
        provider_text: Option<&str>,
        context_json: Option<&serde_json::Value>,
    ) -> Result<Vec<QueuedMessage>, CoreError> {
        let context_json = match encode_context(context_json) {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        let attachments_json = match attachments {
            Some(list) => match encode_json(&list, "queued attachments") {
                Ok(json) => Some(json),
                Err(err) => return Err(err),
            },
            None => None,
        };
        let result = match sqlx::query(
            "UPDATE queued_messages SET prompt_text = ?, \
             attachments_json = COALESCE(?, attachments_json), provider_text = ?, context_json = ? \
             WHERE id = ? AND thread_id = ?",
        )
        .bind(text)
        .bind(&attachments_json)
        .bind(provider_text)
        .bind(&context_json)
        .bind(queued_message_id)
        .bind(thread_id)
        .execute(self.db().writer())
        .await
        {
            Ok(result) => result,
            Err(err) => return Err(db_err("edit_queued_message", err)),
        };
        if result.rows_affected() == 0 {
            return Err(not_found(queued_message_id));
        }
        self.publish_queue(thread_id).await
    }

    /// Records the current queue as a `QueueUpdated` event and returns it.
    async fn publish_queue(&self, thread_id: &str) -> Result<Vec<QueuedMessage>, CoreError> {
        let queued = match self.list_queued_messages(thread_id).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        match self
            .append_durable_event(
                thread_id,
                None,
                DurableEvent::QueueUpdated {
                    thread_id: thread_id.to_string(),
                    queued: queued.clone(),
                },
            )
            .await
        {
            Ok(_) => Ok(queued),
            Err(err) => Err(err),
        }
    }
}
