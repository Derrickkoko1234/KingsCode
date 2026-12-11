//! The shared hub between the scheduler, the automation engine, and the WebSocket layer:
//! publishes task/automation changes for live subscriptions and carries the event stream the
//! automation engine reacts to.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use kingscode_protocol::{
    Automation, AutomationRun, ScheduledTask, WorkflowCounts, WorkflowQuestion, WorkflowRun,
};
use parking_lot::Mutex;
use tokio::sync::broadcast;

const HUB_CHANNEL_CAPACITY: usize = 512;

/// How many automation-started turns are remembered for loop protection.
const CAUSED_TURNS_CAPACITY: usize = 4_096;

/// How many times one automation may run in [`RATE_WINDOW_MS`] before it is switched off as a
/// probable loop.
pub const MAX_RUNS_PER_WINDOW: usize = 30;
pub const RATE_WINDOW_MS: i64 = 60 * 60_000;

/// One change clients subscribe to. Snapshots are re-read on any change, so an event only says
/// what moved.
#[derive(Debug, Clone)]
pub enum HubEvent {
    ScheduledTaskChanged(Box<ScheduledTask>),
    ScheduledTaskRemoved(String),
    AutomationChanged(Box<Automation>),
    AutomationRemoved(String),
    AutomationRunChanged(Box<AutomationRun>),
    WorkflowRunsChanged,
    WorkflowQuestionsChanged,
    /// A notification was marked read or a non-bot notification was created.
    NotificationsChanged,
    /// A new bot inbox entry, with only the identifiers needed for outbound delivery.
    BotNotificationCreated {
        notification_id: String,
        thread_id: Option<String>,
    },
    /// A bot was created, changed or deleted.
    BotsChanged,
}

/// What the automation engine reacts to, with the identity that makes a run idempotent.
#[derive(Debug, Clone)]
pub struct TriggerEvent {
    /// Stable per event (`turn_ended:<thread>:<turn>`, `thread_settled:<thread>:<at>`), so one
    /// event never starts an automation twice.
    pub key: String,
    pub kind: TriggerKind,
    pub thread_id: Option<String>,
    pub project_id: Option<String>,
    pub thread_title: Option<String>,
    pub agent_id: Option<String>,
    /// A state or error word the event carries, matched by `DetailContains`.
    pub detail: Option<String>,
}

/// The trigger kinds the engine reacts to, as `AutomationTrigger` names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    ThreadStatus,
    TurnEnded,
    ScheduledTaskRan,
    PullRequestState,
    /// A user's "run now"; never matched against other automations.
    Manual,
}

/// Loop protection shared by every engine instance: the turns automations started (an event
/// about one of those never triggers another automation) and each automation's recent run
/// times (for the rate limit).
#[derive(Default)]
struct LoopGuard {
    caused_turns: HashSet<String>,
    caused_order: VecDeque<String>,
    /// Threads an automation is starting a turn on right now (count per thread). The turn's id
    /// is only known once `send_turn` returns, and a turn can end before that; while a thread is
    /// here, a turn ending on it is treated as automation-started.
    starting: HashMap<String, usize>,
    run_times: HashMap<String, VecDeque<i64>>,
}

/// A fan-out hub with the latest counts cached for new subscribers.
pub struct AutomationHub {
    sender: broadcast::Sender<HubEvent>,
    counts: Mutex<WorkflowCounts>,
    guard: Mutex<LoopGuard>,
}

