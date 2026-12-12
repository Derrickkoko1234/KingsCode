//! Delivers delegated subagent completion results back to their parent thread.
//!
//! Watches global thread status updates on the event bus. When an app-owned subagent child thread
//! settles into a terminal turn status (`completed`, `failed`, or `interrupted`), this watcher
//! atomically claims one-time completion delivery in SQLite and queues (or starts) a concise
//! completion wake message on the parent thread.

use std::sync::Arc;

use kingscode_core::queue::NewQueuedMessage;
use kingscode_protocol::{DurableEvent, ProviderKind, Thread, ThreadStatus, TurnStatus};
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, warn};

use crate::DaemonState;

/// Maximum characters of a child subagent's final reply included in its completion summary.
const MAX_SUMMARY_CHARS: usize = 6_000;

/// Spawns the background loop that wakes parent threads when delegated subagents finish.
pub fn spawn_subagent_completion_watcher(state: Arc<DaemonState>) {
    let mut receiver = state.store.subscribe_global_threads();
    tokio::spawn(async move {
        loop {
            match receiver.recv().await {
                Ok(item) => {
                    // A delegate can run again after its first result (a steer, a follow-up from
                    // the parent, or a restart after an interruption). Re-arm delivery so the
                    // parent hears when that run settles too.
                    if let DurableEvent::ThreadStatusChanged {
                        thread_id,
                        status: ThreadStatus::Running,
                        ..
                    } = &item.event
                        && let Err(err) = state.store.rearm_delegated_completion(thread_id).await
                    {
                        warn!(thread_id = %thread_id, error = %err, "failed to re-arm delegated subagent completion");
                    }
                    let candidate_thread_id = match &item.event {
                        DurableEvent::ThreadStatusChanged {
                            thread_id,
                            status: ThreadStatus::Idle | ThreadStatus::Error,
                            ..
                        } => Some(thread_id.clone()),
                        DurableEvent::ThreadUpdated { thread }
                            if thread.subagent.is_some()
                                && matches!(
                                    thread.status,
                                    ThreadStatus::Idle | ThreadStatus::Error
                                ) =>
                        {
                            Some(thread.id.clone())
                        }
                        _ => None,
                    };
                    if let Some(thread_id) = candidate_thread_id {
                        maybe_deliver_subagent_completion(&state, &thread_id).await;
                    }
                }
                Err(RecvError::Lagged(skipped)) => {
                    debug!(skipped, "subagent completion watcher lagged");
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
}

/// Checks whether `child_thread_id` is a settled delegated subagent whose result has not yet been
/// delivered to its parent, and if so delivers it once.
pub(crate) async fn maybe_deliver_subagent_completion(
    state: &Arc<DaemonState>,
    child_thread_id: &str,
) {
    if state.waited_subagents.lock().contains(child_thread_id) {
        return;
    }
    let child = match state.store.get_thread(child_thread_id).await {
        Ok(thread) => thread,
        Err(_) => return,
    };
    let Some(meta) = child.subagent.as_deref() else {
        return;
    };
    if !matches!(child.status, ThreadStatus::Idle | ThreadStatus::Error) {
        return;
    }
    let terminal_status = match child.latest_turn_status {
        Some(TurnStatus::Completed) => "completed",
        Some(TurnStatus::Failed) => "failed",
        Some(TurnStatus::Interrupted) => "interrupted",
        _ => return,
    };

    let summary = child_summary(state, &child).await;

    let claimed = match state
        .store
        .claim_delegated_completion(&child.id, summary.as_deref())
        .await
    {
        Ok(Some(thread)) => thread,
        Ok(None) => return,
        Err(err) => {
            warn!(thread_id = %child.id, error = %err, "failed to claim delegated subagent completion");
            return;
        }
    };

    // Only wake the parent if the parent thread still exists.
    if state
        .store
        .get_thread(&meta.parent_thread_id)
        .await
        .is_err()
    {
        return;
    }

    let message = build_completion_message(&claimed, terminal_status, summary.as_deref());
    if let Err(err) = state
        .agent_manager
        .queue_message(&meta.parent_thread_id, message)
        .await
    {
        warn!(
            parent_thread_id = %meta.parent_thread_id,
            child_thread_id = %claimed.id,
            error = %err,
            "failed to deliver delegated subagent completion to parent thread"
        );
    }
}

pub(crate) const CLAUDE_DIRECTORY_RECOVERY: &str = "Restore folder access (on macOS, check Privacy & Security → Files and Folders for KingsCode). For work that does not require the checkout, retry delegate_task with isolation set to 'scratch'.";

/// Claude may have different access from the daemon, or lose access after preflight.
/// Give both the parent wake and task_status the same recovery advice. Never inject
/// arbitrary CLI stderr into the parent prompt.
pub(crate) async fn child_summary(state: &DaemonState, child: &Thread) -> Option<String> {
    if child.provider == ProviderKind::ClaudeCode
        && child.latest_turn_status == Some(TurnStatus::Failed)
        && let Ok(Some(error)) = state.store.latest_thread_error(&child.id).await
        && error.contains("Can't read the current directory")
    {
        return Some(format!(
            "Claude Code cannot read the working directory. {CLAUDE_DIRECTORY_RECOVERY}"
        ));
    }
    match state.store.latest_assistant_message_text(&child.id).await {
        Ok(Some(text)) => Some(truncate_chars(&text, MAX_SUMMARY_CHARS)),
        _ => None,
    }
}

pub(crate) fn build_completion_message(
    child: &Thread,
    terminal_status: &str,
    summary: Option<&str>,
) -> NewQueuedMessage {
    let task_id = match child.subagent.as_deref() {
        Some(meta) => meta.task_id.as_str(),
        None => child.id.as_str(),
    };
    let title = child.title.trim();
    let label = if title.is_empty() {
        format!("Subagent ({task_id})")
    } else {
        format!("Subagent \u{201c}{title}\u{201d} ({task_id})")
    };
    let body = match summary.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => format!("{label} {terminal_status}.\n\n{text}"),
        None => format!("{label} {terminal_status} without a final message."),
    };
    let provider_text = format!(
        "[Subagent completion] taskId={task_id} childThreadId={} status={terminal_status}\n\n{body}",
        child.id
    );
    NewQueuedMessage {
        text: body,
        attachments: Vec::new(),
        message_id: None,
        model: None,
        config_values: Vec::new(),
        provider_text: Some(provider_text),
        context_json: None,
        provider_agent_id: None,
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("… [truncated]");
    out
}
