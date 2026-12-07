//! Forking a thread: a new thread in the same project and workspace that starts with a copy of
//! the source thread's conversation up to a chosen turn. The copy is independent of the source:
//! spilled tool outputs and attachments are copied into the new thread's own blobs, so deleting
//! the source later leaves the fork intact.

use std::collections::HashMap;

use kingscode_protocol::{
    DurableEvent, Thread, ThreadCreateParams, ToolOutputImageRef, Turn, TurnStatus,
};
use uuid::Uuid;

use crate::CoreError;
use crate::store::{
    CoreStore, db_err, extract_spilled_json_blob_id, extract_spilled_text_blob_id,
    row_to_event_record, turn_status_str,
};

/// Longest conversation transcript handed to a forked thread's agent; older text is cut.
const MAX_FORK_TRANSCRIPT_CHARS: usize = 60_000;

/// Where to fork a thread and what to call the new one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForkThreadRequest {
    pub source_thread_id: String,
    /// The new thread's id; generated when `None`.
    pub target_thread_id: Option<String>,
    /// Copy through this turn. Takes precedence over `up_to_turn_index`.
    pub up_to_turn_id: Option<String>,
    /// Copy every turn at or before this index (a checkpoint position).
    pub up_to_turn_index: Option<i64>,
    pub title: Option<String>,
    /// Marks the fork as a side chat of the source.
    pub side_chat: bool,
}

/// A thread `fork_thread` created, with what its agent needs to continue the conversation.
#[derive(Debug, Clone, PartialEq)]
pub struct ForkedThread {
    pub thread: Thread,
    /// The user and assistant messages copied, oldest first, as plain text (cut from the
    /// front when long). Empty when nothing was copied.
    pub transcript: String,
    /// True when the fork copied the source's newest turn, so a provider session fork of the
    /// source session holds exactly the copied conversation.
    pub is_at_latest_turn: bool,
}

