//! Runs scheduled tasks.
//!
//! Each occurrence is claimed in one transaction that also moves the task's next run (see
//! `CoreStore::claim_scheduled_task_occurrence`), so a crash can neither double-run an
//! occurrence nor lose it. A run executes through the same paths the UI uses
//! (`create_thread_internal` then `send_turn`/`queue_message`), so worktree, queueing, and
//! runtime-mode rules apply unchanged. The clock is passed in, so tests drive it.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use kingscode_core::GlobalBroadcastItem;
use kingscode_protocol::{
    DurableEvent, ScheduledTaskSchedule, TaskThreadMode, ThreadCreateParams, ThreadStatus,
};
use tokio::sync::broadcast::error::RecvError;
use tracing::{info, warn};

use crate::DaemonState;
use crate::bot_preamble::BotEvent;

/// How late an occurrence may still start; a run missed for longer is recorded as skipped.
pub const DEFAULT_MISSED_RUN_GRACE_MS: i64 = 60 * 60_000;

/// Waits and caps for the scheduler; `Default` is what the daemon runs with.
#[derive(Debug, Clone, Copy)]
pub struct SchedulerTiming {
    pub missed_run_grace_ms: i64,
    /// The most the loop sleeps between looks, which also picks up setting changes.
    pub poll_interval_ms: i64,
    /// After launch, runs wait this long so clients reconnect first.
    pub startup_delay_ms: i64,
    /// How many milliseconds of load-spreading a fixed-time occurrence gets, hashed from its id.
    pub spread_ms: i64,
}

impl Default for SchedulerTiming {
    fn default() -> Self {
        Self {
            missed_run_grace_ms: DEFAULT_MISSED_RUN_GRACE_MS,
            poll_interval_ms: 30_000,
            startup_delay_ms: 5_000,
            spread_ms: 120_000,
        }
    }
}

/// The system's IANA zone name, such as `Europe/Berlin`.
pub fn system_time_zone_name() -> String {
    match jiff::tz::TimeZone::system().iana_name() {
        Some(name) => name.to_string(),
        None => "UTC".to_string(),
    }
}

/// A deterministic delay of `0..spread_ms` for one occurrence, from the id and the occurrence,
/// so many fixed-time tasks do not all fire at once and one task fires at the same offset each
/// time.
fn spread_offset_ms(id: &str, occurrence_ms: i64, spread_ms: i64) -> i64 {
    if spread_ms <= 0 {
        return 0;
    }
    let mut hash: u64 = 1469598103934665603;
    for byte in id.bytes().chain(occurrence_ms.to_le_bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(1099511628211);
    }
    let Ok(spread) = u64::try_from(spread_ms) else {
        return 0;
    };
    match i64::try_from(hash % spread) {
        Ok(offset) => offset,
        Err(_) => 0,
    }
}

/// The next occurrence after `after_ms` for `schedule`, in the system's zone. `None` for a
/// one-time schedule already run and for webhook tasks (which have no clock).
pub fn next_occurrence_ms(
    schedule: &ScheduledTaskSchedule,
    after_ms: i64,
    now_ms: i64,
) -> Option<i64> {
    match schedule {
        ScheduledTaskSchedule::Interval { every_ms } => {
            let every = (*every_ms).max(60_000);
            Some(after_ms.max(now_ms).saturating_add(every))
        }
        ScheduledTaskSchedule::Once { run_at } => ms_from_iso(run_at).filter(|at| *at > after_ms),
        ScheduledTaskSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => next_fixed_time_ms(time_of_day, weekdays, after_ms.max(now_ms)),
        ScheduledTaskSchedule::Webhook { .. } => None,
    }
}

fn ms_from_iso(text: &str) -> Option<i64> {
    text.parse::<jiff::Timestamp>()
        .ok()
        .map(jiff::Timestamp::as_millisecond)
}

