//! Waits for an agent turn to end, for unattended runs (scheduled tasks, workflow agent steps)
//! whose outcome is the turn's outcome rather than "the turn started".
//!
//! Subscribe with [`subscribe`] *before* starting the turn, so its end cannot be missed. The wait
//! also re-reads the turn from the database every [`POLL_INTERVAL`], which covers a lagged
//! broadcast and a turn that ended before the wait began.

use std::time::Duration;

use kingscode_core::CoreStore;
use kingscode_protocol::{ThreadEventRecord, TurnStatus};
use tokio::sync::broadcast::{self, error::RecvError};

const POLL_INTERVAL: Duration = Duration::from_secs(30);

/// How an awaited turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEnd {
    Completed,
    Failed,
    Interrupted,
    Superseded,
    /// The wait gave up before the turn ended; the turn keeps running.
    TimedOut,
}

impl TurnEnd {
    pub fn succeeded(self) -> bool {
        self == Self::Completed
    }

    pub fn describe(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "the agent's turn failed",
            Self::Interrupted => "the agent's turn was interrupted",
            Self::Superseded => "the agent's turn was superseded",
            Self::TimedOut => "the agent's turn did not finish in time",
        }
    }
}

/// A receiver for turn ends; take it before starting the turn.
pub fn subscribe(store: &CoreStore) -> broadcast::Receiver<ThreadEventRecord> {
    store.bus().subscribe_turn_ends()
}

fn from_status(status: TurnStatus) -> Option<TurnEnd> {
    match status {
        TurnStatus::Running => None,
        TurnStatus::Completed => Some(TurnEnd::Completed),
        TurnStatus::Failed => Some(TurnEnd::Failed),
        TurnStatus::Interrupted => Some(TurnEnd::Interrupted),
        TurnStatus::Superseded => Some(TurnEnd::Superseded),
    }
}

async fn stored_end(store: &CoreStore, turn_id: &str) -> Option<TurnEnd> {
    match store.get_turn(turn_id).await {
        Ok(Some(turn)) => from_status(turn.status),
        // A turn that vanished (its thread was deleted) is not coming back.
        Ok(None) => Some(TurnEnd::Interrupted),
        Err(_) => None,
    }
}

/// Waits until the prompt queued with `message_id` on `thread_id` starts its turn, and returns
/// that turn's id. Take `events` with [`CoreStore::bus`]'s `subscribe_thread_channel` *before*
/// queueing, so the start cannot be missed. Fails when the prompt leaves the queue without
/// starting (a person removed it) or `timeout` passes.
pub async fn wait_for_queued_turn(
    store: &CoreStore,
    mut events: broadcast::Receiver<kingscode_core::ThreadBroadcastItem>,
    thread_id: &str,
    message_id: &str,
    timeout: Duration,
) -> Result<String, String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match queued_turn_state(store, thread_id, message_id).await {
            QueuedState::Started(turn_id) => return Ok(turn_id),
            QueuedState::Queued => {}
            QueuedState::Gone => {
                // Leaving the queue and recording the turn's message are two writes; look once
                // more after a moment before calling the prompt removed.
                tokio::time::sleep(Duration::from_secs(2)).await;
                return match queued_turn_state(store, thread_id, message_id).await {
                    QueuedState::Started(turn_id) => Ok(turn_id),
                    QueuedState::Queued => continue,
                    QueuedState::Gone => {
                        Err("the queued prompt was removed before it ran".to_string())
                    }
                };
            }
        }
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => {
                return Err("the queued prompt did not start in time".to_string());
            }
            () = tokio::time::sleep(POLL_INTERVAL) => {}
            received = events.recv() => match received {
                Ok(kingscode_core::ThreadBroadcastItem::Durable(record)) => {
                    if let kingscode_protocol::DurableEvent::UserMessage {
                        message_id: started, turn_id, ..
                    } = &record.event
                        && started == message_id
                    {
                        return Ok(turn_id.clone());
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                // No more live events: the poll above still notices the start.
                Err(RecvError::Closed) => {
                    events = store.bus().subscribe_thread_channel(thread_id);
                }
            },
        }
    }
}

enum QueuedState {
    Started(String),
    Queued,
    Gone,
}

async fn queued_turn_state(store: &CoreStore, thread_id: &str, message_id: &str) -> QueuedState {
    if let Ok(Some(turn_id)) = store.turn_for_user_message(thread_id, message_id).await {
        return QueuedState::Started(turn_id);
    }
    match store.list_queued_messages(thread_id).await {
        Ok(queue)
            if queue
                .iter()
                .any(|m| m.message_id.as_deref() == Some(message_id)) =>
        {
            QueuedState::Queued
        }
        Ok(_) => QueuedState::Gone,
        // A read error is not evidence the prompt is gone; keep waiting.
        Err(_) => QueuedState::Queued,
    }
}

/// Waits until `turn_id` ends or `timeout` passes.
pub async fn wait_for_turn_end(
    store: &CoreStore,
    mut ends: broadcast::Receiver<ThreadEventRecord>,
    turn_id: &str,
    timeout: Duration,
) -> TurnEnd {
    if let Some(end) = stored_end(store, turn_id).await {
        return end;
    }
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => return TurnEnd::TimedOut,
            () = tokio::time::sleep(POLL_INTERVAL) => {
                if let Some(end) = stored_end(store, turn_id).await {
                    return end;
                }
            }
            received = ends.recv() => match received {
                Ok(record) if record.turn_id.as_deref() == Some(turn_id) => {
                    if let Some(end) = stored_end(store, turn_id).await {
                        return end;
                    }
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => {
                    if let Some(end) = stored_end(store, turn_id).await {
                        return end;
                    }
                }
                // No more events: fall back to polling until the deadline.
                Err(RecvError::Closed) => loop {
                    tokio::select! {
                        () = tokio::time::sleep_until(deadline) => return TurnEnd::TimedOut,
                        () = tokio::time::sleep(POLL_INTERVAL) => {
                            if let Some(end) = stored_end(store, turn_id).await {
                                return end;
                            }
                        }
                    }
                },
            },
        }
    }
}