impl AutomationHub {
    pub fn new() -> Self {
        let (sender, _rx) = broadcast::channel(HUB_CHANNEL_CAPACITY);
        Self {
            sender,
            counts: Mutex::new(WorkflowCounts {
                needs_you: 0,
                active: 0,
                total: 0,
            }),
            guard: Mutex::new(LoopGuard::default()),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HubEvent> {
        self.sender.subscribe()
    }

    /// Sends one event; a hub with no subscribers drops it, which is fine: they re-read.
    pub fn publish(&self, event: HubEvent) {
        let _ = self.sender.send(event);
    }

    pub fn set_counts(&self, counts: WorkflowCounts) {
        *self.counts.lock() = counts;
    }

    /// Remembers that an automation started `turn_id`.
    pub fn note_caused_turn(&self, turn_id: &str) {
        let mut guard = self.guard.lock();
        if guard.caused_turns.insert(turn_id.to_string()) {
            guard.caused_order.push_back(turn_id.to_string());
        }
        while guard.caused_order.len() > CAUSED_TURNS_CAPACITY {
            if let Some(oldest) = guard.caused_order.pop_front() {
                guard.caused_turns.remove(&oldest);
            }
        }
    }

    /// Whether an automation started `turn_id`.
    pub fn is_caused_turn(&self, turn_id: &str) -> bool {
        self.guard.lock().caused_turns.contains(turn_id)
    }

    /// Marks that an automation is about to start a turn on `thread_id`. Pair with
    /// [`Self::finish_starting`] after the turn is noted (or failed to start).
    pub fn begin_starting(&self, thread_id: &str) {
        *self
            .guard
            .lock()
            .starting
            .entry(thread_id.to_string())
            .or_insert(0) += 1;
    }

    pub fn finish_starting(&self, thread_id: &str) {
        let mut guard = self.guard.lock();
        if let Some(count) = guard.starting.get_mut(thread_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                guard.starting.remove(thread_id);
            }
        }
    }

    /// Whether an automation is starting a turn on `thread_id` right now.
    pub fn is_starting_on(&self, thread_id: &str) -> bool {
        self.guard.lock().starting.contains_key(thread_id)
    }

    /// Records a run of `automation_id` at `now_ms`; `false` when it has already run
    /// [`MAX_RUNS_PER_WINDOW`] times in the window, in which case nothing is recorded.
    pub fn admit_run(&self, automation_id: &str, now_ms: i64) -> bool {
        let mut guard = self.guard.lock();
        let times = guard
            .run_times
            .entry(automation_id.to_string())
            .or_default();
        while times
            .front()
            .is_some_and(|at| now_ms.saturating_sub(*at) > RATE_WINDOW_MS)
        {
            times.pop_front();
        }
        if times.len() >= MAX_RUNS_PER_WINDOW {
            return false;
        }
        times.push_back(now_ms);
        true
    }

    /// Forgets an automation's run times (after it is switched back on or deleted).
    pub fn reset_runs(&self, automation_id: &str) {
        self.guard.lock().run_times.remove(automation_id);
    }

    pub fn counts(&self) -> WorkflowCounts {
        self.counts.lock().clone()
    }
}

impl Default for AutomationHub {
    fn default() -> Self {
        Self::new()
    }
}

/// Publishes one scheduled task change.
pub fn publish_task(hub: &AutomationHub, task: &ScheduledTask) {
    hub.publish(HubEvent::ScheduledTaskChanged(Box::new(task.clone())));
}

/// Publishes one automation change and its run.
pub fn publish_automation(
    hub: &AutomationHub,
    automation: &Automation,
    run: Option<&AutomationRun>,
) {
    hub.publish(HubEvent::AutomationChanged(Box::new(automation.clone())));
    if let Some(run) = run {
        hub.publish(HubEvent::AutomationRunChanged(Box::new(run.clone())));
    }
}

/// Publishes a workflow question change.
pub fn publish_question(hub: &AutomationHub, _question: &WorkflowQuestion) {
    hub.publish(HubEvent::WorkflowQuestionsChanged);
}

/// Publishes a workflow run change.
pub fn publish_run(hub: &AutomationHub, _run: &WorkflowRun) {
    hub.publish(HubEvent::WorkflowRunsChanged);
}

/// Keeps one strong reference so the hub is not dropped with its last publisher.
pub type SharedHub = Arc<AutomationHub>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_limit_admits_a_window_of_runs_then_refuses() {
        let hub = AutomationHub::new();
        for n in 0..MAX_RUNS_PER_WINDOW {
            let Ok(at) = i64::try_from(n) else {
                panic!("small index");
            };
            assert!(hub.admit_run("a", at));
        }
        assert!(!hub.admit_run("a", 100));
        assert!(hub.admit_run("b", 100));
        // Once the window passes, runs are admitted again.
        assert!(hub.admit_run("a", RATE_WINDOW_MS + 1_000));
        hub.reset_runs("a");
        assert!(hub.admit_run("a", 101));
    }

    #[test]
    fn caused_turns_are_remembered() {
        let hub = AutomationHub::new();
        assert!(!hub.is_caused_turn("t1"));
        hub.note_caused_turn("t1");
        assert!(hub.is_caused_turn("t1"));
    }

    #[test]
    fn a_thread_is_starting_until_every_start_finishes() {
        let hub = AutomationHub::new();
        assert!(!hub.is_starting_on("th"));
        hub.begin_starting("th");
        hub.begin_starting("th");
        hub.finish_starting("th");
        assert!(hub.is_starting_on("th"));
        hub.finish_starting("th");
        assert!(!hub.is_starting_on("th"));
        // An unmatched finish is harmless.
        hub.finish_starting("th");
        assert!(!hub.is_starting_on("th"));
    }
}