/// The next local `HH:MM` on one of `weekdays` (every day when empty) strictly after `after_ms`,
/// searched from the local date of `after_ms`. A time already past today moves to tomorrow, and a
/// wall time that a DST gap skips lands on the next day that has it.
pub fn next_fixed_time_ms(time_of_day: &str, weekdays: &[u8], after_ms: i64) -> Option<i64> {
    let Some((hour, minute)) = parse_time_of_day(time_of_day) else {
        return None;
    };
    let zone = jiff::tz::TimeZone::system();
    let Ok(after) = jiff::Timestamp::from_millisecond(after_ms) else {
        return None;
    };
    let mut date = after.to_zoned(zone.clone()).date();
    for _ in 0..=366 {
        let Ok(weekday) = u8::try_from(date.weekday().to_sunday_zero_offset()) else {
            return None;
        };
        let wanted = weekdays.is_empty() || weekdays.contains(&weekday);
        if wanted
            && let Ok(time) = jiff::civil::Time::new(hour, minute, 0, 0)
            && let Ok(zoned) = date.to_datetime(time).to_zoned(zone.clone())
        {
            let at_ms = zoned.timestamp().as_millisecond();
            if at_ms > after_ms {
                return Some(at_ms);
            }
        }
        date = match date.tomorrow() {
            Ok(next) => next,
            Err(_) => return None,
        };
    }
    None
}

/// Parses `HH:MM` into `(hour, minute)`.
fn parse_time_of_day(text: &str) -> Option<(i8, i8)> {
    let Some((hour, minute)) = text.split_once(':') else {
        return None;
    };
    let Ok(hour) = hour.trim().parse::<i8>() else {
        return None;
    };
    let Ok(minute) = minute.trim().parse::<i8>() else {
        return None;
    };
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
        return None;
    }
    Some((hour, minute))
}

/// When a saved task next runs, from now: a task with a thread-bound schedule keeps its own
/// cadence, a disabled or webhook task has none.
pub fn initial_next_run_ms(
    schedule: &ScheduledTaskSchedule,
    now_ms: i64,
    id: &str,
    spread_ms: i64,
) -> Option<i64> {
    match schedule {
        ScheduledTaskSchedule::Interval { every_ms } => {
            Some(now_ms.saturating_add((*every_ms).max(60_000)))
        }
        ScheduledTaskSchedule::Once { run_at } => ms_from_iso(run_at).filter(|at| *at > now_ms),
        ScheduledTaskSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => next_fixed_time_ms(time_of_day, weekdays, now_ms)
            .map(|at| at.saturating_add(spread_offset_ms(id, at, spread_ms))),
        ScheduledTaskSchedule::Webhook { .. } => None,
    }
}

/// What the scheduler holds besides the database. It keeps only a weak reference to the daemon
/// state, which owns the scheduler loop.
pub struct TaskScheduler {
    state: std::sync::Weak<DaemonState>,
    timing: SchedulerTiming,
    started_at_ms: i64,
}

impl TaskScheduler {
    pub fn new(
        state: std::sync::Weak<DaemonState>,
        timing: SchedulerTiming,
        started_at_ms: i64,
    ) -> Self {
        Self {
            state,
            timing,
            started_at_ms,
        }
    }

    /// The daemon state, if it is still alive.
    pub fn state(&self) -> Option<Arc<DaemonState>> {
        self.state.upgrade()
    }

    /// Runs every due occurrence at `now_ms` and returns when the next one is due, if any.
    /// Runs start in the background, so a long agent turn does not block the tick.
    pub async fn tick(&mut self, now_ms: i64) -> Option<i64> {
        let Some(state) = self.state.upgrade() else {
            return None;
        };
        let launch_ready_ms = self
            .started_at_ms
            .saturating_add(self.timing.startup_delay_ms);
        if now_ms < launch_ready_ms {
            return Some(launch_ready_ms);
        }
        let due = match state.store.due_scheduled_task_ids(now_ms).await {
            Ok(ids) => ids,
            Err(err) => {
                warn!(error = %err, "could not list due scheduled tasks");
                return Some(now_ms.saturating_add(self.timing.poll_interval_ms));
            }
        };
        for id in due {
            self.run_due(Arc::clone(&state), &id, now_ms).await;
        }
        match state.store.next_scheduled_run_at().await {
            Ok(next) => next,
            Err(err) => {
                warn!(error = %err, "could not read the next scheduled run");
                None
            }
        }
    }

