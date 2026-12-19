//! Sidebar filing of threads: pinning and pin order, settling (by the user or automatically),
//! the Active list order, snoozing, and turning auto-settle off. Each action is applied in one
//! SQL statement, so actions from several windows never overwrite each other's fields.

use kingscode_protocol::{DurableEvent, Thread, ThreadOrganization, ThreadOrganizeAction};
use sqlx::sqlite::SqliteRow;

use crate::CoreError;
use crate::store::{CoreStore, db_err, now_epoch_ms, row_opt_i64, row_opt_str};

/// Reads a thread row's filing columns; `None` when the user never filed the thread.
pub(crate) fn row_to_thread_organization(
    row: &SqliteRow,
) -> Result<Option<Box<ThreadOrganization>>, CoreError> {
    let read_ms = |column: &str| row_opt_i64(row, column);
    let read_text = |column: &str| row_opt_str(row, column);
    let organization = ThreadOrganization {
        pinned_at_ms: match read_ms("pinned_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        pin_order_key: match read_text("pin_order_key") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        active_order_key: match read_text("active_order_key") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        settled_override: match read_text("settled_override") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        settled_at_ms: match read_ms("settled_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        unsettled_at_ms: match read_ms("unsettled_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        snoozed_until_ms: match read_ms("snoozed_until_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        snoozed_at_ms: match read_ms("snoozed_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
        auto_settle_disabled_at_ms: match read_ms("auto_settle_disabled_at_ms") {
            Ok(v) => v,
            Err(e) => return Err(e),
        },
    };
    Ok(if organization == ThreadOrganization::default() {
        None
    } else {
        Some(Box::new(organization))
    })
}

impl CoreStore {
    /// Applies one sidebar filing action to `thread_id` and broadcasts the updated thread.
    /// Guarded actions that no longer apply (a settle for an older turn, an auto-settle after
    /// the user chose or after new activity) leave the thread unchanged and still return it.
    ///
    /// # Errors
    /// `NotFound` for an unknown thread; `InvalidInput` for a blank order key.
    pub async fn organize_thread(
        &self,
        thread_id: &str,
        action: ThreadOrganizeAction,
    ) -> Result<Thread, CoreError> {
        let thread = match self.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        let now_ms = now_epoch_ms();
        let current = match thread.organization.as_deref() {
            Some(organization) => organization.clone(),
            None => ThreadOrganization::default(),
        };
        let Some(next) = (match apply_organize_action(&thread, current.clone(), action, now_ms) {
            Ok(next) => next,
            Err(err) => return Err(err),
        }) else {
            return Ok(thread);
        };
        if next == current {
            return Ok(thread);
        }
        if let Err(err) = sqlx::query(
            "UPDATE threads SET pinned_at_ms = ?, pin_order_key = ?, active_order_key = ?, \
             settled_override = ?, settled_at_ms = ?, unsettled_at_ms = ?, snoozed_until_ms = ?, \
             snoozed_at_ms = ?, auto_settle_disabled_at_ms = ?, updated_at_ms = ? WHERE id = ?",
        )
        .bind(next.pinned_at_ms)
        .bind(&next.pin_order_key)
        .bind(&next.active_order_key)
        .bind(&next.settled_override)
        .bind(next.settled_at_ms)
        .bind(next.unsettled_at_ms)
        .bind(next.snoozed_until_ms)
        .bind(next.snoozed_at_ms)
        .bind(next.auto_settle_disabled_at_ms)
        .bind(now_ms)
        .bind(thread_id)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("organize_thread", err));
        }
        let updated = match self.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        self.bus().publish_global(DurableEvent::ThreadUpdated {
            thread: updated.clone(),
        });
        Ok(updated)
    }
}

/// The filing after `action`, or `None` when a guarded action no longer applies.
fn apply_organize_action(
    thread: &Thread,
    mut organization: ThreadOrganization,
    action: ThreadOrganizeAction,
    now_ms: i64,
) -> Result<Option<ThreadOrganization>, CoreError> {
    let require_key = |key: String| {
        let trimmed = key.trim().to_string();
        if trimmed.is_empty() {
            Err(CoreError::InvalidInput(
                "order key must not be blank".to_string(),
            ))
        } else {
            Ok(trimmed)
        }
    };
    match action {
        ThreadOrganizeAction::Pin { order_key } => {
            organization.pinned_at_ms = Some(now_ms);
            if let Some(key) = order_key {
                organization.pin_order_key = match require_key(key) {
                    Ok(key) => Some(key),
                    Err(err) => return Err(err),
                };
            }
        }
        ThreadOrganizeAction::Unpin => {
            organization.pinned_at_ms = None;
            organization.pin_order_key = None;
        }
        ThreadOrganizeAction::PinReorder { order_key } => {
            organization.pin_order_key = match require_key(order_key) {
                Ok(key) => Some(key),
                Err(err) => return Err(err),
            };
        }
        ThreadOrganizeAction::ActiveReorder { order_key } => {
            organization.active_order_key = match require_key(order_key) {
                Ok(key) => Some(key),
                Err(err) => return Err(err),
            };
        }
        ThreadOrganizeAction::Settle {
            expected_latest_turn_id,
            settled_at_ms,
        } => {
            if expected_latest_turn_id.is_some() && expected_latest_turn_id != thread.latest_turn_id
            {
                return Ok(None);
            }
            organization.settled_override = Some("settled".to_string());
            organization.settled_at_ms = Some(match settled_at_ms {
                Some(at) => at,
                None => now_ms,
            });
            organization.unsettled_at_ms = None;
        }
        ThreadOrganizeAction::AutoSettle {
            snapshot_at_ms,
            settled_at_ms,
        } => {
            let has_newer_activity = thread
                .latest_turn_started_at_ms
                .is_some_and(|started| started > snapshot_at_ms);
            if organization.settled_override.is_some()
                || organization.auto_settle_disabled_at_ms.is_some()
                || has_newer_activity
            {
                return Ok(None);
            }
            organization.settled_at_ms = Some(match settled_at_ms {
                Some(at) => at,
                None => now_ms,
            });
        }
        ThreadOrganizeAction::Unsettle {
            restore_unsettled_at_ms,
        } => {
            organization.settled_override = Some("active".to_string());
            organization.settled_at_ms = None;
            organization.unsettled_at_ms = Some(match restore_unsettled_at_ms {
                Some(at) => at,
                None => now_ms,
            });
        }
        ThreadOrganizeAction::SetAutoSettle { enabled } => {
            organization.auto_settle_disabled_at_ms = if enabled { None } else { Some(now_ms) };
        }
        ThreadOrganizeAction::Snooze { snoozed_until_ms } => {
            organization.snoozed_until_ms = Some(snoozed_until_ms);
            organization.snoozed_at_ms = Some(now_ms);
        }
        ThreadOrganizeAction::Unsnooze => {
            organization.snoozed_until_ms = None;
            organization.snoozed_at_ms = None;
        }
    }
    Ok(Some(organization))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingscode_protocol::{
        InteractionMode, ProviderKind, RuntimeMode, ThreadStatus, WorkspaceMode,
    };

    fn sample_thread(latest_turn_id: Option<&str>, latest_started_ms: Option<i64>) -> Thread {
        Thread {
            id: "thread-1".to_string(),
            project_id: "project-1".to_string(),
            title: "Thread".to_string(),
            provider: ProviderKind::Acp,
            provider_agent_id: "opencode".to_string(),
            model: None,
            config_values: None,
            provider_session_id: None,
            workspace_mode: WorkspaceMode::Local,
            runtime_mode: RuntimeMode::ApprovalRequired,
            interaction_mode: InteractionMode::Default,
            branch: None,
            base_ref: None,
            worktree_path: None,
            status: ThreadStatus::Idle,
            archived: false,
            last_seq: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            latest_turn_id: latest_turn_id.map(str::to_string),
            latest_turn_status: None,
            latest_turn_started_at_ms: latest_started_ms,
            latest_turn_finished_at_ms: None,
            pending_request_kind: None,
            forked_from_thread_id: None,
            forked_from_turn_id: None,
            side_chat: false,
            bot_id: None,
            organization: None,
            links: None,
            usage_limit: None,
            subagent: None,
        }
    }

    fn apply(
        thread: &Thread,
        organization: ThreadOrganization,
        action: ThreadOrganizeAction,
    ) -> Option<ThreadOrganization> {
        match apply_organize_action(thread, organization, action, 1_000) {
            Ok(next) => next,
            Err(err) => panic!("action failed: {err}"),
        }
    }

    #[test]
    fn settle_respects_the_expected_turn_and_unsettle_restores_the_anchor() {
        let thread = sample_thread(Some("turn-2"), Some(500));
        let stale = ThreadOrganizeAction::Settle {
            expected_latest_turn_id: Some("turn-1".to_string()),
            settled_at_ms: None,
        };
        assert_eq!(apply(&thread, ThreadOrganization::default(), stale), None);

        let settled = apply(
            &thread,
            ThreadOrganization::default(),
            ThreadOrganizeAction::Settle {
                expected_latest_turn_id: Some("turn-2".to_string()),
                settled_at_ms: None,
            },
        );
        let Some(settled) = settled else {
            panic!("settle should apply");
        };
        assert_eq!(settled.settled_override.as_deref(), Some("settled"));
        assert_eq!(settled.settled_at_ms, Some(1_000));

        let unsettled = apply(
            &thread,
            settled,
            ThreadOrganizeAction::Unsettle {
                restore_unsettled_at_ms: Some(42),
            },
        );
        let Some(unsettled) = unsettled else {
            panic!("unsettle should apply");
        };
        assert_eq!(unsettled.settled_override.as_deref(), Some("active"));
        assert_eq!(unsettled.settled_at_ms, None);
        assert_eq!(unsettled.unsettled_at_ms, Some(42));
    }

    #[test]
    fn auto_settle_yields_to_the_user_and_to_new_activity() {
        let idle = sample_thread(Some("turn-1"), Some(100));
        let auto = || ThreadOrganizeAction::AutoSettle {
            snapshot_at_ms: 200,
            settled_at_ms: None,
        };
        let Some(auto_settled) = apply(&idle, ThreadOrganization::default(), auto()) else {
            panic!("auto-settle should apply to an idle thread");
        };
        assert_eq!(auto_settled.settled_override, None);
        assert_eq!(auto_settled.settled_at_ms, Some(1_000));

        let busy = sample_thread(Some("turn-2"), Some(300));
        assert_eq!(apply(&busy, ThreadOrganization::default(), auto()), None);

        let kept_active = ThreadOrganization {
            settled_override: Some("active".to_string()),
            ..ThreadOrganization::default()
        };
        assert_eq!(apply(&idle, kept_active, auto()), None);

        let disabled = ThreadOrganization {
            auto_settle_disabled_at_ms: Some(5),
            ..ThreadOrganization::default()
        };
        assert_eq!(apply(&idle, disabled, auto()), None);
    }

    #[test]
    fn pin_snooze_and_reorder_round_trip() {
        let thread = sample_thread(None, None);
        let Some(pinned) = apply(
            &thread,
            ThreadOrganization::default(),
            ThreadOrganizeAction::Pin {
                order_key: Some("a0".to_string()),
            },
        ) else {
            panic!("pin should apply");
        };
        assert_eq!(pinned.pinned_at_ms, Some(1_000));
        assert_eq!(pinned.pin_order_key.as_deref(), Some("a0"));
        assert!(
            apply_organize_action(
                &thread,
                pinned.clone(),
                ThreadOrganizeAction::PinReorder {
                    order_key: "  ".to_string()
                },
                1_000
            )
            .is_err()
        );
        let Some(snoozed) = apply(
            &thread,
            pinned,
            ThreadOrganizeAction::Snooze {
                snoozed_until_ms: 9_000,
            },
        ) else {
            panic!("snooze should apply");
        };
        assert_eq!(snoozed.snoozed_until_ms, Some(9_000));
        let Some(cleared) = apply(&thread, snoozed, ThreadOrganizeAction::Unpin) else {
            panic!("unpin should apply");
        };
        let Some(cleared) = apply(&thread, cleared, ThreadOrganizeAction::Unsnooze) else {
            panic!("unsnooze should apply");
        };
        assert_eq!(cleared, ThreadOrganization::default());
    }
}
