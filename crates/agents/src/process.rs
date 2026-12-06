//! Process-group management, PID reuse protection, and unified escalation teardown.

use std::time::Duration;

use kingscode_core::CoreStore;
use sysinfo::{Pid, ProcessesToUpdate, System};
use tokio::process::Child;
#[cfg(unix)]
use tracing::debug;
use tracing::warn;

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

/// [`capture_leader_start_time`] on the blocking pool, for async callers: reading the process
/// table is a blocking system call.
pub async fn capture_leader_start_time_async(leader_pid: u32) -> i64 {
    match tokio::task::spawn_blocking(move || capture_leader_start_time(leader_pid)).await {
        Ok(start_time) => start_time,
        Err(_) => 0,
    }
}

/// Blocks until its stdin closes, then stops every process in its own process group. It ignores
/// the group signals the normal teardown sends, so only `SIGKILL` (or its own ladder) ends it.
#[cfg(unix)]
const GROUP_WATCHDOG_SCRIPT: &str =
    "trap '' INT TERM HUP; read -r _; kill -TERM 0 2>/dev/null; sleep 3; kill -KILL 0 2>/dev/null";

/// Starts a watchdog inside the agent's process group `pgid` that stops the group once the
/// returned child's stdin closes: when the caller drops it, or when this process dies in any way
/// (crash, `SIGKILL`, a dev-runner restart). Without it, an agent outlives the app and keeps
/// running its turn until the next launch reaps it. Living in the group means the group id
/// cannot be reused while the watchdog waits, so it never signals an unrelated group.
///
/// Returns `None` (after logging) when the watchdog cannot start, for example because the
/// agent already exited and its group is gone.
#[cfg(unix)]
pub(crate) fn spawn_group_watchdog(pgid: u32) -> Option<Child> {
    let Ok(pgid) = i32::try_from(pgid) else {
        return None;
    };
    if pgid <= 0 {
        return None;
    }
    let mut cmd = tokio::process::Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(GROUP_WATCHDOG_SCRIPT)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(pgid);
    match cmd.spawn() {
        Ok(child) => Some(child),
        Err(err) => {
            warn!(pgid, error = %err, "failed to start agent process-group watchdog");
            None
        }
    }
}

/// Windows counterpart of [`spawn_group_watchdog`]: puts the agent in a Job Object that
/// terminates every process in it when its last handle closes. Processes the agent starts
/// afterwards (an npm `.cmd` shim's real CLI, MCP servers, tool commands) join the job
/// automatically, so closing the returned handle stops the whole tree: when the caller drops
/// it, or when this process dies in any way, since Windows closes a dead process's handles.
/// Without it, an agent outlives the app and its children outlive the agent.
///
/// Call it right after spawning: a process the agent starts before it joins stays outside.
///
/// Returns `None` (after logging) when the job cannot be created or the agent cannot join it,
/// for example because it already exited.
#[cfg(windows)]
pub(crate) fn assign_kill_on_close_job(child: &Child) -> Option<win32job::Job> {
    let Some(handle) = child.raw_handle() else {
        return None;
    };
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = match win32job::Job::create_with_limit_info(&info) {
        Ok(job) => job,
        Err(err) => {
            warn!(error = %err, "failed to create agent job object");
            return None;
        }
    };
    match job.assign_process(handle as isize) {
        Ok(()) => Some(job),
        Err(err) => {
            warn!(error = %err, "failed to add agent to its job object");
            None
        }
    }
}

/// Strips ANSI terminal escape sequences (CSI, OSC, and 2-byte ESC) so CLI error
/// output renders cleanly in UI banners and logs.
pub(crate) fn strip_ansi_escapes(input: &str) -> String {
    if !input.contains('\x1b') {
        return input.to_string();
    }
    let mut cleaned = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            cleaned.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                // CSI sequence: ESC [ <params 0x30-0x3f>* <intermediates 0x20-0x2f>* <final 0x40-0x7e>
                let _ = chars.next();
                for next in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                // OSC sequence: ESC ] ... (BEL | ESC \)
                let _ = chars.next();
                while let Some(next) = chars.next() {
                    if next == '\x07' {
                        break;
                    }
                    if next == '\x1b' && chars.peek() == Some(&'\\') {
                        let _ = chars.next();
                        break;
                    }
                }
            }
            Some(_) => {
                let _ = chars.next();
            }
            None => {}
        }
    }
    cleaned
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

/// Terminates `pid` and its child process tree on Windows without flashing a console window.
#[cfg(windows)]
pub(crate) async fn kill_windows_process_tree(pid: u32) {
    let mut cmd = tokio::process::Command::new("taskkill");
    kingscode_env::shell::hide_console_window(&mut cmd);
    let _ = cmd
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await;
}

