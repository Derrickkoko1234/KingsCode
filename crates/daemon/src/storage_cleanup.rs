//! Storage cleanup (Settings → Maintenance → Cleanup and Settings → Worktrees → Cleanup):
//! removes managed worktrees by the configured rules, keeping ones with local changes, and old
//! log files. Rules come from the UI's server settings (`storageCleanup`, and per project
//! `projectSettingsOverrides[<id>].worktreeCleanup`). Runs daily and on "Delete now".

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use kingscode_core::DEFAULT_HISTORY_RETENTION_MS;
use kingscode_git::runner::DEFAULT_GIT_READ_TIMEOUT;
use kingscode_git::worktree;
use kingscode_protocol::{Thread, ThreadStatus, WorkspaceMode};
use serde_json::{Value, json};
use tracing::warn;

use crate::DaemonState;
use crate::background::UiSettingsView;

const REPORT_KEY: &str = "storage_cleanup_report";
const MAX_REPORT_ENTRIES: usize = 200;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Whether `then_ms` is at least `days` days before `now_ms`. Saturating, so a huge day count
/// from settings means "not yet" instead of overflowing.
fn is_older_than(now_ms: i64, then_ms: i64, days: i64) -> bool {
    now_ms.saturating_sub(then_ms) >= days.saturating_mul(DAY_MS)
}

/// One project's worktree rules (`WorktreeCleanupRules`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRules {
    /// `any-local-files`, `uncommitted-changes` or `tracked-changes`.
    pub keep_when: String,
    pub after_days: Option<i64>,
    pub settled_after_days: Option<i64>,
    pub on_merge: bool,
    pub on_delete: bool,
    pub unchanged: bool,
}

impl WorktreeRules {
    pub fn off() -> Self {
        Self {
            keep_when: "uncommitted-changes".to_string(),
            after_days: None,
            settled_after_days: None,
            on_merge: false,
            on_delete: false,
            unchanged: false,
        }
    }

    pub fn any_enabled(&self) -> bool {
        self.after_days.is_some()
            || self.settled_after_days.is_some()
            || self.on_merge
            || self.on_delete
            || self.unchanged
    }

    fn from_value(value: Option<&Value>, fallback_keep_when: &str) -> Self {
        let get = |key: &str| value.and_then(|value| value.get(key));
        let days = |key: &str| get(key).and_then(Value::as_i64).filter(|days| *days >= 0);
        let flag = |key: &str| matches!(get(key).and_then(Value::as_bool), Some(true));
        Self {
            keep_when: match get("worktreeKeepWhen").and_then(Value::as_str) {
                Some(keep) => keep.to_string(),
                None => fallback_keep_when.to_string(),
            },
            after_days: days("worktreeAfterDays"),
            settled_after_days: days("worktreeSettledAfterDays"),
            on_merge: flag("worktreeOnMerge"),
            on_delete: flag("worktreeOnDelete"),
            unchanged: flag("worktreeUnchanged"),
        }
    }
}

/// The global rules and log retention, plus each project's override.
#[derive(Debug, Clone)]
pub struct CleanupPolicy {
    pub global: WorktreeRules,
    pub projects: HashMap<String, WorktreeRules>,
    pub logs_after_days: Option<i64>,
}

impl CleanupPolicy {
    pub fn from_settings(view: &UiSettingsView) -> Self {
        let storage = view.value("storageCleanup");
        let global = WorktreeRules::from_value(storage, "uncommitted-changes");
        let mut projects = HashMap::new();
        if let Some(Value::Object(overrides)) = view.value("projectSettingsOverrides") {
            for (project_id, override_value) in overrides {
                let Some(policy) = override_value.get("worktreeCleanup") else {
                    continue;
                };
                match policy.get("mode").and_then(Value::as_str) {
                    Some("off") => {
                        projects.insert(project_id.clone(), WorktreeRules::off());
                    }
                    Some("custom") => {
                        projects.insert(
                            project_id.clone(),
                            WorktreeRules::from_value(policy.get("rules"), &global.keep_when),
                        );
                    }
                    _ => {}
                }
            }
        }
        Self {
            logs_after_days: storage
                .and_then(|value| value.get("logsAfterDays"))
                .and_then(Value::as_i64)
                .filter(|days| *days >= 0),
            global,
            projects,
        }
    }

    pub fn rules_for(&self, project_id: &str) -> &WorktreeRules {
        match self.projects.get(project_id) {
            Some(rules) => rules,
            None => &self.global,
        }
    }