    async fn run_due(&mut self, state: Arc<DaemonState>, id: &str, now_ms: i64) {
        let record = match state.store.get_scheduled_task(id).await {
            Ok(record) => record,
            Err(err) => {
                warn!(task_id = id, error = %err, "could not read a due scheduled task");
                return;
            }
        };
        let Some(scheduled_for_ms) = record.next_run_at_ms else {
            return;
        };
        let busy = match state.store.scheduled_task_has_running_run(id).await {
            Ok(busy) => busy,
            Err(err) => {
                warn!(task_id = id, error = %err, "could not check a scheduled task's runs");
                return;
            }
        };
        let late = now_ms.saturating_sub(scheduled_for_ms);
        let skip_reason = if busy {
            Some("the previous run is still going")
        } else if late > self.timing.missed_run_grace_ms {
            Some("missed: the app was not running at its time")
        } else {
            None
        };
        let following = match &record.schedule {
            ScheduledTaskSchedule::Once { .. } => None,
            // Every fixed-time occurrence gets its spread, not only the first one.
            ScheduledTaskSchedule::FixedTime { .. } => {
                next_occurrence_ms(&record.schedule, scheduled_for_ms, now_ms)
                    .map(|at| at.saturating_add(spread_offset_ms(id, at, self.timing.spread_ms)))
            }
            _ => next_occurrence_ms(&record.schedule, scheduled_for_ms, now_ms),
        };
        let claim = match state
            .store
            .claim_scheduled_task_occurrence(id, scheduled_for_ms, following, skip_reason)
            .await
        {
            Ok(claim) => claim,
            Err(err) => {
                warn!(task_id = id, error = %err, "could not claim a scheduled task occurrence");
                return;
            }
        };
        let Some(claim) = claim else {
            return;
        };
        if skip_reason.is_some() {
            if matches!(record.schedule, ScheduledTaskSchedule::Once { .. }) {
                let _ = state
                    .store
                    .set_scheduled_task_enabled(id, false, None)
                    .await;
            }
            self.publish_changed(&state, id).await;
            return;
        }
        tokio::spawn(async move {
            run_claimed_task(state, claim).await;
        });
    }

    async fn publish_changed(&self, state: &Arc<DaemonState>, id: &str) {
        publish_task_by_id(state, id).await;
    }
}

/// Publishes the stored task `id` to subscribers.
async fn publish_task_by_id(state: &Arc<DaemonState>, id: &str) {
    match state.store.get_scheduled_task(id).await {
        Ok(record) => crate::automation_hub::publish_task(&state.automation_hub, &record.task),
        Err(err) => warn!(task_id = id, error = %err, "could not publish a scheduled task"),
    }
}

/// How long a scheduled run waits for its agent turn to end before recording it as timed out.
/// The turn itself keeps running.
pub const RUN_TURN_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);

/// What starting one occurrence did.
enum Started {
    /// A turn started; the run lasts until it ends.
    Turn {
        thread_id: String,
        turn_id: String,
        ends: tokio::sync::broadcast::Receiver<kingscode_protocol::ThreadEventRecord>,
    },
    /// The bound thread was busy, so the prompt was queued behind its current turn under
    /// `message_id`; the run lasts until the turn that prompt starts ends.
    Queued {
        thread_id: String,
        message_id: String,
        events: tokio::sync::broadcast::Receiver<kingscode_core::ThreadBroadcastItem>,
        ends: tokio::sync::broadcast::Receiver<kingscode_protocol::ThreadEventRecord>,
    },
}