/// Non-blocking variant of [`kill_windows_process_tree`] for synchronous cancel hooks.
#[cfg(windows)]
pub(crate) fn spawn_kill_windows_process_tree(pid: u32) {
    let mut cmd = std::process::Command::new("taskkill");
    kingscode_env::shell::hide_std_console_window(&mut cmd);
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let _ = cmd.spawn();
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

    #[cfg(windows)]
    {
        let _ = pgid;
        if leader_pid > 0 {
            kill_windows_process_tree(leader_pid).await;
        } else {
            let _ = child.kill().await;
        }
    }

    #[cfg(not(any(unix, windows)))]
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

#[cfg(test)]
mod ansi_tests {
    use super::strip_ansi_escapes;

    #[test]
    fn strips_opencode_csi_error_escapes() {
        let raw = "\x1b[91m\x1b[1mError: \x1b[0mUnexpected error Database is not empty and has no session table";
        assert_eq!(
            strip_ansi_escapes(raw),
            "Error: Unexpected error Database is not empty and has no session table"
        );
    }

    #[test]
    fn strips_osc_and_preserves_plain_utf8() {
        let raw = "\x1b]0;title\x07hello \x1b[38;5;208mworld\x1b[0m — ok\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\";
        assert_eq!(strip_ansi_escapes(raw), "hello world — oklink");
        assert_eq!(strip_ansi_escapes("plain text"), "plain text");
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    fn is_running(pid: usize) -> bool {
        let mut sys = System::new();
        let sys_pid = Pid::from(pid);
        sys.refresh_processes(ProcessesToUpdate::Some(&[sys_pid]), true);
        sys.process(sys_pid).is_some()
    }

    /// Dropping the job (as happens when KingsCode dies and Windows closes its handles) stops
    /// the agent and the processes it started.
    #[tokio::test]
    async fn kill_on_close_job_stops_the_agent_and_its_children() {
        // A stand-in agent that starts a child of its own, like an npm `.cmd` shim does.
        let mut agent_cmd = tokio::process::Command::new("cmd.exe");
        agent_cmd
            .args(["/d", "/c", "ping -n 30 127.0.0.1 >nul"])
            .kill_on_drop(true);
        let mut agent = match agent_cmd.spawn() {
            Ok(child) => child,
            Err(err) => panic!("failed to spawn the stand-in agent: {err}"),
        };
        let Some(job) = assign_kill_on_close_job(&agent) else {
            panic!("the stand-in agent should join a job");
        };

        // Wait for `ping` to start inside the job.
        let mut pids = Vec::new();
        for _ in 0..50 {
            pids = match job.query_process_id_list() {
                Ok(list) => list,
                Err(err) => panic!("failed to list the job's processes: {err}"),
            };
            if pids.len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            pids.len() >= 2,
            "the agent's child should join its job, found {pids:?}"
        );

        drop(job);
        // A job closed with KILL_ON_JOB_CLOSE ends its processes with exit code 0, so what shows
        // the agent was stopped is that it exits now rather than when `ping` finishes (~29s).
        match tokio::time::timeout(Duration::from_secs(5), agent.wait()).await {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => panic!("failed to wait for the agent: {err}"),
            Err(_) => panic!("closing the job did not stop the agent"),
        }
        for _ in 0..50 {
            if !pids.iter().any(|pid| is_running(*pid)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("closing the job left processes running: {pids:?}");
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Dropping the watchdog (as happens when KingsCode dies and its pipe closes) stops the
    /// agent's whole process group.
    #[tokio::test]
    async fn group_watchdog_stops_the_group_when_its_pipe_closes() {
        let mut agent_cmd = tokio::process::Command::new("/bin/sleep");
        agent_cmd.arg("30").process_group(0).kill_on_drop(true);
        let mut agent = match agent_cmd.spawn() {
            Ok(child) => child,
            Err(err) => panic!("failed to spawn the stand-in agent: {err}"),
        };
        let pgid = match agent.id() {
            Some(pid) => pid,
            None => panic!("the stand-in agent has no pid"),
        };

        let watchdog = spawn_group_watchdog(pgid);
        assert!(
            watchdog.is_some(),
            "the watchdog should join the agent's group"
        );
        // The watchdog keeps waiting while its pipe is open.
        let early = tokio::time::timeout(Duration::from_millis(300), agent.wait()).await;
        assert!(
            early.is_err(),
            "the agent must keep running while the pipe is open"
        );

        drop(watchdog);
        match tokio::time::timeout(Duration::from_secs(5), agent.wait()).await {
            Ok(Ok(status)) => assert!(!status.success(), "the agent should be signalled"),
            Ok(Err(err)) => panic!("failed to wait for the agent: {err}"),
            Err(_) => panic!("the watchdog did not stop the agent's group"),
        }
    }
}
