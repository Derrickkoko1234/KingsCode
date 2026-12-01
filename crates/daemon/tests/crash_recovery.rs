//! Integration tests for 3-worktree parallel execution, abrupt crash recovery
//! (`reconcile_on_startup`), and large diff / blob-spill stress paths.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use kingscode_agents::AgentManager;
use kingscode_agents::process::capture_leader_start_time;
use kingscode_core::queue::NewQueuedMessage;
use kingscode_core::{BLOB_SPILL_THRESHOLD_BYTES, CoreDb, CoreStore, reconcile_on_startup};
use kingscode_env::EnvResolver;
use kingscode_git::{
    CheckpointCaptureResult, GitRunner, capture_checkpoint, compute_checkpoint_unified_diff, diff,
    worktree,
};
use kingscode_protocol::{
    AppSettings, DurableEvent, ProjectAddParams, ProviderKind, ThreadCreateParams, ThreadStatus,
    TurnStatus, WorkspaceMode,
};
use kingscode_pty::{PtyManager, PtySessionConfig};
use kingscode_test_fixtures::{fake_acp_agent_bin_path, fake_claude_cli_bin_path};
use serde_json::json;

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

fn some_or_panic<T>(opt: Option<T>, ctx: &str) -> T {
    match opt {
        Some(val) => val,
        None => panic!("{ctx}: unexpected None"),
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = ok_or_panic(
        Command::new("git")
            .args([
                "-c",
                "user.name=KingsCode Test",
                "-c",
                "user.email=test@kingscode.local",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output(),
        "run git",
    );
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn is_pid_alive(pid: i64) -> bool {
    if pid <= 0 {
        return false;
    }
    let output = ok_or_panic(
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
        "run kill -0",
    );
    output.success()
}

fn query_tracked_processes(db_path: &Path) -> Vec<(i64, i64)> {
    let output = ok_or_panic(
        Command::new("sqlite3")
            .arg(db_path)
            .arg("SELECT leader_pid, pgid FROM processes;")
            .output(),
        "run sqlite3",
    );
    assert!(
        output.status.success(),
        "sqlite3 failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut rows = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((pid_str, pgid_str)) = trimmed.split_once('|') else {
            panic!("unexpected sqlite3 row: {trimmed}");
        };
        let leader_pid = ok_or_panic(pid_str.parse::<i64>(), "parse leader_pid");
        let pgid = ok_or_panic(pgid_str.parse::<i64>(), "parse pgid");
        rows.push((leader_pid, pgid));
    }
    rows
}

#[tokio::test]
async fn three_parallel_worktrees_crash_recovery_reaps_orphans_and_preserves_state() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let repo_dir = ok_or_panic(tempfile::tempdir(), "repo tempdir");
    let worktrees_dir = ok_or_panic(tempfile::tempdir(), "worktrees tempdir");

    git(repo_dir.path(), &["init", "-q", "-b", "main"]);
    ok_or_panic(
        std::fs::write(repo_dir.path().join("README.md"), "# KingsCode\n"),
        "write README.md",
    );
    git(repo_dir.path(), &["add", "README.md"]);
    git(repo_dir.path(), &["commit", "-q", "-m", "initial commit"]);

    let data_path = data_dir.path().to_path_buf();
    let repo_path = repo_dir.path().to_path_buf();
    let worktrees_path = worktrees_dir.path().to_path_buf();

    // Run the pre-crash workload on an isolated Tokio runtime and terminate it via
    // `shutdown_background()` while `AgentManager` / `PtyManager` are still alive so
    // session actors never run graceful `shutdown()` (simulating an abrupt SIGKILL).
    let (mut sleep_child, sleep_pid_i64, thread_ids, worktree_paths, queued_tid) = ok_or_panic(
        tokio::task::spawn_blocking(move || {
            let crash_rt = ok_or_panic(
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build(),
                "build crash runtime",
            );
            let (
                agent_manager,
                pty_manager,
                store,
                db,
                sleep_child,
                sleep_pid_i64,
                thread_ids,
                worktree_paths,
                queued_tid,
            ) = crash_rt.block_on(async move {
                let db = ok_or_panic(CoreDb::open(&data_path).await, "CoreDb::open");
                let store = CoreStore::new(db.clone());
                let env_resolver =
                    EnvResolver::new(data_path.clone(), AppSettings::default().acp_agents);
                let agent_manager =
                    AgentManager::new(store.clone(), Arc::clone(&env_resolver), None);
                let pty_manager = PtyManager::new(store.clone(), Arc::clone(&env_resolver));

                let fake_acp = ok_or_panic(fake_acp_agent_bin_path(), "fake-acp-agent");
                let fake_claude = ok_or_panic(fake_claude_cli_bin_path(), "fake-claude-cli");
                agent_manager.set_agent_override(
                    "opencode",
                    fake_acp.to_string_lossy().into_owned(),
                    Vec::new(),
                );
                agent_manager.set_agent_override(
                    "claude-code",
                    fake_claude.to_string_lossy().into_owned(),
                    Vec::new(),
                );

                let project = ok_or_panic(
                    store
                        .add_project(ProjectAddParams {
                            id: None,
                            root_path: repo_path.to_string_lossy().into_owned(),
                            name: Some("ParallelCrashRepo".to_string()),
                            setup_script: None,
                        })
                        .await,
                    "add_project",
                );

                let runner = GitRunner::new();
                let env_map = env_resolver.current_env();

                let mut thread_ids = Vec::new();
                let mut worktree_paths = Vec::new();

                for idx in 0..3usize {
                    let thread_id = format!("wt-thread-{idx}");
                    let branch_name = format!("kc/test-branch-{idx}");
                    let created = ok_or_panic(
                        worktree::create_worktree(
                            &runner,
                            &repo_path,
                            &env_map,
                            &worktrees_path,
                            &thread_id,
                            "main",
                            Some(&branch_name),
                            None,
                            None,
                            false,
                        )
                        .await,
                        "create_worktree",
                    );

                    let (provider, agent_id) = if idx == 2 {
                        (ProviderKind::ClaudeCode, "claude-code")
                    } else {
                        (ProviderKind::Acp, "opencode")
                    };

                    let thread = ok_or_panic(
                        store
                            .create_thread(
                                ThreadCreateParams {
                                    id: Some(thread_id.clone()),
                                    project_id: project.id.clone(),
                                    title: Some(format!("Worktree {idx}")),
                                    provider: Some(provider),
                                    provider_agent_id: Some(agent_id.to_string()),
                                    model: None,
                                    workspace_mode: Some(WorkspaceMode::Worktree),
                                    runtime_mode: None,
                                    interaction_mode: None,
                                    branch: Some(created.branch),
                                    base_ref: Some(created.base_ref),
                                    worktree_path: Some(created.path.clone()),
                                    start_from_origin: None,
                                    initial_message: None,
                                    worktree_submodules: None,
                                },
                                agent_id,
                            )
                            .await,
                        "create_thread",
                    );
                    thread_ids.push(thread.id);
                    worktree_paths.push(created.path);
                }

                // Start 3 parallel active turns (2 slow turns + 1 waiting on approval) and 3 PTYs.
                let prompts = ["trigger_slow", "trigger_slow", "trigger_permission_cmd:ls"];
                for (idx, thread_id) in thread_ids.iter().enumerate() {
                    let prompt = match prompts.get(idx) {
                        Some(p) => *p,
                        None => "trigger_slow",
                    };
                    let wt_path = some_or_panic(worktree_paths.get(idx), "wt_path").clone();
                    ok_or_panic(
                        agent_manager
                            .send_turn(
                                thread_id,
                                prompt.to_string(),
                                Vec::new(),
                                None,
                                Vec::new(),
                                None,
                                None,
                                None,
                            )
                            .await,
                        "send_turn",
                    );
                    ok_or_panic(
                        pty_manager
                            .open_or_get(PtySessionConfig {
                                thread_id: thread_id.clone(),
                                terminal_id: format!("term-{idx}"),
                                cwd: wt_path.clone(),
                                worktree_path: Some(wt_path),
                                cols: 80,
                                rows: 24,
                                env: BTreeMap::new(),
                                label: None,
                            })
                            .await,
                        "open_or_get pty",
                    );
                }

                // Enqueue a follow-up message on thread 0 so we verify queues are NOT auto-drained.
                let queued_tid = some_or_panic(thread_ids.first(), "first thread_id").clone();
                ok_or_panic(
                    store
                        .enqueue_message(
                            &queued_tid,
                            NewQueuedMessage {
                                text: "queued-after-crash".to_string(),
                                attachments: Vec::new(),
                                message_id: None,
                                model: None,
                                config_values: Vec::new(),
                                provider_text: None,
                                context_json: None,
                                provider_agent_id: None,
                            },
                            false,
                        )
                        .await,
                    "enqueue_message",
                );

                // Wait until the Claude thread reaches WaitingApproval and all 6 processes are tracked.
                let approval_tid = some_or_panic(thread_ids.get(2), "third thread_id").clone();
                let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                loop {
                    let approvals = ok_or_panic(
                        store.list_pending_approvals(Some(&approval_tid)).await,
                        "list_pending_approvals",
                    );
                    let tracked = query_tracked_processes(db.db_path());
                    if !approvals.is_empty() && tracked.len() >= 6 {
                        break;
                    }
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "timed out waiting for parallel turns/approvals/processes: approvals={}, tracked={}",
                        approvals.len(),
                        tracked.len()
                    );
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }

                // Verify >= 3 active tracked processes exist in SQLite and are alive in the OS.
                let tracked_before = query_tracked_processes(db.db_path());
                assert!(
                    tracked_before.len() >= 3,
                    "expected >= 3 tracked processes, got {tracked_before:?}"
                );
                let alive_count = tracked_before
                    .iter()
                    .filter(|(pid, _)| is_pid_alive(*pid))
                    .count();
                assert!(
                    alive_count >= 3,
                    "expected >= 3 alive tracked processes, got {alive_count} from {tracked_before:?}"
                );

                // Spawn a dedicated detached sleep process group registered in SQLite `processes`
                // so even if dropping runtime futures reaps Tokio `kill_on_drop` children, we prove
                // `reconcile_on_startup` genuinely kills surviving OS process groups matching
                // `(leader_pid, leader_start_time)`.
                let mut sleep_cmd = Command::new("sh");
                sleep_cmd
                    .args(["-c", "sleep 60"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(unix)]
                {
                    use std::os::unix::process::CommandExt;
                    sleep_cmd.process_group(0);
                }
                let sleep_child = ok_or_panic(sleep_cmd.spawn(), "spawn detached sleep");
                let sleep_pid_u32 = sleep_child.id();
                let sleep_pid_i64 = i64::from(sleep_pid_u32);
                let sleep_start_time = capture_leader_start_time(sleep_pid_u32);
                ok_or_panic(
                    store
                        .register_process(
                            None,
                            "orphan-sleep",
                            sleep_pid_i64,
                            sleep_pid_i64,
                            sleep_start_time,
                        )
                        .await,
                    "register sleep process",
                );
                assert!(is_pid_alive(sleep_pid_i64));

                ok_or_panic(db.checkpoint_and_optimize().await, "checkpoint WAL");
                (
                    agent_manager,
                    pty_manager,
                    store,
                    db,
                    sleep_child,
                    sleep_pid_i64,
                    thread_ids,
                    worktree_paths,
                    queued_tid,
                )
            });

            // Abandon all spawned actor tasks without calling graceful `shutdown()`, then drop.
            crash_rt.shutdown_background();
            drop(agent_manager);
            drop(pty_manager);
            drop(store);
            drop(db);

            (
                sleep_child,
                sleep_pid_i64,
                thread_ids,
                worktree_paths,
                queued_tid,
            )
        })
        .await,
        "join crash simulation",
    );

    // Boot fresh CoreStore on the same data_dir and run crash reconciliation.
    let fresh_db = ok_or_panic(CoreDb::open(data_dir.path()).await, "reopen CoreDb");
    let fresh_store = CoreStore::new(fresh_db.clone());
    let report = ok_or_panic(
        reconcile_on_startup(&fresh_store).await,
        "reconcile_on_startup",
    );

    assert!(
        report.reaped_processes >= 1,
        "expected >= 1 reaped process, got {report:?}"
    );
    assert!(
        report.interrupted_turns >= 3,
        "expected >= 3 interrupted turns, got {report:?}"
    );
    assert!(
        report.expired_approvals >= 1,
        "expected >= 1 expired approval, got {report:?}"
    );
    assert!(
        report.reset_threads >= 3,
        "expected >= 3 reset threads, got {report:?}"
    );

    // Reap our own direct child handle (now killed by reconcile_on_startup) so it does not remain
    // a zombie, and verify the OS PID is dead.
    let reap_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        match sleep_child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                assert!(
                    tokio::time::Instant::now() < reap_deadline,
                    "sleep orphan process {sleep_pid_i64} was not killed by reconcile_on_startup"
                );
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(err) => panic!("try_wait sleep_child failed: {err}"),
        }
    }
    assert!(
        !is_pid_alive(sleep_pid_i64),
        "sleep orphan PID {sleep_pid_i64} should be dead after reap"
    );

    // All tracked processes rows are cleared after reconciliation.
    assert!(query_tracked_processes(fresh_db.db_path()).is_empty());

    // All 3 threads are reset to Idle, all turns are Interrupted, pending approvals are Expired.
    for thread_id in &thread_ids {
        let thread = ok_or_panic(fresh_store.get_thread(thread_id).await, "get_thread");
        assert_eq!(thread.status, ThreadStatus::Idle);
        let turns = ok_or_panic(fresh_store.list_turns(thread_id).await, "list_turns");
        assert!(!turns.is_empty());
        assert!(turns.iter().all(|t| t.status == TurnStatus::Interrupted));
    }

    let pending_after = ok_or_panic(
        fresh_store.list_pending_approvals(None).await,
        "list_pending_approvals",
    );
    assert!(pending_after.is_empty());
    let expired_row = ok_or_panic(
        Command::new("sqlite3")
            .arg(fresh_db.db_path())
            .arg("SELECT COUNT(*) FROM pending_approvals WHERE status = 'expired';")
            .output(),
        "query expired approvals",
    );
    let expired_count = String::from_utf8_lossy(&expired_row.stdout)
        .trim()
        .parse::<i64>()
        .ok();
    assert!(
        expired_count.is_some_and(|n| n >= 1),
        "expected expired approval row, got {expired_count:?}"
    );

    // Queued message is preserved and NOT auto-drained on boot.
    let queued = ok_or_panic(
        fresh_store.list_queued_messages(&queued_tid).await,
        "list_queued_messages",
    );
    assert_eq!(queued.len(), 1);
    assert_eq!(
        queued.first().map(|q| q.text.as_str()),
        Some("queued-after-crash")
    );

    // All 3 worktree directories still exist on disk and remain locked in `git worktree list --porcelain`.
    for wt_path in &worktree_paths {
        assert!(Path::new(wt_path).is_dir(), "missing worktree {wt_path}");
    }
    let porcelain = git(repo_dir.path(), &["worktree", "list", "--porcelain"]);
    let locked_count = porcelain
        .lines()
        .filter(|line| line.starts_with("locked"))
        .count();
    assert_eq!(
        locked_count, 3,
        "expected 3 locked worktrees in porcelain:\n{porcelain}"
    );

    fresh_db.close().await;
}