    pub fn any_enabled(&self) -> bool {
        self.logs_after_days.is_some()
            || self.global.any_enabled()
            || self.projects.values().any(WorktreeRules::any_enabled)
    }
}

/// Why a worktree may go, by its rules, or `None` to keep it.
pub fn removal_reason(
    rules: &WorktreeRules,
    thread: Option<&Thread>,
    merged: bool,
    unchanged: bool,
    now_ms: i64,
) -> Option<&'static str> {
    let Some(thread) = thread else {
        return rules.on_delete.then_some("Its thread was deleted");
    };
    if rules.on_merge && merged {
        return Some("Its branch was merged");
    }
    if rules.unchanged && unchanged {
        return Some("It has no changes");
    }
    if let Some(days) = rules.settled_after_days
        && let Some(settled_at) = thread
            .organization
            .as_ref()
            .and_then(|organization| organization.settled_at_ms)
        && is_older_than(now_ms, settled_at, days)
    {
        return Some("Its thread has been settled long enough");
    }
    if let Some(days) = rules.after_days
        && is_older_than(now_ms, thread.updated_at_ms, days)
    {
        return Some("Its thread has been inactive long enough");
    }
    None
}

/// Whether `git status --porcelain` output holds what `keep_when` protects.
pub fn has_protected_changes(keep_when: &str, porcelain: &str) -> bool {
    let lines = porcelain.lines().filter(|line| line.len() > 2);
    match keep_when {
        "any-local-files" => porcelain.lines().any(|line| !line.trim().is_empty()),
        "tracked-changes" => lines.clone().any(|line| !line.starts_with("??")),
        // uncommitted-changes: tracked edits and new files, but not ignored ones.
        _ => lines.clone().any(|line| !line.starts_with("!!")),
    }
}

struct ManagedWorktree {
    path: PathBuf,
    thread_id: String,
    repo_root: PathBuf,
    branch: Option<String>,
}

/// Locked worktrees KingsCode created (`kingscode:<thread id>` lock reason) in a repository.
async fn list_managed_worktrees(
    state: &Arc<DaemonState>,
    env: &BTreeMap<String, String>,
    repo_root: &Path,
) -> Vec<ManagedWorktree> {
    let out = match state
        .git_runner
        .run(
            repo_root,
            env,
            &["worktree", "list", "--porcelain"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
    {
        Ok(out) if out.success => out.stdout_lossy(),
        _ => return Vec::new(),
    };
    parse_managed_worktrees(&out)
        .into_iter()
        .map(|(path, thread_id, branch)| ManagedWorktree {
            path: PathBuf::from(path),
            thread_id,
            repo_root: repo_root.to_path_buf(),
            branch,
        })
        .collect()
}

/// `(path, thread id, branch)` for each `git worktree list --porcelain` entry locked by
/// KingsCode.
pub fn parse_managed_worktrees(porcelain: &str) -> Vec<(String, String, Option<String>)> {
    let mut found = Vec::new();
    for block in porcelain.split("\n\n") {
        let mut path = None;
        let mut branch = None;
        let mut thread_id = None;
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("worktree ") {
                path = Some(rest.to_string());
            } else if let Some(rest) = line.strip_prefix("branch refs/heads/") {
                branch = Some(rest.to_string());
            } else if let Some(rest) = line.strip_prefix("locked kingscode:") {
                thread_id = Some(rest.trim().to_string());
            }
        }
        if let (Some(path), Some(thread_id)) = (path, thread_id) {
            found.push((path, thread_id, branch));
        }
    }
    found
}

#[allow(clippy::too_many_arguments)]
fn entry(
    kind: &str,
    outcome: &str,
    reason: &str,
    path: Option<String>,
    project_path: Option<String>,
    thread: Option<&Thread>,
    bytes: Option<u64>,
    files: Option<u64>,
) -> Value {
    json!({
        "kind": kind,
        "outcome": outcome,
        "reason": reason,
        "path": path,
        "projectPath": project_path,
        "threadId": thread.map(|thread| thread.id.clone()),
        "threadTitle": thread.map(|thread| thread.title.clone()),
        "bytes": bytes,
        "files": files,
    })
}

fn dir_size(path: &Path) -> (u64, u64) {
    let mut bytes = 0;
    let mut files = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // Do not follow symlinks so link cycles cannot stall or inflate size estimates.
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if let Ok(meta) = entry.metadata() {
                bytes += meta.len();
                files += 1;
            }
        }
    }
    (bytes, files)
}

