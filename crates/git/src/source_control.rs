//! Source-control discovery (`git` and `gh`), repository lookup/publish via `gh`,
//! and streaming non-interactive `git clone` job management.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::{Notify, broadcast};

use crate::GitError;
use crate::pr::{GhOutput, run_gh, to_gh_env};
use crate::runner::{DEFAULT_GIT_READ_TIMEOUT, GitRunner};
use crate::workspace_fs::expand_tilde;

const CLONE_DETAIL_MAX_CHARS: usize = 200;
const CLONE_ERROR_MAX_CHARS: usize = 1000;
const CLONE_URL_MAX_LEN: usize = 2048;
const FOLDER_SEGMENT_MAX_BYTES: usize = 255;
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
const GH_REPO_TIMEOUT: Duration = Duration::from_secs(30);
const CLONE_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_CLONE_JOBS_RETAINED: usize = 100;
const GH_REPO_VIEW_FIELDS: &str = "name,owner,url,sshUrl,description,isPrivate,defaultBranchRef";

/// Active GitHub account reported by `gh auth status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhAuthAccountInfo {
    pub host: String,
    pub login: String,
    pub active: bool,
    pub protocol: Option<String>,
}

/// Discovered local availability of `git` and GitHub CLI (`gh`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceControlDiscovery {
    pub git_available: bool,
    pub git_version: Option<String>,
    pub git_detail: Option<String>,
    pub gh_available: bool,
    pub gh_version: Option<String>,
    pub gh_detail: Option<String>,
    pub gh_authenticated: bool,
    pub gh_account: Option<GhAuthAccountInfo>,
    pub gh_auth_detail: Option<String>,
}

/// Normalized metadata for a hosted Git repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepositoryMetadata {
    pub provider: String,
    pub host: String,
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub description: Option<String>,
    pub default_branch: Option<String>,
    pub is_private: bool,
    pub html_url: String,
    pub https_clone_url: String,
    pub ssh_clone_url: String,
}

/// Validated publish request passed to `publish_repository`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishRepositoryRequest {
    pub cwd: PathBuf,
    pub name: String,
    pub visibility: String,
    pub description: Option<String>,
    pub remote_name: Option<String>,
    pub protocol: Option<String>,
}

/// Output produced by `publish_repository`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishRepositoryOutput {
    pub provider: String,
    pub remote_name: String,
    pub remote_url: String,
    pub status: String,
    pub branch: Option<String>,
    pub repository: GitRepositoryMetadata,
}

/// Validated clone source accepted by `git.clone`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidatedCloneSource {
    Url(String),
    Shorthand { owner: String, repo: String },
}

/// Live snapshot of a managed clone job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneJobSnapshot {
    pub project_id: String,
    pub workspace_root: String,
    pub title: String,
    pub url: String,
    pub parent_path: String,
    pub directory_name: String,
    pub stage: String,
    pub phase: String,
    pub percent: Option<u8>,
    pub detail: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub error: Option<String>,
    pub sequence: u64,
}

/// Parameters for starting a clone job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartCloneParams {
    pub project_id: String,
    pub title: String,
    pub url: String,
    pub parent_path: String,
    pub directory_name: String,
    pub protocol: Option<String>,
}

struct CloneJobRecord {
    snapshot: CloneJobSnapshot,
    request: StartCloneParams,
    resolved_target_dir: PathBuf,
    cancel_flag: Arc<AtomicBool>,
    child_pgid: Arc<Mutex<Option<i32>>>,
    done_notify: Arc<Notify>,
    finished: Arc<AtomicBool>,
}

/// Coordinates active and historical `git clone` jobs with streaming snapshots and cancel/retry.
pub struct CloneJobManager {
    jobs: Arc<Mutex<HashMap<String, CloneJobRecord>>>,
    updates_tx: broadcast::Sender<Vec<CloneJobSnapshot>>,
    sequence: Arc<AtomicU64>,
}

impl Default for CloneJobManager {
    fn default() -> Self {
        Self::new()
    }
}

