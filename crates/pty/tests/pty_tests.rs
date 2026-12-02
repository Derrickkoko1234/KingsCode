use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use kingscode_core::{CoreDb, CoreStore};
use kingscode_env::EnvResolver;
use kingscode_pty::{PtyError, PtyLifecycleUpdate, PtyManager, PtySessionConfig};
use tempfile::tempdir;

fn ok_or_panic<T, E: std::fmt::Display>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err}"),
    }
}

/// Windows' ConPTY asks the terminal for the cursor position (`ESC[6n`) and holds the shell until
/// it gets an answer. The app's terminal replies; tests have no terminal, so they reply here.
/// Returns whether `chunk` carried the query (and it was answered).
fn answer_cursor_query(mgr: &PtyManager, pty_id: &str, chunk: &str) -> bool {
    if !chunk.contains("\u{1b}[6n") {
        return false;
    }
    ok_or_panic(
        mgr.write_bytes(pty_id, b"\x1b[1;1R".to_vec()),
        "answer cursor position query",
    );
    true
}

/// Enter for the platform's interactive shell.
const NEWLINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

async fn setup_manager(initial_credit: usize) -> (tempfile::TempDir, CoreStore, Arc<PtyManager>) {
    let dir = ok_or_panic(tempdir(), "create tempdir");
    let db = ok_or_panic(CoreDb::open(dir.path()).await, "open CoreDb");
    let store = CoreStore::new(db);
    let env = EnvResolver::new(dir.path().to_path_buf(), Vec::new());
    let mgr = PtyManager::with_initial_credit(store.clone(), env, initial_credit);
    (dir, store, mgr)
}

#[tokio::test]
async fn spawns_shell_writes_echo_resizes_and_cleans_up_processes() {
    let (dir, store, mgr) = setup_manager(256 * 1024).await;
    let work_dir = ok_or_panic(tempdir(), "work dir");

    let mut handle = ok_or_panic(
        mgr.attach(
            PtySessionConfig {
                thread_id: "thread-pty-1".to_string(),
                terminal_id: "term-1".to_string(),
                cwd: work_dir.path().to_string_lossy().into_owned(),
                worktree_path: None,
                cols: 80,
                rows: 24,
                env: BTreeMap::new(),
                label: None,
            },
            true,
            None,
        )
        .await,
        "attach pty",
    );

    assert_eq!(handle.snapshot.status, "running");
    assert_eq!(handle.snapshot.cols, 80);
    assert_eq!(handle.snapshot.rows, 24);
    assert!(handle.snapshot.pid.is_some());

    // Process row should be registered in SQLite.
    let summaries = mgr.list_summaries();
    assert_eq!(summaries.len(), 1);
    let first_summary = match summaries.first() {
        Some(s) => s,
        None => panic!("expected one PTY summary"),
    };
    assert_eq!(first_summary.thread_id, "thread-pty-1");

    ok_or_panic(mgr.resize(&handle.pty_id, 120, 40), "resize pty");
    let echo_command = format!("echo KINGSCODE_PTY_OK{NEWLINE}");
    ok_or_panic(
        mgr.write_bytes(&handle.pty_id, echo_command.as_bytes().to_vec()),
        "write echo command",
    );

    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), handle.output_rx.recv()).await {
            Ok(Some(chunk)) => {
                let text = String::from_utf8_lossy(&chunk).into_owned();
                // A shell held by ConPTY never saw the command: answer, then send it again.
                if answer_cursor_query(&mgr, &handle.pty_id, &text) {
                    ok_or_panic(
                        mgr.write_bytes(&handle.pty_id, echo_command.as_bytes().to_vec()),
                        "rewrite echo command",
                    );
                }
                collected.push_str(&text);
                if collected.contains("KINGSCODE_PTY_OK") {
                    break;
                }
            }
            Ok(None) => break,
            Err(_) => continue,
        }
    }
    assert!(
        collected.contains("KINGSCODE_PTY_OK"),
        "expected echo output, got: {collected}"
    );

    let mut saw_resize = false;
    while let Ok(ev) = handle.event_rx.try_recv() {
        if let PtyLifecycleUpdate::Activity { cols, rows, .. } = ev
            && cols == 120
            && rows == 40
        {
            saw_resize = true;
        }
    }
    assert!(saw_resize, "expected Activity resize event");

    mgr.shutdown_all().await;
    assert!(mgr.list_summaries().is_empty());

    // `close` unregisters the tracked SQLite row cleanly; verify database still closes cleanly.
    drop(dir);
    store.db().close().await;
}

