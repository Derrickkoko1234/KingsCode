//! The loops that feed events to the automation engine: turn ends, thread settling, and pull
//! request state changes. Each event is turned into a `TriggerEvent` and handed to the engine, whose
//! per-event idempotency key keeps a repeated delivery from running an automation twice.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use kingscode_protocol::{DurableEvent, ThreadStatus};
use tokio::sync::broadcast::error::RecvError;

use crate::DaemonState;
use crate::automation_engine::AutomationEngine;

/// How recent a thread's settle must be to count as a settle event.
const SETTLE_FRESHNESS_MS: i64 = 10 * 60_000;

/// How often the pull request watcher looks, while some automation wants PR events.
const PR_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);

/// Threads untouched for longer than this are not watched for pull request changes.
const PR_THREAD_RECENCY_MS: i64 = 14 * 24 * 60 * 60_000;

/// Spawns the turn-end, thread-settle, and pull request watchers.
pub fn spawn_automation_event_loops(state: Arc<DaemonState>) {
    spawn_pull_request_watcher(Arc::clone(&state));
    let turn_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut ends = turn_state.store.bus().subscribe_turn_ends();
        loop {
            if turn_state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            match ends.recv().await {
                Ok(record) => {
                    let (outcome, turn_id) = match &record.event {
                        DurableEvent::TurnCompleted { turn_id, .. } => {
                            ("completed", turn_id.clone())
                        }
                        DurableEvent::TurnFailed { turn_id, .. } => ("failed", turn_id.clone()),
                        DurableEvent::TurnInterrupted { turn_id, .. } => {
                            ("interrupted", turn_id.clone())
                        }
                        _ => continue,
                    };
                    // Actions can take a while (a new thread may make a worktree), so run them off
                    // the watcher, which must keep up with the broadcast. Each event's
                    // idempotency key still keeps it from running an automation twice.
                    let engine = AutomationEngine::new(Arc::downgrade(&turn_state));
                    let thread_id = record.thread_id.clone();
                    tokio::spawn(async move {
                        engine.on_turn_ended(&thread_id, &turn_id, outcome).await;
                    });
                }
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(
                        missed,
                        "automation event watcher fell behind; events were dropped"
                    );
                    continue;
                }
                Err(RecvError::Closed) => return,
            }
        }
    });

    let settle_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut updates = settle_state.store.bus().subscribe_global();
        // The last settled anchor seen per thread, so one settle fires one event.
        let mut seen: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
        loop {
            if settle_state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            match updates.recv().await {
                Ok(item) => {
                    let DurableEvent::ThreadUpdated { thread } = item.event else {
                        continue;
                    };
                    let Some(organization) = thread.organization.as_deref() else {
                        continue;
                    };
                    let Some(settled_at_ms) = organization.settled_at_ms else {
                        continue;
                    };
                    if seen.get(&thread.id).copied() == Some(settled_at_ms) {
                        continue;
                    }
                    seen.insert(thread.id.clone(), settled_at_ms);
                    if thread.status == ThreadStatus::Running {
                        continue;
                    }
                    // An update to a thread that settled long ago (a rename, say) is not a
                    // settle event.
                    if crate::now_ms().saturating_sub(settled_at_ms) > SETTLE_FRESHNESS_MS {
                        continue;
                    }
                    let engine = AutomationEngine::new(Arc::downgrade(&settle_state));
                    let thread_id = thread.id.clone();
                    tokio::spawn(async move {
                        engine.on_thread_settled(&thread_id, settled_at_ms).await;
                    });
                }
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(
                        missed,
                        "automation event watcher fell behind; events were dropped"
                    );
                    continue;
                }
                Err(RecvError::Closed) => return,
            }
        }
    });
}

/// Whether any enabled automation reacts to pull request changes, so the watcher only runs
/// `gh` when something listens.
async fn wants_pull_request_events(state: &DaemonState) -> bool {
    match state.store.list_automations(None).await {
        Ok(automations) => automations.iter().any(|record| {
            record.automation.enabled
                && record.automation.disabled_reason.is_none()
                && matches!(
                    record.trigger,
                    kingscode_protocol::AutomationTrigger::PullRequestState { .. }
                )
        }),
        Err(_) => false,
    }
}

/// One folder whose pull request is watched, and the thread its events are about.
struct WatchedCheckout {
    cwd: std::path::PathBuf,
    /// Recent threads in this folder, newest first, with their branch.
    threads: Vec<(kingscode_protocol::Thread, Option<String>)>,
}

