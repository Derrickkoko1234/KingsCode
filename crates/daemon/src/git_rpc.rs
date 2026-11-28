//! RPC dispatchers for confined workspace filesystem queries, Git operations,
//! managed worktrees, setup scripts, and live repository status subscriptions.

use std::path::Path;
use std::sync::Arc;

use kingscode_git::diff::{self, GitStatusSummary};
use kingscode_git::worktree::{self, SetupSnapshotUpdate};
use kingscode_git::{GitError, workspace_fs};
use kingscode_protocol::{
    GitBranchCommit, GitBranchCommitsParams, GitBranchCommitsResult, GitBranchMergedParams,
    GitBranchMergedResult, GitCreateRefParams, GitCreateRefResult, GitCreateWorktreeParams,
    GitCreateWorktreeResult, GitCwdParams, GitDiffFileContentsParams, GitDiffFileContentsResult,
    GitDiffFileStat, GitDiffPreviewParams, GitDiffPreviewResult, GitDiffSource,
    GitDiscardFileParams, GitListRefsParams, GitListRefsResult, GitPullResult, GitRefItem,
    GitRemoveWorktreeParams, GitRemoveWorktreeResult, GitRunStackedActionParams,
    GitRunStackedActionResult, GitStageHunkParams, GitStatusFileStat, GitStatusResult,
    GitSwitchRefParams, GitSwitchRefResult, Project, RpcError, ServerFrame, ThreadCreateParams,
    ThreadStatus, ThreadWorktreeOccupantsParams, ThreadWorktreeOccupantsResult,
    WorkspaceContentMatch, WorkspaceContentMatchRange, WorkspaceEntryItem,
    WorkspaceGetMetadataParams, WorkspaceGetMetadataResult, WorkspaceIgnoredFile,
    WorkspaceListEntriesParams, WorkspaceListEntriesResult, WorkspaceListIgnoredParams,
    WorkspaceListIgnoredResult, WorkspaceMode, WorkspacePathMetadata, WorkspaceReadFileParams,
    WorkspaceReadFileResult, WorkspaceSearchContentsParams, WorkspaceSearchContentsResult,
    WorkspaceSearchEntriesParams, WorkspaceSearchEntriesResult, WorkspaceWriteFileParams,
    WorkspaceWriteFileResult, WorktreeSetupCancelResult, WorktreeSetupSnapshot, WorktreeSetupStage,
    WorktreeSetupThreadParams,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tracing::warn;
use uuid::Uuid;

use crate::DaemonState;
use crate::ws::{ConnectionSubscriptions, WsOutbound};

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

    let thread_id = match params.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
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
pub(crate) fn maybe_start_worktree_setup(
    state: &Arc<DaemonState>,
    project: Project,
    thread_id: String,
    worktree_path: Option<String>,
    branch: Option<String>,
    base_ref: Option<String>,
) {
    let Some(script) = project
        .setup_script
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return;
    };
    let Some(wt_path) = worktree_path else {
        return;
    };
    let store = state.store.clone();
    let tid = thread_id.clone();
    let env_map = state.env_resolver.current_env();
    let runner = Arc::clone(&state.setup_runner);
    tokio::spawn(async move {
        let _ = store
            .update_thread_status(&tid, ThreadStatus::SetupRunning, None)
            .await;
        let finish_store = store.clone();
        let finish_tid = tid.clone();
        let on_finish: Arc<dyn Fn(Result<(), String>) + Send + Sync> = Arc::new(move |res| {
            let st = finish_store.clone();
            let id = finish_tid.clone();
            tokio::spawn(async move {
                match res {
                    Ok(()) => {
                        let _ = st.update_thread_status(&id, ThreadStatus::Idle, None).await;
                    }
                    Err(err_msg) => {
                        let _ = st
                            .update_thread_status(&id, ThreadStatus::SetupFailed, Some(err_msg))
                            .await;
                    }
                }
            });
        });
        runner.spawn_setup_script(
            tid,
            wt_path,
            branch,
            base_ref,
            script,
            env_map,
            on_finish,
        );
    });
}

