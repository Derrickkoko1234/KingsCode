//! The `scheduledTasks.*`, `automations.*`, and `workflows.*` RPC handlers.
//!
//! Every mutation re-reads the saved row and publishes it on the automation hub, so live
//! subscribers see the change without polling. Streams send their snapshot first, then changes.

use std::sync::Arc;

use kingscode_protocol::{
    Automation, AutomationDeleteInput, AutomationDeleteResult, AutomationListInput,
    AutomationListResult, AutomationListRunsInput, AutomationListRunsResult,
    AutomationMutationResult, AutomationRun, AutomationRunNowInput, AutomationRunNowResult,
    AutomationSetEnabledInput, AutomationUpsertInput, RpcError, ScheduledTaskDeleteInput,
    ScheduledTaskDeleteResult, ScheduledTaskListInput, ScheduledTaskListResult,
    ScheduledTaskListWebhookDeliveriesInput, ScheduledTaskListWebhookDeliveriesResult,
    ScheduledTaskMutationResult, ScheduledTaskRunNowInput, ScheduledTaskRunNowResult,
    ScheduledTaskSchedule, ScheduledTaskSetEnabledInput, ScheduledTaskUpsertInput,
    ScheduledTaskUpsertSchedule, TaskThreadMode, WorkflowAnswerInput,
    WorkflowDefinitionDeleteInput, WorkflowDefinitionGetInput, WorkflowDefinitionSaveInput,
    WorkflowRunCancelInput, WorkflowRunGetInput, WorkflowRunResumeInput, WorkflowRunsAbout,
    WorkflowRunsAboutInput, WorkflowRunsSubscribeInput,
};
use serde::Serialize;
use serde_json::Value;
use sha2::Digest;
use tokio::sync::mpsc;

use crate::DaemonState;
use crate::automation_hub::HubEvent;
use crate::ws::{WsOutbound, map_core_error};

fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|err| RpcError {
        code: "invalid_params".to_string(),
        message: format!("Invalid RPC params: {err}"),
    })
}

fn serialize<T: Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|err| RpcError {
        code: "internal_error".to_string(),
        message: format!("Failed to serialize RPC result: {err}"),
    })
}

fn internal(message: impl Into<String>) -> RpcError {
    RpcError {
        code: "internal_error".to_string(),
        message: message.into(),
    }
}

/// Whether `method` is one of this module's.
pub fn handles(method: &str) -> bool {
    method.starts_with("scheduledTasks.")
        || method.starts_with("automations.")
        || method.starts_with("workflows.")
}

/// Dispatches one RPC. `reply_tx`/`req_seq` are for the streaming methods.
/// The topics this module's streams push on. Each payload is a whole fresh snapshot, so a
/// client never has to re-request after a change.
pub const TOPIC_SCHEDULED_TASKS: &str = "scheduledTasks";
pub const TOPIC_AUTOMATIONS: &str = "automations";
pub const TOPIC_WORKFLOWS: &str = "workflows";
pub const TOPIC_WORKFLOW_COUNTS: &str = "workflowCounts";