/// Runs one claimed occurrence to its end and records the outcome. The run row stays
/// `running` until the agent's turn ends (a queued prompt's turn included), so the scheduler
/// does not overlap runs of one task.
pub async fn run_claimed_task(state: Arc<DaemonState>, claim: kingscode_core::ScheduledTaskClaim) {
    let record = &claim.task;
    let task = &record.task;
    publish_task_by_id(&state, &task.id).await;
    // A bot's own schedule wakes the bot instead of prompting a project thread.
    if let Some(bot_id) = record.bot_id.clone() {
        let (thread_id, succeeded, error) = start_bot_task(&state, &claim, &bot_id).await;
        finish_claimed_run(
            &state,
            &claim,
            thread_id.as_deref(),
            succeeded,
            error.as_deref(),
        )
        .await;
        publish_task_by_id(&state, &task.id).await;
        return;
    }
    let (thread_id, succeeded, error) = match execute_task(&state, record).await {
        Ok(started) => {
            let thread_id = match &started {
                Started::Turn { thread_id, .. } | Started::Queued { thread_id, .. } => {
                    thread_id.clone()
                }
            };
            // Bind the thread now, so the UI links the run while it is still going.
            let _ = state
                .store
                .bind_scheduled_task_thread_if_unset(&task.id, &thread_id)
                .await;
            publish_task_by_id(&state, &task.id).await;
            let turn = match started {
                Started::Turn { turn_id, ends, .. } => Ok((turn_id, ends)),
                Started::Queued {
                    message_id,
                    events,
                    ends,
                    ..
                } => match crate::turn_wait::wait_for_queued_turn(
                    &state.store,
                    events,
                    &thread_id,
                    &message_id,
                    RUN_TURN_TIMEOUT,
                )
                .await
                {
                    Ok(turn_id) => Ok((turn_id, ends)),
                    Err(message) => Err(message),
                },
            };
            match turn {
                Err(message) => (Some(thread_id), false, Some(message)),
                // In approval-required mode the turn waits for the user's approval like any
                // other; a task meant to run unattended is given full access.
                Ok((turn_id, ends)) => {
                    let end = crate::turn_wait::wait_for_turn_end(
                        &state.store,
                        ends,
                        &turn_id,
                        RUN_TURN_TIMEOUT,
                    )
                    .await;
                    if end.succeeded() {
                        (Some(thread_id), true, None)
                    } else {
                        (Some(thread_id), false, Some(end.describe().to_string()))
                    }
                }
            }
        }
        Err(message) => (None, false, Some(message)),
    };
    finish_claimed_run(
        &state,
        &claim,
        thread_id.as_deref(),
        succeeded,
        error.as_deref(),
    )
    .await;
    match state.store.get_scheduled_task(&task.id).await {
        Ok(updated) => {
            crate::automation_hub::publish_task(&state.automation_hub, &updated.task);
            let engine = crate::automation_engine::AutomationEngine::new(Arc::downgrade(&state));
            engine
                .on_scheduled_task_ran(
                    &updated.task,
                    &claim.run_id,
                    thread_id.as_deref(),
                    succeeded,
                    error.as_deref(),
                )
                .await;
        }
        Err(err) => warn!(task_id = %task.id, error = %err, "could not reload a scheduled task"),
    }
}

/// Records how one claimed occurrence ended, disables a spent one-time task, and logs it. A
/// bot's run tracks its own turn, so the scheduled run is finished as soon as it is admitted.
async fn finish_claimed_run(
    state: &Arc<DaemonState>,
    claim: &kingscode_core::ScheduledTaskClaim,
    thread_id: Option<&str>,
    succeeded: bool,
    error: Option<&str>,
) {
    let task = &claim.task.task;
    if let Err(err) = state
        .store
        .finish_scheduled_task_run(&claim.run_id, &task.id, thread_id, succeeded, error)
        .await
    {
        warn!(task_id = %task.id, error = %err, "could not record a scheduled task run");
    }
    // A one-time task is done after its scheduled run; a "run now" leaves it pending.
    if !claim.manual && matches!(claim.task.schedule, ScheduledTaskSchedule::Once { .. }) {
        let _ = state
            .store
            .set_scheduled_task_enabled(&task.id, false, None)
            .await;
    }
    log_run(&task.id, &claim.run_id, succeeded, error);
}

