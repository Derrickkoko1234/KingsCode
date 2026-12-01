//! Per-thread and global two-tier broadcast bus + in-flight ephemeral delta buffers.

use std::collections::HashMap;

use kingscode_protocol::{
    DurableEvent, EphemeralDelta, InFlightMessage, InFlightSnapshot, PendingApproval,
    PendingUserInput, ThreadEventRecord,
};
use parking_lot::Mutex;
use tokio::sync::broadcast;

const THREAD_CHANNEL_CAPACITY: usize = 1024;
const GLOBAL_CHANNEL_CAPACITY: usize = 1024;
const MAX_IN_FLIGHT_BYTES: usize = 256 * 1024;

/// Items transmitted over a live thread subscription channel.
#[derive(Debug, Clone)]
pub enum ThreadBroadcastItem {
    /// Boxed because a durable event can carry a whole `Thread`, far larger than a delta.
    Durable(Box<ThreadEventRecord>),
    Delta(EphemeralDelta),
}

/// Items transmitted over the global `threads` sidebar status channel.
#[derive(Debug, Clone)]
pub struct GlobalBroadcastItem {
    pub seq: i64,
    pub event: DurableEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct InFlightKey {
    turn_id: String,
    message_id: String,
    kind: String,
    content_index: u32,
}

struct ThreadChannelState {
    sender: broadcast::Sender<ThreadBroadcastItem>,
    in_flight: HashMap<InFlightKey, InFlightMessage>,
}

impl ThreadChannelState {
    fn new() -> Self {
        let (sender, _rx) = broadcast::channel(THREAD_CHANNEL_CAPACITY);
        Self {
            sender,
            in_flight: HashMap::new(),
        }
    }
}

/// Thread-safe event bus coordinating per-thread and global broadcasts plus
/// in-memory ephemeral streaming buffers.
pub struct EventBus {
    threads: Mutex<HashMap<String, ThreadChannelState>>,
    global_sender: broadcast::Sender<GlobalBroadcastItem>,
    global_seq: Mutex<i64>,
}

impl EventBus {
    pub fn new() -> Self {
        let (global_sender, _rx) = broadcast::channel(GLOBAL_CHANNEL_CAPACITY);
        Self {
            threads: Mutex::new(HashMap::new()),
            global_sender,
            global_seq: Mutex::new(0),
        }
    }

    /// Subscribes to the live broadcast channel for `thread_id` BEFORE reading SQLite,
    /// guaranteeing zero gaps between durable replay and live forwarding.
    pub fn subscribe_thread_channel(
        &self,
        thread_id: &str,
    ) -> broadcast::Receiver<ThreadBroadcastItem> {
        let mut guard = self.threads.lock();
        prune_idle_thread_channels(&mut guard);
        let entry = guard
            .entry(thread_id.to_string())
            .or_insert_with(ThreadChannelState::new);
        entry.sender.subscribe()
    }

    /// Subscribes to the global `threads` status stream.
    pub fn subscribe_global(&self) -> broadcast::Receiver<GlobalBroadcastItem> {
        self.global_sender.subscribe()
    }

    /// Captures currently buffered ephemeral messages alongside pending approvals and user inputs.
    pub fn snapshot_in_flight(
        &self,
        thread_id: &str,
        pending_approvals: Vec<PendingApproval>,
        pending_user_inputs: Vec<PendingUserInput>,
    ) -> InFlightSnapshot {
        let guard = self.threads.lock();
        let messages = match guard.get(thread_id) {
            Some(state) => state.in_flight.values().cloned().collect(),
            None => Vec::new(),
        };
        InFlightSnapshot {
            messages,
            pending_approvals,
            pending_user_inputs: if pending_user_inputs.is_empty() {
                None
            } else {
                Some(pending_user_inputs)
            },
        }
    }

    /// Records an ephemeral delta in memory and broadcasts it without touching SQLite.
    pub fn publish_delta(&self, thread_id: &str, delta: EphemeralDelta) {
        let mut guard = self.threads.lock();
        let entry = guard
            .entry(thread_id.to_string())
            .or_insert_with(ThreadChannelState::new);

        match &delta {
            EphemeralDelta::TextDelta {
                turn_id,
                message_id,
                content_index,
                text,
                ..
            } => {
                append_in_flight(
                    &mut entry.in_flight,
                    InFlightKey {
                        turn_id: turn_id.clone(),
                        message_id: message_id.clone(),
                        kind: "text".to_string(),
                        content_index: *content_index,
                    },
                    text,
                );
            }
            EphemeralDelta::ThinkingDelta {
                turn_id,
                message_id,
                content_index,
                text,
                ..
            } => {
                append_in_flight(
                    &mut entry.in_flight,
                    InFlightKey {
                        turn_id: turn_id.clone(),
                        message_id: message_id.clone(),
                        kind: "thinking".to_string(),
                        content_index: *content_index,
                    },
                    text,
                );
            }
            EphemeralDelta::ToolOutputDelta { .. } => {}
        }

        let _ = entry.sender.send(ThreadBroadcastItem::Delta(delta));
    }