/// Computes recursive directory size on Tokio's blocking thread pool so worker threads stay free.
async fn dir_size_async(path: PathBuf) -> (u64, u64) {
    match tokio::task::spawn_blocking(move || dir_size(&path)).await {
        Ok(result) => result,
        Err(_) => (0, 0),
    }
}

/// Aggregated counters and report entries produced by a single cleanup stage.
#[derive(Default)]
struct CleanupStageResult {
    removed: u64,
    failed: u64,
    bytes_freed: u64,
    entries: Vec<Value>,
}

/// Removes log files older than `days` inside `logs_dir`; intended to run on a blocking thread.
fn cleanup_old_logs_blocking(logs_dir: PathBuf, started_ms: i64, days: i64) -> CleanupStageResult {
    let mut result = CleanupStageResult::default();
    let Ok(read) = std::fs::read_dir(&logs_dir) else {
        return result;
    };
    for item in read.flatten() {
        let path = item.path();
        let Ok(meta) = item.metadata() else {
            continue;
        };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|dur| i64::try_from(dur.as_millis()).ok());
        let Some(modified_ms) = modified_ms else {
            continue;
        };
        if !meta.is_file() || !is_older_than(started_ms, modified_ms, days) {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {
                result.removed += 1;
                result.bytes_freed += meta.len();
                result.entries.push(entry(
                    "logs",
                    "removed",
                    "Older than the retention period",
                    Some(path.display().to_string()),
                    None,
                    None,
                    Some(meta.len()),
                    Some(1),
                ));
            }
            Err(err) => {
                result.failed += 1;
                result.entries.push(entry(
                    "logs",
                    "failed",
                    &err.to_string(),
                    Some(path.display().to_string()),
                    None,
                    None,
                    None,
                    None,
                ));
            }
        }
    }
    result
}

fn iso(ms: i64) -> String {
    match jiff::Timestamp::from_millisecond(ms) {
        Ok(ts) => ts.to_string(),
        Err(_) => String::new(),
    }
}