#[tokio::test]
async fn stress_10k_line_diff_and_50k_line_blob_spill() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let repo_dir = ok_or_panic(tempfile::tempdir(), "repo tempdir");

    git(repo_dir.path(), &["init", "-q", "-b", "main"]);
    let big_file = repo_dir.path().join("big.txt");

    let mut initial_lines = String::with_capacity(10_000 * 24);
    for idx in 0..10_000usize {
        initial_lines.push_str(&format!("original-line-{idx:05}\n"));
    }
    ok_or_panic(std::fs::write(&big_file, &initial_lines), "write initial");
    git(repo_dir.path(), &["add", "big.txt"]);
    git(repo_dir.path(), &["commit", "-q", "-m", "commit 10k lines"]);
    let base_sha = git(repo_dir.path(), &["rev-parse", "HEAD"])
        .trim()
        .to_string();

    // Modify/insert 10,000 lines across the file.
    let mut modified_lines = String::with_capacity(20_000 * 28);
    for idx in 0..10_000usize {
        modified_lines.push_str(&format!("modified-line-{idx:05}\n"));
        modified_lines.push_str(&format!("inserted-extra-{idx:05}\n"));
    }
    ok_or_panic(std::fs::write(&big_file, &modified_lines), "write modified");

    let runner = GitRunner::new();
    let env_map = BTreeMap::new();

    // 1. `diff_preview` on the 10k-line diff.
    let sources = ok_or_panic(
        diff::diff_preview(
            &runner,
            repo_dir.path(),
            &env_map,
            None,
            None,
            None,
            false,
            Some("working-tree"),
            false,
            None,
        )
        .await,
        "diff_preview",
    );
    let source = some_or_panic(sources.first(), "working-tree diff source");
    assert!(!source.diff.is_empty());
    let file_stat = some_or_panic(
        source.files.iter().find(|f| f.path == "big.txt"),
        "big.txt file stat",
    );
    assert!(
        file_stat.additions >= 10_000,
        "expected >= 10k additions, got {}",
        file_stat.additions
    );

    // 2. `capture_checkpoint` + `compute_checkpoint_unified_diff` (unclamped and clamped).
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: repo_dir.path().to_string_lossy().into_owned(),
                name: Some("StressRepo".to_string()),
                setup_script: None,
            })
            .await,
        "add_project",
    );
    let thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id.clone(),
                    title: Some("Stress".to_string()),
                    provider: Some(ProviderKind::ClaudeCode),
                    provider_agent_id: Some("claude-code".to_string()),
                    model: None,
                    workspace_mode: None,
                    runtime_mode: None,
                    interaction_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                },
                "claude-code",
            )
            .await,
        "create_thread",
    );
    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");

    let post_sha = match ok_or_panic(
        capture_checkpoint(&runner, None, repo_dir.path(), &thread.id, "post").await,
        "capture_checkpoint",
    ) {
        CheckpointCaptureResult::Captured { commit_sha, .. } => commit_sha,
        other => panic!("expected Captured checkpoint, got {other:?}"),
    };

    let (full_diff, full_truncated) = ok_or_panic(
        compute_checkpoint_unified_diff(
            &runner,
            repo_dir.path(),
            &base_sha,
            &post_sha,
            false,
            4 * 1024 * 1024,
        )
        .await,
        "compute_checkpoint_unified_diff full",
    );
    assert!(!full_truncated);
    assert!(full_diff.contains("big.txt"));
    assert!(full_diff.contains("+inserted-extra-09999"));

    let max_clamped = 8 * 1024;
    let (clamped_diff, was_truncated) = ok_or_panic(
        compute_checkpoint_unified_diff(
            &runner,
            repo_dir.path(),
            &base_sha,
            &post_sha,
            false,
            max_clamped,
        )
        .await,
        "compute_checkpoint_unified_diff clamped",
    );
    assert!(was_truncated);
    assert!(clamped_diff.len() <= max_clamped + 128);

    // 3. 50,000-line (~2 MB) tool output spill to `<data_dir>/blobs/` via `append_durable_event`.
    let mut big_output = String::with_capacity(50_000 * 44);
    for idx in 0..50_000usize {
        big_output.push_str(&format!("tool-output-line-{idx:05}-padding-abcdefghij\n"));
    }
    assert!(big_output.len() > 1_500_000);
    assert!(big_output.len() > BLOB_SPILL_THRESHOLD_BYTES);

    let event_record = ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::ToolCallFinished {
                    thread_id: thread.id.clone(),
                    turn_id: turn.id.clone(),
                    call_id: "call-stress-1".to_string(),
                    status: "completed".to_string(),
                    output: Some(big_output.clone()),
                    raw_output: Some(json!({ "payload": big_output.clone() })),
                    images: Vec::new(),
                },
            )
            .await,
        "append_durable_event",
    );

    let (stored_output, stored_raw_output) = match &event_record.event {
        DurableEvent::ToolCallFinished {
            output, raw_output, ..
        } => (output, raw_output),
        other => panic!("expected ToolCallFinished, got {other:?}"),
    };

    let output_text = some_or_panic(stored_output.as_deref(), "spilled output text");
    let marker = "...[truncated; full output in blob ";
    let marker_idx = some_or_panic(output_text.find(marker), "blob marker in spilled output");
    let rest = some_or_panic(
        output_text.get(marker_idx + marker.len()..),
        "blob id slice",
    );
    let text_blob_id = some_or_panic(rest.strip_suffix(']'), "strip closing bracket");

    let raw_obj = some_or_panic(stored_raw_output.as_ref(), "spilled raw_output");
    assert_eq!(raw_obj.get("truncated"), Some(&json!(true)));
    let raw_blob_id = some_or_panic(
        raw_obj.get("blobId").and_then(|v| v.as_str()),
        "raw_output blobId",
    );

    // Stored `thread_events.payload_json` stays compact (< 16 KiB).
    let stored_json_len = ok_or_panic(
        Command::new("sqlite3")
            .arg(db.db_path())
            .arg(format!(
                "SELECT length(payload_json) FROM thread_events WHERE thread_id = '{}' AND seq = {};",
                thread.id, event_record.seq
            ))
            .output(),
        "query payload_json length",
    );
    let payload_bytes = some_or_panic(
        String::from_utf8_lossy(&stored_json_len.stdout)
            .trim()
            .parse::<usize>()
            .ok(),
        "parse payload_json length",
    );
    assert!(
        payload_bytes < 16 * 1024,
        "expected compact payload_json (<16 KiB), got {payload_bytes}"
    );

    // Both blob files exist under `<data_dir>/blobs/<thread_id>/` and chunked reads reconstruct
    // the exact 50,000-line payload.
    let text_blob_rec = ok_or_panic(store.get_blob(text_blob_id).await, "get text blob");
    let text_blob_path = ok_or_panic(store.blob_abs_path(&text_blob_rec), "text blob abs path");
    assert!(text_blob_path.starts_with(data_dir.path().join("blobs")));
    assert!(text_blob_path.is_file());

    let raw_blob_rec = ok_or_panic(store.get_blob(raw_blob_id).await, "get raw blob");
    let raw_blob_path = ok_or_panic(store.blob_abs_path(&raw_blob_rec), "raw blob abs path");
    assert!(raw_blob_path.is_file());

    let mut reconstructed = Vec::with_capacity(big_output.len());
    let mut offset = 0u64;
    let chunk_size = 256 * 1024usize;
    loop {
        let (_, chunk) = ok_or_panic(
            store
                .read_blob_range(text_blob_id, offset, chunk_size)
                .await,
            "read_blob_range",
        );
        if chunk.is_empty() {
            break;
        }
        let len_u64 = ok_or_panic(u64::try_from(chunk.len()), "chunk len u64");
        offset = offset.saturating_add(len_u64);
        reconstructed.extend_from_slice(&chunk);
    }
    assert_eq!(reconstructed.len(), big_output.len());
    assert_eq!(
        ok_or_panic(String::from_utf8(reconstructed), "utf8 reconstruct"),
        big_output
    );

    db.close().await;
}

