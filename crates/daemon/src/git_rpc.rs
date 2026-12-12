//! RPC dispatchers for confined workspace filesystem queries, Git operations,
//! managed worktrees, setup scripts, and live repository status subscriptions.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kingscode_agents::text_generation::{CommitStyle, commit_message_prompt, pull_request_prompt};
use kingscode_git::diff::{self, GitStatusSummary, StatusOptions};
use kingscode_git::pr::{self as pull_requests, PullRequestBranches, PullRequestDraft};
use kingscode_git::source_control::{
    self, CloneJobSnapshot, GitRepositoryMetadata, PublishRepositoryRequest, StartCloneParams,
    derive_clone_directory_name, validate_clone_url, validate_single_folder_segment,
};
use kingscode_git::worktree::{self, SetupSnapshotUpdate};
use kingscode_git::{GitError, GitPullRequestInfo, workspace_fs};
use kingscode_protocol::{
    GitBranchCommit, GitBranchCommitsParams, GitBranchCommitsResult, GitBranchMergedParams,
    GitBranchMergedResult, GitCloneActionParams, GitCloneActionResult, GitCloneJobSnapshot,
    GitCloneListResult, GitCloneParams, GitCloneResult, GitCreateRefParams, GitCreateRefResult,
    GitCreateWorktreeParams, GitCreateWorktreeResult, GitCwdParams, GitDiffFileContentsParams,
    GitDiffFileContentsResult, GitDiffFileStat, GitDiffPreviewParams, GitDiffPreviewResult,
    GitDiffSource, GitDiscardFileParams, GitListRefsParams, GitListRefsResult,
    GitLookupRepositoryParams, GitPrStatusParams, GitPrStatusResult,
    GitPreparePullRequestThreadParams, GitPreparePullRequestThreadResult,
    GitProjectIdentitiesParams, GitProjectIdentitiesResult, GitProjectIdentity,
    GitPublishRepositoryParams, GitPublishRepositoryResult, GitPullRequestStatus, GitPullResult,
    GitRefItem, GitRemoveWorktreeParams, GitRemoveWorktreeResult, GitRepositoryInfo,
    GitResolvePullRequestParams, GitResolvePullRequestResult, GitRunStackedActionParams,
    GitRunStackedActionResult, GitStageHunkParams, GitStatusFileStat, GitStatusResult,
    GitSwitchRefParams, GitSwitchRefResult, GitTurnDiffParams, GitTurnDiffResult, Project,
    ProjectAddParams, RpcError, ServerFrame, ThreadCreateParams, ThreadStatus,
    ThreadWorktreeOccupantsParams, ThreadWorktreeOccupantsResult, Turn, TurnStatus,
    WorkspaceContentMatch, WorkspaceContentMatchRange, WorkspaceEntryItem,
    WorkspaceFindFaviconParams, WorkspaceFindFaviconResult, WorkspaceFolderInfo,
    WorkspaceGetMetadataParams, WorkspaceGetMetadataResult, WorkspaceIgnoredFile,
    WorkspaceListEntriesParams, WorkspaceListEntriesResult, WorkspaceListFoldersParams,
    WorkspaceListFoldersResult, WorkspaceListIgnoredParams, WorkspaceListIgnoredResult,
    WorkspaceMode, WorkspacePathMetadata, WorkspaceReadFileParams, WorkspaceReadFileResult,
    WorkspaceScanFoldersParams, WorkspaceSearchContentsParams, WorkspaceSearchContentsResult,
    WorkspaceSearchEntriesParams, WorkspaceSearchEntriesResult, WorkspaceWriteFileParams,
    WorkspaceWriteFileResult, WorktreeSetupCancelResult, WorktreeSetupSnapshot, WorktreeSetupStage,
    WorktreeSetupThreadParams, WorktreeSubmodulesMode,
};
use parking_lot::Mutex;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, watch};
use tracing::warn;
use uuid::Uuid;

use crate::DaemonState;
use crate::project_folders;
use crate::ws::{ConnectionSubscriptions, WsOutbound, map_agent_error};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct InFlightStatusKey {
    canonical_cwd: String,
    max_untracked_line_count_files: Option<usize>,
}

type InFlightStatusResult = Result<Arc<GitStatusSummary>, GitError>;
type InFlightStatusMap =
    Mutex<HashMap<InFlightStatusKey, (u64, watch::Receiver<Option<InFlightStatusResult>>)>>;

struct WatchedStatusStream {
    tx: broadcast::Sender<Arc<GitStatusSummary>>,
    task: tokio::task::JoinHandle<()>,
}

/// Deduplicates `diff::status` computations per watched worktree so multiple subscribers share
/// one refresh broadcast, and coalesces concurrent in-flight status calls for the same path.
pub struct GitStatusHub {
    streams: Mutex<HashMap<String, WatchedStatusStream>>,
    in_flight: Arc<InFlightStatusMap>,
    next_in_flight_id: AtomicU64,
}

impl Default for GitStatusHub {
    fn default() -> Self {
        Self::new()
    }
}

/// Subscription handle for a worktree's shared status refresh stream.
/// Dropping the last subscription for a worktree aborts its shared watcher task and cleans up
/// its map entry.
pub struct WatchedStatusSubscription {
    hub: Arc<GitStatusHub>,
    watch_key: String,
    rx: Option<broadcast::Receiver<Arc<GitStatusSummary>>>,
}

impl WatchedStatusSubscription {
    /// Awaits the next shared status refresh for this worktree.
    pub async fn recv(&mut self) -> Result<Arc<GitStatusSummary>, broadcast::error::RecvError> {
        match self.rx.as_mut() {
            Some(rx) => rx.recv().await,
            None => Err(broadcast::error::RecvError::Closed),
        }
    }
}

impl Drop for WatchedStatusSubscription {
    fn drop(&mut self) {
        // Drop our receiver before checking `receiver_count()` so the count reflects our exit.
        let _ = self.rx.take();
        let removed_task = {
            let mut guard = self.hub.streams.lock();
            let should_remove = match guard.get(&self.watch_key) {
                Some(entry) => entry.tx.receiver_count() == 0,
                None => false,
            };
            if should_remove {
                guard.remove(&self.watch_key).map(|entry| entry.task)
            } else {
                None
            }
        };
        if let Some(task) = removed_task {
            task.abort();
        }
    }
}

impl GitStatusHub {
    /// Creates an empty status hub.
    pub fn new() -> Self {
        Self {
            streams: Mutex::new(HashMap::new()),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            next_in_flight_id: AtomicU64::new(1),
        }
    }

    /// Computes or joins an in-flight status computation for `(canonical_cwd, options)`.
    ///
    /// Runs `compute` inside a spawned task so cancelling one caller never aborts the shared
    /// computation for other concurrent waiters.
    pub async fn compute_status_with<F, Fut>(
        &self,
        canonical_cwd: String,
        options: StatusOptions,
        compute: F,
    ) -> InFlightStatusResult
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<GitStatusSummary, GitError>> + Send + 'static,
    {
        let key = InFlightStatusKey {
            canonical_cwd,
            max_untracked_line_count_files: options.max_untracked_line_count_files,
        };
        let mut rx = {
            let mut guard = self.in_flight.lock();
            if let Some((_, existing)) = guard.get(&key) {
                existing.clone()
            } else {
                let my_id = self.next_in_flight_id.fetch_add(1, Ordering::Relaxed);
                let (tx, rx) = watch::channel(None);
                guard.insert(key.clone(), (my_id, rx.clone()));
                let in_flight_map = Arc::clone(&self.in_flight);
                let cleanup_key = key;
                tokio::spawn(async move {
                    let outcome = match compute().await {
                        Ok(summary) => Ok(Arc::new(summary)),
                        Err(err) => Err(err),
                    };
                    {
                        let mut map = in_flight_map.lock();
                        if let Some((current_id, _)) = map.get(&cleanup_key)
                            && *current_id == my_id
                        {
                            map.remove(&cleanup_key);
                        }
                    }
                    let _ = tx.send(Some(outcome));
                });
                rx
            }
        };
        match rx.wait_for(|value| value.is_some()).await {
            Ok(guard) => match guard.as_ref() {
                Some(result) => result.clone(),
                None => Err(GitError::Io("status refresh yielded no result".to_string())),
            },
            Err(_) => Err(GitError::Io("status refresh task aborted".to_string())),
        }
    }

    /// Evicts any in-flight status entries for `cwd` so callers after a mutation start a fresh
    /// computation instead of coalescing onto a pre-mutation run.
    pub fn invalidate(&self, cwd: &str) {
        let canonical_cwd = normalize_status_key(cwd);
        let mut guard = self.in_flight.lock();
        guard.retain(|k, _| k.canonical_cwd != canonical_cwd);
    }

    /// Async variant of [`Self::invalidate`] that offloads path canonicalization to a blocking
    /// thread pool worker.
    pub async fn invalidate_async(&self, cwd: &str) {
        let canonical_cwd = normalize_status_key_async(cwd).await;
        let mut guard = self.in_flight.lock();
        guard.retain(|k, _| k.canonical_cwd != canonical_cwd);
    }

    /// Computes (or joins an in-flight computation of) `diff::status_with_options` for `cwd`.
    pub async fn status(
        &self,
        state: &Arc<DaemonState>,
        cwd: &str,
        options: StatusOptions,
    ) -> InFlightStatusResult {
        let canonical_cwd = normalize_status_key_async(cwd).await;
        let runner = Arc::clone(&state.git_runner);
        let env_map = state.env_resolver.current_env();
        let path = PathBuf::from(cwd);
        self.compute_status_with(canonical_cwd, options, move || async move {
            diff::status_with_options(&runner, &path, &env_map, options).await
        })
        .await
    }

    /// Subscribes to shared watcher-driven status refreshes for `watch_key`, spawning at most
    /// one refresh task per watched worktree regardless of subscriber count.
    pub fn subscribe_watched(
        self: &Arc<Self>,
        watch_key: String,
        state: Arc<DaemonState>,
    ) -> WatchedStatusSubscription {
        let watcher_rx = state.workspace_watcher.subscribe();
        let key_for_compute = watch_key.clone();
        let compute_fn = Arc::new(move || {
            let runner = Arc::clone(&state.git_runner);
            let env_now = state.env_resolver.current_env();
            let path = PathBuf::from(&key_for_compute);
            async move {
                diff::status_with_options(&runner, &path, &env_now, StatusOptions::WATCHED).await
            }
        });
        self.subscribe_watched_with(watch_key, watcher_rx, compute_fn)
    }

