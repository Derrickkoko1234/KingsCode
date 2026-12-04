//! Evidence for hangs that only show up on a user's machine.
//!
//! The web client gives up on most RPCs after 30 seconds. When that happens, the useful question
//! is what the daemon was doing meanwhile, and the answer is gone by the time anyone looks.
//! [`watch_rpc`] times every RPC: past [`SLOW_RPC_WARN_AFTER`] it logs the method, and past
//! [`SLOW_RPC_SAMPLE_AFTER`] it records a macOS `sample` of the whole process into
//! `<data dir>/diagnostics/` (at most once per [`SAMPLE_COOLDOWN`]), while the request is
//! still stuck.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// An RPC slower than this is logged with its method and duration.
pub const SLOW_RPC_WARN_AFTER: Duration = Duration::from_secs(5);
/// An RPC still running after this gets a process sample: under the client's 30s timeout, so
/// the evidence is captured while the request is still failing.
pub const SLOW_RPC_SAMPLE_AFTER: Duration = Duration::from_secs(20);
/// Least time between two slow-RPC samples, so one bad minute leaves one report, not dozens.
const SAMPLE_COOLDOWN: Duration = Duration::from_secs(10 * 60);
/// Seconds `sample` records for.
#[cfg(target_os = "macos")]
const SAMPLE_SECONDS: &str = "3";

/// Methods that legitimately run for a long time (network, installs, git, agent calls). They are
/// still logged when slow, but never sampled.
const LONG_RUNNING_METHOD_PREFIXES: &[&str] = &[
    "agent.",
    "gh.",
    "git.",
    "pr.",
    "pty.",
    "server.discover_source_control",
    "storage.cleanup_run",
    "system.env_health",
    "thread.create",
    "thread.generate_",
    "thread.merge_back",
    "thread.retry_setup",
    "project.create_new",
    "usage.",
];

/// Unix seconds of the last slow-RPC sample; 0 when none was taken.
static LAST_SAMPLE_SECS: AtomicU64 = AtomicU64::new(0);

fn is_long_running(method: &str) -> bool {
    LONG_RUNNING_METHOD_PREFIXES
        .iter()
        .any(|prefix| method.starts_with(prefix))
}

fn now_secs() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs(),
        Err(_) => 0,
    }
}

/// Claims the sample slot if the cooldown has passed since the last one.
fn claim_sample_slot(now: u64) -> bool {
    let last = LAST_SAMPLE_SECS.load(Ordering::Relaxed);
    if last != 0 && now.saturating_sub(last) < SAMPLE_COOLDOWN.as_secs() {
        return false;
    }
    LAST_SAMPLE_SECS
        .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
}

/// Runs `fut` (the dispatch of `method`), logging it when slow and sampling the process when it
/// is still running after [`SLOW_RPC_SAMPLE_AFTER`]. Returns `fut`'s output unchanged.
pub async fn watch_rpc<F: Future>(method: &str, diagnostics_dir: &Path, fut: F) -> F::Output {
    let started = Instant::now();
    let sample_wanted = !is_long_running(method);
    tokio::pin!(fut);
    let sample_timer = tokio::time::sleep(SLOW_RPC_SAMPLE_AFTER);
    tokio::pin!(sample_timer);
    let mut timer_fired = false;

    let output = loop {
        tokio::select! {
            output = &mut fut => break output,
            () = &mut sample_timer, if !timer_fired => {
                timer_fired = true;
                tracing::error!(
                    method,
                    elapsed_ms = started.elapsed().as_millis(),
                    "RPC still running; most client requests time out at 30s"
                );
                if sample_wanted && claim_sample_slot(now_secs()) {
                    let dir = diagnostics_dir.to_path_buf();
                    let label = format!("slow-rpc-{}", method.replace(['.', '/'], "_"));
                    // `sample` blocks for seconds; keep it off the async workers.
                    tokio::task::spawn_blocking(move || record_process_sample(&dir, &label));
                }
            }
        }
    };

    let elapsed = started.elapsed();
    if elapsed >= SLOW_RPC_WARN_AFTER {
        tracing::warn!(method, elapsed_ms = elapsed.as_millis(), "slow RPC");
    }
    output
}

/// Records a 3-second macOS `sample` of this process into `report_dir/<label>-<unix secs>.txt`
/// and returns its path. Failures are logged; nothing is written on other platforms.
pub fn record_process_sample(report_dir: &Path, label: &str) -> Option<PathBuf> {
    record_process_sample_impl(report_dir, label)
}

#[cfg(target_os = "macos")]
fn record_process_sample_impl(report_dir: &Path, label: &str) -> Option<PathBuf> {
    if let Err(err) = std::fs::create_dir_all(report_dir) {
        tracing::error!(error = %err, dir = %report_dir.display(), "could not create diagnostics dir");
        return None;
    }
    let report_path = report_dir.join(format!("{label}-{}.txt", now_secs()));
    let status = std::process::Command::new("/usr/bin/sample")
        .arg(std::process::id().to_string())
        .arg(SAMPLE_SECONDS)
        .arg("-mayDie")
        .arg("-file")
        .arg(&report_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    match status {
        Ok(exit) if exit.success() => {
            tracing::error!(report = %report_path.display(), "wrote process sample");
            Some(report_path)
        }
        Ok(exit) => {
            tracing::error!(%exit, label, "`sample` failed");
            None
        }
        Err(err) => {
            tracing::error!(error = %err, label, "could not run `sample`");
            None
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn record_process_sample_impl(_report_dir: &Path, _label: &str) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_running_methods_are_not_sampled() {
        assert!(is_long_running("git.push"));
        assert!(is_long_running("agent.install.start"));
        assert!(is_long_running("thread.generate_title"));
        assert!(!is_long_running("project.add"));
        assert!(!is_long_running("thread.list"));
        assert!(!is_long_running("turn.send"));
    }

    #[test]
    fn sample_slot_respects_the_cooldown() {
        LAST_SAMPLE_SECS.store(0, Ordering::Relaxed);
        assert!(claim_sample_slot(1_000));
        assert!(!claim_sample_slot(1_001));
        assert!(!claim_sample_slot(1_000 + SAMPLE_COOLDOWN.as_secs() - 1));
        assert!(claim_sample_slot(1_000 + SAMPLE_COOLDOWN.as_secs()));
    }

    #[tokio::test]
    async fn watch_rpc_returns_the_dispatch_output() {
        let dir = std::env::temp_dir();
        let value = watch_rpc("project.list", &dir, async { 7 }).await;
        assert_eq!(value, 7);
    }
}