/// Starts a bot run for one of the bot's schedule occurrences.
async fn start_bot_task(
    state: &Arc<DaemonState>,
    claim: &kingscode_core::ScheduledTaskClaim,
    bot_id: &str,
) -> (Option<String>, bool, Option<String>) {
    let record = &claim.task;
    let request = crate::bot_runner::BotRunRequest {
        bot_id: bot_id.to_string(),
        prompt: record.prompt.clone(),
        runs_in: record.bot_runs_in,
        results_to: record.bot_results_to,
        automation_id: Some(record.task.id.clone()),
        event: Some(bot_event(claim)),
    };
    match crate::bot_runner::start_bot_run(state, request).await {
        Ok(run) => (run.thread_id, true, None),
        Err(message) => (None, false, Some(message)),
    }
}

/// What woke the bot: the schedule that fired, when it was due, and any outside text (a
/// webhook body) the run gets as data.
fn bot_event(claim: &kingscode_core::ScheduledTaskClaim) -> BotEvent {
    let record = &claim.task;
    let (source, kind) = match &record.schedule {
        ScheduledTaskSchedule::Interval { .. } => ("schedule", "interval"),
        ScheduledTaskSchedule::FixedTime { .. } => ("schedule", "fixed_time"),
        ScheduledTaskSchedule::Once { .. } => ("schedule", "once"),
        ScheduledTaskSchedule::Webhook { .. } => ("webhook", "webhook"),
    };
    let mut facts = vec![
        ("trigger".to_string(), record.task.title.clone()),
        (
            "scheduled_for".to_string(),
            kingscode_core::automation::iso_from_ms(claim.scheduled_for_ms),
        ),
    ];
    if let Some(path) = &claim.payload_file {
        facts.push(("payload_file".to_string(), path.clone()));
    }
    BotEvent {
        source: source.to_string(),
        kind: kind.to_string(),
        subject: Some(format!("trigger:{}", record.task.id)),
        facts,
        untrusted: claim.untrusted_input.clone(),
    }
}

/// The new-thread launch settings for a task's workspace strategy (the contracts'
/// `OrchestrationV2ThreadLaunchWorkspaceStrategy`): `root`, `worktree`, or `existing_worktree`.
fn workspace_params(
    strategy: &serde_json::Value,
) -> (
    kingscode_protocol::WorkspaceMode,
    Option<String>,
    Option<String>,
    Option<bool>,
) {
    let text = |key: &str| {
        strategy
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
    };
    match strategy.get("type").and_then(serde_json::Value::as_str) {
        Some("worktree") => (
            kingscode_protocol::WorkspaceMode::Worktree,
            text("baseRef"),
            None,
            strategy
                .get("startFromOrigin")
                .and_then(serde_json::Value::as_bool),
        ),
        Some("existing_worktree") => (
            kingscode_protocol::WorkspaceMode::Worktree,
            None,
            text("worktreePath"),
            None,
        ),
        _ => (kingscode_protocol::WorkspaceMode::Local, None, None, None),
    }
}