impl CloneJobManager {
    /// Creates an empty clone manager with a broadcast channel for snapshot lists.
    pub fn new() -> Self {
        let (updates_tx, _) = broadcast::channel(128);
        Self {
            jobs: Arc::new(Mutex::new(HashMap::new())),
            updates_tx,
            sequence: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Subscribes to sorted `CloneJobSnapshot` list broadcasts.
    pub fn subscribe(&self) -> broadcast::Receiver<Vec<CloneJobSnapshot>> {
        self.updates_tx.subscribe()
    }

    /// Returns a sorted snapshot of all tracked clone jobs (oldest started first).
    pub fn list_snapshots(&self) -> Vec<CloneJobSnapshot> {
        let guard = self.jobs.lock();
        sorted_snapshots_locked(&guard)
    }

    /// Looks up a single clone job snapshot by project ID.
    pub fn get_snapshot(&self, project_id: &str) -> Option<CloneJobSnapshot> {
        let guard = self.jobs.lock();
        guard.get(project_id).map(|record| record.snapshot.clone())
    }

    /// Starts (or replaces a finished/failed) background `git clone` job after validating URL and paths.
    pub async fn start_clone(
        self: &Arc<Self>,
        base_env: &BTreeMap<String, String>,
        request: StartCloneParams,
    ) -> Result<CloneJobSnapshot, GitError> {
        let resolved_url =
            match resolve_validated_clone_url(base_env, &request.url, request.protocol.as_deref())
                .await
            {
                Ok(url) => url,
                Err(err) => return Err(err),
            };
        let directory_name = match validate_single_folder_segment(&request.directory_name) {
            Ok(name) => name,
            Err(err) => return Err(err),
        };
        let parent_expanded = expand_tilde(request.parent_path.trim());
        if parent_expanded.as_os_str().is_empty() || !parent_expanded.is_absolute() {
            return Err(GitError::InvalidInput(
                "parentPath must resolve to an absolute directory path".to_string(),
            ));
        }
        if let Err(err) = tokio::fs::create_dir_all(&parent_expanded).await {
            return Err(GitError::Io(format!(
                "create clone parent directory {}: {err}",
                parent_expanded.display()
            )));
        }
        let parent_canon = match dunce::canonicalize(&parent_expanded) {
            Ok(path) => path,
            Err(err) => {
                return Err(GitError::Io(format!(
                    "resolve clone parent directory {}: {err}",
                    parent_expanded.display()
                )));
            }
        };
        let target_dir = parent_canon.join(&directory_name);
        if let Err(err) = prepare_empty_target_directory(&target_dir).await {
            return Err(err);
        }

        let workspace_root = target_dir.to_string_lossy().into_owned();
        let started_at_ms = now_epoch_ms();
        let sequence = self
            .sequence
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let initial_snapshot = CloneJobSnapshot {
            project_id: request.project_id.clone(),
            workspace_root,
            title: request.title.clone(),
            url: request.url.clone(),
            parent_path: parent_canon.to_string_lossy().into_owned(),
            directory_name: directory_name.clone(),
            stage: "preparing".to_string(),
            phase: "connecting".to_string(),
            percent: None,
            detail: Some(clamp_chars(&resolved_url, CLONE_DETAIL_MAX_CHARS)),
            started_at_ms,
            ended_at_ms: None,
            error: None,
            sequence,
        };

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let child_pgid = Arc::new(Mutex::new(None));
        let done_notify = Arc::new(Notify::new());
        let finished = Arc::new(AtomicBool::new(false));

        {
            let mut guard = self.jobs.lock();
            if let Some(existing) = guard.get(&request.project_id)
                && !existing.finished.load(Ordering::Relaxed)
            {
                return Err(GitError::InvalidInput(format!(
                    "clone job for project '{}' is already running",
                    request.project_id
                )));
            }
            prune_finished_jobs_locked(&mut guard);
            guard.insert(
                request.project_id.clone(),
                CloneJobRecord {
                    snapshot: initial_snapshot.clone(),
                    request: StartCloneParams {
                        directory_name,
                        parent_path: parent_canon.to_string_lossy().into_owned(),
                        ..request.clone()
                    },
                    resolved_target_dir: target_dir.clone(),
                    cancel_flag: Arc::clone(&cancel_flag),
                    child_pgid: Arc::clone(&child_pgid),
                    done_notify: Arc::clone(&done_notify),
                    finished: Arc::clone(&finished),
                },
            );
            let _ = self.updates_tx.send(sorted_snapshots_locked(&guard));
        }

        let manager = Arc::clone(self);
        let env_clone = base_env.clone();
        let project_id = request.project_id;
        tokio::spawn(async move {
            manager
                .run_clone_task(
                    project_id,
                    resolved_url,
                    parent_canon,
                    target_dir,
                    env_clone,
                    cancel_flag,
                    child_pgid,
                    done_notify,
                    finished,
                )
                .await;
        });

        Ok(initial_snapshot)
    }

    /// Waits for a tracked clone job to reach a terminal state and returns its final snapshot.
    pub async fn wait_for_completion(&self, project_id: &str) -> Option<CloneJobSnapshot> {
        let (done_notify, finished) = {
            let guard = self.jobs.lock();
            let Some(record) = guard.get(project_id) else {
                return None;
            };
            (
                Arc::clone(&record.done_notify),
                Arc::clone(&record.finished),
            )
        };
        while !finished.load(Ordering::Relaxed) {
            done_notify.notified().await;
        }
        self.get_snapshot(project_id)
    }

    /// Cancels an active clone job, terminating its process group and removing the partial dir.
    pub async fn cancel(&self, project_id: &str) -> (bool, Option<CloneJobSnapshot>) {
        let (pgid, target_dir) = {
            let guard = self.jobs.lock();
            let Some(record) = guard.get(project_id) else {
                return (false, None);
            };
            if record.finished.load(Ordering::Relaxed) {
                return (false, Some(record.snapshot.clone()));
            }
            record.cancel_flag.store(true, Ordering::SeqCst);
            let pgid = *record.child_pgid.lock();
            (pgid, record.resolved_target_dir.clone())
        };

        if let Some(raw_pgid) = pgid {
            terminate_process_group(raw_pgid).await;
        }
        if let Some(final_snap) = self.wait_for_completion(project_id).await {
            let _ = cleanup_partial_directory(&target_dir).await;
            return (true, Some(final_snap));
        }
        (false, self.get_snapshot(project_id))
    }

    /// Retries a failed or cancelled clone job using the originally recorded request.
    pub async fn retry(
        self: &Arc<Self>,
        base_env: &BTreeMap<String, String>,
        project_id: &str,
    ) -> Result<CloneJobSnapshot, GitError> {
        let request = {
            let guard = self.jobs.lock();
            let Some(record) = guard.get(project_id) else {
                return Err(GitError::NotFound(format!(
                    "No clone job found for project '{project_id}'"
                )));
            };
            if !record.finished.load(Ordering::Relaxed) {
                return Err(GitError::InvalidInput(format!(
                    "Clone job for project '{project_id}' is still running"
                )));
            }
            record.request.clone()
        };
        self.start_clone(base_env, request).await
    }

    /// Signals every active clone job to cancel and terminates child process groups during shutdown.
    pub async fn shutdown_all(&self) {
        let active_targets: Vec<(Option<i32>, PathBuf)> = {
            let guard = self.jobs.lock();
            guard
                .values()
                .filter(|record| !record.finished.load(Ordering::Relaxed))
                .map(|record| {
                    record.cancel_flag.store(true, Ordering::SeqCst);
                    (
                        *record.child_pgid.lock(),
                        record.resolved_target_dir.clone(),
                    )
                })
                .collect()
        };
        for (maybe_pgid, target_dir) in active_targets {
            if let Some(raw_pgid) = maybe_pgid {
                kill_process_group_force(raw_pgid);
            }
            let _ = cleanup_partial_directory(&target_dir).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_clone_task(
        self: Arc<Self>,
        project_id: String,
        resolved_url: String,
        parent_dir: PathBuf,
        target_dir: PathBuf,
        base_env: BTreeMap<String, String>,
        cancel_flag: Arc<AtomicBool>,
        child_pgid: Arc<Mutex<Option<i32>>>,
        done_notify: Arc<Notify>,
        finished: Arc<AtomicBool>,
    ) {
        self.update_progress(
            &project_id,
            "cloning",
            "connecting",
            None,
            Some("Connecting to remote repository...".to_string()),
        );

        let result = run_streaming_git_clone(
            &self,
            &project_id,
            &resolved_url,
            &parent_dir,
            &target_dir,
            &base_env,
            &cancel_flag,
            &child_pgid,
        )
        .await;

        let was_cancelled = cancel_flag.load(Ordering::SeqCst);
        if was_cancelled {
            let _ = cleanup_partial_directory(&target_dir).await;
            self.finish_job(
                &project_id,
                "cancelled",
                "connecting",
                None,
                None,
                Some("Clone cancelled".to_string()),
            );
        } else {
            match result {
                Ok(()) => {
                    self.finish_job(&project_id, "completed", "checkout", Some(100), None, None);
                }
                Err(err_message) => {
                    let _ = cleanup_partial_directory(&target_dir).await;
                    let phase = match self.get_snapshot(&project_id) {
                        Some(snap) => snap.phase,
                        None => "connecting".to_string(),
                    };
                    self.finish_job(
                        &project_id,
                        "failed",
                        &phase,
                        None,
                        None,
                        Some(clamp_chars(&err_message, CLONE_ERROR_MAX_CHARS)),
                    );
                }
            }
        }

        finished.store(true, Ordering::SeqCst);
        done_notify.notify_waiters();
    }

    fn update_progress(
        &self,
        project_id: &str,
        stage: &str,
        phase: &str,
        percent: Option<u8>,
        detail: Option<String>,
    ) {
        let mut guard = self.jobs.lock();
        let seq = self
            .sequence
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        if let Some(record) = guard.get_mut(project_id) {
            if record.snapshot.stage == stage
                && record.snapshot.phase == phase
                && record.snapshot.percent == percent
                && record.snapshot.detail == detail
            {
                return;
            }
            record.snapshot.stage = stage.to_string();
            record.snapshot.phase = phase.to_string();
            record.snapshot.percent = percent;
            record.snapshot.detail = detail.map(|d| clamp_chars(&d, CLONE_DETAIL_MAX_CHARS));
            record.snapshot.sequence = seq;
            let _ = self.updates_tx.send(sorted_snapshots_locked(&guard));
        }
    }

    fn finish_job(
        &self,
        project_id: &str,
        stage: &str,
        phase: &str,
        percent: Option<u8>,
        detail: Option<String>,
        error: Option<String>,
    ) {
        let mut guard = self.jobs.lock();
        let seq = self
            .sequence
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let ended_at_ms = now_epoch_ms();
        if let Some(record) = guard.get_mut(project_id) {
            record.snapshot.stage = stage.to_string();
            record.snapshot.phase = phase.to_string();
            record.snapshot.percent = percent;
            record.snapshot.detail = detail.map(|d| clamp_chars(&d, CLONE_DETAIL_MAX_CHARS));
            record.snapshot.ended_at_ms = Some(ended_at_ms);
            record.snapshot.error = error.map(|e| clamp_chars(&e, CLONE_ERROR_MAX_CHARS));
            record.snapshot.sequence = seq;
            let _ = self.updates_tx.send(sorted_snapshots_locked(&guard));
        }
    }
}

fn sorted_snapshots_locked(jobs: &HashMap<String, CloneJobRecord>) -> Vec<CloneJobSnapshot> {
    let mut list: Vec<CloneJobSnapshot> = jobs.values().map(|r| r.snapshot.clone()).collect();
    list.sort_by(|a, b| {
        a.started_at_ms
            .cmp(&b.started_at_ms)
            .then_with(|| a.project_id.cmp(&b.project_id))
    });
    list
}

fn prune_finished_jobs_locked(jobs: &mut HashMap<String, CloneJobRecord>) {
    if jobs.len() < MAX_CLONE_JOBS_RETAINED {
        return;
    }
    let mut finished_ids: Vec<(i64, String)> = jobs
        .iter()
        .filter(|(_, record)| record.finished.load(Ordering::Relaxed))
        .map(|(id, record)| (record.snapshot.started_at_ms, id.clone()))
        .collect();
    finished_ids.sort_by_key(|a| a.0);
    let remove_count = jobs.len().saturating_sub(MAX_CLONE_JOBS_RETAINED - 1);
    for (_, id) in finished_ids.into_iter().take(remove_count) {
        jobs.remove(&id);
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_streaming_git_clone(
    manager: &CloneJobManager,
    project_id: &str,
    resolved_url: &str,
    parent_dir: &Path,
    target_dir: &Path,
    base_env: &BTreeMap<String, String>,
    cancel_flag: &Arc<AtomicBool>,
    child_pgid: &Arc<Mutex<Option<i32>>>,
) -> Result<(), String> {
    let target_str = target_dir.to_string_lossy().into_owned();
    let mut cmd = Command::new("git");
    crate::runner::hide_console_window(&mut cmd);
    cmd.arg("clone")
        .arg("--progress")
        .arg("--")
        .arg(resolved_url)
        .arg(&target_str)
        .current_dir(parent_dir);
    GitRunner::apply_sanitized_env(&mut cmd, base_env);
    // Abort stalled HTTP transfers rather than hanging until the 10-minute overall cap.
    cmd.env("GIT_HTTP_LOW_SPEED_LIMIT", "1000")
        .env("GIT_HTTP_LOW_SPEED_TIME", "30")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return Err(format!("Failed to start git clone: {err}")),
    };
    if let Some(pid) = child.id()
        && let Ok(pgid) = i32::try_from(pid)
    {
        *child_pgid.lock() = Some(pgid);
    }

    let stderr_pipe = child.stderr.take();
    let stdout_pipe = child.stdout.take();

    let (line_tx, mut line_rx) = tokio::sync::mpsc::channel::<String>(128);
    if let Some(stderr) = stderr_pipe {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            read_cr_lf_lines(stderr, tx).await;
        });
    }
    if let Some(stdout) = stdout_pipe {
        tokio::spawn(async move {
            let mut sink = Vec::new();
            let mut reader = stdout;
            let mut buf = [0u8; 2048];
            while let Ok(n) = reader.read(&mut buf).await {
                if n == 0 || sink.len() > 8192 {
                    break;
                }
                if let Some(slice) = buf.get(..n) {
                    sink.extend_from_slice(slice);
                }
            }
        });
    }
    drop(line_tx);

    let mut recent_error_lines: Vec<String> = Vec::new();
    let progress_loop = async {
        while let Some(line) = line_rx.recv().await {
            if recent_error_lines.len() >= 12 {
                recent_error_lines.remove(0);
            }
            recent_error_lines.push(line.clone());
            if let Some((stage, phase, percent, detail)) = parse_clone_progress_line(&line) {
                manager.update_progress(project_id, &stage, &phase, percent, Some(detail));
            }
        }
        child.wait().await
    };

    let wait_result = tokio::time::timeout(CLONE_TIMEOUT, progress_loop).await;
    *child_pgid.lock() = None;

    match wait_result {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => {
            if cancel_flag.load(Ordering::SeqCst) {
                return Err("Clone cancelled".to_string());
            }
            let tail_msg = recent_error_lines
                .into_iter()
                .filter(|line| !line.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            if tail_msg.is_empty() {
                let code = match status.code() {
                    Some(c) => c,
                    None => -1,
                };
                Err(format!("git clone exited with status {code}"))
            } else {
                Err(tail_msg)
            }
        }
        Ok(Err(err)) => Err(format!("Failed waiting for git clone: {err}")),
        Err(_) => {
            if let Some(pid) = child.id()
                && let Ok(pgid) = i32::try_from(pid)
            {
                kill_process_group_force(pgid);
            }
            Err(format!(
                "git clone timed out after {} seconds",
                CLONE_TIMEOUT.as_secs()
            ))
        }
    }
}

async fn read_cr_lf_lines<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    tx: tokio::sync::mpsc::Sender<String>,
) {
    let mut buffer = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        let n = match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let Some(slice) = chunk.get(..n) else {
            break;
        };
        buffer.extend_from_slice(slice);

        // Git streams `\r` progress updates without newlines; split on both `\r` and `\n`.
        let mut start = 0usize;
        for (idx, byte) in buffer.iter().enumerate() {
            if *byte == b'\r' || *byte == b'\n' {
                if idx > start
                    && let Some(line_bytes) = buffer.get(start..idx)
                {
                    let line = String::from_utf8_lossy(line_bytes).trim().to_string();
                    if !line.is_empty() && tx.send(line).await.is_err() {
                        return;
                    }
                }
                start = idx + 1;
            }
        }
        if start > 0 {
            buffer.drain(..start);
        }
        if buffer.len() > 8192 {
            let line = String::from_utf8_lossy(&buffer).trim().to_string();
            buffer.clear();
            if !line.is_empty() && tx.send(line).await.is_err() {
                return;
            }
        }
    }
    if !buffer.is_empty() {
        let line = String::from_utf8_lossy(&buffer).trim().to_string();
        if !line.is_empty() {
            let _ = tx.send(line).await;
        }
    }
}

async fn terminate_process_group(raw_pgid: i32) {
    #[cfg(unix)]
    {
        let pgid = nix::unistd::Pid::from_raw(raw_pgid);
        let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGTERM);
        tokio::time::sleep(Duration::from_millis(250)).await;
        let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGKILL);
    }
    #[cfg(windows)]
    if let Ok(pid) = u32::try_from(raw_pgid) {
        crate::runner::kill_windows_process_tree(pid).await;
    }
    #[cfg(not(any(unix, windows)))]
    let _ = raw_pgid;
}

