//! Process-group management, PID reuse protection, and unified escalation teardown.

use std::time::Duration;

use kingscode_core::CoreStore;
use sysinfo::{Pid, ProcessesToUpdate, System};
use tokio::process::Child;
use tracing::{debug, warn};

/// Captures the OS process start time for `leader_pid` to guard against PID reuse.
pub fn capture_leader_start_time(leader_pid: u32) -> i64 {
    let mut sys = System::new();
    let pid = Pid::from_u32(leader_pid);
    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    match sys.process(pid) {
        Some(proc_info) => match i64::try_from(proc_info.start_time()) {
            Ok(ts) => ts,
            Err(_) => 0,
        },
        None => 0,
    }
}

/// Drops the oldest text so `text` is at most `max_bytes`, keeping whole characters.
pub(crate) fn truncate_to_tail(text: &mut String, max_bytes: usize) {
    if text.len() <= max_bytes {
        return;
    }
    let mut cut = text.len().saturating_sub(max_bytes);
    while cut < text.len() && !text.is_char_boundary(cut) {
        cut += 1;
    }
    text.drain(..cut);
}

/// Executes the unified termination escalation ladder without reaping `child`
/// until the process-group signals complete:
/// 1. (Caller already closed stdin / sent protocol cancel during shutdown)
/// 2. `SIGINT` to leader PID -> wait 1s
/// 3. `SIGTERM` to process group (`-pgid`) -> wait 2s
/// 4. `SIGKILL` to process group (`-pgid`) -> reap child and delete `processes` row.
pub async fn escalate_and_reap(
    child: &mut Child,
    pgid: i64,
    leader_pid: u32,
    store: &CoreStore,
    process_row_id: &str,
) -> Option<i32> {
    if let Ok(Some(status)) = child.try_wait() {
        if let Err(err) = store.unregister_process(process_row_id).await {
            warn!(error = %err, "failed to unregister exited process");
        }
        return status.code();
    }

    #[cfg(unix)]
    {
        if let Ok(leader_i32) = i32::try_from(leader_pid) {
            debug!(
                leader_pid = leader_i32,
                "sending SIGINT to agent leader PID"
            );
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(leader_i32),
                nix::sys::signal::Signal::SIGINT,
            );
        }

        if let Ok(Ok(status)) = tokio::time::timeout(Duration::from_secs(1), child.wait()).await {
            if let Err(err) = store.unregister_process(process_row_id).await {
                warn!(error = %err, "failed to unregister SIGINT-exited process");
            }
            return status.code();
        }

        if let Ok(pgid_i32) = i32::try_from(pgid) {
            debug!(pgid = pgid_i32, "sending SIGTERM to agent process group");
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(pgid_i32),
                nix::sys::signal::Signal::SIGTERM,
            );
        }

        if let Ok(Ok(status)) = tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
            if let Err(err) = store.unregister_process(process_row_id).await {
                warn!(error = %err, "failed to unregister SIGTERM-exited process");
            }
            return status.code();
        }

        if let Ok(pgid_i32) = i32::try_from(pgid) {
            debug!(pgid = pgid_i32, "sending SIGKILL to agent process group");
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(pgid_i32),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }

    #[cfg(not(unix))]
    {
        let _ = (pgid, leader_pid);
        let _ = child.kill().await;
    }

    let exit_code = match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(status)) => status.code(),
        Ok(Err(err)) => {
            warn!(error = %err, "error reaping agent child");
            None
        }
        Err(_) => {
            warn!("timed out waiting for agent child reap after SIGKILL");
            None
        }
    };

    if let Err(err) = store.unregister_process(process_row_id).await {
        warn!(error = %err, "failed to unregister killed process");
    }

    exit_code
}
