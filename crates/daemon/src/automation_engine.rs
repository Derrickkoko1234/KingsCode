//! Runs automations: when an event matches an automation's trigger and conditions, its actions
//! run and the run is recorded.
//!
//! A run is claimed by `(automation, idempotency key)` in the database, so one event never runs
//! an automation twice, even across a restart. An automation never triggers on work it caused:
//! threads it launches are tagged with its id in the trigger event of their own runs, and a run
//! that is itself caused by an automation event carries that tag forward.

use std::sync::Arc;

use kingscode_core::NewNotification;
use kingscode_protocol::{
    Automation, AutomationAction, AutomationCondition, AutomationRun, AutomationRunStatus,
    AutomationTrigger, NotificationAction, NotificationLevel, NotificationSourceKind,
    ScheduledTask, TaskThreadMode, ThreadCreateParams,
};
use serde_json::{Value, json};
use tracing::{info, warn};

use crate::DaemonState;
use crate::automation_hub::{TriggerEvent, TriggerKind};
use crate::scheduler;

/// A trigger event as stored for idempotency and display.
fn event_json(event: &TriggerEvent) -> Value {
    json!({
        "key": event.key,
        "kind": event.kind,
        "threadId": event.thread_id,
        "projectId": event.project_id,
        "threadTitle": event.thread_title,
        "agentId": event.agent_id,
        "detail": event.detail,
    })
}

fn kind_matches(trigger: &AutomationTrigger, kind: TriggerKind) -> bool {
    matches!(
        (trigger, kind),
        (
            AutomationTrigger::ThreadStatus { .. },
            TriggerKind::ThreadStatus
        ) | (AutomationTrigger::TurnEnded { .. }, TriggerKind::TurnEnded)
            | (
                AutomationTrigger::ScheduledTaskRan { .. },
                TriggerKind::ScheduledTaskRan
            )
            | (
                AutomationTrigger::PullRequestState { .. },
                TriggerKind::PullRequestState
            )
    )
}

/// Whether `automation` reacts to `event`, trigger and conditions together.
pub fn matches(automation: &Automation, event: &TriggerEvent) -> bool {
    if !automation.enabled || automation.disabled_reason.is_some() {
        return false;
    }
    if !kind_matches(&automation.trigger, event.kind) {
        return false;
    }
    // A project automation only hears its own project's events.
    if let Some(project_id) = automation.project_id.as_deref()
        && event.project_id.as_deref() != Some(project_id)
    {
        return false;
    }
    match &automation.trigger {
        AutomationTrigger::ThreadStatus { status } => {
            let wanted = match status.as_deref() {
                Some(wanted) => wanted,
                None => "settled",
            };
            if event.detail.as_deref() != Some(wanted) && wanted != "any" {
                return false;
            }
        }
        AutomationTrigger::TurnEnded { outcome } => {
            if let Some(outcome) = outcome.as_deref()
                && event.detail.as_deref() != Some(outcome)
            {
                return false;
            }
        }
        AutomationTrigger::ScheduledTaskRan { task_id } => {
            if let Some(task_id) = task_id.as_deref()
                && event.key.split(':').nth(1) != Some(task_id)
            {
                return false;
            }
        }
        AutomationTrigger::PullRequestState { state } => {
            let wanted = match state.as_deref() {
                Some(wanted) => wanted,
                None => "merged",
            };
            if event.detail.as_deref() != Some(wanted) && wanted != "any" {
                return false;
            }
        }
        AutomationTrigger::Manual => {}
    }
    automation
        .conditions
        .iter()
        .all(|condition| match condition {
            AutomationCondition::ProjectIs { project_id } => {
                event.project_id.as_deref() == Some(project_id.as_str())
            }
            AutomationCondition::ThreadTitleContains { text } => event
                .thread_title
                .as_deref()
                .is_some_and(|title| title.to_lowercase().contains(&text.to_lowercase())),
            AutomationCondition::AgentIs { agent_id } => {
                event.agent_id.as_deref() == Some(agent_id.as_str())
            }
            AutomationCondition::DetailContains { text } => event
                .detail
                .as_deref()
                .is_some_and(|detail| detail.to_lowercase().contains(&text.to_lowercase())),
        })
}

/// The engine, holding the daemon it acts through. It keeps only a weak reference, since the
/// daemon owns the event subscribers that call it.
pub struct AutomationEngine {
    state: std::sync::Weak<DaemonState>,
}

