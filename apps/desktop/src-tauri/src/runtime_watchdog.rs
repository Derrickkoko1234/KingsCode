//! Watches the shared Tokio runtime from a plain OS thread and records evidence when it stops
//! making progress.
//!
//! A stalled runtime (every worker blocked in synchronous code, or nobody driving the I/O
//! reactor) makes every daemon RPC time out while the process looks idle. Logs go to stderr,
//! which is lost when the app is opened from Finder, so on a stall this samples the whole
//! process with macOS `sample` into `<data dir>/diagnostics/` for later symbolication against
//! the release build's dSYM.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Time between two healthy probes.
const PROBE_INTERVAL: Duration = Duration::from_secs(5);
/// How long a probe may go unanswered before the runtime counts as stalled. Well under the
/// web client's 30s RPC timeout, so the evidence is captured while requests are still failing.
const STALL_THRESHOLD: Duration = Duration::from_secs(10);
/// Seconds `sample` records for.
#[cfg(target_os = "macos")]
const SAMPLE_SECONDS: &str = "3";

/// Starts the watchdog thread. It runs for the life of the process; failing to start it only
/// logs, because the app works without it.
pub fn spawn(runtime: tokio::runtime::Handle, data_dir: PathBuf) {
    let started = std::thread::Builder::new()
        .name("kingscode-runtime-watchdog".to_string())
        .spawn(move || watch(&runtime, &data_dir.join("diagnostics")));
    if let Err(err) = started {
        tracing::warn!(error = %err, "could not start the runtime watchdog");
    }
}

fn watch(runtime: &tokio::runtime::Handle, report_dir: &Path) {
    loop {
        std::thread::sleep(PROBE_INTERVAL);
        let probe = start_probe(runtime);
        if probe.recv_timeout(STALL_THRESHOLD).is_ok() {
            continue;
        }

        let stalled_at = Instant::now();
        tracing::error!(
            threshold_ms = STALL_THRESHOLD.as_millis(),
            "Tokio runtime stalled: a timer task did not run; sampling the process"
        );
        record_process_sample(report_dir);
        // Wait on the same probe instead of starting more, so a long stall does not pile up
        // tasks or samples; one report per stall is enough.
        if probe.recv().is_ok() {
            tracing::warn!(
                stalled_ms = (stalled_at.elapsed() + STALL_THRESHOLD).as_millis(),
                "Tokio runtime recovered"
            );
        } else {
            // The runtime shut down and dropped the probe task.
            return;
        }
    }
}

/// Spawns a task that needs both a free worker and the timer/I-O driver (a sleep only wakes
/// when some worker polls the driver), and returns the channel it reports on.
fn start_probe(runtime: &tokio::runtime::Handle) -> mpsc::Receiver<()> {
    let (done_tx, done_rx) = mpsc::channel();
    runtime.spawn(async move {
        tokio::time::sleep(Duration::from_millis(1)).await;
        let _ = done_tx.send(());
    });
    done_rx
}

#[cfg(target_os = "macos")]
fn record_process_sample(report_dir: &Path) {
    use std::time::{SystemTime, UNIX_EPOCH};

    if let Err(err) = std::fs::create_dir_all(report_dir) {
        tracing::error!(error = %err, dir = %report_dir.display(), "could not create diagnostics dir");
        return;
    }
    let seconds_since_epoch = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs(),
        Err(_) => 0,
    };
    let report_path = report_dir.join(format!("runtime-stall-{seconds_since_epoch}.txt"));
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
            tracing::error!(report = %report_path.display(), "wrote runtime stall sample");
        }
        Ok(exit) => tracing::error!(%exit, "`sample` failed while recording a runtime stall"),
        Err(err) => tracing::error!(error = %err, "could not run `sample` for a runtime stall"),
    }
}

#[cfg(not(target_os = "macos"))]
fn record_process_sample(_report_dir: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn single_worker_runtime() -> Option<tokio::runtime::Runtime> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .ok()
    }

    #[test]
    fn probe_answers_on_a_healthy_runtime() {
        let Some(runtime) = single_worker_runtime() else {
            panic!("could not build a test runtime");
        };
        let probe = start_probe(runtime.handle());
        assert!(probe.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn probe_goes_unanswered_while_every_worker_is_blocked() {
        let Some(runtime) = single_worker_runtime() else {
            panic!("could not build a test runtime");
        };
        let (release_tx, release_rx) = mpsc::channel::<()>();
        // Blocks the only worker synchronously, the way a stuck lock would.
        runtime.spawn(async move {
            let _ = release_rx.recv();
        });
        let probe = start_probe(runtime.handle());
        assert!(probe.recv_timeout(Duration::from_millis(300)).is_err());

        let _ = release_tx.send(());
        assert!(probe.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