#[tokio::test]
async fn credit_backpressure_stalls_without_dropping_bytes_until_replenished() {
    let (_dir, store, mgr) = setup_manager(256).await;
    let work_dir = ok_or_panic(tempdir(), "work dir");

    let mut handle = ok_or_panic(
        mgr.attach(
            PtySessionConfig {
                thread_id: "thread-pty-credit".to_string(),
                terminal_id: "term-1".to_string(),
                cwd: work_dir.path().to_string_lossy().into_owned(),
                worktree_path: None,
                cols: 80,
                rows: 24,
                env: BTreeMap::new(),
                label: None,
            },
            true,
            None,
        )
        .await,
        "attach credit pty",
    );

    // Emit ~90 KiB of numbered lines: more than one coalesced batch (32 KiB) can carry, so the
    // batch that spends the 256-byte credit can never contain the last line, however the OS
    // happens to split the output (Linux PTYs often deliver the echo and a small burst together).
    let cmd = format!("python3 -c 'for i in range(6000): print(f\"LINE_{{i:04d}}_END\")'{NEWLINE}");
    let fallback_cmd = if cfg!(windows) {
        "0..5999 | ForEach-Object { 'LINE_{0:D4}_END' -f $_ }\r\n"
    } else {
        "i=0; while [ $i -lt 6000 ]; do printf 'LINE_%04d_END\\n' $i; i=$((i+1)); done\n"
    };
    // Windows PowerShell 5.1 mangles the embedded quotes it passes to native programs, so the
    // python one-liner is only used on unix.
    let script = if !cfg!(windows)
        && std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    {
        cmd.as_str()
    } else {
        fallback_cmd
    };
    ok_or_panic(
        mgr.write_bytes(&handle.pty_id, script.as_bytes().to_vec()),
        "write numbered generator",
    );

    // Drain initial window, verify stream pauses rather than dropping later lines.
    let mut total = String::new();
    let mut answered_query = false;
    let initial_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < initial_deadline {
        match tokio::time::timeout(Duration::from_millis(120), handle.output_rx.recv()).await {
            Ok(Some(chunk)) => {
                let text = String::from_utf8_lossy(&chunk).into_owned();
                // A shell held by ConPTY never saw the script: answer, then send it again.
                if !answered_query && answer_cursor_query(&mgr, &handle.pty_id, &text) {
                    answered_query = true;
                    ok_or_panic(
                        mgr.write_bytes(&handle.pty_id, script.as_bytes().to_vec()),
                        "rewrite numbered generator",
                    );
                    total.clear();
                    continue;
                }
                total.push_str(&text);
            }
            Ok(None) => break,
            Err(_) => {
                if !total.is_empty() {
                    break;
                }
            }
        }
    }
    assert!(
        !total.contains("LINE_5999_END"),
        "stream should pause on zero credit"
    );

    // Replenish credit until all 6000 lines arrive intact.
    // Generous: ConPTY on Windows re-renders the output, which is much slower than unix PTYs.
    let resume_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while tokio::time::Instant::now() < resume_deadline && !total.contains("LINE_5999_END") {
        let _ = mgr.credit(&handle.pty_id, 2048);
        match tokio::time::timeout(Duration::from_millis(200), handle.output_rx.recv()).await {
            Ok(Some(chunk)) => total.push_str(&String::from_utf8_lossy(&chunk)),
            Ok(None) => break,
            Err(_) => continue,
        }
    }

    assert!(
        total.contains("LINE_0000_END") && total.contains("LINE_5999_END"),
        "expected intact output from LINE_0000_END to LINE_5999_END, got tail: {:?}",
        total.get(total.len().saturating_sub(200)..)
    );

    mgr.shutdown_all().await;
    store.db().close().await;
}

#[tokio::test]
async fn rejects_missing_cwd() {
    let (_dir, store, mgr) = setup_manager(256 * 1024).await;
    let res = mgr
        .open_or_get(PtySessionConfig {
            thread_id: "t1".to_string(),
            terminal_id: "term-1".to_string(),
            cwd: "/definitely/missing/kings_code_pty_dir".to_string(),
            worktree_path: None,
            cols: 80,
            rows: 24,
            env: BTreeMap::new(),
            label: None,
        })
        .await;
    assert!(matches!(res, Err(PtyError::CwdNotFound(_))));
    store.db().close().await;
}