    fn subscribe_watched_with<F, Fut>(
        self: &Arc<Self>,
        watch_key: String,
        mut watcher_rx: broadcast::Receiver<String>,
        compute_fn: Arc<F>,
    ) -> WatchedStatusSubscription
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<GitStatusSummary, GitError>> + Send + 'static,
    {
        let mut guard = self.streams.lock();
        if let Some(existing) = guard.get(&watch_key)
            && !existing.task.is_finished()
        {
            let rx = existing.tx.subscribe();
            return WatchedStatusSubscription {
                hub: Arc::clone(self),
                watch_key,
                rx: Some(rx),
            };
        }

        let (tx, rx) = broadcast::channel::<Arc<GitStatusSummary>>(16);
        let tx_task = tx.clone();
        let hub_weak = Arc::downgrade(self);
        let key_for_task = watch_key.clone();
        let task = tokio::spawn(async move {
            loop {
                match watcher_rx.recv().await {
                    Ok(changed_key) => {
                        if changed_key != key_for_task {
                            continue;
                        }
                        // Coalesce additional watcher ticks that queued while the previous refresh ran.
                        while watcher_rx.try_recv().is_ok() {}
                        if tx_task.receiver_count() == 0 {
                            break;
                        }
                        let Some(hub) = hub_weak.upgrade() else {
                            break;
                        };
                        let compute_clone = Arc::clone(&compute_fn);
                        match hub
                            .compute_status_with(
                                key_for_task.clone(),
                                StatusOptions::WATCHED,
                                move || compute_clone(),
                            )
                            .await
                        {
                            Ok(summary) => {
                                let _ = tx_task.send(summary);
                            }
                            Err(err) => {
                                warn!(cwd = %key_for_task, error = %err, "failed refreshing watched git status");
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            if let Some(hub) = hub_weak.upgrade() {
                let mut streams = hub.streams.lock();
                let should_remove = match streams.get(&key_for_task) {
                    Some(entry) => entry.tx.receiver_count() == 0,
                    None => false,
                };
                if should_remove {
                    streams.remove(&key_for_task);
                }
            }
        });

        guard.insert(watch_key.clone(), WatchedStatusStream { tx, task });
        WatchedStatusSubscription {
            hub: Arc::clone(self),
            watch_key,
            rx: Some(rx),
        }
    }

    /// Aborts all shared watched-status refresh tasks during daemon shutdown.
    pub fn shutdown_all(&self) {
        let mut guard = self.streams.lock();
        for (_, stream) in guard.drain() {
            stream.task.abort();
        }
    }

    #[cfg(test)]
    fn active_stream_count(&self) -> usize {
        self.streams.lock().len()
    }
}

fn normalize_status_key(cwd: &str) -> String {
    let trimmed = cwd.trim();
    kingscode_git::watcher::normalize_watch_path(Path::new(trimmed))
        .to_string_lossy()
        .into_owned()
}

async fn normalize_status_key_async(cwd: &str) -> String {
    let owned = cwd.to_string();
    match tokio::task::spawn_blocking(move || normalize_status_key(&owned)).await {
        Ok(key) => key,
        Err(_) => cwd.to_string(),
    }
}

fn parse_params<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    match serde_json::from_value(params) {
        Ok(val) => Ok(val),
        Err(err) => Err(RpcError {
            code: "invalid_params".to_string(),
            message: format!("Invalid RPC params: {err}"),
        }),
    }
}

fn serialize_result<T: Serialize>(value: T) -> Result<Value, RpcError> {
    match serde_json::to_value(value) {
        Ok(val) => Ok(val),
        Err(err) => Err(RpcError {
            code: "internal_error".to_string(),
            message: format!("Failed to serialize RPC result: {err}"),
        }),
    }
}

/// The workspace snapshot "after turn N" within a thread (N = 0: before its first turn).
pub(crate) struct TurnBoundary {
    pub(crate) commit_sha: Option<String>,
    /// `HEAD` at that point, used to detect commits made since.
    pub(crate) head_sha: Option<String>,
    /// Staged index tree at that point, when known.
    pub(crate) index_sha: Option<String>,
}

/// Locates the checkpoint after turn `turn_index` in `turns` (non-superseded, in turn order).
///
/// Index 0 is the first turn's pre-turn checkpoint. Index `k` uses turn `k`'s post-turn
/// checkpoint, falling back to the next turn's pre-turn checkpoint; `HEAD` and the index come
/// from the next turn's pre-turn capture when there is one. Returns `None` when no live turn
/// has index `k`. With no turns at all, index 0 yields an empty boundary.
pub(crate) fn turn_boundary(turns: &[Turn], turn_index: i64) -> Option<TurnBoundary> {
    if turn_index == 0 {
        return Some(match turns.first() {
            Some(first) => TurnBoundary {
                commit_sha: first.pre_turn_commit_sha.clone(),
                head_sha: first.head_sha.clone(),
                index_sha: first.pre_turn_index_sha.clone(),
            },
            None => TurnBoundary {
                commit_sha: None,
                head_sha: None,
                index_sha: None,
            },
        });
    }
    let Some(position) = turns.iter().position(|turn| turn.turn_index == turn_index) else {
        return None;
    };
    let Some(turn) = turns.get(position) else {
        return None;
    };
    let next = turns.get(position + 1);
    let commit_sha = match turn.post_turn_commit_sha.clone() {
        Some(sha) => Some(sha),
        None => next.and_then(|next| next.pre_turn_commit_sha.clone()),
    };
    let head_sha = match next.and_then(|next| next.head_sha.clone()) {
        Some(sha) => Some(sha),
        None => turn.head_sha.clone(),
    };
    Some(TurnBoundary {
        commit_sha,
        head_sha,
        index_sha: next.and_then(|next| next.pre_turn_index_sha.clone()),
    })
}

/// Canonicalizes `cwd` and checks it lies inside a registered project root or thread worktree.
pub(crate) async fn authorize_cwd(
    state: &Arc<DaemonState>,
    cwd: &str,
) -> Result<PathBuf, RpcError> {
    let requested = match tokio::fs::canonicalize(cwd).await {
        Ok(path) => path,
        Err(err) => {
            return Err(RpcError {
                code: "invalid_params".to_string(),
                message: format!("Cannot access '{cwd}': {err}"),
            });
        }
    };
    let projects = match state.store.list_projects().await {
        Ok(list) => list,
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };
    let threads = match state.store.list_threads(None, true).await {
        Ok(list) => list,
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };
    let roots = projects.into_iter().map(|project| project.root_path).chain(
        threads
            .into_iter()
            .filter_map(|thread| thread.worktree_path),
    );
    for root in roots {
        if let Ok(canonical_root) = tokio::fs::canonicalize(&root).await
            && requested.starts_with(&canonical_root)
        {
            return Ok(requested);
        }
    }
    Err(RpcError {
        code: "outside_root".to_string(),
        message: format!("'{cwd}' is not inside a registered project or worktree"),
    })
}

/// Writes the commit message with the chosen text generation agent when a commit is requested
/// without one. `Ok(None)` when a message was given, no commit was asked for,
/// or there is nothing to commit (the action then reports that itself).
async fn generate_missing_commit_message(
    state: &Arc<DaemonState>,
    params: &GitRunStackedActionParams,
) -> Result<Option<String>, RpcError> {
    let wants_commit = matches!(
        params.action.as_str(),
        "commit" | "commit_push" | "commit_push_pr"
    );
    let has_message = params
        .commit_message
        .as_deref()
        .is_some_and(|message| !message.trim().is_empty());
    if !wants_commit || has_message {
        return Ok(None);
    }
    let cwd = Path::new(&params.cwd);
    let context =
        match diff::prepare_commit_context(&state.git_runner, cwd, params.file_paths.as_deref())
            .await
        {
            Ok(Some(context)) => context,
            Ok(None) => return Ok(None),
            Err(err) => return Err(map_git_error(err)),
        };
    let Some(agent_id) = params
        .text_generation_agent_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "No provider is available to write the commit message. Type a message, or choose a text generation model in Settings.".to_string(),
        });
    };
    let style = commit_style_for(state, params, agent_id).await;
    let prompt = commit_message_prompt(
        context.branch.as_deref(),
        &context.staged_summary,
        &context.staged_patch,
        &style,
    );
    match state
        .agent_manager
        .generate_commit_message(
            agent_id,
            params.text_generation_model.as_deref(),
            match params.text_generation_config_values.as_deref() {
                Some(values) => values,
                None => &[],
            },
            cwd,
            &prompt,
            &style,
        )
        .await
    {
        Ok(message) => Ok(Some(message.to_git_message())),
        Err(err) => Err(map_agent_error(err)),
    }
}

/// Largest `AGENTS.md` or `CLAUDE.md` passed to the model as style examples.
const MAX_REPOSITORY_INSTRUCTIONS_BYTES: u64 = 20_000;

/// The Source Control writing style for a generated commit message. Repository conventions,
/// the default, read recent subjects and the repository's agent instructions, with `CLAUDE.md`
/// only when a Claude agent writes the message.
async fn commit_style_for(
    state: &Arc<DaemonState>,
    params: &GitRunStackedActionParams,
    agent_id: &str,
) -> CommitStyle {
    let mode = match params.commit_style.as_ref() {
        Some(style) => style.mode.as_str(),
        None => "repo_conventions",
    };
    match mode {
        "conventional_commits" => return CommitStyle::conventional_commits(),
        "custom" => {
            let instructions = match params.commit_style.as_ref() {
                Some(style) => style.custom_instructions.as_deref(),
                None => None,
            };
            return CommitStyle::custom(match instructions {
                Some(text) => text,
                None => "",
            });
        }
        _ => {}
    }
    let cwd = Path::new(&params.cwd);
    let env_map = state.env_resolver.current_env();
    // A repository without commits has no subjects to learn from; that is not an error here.
    let subjects = match diff::recent_commit_subjects(&state.git_runner, cwd, &env_map).await {
        Ok(subjects) => subjects,
        Err(_) => Vec::new(),
    };
    let agents_md = read_repository_instructions(cwd, "AGENTS.md");
    let claude_md = if state.agent_manager.is_claude_agent(agent_id).await {
        read_repository_instructions(cwd, "CLAUDE.md")
    } else {
        String::new()
    };
    CommitStyle::repo_conventions(&subjects, &agents_md, &claude_md)
}

/// The trimmed text of `file_name` in `root`, or an empty string when it is missing, too large,
/// not a regular file, or resolves (through a symlink) outside `root`.
fn read_repository_instructions(root: &Path, file_name: &str) -> String {
    let (Ok(root), Ok(path)) = (
        std::fs::canonicalize(root),
        std::fs::canonicalize(root.join(file_name)),
    ) else {
        return String::new();
    };
    if !path.starts_with(&root) || path == root {
        return String::new();
    }
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_REPOSITORY_INSTRUCTIONS_BYTES => {}
        _ => return String::new(),
    }
    match std::fs::read_to_string(&path) {
        Ok(text) => text.trim().to_string(),
        Err(_) => String::new(),
    }
}

