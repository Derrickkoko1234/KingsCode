//! Resumes threads an agent's usage limit stopped, soon after the limit resets.
//!
//! The reset time and the user's choice (resume at the reset, or leave it to the global
//! `autoResumeLimitedThreads` setting) are stored on the thread, so the schedule is rebuilt from
//! the database on startup and whenever a thread becomes limited. A resume is a normal turn
//! started through `AgentManager::send_turn`, which clears the thread's limit. Snoozed,
//! archived, busy and stale threads are left alone; a limit that comes back is retried later
//! each time, up to a cap.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use kingscode_agents::{AgentError, AgentManager};
use kingscode_core::{CoreStore, GlobalBroadcastItem};
use kingscode_protocol::{DurableEvent, Thread, ThreadStatus};
use tokio::sync::broadcast::error::RecvError;
use tracing::{info, warn};

use crate::DaemonState;
use crate::background::UiSettingsView;

/// What a resumed thread is told when it picks up again.
pub const USAGE_LIMIT_CONTINUATION_PROMPT: &str =
    "Your usage limit has reset. Continue where you left off.";

/// Waits and caps for auto-resume; `Default` is what the daemon runs with.
#[derive(Debug, Clone, Copy)]
pub struct ResumeTiming {
    /// How long after the reset the agent is asked to continue, so it has really reset.
    pub reset_grace_ms: i64,
    /// Each resume that ends in a limit again waits this many times longer than the one before.
    pub backoff_factor: i64,
    /// The longest backoff wait added to the grace.
    pub max_backoff_ms: i64,
    /// Automatic resumes in a row that may end in a limit again before giving up.
    pub max_attempts: u32,
    /// After launch, resumes wait this long so clients reconnect first.
    pub startup_delay_ms: i64,
    /// After a resume could not start, the thread waits this long before the next try.
    pub retry_after_failed_start_ms: i64,
    /// The most the loop sleeps between looks, which also picks up setting changes.
    pub poll_interval_ms: i64,
}

impl Default for ResumeTiming {
    fn default() -> Self {
        Self {
            reset_grace_ms: 30_000,
            backoff_factor: 4,
            max_backoff_ms: 15 * 60_000,
            max_attempts: 3,
            startup_delay_ms: 10_000,
            retry_after_failed_start_ms: 60_000,
            poll_interval_ms: 60_000,
        }
    }
}

/// When a limited thread is due its automatic resume (epoch ms), or `None` when it never is: it
/// is not limited, is archived or busy, was superseded by a later turn, has no reset time,
/// opted out, or has used up its attempts. A snooze delays the resume to the snooze's end.
pub fn resume_due_at_ms(
    thread: &Thread,
    auto_resume_setting: bool,
    timing: &ResumeTiming,
) -> Option<i64> {
    let Some(limit) = thread.usage_limit.as_deref() else {
        return None;
    };
    let busy = matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::WaitingApproval
    );
    if thread.archived || busy || thread.latest_turn_id.as_deref() != Some(limit.turn_id.as_str()) {
        return None;
    }
    let wants_resume = match limit.auto_resume {
        Some(choice) => choice,
        None => auto_resume_setting,
    };
    if !wants_resume || limit.resume_attempts >= timing.max_attempts {
        return None;
    }
    let Some(reset_at_ms) = limit.reset_at_ms else {
        return None;
    };
    let mut backoff_ms: i64 = 0;
    for attempt in 0..limit.resume_attempts {
        backoff_ms = if attempt == 0 {
            timing.reset_grace_ms
        } else {
            backoff_ms.saturating_mul(timing.backoff_factor)
        }
        .min(timing.max_backoff_ms);
    }
    let due_at_ms = reset_at_ms
        .saturating_add(timing.reset_grace_ms)
        .saturating_add(backoff_ms);
    let snoozed_until_ms = match thread.organization.as_deref() {
        Some(organization) => organization.snoozed_until_ms,
        None => None,
    };
    Some(match snoozed_until_ms {
        Some(snoozed_until_ms) => due_at_ms.max(snoozed_until_ms),
        None => due_at_ms,
    })
}

/// Looks for limited threads that are due and resumes them. Holds the only state the database
/// does not: when a thread whose resume could not start may try again.
pub struct ResumeScheduler {
    store: CoreStore,
    agents: Arc<AgentManager>,
    telemetry: Option<Arc<crate::telemetry::TelemetryService>>,
    timing: ResumeTiming,
    started_at_ms: i64,
    held_until_ms: HashMap<String, i64>,
}

impl ResumeScheduler {
    pub fn new(
        store: CoreStore,
        agents: Arc<AgentManager>,
        timing: ResumeTiming,
        started_at_ms: i64,
    ) -> Self {
        Self {
            store,
            agents,
            telemetry: None,
            timing,
            started_at_ms,
            held_until_ms: HashMap::new(),
        }
    }

