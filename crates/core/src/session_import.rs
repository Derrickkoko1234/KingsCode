//! Importing a conversation an agent CLI recorded outside KingsCode (a Claude Code or Codex
//! session) as a KingsCode thread. The thread keeps the CLI's session id as its provider session,
//! so its next turn resumes the same conversation in the agent.

use std::collections::HashSet;

use kingscode_protocol::{DurableEvent, Thread, ThreadCreateParams, TurnStatus};
use uuid::Uuid;

use crate::CoreError;
use crate::store::{CoreStore, db_err, row_opt_str, turn_status_str};

/// One tool call the agent made in an imported turn.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedToolCall {
    pub call_id: String,
    pub title: String,
    /// ACP-style kind (`execute`, `read`, `edit`, `search`, `fetch`, `think`, `other`).
    pub tool_kind: String,
    pub raw_input: serde_json::Value,
    pub output: Option<String>,
    pub failed: bool,
}

/// What the agent produced in a turn, in transcript order.
#[derive(Debug, Clone, PartialEq)]
pub enum ImportedItem {
    Assistant(String),
    Thinking(String),
    Tool(ImportedToolCall),
}

/// One user prompt and everything the agent did in answer to it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedTurn {
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
    pub user_text: String,
    pub items: Vec<ImportedItem>,
    /// The user stopped the turn before the agent finished.
    pub interrupted: bool,
}

/// A recorded session to import into a project.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportSessionRequest {
    pub project_id: String,
    pub title: String,
    pub provider_agent_id: String,
    pub model: Option<String>,
    /// The CLI's own session id, resumed by the thread's next turn.
    pub provider_session_id: String,
    pub turns: Vec<ImportedTurn>,
}

impl CoreStore {
    /// Every provider session id a thread already holds, so a scan can skip sessions that are
    /// KingsCode threads (or were imported before).
    ///
    /// # Errors
    /// Database errors.
    pub async fn provider_session_ids(&self) -> Result<HashSet<String>, CoreError> {
        let rows = match sqlx::query(
            "SELECT provider_session_id FROM threads WHERE provider_session_id IS NOT NULL",
        )
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list provider session ids", err)),
        };
        let mut ids = HashSet::with_capacity(rows.len());
        for row in &rows {
            match row_opt_str(row, "provider_session_id") {
                Ok(Some(id)) if !id.is_empty() => {
                    ids.insert(id);
                }
                Ok(_) => {}
                Err(err) => return Err(err),
            }
        }
        Ok(ids)
    }

    /// Creates an idle thread in `request.project_id` holding the session's turns, dated as the
    /// session was, with the session id as its provider session.
    ///
    /// # Errors
    /// `InvalidInput` for a session without turns; `NotFound` for an unknown project; database
    /// errors otherwise.
    pub async fn import_session(&self, request: ImportSessionRequest) -> Result<Thread, CoreError> {
        let (Some(first), Some(last)) = (request.turns.first(), request.turns.last()) else {
            return Err(CoreError::InvalidInput(
                "The session has no messages to import.".to_string(),
            ));
        };
        let created_at_ms = first.started_at_ms;
        let updated_at_ms = last.finished_at_ms.max(last.started_at_ms);
        let created = match self
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: request.project_id.clone(),
                    title: Some(request.title.clone()),
                    provider: None,
                    provider_agent_id: Some(request.provider_agent_id.clone()),
                    model: request.model.clone(),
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
                &request.provider_agent_id,
            )
            .await
        {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };

        let mut batch: Vec<(Option<String>, DurableEvent)> = Vec::new();
        for (position, turn) in request.turns.iter().enumerate() {
            let turn_index = match i64::try_from(position) {
                Ok(index) => index + 1,
                Err(_) => break,
            };
            let turn_id = Uuid::new_v4().to_string();
            let status = if turn.interrupted {
                TurnStatus::Interrupted
            } else {
                TurnStatus::Completed
            };
            if let Err(err) = sqlx::query(
                "INSERT INTO turns (id, thread_id, turn_index, status, started_at_ms, finished_at_ms) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(&turn_id)
            .bind(&created.id)
            .bind(turn_index)
            .bind(turn_status_str(status))
            .bind(turn.started_at_ms)
            .bind(turn.finished_at_ms)
            .execute(self.db().writer())
            .await
            {
                return Err(db_err("insert imported turn", err));
            }
            turn_events(&created.id, &turn_id, turn_index, turn, &mut batch);
        }
        if let Err(err) = self.append_durable_events(&created.id, batch).await {
            return Err(err);
        }

        if let Err(err) = sqlx::query(
            "UPDATE threads SET provider_session_id = ?, created_at_ms = ?, updated_at_ms = ? \
             WHERE id = ?",
        )
        .bind(&request.provider_session_id)
        .bind(created_at_ms)
        .bind(updated_at_ms)
        .bind(&created.id)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("record imported session", err));
        }
        let thread = match self.get_thread(&created.id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        self.bus().publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(thread)
    }
}