    /// Clears matching in-flight buffers after a committed durable event and
    /// broadcasts the event to live subscribers.
    pub fn publish_committed_thread_event(&self, record: ThreadEventRecord) {
        {
            let mut guard = self.threads.lock();
            let thread_id = record.thread_id.clone();
            let entry = guard
                .entry(thread_id.clone())
                .or_insert_with(ThreadChannelState::new);

            let is_turn_terminal = matches!(
                &record.event,
                DurableEvent::TurnCompleted { .. }
                    | DurableEvent::TurnInterrupted { .. }
                    | DurableEvent::TurnFailed { .. }
            );

            match &record.event {
                DurableEvent::MessageCompleted {
                    turn_id,
                    message_id,
                    content_index,
                    ..
                } => {
                    entry.in_flight.remove(&InFlightKey {
                        turn_id: turn_id.clone(),
                        message_id: message_id.clone(),
                        kind: "text".to_string(),
                        content_index: *content_index,
                    });
                }
                DurableEvent::ThinkingCompleted {
                    turn_id,
                    message_id,
                    content_index,
                    ..
                } => {
                    entry.in_flight.remove(&InFlightKey {
                        turn_id: turn_id.clone(),
                        message_id: message_id.clone(),
                        kind: "thinking".to_string(),
                        content_index: *content_index,
                    });
                }
                DurableEvent::TurnCompleted { turn_id, .. }
                | DurableEvent::TurnInterrupted { turn_id, .. }
                | DurableEvent::TurnFailed { turn_id, .. } => {
                    entry.in_flight.retain(|key, _| key.turn_id != *turn_id);
                }
                _ => {}
            }

            let _ = entry
                .sender
                .send(ThreadBroadcastItem::Durable(Box::new(record)));

            if is_turn_terminal && is_thread_channel_idle(entry) {
                guard.remove(&thread_id);
            }
        }
    }

    /// Broadcasts a project or thread metadata change on the global `threads` stream.
    pub fn publish_global(&self, event: DurableEvent) -> i64 {
        let seq = {
            let mut seq_guard = self.global_seq.lock();
            *seq_guard += 1;
            *seq_guard
        };
        let _ = self.global_sender.send(GlobalBroadcastItem { seq, event });
        seq
    }

    /// Removes in-memory channel state when a thread is deleted.
    pub fn remove_thread(&self, thread_id: &str) {
        let mut guard = self.threads.lock();
        guard.remove(thread_id);
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

fn is_thread_channel_idle(state: &ThreadChannelState) -> bool {
    state.sender.receiver_count() == 0 && state.in_flight.is_empty()
}

fn prune_idle_thread_channels(threads: &mut HashMap<String, ThreadChannelState>) {
    threads.retain(|_, state| !is_thread_channel_idle(state));
}

fn append_in_flight(
    map: &mut HashMap<InFlightKey, InFlightMessage>,
    key: InFlightKey,
    chunk: &str,
) {
    let entry = map.entry(key.clone()).or_insert_with(|| InFlightMessage {
        turn_id: key.turn_id,
        message_id: key.message_id,
        kind: key.kind,
        content_index: key.content_index,
        text: String::new(),
    });
    if entry.text.len() < MAX_IN_FLIGHT_BYTES {
        let remaining = MAX_IN_FLIGHT_BYTES.saturating_sub(entry.text.len());
        if chunk.len() <= remaining {
            entry.text.push_str(chunk);
        } else {
            let mut end = remaining;
            while end > 0 && !chunk.is_char_boundary(end) {
                end -= 1;
            }
            if let Some(prefix) = chunk.get(..end) {
                entry.text.push_str(prefix);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn_completed_record(thread_id: &str, turn_id: &str) -> ThreadEventRecord {
        ThreadEventRecord {
            thread_id: thread_id.to_string(),
            seq: 1,
            turn_id: Some(turn_id.to_string()),
            event: DurableEvent::TurnCompleted {
                thread_id: thread_id.to_string(),
                turn_id: turn_id.to_string(),
                stop_reason: "end_turn".to_string(),
                finished_at_ms: 1_000,
            },
            created_at_ms: 1_000,
        }
    }

    #[test]
    fn prunes_idle_thread_channel_on_turn_completed_and_keeps_live_receivers() {
        let bus = EventBus::new();

        // Thread with receiver dropped before TurnCompleted is pruned after publish.
        let rx_idle = bus.subscribe_thread_channel("thread-idle");
        assert!(bus.threads.lock().contains_key("thread-idle"));
        drop(rx_idle);
        bus.publish_committed_thread_event(turn_completed_record("thread-idle", "turn-1"));
        assert!(!bus.threads.lock().contains_key("thread-idle"));

        // Thread with a live receiver is kept after TurnCompleted and receives the event.
        let mut rx_live = bus.subscribe_thread_channel("thread-live");
        bus.publish_committed_thread_event(turn_completed_record("thread-live", "turn-2"));
        assert!(bus.threads.lock().contains_key("thread-live"));
        assert!(matches!(
            rx_live.try_recv(),
            Ok(ThreadBroadcastItem::Durable(_))
        ));

        // Dropping the live receiver leaves it idle until a subscribe sweep prunes it.
        drop(rx_live);
        let _rx_other = bus.subscribe_thread_channel("thread-other");
        assert!(!bus.threads.lock().contains_key("thread-live"));
        assert!(bus.threads.lock().contains_key("thread-other"));

        // Re-subscribing to the pruned thread recreates its entry cleanly.
        let mut rx_recreated = bus.subscribe_thread_channel("thread-idle");
        assert!(bus.threads.lock().contains_key("thread-idle"));
        bus.publish_committed_thread_event(turn_completed_record("thread-idle", "turn-3"));
        assert!(matches!(
            rx_recreated.try_recv(),
            Ok(ThreadBroadcastItem::Durable(_))
        ));
    }
}