    pub fn with_telemetry(mut self, telemetry: Arc<crate::telemetry::TelemetryService>) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    /// Resumes every limited thread due at `now_ms` and returns when the next one is due (epoch
    /// ms), if any is waiting.
    pub async fn tick(&mut self, now_ms: i64, auto_resume_setting: bool) -> Option<i64> {
        let held_thread_ids: Vec<_> = self.held_until_ms.keys().map(String::as_str).collect();
        let threads = match self
            .store
            .list_usage_limit_resume_candidates(&held_thread_ids)
            .await
        {
            Ok(threads) => threads,
            Err(err) => {
                warn!(error = %err, "could not list threads for usage limit resumes");
                return Some(now_ms.saturating_add(self.timing.retry_after_failed_start_ms));
            }
        };
        let launch_ready_ms = self
            .started_at_ms
            .saturating_add(self.timing.startup_delay_ms);
        let mut next_due_ms: Option<i64> = None;
        for thread in threads {
            let Some(mut due_at_ms) = resume_due_at_ms(&thread, auto_resume_setting, &self.timing)
            else {
                self.held_until_ms.remove(&thread.id);
                continue;
            };
            due_at_ms = due_at_ms.max(launch_ready_ms);
            if let Some(held_until_ms) = self.held_until_ms.get(&thread.id) {
                due_at_ms = due_at_ms.max(*held_until_ms);
            }
            if due_at_ms > now_ms {
                next_due_ms = Some(match next_due_ms {
                    Some(earliest) => earliest.min(due_at_ms),
                    None => due_at_ms,
                });
                continue;
            }
            self.resume(&thread, now_ms).await;
        }
        next_due_ms
    }