/// Runs a cleanup and stores its report (the `StorageCleanupReport` shape).
pub async fn run_cleanup(state: &Arc<DaemonState>, trigger: &str) -> Value {
    let started = crate::now_ms();
    let policy = CleanupPolicy::from_settings(&UiSettingsView::load(&state.store).await);
    let env = state.env_resolver.current_env();
    let mut entries: Vec<Value> = Vec::new();
    let mut bytes_freed: u64 = 0;
    let (mut removed, mut kept, mut failed) = (0u64, 0u64, 0u64);

    let projects = match state.store.list_projects().await {
        Ok(projects) => projects,
        Err(_) => Vec::new(),
    };
    let threads = match state.store.list_threads(None, true).await {
        Ok(threads) => threads,
        Err(_) => Vec::new(),
    };
    let threads_by_id: HashMap<&str, &Thread> = threads
        .iter()
        .map(|thread| (thread.id.as_str(), thread))
        .collect();
    for project in &projects {
        let rules = policy.rules_for(&project.id);
        if !rules.any_enabled() {
            continue;
        }
        let root = PathBuf::from(&project.root_path);
        let is_dir = tokio::fs::metadata(&root)
            .await
            .is_ok_and(|meta| meta.is_dir());
        if !is_dir {
            continue;
        }
        for managed in list_managed_worktrees(state, &env, &root).await {
            let thread = threads_by_id.get(managed.thread_id.as_str()).copied();
            if thread.is_some_and(|thread| {
                thread.workspace_mode != WorkspaceMode::Worktree
                    || matches!(
                        thread.status,
                        ThreadStatus::Running
                            | ThreadStatus::WaitingApproval
                            | ThreadStatus::SetupRunning
                    )
            }) {
                continue;
            }
            let base = thread.and_then(|thread| thread.base_ref.clone());
            let merged = match managed.branch.as_deref() {
                Some(branch) if rules.on_merge => worktree::is_branch_merged(
                    &state.git_runner,
                    &managed.repo_root,
                    &env,
                    branch,
                    base.as_deref(),
                )
                .await
                .is_ok_and(|merged| merged),
                _ => false,
            };
            let status = state
                .git_runner
                .run(
                    &managed.path,
                    &env,
                    &["status", "--porcelain", "--untracked-files=all"],
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    None,
                )
                .await;
            let porcelain = match status {
                Ok(out) if out.success => out.stdout_lossy(),
                _ => continue,
            };
            let ahead = match (managed.branch.as_deref(), base.as_deref()) {
                (Some(branch), Some(base)) => state
                    .git_runner
                    .run(
                        &managed.path,
                        &env,
                        &["rev-list", "--count", &format!("{base}..{branch}")],
                        true,
                        DEFAULT_GIT_READ_TIMEOUT,
                        None,
                    )
                    .await
                    .is_ok_and(|out| out.success && out.stdout_lossy().trim() != "0"),
                _ => true,
            };
            let unchanged = porcelain.trim().is_empty() && !ahead;
            let Some(reason) = removal_reason(rules, thread, merged, unchanged, started) else {
                continue;
            };
            let worktree_path = managed.path.display().to_string();
            if has_protected_changes(&rules.keep_when, &porcelain) {
                kept += 1;
                entries.push(entry(
                    "worktree",
                    "kept",
                    "It has local changes",
                    Some(worktree_path),
                    Some(project.root_path.clone()),
                    thread,
                    None,
                    None,
                ));
                continue;
            }
            let (bytes, files) = dir_size_async(managed.path.clone()).await;
            match worktree::remove_worktree(
                &state.git_runner,
                &managed.repo_root,
                &env,
                &worktree_path,
                Some(&managed.thread_id),
                true,
                None,
                false,
            )
            .await
            {
                Ok(()) => {
                    removed += 1;
                    bytes_freed += bytes;
                    if let Some(thread) = thread {
                        let _ = state
                            .store
                            .update_thread_status(&thread.id, ThreadStatus::WorktreeMissing, None)
                            .await;
                    }
                    entries.push(entry(
                        "worktree",
                        "removed",
                        reason,
                        Some(worktree_path),
                        Some(project.root_path.clone()),
                        thread,
                        Some(bytes),
                        Some(files),
                    ));
                }
                Err(err) => {
                    failed += 1;
                    entries.push(entry(
                        "worktree",
                        "failed",
                        &err.to_string(),
                        Some(worktree_path),
                        Some(project.root_path.clone()),
                        thread,
                        None,
                        None,
                    ));
                }
            }
        }
    }

    if let Some(days) = policy.logs_after_days {
        let logs_dir = state.data_dir.join("logs");
        if let Ok(log_stage) =
            tokio::task::spawn_blocking(move || cleanup_old_logs_blocking(logs_dir, started, days))
                .await
        {
            removed += log_stage.removed;
            failed += log_stage.failed;
            bytes_freed += log_stage.bytes_freed;
            entries.extend(log_stage.entries);
        }
    }

    let omitted = entries.len().saturating_sub(MAX_REPORT_ENTRIES);
    entries.truncate(MAX_REPORT_ENTRIES);
    let report = json!({
        "trigger": trigger,
        "startedAt": iso(started),
        "finishedAt": iso(crate::now_ms()),
        "entries": entries,
        "counts": { "removed": removed, "kept": kept, "failed": failed },
        "omittedCount": omitted,
        "bytesFreed": bytes_freed,
    });
    if let Err(err) = state
        .store
        .set_setting_value(REPORT_KEY, Some(&report))
        .await
    {
        warn!(error = %err, "could not save the storage cleanup report");
    }
    report
}

pub async fn last_report(state: &Arc<DaemonState>) -> Value {
    match state.store.get_setting_value(REPORT_KEY).await {
        Ok(Some(report)) => report,
        _ => Value::Null,
    }
}