fn kill_process_group_force(raw_pgid: i32) {
    #[cfg(unix)]
    {
        let pgid = nix::unistd::Pid::from_raw(raw_pgid);
        let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGKILL);
    }
    #[cfg(windows)]
    if let Ok(pid) = u32::try_from(raw_pgid) {
        crate::runner::spawn_kill_windows_process_tree(pid);
    }
    #[cfg(not(any(unix, windows)))]
    let _ = raw_pgid;
}

async fn prepare_empty_target_directory(target_dir: &Path) -> Result<(), GitError> {
    if target_dir.exists() {
        if !target_dir.is_dir() {
            return Err(GitError::InvalidInput(format!(
                "Destination '{}' already exists and is not a directory.",
                target_dir.display()
            )));
        }
        let mut entries = match tokio::fs::read_dir(target_dir).await {
            Ok(entries) => entries,
            Err(err) => {
                return Err(GitError::Io(format!(
                    "read destination directory {}: {err}",
                    target_dir.display()
                )));
            }
        };
        match entries.next_entry().await {
            Ok(Some(_)) => {
                return Err(GitError::InvalidInput(format!(
                    "Destination '{}' already exists and is not empty.",
                    target_dir.display()
                )));
            }
            Ok(None) => return Ok(()),
            Err(err) => {
                return Err(GitError::Io(format!(
                    "inspect destination directory {}: {err}",
                    target_dir.display()
                )));
            }
        }
    }
    if let Err(err) = tokio::fs::create_dir_all(target_dir).await {
        return Err(GitError::Io(format!(
            "create destination directory {}: {err}",
            target_dir.display()
        )));
    }
    Ok(())
}