#[tokio::test]
async fn reconcile_expires_unanswered_user_inputs_and_appends_resolved_event() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());

    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("ReconcileUserInputRepo".to_string()),
                setup_script: None,
            })
            .await,
        "add_project",
    );
    let thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id,
                    title: Some("UserInput Reconcile".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    runtime_mode: None,
                    interaction_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                },
                "opencode",
            )
            .await,
        "create_thread",
    );
    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");
    let pending = ok_or_panic(
        store
            .insert_pending_user_input(
                &thread.id,
                Some(&turn.id),
                "Which environment?",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "env": { "type": "string", "enum": ["dev", "prod"] }
                    }
                }),
            )
            .await,
        "insert_pending_user_input",
    );
    ok_or_panic(
        store
            .update_thread_status(&thread.id, ThreadStatus::WaitingApproval, None)
            .await,
        "update_thread_status",
    );
    ok_or_panic(
        store
            .append_durable_event(
                &thread.id,
                Some(&turn.id),
                DurableEvent::UserInputRequested {
                    thread_id: thread.id.clone(),
                    turn_id: Some(turn.id.clone()),
                    request_id: pending.id.clone(),
                    message: pending.message.clone(),
                    requested_schema: pending.requested_schema.clone(),
                },
            )
            .await,
        "append UserInputRequested",
    );
    db.close().await;

    let fresh_db = ok_or_panic(CoreDb::open(data_dir.path()).await, "reopen CoreDb");
    let fresh_store = CoreStore::new(fresh_db.clone());
    let report = ok_or_panic(
        reconcile_on_startup(&fresh_store).await,
        "reconcile_on_startup",
    );
    assert_eq!(report.expired_user_inputs, 1);

    let pending_after = ok_or_panic(
        fresh_store.list_pending_user_inputs(Some(&thread.id)).await,
        "list_pending_user_inputs",
    );
    assert!(pending_after.is_empty());

    let stored = ok_or_panic(
        fresh_store.get_user_input(&pending.id).await,
        "get_user_input",
    );
    assert_eq!(stored.status, kingscode_protocol::UserInputStatus::Expired);

    let replayed = ok_or_panic(
        fresh_store.subscribe_thread(&thread.id, 0).await,
        "subscribe_thread",
    );
    assert!(replayed.initial.events.iter().any(|rec| matches!(
        &rec.event,
        DurableEvent::UserInputResolved {
            request_id,
            status: kingscode_protocol::UserInputStatus::Expired,
            content: None,
            ..
        } if *request_id == pending.id
    )));
    let thread_after = ok_or_panic(fresh_store.get_thread(&thread.id).await, "get_thread");
    assert_eq!(thread_after.status, ThreadStatus::Idle);
    assert_eq!(thread_after.pending_request_kind, None);

    fresh_db.close().await;
}