/// Forwards a fresh snapshot on `topic` after each hub event `wants` accepts (and after a
/// lagged receiver, which may have missed one). Held in the connection's per-topic slot, so a
/// repeat subscription to the same topic replaces this one and other topics are untouched.
pub(crate) fn spawn_topic_forwarder<F, Fut>(
    state: &Arc<DaemonState>,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    subs: &crate::ws::ConnectionSubscriptions,
    req_seq: u64,
    topic: &'static str,
    wants: fn(&HubEvent) -> bool,
    snapshot: F,
) where
    F: Fn(Arc<DaemonState>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Option<Value>> + Send,
{
    let Some(tx) = reply_tx.upgrade() else {
        return;
    };
    let weak = Arc::downgrade(state);
    let mut rx = state.automation_hub.subscribe();
    let handle = tokio::spawn(async move {
        loop {
            let send = match rx.recv().await {
                Ok(event) => wants(&event),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            if !send {
                continue;
            }
            let Some(state) = weak.upgrade() else {
                break;
            };
            let Some(payload) = snapshot(state).await else {
                continue;
            };
            let frame = kingscode_protocol::ServerFrame::TopicEvent {
                topic: topic.to_string(),
                payload,
            };
            if tx.send(WsOutbound::text(frame)).await.is_err() {
                break;
            }
        }
    });
    subs.set_topic_task(topic, handle, req_seq);
}

/// Every scheduled task, with the zone fixed-time schedules use.
async fn scheduled_task_snapshot(
    state: &Arc<DaemonState>,
) -> Result<ScheduledTaskListResult, RpcError> {
    match state.store.list_scheduled_tasks().await {
        Ok(records) => Ok(ScheduledTaskListResult {
            // A bot's schedules belong to the bot's page, not the normal Scheduled Tasks list.
            tasks: records
                .into_iter()
                .filter(|record| record.bot_id.is_none())
                .map(|record| record.task)
                .collect(),
            time_zone: Some(crate::scheduler::system_time_zone_name()),
        }),
        Err(err) => Err(map_core_error(err)),
    }
}

/// Every automation (for a project, or all) with recent runs.
async fn automation_snapshot(
    state: &Arc<DaemonState>,
    project_id: Option<&str>,
) -> Result<AutomationListResult, RpcError> {
    match automation_list(state, project_id).await {
        Ok((automations, runs)) => Ok(AutomationListResult { automations, runs }),
        Err(err) => Err(err),
    }
}

pub(crate) async fn dispatch(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    req_seq: u64,
    subs: &crate::ws::ConnectionSubscriptions,
) -> Result<Value, RpcError> {
    match method {
        // ---- Scheduled tasks ---------------------------------------------------------------
        "scheduledTasks.subscribe" => {
            if !params.is_null() {
                let _parsed: ScheduledTaskListInput = match parse(params) {
                    Ok(parsed) => parsed,
                    Err(err) => return Err(err),
                };
            }
            let snapshot = match scheduled_task_snapshot(state).await {
                Ok(snapshot) => snapshot,
                Err(err) => return Err(err),
            };
            spawn_topic_forwarder(
                state,
                reply_tx,
                subs,
                req_seq,
                TOPIC_SCHEDULED_TASKS,
                |event| {
                    matches!(
                        event,
                        HubEvent::ScheduledTaskChanged(_) | HubEvent::ScheduledTaskRemoved(_)
                    )
                },
                |state| async move {
                    match scheduled_task_snapshot(&state).await {
                        Ok(snapshot) => serde_json::to_value(snapshot).ok(),
                        Err(_) => None,
                    }
                },
            );
            serialize(snapshot)
        }
        "scheduledTasks.upsert" => {
            let input: ScheduledTaskUpsertInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            match save_scheduled_task(state, input).await {
                Ok(task) => {
                    crate::automation_hub::publish_task(&state.automation_hub, &task);
                    serialize(ScheduledTaskMutationResult { task })
                }
                Err(err) => Err(err),
            }
        }
        "scheduledTasks.setEnabled" => {
            let input: ScheduledTaskSetEnabledInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            let next = if input.enabled {
                match state.store.get_scheduled_task(&input.id).await {
                    Ok(record) => crate::scheduler::initial_next_run_ms(
                        &record.schedule,
                        crate::now_ms(),
                        &record.task.id,
                        crate::scheduler::SchedulerTiming::default().spread_ms,
                    ),
                    Err(err) => return Err(map_core_error(err)),
                }
            } else {
                None
            };
            match state
                .store
                .set_scheduled_task_enabled(&input.id, input.enabled, next)
                .await
            {
                Ok(record) => {
                    crate::automation_hub::publish_task(&state.automation_hub, &record.task);
                    serialize(ScheduledTaskMutationResult { task: record.task })
                }
                Err(err) => Err(map_core_error(err)),
            }
        }
        "scheduledTasks.delete" => {
            let input: ScheduledTaskDeleteInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            match state.store.delete_scheduled_task(&input.id).await {
                Ok(()) => {
                    state
                        .automation_hub
                        .publish(HubEvent::ScheduledTaskRemoved(input.id.clone()));
                    serialize(ScheduledTaskDeleteResult { id: input.id })
                }
                Err(err) => Err(map_core_error(err)),
            }
        }
        "scheduledTasks.runNow" => {
            let input: ScheduledTaskRunNowInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            match run_task_now(state, &input.id).await {
                Ok(task) => serialize(ScheduledTaskRunNowResult { task }),
                Err(err) => Err(err),
            }
        }
        "scheduledTasks.rotateWebhookToken" => {
            let input: kingscode_protocol::ScheduledTaskRotateWebhookTokenInput =
                match parse(params) {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
            match crate::webhooks::rotate_token(state, &input.id).await {
                Ok(task) => serialize(ScheduledTaskMutationResult { task }),
                Err(err) => Err(err),
            }
        }
        "scheduledTasks.listWebhookDeliveries" => {
            let input: ScheduledTaskListWebhookDeliveriesInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            match state.store.list_webhook_deliveries(&input.id, 50).await {
                Ok(deliveries) => {
                    serialize(ScheduledTaskListWebhookDeliveriesResult { deliveries })
                }
                Err(err) => Err(map_core_error(err)),
            }
        }
        "scheduledTasks.getWebhookDelivery" => {
            let input: kingscode_protocol::ScheduledTaskGetWebhookDeliveryInput =
                match parse(params) {
                    Ok(value) => value,
                    Err(err) => return Err(err),
                };
            match state
                .store
                .get_webhook_delivery(&input.id, &input.delivery_id)
                .await
            {
                Ok(delivery) => {
                    serialize(kingscode_protocol::ScheduledTaskGetWebhookDeliveryResult {
                        delivery,
                    })
                }
                Err(err) => Err(map_core_error(err)),
            }
        }

        // ---- Automations -------------------------------------------------------------------
        "automations.subscribe" => {
            let input: AutomationListInput = if params.is_null() {
                AutomationListInput::default()
            } else {
                match parse(params) {
                    Ok(input) => input,
                    Err(err) => return Err(err),
                }
            };
            let project_id = input.project_id;
            let snapshot = match automation_snapshot(state, project_id.as_deref()).await {
                Ok(snapshot) => snapshot,
                Err(err) => return Err(err),
            };
            spawn_topic_forwarder(
                state,
                reply_tx,
                subs,
                req_seq,
                TOPIC_AUTOMATIONS,
                |event| {
                    matches!(
                        event,
                        HubEvent::AutomationChanged(_)
                            | HubEvent::AutomationRemoved(_)
                            | HubEvent::AutomationRunChanged(_)
                    )
                },
                move |state| {
                    let project_id = project_id.clone();
                    async move {
                        match automation_snapshot(&state, project_id.as_deref()).await {
                            Ok(snapshot) => serde_json::to_value(snapshot).ok(),
                            Err(_) => None,
                        }
                    }
                },
            );
            serialize(snapshot)
        }
        "automations.upsert" => {
            let input: AutomationUpsertInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            match save_automation(state, input).await {
                Ok(automation) => serialize(AutomationMutationResult { automation }),
                Err(err) => Err(err),
            }
        }
        "automations.setEnabled" => {
            let input: AutomationSetEnabledInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            match state
                .store
                .set_automation_enabled(&input.id, input.enabled)
                .await
            {
                Ok(record) => {
                    if input.enabled {
                        state.automation_hub.reset_runs(&input.id);
                    }
                    crate::automation_hub::publish_automation(
                        &state.automation_hub,
                        &record.automation,
                        None,
                    );
                    serialize(AutomationMutationResult {
                        automation: record.automation,
                    })
                }
                Err(err) => Err(map_core_error(err)),
            }
        }
        "automations.delete" => {
            let input: AutomationDeleteInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            match state.store.delete_automation(&input.id).await {
                Ok(()) => {
                    state.automation_hub.reset_runs(&input.id);
                    state
                        .automation_hub
                        .publish(HubEvent::AutomationRemoved(input.id.clone()));
                    serialize(AutomationDeleteResult { id: input.id })
                }
                Err(err) => Err(map_core_error(err)),
            }
        }
        "automations.runNow" => {
            let input: AutomationRunNowInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            match run_automation_now(state, input).await {
                Ok(run) => serialize(AutomationRunNowResult { run }),
                Err(err) => Err(err),
            }
        }
        "automations.listRuns" => {
            let input: AutomationListRunsInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            let limit = match input.limit {
                Some(limit) => i64::from(limit.min(500)),
                None => 50,
            };
            match state
                .store
                .list_automation_runs(Some(&input.automation_id), limit)
                .await
            {
                Ok(runs) => serialize(AutomationListRunsResult { runs }),
                Err(err) => Err(map_core_error(err)),
            }
        }

        // ---- Workflows ---------------------------------------------------------------------
        "workflows.subscribe" => {
            if !params.is_null() {
                let _input: WorkflowRunsSubscribeInput = match parse(params) {
                    Ok(input) => input,
                    Err(err) => return Err(err),
                };
            }
            let snapshot = match workflow_snapshot(state).await {
                Ok(snapshot) => snapshot,
                Err(err) => return Err(err),
            };
            spawn_topic_forwarder(
                state,
                reply_tx,
                subs,
                req_seq,
                TOPIC_WORKFLOWS,
                |event| {
                    matches!(
                        event,
                        HubEvent::WorkflowRunsChanged | HubEvent::WorkflowQuestionsChanged
                    )
                },
                |state| async move {
                    match workflow_snapshot(&state).await {
                        Ok(snapshot) => serde_json::to_value(snapshot).ok(),
                        Err(_) => None,
                    }
                },
            );
            serialize(snapshot)
        }
        "workflows.counts" => {
            let counts = match state.store.workflow_run_counts().await {
                Ok(counts) => counts,
                Err(err) => return Err(map_core_error(err)),
            };
            state.automation_hub.set_counts(counts.clone());
            spawn_topic_forwarder(
                state,
                reply_tx,
                subs,
                req_seq,
                TOPIC_WORKFLOW_COUNTS,
                |event| {
                    matches!(
                        event,
                        HubEvent::WorkflowRunsChanged | HubEvent::WorkflowQuestionsChanged
                    )
                },
                |state| async move {
                    match state.store.workflow_run_counts().await {
                        Ok(counts) => serde_json::to_value(counts).ok(),
                        Err(_) => None,
                    }
                },
            );
            serialize(counts)
        }
        "workflows.get" => {
            let input: WorkflowRunGetInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            let Some(workflows) = state
                .services
                .get()
                .map(|services| services.workflows.clone_ref())
            else {
                return Err(internal("the daemon is shutting down"));
            };
            match workflows.detail(&input.run_id).await {
                Ok(detail) => serialize(detail),
                Err(err) => Err(internal(err)),
            }
        }
        "workflows.about" => {
            let _input: WorkflowRunsAboutInput = if params.is_null() {
                WorkflowRunsAboutInput::default()
            } else {
                match parse(params) {
                    Ok(input) => input,
                    Err(err) => return Err(err),
                }
            };
            let questions = match state.store.open_workflow_questions().await {
                Ok(questions) => questions,
                Err(err) => return Err(map_core_error(err)),
            };
            let runs = match state.store.list_workflow_runs(200).await {
                Ok(runs) => runs,
                Err(err) => return Err(map_core_error(err)),
            };
            serialize(WorkflowRunsAbout { runs, questions })
        }
        "workflows.answer" => {
            let input: WorkflowAnswerInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            let service = match workflow_service(state) {
                Ok(service) => service,
                Err(err) => return Err(err),
            };
            match service.answer(&input).await {
                Ok(_) => serialize(serde_json::Value::Null),
                Err(err) => Err(internal(err)),
            }
        }
        "workflows.resume" => {
            let input: WorkflowRunResumeInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            let service = match workflow_service(state) {
                Ok(service) => service,
                Err(err) => return Err(err),
            };
            match service.resume(&input.run_id).await {
                Ok(_) => serialize(serde_json::Value::Null),
                Err(err) => Err(internal(err)),
            }
        }
        "workflows.cancel" => {
            let input: WorkflowRunCancelInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            let service = match workflow_service(state) {
                Ok(service) => service,
                Err(err) => return Err(err),
            };
            match service.cancel(&input).await {
                Ok(_) => serialize(serde_json::Value::Null),
                Err(err) => Err(internal(err)),
            }
        }
        "workflows.getDefinition" => {
            let _input: WorkflowDefinitionGetInput = if params.is_null() {
                WorkflowDefinitionGetInput {}
            } else {
                match parse(params) {
                    Ok(input) => input,
                    Err(err) => return Err(err),
                }
            };
            match workflow_service(state) {
                Ok(service) => serialize(service.definition_files()),
                Err(err) => Err(err),
            }
        }
        "workflows.saveDefinition" => {
            let input: WorkflowDefinitionSaveInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            let service = match workflow_service(state) {
                Ok(service) => service,
                Err(err) => return Err(err),
            };
            match service.save_definition(&input.name, &input.source) {
                Ok(result) => serialize(result),
                Err(err) => Err(internal(err)),
            }
        }
        "workflows.deleteDefinition" => {
            let input: WorkflowDefinitionDeleteInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            let service = match workflow_service(state) {
                Ok(service) => service,
                Err(err) => return Err(err),
            };
            match service.delete_definition(&input.name) {
                Ok(result) => serialize(result),
                Err(err) => Err(internal(err)),
            }
        }
        "workflows.start" => {
            let input: WorkflowStartInput = match parse(params) {
                Ok(value) => value,
                Err(err) => return Err(err),
            };
            let service = match workflow_service(state) {
                Ok(service) => service,
                Err(err) => return Err(err),
            };
            match service
                .start(
                    &input.workflow,
                    match input.input {
                        Some(value) => value,
                        None => Value::Null,
                    },
                    None,
                    input.title,
                )
                .await
            {
                Ok(run_id) => match state.store.get_workflow_run(&run_id).await {
                    Ok(run) => serialize(run),
                    Err(err) => Err(map_core_error(err)),
                },
                Err(err) => Err(internal(err)),
            }
        }
        "workflows.listDefinitions" => match workflow_service(state) {
            Ok(service) => serialize(service.summaries()),
            Err(err) => Err(err),
        },
        other => Err(internal(format!("no scheduled task handler for {other}"))),
    }
}

/// The optional input of `workflows.start`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowStartInput {
    workflow: String,
    #[serde(default)]
    input: Option<Value>,
    #[serde(default)]
    title: Option<String>,
}

fn workflow_service(
    state: &Arc<DaemonState>,
) -> Result<crate::workflows::WorkflowService, RpcError> {
    match state.services.get() {
        Some(services) => Ok(services.workflows.clone_ref()),
        None => Err(internal("workflows are not available")),
    }
}

/// The runtime schedule for a saved task schedule. For a webhook, `existing` is the stored
/// schedule: filters and dedupe settings the save omits are kept, and `signature` is the
/// already-parsed signature (the secret is stored apart from the schedule).
pub(crate) fn runtime_schedule(
    schedule: &ScheduledTaskUpsertSchedule,
    existing: Option<&ScheduledTaskSchedule>,
    signature: Option<kingscode_protocol::ScheduledTaskWebhookSignature>,
) -> ScheduledTaskSchedule {
    match schedule {
        ScheduledTaskUpsertSchedule::Interval { every_ms } => ScheduledTaskSchedule::Interval {
            every_ms: *every_ms,
        },
        ScheduledTaskUpsertSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => ScheduledTaskSchedule::FixedTime {
            time_of_day: time_of_day.clone(),
            weekdays: weekdays.clone(),
        },
        ScheduledTaskUpsertSchedule::Once { run_at } => ScheduledTaskSchedule::Once {
            run_at: run_at.clone(),
        },
        ScheduledTaskUpsertSchedule::Webhook {
            max_delivery_age_minutes,
            dedupe,
            filters,
            ..
        } => {
            let (kept_dedupe, kept_filters) = match existing {
                Some(ScheduledTaskSchedule::Webhook {
                    dedupe, filters, ..
                }) => (dedupe.clone(), filters.clone()),
                _ => (None, None),
            };
            ScheduledTaskSchedule::Webhook {
                signature,
                max_delivery_age_minutes: max_delivery_age_minutes.as_ref().and_then(Value::as_i64),
                dedupe: match dedupe {
                    Some(value) if !value.is_null() => Some(value.clone()),
                    _ => kept_dedupe,
                },
                // Omitted keeps the stored filters; an empty list clears them.
                filters: match filters {
                    Some(Value::Array(items)) if items.is_empty() => None,
                    Some(value) if !value.is_null() => Some(value.clone()),
                    _ => kept_filters,
                },
            }
        }
    }
}

/// Checks a schedule can ever fire, so a bad one is refused rather than saved with no next run.
pub(crate) fn validate_schedule(schedule: &ScheduledTaskUpsertSchedule) -> Result<(), String> {
    match schedule {
        ScheduledTaskUpsertSchedule::Interval { every_ms } if *every_ms < 60_000 => {
            Err("A scheduled task runs at most once a minute.".to_string())
        }
        ScheduledTaskUpsertSchedule::Once { run_at }
            if kingscode_core::automation::ms_from_iso(run_at).is_none() =>
        {
            Err("A one-time schedule needs an ISO date and time with an offset.".to_string())
        }
        ScheduledTaskUpsertSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => {
            if crate::scheduler::next_fixed_time_ms(time_of_day, &[], 0).is_none() {
                return Err("A daily schedule needs a time of day as HH:MM.".to_string());
            }
            if weekdays.iter().any(|day| *day > 6) {
                return Err("Weekdays run from 0 (Sunday) to 6 (Saturday).".to_string());
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Refuses triggers the engine has no event source for, so an automation is never saved that
/// can never run.
fn validate_trigger(trigger: &kingscode_protocol::AutomationTrigger) -> Result<(), String> {
    use kingscode_protocol::AutomationTrigger;
    match trigger {
        AutomationTrigger::ThreadStatus { status } => match status.as_deref() {
            None | Some("settled") | Some("any") => Ok(()),
            Some(other) => Err(format!(
                "Thread status triggers support \"settled\" or \"any\", not \"{other}\"."
            )),
        },
        AutomationTrigger::TurnEnded { outcome } => match outcome.as_deref() {
            None | Some("completed") | Some("failed") | Some("interrupted") => Ok(()),
            Some(other) => Err(format!(
                "A turn ends as completed, failed, or interrupted, not \"{other}\"."
            )),
        },
        AutomationTrigger::PullRequestState { state } => match state.as_deref() {
            None | Some("merged") | Some("closed") | Some("open") | Some("any") => Ok(()),
            Some(other) => Err(format!(
                "A pull request is open, merged, or closed, not \"{other}\"."
            )),
        },
        AutomationTrigger::Manual | AutomationTrigger::ScheduledTaskRan { .. } => Ok(()),
    }
}

/// Validates and saves one task, then returns it.
pub(crate) async fn save_scheduled_task(
    state: &Arc<DaemonState>,
    input: ScheduledTaskUpsertInput,
) -> Result<kingscode_protocol::ScheduledTask, RpcError> {
    if input.title.trim().is_empty() {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "A scheduled task needs a title.".to_string(),
        });
    }
    if input.prompt.trim().is_empty() {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "A scheduled task needs a prompt.".to_string(),
        });
    }
    if let Err(message) = validate_schedule(&input.schedule) {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message,
        });
    }
    if let Err(err) = state.store.get_project(&input.project_id).await {
        return Err(map_core_error(err));
    }
    let existing = match input.id.as_deref() {
        Some(id) => match state.store.get_scheduled_task(id).await {
            Ok(record) => Some(record),
            Err(err) if input.require_existing == Some(true) => return Err(map_core_error(err)),
            Err(_) => None,
        },
        None => None,
    };
    // A webhook's signature: the schedule keeps its header/encoding/prefix, the secret is
    // stored apart. A signed webhook needs a secret, given now or saved before.
    let signature_change = match &input.schedule {
        ScheduledTaskUpsertSchedule::Webhook { signature, .. } => {
            match crate::webhooks::signature_change(signature.as_ref()) {
                Ok(change) => Some(change),
                Err(message) => {
                    return Err(RpcError {
                        code: "invalid_params".to_string(),
                        message,
                    });
                }
            }
        }
        _ => None,
    };
    if let Some(change) = &signature_change
        && change.signature.is_some()
        && change.secret.is_none()
        && existing
            .as_ref()
            .is_none_or(|record| record.webhook_secret.is_none())
    {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "A signed webhook needs a secret.".to_string(),
        });
    }
    let (signature, secret_change) = match signature_change {
        Some(change) => (change.signature, change.secret),
        None => (None, None),
    };
    let schedule = runtime_schedule(
        &input.schedule,
        existing.as_ref().map(|record| &record.schedule),
        signature,
    );
    let thread_mode = match input.thread_mode {
        Some(mode) => mode,
        None => {
            if input.thread_id.is_some() {
                TaskThreadMode::Continue
            } else {
                TaskThreadMode::NewThread
            }
        }
    };
    let thread_id = match (input.unbind_thread, input.thread_id) {
        (Some(true), _) => None,
        (_, Some(thread_id)) => Some(thread_id),
        (_, None) => existing
            .as_ref()
            .and_then(|record| record.task.thread_id.clone()),
    };
    let id = match input.id.clone() {
        Some(id) => id,
        None => uuid::Uuid::new_v4().to_string(),
    };
    // An edit that keeps the schedule and leaves the task on keeps its next run, so renaming a
    // task or changing its prompt does not restart its cadence.
    let kept_next = match &existing {
        Some(record) if record.task.enabled && input.enabled && record.schedule == schedule => {
            record.next_run_at_ms
        }
        _ => None,
    };
    let next = match (input.enabled, kept_next) {
        (false, _) => None,
        (true, Some(kept)) => Some(kept),
        (true, None) => crate::scheduler::initial_next_run_ms(
            &schedule,
            crate::now_ms(),
            &id,
            crate::scheduler::SchedulerTiming::default().spread_ms,
        ),
    };
    let workspace_strategy = match input.workspace_strategy.clone() {
        Some(strategy) if strategy.is_object() => strategy,
        _ => match &existing {
            Some(record) => record.workspace_strategy.clone(),
            None => serde_json::json!({ "type": "root" }),
        },
    };
    match state
        .store
        .upsert_scheduled_task(
            Some(&id),
            &input.project_id,
            input.title.trim(),
            input.prompt.trim(),
            input.enabled,
            &schedule,
            thread_id.as_deref(),
            thread_mode,
            &workspace_strategy,
            &input.model_selection,
            input.runtime_mode,
            input.interaction_mode,
            match input.created_by.as_deref() {
                Some(by) => by,
                None => "user",
            },
            match input.creation_source.as_deref() {
                Some(source) => source,
                None => "web",
            },
            next,
            None,
            None,
            None,
        )
        .await
    {
        Ok(record) => crate::webhooks::sync_after_save(state, &record.task.id, secret_change).await,
        Err(err) => Err(map_core_error(err)),
    }
}