async fn cleanup_partial_directory(target_dir: &Path) -> Result<(), std::io::Error> {
    if target_dir.exists() {
        tokio::fs::remove_dir_all(target_dir).await
    } else {
        Ok(())
    }
}

fn strip_git_suffix(value: &str) -> &str {
    match value.strip_suffix(".git") {
        Some(stripped) => stripped,
        None => value,
    }
}

/// Validates a single folder name segment (no slashes, NULs, control chars, `.`, `..`, `.git`, or `:`).
pub fn validate_single_folder_segment(raw: &str) -> Result<String, GitError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(GitError::InvalidInput(
            "Folder name must not be empty.".to_string(),
        ));
    }
    if trimmed.len() > FOLDER_SEGMENT_MAX_BYTES {
        return Err(GitError::InvalidInput(format!(
            "Folder name exceeds {FOLDER_SEGMENT_MAX_BYTES} bytes."
        )));
    }
    if trimmed == "." || trimmed == ".." || trimmed.eq_ignore_ascii_case(".git") {
        return Err(GitError::InvalidInput(format!(
            "Folder name '{trimmed}' is not allowed."
        )));
    }
    if trimmed
        .chars()
        .any(|ch| ch == '/' || ch == '\\' || ch == '\0' || ch == ':' || ch.is_control())
    {
        return Err(GitError::InvalidInput(format!(
            "Folder name '{trimmed}' must be a single valid path segment."
        )));
    }
    Ok(trimmed.to_string())
}

/// Validates a repository clone input (`https://`, `ssh://`, SCP `user@host:path`, or `owner/repo`).
///
/// Rejects `-`-leading arguments, `ext::`/`file::`/`file://` transports, whitespace, control
/// characters, and local filesystem paths.
pub fn validate_clone_url(raw: &str) -> Result<ValidatedCloneSource, GitError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(GitError::InvalidInput(
            "Clone URL must not be empty.".to_string(),
        ));
    }
    if trimmed.len() > CLONE_URL_MAX_LEN {
        return Err(GitError::InvalidInput("Clone URL is too long.".to_string()));
    }
    if trimmed.starts_with('-') {
        return Err(GitError::InvalidInput(
            "Clone URL must not start with '-'.".to_string(),
        ));
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(GitError::InvalidInput(
            "Clone URL must not contain whitespace or control characters.".to_string(),
        ));
    }
    if trimmed.contains("::") {
        return Err(GitError::InvalidInput(
            "Custom remote-helper transports (`::`) are not allowed.".to_string(),
        ));
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("ssh://") {
        let Some((_, after_scheme)) = trimmed.split_once("://") else {
            return Err(GitError::InvalidInput("Malformed clone URL.".to_string()));
        };
        let Some((authority, path_part)) = after_scheme.split_once('/') else {
            return Err(GitError::InvalidInput(
                "Clone URL must include both host and repository path.".to_string(),
            ));
        };
        let host_part = match authority.rsplit_once('@') {
            Some((user, host)) => {
                if user.is_empty() || user.starts_with('-') {
                    return Err(GitError::InvalidInput(
                        "Invalid user component in clone URL.".to_string(),
                    ));
                }
                host
            }
            None => authority,
        };
        if !is_valid_host_or_host_port(host_part) {
            return Err(GitError::InvalidInput(
                "Clone URL contains an invalid hostname.".to_string(),
            ));
        }
        if path_part.trim_end_matches('/').is_empty() || path_part.split('/').any(|seg| seg == "..")
        {
            return Err(GitError::InvalidInput(
                "Clone URL contains an invalid repository path.".to_string(),
            ));
        }
        return Ok(ValidatedCloneSource::Url(trimmed.to_string()));
    }

    if trimmed.contains("://") {
        return Err(GitError::InvalidInput(
            "Only https://, ssh://, git@host:owner/repo, or owner/repo clone sources are supported."
                .to_string(),
        ));
    }

    if let Some((left, right)) = trimmed.split_once(':') {
        let Some((user, host)) = left.split_once('@') else {
            return Err(GitError::InvalidInput(
                "SSH clone URL must be of the form user@host:owner/repo.".to_string(),
            ));
        };
        if !is_safe_name_token(user) || !is_valid_host(host) {
            return Err(GitError::InvalidInput(
                "Invalid SSH user or hostname in clone URL.".to_string(),
            ));
        }
        let clean_path = right.trim_end_matches('/');
        if clean_path.is_empty()
            || clean_path.starts_with('/')
            || clean_path.starts_with('-')
            || clean_path.contains('\\')
            || clean_path
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err(GitError::InvalidInput(
                "Invalid repository path in SSH clone URL.".to_string(),
            ));
        }
        return Ok(ValidatedCloneSource::Url(trimmed.to_string()));
    }

    if trimmed.starts_with('/')
        || trimmed.starts_with('~')
        || trimmed.starts_with('.')
        || trimmed.contains('\\')
    {
        return Err(GitError::InvalidInput(
            "Local paths are not allowed for remote clone URLs.".to_string(),
        ));
    }

    let segments: Vec<&str> = trimmed.split('/').collect();
    if let (Some(&owner), Some(&repo), None) = (segments.first(), segments.get(1), segments.get(2))
    {
        let clean_repo = strip_git_suffix(repo);
        if is_safe_name_token(owner) && is_safe_name_token(clean_repo) {
            return Ok(ValidatedCloneSource::Shorthand {
                owner: owner.to_string(),
                repo: clean_repo.to_string(),
            });
        }
    }

    Err(GitError::InvalidInput(format!(
        "Unsupported clone reference '{trimmed}'."
    )))
}

/// Extracts the default local directory name from a validated clone source.
pub fn derive_clone_directory_name(source: &ValidatedCloneSource) -> Result<String, GitError> {
    match source {
        ValidatedCloneSource::Shorthand { repo, .. } => validate_single_folder_segment(repo),
        ValidatedCloneSource::Url(url) => {
            let trimmed = url.trim_end_matches('/');
            let last_slash = match trimmed.rsplit('/').next() {
                Some(seg) => seg,
                None => "",
            };
            let last_part = match last_slash.rsplit(':').next() {
                Some(seg) => seg,
                None => last_slash,
            };
            let stripped = strip_git_suffix(last_part);
            validate_single_folder_segment(stripped)
        }
    }
}