impl CoreStore {
    /// Creates a fork of `request.source_thread_id`: a new idle thread in the same project and
    /// workspace (same branch and worktree), with the same agent, model and modes, whose
    /// history is a copy of the source's turns up to the chosen point. Running and superseded
    /// turns are never copied. Approvals, questions and queued messages stay with the source.
    ///
    /// # Errors
    /// `NotFound` for an unknown source thread or `up_to_turn_id`; `InvalidInput` when
    /// `up_to_turn_id` names a running or superseded turn; database and blob errors otherwise.
    pub async fn fork_thread(&self, request: ForkThreadRequest) -> Result<ForkedThread, CoreError> {
        let source = match self.get_thread(&request.source_thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        let turns = match self.list_turns(&source.id).await {
            Ok(turns) => turns,
            Err(err) => return Err(err),
        };
        let copyable: Vec<&Turn> = turns
            .iter()
            .filter(|turn| !matches!(turn.status, TurnStatus::Running | TurnStatus::Superseded))
            .collect();
        let cutoff_index = match resolve_cutoff_index(&turns, &copyable, &request) {
            Ok(index) => index,
            Err(err) => return Err(err),
        };
        let copied: Vec<&Turn> = copyable
            .iter()
            .copied()
            .filter(|turn| cutoff_index.is_some_and(|cutoff| turn.turn_index <= cutoff))
            .collect();
        let last_copied_turn_id = copied.last().map(|turn| turn.id.clone());
        let is_at_latest_turn = copyable.last().map(|turn| turn.id.clone()) == last_copied_turn_id;

        let title = match request
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            Some(title) => title.to_string(),
            None => format!("{} (fork)", source.title.trim()),
        };
        let created = match self
            .create_thread(
                ThreadCreateParams {
                    id: request.target_thread_id.clone(),
                    project_id: source.project_id.clone(),
                    title: Some(title),
                    provider: Some(source.provider),
                    provider_agent_id: Some(source.provider_agent_id.clone()),
                    model: source.model.clone(),
                    workspace_mode: Some(source.workspace_mode),
                    runtime_mode: Some(source.runtime_mode),
                    interaction_mode: Some(source.interaction_mode),
                    branch: source.branch.clone(),
                    base_ref: source.base_ref.clone(),
                    worktree_path: source.worktree_path.clone(),
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                },
                &source.provider_agent_id,
            )
            .await
        {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };

        let mut turn_ids: HashMap<String, String> = HashMap::new();
        for turn in &copied {
            let new_turn_id = Uuid::new_v4().to_string();
            if let Err(err) = self
                .insert_copied_turn(&created.id, &new_turn_id, turn)
                .await
            {
                return Err(err);
            }
            turn_ids.insert(turn.id.clone(), new_turn_id);
        }

        let transcript = match self
            .copy_turn_events(&source.id, &created.id, &turn_ids)
            .await
        {
            Ok(transcript) => transcript,
            Err(err) => return Err(err),
        };

        if let Err(err) = sqlx::query(
            "UPDATE threads SET forked_from_thread_id = ?, forked_from_turn_id = ?, side_chat = ? \
             WHERE id = ?",
        )
        .bind(&source.id)
        .bind(&last_copied_turn_id)
        .bind(i64::from(request.side_chat))
        .bind(&created.id)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("record fork lineage", err));
        }
        let thread = match self.get_thread(&created.id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        self.bus().publish_global(DurableEvent::ThreadUpdated {
            thread: thread.clone(),
        });
        Ok(ForkedThread {
            thread,
            transcript: cut_transcript_front(transcript),
            is_at_latest_turn,
        })
    }

    /// The thread's conversation as plain text (user and assistant messages of every turn that
    /// was not rolled back), oldest first and cut from the front when long. Handed to a new
    /// agent when the thread switches provider, so it can pick the conversation up.
    ///
    /// # Errors
    /// Database errors.
    pub async fn conversation_transcript(&self, thread_id: &str) -> Result<String, CoreError> {
        self.conversation_transcript_since(thread_id, None).await
    }

    /// [`Self::conversation_transcript`] limited to turns that started at or after `since_ms`,
    /// such as a side chat's own turns (its copied turns keep their original start times).
    ///
    /// # Errors
    /// Database errors.
    pub async fn conversation_transcript_since(
        &self,
        thread_id: &str,
        since_ms: Option<i64>,
    ) -> Result<String, CoreError> {
        let turns = match self.list_turns(thread_id).await {
            Ok(turns) => turns,
            Err(err) => return Err(err),
        };
        let kept: std::collections::HashSet<String> = turns
            .into_iter()
            .filter(|turn| turn.status != TurnStatus::Superseded)
            .filter(|turn| since_ms.is_none_or(|since| turn.started_at_ms >= since))
            .map(|turn| turn.id)
            .collect();
        let rows = match sqlx::query(
            "SELECT thread_id, seq, turn_id, payload_json, created_at_ms FROM thread_events \
             WHERE thread_id = ? AND kind IN ('user_message', 'message_completed') ORDER BY seq ASC",
        )
        .bind(thread_id)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("read conversation transcript", err)),
        };
        let mut transcript = String::new();
        for row in &rows {
            let record = match row_to_event_record(row) {
                Ok(record) => record,
                Err(err) => return Err(err),
            };
            if !record.turn_id.as_ref().is_some_and(|id| kept.contains(id)) {
                continue;
            }
            match &record.event {
                DurableEvent::UserMessage { text, .. } => {
                    push_transcript_entry(&mut transcript, "User", text);
                }
                DurableEvent::MessageCompleted { text, .. } => {
                    push_transcript_entry(&mut transcript, "Assistant", text);
                }
                _ => {}
            }
        }
        Ok(cut_transcript_front(transcript))
    }

    async fn insert_copied_turn(
        &self,
        thread_id: &str,
        new_turn_id: &str,
        turn: &Turn,
    ) -> Result<(), CoreError> {
        match sqlx::query(
            "INSERT INTO turns (id, thread_id, turn_index, status, input_tokens, output_tokens, \
             context_used_tokens, context_window_tokens, cost_usd, started_at_ms, finished_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(new_turn_id)
        .bind(thread_id)
        .bind(turn.turn_index)
        .bind(turn_status_str(turn.status))
        .bind(turn.input_tokens)
        .bind(turn.output_tokens)
        .bind(turn.context_used_tokens)
        .bind(turn.context_window_tokens)
        .bind(turn.cost_usd)
        .bind(turn.started_at_ms)
        .bind(turn.finished_at_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(db_err("insert forked turn", err)),
        }
    }

    /// Appends the conversation events of the copied turns to the target thread, in order, and
    /// returns their plain-text transcript.
    async fn copy_turn_events(
        &self,
        source_thread_id: &str,
        target_thread_id: &str,
        turn_ids: &HashMap<String, String>,
    ) -> Result<String, CoreError> {
        if turn_ids.is_empty() {
            return Ok(String::new());
        }
        let rows = match sqlx::query(
            "SELECT thread_id, seq, turn_id, payload_json, created_at_ms FROM thread_events \
             WHERE thread_id = ? AND turn_id IS NOT NULL ORDER BY seq ASC",
        )
        .bind(source_thread_id)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("read events to fork", err)),
        };
        let mut transcript = String::new();
        let mut batch: Vec<(Option<String>, DurableEvent)> = Vec::new();
        for row in &rows {
            let record = match row_to_event_record(row) {
                Ok(record) => record,
                Err(err) => return Err(err),
            };
            let Some(new_turn_id) = record.turn_id.as_ref().and_then(|id| turn_ids.get(id)) else {
                continue;
            };
            let Some(event) = retarget_event(record.event, target_thread_id, new_turn_id) else {
                continue;
            };
            let event = self.copy_event_blobs(event, target_thread_id).await;
            match &event {
                DurableEvent::UserMessage { text, .. } => {
                    push_transcript_entry(&mut transcript, "User", text);
                }
                DurableEvent::MessageCompleted { text, .. } => {
                    push_transcript_entry(&mut transcript, "Assistant", text);
                }
                _ => {}
            }
            batch.push((Some(new_turn_id.clone()), event));
        }
        if let Err(err) = self.append_durable_events(target_thread_id, batch).await {
            return Err(err);
        }
        Ok(transcript)
    }

    /// Points spilled tool payloads and attachments at copies in the target thread's blobs. A
    /// blob that cannot be copied keeps its old reference (it then reads as missing once the
    /// source is deleted) rather than failing the fork.
    async fn copy_event_blobs(&self, event: DurableEvent, target_thread_id: &str) -> DurableEvent {
        match event {
            DurableEvent::UserMessage {
                thread_id,
                turn_id,
                message_id,
                text,
                mut attachments,
                context_json,
            } => {
                for attachment in &mut attachments {
                    if let Some(new_id) = self.copy_blob(&attachment.id, target_thread_id).await {
                        attachment.id = new_id;
                    }
                }
                DurableEvent::UserMessage {
                    thread_id,
                    turn_id,
                    message_id,
                    text,
                    attachments,
                    context_json,
                }
            }
            DurableEvent::ToolCallStarted {
                thread_id,
                turn_id,
                call_id,
                title,
                tool_kind,
                raw_input,
                parent_call_id,
            } => DurableEvent::ToolCallStarted {
                thread_id,
                turn_id,
                call_id,
                title,
                tool_kind,
                raw_input: self.copy_json_blob(raw_input, target_thread_id).await,
                parent_call_id,
            },
            DurableEvent::ToolCallUpdated {
                thread_id,
                turn_id,
                call_id,
                status,
                title,
                output,
                raw_output,
                images,
            } => DurableEvent::ToolCallUpdated {
                thread_id,
                turn_id,
                call_id,
                status,
                title,
                output: self.copy_text_blob(output, target_thread_id).await,
                raw_output: self
                    .copy_optional_json_blob(raw_output, target_thread_id)
                    .await,
                images: self.copy_image_blobs(images, target_thread_id).await,
            },
            DurableEvent::ToolCallFinished {
                thread_id,
                turn_id,
                call_id,
                status,
                output,
                raw_output,
                images,
            } => DurableEvent::ToolCallFinished {
                thread_id,
                turn_id,
                call_id,
                status,
                output: self.copy_text_blob(output, target_thread_id).await,
                raw_output: self
                    .copy_optional_json_blob(raw_output, target_thread_id)
                    .await,
                images: self.copy_image_blobs(images, target_thread_id).await,
            },
            other => other,
        }
    }

    async fn copy_blob(&self, blob_id: &str, target_thread_id: &str) -> Option<String> {
        let (record, bytes) = match self.read_blob_bytes(blob_id).await {
            Ok(found) => found,
            Err(_) => return None,
        };
        match self
            .store_blob(
                Some(target_thread_id),
                &record.kind,
                &record.mime_type,
                &bytes,
            )
            .await
        {
            Ok(copy) => Some(copy.id),
            Err(_) => None,
        }
    }

    /// Copies a tool call's image blobs; an image that cannot be copied keeps its old reference.
    async fn copy_image_blobs(
        &self,
        mut images: Vec<ToolOutputImageRef>,
        target_thread_id: &str,
    ) -> Vec<ToolOutputImageRef> {
        for image in &mut images {
            if let Some(new_id) = self.copy_blob(&image.blob_id, target_thread_id).await {
                image.blob_id = new_id;
            }
        }
        images
    }

    async fn copy_text_blob(&self, text: Option<String>, target_thread_id: &str) -> Option<String> {
        let text = match text {
            Some(text) => text,
            None => return None,
        };
        let Some(old_id) = extract_spilled_text_blob_id(&text).map(str::to_string) else {
            return Some(text);
        };
        match self.copy_blob(&old_id, target_thread_id).await {
            Some(new_id) => Some(text.replace(&old_id, &new_id)),
            None => Some(text),
        }
    }

    async fn copy_json_blob(
        &self,
        value: serde_json::Value,
        target_thread_id: &str,
    ) -> serde_json::Value {
        let Some(old_id) = extract_spilled_json_blob_id(&value).map(str::to_string) else {
            return value;
        };
        let Some(new_id) = self.copy_blob(&old_id, target_thread_id).await else {
            return value;
        };
        let mut value = value;
        if let Some(object) = value.as_object_mut() {
            object.insert("blobId".to_string(), serde_json::Value::String(new_id));
        }
        value
    }

    async fn copy_optional_json_blob(
        &self,
        value: Option<serde_json::Value>,
        target_thread_id: &str,
    ) -> Option<serde_json::Value> {
        match value {
            Some(value) => Some(self.copy_json_blob(value, target_thread_id).await),
            None => None,
        }
    }
}

