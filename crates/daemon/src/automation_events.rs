//! The loops that feed events to the automation engine: turn ends, thread settling, and pull
//! request state changes. Each event is turned into a `TriggerEvent` and handed to the engine, whose
//! per-event idempotency key keeps a repeated delivery from running an automation twice.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use kingscode_protocol::{DurableEvent, ThreadStatus};
use tokio::sync::broadcast::error::RecvError;

use crate::DaemonState;
use crate::automation_engine::AutomationEngine;

/// How recent a thread's settle must be to count as a settle event.
const SETTLE_FRESHNESS_MS: i64 = 10 * 60_000;

/// Retention TTL for entries in the settle deduplication map (2x freshness window so an expired
/// entry can never re-trigger an event).
const SETTLE_SEEN_TTL_MS: i64 = SETTLE_FRESHNESS_MS * 2;

/// Upper bound on entries retained in the settle deduplication map.
const MAX_SETTLE_SEEN_ENTRIES: usize = 2_048;

/// How often the pull request watcher looks, while some automation wants PR events.
const PR_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);

/// Threads untouched for longer than this are not watched for pull request changes.
const PR_THREAD_RECENCY_MS: i64 = 14 * 24 * 60 * 60_000;

/// Fallback TTL for PR watcher entries when the active checkout list cannot be read.
const PR_SEEN_TTL_MS: i64 = 60 * 60_000;

/// Upper bound on entries retained in the PR watcher state map.
const MAX_PR_SEEN_ENTRIES: usize = 1_024;

/// Minimum capacity before shrinking an over-allocated `seen` map after pruning.
const SEEN_MAP_SHRINK_THRESHOLD: usize = 64;

/// Last observed PR state for a checkout along with when it was last polled.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PrSeenEntry {
    state: Option<(i64, String)>,
    last_seen_ms: i64,
}

/// Drops expired entries from the settle deduplication map and caps its size by evicting the
/// oldest settled timestamps first.
fn prune_settle_seen(
    seen: &mut HashMap<String, i64>,
    now_ms: i64,
    ttl_ms: i64,
    max_entries: usize,
) -> usize {
    let before = seen.len();
    seen.retain(|_, settled_at_ms| now_ms.saturating_sub(*settled_at_ms) <= ttl_ms);
    if seen.len() > max_entries {
        let excess = seen.len().saturating_sub(max_entries);
        let mut ordered: Vec<(i64, String)> = seen
            .iter()
            .map(|(thread_id, settled_at_ms)| (*settled_at_ms, thread_id.clone()))
            .collect();
        ordered.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        for (_, thread_id) in ordered.into_iter().take(excess) {
            seen.remove(&thread_id);
        }
    }
    if seen.capacity() > SEEN_MAP_SHRINK_THRESHOLD && seen.len() * 4 < seen.capacity() {
        seen.shrink_to_fit();
    }
    before.saturating_sub(seen.len())
}