/// Validates a `owner/repo`, `host/owner/repo`, or `https://host/owner/repo` repository lookup ref.
pub fn validate_repository_reference(raw: &str) -> Result<String, GitError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed.len() > CLONE_URL_MAX_LEN
        || trimmed.starts_with('-')
        || trimmed.contains("::")
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(GitError::InvalidInput(
            "Invalid repository reference.".to_string(),
        ));
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") {
        let Some((_, rest)) = trimmed.split_once("://") else {
            return Err(GitError::InvalidInput(
                "Invalid HTTPS repository URL.".to_string(),
            ));
        };
        let parts: Vec<&str> = rest.split('/').collect();
        if let (Some(&host), Some(&owner), Some(&repo), None) =
            (parts.first(), parts.get(1), parts.get(2), parts.get(3))
        {
            let clean_repo = strip_git_suffix(repo);
            if is_valid_host(host) && is_safe_name_token(owner) && is_safe_name_token(clean_repo) {
                return Ok(format!("https://{host}/{owner}/{clean_repo}"));
            }
        }
        return Err(GitError::InvalidInput(
            "Repository URL must look like https://github.com/owner/repo.".to_string(),
        ));
    }

    if trimmed.contains(':') {
        return Err(GitError::InvalidInput(
            "Repository reference must be owner/repo, host/owner/repo, or an https:// URL."
                .to_string(),
        ));
    }

    let parts: Vec<&str> = trimmed.split('/').collect();
    match (parts.first(), parts.get(1), parts.get(2), parts.get(3)) {
        (Some(&owner), Some(&repo), None, None) => {
            let clean_repo = strip_git_suffix(repo);
            if is_safe_name_token(owner) && is_safe_name_token(clean_repo) {
                return Ok(format!("{owner}/{clean_repo}"));
            }
        }
        (Some(&host), Some(&owner), Some(&repo), None) => {
            let clean_repo = strip_git_suffix(repo);
            if is_valid_host(host) && is_safe_name_token(owner) && is_safe_name_token(clean_repo) {
                return Ok(format!("{host}/{owner}/{clean_repo}"));
            }
        }
        _ => {}
    }

    Err(GitError::InvalidInput(
        "Repository reference must be owner/repo, host/owner/repo, or an https:// URL.".to_string(),
    ))
}

/// Validates a target repository name for `gh repo create` (`repo` or `owner/repo`).
pub fn validate_publish_repository_name(raw: &str) -> Result<String, GitError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(GitError::InvalidInput(
            "Repository name must be 'repo' or 'owner/repo' without spaces or leading '-'."
                .to_string(),
        ));
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    match (parts.first(), parts.get(1), parts.get(2)) {
        (Some(&repo), None, None) if is_safe_name_token(repo) => Ok(repo.to_string()),
        (Some(&owner), Some(&repo), None)
            if is_safe_name_token(owner) && is_safe_name_token(repo) =>
        {
            Ok(format!("{owner}/{repo}"))
        }
        _ => Err(GitError::InvalidInput(
            "Repository name must be 'repo' or 'owner/repo' using safe characters.".to_string(),
        )),
    }
}

/// Validates a Git remote name.
pub fn validate_remote_name(raw: &str) -> Result<String, GitError> {
    let trimmed = raw.trim();
    if is_safe_name_token(trimmed) {
        Ok(trimmed.to_string())
    } else {
        Err(GitError::InvalidInput(format!(
            "Invalid remote name '{trimmed}'."
        )))
    }
}

fn is_safe_name_token(token: &str) -> bool {
    !token.is_empty()
        && !token.starts_with('-')
        && token != "."
        && token != ".."
        && token
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

fn is_valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.contains('.')
        && !host.starts_with('-')
        && !host.ends_with('-')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-'))
}

fn is_valid_host_or_host_port(authority_host: &str) -> bool {
    match authority_host.rsplit_once(':') {
        Some((host, port)) => {
            !port.is_empty() && port.chars().all(|ch| ch.is_ascii_digit()) && is_valid_host(host)
        }
        None => is_valid_host(authority_host),
    }
}

/// Parses a single line of `git clone --progress` stderr output into stage/phase/percent/detail.
pub fn parse_clone_progress_line(line: &str) -> Option<(String, String, Option<u8>, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let percent = extract_percent(trimmed);
    let (stage, phase) = if lower.starts_with("cloning into") {
        ("preparing", "connecting")
    } else if lower.contains("counting objects") || lower.contains("compressing objects") {
        ("cloning", "counting")
    } else if lower.contains("receiving objects") {
        ("cloning", "receiving")
    } else if lower.contains("resolving deltas") {
        ("cloning", "resolving")
    } else if lower.contains("updating files") || lower.contains("checking out") {
        ("checking_out", "checkout")
    } else {
        return None;
    };
    Some((
        stage.to_string(),
        phase.to_string(),
        percent,
        clamp_chars(trimmed, CLONE_DETAIL_MAX_CHARS),
    ))
}

fn extract_percent(line: &str) -> Option<u8> {
    let Some(pct_idx) = line.find('%') else {
        return None;
    };
    let Some(prefix) = line.get(..pct_idx) else {
        return None;
    };
    let digits: String = prefix
        .chars()
        .rev()
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u8>().ok().map(|val| val.min(100))
}

async fn resolve_validated_clone_url(
    base_env: &BTreeMap<String, String>,
    raw_url: &str,
    preferred_protocol: Option<&str>,
) -> Result<String, GitError> {
    let parsed_source = match validate_clone_url(raw_url) {
        Ok(source) => source,
        Err(err) => return Err(err),
    };
    match parsed_source {
        ValidatedCloneSource::Url(url) => Ok(url),
        ValidatedCloneSource::Shorthand { owner, repo } => {
            let reference = format!("{owner}/{repo}");
            let info = match lookup_repository(base_env, &reference).await {
                Ok(info) => info,
                Err(GitError::NotFound(_)) => {
                    return Err(GitError::NotFound(format!(
                        "GitHub CLI (gh) is required to resolve shorthand '{reference}'. Provide a full https:// or ssh URL instead."
                    )));
                }
                Err(err) => return Err(err),
            };
            let selected = if preferred_protocol == Some("ssh") {
                info.ssh_clone_url
            } else {
                info.https_clone_url
            };
            match validate_clone_url(&selected) {
                Ok(ValidatedCloneSource::Url(valid)) => Ok(valid),
                Ok(ValidatedCloneSource::Shorthand { .. }) => Err(GitError::CommandFailed(
                    "Resolved repository URL was not a valid clone URL.".to_string(),
                )),
                Err(err) => Err(err),
            }
        }
    }
}

/// Probes `git`, `gh`, and `gh auth status` cleanly using bounded timeouts.
pub async fn discover_source_control(
    base_env: &BTreeMap<String, String>,
) -> SourceControlDiscovery {
    let temp_cwd = std::env::temp_dir();
    let (git_available, git_version, git_detail) = probe_git(&temp_cwd, base_env).await;
    let gh_env = to_gh_env(base_env);
    let (gh_available, gh_version, gh_detail) = probe_gh_version(&temp_cwd, &gh_env).await;

    let (gh_authenticated, gh_account, gh_auth_detail) = if gh_available {
        probe_gh_auth(&temp_cwd, &gh_env).await
    } else {
        (false, None, gh_detail.clone())
    };

    SourceControlDiscovery {
        git_available,
        git_version,
        git_detail,
        gh_available,
        gh_version,
        gh_detail,
        gh_authenticated,
        gh_account,
        gh_auth_detail,
    }
}