/// The highest turn index to copy, or `None` to copy nothing.
fn resolve_cutoff_index(
    turns: &[Turn],
    copyable: &[&Turn],
    request: &ForkThreadRequest,
) -> Result<Option<i64>, CoreError> {
    if let Some(turn_id) = request.up_to_turn_id.as_deref() {
        let Some(turn) = turns.iter().find(|turn| turn.id == turn_id) else {
            return Err(CoreError::NotFound(format!("turn '{turn_id}'")));
        };
        if matches!(turn.status, TurnStatus::Running | TurnStatus::Superseded) {
            return Err(CoreError::InvalidInput(
                "A thread can only be forked at a finished turn.".to_string(),
            ));
        }
        return Ok(Some(turn.turn_index));
    }
    Ok(match request.up_to_turn_index {
        Some(index) => copyable
            .iter()
            .map(|turn| turn.turn_index)
            .filter(|turn_index| *turn_index <= index)
            .max(),
        None => copyable.last().map(|turn| turn.turn_index),
    })
}

/// The event re-addressed to the fork's thread and turn, or `None` for events that belong to
/// the source's live state (approvals, questions, queue, session and checkpoint records).
fn retarget_event(event: DurableEvent, thread_id: &str, turn_id: &str) -> Option<DurableEvent> {
    let thread_id = thread_id.to_string();
    let turn_id = turn_id.to_string();
    match event {
        DurableEvent::TurnStarted {
            turn_index,
            started_at_ms,
            ..
        } => Some(DurableEvent::TurnStarted {
            thread_id,
            turn_id,
            turn_index,
            started_at_ms,
        }),
        // A fresh message id: the UI keys optimistic messages by id across threads.
        DurableEvent::UserMessage {
            text,
            attachments,
            context_json,
            ..
        } => Some(DurableEvent::UserMessage {
            thread_id,
            turn_id,
            message_id: Uuid::new_v4().to_string(),
            text,
            attachments,
            context_json,
        }),
        DurableEvent::MessageCompleted {
            message_id,
            content_index,
            text,
            ..
        } => Some(DurableEvent::MessageCompleted {
            thread_id,
            turn_id,
            message_id,
            content_index,
            text,
        }),
        DurableEvent::ThinkingCompleted {
            message_id,
            content_index,
            text,
            ..
        } => Some(DurableEvent::ThinkingCompleted {
            thread_id,
            turn_id,
            message_id,
            content_index,
            text,
        }),
        DurableEvent::ToolCallStarted {
            call_id,
            title,
            tool_kind,
            raw_input,
            parent_call_id,
            ..
        } => Some(DurableEvent::ToolCallStarted {
            thread_id,
            turn_id,
            call_id,
            title,
            tool_kind,
            raw_input,
            parent_call_id,
        }),
        DurableEvent::ToolCallUpdated {
            call_id,
            status,
            title,
            output,
            raw_output,
            images,
            ..
        } => Some(DurableEvent::ToolCallUpdated {
            thread_id,
            turn_id,
            call_id,
            status,
            title,
            output,
            raw_output,
            images,
        }),
        DurableEvent::ToolCallFinished {
            call_id,
            status,
            output,
            raw_output,
            images,
            ..
        } => Some(DurableEvent::ToolCallFinished {
            thread_id,
            turn_id,
            call_id,
            status,
            output,
            raw_output,
            images,
        }),
        DurableEvent::PlanUpdated { entries, .. } => Some(DurableEvent::PlanUpdated {
            thread_id,
            turn_id,
            entries,
        }),
        DurableEvent::ProposedPlan { markdown, .. } => Some(DurableEvent::ProposedPlan {
            thread_id,
            turn_id,
            plan_id: Uuid::new_v4().to_string(),
            markdown,
        }),
        DurableEvent::ContextUsage {
            used,
            size,
            cost_usd,
            auto_compact_threshold,
            breakdown,
            ..
        } => Some(DurableEvent::ContextUsage {
            thread_id,
            turn_id,
            used,
            size,
            cost_usd,
            auto_compact_threshold,
            breakdown,
        }),
        DurableEvent::TurnCompleted {
            stop_reason,
            finished_at_ms,
            ..
        } => Some(DurableEvent::TurnCompleted {
            thread_id,
            turn_id,
            stop_reason,
            finished_at_ms,
        }),
        DurableEvent::TurnInterrupted {
            reason,
            finished_at_ms,
            ..
        } => Some(DurableEvent::TurnInterrupted {
            thread_id,
            turn_id,
            reason,
            finished_at_ms,
        }),
        DurableEvent::TurnFailed {
            message,
            auth_required,
            finished_at_ms,
            ..
        } => Some(DurableEvent::TurnFailed {
            thread_id,
            turn_id,
            message,
            auth_required,
            // A fork is not limited itself, so its copy of the failure is an ordinary error.
            failure_class: None,
            usage_limit_reset_at_ms: None,
            finished_at_ms,
        }),
        _ => None,
    }
}

fn push_transcript_entry(transcript: &mut String, speaker: &str, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if !transcript.is_empty() {
        transcript.push_str("\n\n");
    }
    transcript.push_str(speaker);
    transcript.push_str(": ");
    transcript.push_str(text);
}

/// Keeps the newest `MAX_FORK_TRANSCRIPT_CHARS` characters, since the latest exchanges matter
/// most to an agent picking the conversation up.
fn cut_transcript_front(transcript: String) -> String {
    let total = transcript.chars().count();
    if total <= MAX_FORK_TRANSCRIPT_CHARS {
        return transcript;
    }
    let kept: String = transcript
        .chars()
        .skip(total - MAX_FORK_TRANSCRIPT_CHARS)
        .collect();
    format!("[earlier messages omitted]\n\n{kept}")
}