/// Runs a task once now, as an extra run: its schedule is untouched, and it works on a
/// disabled, webhook, or finished one-time task too. Refused while a run of the task is going.
pub(crate) async fn run_task_now(
    state: &Arc<DaemonState>,
    id: &str,
) -> Result<kingscode_protocol::ScheduledTask, RpcError> {
    let claim = match state.store.claim_manual_scheduled_task_run(id).await {
        Ok(Some(claim)) => claim,
        Ok(None) => {
            return Err(RpcError {
                code: "invalid_state".to_string(),
                message: "The task is already running.".to_string(),
            });
        }
        Err(err) => return Err(map_core_error(err)),
    };
    let daemon = Arc::clone(state);
    tokio::spawn(async move {
        crate::scheduler::run_claimed_task(daemon, claim).await;
    });
    match state.store.get_scheduled_task(id).await {
        Ok(record) => Ok(record.task),
        Err(err) => Err(map_core_error(err)),
    }
}

/// Every automation (for a project, or all) and its recent runs.
async fn automation_list(
    state: &Arc<DaemonState>,
    project_id: Option<&str>,
) -> Result<(Vec<Automation>, Vec<AutomationRun>), RpcError> {
    let records = match state.store.list_automations(project_id).await {
        Ok(records) => records,
        Err(err) => return Err(map_core_error(err)),
    };
    let runs = match state.store.list_automation_runs(None, 200).await {
        Ok(runs) => runs,
        Err(err) => return Err(map_core_error(err)),
    };
    Ok((
        records
            .into_iter()
            // A bot's event triggers belong to the bot's page, not Settings → Automations.
            .filter(|record| record.bot_id.is_none())
            .map(|record| record.automation)
            .collect(),
        runs,
    ))
}