async fn probe_git(
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
) -> (bool, Option<String>, Option<String>) {
    let mut cmd = Command::new("git");
    crate::runner::hide_console_window(&mut cmd);
    cmd.arg("--version")
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    GitRunner::apply_sanitized_env(&mut cmd, base_env);

    let output = match tokio::time::timeout(DISCOVERY_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => return (false, None, Some(format!("git unavailable: {err}"))),
        Err(_) => return (false, None, Some("git --version timed out".to_string())),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return (
            false,
            None,
            Some(if stderr.is_empty() {
                "git --version failed".to_string()
            } else {
                stderr
            }),
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let version = parse_tool_version(&stdout, "git version ");
    (true, version, Some(stdout))
}

async fn probe_gh_version(
    cwd: &Path,
    gh_env: &HashMap<String, String>,
) -> (bool, Option<String>, Option<String>) {
    match run_gh(cwd, gh_env, &["--version"], None, DISCOVERY_TIMEOUT).await {
        Ok(out) if out.success => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let first_line = match stdout.lines().next() {
                Some(line) => line.trim().to_string(),
                None => String::new(),
            };
            let version = parse_tool_version(&first_line, "gh version ");
            (true, version, non_empty_option(first_line))
        }
        Ok(out) => (false, None, non_empty_option(out.error_text())),
        Err(GitError::NotFound(msg)) => (false, None, Some(msg)),
        Err(err) => (false, None, Some(err.to_string())),
    }
}

async fn probe_gh_auth(
    cwd: &Path,
    gh_env: &HashMap<String, String>,
) -> (bool, Option<GhAuthAccountInfo>, Option<String>) {
    match run_gh(
        cwd,
        gh_env,
        &["auth", "status", "--json", "hosts"],
        None,
        DISCOVERY_TIMEOUT,
    )
    .await
    {
        Ok(out) if out.success => {
            if let Some(account) = parse_gh_auth_status_json(&out.stdout) {
                let detail = format!("Signed in to {} as {}", account.host, account.login);
                return (true, Some(account), Some(detail));
            }
            (
                false,
                None,
                Some("Not authenticated with GitHub CLI".to_string()),
            )
        }
        Ok(out) => {
            let err_text = out.error_text();
            if err_text.to_ascii_lowercase().contains("unknown flag") {
                return probe_gh_auth_plain(cwd, gh_env).await;
            }
            (false, None, non_empty_option(err_text))
        }
        Err(err) => (false, None, Some(err.to_string())),
    }
}

async fn probe_gh_auth_plain(
    cwd: &Path,
    gh_env: &HashMap<String, String>,
) -> (bool, Option<GhAuthAccountInfo>, Option<String>) {
    let Ok(out) = run_gh(cwd, gh_env, &["auth", "status"], None, DISCOVERY_TIMEOUT).await else {
        return (
            false,
            None,
            Some("Failed to check gh auth status".to_string()),
        );
    };
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.success
        && let Some(account) = parse_gh_auth_status_text(&combined)
    {
        let detail = format!("Signed in to {} as {}", account.host, account.login);
        return (true, Some(account), Some(detail));
    }
    (false, None, non_empty_option(out.error_text()))
}

fn parse_tool_version(line: &str, prefix: &str) -> Option<String> {
    let after = match line.strip_prefix(prefix) {
        Some(rest) => rest,
        None => line,
    };
    let token = match after.split_whitespace().next() {
        Some(t) => t.trim(),
        None => "",
    };
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

/// Parses `gh auth status --json hosts` output, returning the active GitHub account if present.
pub fn parse_gh_auth_status_json(bytes: &[u8]) -> Option<GhAuthAccountInfo> {
    let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return None;
    };
    let Some(hosts) = parsed.get("hosts").and_then(|v| v.as_object()) else {
        return None;
    };
    let mut fallback: Option<GhAuthAccountInfo> = None;
    for (host, entries_val) in hosts {
        let Some(entries) = entries_val.as_array() else {
            continue;
        };
        for entry in entries {
            let state = entry.get("state").and_then(|v| v.as_str());
            if let Some(s) = state
                && s != "success"
            {
                continue;
            }
            let active = match entry.get("active").and_then(|v| v.as_bool()) {
                Some(val) => val,
                None => false,
            };
            let Some(login) = entry.get("login").and_then(|v| v.as_str()) else {
                continue;
            };
            let protocol = entry
                .get("gitProtocol")
                .and_then(|v| v.as_str())
                .map(|p| p.trim().to_ascii_lowercase())
                .filter(|p| p == "https" || p == "ssh");
            let account = GhAuthAccountInfo {
                host: host.clone(),
                login: login.to_string(),
                active,
                protocol,
            };
            if active && host == "github.com" {
                return Some(account);
            }
            if active || fallback.is_none() {
                fallback = Some(account);
            }
        }
    }
    fallback
}

/// Parses human-readable `gh auth status` output as a compatibility fallback for older `gh` CLIs.
pub fn parse_gh_auth_status_text(text: &str) -> Option<GhAuthAccountInfo> {
    let mut host_found: Option<String> = None;
    let mut login_found: Option<String> = None;
    let mut active_found = false;
    let mut protocol_found: Option<String> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some(after) = line.split("Logged in to ").nth(1) {
            let mut parts = after.split_whitespace();
            if let Some(host) = parts.next()
                && parts.next() == Some("account")
                && let Some(login) = parts.next()
            {
                host_found = Some(host.to_string());
                login_found = Some(login.trim_end_matches([',', '.']).to_string());
                active_found = true;
            }
        } else if let Some(after) = line.split("Git operations protocol:").nth(1) {
            let proto = after.trim().to_ascii_lowercase();
            if proto == "https" || proto == "ssh" {
                protocol_found = Some(proto);
            }
        } else if line.contains("Active account: false") {
            active_found = false;
        }
    }

    match (host_found, login_found) {
        (Some(host), Some(login)) if active_found => Some(GhAuthAccountInfo {
            host,
            login,
            active: true,
            protocol: protocol_found,
        }),
        _ => None,
    }
}