/// Starts the thread and turn for one occurrence.
async fn execute_task(
    state: &Arc<DaemonState>,
    record: &kingscode_core::ScheduledTaskRecord,
) -> Result<Started, String> {
    let task = &record.task;
    let project = match state.store.get_project(&task.project_id).await {
        Ok(project) => project,
        Err(err) => return Err(format!("project unavailable: {err}")),
    };
    let bound = match record.thread_mode {
        TaskThreadMode::NewThread => None,
        TaskThreadMode::Continue | TaskThreadMode::FreshSession => task.thread_id.clone(),
    };

    let (thread_id, created) = match bound {
        Some(thread_id) => (thread_id, false),
        None => {
            let (workspace_mode, base_ref, worktree_path, start_from_origin) =
                workspace_params(&record.workspace_strategy);
            let params = ThreadCreateParams {
                id: None,
                project_id: project.id.clone(),
                title: Some(task.title.clone()),
                provider: None,
                provider_agent_id: Some(record.model_selection.resolved_agent_id()),
                model: record.model_selection.model.clone(),
                workspace_mode: Some(workspace_mode),
                runtime_mode: Some(record.runtime_mode),
                interaction_mode: Some(record.interaction_mode),
                branch: None,
                base_ref,
                worktree_path,
                start_from_origin,
                initial_message: None,
                worktree_submodules: None,
            };
            match crate::ws::create_thread_internal(state, params, None).await {
                Ok(thread) => (thread.id, true),
                Err(err) => return Err(err.message),
            }
        }
    };

    let thread = match state.store.get_thread(&thread_id).await {
        Ok(thread) => thread,
        Err(err) => return Err(format!("thread unavailable: {err}")),
    };
    let busy = matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::WaitingApproval
    );
    if busy && record.thread_mode == TaskThreadMode::FreshSession {
        return Err("the thread is busy, so its session cannot be restarted".to_string());
    }

    if busy {
        // The message id lets the run find the turn this prompt starts once it leaves the
        // queue. Subscribe before queueing, so that start cannot be missed.
        let message_id = uuid::Uuid::new_v4().to_string();
        let events = state.store.bus().subscribe_thread_channel(&thread_id);
        let ends = crate::turn_wait::subscribe(&state.store);
        let queued = kingscode_core::queue::NewQueuedMessage {
            text: record.prompt.clone(),
            attachments: Vec::new(),
            message_id: Some(message_id.clone()),
            model: record.model_selection.model.clone(),
            config_values: record.model_selection.config_values(),
            provider_text: None,
            context_json: None,
            provider_agent_id: None,
        };
        return match state.agent_manager.queue_message(&thread_id, queued).await {
            // The thread went idle in the meantime, so the prompt started at once.
            Ok(result) => match result.turn {
                Some(turn) => Ok(Started::Turn {
                    thread_id,
                    turn_id: turn.id,
                    ends,
                }),
                None => Ok(Started::Queued {
                    thread_id,
                    message_id,
                    events,
                    ends,
                }),
            },
            Err(err) => Err(err.to_string()),
        };
    }

    if record.thread_mode == TaskThreadMode::FreshSession && !created {
        // Stop the live session and forget its id, so this turn starts a new agent session.
        state.agent_manager.evict_session(&thread_id).await;
        if let Err(err) = state
            .store
            .clear_thread_provider_session_id(&thread_id)
            .await
        {
            return Err(format!("could not reset the thread's session: {err}"));
        }
    }

    // Subscribe before the turn starts, so its end cannot be missed.
    let ends = crate::turn_wait::subscribe(&state.store);
    match state
        .agent_manager
        .send_turn(
            &thread_id,
            record.prompt.clone(),
            Vec::new(),
            record.model_selection.model.clone(),
            record.model_selection.config_values(),
            None,
            None,
            None,
        )
        .await
    {
        Ok(turn) => Ok(Started::Turn {
            thread_id,
            turn_id: turn.id,
            ends,
        }),
        Err(err) => Err(err.to_string()),
    }
}

/// Runs the scheduler until shutdown: on startup, when the next run is due, when tasks change,
/// and at least every poll interval.
pub fn spawn_scheduler_loop(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        let timing = SchedulerTiming::default();
        let mut scheduler = TaskScheduler::new(Arc::downgrade(&state), timing, crate::now_ms());
        let mut updates = state.automation_hub.subscribe();
        let mut threads = state.store.bus().subscribe_global();
        loop {
            if state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            let now_ms = crate::now_ms();
            let next_due_ms = scheduler.tick(now_ms).await;
            let wait_ms = match next_due_ms {
                Some(due_at_ms) => (due_at_ms - now_ms).clamp(1_000, timing.poll_interval_ms),
                None => timing.poll_interval_ms,
            };
            let wait = match u64::try_from(wait_ms) {
                Ok(wait_ms) => Duration::from_millis(wait_ms),
                Err(_) => Duration::from_secs(1),
            };
            let deadline = tokio::time::Instant::now() + wait;
            loop {
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => break,
                    update = updates.recv() => match update {
                        Ok(_) => break,
                        Err(RecvError::Lagged(_)) => break,
                        Err(RecvError::Closed) => return,
                    },
                    update = threads.recv() => match update {
                        Ok(GlobalBroadcastItem {
                            event: DurableEvent::ThreadUpdated { thread },
                            ..
                        }) if thread.status == ThreadStatus::Idle => break,
                        Ok(_) => {}
                        Err(RecvError::Lagged(_)) => break,
                        Err(RecvError::Closed) => return,
                    },
                }
            }
        }
    });
}