/// Validates and saves one automation, then returns it.
pub(crate) async fn save_automation(
    state: &Arc<DaemonState>,
    input: AutomationUpsertInput,
) -> Result<Automation, RpcError> {
    if input.name.trim().is_empty() {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "An automation needs a name.".to_string(),
        });
    }
    if input.actions.is_empty() {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "An automation needs at least one action.".to_string(),
        });
    }
    if let Err(message) = validate_trigger(&input.trigger) {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message,
        });
    }
    for action in &input.actions {
        if let kingscode_protocol::AutomationAction::CreateScheduledTask { schedule, .. } = action
            && let Err(message) = validate_schedule(schedule)
        {
            return Err(RpcError {
                code: "invalid_params".to_string(),
                message,
            });
        }
    }
    if let Some(project_id) = input.project_id.as_deref()
        && let Err(err) = state.store.get_project(project_id).await
    {
        return Err(map_core_error(err));
    }
    match state
        .store
        .upsert_automation(
            input.id.as_deref(),
            input.project_id.as_deref(),
            input.name.trim(),
            input.enabled,
            &input.trigger,
            &input.conditions,
            &input.actions,
            input.max_iterations,
        )
        .await
    {
        Ok(record) => {
            crate::automation_hub::publish_automation(
                &state.automation_hub,
                &record.automation,
                None,
            );
            Ok(record.automation)
        }
        Err(err) => Err(map_core_error(err)),
    }
}