fn pull_request_status(info: GitPullRequestInfo) -> GitPullRequestStatus {
    GitPullRequestStatus {
        number: info.number,
        title: info.title,
        url: info.url,
        base_ref: info.base_ref,
        head_ref: info.head_ref,
        state: info.state,
        is_draft: info.is_draft,
        updated_at: info.updated_at,
    }
}

/// Writes a pull request title and description with the chosen text generation agent, as the
/// commit message writer does. `None` (so `gh pr create --fill` names it from the commits) when
/// no agent is chosen or the agent fails: a missing description must not block the PR.
async fn generate_pull_request_draft(
    state: &Arc<DaemonState>,
    params: &GitRunStackedActionParams,
    cwd: &Path,
    branches: &PullRequestBranches,
) -> PullRequestDraft {
    let fill_from_commits = PullRequestDraft {
        base_branch: Some(branches.base_branch.clone()),
        title: None,
        body: None,
    };
    let Some(agent_id) = params
        .text_generation_agent_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return fill_from_commits;
    };
    let (commit_log, diff_stat) =
        pull_requests::pull_request_change_summary(&state.git_runner, cwd, branches).await;
    if commit_log.trim().is_empty() {
        return fill_from_commits;
    }
    let prompt = pull_request_prompt(
        &branches.head_branch,
        &branches.base_branch,
        &commit_log,
        &diff_stat,
    );
    match state
        .agent_manager
        .generate_commit_message(
            agent_id,
            params.text_generation_model.as_deref(),
            match params.text_generation_config_values.as_deref() {
                Some(values) => values,
                None => &[],
            },
            cwd,
            &prompt,
            &CommitStyle::custom(""),
        )
        .await
    {
        Ok(message) => PullRequestDraft {
            base_branch: Some(branches.base_branch.clone()),
            title: Some(message.subject),
            body: Some(message.body),
        },
        Err(err) => {
            warn!(error = %err, "pull request description generation failed; using gh --fill");
            fill_from_commits
        }
    }
}

pub(crate) fn map_git_error(err: GitError) -> RpcError {
    let code = match err {
        GitError::OutsideRoot(_) => "outside_root",
        GitError::InvalidRef(_) | GitError::InvalidInput(_) => "invalid_params",
        GitError::NotFound(_) => "not_found",
        GitError::NotARepository(_) => "not_a_repository",
        GitError::BinaryFile(_) => "binary_file",
        GitError::Timeout(_) => "timeout",
        GitError::CommandFailed(_) => "git_error",
        GitError::Io(_) => "internal_error",
    };
    RpcError {
        code: code.to_string(),
        message: err.to_string(),
    }
}

fn git_status_to_protocol(s: GitStatusSummary) -> GitStatusResult {
    GitStatusResult {
        is_repo: s.is_repo,
        has_primary_remote: s.has_primary_remote,
        is_default_ref: s.is_default_ref,
        ref_name: s.ref_name,
        has_working_tree_changes: s.has_working_tree_changes,
        root_path: s.root_path,
        files: s
            .files
            .into_iter()
            .map(|f| GitStatusFileStat {
                path: f.path,
                insertions: f.insertions,
                deletions: f.deletions,
            })
            .collect(),
        insertions: s.insertions,
        deletions: s.deletions,
        default_base_ref: s.default_base_ref,
        branch_insertions: s.branch_insertions,
        branch_deletions: s.branch_deletions,
        has_upstream: s.has_upstream,
        ahead_count: s.ahead_count,
        behind_count: s.behind_count,
        ahead_of_default_count: s.ahead_of_default_count,
        refs_digest: s.refs_digest,
    }
}

fn setup_snapshot_to_protocol(s: SetupSnapshotUpdate) -> WorktreeSetupSnapshot {
    WorktreeSetupSnapshot {
        thread_id: s.thread_id,
        phase: s.phase,
        started_at_ms: s.started_at_ms,
        ended_at_ms: s.ended_at_ms,
        branch: s.branch,
        base_ref: s.base_ref,
        worktree_path: s.worktree_path,
        setup_script_command: s.setup_script_command,
        stages: s
            .stages
            .into_iter()
            .map(|st| WorktreeSetupStage {
                id: st.id.to_string(),
                status: st.status,
                started_at_ms: st.started_at_ms,
                ended_at_ms: st.ended_at_ms,
                percent: st.percent,
                detail: st.detail,
                tail: st.tail,
            })
            .collect(),
        error: s.error,
        sequence: s.sequence,
    }
}

/// Ensures a `Worktree`-mode thread creation has a real locked Git worktree on disk
/// before inserting the SQLite row.
pub(crate) async fn prepare_worktree_for_thread(
    state: &Arc<DaemonState>,
    params: &mut ThreadCreateParams,
) -> Result<(Option<Project>, Option<String>), RpcError> {
    if params.workspace_mode != Some(WorkspaceMode::Worktree) {
        return Ok((None, None));
    }
    let project = match state.store.get_project(&params.project_id).await {
        Ok(p) => p,
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };
    let settings = match state.store.get_settings().await {
        Ok(s) => s,
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };

    let thread_id = match params
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(existing) => existing.to_string(),
        None => Uuid::new_v4().to_string(),
    };
    params.id = Some(thread_id.clone());

    if let Some(ref existing_wt) = params.worktree_path
        && !existing_wt.trim().is_empty()
    {
        return Ok((Some(project), Some(thread_id)));
    }

    let base_ref = match params
        .base_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(b) => b.to_string(),
        None => project.default_branch.clone(),
    };
    let base_dir = worktree::default_worktrees_base_dir(settings.worktrees_dir.as_deref());
    let env_map = state.env_resolver.current_env();
    let start_from_origin = params.start_from_origin == Some(true);

    let created = match worktree::create_worktree(
        &state.git_runner,
        Path::new(&project.root_path),
        &env_map,
        &base_dir,
        &thread_id,
        &base_ref,
        params.branch.as_deref(),
        Some(&base_ref),
        None,
        start_from_origin,
    )
    .await
    {
        Ok(wt) => wt,
        Err(err) => return Err(map_git_error(err)),
    };

    params.worktree_path = Some(created.path);
    params.branch = Some(created.branch);
    params.base_ref = Some(created.base_ref);
    Ok((Some(project), Some(thread_id)))
}

/// Launches `project.setup_script` asynchronously for a newly created worktree thread.
/// Returns whether there was setup to run (a worktree with a script or submodules).
pub(crate) fn maybe_start_worktree_setup(
    state: &Arc<DaemonState>,
    project: Project,
    thread_id: String,
    worktree_path: Option<String>,
    branch: Option<String>,
    base_ref: Option<String>,
    submodules: Option<WorktreeSubmodulesMode>,
) -> bool {
    let script = project
        .setup_script
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let Some(wt_path) = worktree_path else {
        return false;
    };
    let submodule_args: Option<&'static [&'static str]> = match submodules {
        Some(WorktreeSubmodulesMode::Recursive) => Some(RECURSIVE_SUBMODULE_ARGS),
        Some(WorktreeSubmodulesMode::TopLevel) => Some(TOP_LEVEL_SUBMODULE_ARGS),
        Some(WorktreeSubmodulesMode::None) | None => None,
    }
    .filter(|_| Path::new(&wt_path).join(".gitmodules").is_file());
    if script.is_none() && submodule_args.is_none() {
        return false;
    }
    let store = state.store.clone();
    let tid = thread_id.clone();
    let mut env_map = state.env_resolver.current_env();
    for (key, value) in &project.env_vars {
        env_map.insert(key.clone(), value.clone());
    }
    let runner = Arc::clone(&state.setup_runner);
    let git_runner = Arc::clone(&state.git_runner);
    let agent_manager = Arc::clone(&state.agent_manager);
    tokio::spawn(async move {
        let _ = store
            .update_thread_status(&tid, ThreadStatus::SetupRunning, None)
            .await;
        if let Some(args) = submodule_args {
            let outcome = git_runner
                .run(
                    Path::new(&wt_path),
                    &env_map,
                    args,
                    false,
                    SUBMODULE_INIT_TIMEOUT,
                    None,
                )
                .await;
            let failure = match outcome {
                Ok(out) if out.success => None,
                Ok(out) => Some(out.stderr_lossy().trim().to_string()),
                Err(err) => Some(err.to_string()),
            };
            if let Some(detail) = failure {
                let _ = store
                    .update_thread_status(
                        &tid,
                        ThreadStatus::SetupFailed,
                        Some(format!("Initializing submodules failed: {detail}")),
                    )
                    .await;
                return;
            }
        }
        let Some(script) = script else {
            let _ = store
                .update_thread_status(&tid, ThreadStatus::Idle, None)
                .await;
            drain_queued_after_setup(&store, &agent_manager, &tid).await;
            return;
        };
        let finish_store = store.clone();
        let finish_tid = tid.clone();
        let finish_agents = Arc::clone(&agent_manager);
        let on_finish: Arc<dyn Fn(Result<(), String>) + Send + Sync> = Arc::new(move |res| {
            let st = finish_store.clone();
            let id = finish_tid.clone();
            let agents = Arc::clone(&finish_agents);
            tokio::spawn(async move {
                match res {
                    Ok(()) => {
                        let _ = st.update_thread_status(&id, ThreadStatus::Idle, None).await;
                        drain_queued_after_setup(&st, &agents, &id).await;
                    }
                    Err(err_msg) => {
                        let _ = st
                            .update_thread_status(&id, ThreadStatus::SetupFailed, Some(err_msg))
                            .await;
                    }
                }
            });
        });
        runner.spawn_setup_script(tid, wt_path, branch, base_ref, script, env_map, on_finish);
    });
    true
}