/// Logs that one occurrence finished, for the daemon log.
pub fn log_run(task_id: &str, run_id: &str, succeeded: bool, error: Option<&str>) {
    match (succeeded, error) {
        (true, _) => info!(task_id, run_id, "scheduled task run finished"),
        (false, Some(error)) => warn!(task_id, run_id, error, "scheduled task run failed"),
        (false, None) => warn!(task_id, run_id, "scheduled task run failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;

    fn iso_ms(text: &str) -> i64 {
        match ms_from_iso(text) {
            Some(ms) => ms,
            None => panic!("{text} is a valid ISO time"),
        }
    }
    const DAY: i64 = 24 * HOUR;

    #[test]
    fn interval_occurrences_step_from_now() {
        let schedule = ScheduledTaskSchedule::Interval { every_ms: HOUR };
        assert_eq!(next_occurrence_ms(&schedule, 0, 1_000), Some(1_000 + HOUR));
        // A sub-minute interval is raised to the one-minute floor.
        let fast = ScheduledTaskSchedule::Interval { every_ms: 1 };
        assert_eq!(next_occurrence_ms(&fast, 0, 1_000), Some(61_000));
    }

    #[test]
    fn a_one_time_task_has_one_occurrence() {
        let run_at = "2030-01-01T10:00:00Z";
        let schedule = ScheduledTaskSchedule::Once {
            run_at: run_at.to_string(),
        };
        let at = iso_ms(run_at);
        assert_eq!(next_occurrence_ms(&schedule, 0, 1_000), Some(at));
        assert_eq!(next_occurrence_ms(&schedule, at, at + 1), None);
        // Already past: no occurrence left.
        assert_eq!(initial_next_run_ms(&schedule, at + 1, "t", 0), None);
    }

    #[test]
    fn fixed_time_finds_the_next_matching_weekday() {
        // 2024-01-07 is a Sunday; ask for Monday 09:00 shortly after it.
        let sunday_noon = iso_ms("2024-01-07T12:00:00Z");
        let next = next_fixed_time_ms("09:00", &[1], sunday_noon);
        let Some(next) = next else {
            panic!("a Monday should be found");
        };
        let Ok(stamp) = jiff::Timestamp::from_millisecond(next) else {
            panic!("a valid timestamp");
        };
        let local = stamp.to_zoned(jiff::tz::TimeZone::system());
        assert_eq!(local.weekday().to_sunday_zero_offset(), 1);
        assert!(next > sunday_noon);
        assert!(next - sunday_noon <= 8 * DAY);
    }

    #[test]
    fn fixed_time_today_moves_to_tomorrow_once_past() {
        let at_10 = iso_ms("2024-01-08T10:00:00Z");
        let next = next_fixed_time_ms("09:00", &[], at_10);
        let Some(next) = next else {
            panic!("tomorrow 09:00 should be found");
        };
        assert!(next > at_10);
        assert!(next - at_10 <= DAY + 2 * HOUR);
    }

    #[test]
    fn an_invalid_time_has_no_occurrence() {
        assert_eq!(next_fixed_time_ms("25:00", &[], 0), None);
        assert_eq!(next_fixed_time_ms("nope", &[], 0), None);
        let schedule = ScheduledTaskSchedule::plain_webhook();
        assert_eq!(next_occurrence_ms(&schedule, 0, 0), None);
        assert_eq!(initial_next_run_ms(&schedule, 0, "t", 0), None);
    }

    #[test]
    fn spread_is_stable_and_in_range() {
        let spread = 120_000;
        let first = spread_offset_ms("task-a", 1_700_000_000_000, spread);
        assert_eq!(first, spread_offset_ms("task-a", 1_700_000_000_000, spread));
        assert!((0..spread).contains(&first));
        let other = spread_offset_ms("task-b", 1_700_000_000_000, spread);
        assert_ne!(first, other);
        assert_eq!(spread_offset_ms("task-a", 1, 0), 0);
    }
}