impl AutomationEngine {
    pub fn new(state: std::sync::Weak<DaemonState>) -> Self {
        Self { state }
    }

    fn state(&self) -> Option<Arc<DaemonState>> {
        self.state.upgrade()
    }

    /// Hands one event to every matching automation, one at a time so the order is kept.
    pub async fn on_event(&self, event: TriggerEvent) {
        let Some(state) = self.state() else {
            return;
        };
        let automations = match state.store.list_automations(None).await {
            Ok(list) => list,
            Err(err) => {
                warn!(error = %err, "could not list automations");
                return;
            }
        };
        for record in automations {
            if !matches(&record.automation, &event) {
                continue;
            }
            if let Err(err) = self.run(&state, &record, &event).await {
                warn!(automation_id = %record.automation.id, error = %err, "automation run failed");
            }
        }
    }

    /// Runs one automation for a user's "run now", whatever its trigger, and returns the run.
    /// Only this automation runs; the event is not offered to any other.
    pub async fn run_manually(
        &self,
        record: &kingscode_core::AutomationRecord,
        event: &TriggerEvent,
    ) -> Result<Option<AutomationRun>, String> {
        let Some(state) = self.state() else {
            return Err("the daemon is shutting down".to_string());
        };
        let run_id = match self.run(&state, record, event).await {
            Ok(Some(run_id)) => run_id,
            Ok(None) => return Ok(None),
            Err(err) => return Err(err),
        };
        match state
            .store
            .list_automation_runs(Some(&record.automation.id), 20)
            .await
        {
            Ok(runs) => Ok(runs.into_iter().find(|run| run.id == run_id)),
            Err(err) => Err(err.to_string()),
        }
    }

    /// Fires after a scheduled task's run ended. `thread_id` is the thread this run used, which
    /// for a new-thread task is not the task's bound (first) thread.
    pub async fn on_scheduled_task_ran(
        &self,
        task: &ScheduledTask,
        run_id: &str,
        thread_id: Option<&str>,
        succeeded: bool,
        error: Option<&str>,
    ) {
        let detail = if succeeded {
            "succeeded".to_string()
        } else {
            match error {
                Some(error) => error.to_string(),
                None => "failed".to_string(),
            }
        };
        let event = TriggerEvent {
            key: format!("scheduled_ran:{}:{run_id}", task.id),
            kind: TriggerKind::ScheduledTaskRan,
            thread_id: thread_id.map(str::to_string),
            project_id: Some(task.project_id.clone()),
            thread_title: Some(task.title.clone()),
            agent_id: Some(task.model_selection.agent_id.clone()),
            detail: Some(detail),
        };
        self.on_event(event).await;
    }