/// Runs one automation now against `thread_id`, recording the run.
pub(crate) async fn run_automation_now(
    state: &Arc<DaemonState>,
    input: AutomationRunNowInput,
) -> Result<AutomationRun, RpcError> {
    let record = match state.store.get_automation(&input.id).await {
        Ok(record) => record,
        Err(err) => return Err(map_core_error(err)),
    };
    let (thread_id, project_id, thread_title, agent_id) = match input.thread_id.as_deref() {
        Some(thread_id) => match state.store.get_thread(thread_id).await {
            Ok(thread) => (
                Some(thread.id),
                Some(thread.project_id),
                Some(thread.title),
                Some(thread.provider_agent_id),
            ),
            Err(err) => return Err(map_core_error(err)),
        },
        None => (None, record.automation.project_id.clone(), None, None),
    };
    let event = crate::automation_hub::TriggerEvent {
        key: format!("manual:{}:{}", record.automation.id, uuid::Uuid::new_v4()),
        kind: crate::automation_hub::TriggerKind::Manual,
        thread_id,
        project_id,
        thread_title,
        agent_id,
        detail: Some("manual".to_string()),
    };
    let engine = crate::automation_engine::AutomationEngine::new(Arc::downgrade(state));
    match engine.run_manually(&record, &event).await {
        Ok(Some(run)) => Ok(run),
        Ok(None) => Err(RpcError {
            code: "invalid_state".to_string(),
            message: "The automation did not run: it reached its run limit.".to_string(),
        }),
        Err(err) => Err(internal(err)),
    }
}