/// Dispatches `thread.worktree_occupants`, `workspace.*`, `git.*`, and `worktree.*` RPCs.
pub(crate) async fn dispatch_workspace_or_git_rpc(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
    out_tx: &mpsc::Sender<WsOutbound>,
    subs: &mut ConnectionSubscriptions,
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
            let res = tokio::task::spawn_blocking(move || workspace_fs::get_metadata(&parsed.paths))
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
        "git.status" => {
            let parsed: GitCwdParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let st = match diff::status(&state.git_runner, Path::new(&parsed.cwd), &env_map).await {
                Ok(s) => s,
                Err(err) => return Err(map_git_error(err)),
            };
            serialize_result(git_status_to_protocol(st))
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
            Ok(json!({}))
        }
        "git.run_stacked_action" => {
            let parsed: GitRunStackedActionParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let env_map = state.env_resolver.current_env();
            let outcome = match diff::run_stacked_action(
                &state.git_runner,
                Path::new(&parsed.cwd),
                &env_map,
                &parsed.action,
                parsed.commit_message.as_deref(),
                parsed.feature_branch == Some(true),
                parsed.file_paths.as_deref(),
            )
            .await
            {
                Ok(o) => o,
                Err(err) => return Err(map_git_error(err)),
            };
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
                if let Some((old_key, old_handle)) = subs.git_tasks.remove(&parsed.cwd) {
                    old_handle.abort();
                    state.workspace_watcher.unwatch(&old_key);
                }
                let mut rx = state.workspace_watcher.subscribe();
                let st_clone = Arc::clone(state);
                let client_cwd = parsed.cwd.clone();
                let key_clone = watch_key.clone();
                let tx_clone = out_tx.clone();
                let handle = tokio::spawn(async move {
                    loop {
                        match rx.recv().await {
                            Ok(changed_key) => {
                                if changed_key != key_clone {
                                    continue;
                                }
                                let env_now = st_clone.env_resolver.current_env();
                                match diff::status(
                                    &st_clone.git_runner,
                                    Path::new(&client_cwd),
                                    &env_now,
                                )
                                .await
                                {
                                    Ok(sum) => {
                                        let dto = git_status_to_protocol(sum);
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
                                    Err(err) => {
                                        warn!(cwd = %client_cwd, error = %err, "failed refreshing watched git status");
                                    }
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                subs.git_tasks.insert(parsed.cwd.clone(), (watch_key, handle));
            }
            let initial =
                match diff::status(&state.git_runner, Path::new(&parsed.cwd), &env_map).await {
                    Ok(s) => s,
                    Err(err) => return Err(map_git_error(err)),
                };
            serialize_result(git_status_to_protocol(initial))
        }
        "git.unsubscribe_status" => {
            let parsed: GitCwdParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            if let Some((key, handle)) = subs.git_tasks.remove(&parsed.cwd) {
                handle.abort();
                state.workspace_watcher.unwatch(&key);
            }
            Ok(json!({ "unsubscribed": true }))
        }
        "worktree.setup_subscribe" => {
            let parsed: WorktreeSetupThreadParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            if let Some(old_handle) = subs.setup_tasks.remove(&parsed.thread_id) {
                old_handle.abort();
            }
            let latest = state
                .setup_runner
                .latest_snapshot(&parsed.thread_id)
                .map(setup_snapshot_to_protocol);
            let mut rx = state.setup_runner.subscribe();
            let tid = parsed.thread_id.clone();
            let tx_clone = out_tx.clone();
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
            subs.setup_tasks.insert(parsed.thread_id, handle);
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
        other => Err(RpcError {
            code: "method_not_found".to_string(),
            message: format!("Unknown RPC method '{other}'"),
        }),
    }
}