    /// Fires after a turn ended on `thread_id`. A turn an automation started never triggers
    /// another automation, so a rule like "when a turn ends, send a prompt" cannot loop.
    pub async fn on_turn_ended(&self, thread_id: &str, turn_id: &str, outcome: &str) {
        let Some(state) = self.state() else {
            return;
        };
        if state.automation_hub.is_caused_turn(turn_id)
            || state.automation_hub.is_starting_on(thread_id)
        {
            return;
        }
        let thread = match state.store.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(_) => return,
        };
        let event = TriggerEvent {
            key: format!("turn_ended:{thread_id}:{turn_id}"),
            kind: TriggerKind::TurnEnded,
            thread_id: Some(thread_id.to_string()),
            project_id: Some(thread.project_id.clone()),
            thread_title: Some(thread.title.clone()),
            agent_id: Some(thread.provider_agent_id.clone()),
            detail: Some(outcome.to_string()),
        };
        self.on_event(event).await;
    }

    /// Fires after a thread settled (`settled_at_ms` is its anchor, so it fires once). A settle
    /// that follows a turn an automation started is not an event, for the same reason as above.
    pub async fn on_thread_settled(&self, thread_id: &str, settled_at_ms: i64) {
        let Some(state) = self.state() else {
            return;
        };
        if state.automation_hub.is_starting_on(thread_id) {
            return;
        }
        if let Ok(turns) = state.store.list_turns(thread_id).await
            && let Some(latest) = turns.iter().max_by_key(|turn| turn.turn_index)
            && state.automation_hub.is_caused_turn(&latest.id)
        {
            return;
        }
        let thread = match state.store.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(_) => return,
        };
        let event = TriggerEvent {
            key: format!("thread_settled:{thread_id}:{settled_at_ms}"),
            kind: TriggerKind::ThreadStatus,
            thread_id: Some(thread_id.to_string()),
            project_id: Some(thread.project_id.clone()),
            thread_title: Some(thread.title.clone()),
            agent_id: Some(thread.provider_agent_id.clone()),
            detail: Some("settled".to_string()),
        };
        self.on_event(event).await;
    }

    /// Runs one automation for `event` and records the run. Returns the run's id, or `None`
    /// when nothing ran (already ran for this event, over its iteration cap, its own thread).
    async fn run(
        &self,
        state: &Arc<DaemonState>,
        record: &kingscode_core::AutomationRecord,
        event: &TriggerEvent,
    ) -> Result<Option<String>, String> {
        let automation = &record.automation;
        if let Some(max) = record.max_iterations
            && automation.run_count >= max
        {
            return Ok(None);
        }
        // Never react to a thread this automation's own action started.
        if let Some(thread_id) = event.thread_id.as_deref()
            && event.kind != TriggerKind::Manual
            && self.is_own_thread(state, automation, thread_id).await
        {
            return Ok(None);
        }
        // A rule that fires too often is most likely looping: switch it off.
        if !state
            .automation_hub
            .admit_run(&automation.id, crate::now_ms())
        {
            warn!(automation_id = %automation.id, "automation exceeded its rate limit; turning it off");
            match state
                .store
                .set_automation_enabled(&automation.id, false)
                .await
            {
                Ok(updated) => crate::automation_hub::publish_automation(
                    &state.automation_hub,
                    &updated.automation,
                    None,
                ),
                Err(err) => {
                    warn!(automation_id = %automation.id, error = %err, "could not turn off a looping automation")
                }
            }
            return Err(format!(
                "ran {} times within an hour, so it was turned off",
                crate::automation_hub::MAX_RUNS_PER_WINDOW
            ));
        }
        let payload = event_json(event);
        let run = match state
            .store
            .begin_automation_run(&automation.id, &event.key, &payload)
            .await
        {
            Ok(Some(run)) => run,
            Ok(None) => return Ok(None),
            Err(err) => return Err(err.to_string()),
        };
        crate::automation_hub::publish_automation(&state.automation_hub, automation, Some(&run));

        let mut detail: Vec<String> = Vec::new();
        let mut failed = false;
        for action in &record.actions {
            if let Err(err) = self
                .run_action(state, automation, action, event, &mut detail)
                .await
            {
                failed = true;
                detail.push(err);
            }
        }
        let status = if failed {
            AutomationRunStatus::Failed
        } else {
            AutomationRunStatus::Succeeded
        };
        let detail_text = if detail.is_empty() {
            None
        } else {
            Some(detail.join("; "))
        };
        if let Err(err) = state
            .store
            .finish_automation_run(
                &run.id,
                &automation.id,
                status,
                detail_text.as_deref(),
                record.max_iterations,
            )
            .await
        {
            return Err(err.to_string());
        }
        let finished = match state
            .store
            .list_automation_runs(Some(&automation.id), 20)
            .await
        {
            Ok(runs) => runs.into_iter().find(|candidate| candidate.id == run.id),
            Err(_) => None,
        };
        if let Ok(updated) = state.store.get_automation(&automation.id).await {
            crate::automation_hub::publish_automation(
                &state.automation_hub,
                &updated.automation,
                finished.as_ref(),
            );
        }
        info!(automation_id = %automation.id, run_id = %run.id, "automation ran");
        Ok(Some(run.id))
    }

    /// Whether `thread_id` was started by this automation (or by a run of it).
    async fn is_own_thread(
        &self,
        state: &Arc<DaemonState>,
        automation: &Automation,
        thread_id: &str,
    ) -> bool {
        let markers = match state
            .store
            .get_automation_thread_markers(&automation.id)
            .await
        {
            Ok(markers) => markers,
            Err(_) => return false,
        };
        markers.iter().any(|id| id == thread_id)
    }

    /// Sends `prompt` on `thread_id` and remembers the turn as automation-started.
    async fn send_prompt(
        &self,
        state: &Arc<DaemonState>,
        thread_id: &str,
        prompt: &str,
    ) -> Result<(), String> {
        // Mark the thread first: the turn's id is only known once `send_turn` returns, and a
        // turn that ends before then must still not trigger automations.
        state.automation_hub.begin_starting(thread_id);
        let sent = state
            .agent_manager
            .send_turn(
                thread_id,
                prompt.to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await;
        let result = match sent {
            Ok(turn) => {
                state.automation_hub.note_caused_turn(&turn.id);
                Ok(())
            }
            Err(err) => Err(err.to_string()),
        };
        state.automation_hub.finish_starting(thread_id);
        result
    }

    async fn run_action(
        &self,
        state: &Arc<DaemonState>,
        automation: &Automation,
        action: &AutomationAction,
        event: &TriggerEvent,
        detail: &mut Vec<String>,
    ) -> Result<(), String> {
        match action {
            AutomationAction::SendPrompt { prompt } => {
                let Some(thread_id) = event.thread_id.as_deref() else {
                    detail.push("send_prompt skipped: the event has no thread".to_string());
                    return Ok(());
                };
                if let Err(err) = self.send_prompt(state, thread_id, prompt).await {
                    return Err(format!("send_prompt failed: {err}"));
                }
                detail.push(format!("sent a prompt to thread {thread_id}"));
                Ok(())
            }
            AutomationAction::LaunchThread {
                prompt,
                project_id,
                worktree,
            } => {
                let project_id = match project_id.as_ref().or(event.project_id.as_ref()) {
                    Some(id) => id.clone(),
                    None => {
                        detail.push("launch_thread skipped: no project".to_string());
                        return Ok(());
                    }
                };
                let params = ThreadCreateParams {
                    id: None,
                    project_id,
                    title: Some(format!("{}: automated", automation.name)),
                    provider: None,
                    provider_agent_id: event.agent_id.clone(),
                    model: None,
                    workspace_mode: Some(if worktree == &Some(true) {
                        kingscode_protocol::WorkspaceMode::Worktree
                    } else {
                        kingscode_protocol::WorkspaceMode::Local
                    }),
                    runtime_mode: None,
                    interaction_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                };
                let thread = match crate::ws::create_thread_internal(state, params, None).await {
                    Ok(thread) => thread,
                    Err(err) => return Err(format!("launch_thread failed: {}", err.message)),
                };
                if let Err(err) = state
                    .store
                    .add_automation_thread_marker(&automation.id, &thread.id)
                    .await
                {
                    return Err(format!("launch_thread marker failed: {err}"));
                }
                if let Err(err) = self.send_prompt(state, &thread.id, prompt).await {
                    return Err(format!("launch_thread prompt failed: {err}"));
                }
                detail.push(format!("launched thread {}", thread.id));
                Ok(())
            }
            AutomationAction::CreateScheduledTask {
                title,
                prompt,
                project_id,
                schedule,
            } => {
                let project_id = match project_id.as_ref().or(event.project_id.as_ref()) {
                    Some(id) => id.clone(),
                    None => {
                        detail.push("create_scheduled_task skipped: no project".to_string());
                        return Ok(());
                    }
                };
                let Some(agent_id) = event.agent_id.clone().filter(|id| !id.is_empty()) else {
                    detail.push(
                        "create_scheduled_task skipped: the event names no agent".to_string(),
                    );
                    return Ok(());
                };
                // An automation-made webhook task is unsigned: there is no secret to give it.
                let schedule = crate::automation_rpc::runtime_schedule(schedule, None, None);
                let id = uuid::Uuid::new_v4().to_string();
                let now_ms = crate::now_ms();
                let next = scheduler::initial_next_run_ms(
                    &schedule,
                    now_ms,
                    &id,
                    scheduler::SchedulerTiming::default().spread_ms,
                );
                let model = kingscode_protocol::TaskModelSelection {
                    agent_id,
                    instance_id: None,
                    model: None,
                    options: None,
                };
                // An automation-made task runs unattended, so it gets the app's default
                // (approval-required) mode, never more access than the user granted.
                let task = match state
                    .store
                    .upsert_scheduled_task(
                        Some(&id),
                        &project_id,
                        title,
                        prompt,
                        true,
                        &schedule,
                        None,
                        TaskThreadMode::NewThread,
                        &json!({ "type": "root" }),
                        &model,
                        kingscode_protocol::RuntimeMode::default(),
                        kingscode_protocol::InteractionMode::Default,
                        "system",
                        "automation",
                        next,
                        None,
                        None,
                        None,
                    )
                    .await
                {
                    Ok(task) => task,
                    Err(err) => return Err(format!("create_scheduled_task failed: {err}")),
                };
                let task = match crate::webhooks::sync_after_save(state, &task.task.id, None).await
                {
                    Ok(task) => task,
                    Err(err) => {
                        return Err(format!("create_scheduled_task failed: {}", err.message));
                    }
                };
                crate::automation_hub::publish_task(&state.automation_hub, &task);
                detail.push(format!("created scheduled task {}", task.id));
                Ok(())
            }
            AutomationAction::Notify { message } => {
                // The message goes to the run's history, where the automation's log shows it,
                // and to the notification inbox, where the web app can show it.
                detail.push(format!("note: {message}"));
                let actions = match event.thread_id.clone() {
                    Some(thread_id) => vec![NotificationAction::OpenThread { thread_id }],
                    None => Vec::new(),
                };
                let input = NewNotification {
                    source_kind: NotificationSourceKind::Automation,
                    source_id: Some(automation.id.clone()),
                    level: NotificationLevel::Info,
                    title: automation.name.clone(),
                    body: Some(message.clone()),
                    actions,
                    sound: None,
                };
                if let Err(err) = crate::notifications::notify(state, input).await {
                    return Err(format!("notify failed: {err}"));
                }
                Ok(())
            }
            AutomationAction::RunBot {
                bot_id,
                prompt,
                runs_in,
                results_to,
            } => {
                // A bot's own work must never wake bots: its chats are full of events (turns
                // ending, threads settling) that would otherwise start more runs in a loop.
                if let Some(thread_id) = event.thread_id.as_deref()
                    && let Ok(thread) = state.store.get_thread(thread_id).await
                    && thread.bot_id.is_some()
                {
                    detail.push("run_bot skipped: the event came from a bot's chat".to_string());
                    return Ok(());
                }
                // The trigger kind's serde word is what the bot reads in its event block.
                let kind = match event.kind {
                    TriggerKind::ThreadStatus => "thread_status",
                    TriggerKind::TurnEnded => "turn_ended",
                    TriggerKind::ScheduledTaskRan => "scheduled_task_ran",
                    TriggerKind::PullRequestState => "pull_request_state",
                    TriggerKind::Manual => "manual",
                };
                // Facts KingsCode vouches for; the thread title is only fenced context, since
                // either a person or an agent can have written it.
                let mut facts: Vec<(String, String)> = Vec::new();
                if let Some(project_id) = &event.project_id {
                    facts.push(("project_id".to_string(), project_id.clone()));
                }
                if let Some(thread_id) = &event.thread_id {
                    facts.push(("thread_id".to_string(), thread_id.clone()));
                }
                if let Some(agent_id) = &event.agent_id {
                    facts.push(("agent_id".to_string(), agent_id.clone()));
                }
                if let Some(detail_text) = &event.detail {
                    facts.push(("detail".to_string(), detail_text.clone()));
                }
                let bot_event = crate::bot_preamble::BotEvent {
                    source: "kingscode".to_string(),
                    kind: kind.to_string(),
                    subject: event
                        .thread_id
                        .as_ref()
                        .map(|thread_id| format!("thread:{thread_id}")),
                    facts,
                    untrusted: event.thread_title.clone(),
                };
                let request = crate::bot_runner::BotRunRequest {
                    bot_id: bot_id.clone(),
                    prompt: prompt.clone(),
                    runs_in: *runs_in,
                    results_to: *results_to,
                    automation_id: Some(automation.id.clone()),
                    event: Some(bot_event),
                };
                // The run is recorded before this returns, so the bot's turn never holds up
                // the engine or the events behind this one.
                match crate::bot_runner::start_bot_run(state, request).await {
                    Ok(run) => {
                        detail.push(format!("woke bot {bot_id} (run {})", run.id));
                        Ok(())
                    }
                    Err(message) => Err(format!("run_bot failed: {message}")),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingscode_protocol::{AutomationCondition, AutomationTrigger};

    fn automation(trigger: AutomationTrigger, conditions: Vec<AutomationCondition>) -> Automation {
        Automation {
            id: "a1".to_string(),
            project_id: None,
            name: "A".to_string(),
            enabled: true,
            trigger,
            conditions,
            actions: vec![],
            max_iterations: None,
            consecutive_failures: 0,
            disabled_reason: None,
            run_count: 0,
            created_at: "2024-01-01T00:00:00Z".to_string(),
            updated_at: "2024-01-01T00:00:00Z".to_string(),
        }
    }

    fn event(kind: TriggerKind, detail: Option<&str>) -> TriggerEvent {
        TriggerEvent {
            key: "turn_ended:t1:r1".to_string(),
            kind,
            thread_id: Some("t1".to_string()),
            project_id: Some("p1".to_string()),
            thread_title: Some("Fix the Login bug".to_string()),
            agent_id: Some("claude-code".to_string()),
            detail: detail.map(str::to_string),
        }
    }

    #[test]
    fn a_trigger_matches_its_kind_and_filter() {
        let any = automation(AutomationTrigger::TurnEnded { outcome: None }, vec![]);
        assert!(matches(
            &any,
            &event(TriggerKind::TurnEnded, Some("failed"))
        ));
        assert!(!matches(
            &any,
            &event(TriggerKind::ThreadStatus, Some("settled"))
        ));

        let failed = automation(
            AutomationTrigger::TurnEnded {
                outcome: Some("failed".to_string()),
            },
            vec![],
        );
        assert!(matches(
            &failed,
            &event(TriggerKind::TurnEnded, Some("failed"))
        ));
        assert!(!matches(
            &failed,
            &event(TriggerKind::TurnEnded, Some("completed"))
        ));
    }

    #[test]
    fn conditions_narrow_the_event() {
        let rule = automation(
            AutomationTrigger::TurnEnded { outcome: None },
            vec![
                AutomationCondition::ProjectIs {
                    project_id: "p1".to_string(),
                },
                AutomationCondition::ThreadTitleContains {
                    text: "login".to_string(),
                },
                AutomationCondition::AgentIs {
                    agent_id: "claude-code".to_string(),
                },
                AutomationCondition::DetailContains {
                    text: "FAIL".to_string(),
                },
            ],
        );
        assert!(matches(
            &rule,
            &event(TriggerKind::TurnEnded, Some("failed"))
        ));
        assert!(!matches(
            &rule,
            &event(TriggerKind::TurnEnded, Some("completed"))
        ));
        let other_project = TriggerEvent {
            project_id: Some("p2".to_string()),
            ..event(TriggerKind::TurnEnded, Some("failed"))
        };
        assert!(!matches(&rule, &other_project));
    }

    #[test]
    fn a_project_automation_ignores_other_projects() {
        let mut scoped = automation(AutomationTrigger::TurnEnded { outcome: None }, vec![]);
        scoped.project_id = Some("p1".to_string());
        assert!(matches(&scoped, &event(TriggerKind::TurnEnded, None)));
        let elsewhere = TriggerEvent {
            project_id: Some("p2".to_string()),
            ..event(TriggerKind::TurnEnded, None)
        };
        assert!(!matches(&scoped, &elsewhere));
    }

    #[test]
    fn a_disabled_automation_never_matches() {
        let mut off = automation(AutomationTrigger::TurnEnded { outcome: None }, vec![]);
        off.enabled = false;
        assert!(!matches(&off, &event(TriggerKind::TurnEnded, None)));
        let mut stopped = automation(AutomationTrigger::TurnEnded { outcome: None }, vec![]);
        stopped.disabled_reason = Some("failures".to_string());
        assert!(!matches(&stopped, &event(TriggerKind::TurnEnded, None)));
    }

    #[test]
    fn settled_events_match_the_default_thread_status_trigger() {
        let rule = automation(AutomationTrigger::ThreadStatus { status: None }, vec![]);
        assert!(matches(
            &rule,
            &event(TriggerKind::ThreadStatus, Some("settled"))
        ));
        assert!(!matches(
            &rule,
            &event(TriggerKind::ThreadStatus, Some("active"))
        ));
        let any = automation(
            AutomationTrigger::ThreadStatus {
                status: Some("any".to_string()),
            },
            vec![],
        );
        assert!(matches(
            &any,
            &event(TriggerKind::ThreadStatus, Some("active"))
        ));
    }
}