    async fn resume(&mut self, thread: &Thread, now_ms: i64) {
        let Some(limit) = thread.usage_limit.as_deref() else {
            return;
        };
        // The claim is what makes a resume happen once: it fails when the thread is no longer
        // stopped by this turn's limit.
        match self
            .store
            .begin_usage_limit_resume(&thread.id, &limit.turn_id)
            .await
        {
            Ok(true) => {}
            Ok(false) => return,
            Err(err) => {
                warn!(thread_id = %thread.id, error = %err, "could not claim a usage limit resume");
                return;
            }
        }
        let started = self
            .agents
            .send_turn(
                &thread.id,
                USAGE_LIMIT_CONTINUATION_PROMPT.to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await;
        match started {
            Ok(_) => {
                self.held_until_ms.remove(&thread.id);
                if let Some(telemetry) = self.telemetry.as_ref() {
                    let _ = telemetry.track(crate::telemetry::TelemetryEvent::FeatureUsed {
                        feature: "usage_limit_auto_resume",
                    });
                }
                info!(thread_id = %thread.id, "resumed thread after its usage limit reset");
            }
            Err(err) => {
                // A busy thread or a daemon shutting down says nothing about the limit, so the
                // attempt is given back; any other failure counts toward the cap.
                let refund = matches!(err, AgentError::ThreadBusy | AgentError::ShuttingDown);
                if let Err(abort_err) = self
                    .store
                    .abort_usage_limit_resume(&thread.id, refund)
                    .await
                {
                    warn!(thread_id = %thread.id, error = %abort_err, "could not release a usage limit resume");
                }
                self.held_until_ms.insert(
                    thread.id.clone(),
                    now_ms.saturating_add(self.timing.retry_after_failed_start_ms),
                );
                warn!(thread_id = %thread.id, error = %err, "could not resume thread after its usage limit reset");
            }
        }
    }
}

/// Runs the resume schedule until shutdown: on startup, whenever a thread becomes limited (or
/// its recovery choice changes), when the next resume is due, and at least every poll interval.
pub fn spawn_usage_limit_resume_loop(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        let timing = ResumeTiming::default();
        let mut scheduler = ResumeScheduler::new(
            state.store.clone(),
            Arc::clone(&state.agent_manager),
            timing,
            crate::now_ms(),
        )
        .with_telemetry(Arc::clone(&state.telemetry));
        let mut updates = state.store.bus().subscribe_global();
        loop {
            if state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            let now_ms = crate::now_ms();
            let auto_resume_setting = UiSettingsView::load(&state.store)
                .await
                .bool("autoResumeLimitedThreads", false);
            let next_due_ms = scheduler.tick(now_ms, auto_resume_setting).await;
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
                        Ok(GlobalBroadcastItem {
                            event: DurableEvent::ThreadUpdated { thread },
                            ..
                        }) if thread.usage_limit.is_some() => break,
                        Ok(_) => {}
                        Err(RecvError::Lagged(_)) => break,
                        Err(RecvError::Closed) => return,
                    },
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingscode_protocol::{
        InteractionMode, ProviderKind, RuntimeMode, ThreadOrganization, ThreadUsageLimit,
        WorkspaceMode,
    };

    const RESET_AT_MS: i64 = 1_000_000;

    fn timing() -> ResumeTiming {
        ResumeTiming::default()
    }

    fn limited_thread(limit: ThreadUsageLimit) -> Thread {
        Thread {
            id: "thread-1".to_string(),
            project_id: "project-1".to_string(),
            title: "Thread".to_string(),
            provider: ProviderKind::ClaudeCode,
            provider_agent_id: "claude-code".to_string(),
            model: None,
            config_values: None,
            provider_session_id: None,
            workspace_mode: WorkspaceMode::Local,
            runtime_mode: RuntimeMode::ApprovalRequired,
            interaction_mode: InteractionMode::Default,
            branch: None,
            base_ref: None,
            worktree_path: None,
            status: ThreadStatus::Error,
            archived: false,
            last_seq: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            latest_turn_id: Some(limit.turn_id.clone()),
            latest_turn_status: None,
            latest_turn_started_at_ms: None,
            latest_turn_finished_at_ms: None,
            pending_request_kind: None,
            forked_from_thread_id: None,
            forked_from_turn_id: None,
            side_chat: false,
            bot_id: None,
            organization: None,
            links: None,
            usage_limit: Some(Box::new(limit)),
            subagent: None,
        }
    }

    fn limit() -> ThreadUsageLimit {
        ThreadUsageLimit {
            turn_id: "turn-1".to_string(),
            reset_at_ms: Some(RESET_AT_MS),
            auto_resume: Some(true),
            snooze: false,
            resume_attempts: 0,
        }
    }

    fn due(thread: &Thread, setting: bool) -> Option<i64> {
        resume_due_at_ms(thread, setting, &timing())
    }

    #[test]
    fn a_chosen_resume_is_due_a_grace_after_the_reset() {
        let thread = limited_thread(limit());
        assert_eq!(due(&thread, false), Some(RESET_AT_MS + 30_000));
    }

    #[test]
    fn the_global_setting_applies_only_without_a_choice() {
        let undecided = limited_thread(ThreadUsageLimit {
            auto_resume: None,
            ..limit()
        });
        assert_eq!(due(&undecided, false), None);
        assert_eq!(due(&undecided, true), Some(RESET_AT_MS + 30_000));
        // An explicit "no" beats the setting.
        let declined = limited_thread(ThreadUsageLimit {
            auto_resume: Some(false),
            ..limit()
        });
        assert_eq!(due(&declined, true), None);
    }

    #[test]
    fn nothing_is_due_without_a_reset_time() {
        let thread = limited_thread(ThreadUsageLimit {
            reset_at_ms: None,
            ..limit()
        });
        assert_eq!(due(&thread, true), None);
    }

    #[test]
    fn threads_that_cannot_resume_are_skipped() {
        let mut archived = limited_thread(limit());
        archived.archived = true;
        assert_eq!(due(&archived, true), None);

        let mut running = limited_thread(limit());
        running.status = ThreadStatus::Running;
        assert_eq!(due(&running, true), None);

        let mut waiting = limited_thread(limit());
        waiting.status = ThreadStatus::WaitingApproval;
        assert_eq!(due(&waiting, true), None);

        // A later turn superseded the limited one.
        let mut superseded = limited_thread(limit());
        superseded.latest_turn_id = Some("turn-2".to_string());
        assert_eq!(due(&superseded, true), None);

        let mut not_limited = limited_thread(limit());
        not_limited.usage_limit = None;
        assert_eq!(due(&not_limited, true), None);
    }

    #[test]
    fn a_snooze_holds_the_resume_until_it_ends() {
        let mut thread = limited_thread(limit());
        // The recovery's own snooze ends at the reset: the grace still applies.
        thread.organization = Some(Box::new(ThreadOrganization {
            snoozed_until_ms: Some(RESET_AT_MS),
            ..ThreadOrganization::default()
        }));
        assert_eq!(due(&thread, true), Some(RESET_AT_MS + 30_000));
        // A longer snooze the user chose holds it past the reset.
        thread.organization = Some(Box::new(ThreadOrganization {
            snoozed_until_ms: Some(RESET_AT_MS + 3_600_000),
            ..ThreadOrganization::default()
        }));
        assert_eq!(due(&thread, true), Some(RESET_AT_MS + 3_600_000));
    }

    #[test]
    fn each_repeated_limit_waits_longer_and_the_attempts_are_capped() {
        let at = |attempts: u32| {
            due(
                &limited_thread(ThreadUsageLimit {
                    resume_attempts: attempts,
                    ..limit()
                }),
                true,
            )
        };
        assert_eq!(at(0), Some(RESET_AT_MS + 30_000));
        assert_eq!(at(1), Some(RESET_AT_MS + 30_000 + 30_000));
        assert_eq!(at(2), Some(RESET_AT_MS + 30_000 + 120_000));
        assert_eq!(at(3), None, "the attempts are used up");
        // The backoff never exceeds its cap.
        let patient = ResumeTiming {
            max_attempts: 20,
            ..timing()
        };
        let thread = limited_thread(ThreadUsageLimit {
            resume_attempts: 10,
            ..limit()
        });
        assert_eq!(
            resume_due_at_ms(&thread, true, &patient),
            Some(RESET_AT_MS + 30_000 + 15 * 60_000)
        );
    }
}