/// The folders of recent, unarchived threads: a worktree thread's own folder, or its project's
/// folder for a thread working there.
async fn watched_checkouts(state: &DaemonState, now_ms: i64) -> Vec<WatchedCheckout> {
    let threads = match state.store.list_threads(None, false).await {
        Ok(threads) => threads,
        Err(_) => return Vec::new(),
    };
    let projects = match state.store.list_projects().await {
        Ok(projects) => projects,
        Err(_) => return Vec::new(),
    };
    let mut by_cwd: std::collections::BTreeMap<
        std::path::PathBuf,
        Vec<kingscode_protocol::Thread>,
    > = std::collections::BTreeMap::new();
    for thread in threads {
        if now_ms.saturating_sub(thread.updated_at_ms) > PR_THREAD_RECENCY_MS {
            continue;
        }
        let cwd = match thread
            .worktree_path
            .as_deref()
            .filter(|path| !path.is_empty())
        {
            Some(path) => std::path::PathBuf::from(path),
            None => match projects
                .iter()
                .find(|project| project.id == thread.project_id)
            {
                Some(project) => std::path::PathBuf::from(&project.root_path),
                None => continue,
            },
        };
        by_cwd.entry(cwd).or_default().push(thread);
    }
    by_cwd
        .into_iter()
        .map(|(cwd, mut threads)| {
            threads.sort_by_key(|thread| std::cmp::Reverse(thread.updated_at_ms));
            WatchedCheckout {
                cwd,
                threads: threads
                    .into_iter()
                    .map(|thread| {
                        let branch = thread.branch.clone();
                        (thread, branch)
                    })
                    .collect(),
            }
        })
        .collect()
}

/// Watches the pull requests of recent threads' checkouts and fires an event when one opens,
/// merges, or closes. The first look at a checkout only records its state, so starting the app
/// never fires for pull requests that changed long ago; each event's idempotency key
/// (`pr_state:<thread>:<number>:<state>`) keeps a repeat from running an automation twice.
fn spawn_pull_request_watcher(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        // The last state seen per checkout: `None` inside means "no pull request".
        let mut seen: std::collections::HashMap<std::path::PathBuf, Option<(i64, String)>> =
            std::collections::HashMap::new();
        loop {
            tokio::time::sleep(PR_POLL_INTERVAL).await;
            if state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            if !wants_pull_request_events(&state).await {
                // Nothing listens; forget the states so a later rule starts from a fresh look.
                seen.clear();
                continue;
            }
            let env_map: std::collections::HashMap<String, String> =
                state.env_resolver.current_env().into_iter().collect();
            for checkout in watched_checkouts(&state, crate::now_ms()).await {
                let info = match kingscode_git::fetch_pr_status(
                    &state.git_runner,
                    &state.pr_status_cache,
                    &checkout.cwd,
                    &env_map,
                    false,
                )
                .await
                {
                    Ok(info) => info,
                    // No `gh`, no remote, not a repository: nothing to watch here.
                    Err(_) => continue,
                };
                let current = info.as_ref().map(|pr| (pr.number, pr.state.clone()));
                let previous = seen.insert(checkout.cwd.clone(), current.clone());
                let Some(previous) = previous else {
                    continue;
                };
                let Some(pr) = info else {
                    continue;
                };
                if previous == current {
                    continue;
                }
                // The thread on the PR's branch, else the folder's most recent thread.
                let thread = match checkout
                    .threads
                    .iter()
                    .find(|(_, branch)| branch.as_deref() == Some(pr.head_ref.as_str()))
                    .or_else(|| checkout.threads.first())
                {
                    Some((thread, _)) => thread.clone(),
                    None => continue,
                };
                let event = crate::automation_hub::TriggerEvent {
                    key: format!("pr_state:{}:{}:{}", thread.id, pr.number, pr.state),
                    kind: crate::automation_hub::TriggerKind::PullRequestState,
                    thread_id: Some(thread.id.clone()),
                    project_id: Some(thread.project_id.clone()),
                    thread_title: Some(thread.title.clone()),
                    agent_id: Some(thread.provider_agent_id.clone()),
                    detail: Some(pr.state.clone()),
                };
                let engine = AutomationEngine::new(Arc::downgrade(&state));
                tokio::spawn(async move {
                    engine.on_event(event).await;
                });
            }
        }
    });
}