/// Starts the first queued message on `thread_id` if the user submitted one while worktree setup
/// was still running.
async fn drain_queued_after_setup(
    store: &kingscode_core::CoreStore,
    agent_manager: &kingscode_agents::AgentManager,
    thread_id: &str,
) {
    let has_queued = match store.list_queued_messages(thread_id).await {
        Ok(list) => !list.is_empty(),
        Err(_) => false,
    };
    if has_queued
        && let Err(err) = agent_manager
            .start_queued_signaled(thread_id, None, None)
            .await
    {
        warn!(
            thread_id = %thread_id,
            error = %err,
            "failed to start message queued during worktree setup"
        );
    }
}

const RECURSIVE_SUBMODULE_ARGS: &[&str] = &["submodule", "update", "--init", "--recursive"];
const TOP_LEVEL_SUBMODULE_ARGS: &[&str] = &["submodule", "update", "--init"];

/// Submodule clones can be large; a worktree's setup waits this long for them.
const SUBMODULE_INIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// Dispatches `thread.worktree_occupants`, `workspace.*`, `git.*`, and `worktree.*` RPCs.
pub(crate) async fn dispatch_workspace_or_git_rpc(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    subs: &ConnectionSubscriptions,
    req_seq: u64,
) -> Result<Value, RpcError> {
    match method {
        "thread.worktree_occupants" => {
            let parsed: ThreadWorktreeOccupantsParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let thread_ids = match state
                .store
                .list_worktree_thread_ids(&parsed.worktree_path)
                .await
            {
                Ok(ids) => ids,
                Err(err) => return Err(crate::ws::map_core_error(err)),
            };
            serialize_result(ThreadWorktreeOccupantsResult { thread_ids })
        }
        "workspace.list_entries" => {
            let parsed: WorkspaceListEntriesParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let res = tokio::task::spawn_blocking(move || {
                workspace_fs::list_entries(&parsed.cwd, parsed.directory_path.as_deref())
            })
            .await;
            let (items, truncated) = match res {
                Ok(Ok(pair)) => pair,
                Ok(Err(err)) => return Err(map_git_error(err)),
                Err(err) => {
                    return Err(RpcError {
                        code: "internal_error".to_string(),
                        message: format!("workspace task failed: {err}"),
                    });
                }
            };
            serialize_result(WorkspaceListEntriesResult {
                entries: items
                    .into_iter()
                    .map(|e| WorkspaceEntryItem {
                        path: e.path,
                        kind: e.kind,
                        ignored: e.ignored,
                    })
                    .collect(),
                truncated,
            })
        }
        "workspace.read_file" => {
            let parsed: WorkspaceReadFileParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let allow_missing = parsed.allow_missing == Some(true);
            let res = tokio::task::spawn_blocking(move || {
                workspace_fs::read_file(&parsed.cwd, &parsed.relative_path, allow_missing)
            })
            .await;
            let read = match res {
                Ok(Ok(r)) => r,
                Ok(Err(err)) => return Err(map_git_error(err)),
                Err(err) => {
                    return Err(RpcError {
                        code: "internal_error".to_string(),
                        message: format!("workspace read failed: {err}"),
                    });
                }
            };
            serialize_result(WorkspaceReadFileResult {
                relative_path: read.relative_path,
                contents: read.contents,
                byte_length: read.byte_length,
                truncated: read.truncated,
                exists: read.exists,
            })
        }
        "workspace.write_file" => {
            let parsed: WorkspaceWriteFileParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let res = tokio::task::spawn_blocking(move || {
                workspace_fs::write_file(&parsed.cwd, &parsed.relative_path, &parsed.contents)
            })
            .await;
            let rel = match res {
                Ok(Ok(r)) => r,
                Ok(Err(err)) => return Err(map_git_error(err)),
                Err(err) => {
                    return Err(RpcError {
                        code: "internal_error".to_string(),
                        message: format!("workspace write failed: {err}"),
                    });
                }
            };
            serialize_result(WorkspaceWriteFileResult { relative_path: rel })
        }
        "workspace.search_entries" => {
            let parsed: WorkspaceSearchEntriesParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let limit = match usize::try_from(parsed.limit) {
                Ok(n) => n,
                Err(_) => 100,
            };
            let image_only = parsed.image_only == Some(true);
            let res = tokio::task::spawn_blocking(move || {
                workspace_fs::search_entries(
                    &parsed.cwd,
                    &parsed.query,
                    limit,
                    parsed.kind.as_deref(),
                    image_only,
                )
            })
            .await;
            let (entries, truncated) = match res {
                Ok(Ok(pair)) => pair,
                Ok(Err(err)) => return Err(map_git_error(err)),
                Err(err) => {
                    return Err(RpcError {
                        code: "internal_error".to_string(),
                        message: format!("workspace search failed: {err}"),
                    });
                }
            };
            serialize_result(WorkspaceSearchEntriesResult {
                entries: entries
                    .into_iter()
                    .map(|e| WorkspaceEntryItem {
                        path: e.path,
                        kind: e.kind,
                        ignored: e.ignored,
                    })
                    .collect(),
                truncated,
            })
        }
        "workspace.search_contents" => {
            let parsed: WorkspaceSearchContentsParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let limit = match usize::try_from(parsed.limit) {
                Ok(n) => n,
                Err(_) => 200,
            };
            let res = tokio::task::spawn_blocking(move || {
                workspace_fs::search_contents(
                    &parsed.cwd,
                    &parsed.query,
                    limit,
                    parsed.case_sensitive,
                    parsed.whole_word,
                    parsed.use_regex,
                )
            })
            .await;
            let out = match res {
                Ok(Ok(o)) => o,
                Ok(Err(err)) => return Err(map_git_error(err)),
                Err(err) => {
                    return Err(RpcError {
                        code: "internal_error".to_string(),
                        message: format!("workspace content search failed: {err}"),
                    });
                }
            };
            serialize_result(WorkspaceSearchContentsResult {
                matches: out
                    .matches
                    .into_iter()
                    .map(|m| WorkspaceContentMatch {
                        path: m.path,
                        line_number: m.line_number,
                        line_content: m.line_content,
                        match_ranges: m
                            .match_ranges
                            .into_iter()
                            .map(|r| WorkspaceContentMatchRange {
                                start: r.start,
                                end: r.end,
                            })
                            .collect(),
                    })
                    .collect(),
                truncated: out.truncated,
                regex_fallback_error: out.regex_fallback_error,
            })
        }
        "workspace.list_ignored_files" => {
            let parsed: WorkspaceListIgnoredParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let (files, truncated) = match workspace_fs::list_ignored_files(
                &state.git_runner,
                &parsed.cwd,
                &env_map,
                parsed.query.as_deref(),
            )
            .await
            {
                Ok(pair) => pair,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(WorkspaceListIgnoredResult {
                files: files
                    .into_iter()
                    .map(|f| WorkspaceIgnoredFile {
                        path: f.path,
                        byte_length: f.byte_length,
                    })
                    .collect(),
                truncated,
            })
        }
        "workspace.get_metadata" => {
            let parsed: WorkspaceGetMetadataParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let res =
                tokio::task::spawn_blocking(move || workspace_fs::get_metadata(&parsed.paths))
                    .await;
            let entries = match res {
                Ok(Ok(list)) => list,
                Ok(Err(err)) => return Err(map_git_error(err)),
                Err(err) => {
                    return Err(RpcError {
                        code: "internal_error".to_string(),
                        message: format!("metadata task failed: {err}"),
                    });
                }
            };
            serialize_result(WorkspaceGetMetadataResult {
                entries: entries
                    .into_iter()
                    .map(|opt| {
                        opt.map(|m| WorkspacePathMetadata {
                            kind: m.kind,
                            byte_length: m.byte_length,
                            mime_type: m.mime_type,
                        })
                    })
                    .collect(),
            })
        }
        "git.turn_diff" => {
            let parsed: GitTurnDiffParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            turn_diff(state, parsed).await
        }
        "git.pr_status" => {
            let parsed: GitPrStatusParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let cwd = match authorize_cwd(state, &parsed.cwd).await {
                Ok(path) => path,
                Err(e) => return Err(e),
            };
            let env_map: HashMap<String, String> =
                state.env_resolver.current_env().into_iter().collect();
            let info = match kingscode_git::fetch_pr_status(
                &state.git_runner,
                &state.pr_status_cache,
                &cwd,
                &env_map,
                parsed.force_refresh == Some(true),
            )
            .await
            {
                Ok(info) => info,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(GitPrStatusResult {
                pr: info.map(pull_request_status),
            })
        }
        "git.status" => {
            let parsed: GitCwdParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let st = match state
                .git_status_hub
                .status(state, &parsed.cwd, StatusOptions::FULL)
                .await
            {
                Ok(s) => s,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(git_status_to_protocol((*st).clone()))
        }
        "git.list_refs" => {
            let parsed: GitListRefsParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let res = match diff::list_refs(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                parsed.query.as_deref(),
                parsed.cursor,
                parsed.include_matching_remote_refs == Some(true),
                parsed.ref_kind.as_deref(),
                parsed.limit,
            )
            .await
            {
                Ok(r) => r,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(GitListRefsResult {
                is_at_repository_root: res.is_at_repository_root,
                refs: res
                    .refs
                    .into_iter()
                    .map(|r| GitRefItem {
                        name: r.name,
                        is_remote: r.is_remote,
                        remote_name: r.remote_name,
                        upstream_ref: r.upstream_ref,
                        current: r.current,
                        is_default: r.is_default,
                        worktree_path: r.worktree_path,
                    })
                    .collect(),
                is_repo: res.is_repo,
                has_primary_remote: res.has_primary_remote,
                next_cursor: res.next_cursor,
                total_count: res.total_count,
            })
        }
        "git.create_ref" => {
            let parsed: GitCreateRefParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let ref_name = match diff::create_ref(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &parsed.ref_name,
                parsed.switch_ref == Some(true),
            )
            .await
            {
                Ok(r) => r,
                Err(err) => return Err(map_git_error(err)),
            };
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            serialize_result(GitCreateRefResult { ref_name })
        }
        "git.switch_ref" => {
            let parsed: GitSwitchRefParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let ref_name = match diff::switch_ref(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &parsed.ref_name,
            )
            .await
            {
                Ok(r) => r,
                Err(err) => return Err(map_git_error(err)),
            };
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            serialize_result(GitSwitchRefResult { ref_name })
        }
        "git.init" => {
            let parsed: GitCwdParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            if let Err(err) =
                diff::init_repo(&state.git_runner, Path::new(&parsed.cwd), &env_map).await
            {
                return Err(map_git_error(err));
            }
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            Ok(json!({}))
        }
        "git.pull" => {
            let parsed: GitCwdParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let (status, ref_name, upstream_ref) =
                match diff::pull(&state.git_runner, Path::new(&parsed.cwd), &env_map).await {
                    Ok(res) => res,
                    Err(err) => return Err(map_git_error(err)),
                };
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            serialize_result(GitPullResult {
                status,
                ref_name,
                upstream_ref,
            })
        }
        "git.worktree_create" => {
            let parsed: GitCreateWorktreeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let settings = match state.store.get_settings().await {
                Ok(s) => s,
                Err(err) => return Err(crate::ws::map_core_error(err)),
            };
            let base_dir = worktree::default_worktrees_base_dir(settings.worktrees_dir.as_deref());
            let env_map = state.env_resolver.current_env();
            let tid = match parsed
                .thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(t) => t.to_string(),
                None => Uuid::new_v4().to_string(),
            };
            let created = match worktree::create_worktree(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &base_dir,
                &tid,
                &parsed.ref_name,
                parsed.new_ref_name.as_deref(),
                parsed.base_ref_name.as_deref(),
                parsed.path.as_deref(),
                parsed.start_from_origin == Some(true),
            )
            .await
            {
                Ok(c) => c,
                Err(err) => return Err(map_git_error(err)),
            };
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            state.git_status_hub.invalidate_async(&created.path).await;
            serialize_result(GitCreateWorktreeResult {
                path: created.path,
                ref_name: created.branch,
            })
        }
        "git.worktree_remove" => {
            let parsed: GitRemoveWorktreeParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let branch_to_delete = if parsed.delete_branch == Some(true) {
                parsed.branch.as_deref()
            } else {
                None
            };
            if let Err(err) = worktree::remove_worktree(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &parsed.path,
                parsed.thread_id.as_deref(),
                parsed.force == Some(true),
                branch_to_delete,
                parsed.force_delete_branch == Some(true),
            )
            .await
            {
                return Err(map_git_error(err));
            }
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            state.git_status_hub.invalidate_async(&parsed.path).await;
            serialize_result(GitRemoveWorktreeResult { removed: true })
        }
        "git.branch_merged" => {
            let parsed: GitBranchMergedParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let merged = match worktree::is_branch_merged(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &parsed.branch,
                parsed.base_ref.as_deref(),
            )
            .await
            {
                Ok(b) => b,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(GitBranchMergedResult { merged })
        }
        "git.diff_preview" => {
            let parsed: GitDiffPreviewParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let filter_owned = parsed.file;
            let file_filter_tuple = filter_owned.as_ref().map(|f| {
                (
                    f.path.as_str(),
                    f.previous_path.as_deref(),
                    f.source_kind.as_str(),
                )
            });
            let sources = match diff::diff_preview(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                parsed.base_ref.as_deref(),
                parsed.merge_base.as_deref(),
                parsed.commit_sha.as_deref(),
                parsed.ignore_whitespace == Some(true),
                parsed.source_kind.as_deref(),
                parsed.metadata_only == Some(true),
                file_filter_tuple,
            )
            .await
            {
                Ok(list) => list,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(GitDiffPreviewResult {
                cwd: parsed.cwd,
                generated_at_ms: crate::http::now_epoch_ms(),
                sources: sources
                    .into_iter()
                    .map(|s| GitDiffSource {
                        id: s.id,
                        kind: s.kind,
                        title: s.title,
                        commit_subject: s.commit_subject,
                        base_ref: s.base_ref,
                        head_ref: s.head_ref,
                        merge_base: s.merge_base,
                        diff: s.diff,
                        diff_hash: s.diff_hash,
                        truncated: s.truncated,
                        patches_deferred: s.patches_deferred,
                        files: s
                            .files
                            .into_iter()
                            .map(|f| GitDiffFileStat {
                                path: f.path,
                                previous_path: f.previous_path,
                                change_type: f.change_type,
                                additions: f.additions,
                                deletions: f.deletions,
                            })
                            .collect(),
                    })
                    .collect(),
            })
        }
        "git.diff_file_contents" => {
            let parsed: GitDiffFileContentsParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let contents = match diff::diff_file_contents(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &parsed.source_kind,
                &parsed.change_type,
                parsed.base_ref.as_deref(),
                parsed.head_ref.as_deref(),
                &parsed.old_path,
                &parsed.new_path,
            )
            .await
            {
                Ok(c) => c,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(GitDiffFileContentsResult {
                old_contents: contents.old_contents,
                new_contents: contents.new_contents,
            })
        }
        "git.branch_commits" => {
            let parsed: GitBranchCommitsParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let (commits, truncated) = match diff::branch_commits(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                parsed.base_ref.as_deref(),
            )
            .await
            {
                Ok(res) => res,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(GitBranchCommitsResult {
                commits: commits
                    .into_iter()
                    .map(|c| GitBranchCommit {
                        sha: c.sha,
                        subject: c.subject,
                        committed_at: c.committed_at,
                    })
                    .collect(),
                truncated,
            })
        }
        "git.stage_hunk" => {
            let parsed: GitStageHunkParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            if let Err(err) = diff::stage_hunk(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &parsed.patch,
            )
            .await
            {
                return Err(map_git_error(err));
            }
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            Ok(json!({}))
        }
        "git.discard_file" => {
            let parsed: GitDiscardFileParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            if let Err(err) = diff::discard_file(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &parsed.path,
            )
            .await
            {
                return Err(map_git_error(err));
            }
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            Ok(json!({}))
        }
        "git.run_stacked_action" | "git.run_staged_action" => {
            let mut parsed: GitRunStackedActionParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            // A distinct method makes old daemons reject a staged-only request instead of
            // ignoring a new option and staging the entire working tree.
            if method == "git.run_staged_action" {
                if parsed.file_paths.is_some()
                    || !matches!(
                        parsed.action.as_str(),
                        "commit" | "commit_push" | "commit_push_pr"
                    )
                {
                    return Err(map_git_error(GitError::InvalidInput(
                        "A staged commit requires a commit action without file paths.".to_string(),
                    )));
                }
                if let Err(err) = authorize_cwd(state, &parsed.cwd).await {
                    return Err(err);
                }
                parsed.file_paths = Some(Vec::new());
            } else {
                // Legacy clients use an empty list to mean all files.
                parsed.file_paths = parsed.file_paths.filter(|paths| !paths.is_empty());
            }
            let wants_pull_request =
                matches!(parsed.action.as_str(), "create_pr" | "commit_push_pr");
            let env_map = state.env_resolver.current_env();
            let pr_cwd = if wants_pull_request {
                let cwd = match authorize_cwd(state, &parsed.cwd).await {
                    Ok(path) => path,
                    Err(e) => return Err(e),
                };
                // Refuse before committing or pushing anything when the PR could never be
                // opened (detached HEAD, or on the base branch without a new feature branch).
                if parsed.feature_branch != Some(true)
                    && let Err(err) = pull_requests::pull_request_branches(
                        &state.git_runner,
                        &cwd,
                        &env_map,
                        None,
                    )
                    .await
                {
                    return Err(map_git_error(err));
                }
                Some(cwd)
            } else {
                None
            };
            let generated_message = match generate_missing_commit_message(state, &parsed).await {
                Ok(message) => message,
                Err(err) => return Err(err),
            };
            let commit_message = match generated_message {
                Some(ref message) => Some(message.as_str()),
                None => parsed.commit_message.as_deref(),
            };
            let outcome = match diff::run_stacked_action(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &parsed.action,
                commit_message,
                parsed.feature_branch == Some(true),
                parsed.file_paths.as_deref(),
            )
            .await
            {
                Ok(o) => o,
                Err(err) => return Err(map_git_error(err)),
            };
            let (pr_status, pull_request) = match pr_cwd {
                Some(cwd) => {
                    let branches = match pull_requests::pull_request_branches(
                        &state.git_runner,
                        &cwd,
                        &env_map,
                        None,
                    )
                    .await
                    {
                        Ok(branches) => branches,
                        Err(err) => return Err(map_git_error(err)),
                    };
                    let draft = generate_pull_request_draft(state, &parsed, &cwd, &branches).await;
                    match pull_requests::create_pull_request(
                        &state.pr_status_cache,
                        &cwd,
                        &env_map,
                        &branches,
                        &draft,
                    )
                    .await
                    {
                        Ok(created) => (
                            if created.already_existed {
                                "opened_existing"
                            } else {
                                "created"
                            },
                            Some(pull_request_status(created.info)),
                        ),
                        Err(err) => return Err(map_git_error(err)),
                    }
                }
                None => ("skipped_not_requested", None),
            };
            if outcome.commit_status == "created" {
                let _ = state
                    .telemetry
                    .track(crate::telemetry::TelemetryEvent::FeatureUsed {
                        feature: "git_commit",
                    });
            }
            if outcome.push_status == "pushed" {
                let _ = state
                    .telemetry
                    .track(crate::telemetry::TelemetryEvent::FeatureUsed {
                        feature: "git_push",
                    });
            }
            if pr_status == "created" {
                let _ = state
                    .telemetry
                    .track(crate::telemetry::TelemetryEvent::FeatureUsed {
                        feature: "pr_created",
                    });
            }
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            serialize_result(GitRunStackedActionResult {
                action: parsed.action,
                branch_created: outcome.branch_created,
                commit_status: outcome.commit_status.to_string(),
                commit_sha: outcome.commit_sha,
                commit_subject: outcome.commit_subject,
                push_status: outcome.push_status.to_string(),
                pushed_branch: outcome.pushed_branch,
                upstream_branch: outcome.upstream_branch,
                set_upstream: outcome.set_upstream,
                pr_status: pr_status.to_string(),
                pull_request,
            })
        }
        "git.resolve_pull_request" => {
            let parsed: GitResolvePullRequestParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let cwd = match authorize_cwd(state, &parsed.cwd).await {
                Ok(path) => path,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            match pull_requests::resolve_pull_request(&cwd, &env_map, &parsed.reference).await {
                Ok(info) => serialize_result(GitResolvePullRequestResult {
                    pull_request: pull_request_status(info),
                }),
                Err(err) => Err(map_git_error(err)),
            }
        }
        "git.prepare_pull_request_thread" => {
            let parsed: GitPreparePullRequestThreadParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let is_worktree = match parsed.mode.as_str() {
                "worktree" => true,
                "local" => false,
                other => {
                    return Err(RpcError {
                        code: "invalid_params".to_string(),
                        message: format!("unknown checkout mode '{other}'"),
                    });
                }
            };
            let cwd = match authorize_cwd(state, &parsed.cwd).await {
                Ok(path) => path,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let info = match pull_requests::resolve_pull_request(&cwd, &env_map, &parsed.reference)
                .await
            {
                Ok(info) => info,
                Err(err) => return Err(map_git_error(err)),
            };
            let fetched = match pull_requests::fetch_pull_request_branch(
                &state.git_runner,
                &cwd,
                &env_map,
                info.number,
            )
            .await
            {
                Ok(fetched) => fetched,
                Err(err) => return Err(map_git_error(err)),
            };
            let (branch, worktree_path) = if is_worktree {
                let settings = match state.store.get_settings().await {
                    Ok(s) => s,
                    Err(err) => return Err(crate::ws::map_core_error(err)),
                };
                let base_dir =
                    worktree::default_worktrees_base_dir(settings.worktrees_dir.as_deref());
                let worktree_owner = match parsed
                    .thread_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                {
                    Some(id) => id.to_string(),
                    None => Uuid::new_v4().to_string(),
                };
                match worktree::create_worktree(
                    &state.git_runner,
                    &cwd,
                    &env_map,
                    &base_dir,
                    &worktree_owner,
                    &fetched.branch,
                    None,
                    None,
                    None,
                    false,
                )
                .await
                {
                    // `create_worktree` makes its own branch at the PR head when `pr/<n>` is
                    // already checked out elsewhere.
                    Ok(created) => (created.branch, Some(created.path)),
                    Err(err) => return Err(map_git_error(err)),
                }
            } else {
                if let Err(err) = pull_requests::switch_to_clean_branch(
                    &state.git_runner,
                    &cwd,
                    &env_map,
                    &fetched.branch,
                )
                .await
                {
                    return Err(map_git_error(err));
                }
                (fetched.branch, None)
            };
            let _ = state
                .telemetry
                .track(crate::telemetry::TelemetryEvent::FeatureUsed {
                    feature: "pr_checkout",
                });
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            if let Some(ref wt_path) = worktree_path {
                state.git_status_hub.invalidate_async(wt_path).await;
            }
            serialize_result(GitPreparePullRequestThreadResult {
                pull_request: pull_request_status(info),
                branch,
                worktree_path,
                is_on_pull_request_head: fetched.is_on_pull_request_head,
            })
        }
        "git.subscribe_status" => {
            let parsed: GitCwdParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let watch_key = match state
                .workspace_watcher
                .watch(&state.git_runner, &parsed.cwd, &env_map)
                .await
            {
                Ok(k) => k,
                Err(err) => {
                    warn!(cwd = %parsed.cwd, error = %err, "workspace watch failed; returning snapshot without watcher");
                    String::new()
                }
            };
            if !watch_key.is_empty() {
                if let Some(tx_clone) = reply_tx.upgrade() {
                    let mut status_sub = state
                        .git_status_hub
                        .subscribe_watched(watch_key.clone(), Arc::clone(state));
                    let client_cwd = parsed.cwd.clone();
                    let handle = tokio::spawn(async move {
                        loop {
                            match status_sub.recv().await {
                                Ok(sum) => {
                                    let dto = git_status_to_protocol((*sum).clone());
                                    if let Ok(payload) = serde_json::to_value(dto)
                                        && tx_clone
                                            .send(WsOutbound::text(ServerFrame::TopicEvent {
                                                topic: format!("git:{client_cwd}"),
                                                payload,
                                            }))
                                            .await
                                            .is_err()
                                    {
                                        break;
                                    }
                                }
                                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(broadcast::error::RecvError::Closed) => break,
                            }
                        }
                    });
                    subs.set_git_task(state, parsed.cwd.clone(), watch_key, handle, req_seq);
                } else {
                    state.workspace_watcher.unwatch(&watch_key);
                }
            }
            let initial = match state
                .git_status_hub
                .status(state, &parsed.cwd, StatusOptions::WATCHED)
                .await
            {
                Ok(s) => s,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(git_status_to_protocol((*initial).clone()))
        }
        "git.unsubscribe_status" => {
            let parsed: GitCwdParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            subs.remove_git_task(state, &parsed.cwd, req_seq);
            Ok(json!({ "unsubscribed": true }))
        }
        "worktree.setup_subscribe" => {
            let parsed: WorktreeSetupThreadParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let rx_opt = reply_tx
                .upgrade()
                .map(|tx| (tx, state.setup_runner.subscribe()));
            let latest = state
                .setup_runner
                .latest_snapshot(&parsed.thread_id)
                .map(setup_snapshot_to_protocol);
            if let Some((tx_clone, mut rx)) = rx_opt {
                let tid = parsed.thread_id.clone();
                let handle = tokio::spawn(async move {
                    loop {
                        match rx.recv().await {
                            Ok(snap) => {
                                if snap.thread_id != tid {
                                    continue;
                                }
                                let dto = setup_snapshot_to_protocol(snap);
                                if let Ok(payload) = serde_json::to_value(dto)
                                    && tx_clone
                                        .send(WsOutbound::text(ServerFrame::TopicEvent {
                                            topic: format!("worktree_setup:{tid}"),
                                            payload,
                                        }))
                                        .await
                                        .is_err()
                                {
                                    break;
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                subs.set_setup_task(parsed.thread_id, handle, req_seq);
            }
            serialize_result(latest)
        }
        "worktree.setup_cancel" => {
            let parsed: WorktreeSetupThreadParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let cancelled = state.setup_runner.cancel(&parsed.thread_id).await;
            serialize_result(WorktreeSetupCancelResult { cancelled })
        }
        "workspace.list_folders" => {
            let parsed: WorkspaceListFoldersParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let project = match state.store.get_project(&parsed.project_id).await {
                Ok(p) => p,
                Err(err) => return Err(crate::ws::map_core_error(err)),
            };
            let mut folders: Vec<WorkspaceFolderInfo> =
                project_folders::child_folders(Path::new(&project.root_path))
                    .into_iter()
                    .filter(|child| child.is_git_repository)
                    .map(|child| WorkspaceFolderInfo {
                        name: child.name,
                        path: child.path,
                        state: "git".to_string(),
                        discovered: true,
                    })
                    .collect();
            for tracked in project.tracked_folders {
                if folders.iter().any(|folder| folder.path == tracked.path) {
                    continue;
                }
                folders.push(WorkspaceFolderInfo {
                    state: project_folders::folder_state(Path::new(&tracked.path)).to_string(),
                    name: tracked.name,
                    path: tracked.path,
                    discovered: false,
                });
            }
            serialize_result(WorkspaceListFoldersResult { folders })
        }
        "workspace.scan_folders" => {
            let parsed: WorkspaceScanFoldersParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let root = match authorize_cwd(state, &parsed.workspace_root).await {
                Ok(path) => path,
                Err(e) => return Err(e),
            };
            serialize_result(project_folders::scan(&root))
        }
        "workspace.app_icon" => {
            let parsed: kingscode_protocol::WorkspaceAppIconParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            serialize_result(crate::app_icon::app_icon(&state.data_dir, &parsed).await)
        }
        "workspace.find_favicon" => {
            let parsed: WorkspaceFindFaviconParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let root = match authorize_cwd(state, &parsed.cwd).await {
                Ok(path) => path,
                Err(e) => return Err(e),
            };
            serialize_result(WorkspaceFindFaviconResult {
                path: project_folders::find_favicon(&root),
            })
        }
        "git.project_identities" => {
            let parsed: GitProjectIdentitiesParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let projects = match state.store.list_projects().await {
                Ok(list) => list,
                Err(err) => return Err(crate::ws::map_core_error(err)),
            };
            let env_map = state.env_resolver.current_env();
            let mut identities = Vec::new();
            for project in projects {
                if let Some(ids) = parsed.project_ids.as_ref()
                    && !ids.contains(&project.id)
                {
                    continue;
                }
                let root = PathBuf::from(&project.root_path);
                if !root.is_dir() {
                    continue;
                }
                if let Some(info) =
                    kingscode_git::identity::repository_identity(&state.git_runner, &env_map, &root)
                        .await
                {
                    identities.push(GitProjectIdentity {
                        project_id: project.id,
                        root_path: info.root_path,
                        remote_name: info.remote_name,
                        remote_url: info.remote_url,
                    });
                }
            }
            serialize_result(GitProjectIdentitiesResult { identities })
        }
        "git.lookup_repository" => {
            let parsed: GitLookupRepositoryParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let info = match source_control::lookup_repository(&env_map, &parsed.reference).await {
                Ok(info) => info,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(repository_metadata_to_protocol(info))
        }
        "git.publish_repository" => {
            let parsed: GitPublishRepositoryParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let cwd = match authorize_cwd(state, &parsed.cwd).await {
                Ok(path) => path,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let result = match source_control::publish_repository(
                &state.git_runner,
                &env_map,
                PublishRepositoryRequest {
                    cwd,
                    name: parsed.name,
                    visibility: parsed.visibility,
                    description: parsed.description,
                    remote_name: parsed.remote_name,
                    protocol: parsed.protocol,
                },
            )
            .await
            {
                Ok(res) => res,
                Err(err) => return Err(map_git_error(err)),
            };
            state.git_status_hub.invalidate_async(&parsed.cwd).await;
            serialize_result(GitPublishRepositoryResult {
                provider: result.provider,
                remote_name: result.remote_name,
                remote_url: result.remote_url,
                status: result.status,
                branch: result.branch,
                repository: repository_metadata_to_protocol(result.repository),
            })
        }
        "git.clone" => {
            let parsed: GitCloneParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            clone_repository(state, parsed).await
        }
        "git.clone_cancel" => {
            let parsed: GitCloneActionParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let (accepted, snapshot) = state.clone_manager.cancel(&parsed.project_id).await;
            serialize_result(GitCloneActionResult {
                accepted,
                snapshot: snapshot.map(clone_snapshot_to_protocol),
            })
        }
        "git.clone_retry" => {
            let parsed: GitCloneActionParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let snapshot = match state
                .clone_manager
                .retry(&env_map, &parsed.project_id)
                .await
            {
                Ok(snap) => snap,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(GitCloneActionResult {
                accepted: true,
                snapshot: Some(clone_snapshot_to_protocol(snapshot)),
            })
        }
        "git.clone_subscribe" => {
            let rx_opt = reply_tx
                .upgrade()
                .map(|tx| (tx, state.clone_manager.subscribe()));
            let initial: Vec<GitCloneJobSnapshot> = state
                .clone_manager
                .list_snapshots()
                .into_iter()
                .map(clone_snapshot_to_protocol)
                .collect();
            if let Some((tx_clone, mut rx)) = rx_opt {
                let handle = tokio::spawn(async move {
                    loop {
                        match rx.recv().await {
                            Ok(snapshots) => {
                                let dto = GitCloneListResult {
                                    clones: snapshots
                                        .into_iter()
                                        .map(clone_snapshot_to_protocol)
                                        .collect(),
                                };
                                if let Ok(payload) = serde_json::to_value(dto)
                                    && tx_clone
                                        .send(WsOutbound::text(ServerFrame::TopicEvent {
                                            topic: "git:clones".to_string(),
                                            payload,
                                        }))
                                        .await
                                        .is_err()
                                {
                                    break;
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                subs.set_clone_task(handle, req_seq);
            }
            serialize_result(GitCloneListResult { clones: initial })
        }
        other => Err(RpcError {
            code: "method_not_found".to_string(),
            message: format!("Unknown RPC method '{other}'"),
        }),
    }
}

fn clone_snapshot_to_protocol(snapshot: CloneJobSnapshot) -> GitCloneJobSnapshot {
    GitCloneJobSnapshot {
        project_id: snapshot.project_id,
        workspace_root: snapshot.workspace_root,
        title: snapshot.title,
        url: snapshot.url,
        parent_path: snapshot.parent_path,
        directory_name: snapshot.directory_name,
        stage: snapshot.stage,
        phase: snapshot.phase,
        percent: snapshot.percent,
        detail: snapshot.detail,
        started_at_ms: snapshot.started_at_ms,
        ended_at_ms: snapshot.ended_at_ms,
        error: snapshot.error,
        sequence: snapshot.sequence,
    }
}

fn repository_metadata_to_protocol(info: GitRepositoryMetadata) -> GitRepositoryInfo {
    GitRepositoryInfo {
        provider: info.provider,
        host: info.host,
        owner: info.owner,
        name: info.name,
        full_name: info.full_name,
        description: info.description,
        default_branch: info.default_branch,
        is_private: info.is_private,
        html_url: info.html_url,
        https_clone_url: info.https_clone_url,
        ssh_clone_url: info.ssh_clone_url,
    }
}

async fn clone_repository(
    state: &Arc<DaemonState>,
    params: GitCloneParams,
) -> Result<Value, RpcError> {
    let validated_source = match validate_clone_url(&params.url) {
        Ok(source) => source,
        Err(err) => return Err(map_git_error(err)),
    };
    let directory_name = match params
        .directory_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match validate_single_folder_segment(raw) {
            Ok(seg) => seg,
            Err(err) => return Err(map_git_error(err)),
        },
        None => match derive_clone_directory_name(&validated_source) {
            Ok(seg) => seg,
            Err(err) => return Err(map_git_error(err)),
        },
    };
    let title = match params
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(t) => t.to_string(),
        None => directory_name.clone(),
    };
    let project_id = match params
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => id.to_string(),
        None => Uuid::new_v4().to_string(),
    };
    let wait_for_finish = params.wait == Some(true);
    let register_project = params.register_project != Some(false);
    let env_map = state.env_resolver.current_env();

    let initial = match state
        .clone_manager
        .start_clone(
            &env_map,
            StartCloneParams {
                project_id: project_id.clone(),
                title: title.clone(),
                url: params.url,
                parent_path: params.parent_path,
                directory_name,
                protocol: params.protocol,
            },
        )
        .await
    {
        Ok(snap) => snap,
        Err(err) => return Err(map_git_error(err)),
    };

    if wait_for_finish {
        let Some(final_snap) = state.clone_manager.wait_for_completion(&project_id).await else {
            return Err(RpcError {
                code: "internal_error".to_string(),
                message: "Clone job finished without a final snapshot".to_string(),
            });
        };
        if final_snap.stage != "completed" {
            let code = if final_snap.stage == "cancelled" {
                "cancelled"
            } else {
                "git_error"
            };
            let message = match final_snap.error.clone() {
                Some(err) if !err.trim().is_empty() => err,
                _ => "git clone failed".to_string(),
            };
            return Err(RpcError {
                code: code.to_string(),
                message,
            });
        }
        let project = if register_project {
            match state
                .store
                .add_project(ProjectAddParams {
                    id: Some(project_id.clone()),
                    root_path: final_snap.workspace_root.clone(),
                    name: Some(title.clone()),
                    setup_script: None,
                })
                .await
            {
                Ok(p) => Some(p),
                Err(err) => return Err(crate::ws::map_core_error(err)),
            }
        } else {
            None
        };
        let workspace_root = match project.as_ref() {
            Some(p) => p.root_path.clone(),
            None => final_snap.workspace_root.clone(),
        };
        return serialize_result(GitCloneResult {
            snapshot: clone_snapshot_to_protocol(final_snap),
            project,
            workspace_root,
            title,
            already_cloned: false,
        });
    }

    let project = if register_project {
        match state
            .store
            .add_project(ProjectAddParams {
                id: Some(project_id.clone()),
                root_path: initial.workspace_root.clone(),
                name: Some(title.clone()),
                setup_script: None,
            })
            .await
        {
            Ok(p) => Some(p),
            Err(err) => {
                let _ = state.clone_manager.cancel(&project_id).await;
                return Err(crate::ws::map_core_error(err));
            }
        }
    } else {
        None
    };

    let workspace_root = match project.as_ref() {
        Some(p) => p.root_path.clone(),
        None => initial.workspace_root.clone(),
    };
    serialize_result(GitCloneResult {
        snapshot: clone_snapshot_to_protocol(initial),
        project,
        workspace_root,
        title,
        already_cloned: false,
    })
}

/// `git.turn_diff`: unified diff between the checkpoints after `from_turn_index` and after
/// `to_turn_index` (0 = before the first turn), over the thread's non-superseded turns.
async fn turn_diff(state: &Arc<DaemonState>, params: GitTurnDiffParams) -> Result<Value, RpcError> {
    let invalid = |message: String| RpcError {
        code: "invalid_params".to_string(),
        message,
    };
    if params.from_turn_index < 0 || params.from_turn_index > params.to_turn_index {
        return Err(invalid(
            "Expected 0 <= fromTurnIndex <= toTurnIndex".to_string(),
        ));
    }
    let empty = GitTurnDiffResult {
        thread_id: params.thread_id.clone(),
        from_turn_index: params.from_turn_index,
        to_turn_index: params.to_turn_index,
        diff: String::new(),
        truncated: false,
    };
    if params.from_turn_index == params.to_turn_index {
        return serialize_result(empty);
    }
    let thread = match state.store.get_thread(&params.thread_id).await {
        Ok(t) => t,
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };
    let cwd = match thread.worktree_path {
        Some(ref path) => PathBuf::from(path),
        None => match state.store.get_project(&thread.project_id).await {
            Ok(project) => PathBuf::from(project.root_path),
            Err(err) => return Err(crate::ws::map_core_error(err)),
        },
    };
    let turns: Vec<Turn> = match state.store.list_turns(&thread.id).await {
        Ok(list) => list
            .into_iter()
            .filter(|turn| turn.status != TurnStatus::Superseded)
            .collect(),
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };
    let mut commits = Vec::with_capacity(2);
    for index in [params.from_turn_index, params.to_turn_index] {
        let Some(boundary) = turn_boundary(&turns, index) else {
            return Err(invalid(format!(
                "Turn {index} does not exist or was rolled back"
            )));
        };
        let Some(commit) = boundary.commit_sha else {
            return Err(RpcError {
                code: "invalid_state".to_string(),
                message: format!("No checkpoint was captured for turn {index}"),
            });
        };
        commits.push(commit);
    }
    let (Some(from_commit), Some(to_commit)) = (commits.first(), commits.get(1)) else {
        return Err(invalid("Missing checkpoint commits".to_string()));
    };
    let (diff, truncated) = match kingscode_git::compute_checkpoint_unified_diff(
        &state.git_runner,
        &cwd,
        from_commit,
        to_commit,
        params.ignore_whitespace == Some(true),
        kingscode_git::checkpoint::DEFAULT_CHECKPOINT_DIFF_MAX_BYTES,
    )
    .await
    {
        Ok(result) => result,
        Err(err) => return Err(map_git_error(err)),
    };
    serialize_result(GitTurnDiffResult {
        diff,
        truncated,
        ..empty
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_instructions_stay_inside_the_repository() {
        let Ok(repo) = tempfile::tempdir() else {
            panic!("temp dir");
        };
        let write = |path: &Path, text: &str| {
            if let Err(err) = std::fs::write(path, text) {
                panic!("write {}: {err}", path.display());
            }
        };
        write(&repo.path().join("AGENTS.md"), "  Use short subjects.\n");
        assert_eq!(
            read_repository_instructions(repo.path(), "AGENTS.md"),
            "Use short subjects."
        );
        assert_eq!(read_repository_instructions(repo.path(), "CLAUDE.md"), "");

        let too_large = "x".repeat(MAX_REPOSITORY_INSTRUCTIONS_BYTES as usize + 1);
        write(&repo.path().join("CLAUDE.md"), &too_large);
        assert_eq!(read_repository_instructions(repo.path(), "CLAUDE.md"), "");

        #[cfg(unix)]
        {
            let Ok(outside) = tempfile::tempdir() else {
                panic!("temp dir");
            };
            let secret = outside.path().join("secret.md");
            write(&secret, "secret");
            if let Err(err) = std::fs::remove_file(repo.path().join("CLAUDE.md")) {
                panic!("remove: {err}");
            }
            if let Err(err) = std::os::unix::fs::symlink(&secret, repo.path().join("CLAUDE.md")) {
                panic!("symlink: {err}");
            }
            assert_eq!(read_repository_instructions(repo.path(), "CLAUDE.md"), "");
        }
    }

    fn sample_status(ref_name: &str) -> GitStatusSummary {
        GitStatusSummary {
            is_repo: true,
            has_primary_remote: true,
            is_default_ref: true,
            ref_name: Some(ref_name.to_string()),
            has_working_tree_changes: false,
            root_path: Some("/repo".to_string()),
            files: Vec::new(),
            insertions: 0,
            deletions: 0,
            default_base_ref: Some("main".to_string()),
            branch_insertions: 0,
            branch_deletions: 0,
            has_upstream: true,
            ahead_count: 0,
            behind_count: 0,
            ahead_of_default_count: 0,
            refs_digest: None,
        }
    }

    #[tokio::test]
    async fn git_status_hub_fans_out_one_refresh_to_multiple_subscribers_and_cleans_up() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let hub = Arc::new(GitStatusHub::new());
        let (watcher_tx, _) = broadcast::channel::<String>(16);
        let compute_calls = Arc::new(AtomicUsize::new(0));
        let calls_for_fn = Arc::clone(&compute_calls);
        let compute_fn = Arc::new(move || {
            let counter = Arc::clone(&calls_for_fn);
            async move {
                let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(sample_status(&format!("branch-{n}")))
            }
        });

        let mut sub1 = hub.subscribe_watched_with(
            "/repo/a".to_string(),
            watcher_tx.subscribe(),
            Arc::clone(&compute_fn),
        );
        let mut sub2 = hub.subscribe_watched_with(
            "/repo/a".to_string(),
            watcher_tx.subscribe(),
            Arc::clone(&compute_fn),
        );
        let mut sub3 = hub.subscribe_watched_with(
            "/repo/a".to_string(),
            watcher_tx.subscribe(),
            Arc::clone(&compute_fn),
        );
        assert_eq!(hub.active_stream_count(), 1);

        let _ = watcher_tx.send("/repo/a".to_string());
        let r1 = tokio::time::timeout(Duration::from_secs(2), sub1.recv()).await;
        let r2 = tokio::time::timeout(Duration::from_secs(2), sub2.recv()).await;
        let r3 = tokio::time::timeout(Duration::from_secs(2), sub3.recv()).await;
        let (Ok(Ok(s1)), Ok(Ok(s2)), Ok(Ok(s3))) = (r1, r2, r3) else {
            panic!("expected all 3 subscribers to receive fanned-out status");
        };
        assert_eq!(compute_calls.load(Ordering::SeqCst), 1);
        assert_eq!(s1.ref_name.as_deref(), Some("branch-1"));
        assert_eq!(s2.ref_name.as_deref(), Some("branch-1"));
        assert_eq!(s3.ref_name.as_deref(), Some("branch-1"));
        assert!(Arc::ptr_eq(&s1, &s2));
        assert!(Arc::ptr_eq(&s2, &s3));

        // Dropping all subscribers cleans up the shared refresh stream.
        drop(sub1);
        drop(sub2);
        assert_eq!(hub.active_stream_count(), 1);
        drop(sub3);
        assert_eq!(hub.active_stream_count(), 0);
    }

    #[tokio::test]
    async fn git_status_hub_coalesces_concurrent_in_flight_computations() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let hub = Arc::new(GitStatusHub::new());
        let compute_calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());

        let mut handles = Vec::new();
        for _ in 0..4 {
            let h = Arc::clone(&hub);
            let calls = Arc::clone(&compute_calls);
            let g = Arc::clone(&gate);
            handles.push(tokio::spawn(async move {
                h.compute_status_with("/repo/shared".to_string(), StatusOptions::FULL, move || {
                    let c = Arc::clone(&calls);
                    let notify = Arc::clone(&g);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        notify.notified().await;
                        Ok(sample_status("main"))
                    }
                })
                .await
            }));
        }

        // Wait briefly so all 4 callers register against the same in-flight key.
        tokio::time::sleep(Duration::from_millis(25)).await;
        gate.notify_waiters();

        for handle in handles {
            let joined = match handle.await {
                Ok(res) => res,
                Err(err) => panic!("join: {err}"),
            };
            let summary = match joined {
                Ok(s) => s,
                Err(err) => panic!("status: {err}"),
            };
            assert_eq!(summary.ref_name.as_deref(), Some("main"));
        }
        assert_eq!(compute_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn git_status_hub_invalidate_prevents_joining_stale_in_flight_and_keeps_new_entry() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let hub = Arc::new(GitStatusHub::new());
        let compute_calls = Arc::new(AtomicUsize::new(0));
        let old_started = Arc::new(tokio::sync::Notify::new());
        let old_gate = Arc::new(tokio::sync::Notify::new());
        let new_started = Arc::new(tokio::sync::Notify::new());
        let new_gate = Arc::new(tokio::sync::Notify::new());

        let old_handle = {
            let h = Arc::clone(&hub);
            let calls = Arc::clone(&compute_calls);
            let started = Arc::clone(&old_started);
            let gate = Arc::clone(&old_gate);
            tokio::spawn(async move {
                h.compute_status_with(
                    "/repo/mutated".to_string(),
                    StatusOptions::FULL,
                    move || {
                        let c = Arc::clone(&calls);
                        async move {
                            c.fetch_add(1, Ordering::SeqCst);
                            started.notify_one();
                            gate.notified().await;
                            Ok(sample_status("before-mutation"))
                        }
                    },
                )
                .await
            })
        };

        old_started.notified().await;
        assert_eq!(compute_calls.load(Ordering::SeqCst), 1);

        // Mutating Git RPC invalidates the pre-mutation in-flight entry.
        hub.invalidate("/repo/mutated");

        let new_handle = {
            let h = Arc::clone(&hub);
            let calls = Arc::clone(&compute_calls);
            let started = Arc::clone(&new_started);
            let gate = Arc::clone(&new_gate);
            tokio::spawn(async move {
                h.compute_status_with(
                    "/repo/mutated".to_string(),
                    StatusOptions::FULL,
                    move || {
                        let c = Arc::clone(&calls);
                        async move {
                            c.fetch_add(1, Ordering::SeqCst);
                            started.notify_one();
                            gate.notified().await;
                            Ok(sample_status("after-mutation"))
                        }
                    },
                )
                .await
            })
        };

        new_started.notified().await;
        assert_eq!(compute_calls.load(Ordering::SeqCst), 2);

        // Completing the pre-mutation computation must NOT remove the newer entry from `in_flight`.
        old_gate.notify_waiters();
        let old_res = match tokio::time::timeout(Duration::from_secs(2), old_handle).await {
            Ok(Ok(res)) => res,
            other => panic!("unexpected old_handle join: {other:?}"),
        };
        let old_summary = match old_res {
            Ok(s) => s,
            Err(err) => panic!("old status error: {err}"),
        };
        assert_eq!(old_summary.ref_name.as_deref(), Some("before-mutation"));

        // A third caller after old finishes must still coalesce onto the new computation.
        let joined_handle = {
            let h = Arc::clone(&hub);
            let calls = Arc::clone(&compute_calls);
            tokio::spawn(async move {
                h.compute_status_with(
                    "/repo/mutated".to_string(),
                    StatusOptions::FULL,
                    move || {
                        let c = Arc::clone(&calls);
                        async move {
                            c.fetch_add(1, Ordering::SeqCst);
                            Ok(sample_status("unexpected-third"))
                        }
                    },
                )
                .await
            })
        };

        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(compute_calls.load(Ordering::SeqCst), 2);
        new_gate.notify_waiters();

        let new_res = match tokio::time::timeout(Duration::from_secs(2), new_handle).await {
            Ok(Ok(res)) => res,
            other => panic!("unexpected new_handle join: {other:?}"),
        };
        let joined_res = match tokio::time::timeout(Duration::from_secs(2), joined_handle).await {
            Ok(Ok(res)) => res,
            other => panic!("unexpected joined_handle join: {other:?}"),
        };
        let new_summary = match new_res {
            Ok(s) => s,
            Err(err) => panic!("new status error: {err}"),
        };
        let joined_summary = match joined_res {
            Ok(s) => s,
            Err(err) => panic!("joined status error: {err}"),
        };
        assert_eq!(new_summary.ref_name.as_deref(), Some("after-mutation"));
        assert_eq!(joined_summary.ref_name.as_deref(), Some("after-mutation"));
        assert_eq!(compute_calls.load(Ordering::SeqCst), 2);
    }
}