/// The whole workflows list, its open questions, and the definitions state.
async fn workflow_snapshot(
    state: &Arc<DaemonState>,
) -> Result<kingscode_protocol::WorkflowRunsSnapshot, RpcError> {
    let runs = match state.store.list_workflow_runs(200).await {
        Ok(runs) => runs,
        Err(err) => return Err(map_core_error(err)),
    };
    let questions = match state.store.open_workflow_questions().await {
        Ok(questions) => questions,
        Err(err) => return Err(map_core_error(err)),
    };
    let workflows = match state.services.get() {
        Some(services) => services.workflows.summaries(),
        None => Vec::new(),
    };
    Ok(kingscode_protocol::WorkflowRunsSnapshot {
        workflows,
        runs,
        questions,
        definition: None,
    })
}

/// The sha256 hex of a webhook token, which is what the database stores.
pub fn webhook_token_hash(token: &str) -> String {
    let digest = sha2::Sha256::digest(token.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingscode_protocol::AutomationTrigger;

    #[test]
    fn schedules_that_can_never_fire_are_refused() {
        let bad_time = ScheduledTaskUpsertSchedule::FixedTime {
            time_of_day: "25:00".to_string(),
            weekdays: vec![],
        };
        assert!(validate_schedule(&bad_time).is_err());
        let bad_day = ScheduledTaskUpsertSchedule::FixedTime {
            time_of_day: "09:00".to_string(),
            weekdays: vec![7],
        };
        assert!(validate_schedule(&bad_day).is_err());
        let good = ScheduledTaskUpsertSchedule::FixedTime {
            time_of_day: "09:00".to_string(),
            weekdays: vec![1, 5],
        };
        assert!(validate_schedule(&good).is_ok());
        let fast = ScheduledTaskUpsertSchedule::Interval { every_ms: 1_000 };
        assert!(validate_schedule(&fast).is_err());
    }

    #[test]
    fn triggers_with_unknown_states_are_refused() {
        assert!(validate_trigger(&AutomationTrigger::PullRequestState { state: None }).is_ok());
        assert!(
            validate_trigger(&AutomationTrigger::PullRequestState {
                state: Some("reopened".to_string())
            })
            .is_err()
        );
        assert!(
            validate_trigger(&AutomationTrigger::ThreadStatus {
                status: Some("active".to_string())
            })
            .is_err()
        );
        assert!(validate_trigger(&AutomationTrigger::ThreadStatus { status: None }).is_ok());
        assert!(
            validate_trigger(&AutomationTrigger::TurnEnded {
                outcome: Some("failed".to_string())
            })
            .is_ok()
        );
    }
}