/// Drops PR watcher entries that are no longer in the active checkout set (when known), have
/// exceeded `ttl_ms`, or exceed `max_entries` (evicting the stalest entries first).
fn prune_pr_seen(
    seen: &mut HashMap<PathBuf, PrSeenEntry>,
    active_cwds: Option<&HashSet<PathBuf>>,
    now_ms: i64,
    ttl_ms: i64,
    max_entries: usize,
) -> usize {
    let before = seen.len();
    seen.retain(|cwd, entry| {
        let still_active = match active_cwds {
            Some(active) => active.contains(cwd),
            None => true,
        };
        still_active && now_ms.saturating_sub(entry.last_seen_ms) <= ttl_ms
    });
    if seen.len() > max_entries {
        let excess = seen.len().saturating_sub(max_entries);
        let mut ordered: Vec<(i64, PathBuf)> = seen
            .iter()
            .map(|(cwd, entry)| (entry.last_seen_ms, cwd.clone()))
            .collect();
        ordered.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        for (_, cwd) in ordered.into_iter().take(excess) {
            seen.remove(&cwd);
        }
    }
    if seen.capacity() > SEEN_MAP_SHRINK_THRESHOLD && seen.len() * 4 < seen.capacity() {
        seen.shrink_to_fit();
    }
    before.saturating_sub(seen.len())
}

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
        let mut seen: HashMap<String, i64> = HashMap::new();
        let mut last_prune_ms = crate::now_ms();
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
                    let now_ms = crate::now_ms();
                    if now_ms.saturating_sub(last_prune_ms) >= SETTLE_FRESHNESS_MS
                        || seen.len() >= MAX_SETTLE_SEEN_ENTRIES
                    {
                        let _ = prune_settle_seen(
                            &mut seen,
                            now_ms,
                            SETTLE_SEEN_TTL_MS,
                            MAX_SETTLE_SEEN_ENTRIES,
                        );
                        last_prune_ms = now_ms;
                    }
                    // An update to a thread that settled long ago (a rename, say) is not a
                    // settle event and does not need to be retained in `seen`.
                    if now_ms.saturating_sub(settled_at_ms) > SETTLE_FRESHNESS_MS {
                        continue;
                    }
                    if seen.get(&thread.id).copied() == Some(settled_at_ms) {
                        continue;
                    }
                    seen.insert(thread.id.clone(), settled_at_ms);
                    if seen.len() > MAX_SETTLE_SEEN_ENTRIES {
                        let _ = prune_settle_seen(
                            &mut seen,
                            now_ms,
                            SETTLE_SEEN_TTL_MS,
                            MAX_SETTLE_SEEN_ENTRIES,
                        );
                        last_prune_ms = now_ms;
                    }
                    if thread.status == ThreadStatus::Running {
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
/// folder for a thread working there. Returns `None` if the store could not be queried.
async fn watched_checkouts(state: &DaemonState, now_ms: i64) -> Option<Vec<WatchedCheckout>> {
    let threads = match state.store.list_threads(None, false).await {
        Ok(threads) => threads,
        Err(_) => return None,
    };
    let projects = match state.store.list_projects().await {
        Ok(projects) => projects,
        Err(_) => return None,
    };
    let mut by_cwd: std::collections::BTreeMap<PathBuf, Vec<kingscode_protocol::Thread>> =
        std::collections::BTreeMap::new();
    for thread in threads {
        if now_ms.saturating_sub(thread.updated_at_ms) > PR_THREAD_RECENCY_MS {
            continue;
        }
        let cwd = match thread
            .worktree_path
            .as_deref()
            .filter(|path| !path.is_empty())
        {
            Some(path) => PathBuf::from(path),
            None => match projects
                .iter()
                .find(|project| project.id == thread.project_id)
            {
                Some(project) => PathBuf::from(&project.root_path),
                None => continue,
            },
        };
        by_cwd.entry(cwd).or_default().push(thread);
    }
    Some(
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
            .collect(),
    )
}

/// Watches the pull requests of recent threads' checkouts and fires an event when one opens,
/// merges, or closes. The first look at a checkout only records its state, so starting the app
/// never fires for pull requests that changed long ago; each event's idempotency key
/// (`pr_state:<thread>:<number>:<state>`) keeps a repeat from running an automation twice.
fn spawn_pull_request_watcher(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        // The last state seen per checkout: `None` inside means "no pull request".
        let mut seen: HashMap<PathBuf, PrSeenEntry> = HashMap::new();
        loop {
            tokio::time::sleep(PR_POLL_INTERVAL).await;
            if state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            if !wants_pull_request_events(&state).await {
                // Nothing listens; forget the states so a later rule starts from a fresh look.
                seen.clear();
                seen.shrink_to_fit();
                continue;
            }
            let now_ms = crate::now_ms();
            let Some(checkouts) = watched_checkouts(&state, now_ms).await else {
                let _ = prune_pr_seen(&mut seen, None, now_ms, PR_SEEN_TTL_MS, MAX_PR_SEEN_ENTRIES);
                continue;
            };
            let active_cwds: HashSet<PathBuf> = checkouts
                .iter()
                .map(|checkout| checkout.cwd.clone())
                .collect();
            let env_map: HashMap<String, String> =
                state.env_resolver.current_env().into_iter().collect();
            for checkout in checkouts {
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
                let previous = seen.insert(
                    checkout.cwd.clone(),
                    PrSeenEntry {
                        state: current.clone(),
                        last_seen_ms: now_ms,
                    },
                );
                let Some(previous) = previous else {
                    continue;
                };
                let Some(pr) = info else {
                    continue;
                };
                if previous.state == current {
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
            let _ = prune_pr_seen(
                &mut seen,
                Some(&active_cwds),
                now_ms,
                PR_SEEN_TTL_MS,
                MAX_PR_SEEN_ENTRIES,
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    use super::{PrSeenEntry, prune_pr_seen, prune_settle_seen};

    #[test]
    fn prune_settle_seen_enforces_ttl_and_max_entries() {
        let mut seen = HashMap::new();
        seen.insert("expired".to_string(), 100);
        seen.insert("old-live".to_string(), 900);
        seen.insert("mid-live".to_string(), 950);
        seen.insert("new-live".to_string(), 1000);

        let removed = prune_settle_seen(&mut seen, 1000, 200, 2);
        // "expired" fails TTL (1000 - 100 > 200); "old-live" evicted by max_entries = 2.
        assert_eq!(removed, 2);
        assert_eq!(seen.len(), 2);
        assert!(!seen.contains_key("expired"));
        assert!(!seen.contains_key("old-live"));
        assert!(seen.contains_key("mid-live"));
        assert!(seen.contains_key("new-live"));
    }

    #[test]
    fn prune_pr_seen_drops_inactive_checkouts_ttl_and_excess_entries() {
        let mut seen = HashMap::new();
        seen.insert(
            PathBuf::from("/repo/gone"),
            PrSeenEntry {
                state: Some((1, "OPEN".to_string())),
                last_seen_ms: 1000,
            },
        );
        seen.insert(
            PathBuf::from("/repo/stale"),
            PrSeenEntry {
                state: None,
                last_seen_ms: 100,
            },
        );
        seen.insert(
            PathBuf::from("/repo/active-1"),
            PrSeenEntry {
                state: Some((2, "OPEN".to_string())),
                last_seen_ms: 950,
            },
        );
        seen.insert(
            PathBuf::from("/repo/active-2"),
            PrSeenEntry {
                state: Some((3, "MERGED".to_string())),
                last_seen_ms: 1000,
            },
        );

        let mut active = HashSet::new();
        active.insert(PathBuf::from("/repo/stale"));
        active.insert(PathBuf::from("/repo/active-1"));
        active.insert(PathBuf::from("/repo/active-2"));

        // Drops "/repo/gone" (not in active), "/repo/stale" (TTL expired), and "/repo/active-1"
        // (oldest when max_entries = 1).
        let removed = prune_pr_seen(&mut seen, Some(&active), 1000, 200, 1);
        assert_eq!(removed, 3);
        assert_eq!(seen.len(), 1);
        assert!(seen.contains_key(&PathBuf::from("/repo/active-2")));
    }
}
