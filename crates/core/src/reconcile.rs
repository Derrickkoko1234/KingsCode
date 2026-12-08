//! Startup crash reconciliation: reaps verified orphan processes, interrupts
//! crashed runs, expires stale pending approvals, flags missing worktrees, and removes
//! rollback trash older than seven days.

use std::path::Path;
#[cfg(unix)]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use sysinfo::{Pid, ProcessesToUpdate, System};
use tracing::{info, warn};

use kingscode_git::checkpoint::TRASH_RETENTION_MS;

use crate::CoreError;
use crate::store::CoreStore;

/// Summary of state repaired during startup crash reconciliation.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReconcileReport {
    pub reaped_processes: usize,
    pub interrupted_turns: u64,
    pub interrupted_tool_calls: u64,
    pub expired_approvals: u64,
    pub expired_user_inputs: u64,
    pub reset_threads: u64,
    pub missing_worktrees: u64,
    pub removed_orphaned_blobs: usize,
    pub removed_trash_dirs: usize,
}

fn now_epoch_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(dur) => match i64::try_from(dur.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

/// Repairs incomplete state after an abrupt crash or `SIGKILL` before any
/// new agent sessions or RPC handlers start.
pub async fn reconcile_on_startup(store: &CoreStore) -> Result<ReconcileReport, CoreError> {
    let now_ms = now_epoch_ms();
    let mut report = ReconcileReport::default();

    let tracked = match store.list_processes().await {
        Ok(rows) => rows,
        Err(err) => return Err(err),
    };

    if !tracked.is_empty() {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All, true);

        for proc_row in tracked {
            let pid_u32 = match u32::try_from(proc_row.leader_pid) {
                Ok(val) => val,
                Err(_) => continue,
            };
            let start_u64 = match u64::try_from(proc_row.leader_start_time) {
                Ok(val) => val,
                Err(_) => continue,
            };
            let sys_pid = Pid::from_u32(pid_u32);
            let matches_process = match sys.process(sys_pid) {
                Some(process) => process.start_time() == start_u64,
                None => false,
            };

            if matches_process {
                #[cfg(unix)]
                if let Ok(pgid_i32) = i32::try_from(proc_row.pgid) {
                    let pgid = nix::unistd::Pid::from_raw(pgid_i32);
                    let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGTERM);
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGKILL);
                    report.reaped_processes += 1;
                }
                #[cfg(windows)]
                {
                    kingscode_git::runner::kill_windows_process_tree(pid_u32).await;
                    report.reaped_processes += 1;
                }
            } else {
                info!(
                    process_id = %proc_row.id,
                    pid = proc_row.leader_pid,
                    "skipping stale tracked process record (PID missing or reused)"
                );
            }
        }

        if let Err(err) = store.clear_processes().await {
            return Err(err);
        }
    }

    report.interrupted_turns = match store.mark_running_turns_interrupted(now_ms).await {
        Ok(count) => count,
        Err(err) => return Err(err),
    };
    // No agent sessions are alive at startup, so any unfinished tool call belongs to a dead
    // session and can never report itself finished.
    report.interrupted_tool_calls = match store.close_all_open_tool_calls("interrupted").await {
        Ok(count) => count,
        Err(err) => return Err(err),
    };
    report.expired_approvals = match store.expire_pending_approvals(now_ms).await {
        Ok(count) => count,
        Err(err) => return Err(err),
    };
    report.expired_user_inputs = match store.expire_pending_user_inputs(now_ms).await {
        Ok(count) => count,
        Err(err) => return Err(err),
    };
    report.reset_threads = match store.reset_crashed_thread_statuses(now_ms).await {
        Ok(count) => count,
        Err(err) => return Err(err),
    };
    // A usage-limit resume the crash cut short never started its turn; the limit stays recorded
    // and the daemon's auto-resume decides again.
    if let Err(err) = store.reset_usage_limit_resume_pending().await {
        return Err(err);
    }

    let threads = match store.list_threads(None, true).await {
        Ok(list) => list,
        Err(err) => return Err(err),
    };
    for thread in threads {
        if thread.workspace_mode == kingscode_protocol::WorkspaceMode::Worktree
            && let Some(ref worktree_path) = thread.worktree_path
            && !Path::new(worktree_path).exists()
        {
            if let Err(err) = store
                .set_thread_status_internal(
                    &thread.id,
                    kingscode_protocol::ThreadStatus::WorktreeMissing,
                    now_ms,
                )
                .await
            {
                warn!(thread_id = %thread.id, error = %err, "failed to flag missing worktree");
            } else {
                report.missing_worktrees += 1;
            }
        }
    }

    report.removed_orphaned_blobs = match store
        .gc_orphaned_blobs(now_ms, crate::blobs::DEFAULT_UNBOUND_BLOB_MAX_AGE_MS, true)
        .await
    {
        Ok(count) => count,
        Err(err) => {
            warn!(error = %err, "failed to sweep orphaned blobs during startup reconciliation");
            0
        }
    };

    // Rollbacks move overwritten files to `<data_dir>/trash/<rollback_id>`; a failed sweep is
    // retried next startup, so it never blocks the daemon.
    let trash_root = store.data_dir().join("trash");
    report.removed_trash_dirs = match kingscode_git::checkpoint::gc_expired_trash(
        &trash_root,
        now_ms,
        TRASH_RETENTION_MS,
    ) {
        Ok(count) => {
            if count > 0 {
                info!(count, "removed expired rollback trash directories");
            }
            count
        }
        Err(err) => {
            warn!(error = %err, "failed to sweep rollback trash during startup reconciliation");
            0
        }
    };

    Ok(report)
}