/// Looks up GitHub repository metadata via `gh repo view <ref> --json ...`.
pub async fn lookup_repository(
    base_env: &BTreeMap<String, String>,
    reference: &str,
) -> Result<GitRepositoryMetadata, GitError> {
    let valid_ref = match validate_repository_reference(reference) {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let gh_env = to_gh_env(base_env);
    let output: GhOutput = match run_gh(
        &std::env::temp_dir(),
        &gh_env,
        &["repo", "view", &valid_ref, "--json", GH_REPO_VIEW_FIELDS],
        None,
        GH_REPO_TIMEOUT,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };

    if !output.success {
        return Err(GitError::CommandFailed(output.error_text()));
    }
    parse_gh_repo_view_json(&output.stdout)
}

/// Parses `gh repo view --json name,owner,url,sshUrl,description,isPrivate,defaultBranchRef` output.
pub fn parse_gh_repo_view_json(bytes: &[u8]) -> Result<GitRepositoryMetadata, GitError> {
    let value: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(val) => val,
        Err(err) => {
            return Err(GitError::CommandFailed(format!(
                "Failed to parse gh repo view JSON: {err}"
            )));
        }
    };
    let Some(name) = value
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Err(GitError::CommandFailed(
            "gh repo view output did not include repository name".to_string(),
        ));
    };
    let Some(owner) = value
        .get("owner")
        .and_then(|v| v.get("login"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Err(GitError::CommandFailed(
            "gh repo view output did not include owner.login".to_string(),
        ));
    };
    let Some(html_url) = value
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Err(GitError::CommandFailed(
            "gh repo view output did not include repository url".to_string(),
        ));
    };

    let host = match extract_host_from_https_url(html_url) {
        Some(h) => h,
        None => "github.com".to_string(),
    };
    let ssh_clone_url = match value
        .get("sshUrl")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(ssh) => ssh.to_string(),
        None => format!("git@{host}:{owner}/{name}.git"),
    };
    let https_clone_url = if html_url.ends_with(".git") {
        html_url.to_string()
    } else {
        format!("{html_url}.git")
    };
    let description = value
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let default_branch = value
        .get("defaultBranchRef")
        .and_then(|v| v.get("name"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let is_private = matches!(value.get("isPrivate").and_then(|v| v.as_bool()), Some(true));

    Ok(GitRepositoryMetadata {
        provider: "github".to_string(),
        host,
        owner: owner.to_string(),
        name: name.to_string(),
        full_name: format!("{owner}/{name}"),
        description,
        default_branch,
        is_private,
        html_url: html_url.to_string(),
        https_clone_url,
        ssh_clone_url,
    })
}

/// Creates a GitHub repository via `gh repo create`, configures the remote, and pushes if commits exist.
pub async fn publish_repository(
    runner: &GitRunner,
    base_env: &BTreeMap<String, String>,
    request: PublishRepositoryRequest,
) -> Result<PublishRepositoryOutput, GitError> {
    let repo_root = match runner.repo_root(&request.cwd, base_env).await {
        Ok(root) => root,
        Err(err) => return Err(err),
    };
    let valid_name = match validate_publish_repository_name(&request.name) {
        Ok(name) => name,
        Err(err) => return Err(err),
    };
    let visibility_flag = match request.visibility.as_str() {
        "public" => "--public",
        "private" => "--private",
        other => {
            return Err(GitError::InvalidInput(format!(
                "Visibility must be 'public' or 'private', got '{other}'."
            )));
        }
    };
    let remote_name = match request.remote_name.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match validate_remote_name(raw) {
            Ok(name) => name,
            Err(err) => return Err(err),
        },
        _ => "origin".to_string(),
    };

    let existing_remote = match runner
        .run(
            &repo_root,
            base_env,
            &["remote", "get-url", &remote_name],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    if existing_remote.success {
        return Err(GitError::InvalidInput(format!(
            "Remote '{remote_name}' already exists for this repository."
        )));
    }

    let head_check = match runner
        .run(
            &repo_root,
            base_env,
            &["rev-parse", "--verify", "HEAD"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let has_commits = head_check.success;

    let branch_out = match runner
        .run(
            &repo_root,
            base_env,
            &["symbolic-ref", "--short", "HEAD"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let branch = if branch_out.success {
        non_empty_option(branch_out.stdout_lossy().trim().to_string())
    } else {
        None
    };

    let repo_root_str = repo_root.to_string_lossy().into_owned();
    let mut description_flag: Option<String> = None;
    if let Some(desc) = request.description.as_deref().map(str::trim)
        && !desc.is_empty()
    {
        if desc.contains('\0') {
            return Err(GitError::InvalidInput(
                "Repository description must not contain NUL bytes.".to_string(),
            ));
        }
        description_flag = Some(format!("--description={desc}"));
    }

    let mut args: Vec<&str> = vec![
        "repo",
        "create",
        &valid_name,
        "--source",
        &repo_root_str,
        "--remote",
        &remote_name,
        visibility_flag,
    ];
    if let Some(ref desc_arg) = description_flag {
        args.push(desc_arg);
    }
    if has_commits {
        args.push("--push");
    }

    let gh_env = to_gh_env(base_env);
    let output = match run_gh(&repo_root, &gh_env, &args, None, GH_REPO_TIMEOUT).await {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    if !output.success {
        return Err(GitError::CommandFailed(output.error_text()));
    }

    let remote_url_out = match runner
        .run(
            &repo_root,
            base_env,
            &["remote", "get-url", &remote_name],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let remote_url = if remote_url_out.success {
        remote_url_out.stdout_lossy().trim().to_string()
    } else {
        let gh_url = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with("https://"))
            .map(str::to_string);
        match gh_url {
            Some(url) => url,
            None => format!("https://github.com/{valid_name}.git"),
        }
    };

    let lookup_target = if remote_url.starts_with("https://") {
        remote_url.as_str()
    } else {
        valid_name.as_str()
    };
    let repository = match lookup_repository(base_env, lookup_target).await {
        Ok(info) => info,
        Err(_) => fallback_repository_metadata(
            &valid_name,
            &remote_url,
            visibility_flag == "--private",
            branch.clone(),
        ),
    };

    Ok(PublishRepositoryOutput {
        provider: "github".to_string(),
        remote_name,
        remote_url,
        status: if has_commits {
            "pushed".to_string()
        } else {
            "remote_added".to_string()
        },
        branch,
        repository,
    })
}

fn fallback_repository_metadata(
    valid_name: &str,
    remote_url: &str,
    is_private: bool,
    default_branch: Option<String>,
) -> GitRepositoryMetadata {
    let (owner, name) = match valid_name.split_once('/') {
        Some((o, n)) => (o.to_string(), n.to_string()),
        None => ("owner".to_string(), valid_name.to_string()),
    };
    let html_url = if remote_url.starts_with("https://") {
        strip_git_suffix(remote_url).to_string()
    } else {
        format!("https://github.com/{owner}/{name}")
    };
    let host = match extract_host_from_https_url(&html_url) {
        Some(h) => h,
        None => "github.com".to_string(),
    };
    GitRepositoryMetadata {
        provider: "github".to_string(),
        host: host.clone(),
        owner: owner.clone(),
        name: name.clone(),
        full_name: format!("{owner}/{name}"),
        description: None,
        default_branch,
        is_private,
        https_clone_url: format!("{html_url}.git"),
        ssh_clone_url: format!("git@{host}:{owner}/{name}.git"),
        html_url,
    }
}

fn extract_host_from_https_url(url: &str) -> Option<String> {
    let rest = match url.strip_prefix("https://") {
        Some(r) => r,
        None => match url.strip_prefix("http://") {
            Some(r) => r,
            None => return None,
        },
    };
    let Some(first) = rest.split('/').next() else {
        return None;
    };
    let host = first.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

fn non_empty_option(raw: String) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn clamp_chars(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

fn now_epoch_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => match i64::try_from(d.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_single_folder_segments_strictly() {
        assert_eq!(
            validate_single_folder_segment("my-app").ok(),
            Some("my-app".to_string())
        );
        assert!(validate_single_folder_segment("").is_err());
        assert!(validate_single_folder_segment(".").is_err());
        assert!(validate_single_folder_segment("..").is_err());
        assert!(validate_single_folder_segment(".git").is_err());
        assert!(validate_single_folder_segment("a/b").is_err());
        assert!(validate_single_folder_segment("a\\b").is_err());
        assert!(validate_single_folder_segment("C:repo").is_err());
        assert!(validate_single_folder_segment("bad\0name").is_err());
    }

    #[test]
    fn validates_clone_urls_and_blocks_dangerous_transports() {
        assert_eq!(
            validate_clone_url("https://github.com/octocat/Hello-World.git").ok(),
            Some(ValidatedCloneSource::Url(
                "https://github.com/octocat/Hello-World.git".to_string()
            ))
        );
        assert_eq!(
            validate_clone_url("git@github.com:octocat/Hello-World.git").ok(),
            Some(ValidatedCloneSource::Url(
                "git@github.com:octocat/Hello-World.git".to_string()
            ))
        );
        assert_eq!(
            validate_clone_url("ssh://git@github.com:22/octocat/Hello-World.git").ok(),
            Some(ValidatedCloneSource::Url(
                "ssh://git@github.com:22/octocat/Hello-World.git".to_string()
            ))
        );
        assert_eq!(
            validate_clone_url("octocat/Hello-World").ok(),
            Some(ValidatedCloneSource::Shorthand {
                owner: "octocat".to_string(),
                repo: "Hello-World".to_string(),
            })
        );

        assert!(validate_clone_url("--upload-pack=touch /tmp/pwn").is_err());
        assert!(validate_clone_url("-u").is_err());
        assert!(validate_clone_url("ext::sh -c touch").is_err());
        assert!(validate_clone_url("file:///tmp/repo").is_err());
        assert!(validate_clone_url("file::/tmp/repo").is_err());
        assert!(validate_clone_url("/Users/dev/repo").is_err());
        assert!(validate_clone_url("../repo").is_err());
        assert!(validate_clone_url("https://github.com/octocat/hello world").is_err());
    }

    #[test]
    fn validates_repository_references_and_publish_names() {
        assert_eq!(
            validate_repository_reference("https://github.com/octocat/Hello-World.git").ok(),
            Some("https://github.com/octocat/Hello-World".to_string())
        );
        assert_eq!(
            validate_repository_reference("github.com/octocat/Hello-World").ok(),
            Some("github.com/octocat/Hello-World".to_string())
        );
        assert_eq!(
            validate_repository_reference("octocat/Hello-World").ok(),
            Some("octocat/Hello-World".to_string())
        );
        assert!(validate_repository_reference("-flag").is_err());
        assert!(validate_repository_reference("octocat/repo?foo=bar").is_err());
        assert!(validate_repository_reference("ext::evil").is_err());

        assert_eq!(
            validate_publish_repository_name("my-repo").ok(),
            Some("my-repo".to_string())
        );
        assert_eq!(
            validate_publish_repository_name("org/my-repo").ok(),
            Some("org/my-repo".to_string())
        );
        assert!(validate_publish_repository_name("--public").is_err());
        assert!(validate_publish_repository_name("a/b/c").is_err());
    }

    #[test]
    fn parses_clone_stderr_progress_and_gh_discovery_outputs() {
        assert_eq!(
            parse_clone_progress_line("Receiving objects:  42% (420/1000), 1.2 MiB"),
            Some((
                "cloning".to_string(),
                "receiving".to_string(),
                Some(42),
                "Receiving objects:  42% (420/1000), 1.2 MiB".to_string()
            ))
        );
        assert_eq!(
            parse_clone_progress_line("Updating files: 100% (10/10), done."),
            Some((
                "checking_out".to_string(),
                "checkout".to_string(),
                Some(100),
                "Updating files: 100% (10/10), done.".to_string()
            ))
        );

        let auth_json = br#"{
            "hosts": {
                "github.com": [
                    { "state": "success", "active": true, "login": "octocat", "gitProtocol": "https" }
                ]
            }
        }"#;
        let account = parse_gh_auth_status_json(auth_json);
        assert_eq!(
            account,
            Some(GhAuthAccountInfo {
                host: "github.com".to_string(),
                login: "octocat".to_string(),
                active: true,
                protocol: Some("https".to_string()),
            })
        );

        let plain = "github.com\n  ✓ Logged in to github.com account octocat (keyring)\n  - Git operations protocol: ssh\n";
        assert_eq!(
            parse_gh_auth_status_text(plain),
            Some(GhAuthAccountInfo {
                host: "github.com".to_string(),
                login: "octocat".to_string(),
                active: true,
                protocol: Some("ssh".to_string()),
            })
        );
    }

    #[tokio::test]
    async fn streams_local_bare_clone_progress_without_exposing_local_paths_to_rpc() {
        let Ok(tmp) = tempfile::tempdir() else {
            panic!("tempdir failed");
        };
        let work_src = tmp.path().join("src");
        let bare_repo = tmp.path().join("bare.git");
        let clone_parent = tmp.path().join("clones");
        let clone_dest = clone_parent.join("cloned-app");
        if std::fs::create_dir_all(&work_src).is_err()
            || std::fs::create_dir_all(&clone_dest).is_err()
        {
            panic!("mkdir failed");
        }

        let runner = GitRunner::new();
        let env_map = BTreeMap::new();
        assert!(
            crate::diff::init_repo(&runner, &work_src, &env_map)
                .await
                .is_ok()
        );
        if std::fs::write(work_src.join("README.md"), "# Hello\n").is_err() {
            panic!("write failed");
        }
        assert!(
            runner
                .run_ok(
                    &work_src,
                    &env_map,
                    &["add", "README.md"],
                    false,
                    DEFAULT_GIT_READ_TIMEOUT
                )
                .await
                .is_ok()
        );
        assert!(
            runner
                .run_ok(
                    &work_src,
                    &env_map,
                    &[
                        "-c",
                        "user.name=Test",
                        "-c",
                        "user.email=test@example.com",
                        "commit",
                        "-m",
                        "init",
                    ],
                    false,
                    DEFAULT_GIT_READ_TIMEOUT,
                )
                .await
                .is_ok()
        );

        let bare_str = bare_repo.to_string_lossy().into_owned();
        let src_str = work_src.to_string_lossy().into_owned();
        assert!(
            runner
                .run_ok(
                    tmp.path(),
                    &env_map,
                    &["clone", "--bare", "--", &src_str, &bare_str],
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                )
                .await
                .is_ok()
        );

        // Local paths must still be rejected by public URL validation.
        assert!(validate_clone_url(&bare_str).is_err());

        let manager = CloneJobManager::new();
        let mut rx = manager.subscribe();
        let snap = CloneJobSnapshot {
            project_id: "proj-test".to_string(),
            workspace_root: clone_dest.to_string_lossy().into_owned(),
            title: "cloned-app".to_string(),
            url: bare_str.clone(),
            parent_path: clone_parent.to_string_lossy().into_owned(),
            directory_name: "cloned-app".to_string(),
            stage: "preparing".to_string(),
            phase: "connecting".to_string(),
            percent: None,
            detail: None,
            started_at_ms: now_epoch_ms(),
            ended_at_ms: None,
            error: None,
            sequence: 1,
        };
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let child_pgid = Arc::new(Mutex::new(None));
        let done_notify = Arc::new(Notify::new());
        let finished = Arc::new(AtomicBool::new(false));
        {
            let mut guard = manager.jobs.lock();
            guard.insert(
                "proj-test".to_string(),
                CloneJobRecord {
                    snapshot: snap,
                    request: StartCloneParams {
                        project_id: "proj-test".to_string(),
                        title: "cloned-app".to_string(),
                        url: bare_str.clone(),
                        parent_path: clone_parent.to_string_lossy().into_owned(),
                        directory_name: "cloned-app".to_string(),
                        protocol: None,
                    },
                    resolved_target_dir: clone_dest.clone(),
                    cancel_flag: Arc::clone(&cancel_flag),
                    child_pgid: Arc::clone(&child_pgid),
                    done_notify: Arc::clone(&done_notify),
                    finished: Arc::clone(&finished),
                },
            );
        }

        let res = run_streaming_git_clone(
            &manager,
            "proj-test",
            &bare_str,
            &clone_parent,
            &clone_dest,
            &env_map,
            &cancel_flag,
            &child_pgid,
        )
        .await;
        assert!(res.is_ok(), "clone failed: {res:?}");
        assert!(clone_dest.join("README.md").exists());
        assert!(rx.try_recv().is_ok());
    }
}