/// Runs the automatic cleanup about once a day, when any rule is on.
pub fn spawn_daily_cleanup(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        loop {
            if state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            let policy = CleanupPolicy::from_settings(&UiSettingsView::load(&state.store).await);
            if policy.any_enabled() {
                let _ = run_cleanup(&state, "automatic").await;
            }
            // Run history retention and SQLite maintenance every day, whatever the
            // cleanup policy says: these append-only tables otherwise grow without limit.
            let history_cutoff_ms = crate::now_ms().saturating_sub(DEFAULT_HISTORY_RETENTION_MS);
            if let Err(err) = state
                .store
                .prune_history_older_than(history_cutoff_ms, None)
                .await
            {
                warn!(error = %err, "could not prune old run history");
            }
            if let Err(err) = state.store.db().passive_checkpoint_and_optimize().await {
                warn!(error = %err, "could not checkpoint and optimize the database");
            }
            tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kingscode_worktrees() {
        let porcelain = "worktree /repo\nHEAD abc\nbranch refs/heads/main\n\nworktree /wt/t1\nHEAD def\nbranch refs/heads/kc/t1/ab\nlocked kingscode:t1\n\nworktree /other\nHEAD 123\ndetached\nlocked by hand\n";
        assert_eq!(
            parse_managed_worktrees(porcelain),
            vec![(
                "/wt/t1".to_string(),
                "t1".to_string(),
                Some("kc/t1/ab".to_string())
            )]
        );
    }

    #[test]
    fn retention_age_check_saturates_instead_of_overflowing() {
        let now = 100 * DAY_MS;
        assert!(is_older_than(now, now - 7 * DAY_MS, 7));
        assert!(!is_older_than(now, now - 7 * DAY_MS + 1, 7));
        assert!(is_older_than(now, now, 0));
        // A day count whose milliseconds overflow i64 (issue #41) means "not yet".
        let huge = i64::MAX / DAY_MS + 1;
        assert!(!is_older_than(now, 0, huge));
        assert!(!is_older_than(now, 0, i64::MAX));
        // Far-off timestamps don't overflow the difference either.
        assert!(is_older_than(i64::MAX, i64::MIN, 30));
        assert!(!is_older_than(i64::MIN, i64::MAX, 0));
    }

    #[test]
    fn keep_when_protects_the_right_changes() {
        assert!(has_protected_changes("uncommitted-changes", " M a.rs\n"));
        assert!(has_protected_changes("uncommitted-changes", "?? new.rs\n"));
        assert!(!has_protected_changes("tracked-changes", "?? new.rs\n"));
        assert!(has_protected_changes("tracked-changes", "M  a.rs\n"));
        assert!(has_protected_changes("any-local-files", "!! build.log\n"));
        assert!(!has_protected_changes("uncommitted-changes", ""));
    }

    #[test]
    fn reads_global_and_project_rules() {
        let view = UiSettingsView::new(Some(json!({
            "storageCleanup": { "worktreeKeepWhen": "tracked-changes", "worktreeOnDelete": true, "logsAfterDays": 30 },
            "projectSettingsOverrides": {
                "p1": { "worktreeCleanup": { "mode": "off" } },
                "p2": { "worktreeCleanup": { "mode": "custom", "rules": { "worktreeAfterDays": 7 } } }
            }
        })));
        let policy = CleanupPolicy::from_settings(&view);
        assert!(policy.global.on_delete);
        assert_eq!(policy.global.keep_when, "tracked-changes");
        assert!(!policy.rules_for("p1").any_enabled());
        assert_eq!(policy.rules_for("p2").after_days, Some(7));
        assert_eq!(policy.rules_for("p2").keep_when, "tracked-changes");
        assert_eq!(policy.logs_after_days, Some(30));
        assert_eq!(
            removal_reason(&policy.global, None, false, false, 0),
            Some("Its thread was deleted")
        );
    }

    #[tokio::test]
    async fn dir_size_async_and_log_cleanup_run_off_worker_thread() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir failed: {err}"),
        };
        let nested = dir.path().join("sub");
        if let Err(err) = std::fs::create_dir_all(&nested) {
            panic!("create_dir_all failed: {err}");
        }
        if let Err(err) = std::fs::write(dir.path().join("a.txt"), vec![b'x'; 100]) {
            panic!("write a failed: {err}");
        }
        if let Err(err) = std::fs::write(nested.join("b.txt"), vec![b'y'; 250]) {
            panic!("write b failed: {err}");
        }
        let (bytes, files) = dir_size_async(dir.path().to_path_buf()).await;
        assert_eq!(bytes, 350);
        assert_eq!(files, 2);

        let logs_dir = dir.path().join("logs");
        if let Err(err) = std::fs::create_dir_all(&logs_dir) {
            panic!("create logs dir failed: {err}");
        }
        let log_file = logs_dir.join("old.log");
        if let Err(err) = std::fs::write(&log_file, b"hello") {
            panic!("write log failed: {err}");
        }
        // Using a future timestamp makes the file appear older than 1 day.
        let future_ms = crate::now_ms().saturating_add(5 * DAY_MS);
        let stage = cleanup_old_logs_blocking(logs_dir, future_ms, 1);
        assert_eq!(stage.removed, 1);
        assert_eq!(stage.failed, 0);
        assert_eq!(stage.bytes_freed, 5);
        assert!(!log_file.exists());
    }
}