/// The durable events that replay `turn` in the timeline.
fn turn_events(
    thread_id: &str,
    turn_id: &str,
    turn_index: i64,
    turn: &ImportedTurn,
    batch: &mut Vec<(Option<String>, DurableEvent)>,
) {
    let thread_id = thread_id.to_string();
    let turn_id = turn_id.to_string();
    let event_turn_id = turn_id.clone();
    let mut push = move |event: DurableEvent| batch.push((Some(event_turn_id.clone()), event));
    push(DurableEvent::TurnStarted {
        thread_id: thread_id.clone(),
        turn_id: turn_id.clone(),
        turn_index,
        started_at_ms: turn.started_at_ms,
    });
    push(DurableEvent::UserMessage {
        thread_id: thread_id.clone(),
        turn_id: turn_id.clone(),
        message_id: Uuid::new_v4().to_string(),
        text: turn.user_text.clone(),
        attachments: Vec::new(),
        context_json: None,
    });
    let mut content_index: u32 = 0;
    for item in &turn.items {
        match item {
            ImportedItem::Assistant(text) => {
                push(DurableEvent::MessageCompleted {
                    thread_id: thread_id.clone(),
                    turn_id: turn_id.clone(),
                    message_id: Uuid::new_v4().to_string(),
                    content_index,
                    text: text.clone(),
                });
                content_index = content_index.saturating_add(1);
            }
            ImportedItem::Thinking(text) => {
                push(DurableEvent::ThinkingCompleted {
                    thread_id: thread_id.clone(),
                    turn_id: turn_id.clone(),
                    message_id: Uuid::new_v4().to_string(),
                    content_index,
                    text: text.clone(),
                });
                content_index = content_index.saturating_add(1);
            }
            ImportedItem::Tool(call) => {
                push(DurableEvent::ToolCallStarted {
                    thread_id: thread_id.clone(),
                    turn_id: turn_id.clone(),
                    call_id: call.call_id.clone(),
                    title: call.title.clone(),
                    tool_kind: call.tool_kind.clone(),
                    raw_input: call.raw_input.clone(),
                    parent_call_id: None,
                });
                push(DurableEvent::ToolCallFinished {
                    thread_id: thread_id.clone(),
                    turn_id: turn_id.clone(),
                    call_id: call.call_id.clone(),
                    status: if call.failed { "failed" } else { "completed" }.to_string(),
                    output: call.output.clone(),
                    raw_output: None,
                    images: Vec::new(),
                });
            }
        }
    }
    if turn.interrupted {
        push(DurableEvent::TurnInterrupted {
            thread_id,
            turn_id,
            reason: "interrupted".to_string(),
            finished_at_ms: turn.finished_at_ms,
        });
    } else {
        push(DurableEvent::TurnCompleted {
            thread_id,
            turn_id,
            stop_reason: "end_turn".to_string(),
            finished_at_ms: turn.finished_at_ms,
        });
    }
}
