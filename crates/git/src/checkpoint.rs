//! Per-turn Git checkpoints and safe turn rollback.
//!
//! A checkpoint is a parentless commit of the full worktree (tracked + non-ignored untracked
//! files) built in a throwaway index and pinned under
//! `refs/kingscode/checkpoints/<thread_id>/<suffix>`; the user's real index, branch and stash
//! are never touched. Rollback takes a safety snapshot first, restores ignore rules before
//! deciding what to delete (so ignored files such as `.env` survive), moves deletions into a
//! trash directory instead of unlinking them, and restores everything else via `git restore`.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use uuid::Uuid;

use crate::GitError;
use crate::diff::clamp_utf8;
use crate::runner::{
    DEFAULT_GIT_READ_TIMEOUT, DEFAULT_GIT_WRITE_TIMEOUT, GitRunner, RawGitOutput, path_from_bytes,
    path_from_git_stdout,
};
use crate::watcher::WorkspaceWatcher;
use crate::worktree::validate_segment;

/// Ref namespace holding every checkpoint commit (`<prefix>/<thread_id>/<suffix>`).
pub const CHECKPOINT_REF_PREFIX: &str = "refs/kingscode/checkpoints";
/// Untracked regular files larger than this are left out of checkpoints (and thus never
/// deleted or restored by rollback).
pub const MAX_UNTRACKED_FILE_BYTES: u64 = 25 * 1024 * 1024;
/// Checkpoint capture aborts when the worktree holds more untracked files than this.
pub const MAX_UNTRACKED_FILE_COUNT: usize = 20_000;
/// Rollback asks for confirmation before moving more than this many files to the trash.
pub const ROLLBACK_DELETE_CONFIRM_THRESHOLD: usize = 200;
/// How long rollback trash directories are kept before `gc_expired_trash` removes them.
pub const TRASH_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Appended to a checkpoint diff that was cut at its byte limit.
pub const CHECKPOINT_DIFF_TRUNCATED_MARKER: &str = "\n\n[truncated]";
/// Default byte limit for `compute_checkpoint_unified_diff`.
pub const DEFAULT_CHECKPOINT_DIFF_MAX_BYTES: usize = 4 * 1024 * 1024;

const CHECKPOINT_IDENTITY_NAME: &str = "KingsCode";
const CHECKPOINT_IDENTITY_EMAIL: &str = "checkpoint@kingscode.local";
const GITLINK_MODE: &str = "160000";
const HEAD_DRIFT_WARNING: &str = "HEAD has moved since this turn (commits were made). Working tree files were restored, but branch commits and staged index were left intact; reset HEAD manually if needed.";

/// Result of `capture_checkpoint`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointCaptureResult {
    Captured {
        /// `HEAD` commit at capture time (`None` in an unborn repository).
        head_sha: Option<String>,
        /// Tree of the staged index (`None` without an index or with unresolved conflicts).
        index_tree_sha: Option<String>,
        commit_sha: String,
        ref_name: String,
        /// Set when oversized untracked files were left out of the snapshot.
        warning: Option<String>,
    },
    /// Too many untracked files to snapshot safely; nothing was written.
    Aborted {
        reason: String,
        untracked_count: usize,
    },
    /// `repo_path` is not inside a Git worktree.
    Skipped { reason: String },
}

/// One changed file between two checkpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointFileSummary {
    pub path: String,
    /// `added`, `modified`, `deleted`, `renamed`, `copied`, `type_changed` or `unmerged`.
    pub kind: String,
    /// Added lines (0 for binary files).
    pub additions: i64,
    /// Deleted lines (0 for binary files).
    pub deletions: i64,
}

/// Parameters for `rollback_to_checkpoint`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackRequest {
    pub repo_path: PathBuf,
    pub thread_id: String,
    /// Unique id for this rollback; names the safety ref and the trash subdirectory.
    pub rollback_id: String,
    /// Absolute directory receiving `<rollback_id>/<path>` copies of removed files.
    pub trash_root: PathBuf,
    /// Checkpoint commit to restore the worktree to.
    pub target_commit_sha: String,
    /// `HEAD` recorded with the target checkpoint (used to detect commits made since).
    pub target_head_sha: Option<String>,
    /// Index tree recorded with the target checkpoint.
    pub target_index_sha: Option<String>,
    /// Restore the staged index too (only when `HEAD` has not moved).
    pub restore_index: bool,
    /// Proceed even when the safety snapshot aborts (too many untracked files).
    pub allow_without_safety_snapshot: bool,
    /// Proceed even when more than `ROLLBACK_DELETE_CONFIRM_THRESHOLD` files would be trashed.
    pub allow_large_delete: bool,
}

/// Why a rollback stopped before touching the worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollbackConfirmationReason {
    SafetySnapshotAborted,
    TooManyDeletions,
}

/// Result of `rollback_to_checkpoint`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackOutcome {
    RolledBack {
        safety_commit_sha: Option<String>,
        safety_ref_name: Option<String>,
        head_drifted: bool,
        warning: Option<String>,
        moved_to_trash_count: usize,
        restored_count: usize,
    },
    /// Nothing was changed; retry with the matching `allow_*` flag to proceed.
    NeedsConfirmation {
        reason: RollbackConfirmationReason,
        message: String,
        affected_paths: Vec<String>,
    },
}

/// Resolved locations for one worktree.
pub(crate) struct RepoContext {
    pub(crate) work_root: PathBuf,
    git_dir: PathBuf,
    index_path: PathBuf,
}

/// Copy of the real index used as `GIT_INDEX_FILE`; deleted on drop on every path.
pub(crate) struct TempIndexFile {
    path: PathBuf,
}

impl TempIndexFile {
    /// Creates a temp index path inside the git dir, seeded from the real index when one
    /// exists. Returns whether the real index existed.
    pub(crate) fn create(ctx: &RepoContext) -> Result<(Self, bool), GitError> {
        let temp = Self {
            path: ctx
                .git_dir
                .join(format!("kingscode-tmp-index-{}", Uuid::new_v4())),
        };
        match fs::copy(&ctx.index_path, &temp.path) {
            Ok(_) => {
                keep_modified_time(&ctx.index_path, &temp.path);
                Ok((temp, true))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok((temp, false)),
            Err(err) => Err(GitError::Io(format!(
                "copy index '{}': {err}",
                ctx.index_path.display()
            ))),
        }
    }

    pub(crate) fn env(&self) -> [(&'static str, &OsStr); 1] {
        [("GIT_INDEX_FILE", self.path.as_os_str())]
    }
}

/// Gives the temp index the real index's modification time.
///
/// Git trusts an entry's cached stat data unless the entry is at least as new as the index file
/// ("racy git"), in which case it re-reads the content. A fresh copy is newer than every entry, so
/// a same-size edit made within the timestamp granularity of the last index write (one second for
/// git builds without nanosecond stat checks, as on Linux) would be skipped by `git add -u`.
/// Best effort: if the time can't be copied, staging still works with git's usual stat checks.
fn keep_modified_time(source: &Path, target: &Path) {
    let Ok(metadata) = fs::metadata(source) else {
        return;
    };
    let Ok(modified) = metadata.modified() else {
        return;
    };
    let Ok(file) = fs::OpenOptions::new().write(true).open(target) else {
        return;
    };
    if let Err(err) = file.set_modified(modified) {
        tracing::debug!(error = %err, "could not keep the index time on the checkpoint temp index");
    }
}

impl Drop for TempIndexFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let mut lock_path = self.path.clone().into_os_string();
        lock_path.push(".lock");
        let _ = fs::remove_file(PathBuf::from(lock_path));
    }
}

/// One record of `git diff-tree -r -z --no-abbrev` raw output.
#[derive(Debug, Clone)]
struct RawDiffEntry {
    mode_a: String,
    mode_b: String,
    sha_b: String,
    status: u8,
    path: Vec<u8>,
}

/// A file present in the current snapshot that rollback may move to the trash.
#[derive(Debug, Clone)]
struct TrashCandidate {
    path: Vec<u8>,
    /// Blob id recorded by the safety snapshot; `None` for files outside any snapshot.
    expected_sha: Option<String>,
}

pub(crate) async fn git_raw<S: AsRef<OsStr>>(
    runner: &GitRunner,
    cwd: &Path,
    args: &[S],
    stdin_bytes: Option<&[u8]>,
    extra_env: &[(&str, &OsStr)],
    read_only: bool,
) -> Result<RawGitOutput, GitError> {
    let timeout = if read_only {
        DEFAULT_GIT_READ_TIMEOUT
    } else {
        DEFAULT_GIT_WRITE_TIMEOUT
    };
    runner
        .run_raw_unlocked(cwd, args, stdin_bytes, extra_env, read_only, timeout)
        .await
}

pub(crate) fn command_failed<S: AsRef<OsStr>>(args: &[S], out: &RawGitOutput) -> GitError {
    let rendered = args
        .iter()
        .map(|arg| arg.as_ref().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let stderr = out.stderr_lossy().trim().to_string();
    if stderr.is_empty() {
        GitError::CommandFailed(format!("git {rendered} exited with {:?}", out.exit_code))
    } else {
        GitError::CommandFailed(format!("git {rendered}: {stderr}"))
    }
}

/// Runs Git and returns stdout, failing on a non-zero exit or truncated output.
pub(crate) async fn git_ok<S: AsRef<OsStr>>(
    runner: &GitRunner,
    cwd: &Path,
    args: &[S],
    stdin_bytes: Option<&[u8]>,
    extra_env: &[(&str, &OsStr)],
    read_only: bool,
) -> Result<Vec<u8>, GitError> {
    let out = match git_raw(runner, cwd, args, stdin_bytes, extra_env, read_only).await {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    if !out.success() {
        return Err(command_failed(args, &out));
    }
    if out.truncated {
        return Err(GitError::CommandFailed(
            "git output exceeded the capture limit".to_string(),
        ));
    }
    Ok(out.stdout)
}

pub(crate) fn trimmed_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.trim_ascii()).into_owned()
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn split_nul(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|b| *b == 0).filter(|part| !part.is_empty())
}

fn join_nul<'a>(paths: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
    let mut buf = Vec::new();
    for path in paths {
        buf.extend_from_slice(path);
        buf.push(0);
    }
    buf
}

fn is_object_id(raw: &str) -> bool {
    (4..=64).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate_object_id(raw: &str, label: &str) -> Result<(), GitError> {
    if is_object_id(raw) {
        Ok(())
    } else {
        Err(GitError::InvalidInput(format!(
            "{label} '{raw}' is not a hexadecimal object id"
        )))
    }
}

/// Validates a ref suffix made of `/`-separated `[A-Za-z0-9_-]` segments.
fn validate_ref_suffix(raw: &str) -> Result<(), GitError> {
    if raw.is_empty() || raw.len() > 256 {
        return Err(GitError::InvalidInput(format!(
            "ref_suffix '{raw}' must be 1-256 characters"
        )));
    }
    for segment in raw.split('/') {
        if let Err(err) = validate_segment(segment, "ref_suffix segment") {
            return Err(err);
        }
    }
    Ok(())
}

fn checkpoint_ref_name(thread_id: &str, ref_suffix: &str) -> String {
    format!("{CHECKPOINT_REF_PREFIX}/{thread_id}/{ref_suffix}")
}

/// Returns `true` for `.gitignore` / `.gitattributes` at any depth.
fn is_ignore_rule_file(path: &[u8]) -> bool {
    match path.rsplit(|b| *b == b'/').next() {
        Some(name) => name == b".gitignore" || name == b".gitattributes",
        None => false,
    }
}

/// Converts a Git-relative path into a relative `PathBuf`, rejecting anything that could
/// escape its base directory (absolute, `..`, or `.` components).
fn safe_relative_path(raw: &[u8]) -> Result<PathBuf, GitError> {
    let rel = path_from_bytes(raw);
    if rel.as_os_str().is_empty()
        || rel
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(GitError::InvalidInput(format!(
            "refusing unsafe repository path '{}'",
            lossy(raw)
        )));
    }
    Ok(rel)
}

/// Every proper ancestor of a `/`-separated path, shallowest first (`a/b/c` -> `a`, `a/b`).
fn ancestor_prefixes(path: &[u8]) -> Vec<&[u8]> {
    path.iter()
        .enumerate()
        .filter(|(_, b)| **b == b'/')
        .filter_map(|(idx, _)| path.get(..idx))
        .filter(|prefix| !prefix.is_empty())
        .collect()
}

#[cfg(unix)]
fn os_str_bytes(value: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    value.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn os_str_bytes(value: &OsStr) -> Vec<u8> {
    value.to_string_lossy().into_owned().into_bytes()
}

/// Resolves worktree root, git dir and index path; `Ok(None)` when not inside a worktree.
pub(crate) async fn resolve_repo_context(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<Option<RepoContext>, GitError> {
    let inside = match git_raw(
        runner,
        repo_path,
        &["--no-optional-locks", "rev-parse", "--is-inside-work-tree"],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    if !inside.success() || trimmed_text(&inside.stdout) != "true" {
        return Ok(None);
    }
    let toplevel = match git_ok(
        runner,
        repo_path,
        &["--no-optional-locks", "rev-parse", "--show-toplevel"],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let Some(toplevel) = path_from_git_stdout(&toplevel) else {
        return Ok(None);
    };
    let work_root = match dunce::canonicalize(&toplevel) {
        Ok(p) => p,
        Err(_) => toplevel,
    };
    let git_dir = match git_ok(
        runner,
        &work_root,
        &["--no-optional-locks", "rev-parse", "--absolute-git-dir"],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let Some(git_dir) = path_from_git_stdout(&git_dir) else {
        return Err(GitError::NotARepository(work_root.display().to_string()));
    };
    let index_out = match git_ok(
        runner,
        &work_root,
        &["--no-optional-locks", "rev-parse", "--git-path", "index"],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let Some(index_rel) = path_from_git_stdout(&index_out) else {
        return Err(GitError::NotARepository(work_root.display().to_string()));
    };
    let index_path = if index_rel.is_absolute() {
        index_rel
    } else {
        work_root.join(index_rel)
    };
    Ok(Some(RepoContext {
        work_root,
        git_dir,
        index_path,
    }))
}

async fn current_head(runner: &GitRunner, ctx: &RepoContext) -> Result<Option<String>, GitError> {
    let out = match git_raw(
        runner,
        &ctx.work_root,
        &[
            "--no-optional-locks",
            "rev-parse",
            "--verify",
            "-q",
            "HEAD^{commit}",
        ],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    if out.success() {
        let sha = trimmed_text(&out.stdout);
        if !sha.is_empty() {
            return Ok(Some(sha));
        }
    }
    // An unborn branch has no HEAD commit; that is a valid state, not an error.
    Ok(None)
}

/// `git write-tree` against the temp index; `Ok(None)` when it fails (unmerged entries).
async fn write_tree(
    runner: &GitRunner,
    ctx: &RepoContext,
    temp: &TempIndexFile,
) -> Result<Option<String>, GitError> {
    let out = match git_raw(
        runner,
        &ctx.work_root,
        &["write-tree"],
        None,
        &temp.env(),
        false,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    if !out.success() {
        return Ok(None);
    }
    let sha = trimmed_text(&out.stdout);
    if sha.is_empty() {
        Ok(None)
    } else {
        Ok(Some(sha))
    }
}

/// Takes and pins a checkpoint. The caller must hold `lock_repo` for `ctx.work_root`.
async fn capture_locked(
    runner: &GitRunner,
    ctx: &RepoContext,
    thread_id: &str,
    ref_suffix: &str,
) -> Result<CheckpointCaptureResult, GitError> {
    let root = ctx.work_root.as_path();
    let ls_args = [
        "--no-optional-locks",
        "ls-files",
        "-o",
        "--exclude-standard",
        "-z",
    ];
    let ls_out = match git_raw(runner, root, &ls_args, None, &[], true).await {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    if !ls_out.success() {
        return Err(command_failed(&ls_args, &ls_out));
    }
    let untracked: Vec<&[u8]> = split_nul(&ls_out.stdout).collect();
    if ls_out.truncated || untracked.len() > MAX_UNTRACKED_FILE_COUNT {
        return Ok(CheckpointCaptureResult::Aborted {
            reason: format!(
                "the worktree has more than {MAX_UNTRACKED_FILE_COUNT} untracked files; add build output or dependencies to .gitignore"
            ),
            untracked_count: untracked.len(),
        });
    }

    let mut paths_to_add: Vec<&[u8]> = Vec::with_capacity(untracked.len());
    let mut oversized_paths: Vec<&[u8]> = Vec::new();
    for raw in untracked {
        // `ls-files -o` reports untracked nested repositories as `dir/`; they are left out
        // (never deleted or restored) instead of being recorded as gitlinks.
        if raw.ends_with(b"/") {
            continue;
        }
        match fs::symlink_metadata(root.join(path_from_bytes(raw))) {
            Ok(meta) if meta.is_file() && meta.len() > MAX_UNTRACKED_FILE_BYTES => {
                oversized_paths.push(raw);
            }
            Ok(_) => paths_to_add.push(raw),
            // Vanished since `ls-files`; adding it would fail the literal pathspec match.
            Err(_) => {}
        }
    }
    let warning = oversized_paths.first().map(|example| {
        format!(
            "Skipped {} untracked file(s) larger than {} MB (e.g. '{}'); they are not part of this checkpoint and rollback leaves them untouched.",
            oversized_paths.len(),
            MAX_UNTRACKED_FILE_BYTES / (1024 * 1024),
            lossy(example)
        )
    });

    let head_sha = match current_head(runner, ctx).await {
        Ok(head) => head,
        Err(err) => return Err(err),
    };
    let (temp_index, index_existed) = match TempIndexFile::create(ctx) {
        Ok(pair) => pair,
        Err(err) => return Err(err),
    };
    let index_tree_sha = if index_existed {
        match write_tree(runner, ctx, &temp_index).await {
            Ok(sha) => sha,
            Err(err) => return Err(err),
        }
    } else {
        None
    };

    // Stage tracked changes plus only the size-checked untracked files, so oversized files
    // are never hashed into the object database.
    if let Err(err) = git_ok(runner, root, &["add", "-u"], None, &temp_index.env(), false).await {
        return Err(err);
    }
    if !paths_to_add.is_empty() {
        let stdin = join_nul(paths_to_add.iter().copied());
        if let Err(err) = git_ok(
            runner,
            root,
            &["add", "--pathspec-from-file=-", "--pathspec-file-nul"],
            Some(&stdin),
            &temp_index.env(),
            false,
        )
        .await
        {
            return Err(err);
        }
    }
    let tree_sha = match write_tree(runner, ctx, &temp_index).await {
        Ok(Some(sha)) => sha,
        Ok(None) => {
            return Err(GitError::CommandFailed(
                "git write-tree failed for checkpoint index".to_string(),
            ));
        }
        Err(err) => return Err(err),
    };
    drop(temp_index);

    let message = format!("checkpoint:{thread_id}:{ref_suffix}");
    let identity_env = [
        ("GIT_AUTHOR_NAME", OsStr::new(CHECKPOINT_IDENTITY_NAME)),
        ("GIT_AUTHOR_EMAIL", OsStr::new(CHECKPOINT_IDENTITY_EMAIL)),
        ("GIT_COMMITTER_NAME", OsStr::new(CHECKPOINT_IDENTITY_NAME)),
        ("GIT_COMMITTER_EMAIL", OsStr::new(CHECKPOINT_IDENTITY_EMAIL)),
    ];
    let commit_out = match git_ok(
        runner,
        root,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            "--no-gpg-sign",
            tree_sha.as_str(),
            "-m",
            message.as_str(),
        ],
        None,
        &identity_env,
        false,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let commit_sha = trimmed_text(&commit_out);
    if !is_object_id(&commit_sha) {
        return Err(GitError::CommandFailed(format!(
            "git commit-tree returned unexpected output '{commit_sha}'"
        )));
    }
    let ref_name = checkpoint_ref_name(thread_id, ref_suffix);
    if let Err(err) = git_ok(
        runner,
        root,
        &["update-ref", ref_name.as_str(), commit_sha.as_str()],
        None,
        &[],
        false,
    )
    .await
    {
        return Err(err);
    }
    Ok(CheckpointCaptureResult::Captured {
        head_sha,
        index_tree_sha,
        commit_sha,
        ref_name,
        warning,
    })
}

/// Captures the worktree (tracked + non-ignored untracked files) as a parentless commit
/// pinned at `refs/kingscode/checkpoints/<thread_id>/<ref_suffix>`, without touching the
/// real index, `HEAD`, or stash.
///
/// Returns `Skipped` outside a Git worktree and `Aborted` when there are more than
/// `MAX_UNTRACKED_FILE_COUNT` untracked files. Untracked files over
/// `MAX_UNTRACKED_FILE_BYTES` are left out and reported via `warning`. Pauses `watcher`
/// notifications and holds the repository mutex for the duration.
///
/// # Errors
/// `InvalidInput` for malformed ids (segments must be `[A-Za-z0-9_-]`, the suffix may contain
/// `/`), or any Git/I-O failure while building the snapshot.
pub async fn capture_checkpoint(
    runner: &GitRunner,
    watcher: Option<&WorkspaceWatcher>,
    repo_path: &Path,
    thread_id: &str,
    ref_suffix: &str,
) -> Result<CheckpointCaptureResult, GitError> {
    if let Err(err) = validate_segment(thread_id, "thread_id") {
        return Err(err);
    }
    if let Err(err) = validate_ref_suffix(ref_suffix) {
        return Err(err);
    }
    let ctx = match resolve_repo_context(runner, repo_path).await {
        Ok(Some(ctx)) => ctx,
        Ok(None) => {
            return Ok(CheckpointCaptureResult::Skipped {
                reason: format!("'{}' is not inside a Git worktree", repo_path.display()),
            });
        }
        Err(err) => return Err(err),
    };
    let _pause = watcher.map(|w| w.pause(&ctx.work_root));
    let _lock = runner.lock_repo(&ctx.work_root).await;
    capture_locked(runner, &ctx, thread_id, ref_suffix).await
}

fn parse_count(raw: &[u8]) -> i64 {
    match std::str::from_utf8(raw) {
        Ok(text) => match text.parse::<i64>() {
            Ok(n) => n,
            Err(_) => 0,
        },
        Err(_) => 0,
    }
}

/// Parses `git diff --numstat -z` into `(path, additions, deletions)`; binary files (`-`) count
/// as 0 and renames are keyed by their destination path.
fn parse_numstat_z(output: &[u8]) -> Vec<(Vec<u8>, i64, i64)> {
    let mut stats = Vec::new();
    let mut tokens = output.split(|b| *b == 0);
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        let mut fields = token.splitn(3, |b| *b == b'\t');
        let (Some(added), Some(deleted)) = (fields.next(), fields.next()) else {
            continue;
        };
        let path = match fields.next() {
            Some(path) if !path.is_empty() => path.to_vec(),
            // Rename/copy records are `added\tdeleted\t\0<src>\0<dst>\0`.
            _ => {
                let _source = tokens.next();
                match tokens.next() {
                    Some(dest) => dest.to_vec(),
                    None => break,
                }
            }
        };
        stats.push((path, parse_count(added), parse_count(deleted)));
    }
    stats
}

fn kind_for_status(code: u8) -> &'static str {
    match code {
        b'A' => "added",
        b'D' => "deleted",
        b'R' => "renamed",
        b'C' => "copied",
        b'T' => "type_changed",
        b'U' => "unmerged",
        _ => "modified",
    }
}

/// Parses `git diff --name-status -z` into `(kind, path)` (destination path for renames).
fn parse_name_status_z(output: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let mut entries = Vec::new();
    let mut tokens = output.split(|b| *b == 0);
    while let Some(status) = tokens.next() {
        let Some(&code) = status.first() else {
            continue;
        };
        let path = if matches!(code, b'R' | b'C') {
            let _source = tokens.next();
            tokens.next()
        } else {
            tokens.next()
        };
        let Some(path) = path else {
            break;
        };
        entries.push((kind_for_status(code), path.to_vec()));
    }
    entries
}

/// Lists files changed between two checkpoint commits with line counts (rename-aware).
///
/// # Errors
/// `InvalidInput` when either id is not a hex object id; `CommandFailed` when Git fails.
pub async fn compute_checkpoint_files(
    runner: &GitRunner,
    repo_path: &Path,
    from_commit: &str,
    to_commit: &str,
) -> Result<Vec<CheckpointFileSummary>, GitError> {
    if let Err(err) = validate_object_id(from_commit, "from_commit") {
        return Err(err);
    }
    if let Err(err) = validate_object_id(to_commit, "to_commit") {
        return Err(err);
    }
    let numstat = match git_ok(
        runner,
        repo_path,
        &[
            "--no-optional-locks",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            "--numstat",
            "-z",
            from_commit,
            to_commit,
        ],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let name_status = match git_ok(
        runner,
        repo_path,
        &[
            "--no-optional-locks",
            "diff",
            "--no-ext-diff",
            "-M",
            "--name-status",
            "-z",
            from_commit,
            to_commit,
        ],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let stats = parse_numstat_z(&numstat);
    let summaries = parse_name_status_z(&name_status)
        .into_iter()
        .map(|(kind, path)| {
            let (additions, deletions) = match stats.iter().find(|(p, _, _)| *p == path) {
                Some((_, added, deleted)) => (*added, *deleted),
                None => (0, 0),
            };
            CheckpointFileSummary {
                path: lossy(&path),
                kind: kind.to_string(),
                additions,
                deletions,
            }
        })
        .collect();
    Ok(summaries)
}

/// Returns the unified diff between two checkpoint commits, cut at `max_bytes` on a UTF-8
/// boundary with `CHECKPOINT_DIFF_TRUNCATED_MARKER` appended. The flag reports truncation.
///
/// # Errors
/// `InvalidInput` when either id is not a hex object id; `CommandFailed` when Git fails.
pub async fn compute_checkpoint_unified_diff(
    runner: &GitRunner,
    repo_path: &Path,
    from_commit: &str,
    to_commit: &str,
    ignore_whitespace: bool,
    max_bytes: usize,
) -> Result<(String, bool), GitError> {
    if let Err(err) = validate_object_id(from_commit, "from_commit") {
        return Err(err);
    }
    if let Err(err) = validate_object_id(to_commit, "to_commit") {
        return Err(err);
    }
    let mut args = vec![
        "--no-optional-locks",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        // Explicit prefixes override user `diff.noprefix` / `diff.mnemonicPrefix` config.
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "-M",
    ];
    if ignore_whitespace {
        args.push("-w");
    }
    args.push(from_commit);
    args.push(to_commit);
    let mut out = match runner
        .run_raw_unlocked_with_stdout_limit(
            repo_path,
            &args,
            None,
            &[],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            max_bytes,
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    if !out.success() {
        return Err(command_failed(&args, &out));
    }
    if out.truncated {
        crate::runner::trim_incomplete_utf8_tail(&mut out.stdout);
    }
    let (mut text, clamped) = clamp_utf8(lossy(&out.stdout), max_bytes);
    let truncated = clamped || out.truncated;
    if truncated {
        text.push_str(CHECKPOINT_DIFF_TRUNCATED_MARKER);
    }
    Ok((text, truncated))
}

/// Parses `git diff-tree -r -z --no-abbrev` raw records without indexing.
fn parse_raw_diff_tree(output: &[u8]) -> Result<Vec<RawDiffEntry>, GitError> {
    let malformed = || GitError::CommandFailed("malformed git diff-tree output".to_string());
    let mut entries = Vec::new();
    let mut tokens = output.split(|b| *b == 0);
    while let Some(header) = tokens.next() {
        if header.is_empty() {
            continue;
        }
        let Some(body) = header.strip_prefix(b":") else {
            return Err(malformed());
        };
        let text = String::from_utf8_lossy(body);
        let mut fields = text.split(' ');
        let (Some(mode_a), Some(mode_b), Some(_sha_a), Some(sha_b), Some(status)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(malformed());
        };
        let Some(code) = status.bytes().next() else {
            return Err(malformed());
        };
        let Some(path) = tokens.next().filter(|p| !p.is_empty()) else {
            return Err(malformed());
        };
        if matches!(code, b'R' | b'C') {
            // Only reachable if rename detection was forced on; treat the destination as added.
            let Some(dest) = tokens.next().filter(|p| !p.is_empty()) else {
                return Err(malformed());
            };
            entries.push(RawDiffEntry {
                mode_a: "000000".to_string(),
                mode_b: mode_b.to_string(),
                sha_b: sha_b.to_string(),
                status: b'A',
                path: dest.to_vec(),
            });
            if code == b'R' {
                entries.push(RawDiffEntry {
                    mode_a: mode_a.to_string(),
                    mode_b: "000000".to_string(),
                    sha_b: String::new(),
                    status: b'D',
                    path: path.to_vec(),
                });
            }
            continue;
        }
        entries.push(RawDiffEntry {
            mode_a: mode_a.to_string(),
            mode_b: mode_b.to_string(),
            sha_b: sha_b.to_string(),
            status: code,
            path: path.to_vec(),
        });
    }
    Ok(entries)
}

async fn diff_tree_entries(
    runner: &GitRunner,
    ctx: &RepoContext,
    from_tree: &str,
    to_tree: &str,
) -> Result<Vec<RawDiffEntry>, GitError> {
    let out = match git_ok(
        runner,
        &ctx.work_root,
        &[
            "--no-optional-locks",
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-abbrev",
            from_tree,
            to_tree,
        ],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    parse_raw_diff_tree(&out)
}

/// `git restore --source=<source> --worktree` for literal NUL-delimited paths.
async fn restore_worktree_paths(
    runner: &GitRunner,
    ctx: &RepoContext,
    source: &str,
    paths: &[Vec<u8>],
) -> Result<(), GitError> {
    if paths.is_empty() {
        return Ok(());
    }
    let source_arg = format!("--source={source}");
    let stdin = join_nul(paths.iter().map(Vec::as_slice));
    match git_ok(
        runner,
        &ctx.work_root,
        &[
            "restore",
            source_arg.as_str(),
            "--worktree",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        Some(&stdin),
        &[],
        false,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(err) => Err(err),
    }
}

/// Tree of tracked files only (temp index + `add -u`), used when no safety snapshot exists.
async fn tracked_worktree_tree(runner: &GitRunner, ctx: &RepoContext) -> Result<String, GitError> {
    let (temp_index, _) = match TempIndexFile::create(ctx) {
        Ok(pair) => pair,
        Err(err) => return Err(err),
    };
    if let Err(err) = git_ok(
        runner,
        &ctx.work_root,
        &["add", "-u"],
        None,
        &temp_index.env(),
        false,
    )
    .await
    {
        return Err(err);
    }
    match write_tree(runner, ctx, &temp_index).await {
        Ok(Some(sha)) => Ok(sha),
        Ok(None) => Err(GitError::CommandFailed(
            "git write-tree failed for the current worktree".to_string(),
        )),
        Err(err) => Err(err),
    }
}

/// Returns the subset of `paths` matched by ignore rules (`check-ignore --no-index`).
async fn ignored_subset(
    runner: &GitRunner,
    ctx: &RepoContext,
    paths: &[&[u8]],
) -> Result<HashSet<Vec<u8>>, GitError> {
    if paths.is_empty() {
        return Ok(HashSet::new());
    }
    // `./` keeps names like `:!keep` from being parsed as pathspec magic (see runner).
    let mut stdin = Vec::new();
    for path in paths {
        stdin.extend_from_slice(b"./");
        stdin.extend_from_slice(path);
        stdin.push(0);
    }
    let out = match runner
        .run_check_ignore_unlocked(&ctx.work_root, &stdin, DEFAULT_GIT_READ_TIMEOUT)
        .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    match out.exit_code {
        Some(0) if !out.truncated => Ok(split_nul(&out.stdout)
            .map(|echoed| match echoed.strip_prefix(b"./") {
                Some(path) => path.to_vec(),
                None => echoed.to_vec(),
            })
            .collect()),
        // Exit 1 means no path is ignored; that is a normal answer, not a failure.
        Some(1) => Ok(HashSet::new()),
        _ => Err(command_failed(
            &["check-ignore", "--no-index", "-z", "--stdin"],
            &out,
        )),
    }
}

/// Finds a file under directory `dir_rel` that rollback would not remove, if any.
fn find_blocking_file(
    root: &Path,
    dir_rel: &[u8],
    removable: &HashSet<Vec<u8>>,
) -> Result<Option<Vec<u8>>, GitError> {
    let entries = match fs::read_dir(root.join(path_from_bytes(dir_rel))) {
        Ok(entries) => entries,
        Err(err) => {
            return Err(GitError::Io(format!(
                "read directory '{}': {err}",
                lossy(dir_rel)
            )));
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => return Err(GitError::Io(format!("read directory entry: {err}"))),
        };
        let mut child_rel = dir_rel.to_vec();
        child_rel.push(b'/');
        child_rel.extend_from_slice(&os_str_bytes(&entry.file_name()));
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(err) => return Err(GitError::Io(format!("stat '{}': {err}", lossy(&child_rel)))),
        };
        if file_type.is_dir() {
            match find_blocking_file(root, &child_rel, removable) {
                Ok(Some(blocker)) => return Ok(Some(blocker)),
                Ok(None) => {}
                Err(err) => return Err(err),
            }
        } else if !removable.contains(&child_rel) {
            return Ok(Some(child_rel));
        }
    }
    Ok(None)
}

/// Verifies no restore target is blocked by a directory or a non-directory ancestor that
/// rollback will not remove. Reads only; never modifies the worktree.
fn check_restore_collisions(
    root: &Path,
    restore_paths: &[Vec<u8>],
    removable: &HashSet<Vec<u8>>,
) -> Result<(), GitError> {
    for path in restore_paths {
        for prefix in ancestor_prefixes(path) {
            match fs::symlink_metadata(root.join(path_from_bytes(prefix))) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => {
                    if removable.contains(prefix) {
                        break;
                    }
                    return Err(GitError::CommandFailed(format!(
                        "cannot restore '{}': '{}' is a file or symlink that rollback would not remove; move it aside and retry",
                        lossy(path),
                        lossy(prefix)
                    )));
                }
                Err(_) => break,
            }
        }
        if let Ok(meta) = fs::symlink_metadata(root.join(path_from_bytes(path)))
            && meta.is_dir()
        {
            match find_blocking_file(root, path, removable) {
                Ok(Some(blocker)) => {
                    return Err(GitError::CommandFailed(format!(
                        "cannot restore '{}': a directory exists there and still contains '{}' (ignored or untracked files are never deleted); move it aside and retry",
                        lossy(path),
                        lossy(&blocker)
                    )));
                }
                Ok(None) => {}
                Err(err) => return Err(err),
            }
        }
    }
    Ok(())
}

/// Hashes worktree entries as Git would store them. Symlinks hash their raw target bytes
/// (never followed); regular files hash content with the path's filters (or none when
/// `no_filters`). Returns `None` for entries missing on disk.
async fn hash_worktree_entries(
    runner: &GitRunner,
    ctx: &RepoContext,
    paths: &[&[u8]],
    no_filters: bool,
) -> Result<Vec<Option<String>>, GitError> {
    let mut hashes: Vec<Option<String>> = Vec::with_capacity(paths.len());
    for raw in paths {
        let rel = match safe_relative_path(raw) {
            Ok(rel) => rel,
            Err(err) => return Err(err),
        };
        let abs = ctx.work_root.join(&rel);
        let meta = match fs::symlink_metadata(&abs) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                hashes.push(None);
                continue;
            }
            Err(err) => return Err(GitError::Io(format!("stat '{}': {err}", lossy(raw)))),
        };
        let (content, path_arg) = if meta.file_type().is_symlink() {
            match fs::read_link(&abs) {
                Ok(target) => (os_str_bytes(target.as_os_str()), None),
                Err(err) => {
                    return Err(GitError::Io(format!(
                        "read symlink '{}': {err}",
                        lossy(raw)
                    )));
                }
            }
        } else if meta.is_file() {
            match fs::read(&abs) {
                Ok(bytes) => (bytes, Some(rel)),
                Err(err) => return Err(GitError::Io(format!("read '{}': {err}", lossy(raw)))),
            }
        } else {
            return Err(GitError::CommandFailed(format!(
                "'{}' changed type since the safety snapshot; refusing to remove it",
                lossy(raw)
            )));
        };
        let mut args: Vec<std::ffi::OsString> = vec!["hash-object".into(), "--stdin".into()];
        match path_arg {
            Some(rel) if !no_filters => {
                let mut flag = std::ffi::OsString::from("--path=");
                flag.push(rel.as_os_str());
                args.push(flag);
            }
            Some(_) => args.push("--no-filters".into()),
            None => {}
        }
        let out = match git_ok(runner, &ctx.work_root, &args, Some(&content), &[], true).await {
            Ok(out) => out,
            Err(err) => return Err(err),
        };
        hashes.push(Some(trimmed_text(&out)));
    }
    Ok(hashes)
}

/// Returns whether the worktree entry at `rel_path` (relative to the worktree root) still
/// matches `expected_blob_sha`, comparing symlinks by their target bytes without following
/// them. `Ok(None)` when the entry is missing. Rollback uses this to refuse removing files
/// modified after its safety snapshot.
///
/// # Errors
/// `NotARepository` outside a worktree; `CommandFailed` for directories or Git failures.
pub async fn worktree_entry_matches_blob(
    runner: &GitRunner,
    repo_path: &Path,
    rel_path: &Path,
    expected_blob_sha: &str,
) -> Result<Option<bool>, GitError> {
    let ctx = match resolve_repo_context(runner, repo_path).await {
        Ok(Some(ctx)) => ctx,
        Ok(None) => return Err(GitError::NotARepository(repo_path.display().to_string())),
        Err(err) => return Err(err),
    };
    let raw = os_str_bytes(rel_path.as_os_str());
    match hash_worktree_entries(runner, &ctx, &[raw.as_slice()], false).await {
        Ok(hashes) => match hashes.first() {
            Some(Some(sha)) => Ok(Some(sha == expected_blob_sha)),
            _ => Ok(None),
        },
        Err(err) => Err(err),
    }
}

fn is_cross_device(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::CrossesDevices
}

/// Creates `dir` and missing parents, owner-only (`0700`) on Unix.
fn create_private_dir_all(dir: &Path) -> Result<(), GitError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => Ok(()),
        Err(err) => Err(GitError::Io(format!(
            "create trash directory '{}': {err}",
            dir.display()
        ))),
    }
}

fn ensure_parent(path: &Path) -> Result<(), GitError> {
    match path.parent() {
        Some(parent) => create_private_dir_all(parent),
        None => Ok(()),
    }
}

/// Copies `src` to `dest` (recreating symlinks, fsyncing regular files) then removes `src`.
fn copy_then_remove(src: &Path, dest: &Path) -> Result<(), GitError> {
    let meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(err) => return Err(GitError::Io(format!("stat '{}': {err}", src.display()))),
    };
    if meta.file_type().is_symlink() {
        let target = match fs::read_link(src) {
            Ok(target) => target,
            Err(err) => {
                return Err(GitError::Io(format!(
                    "read symlink '{}': {err}",
                    src.display()
                )));
            }
        };
        #[cfg(unix)]
        if let Err(err) = std::os::unix::fs::symlink(&target, dest) {
            return Err(GitError::Io(format!("copy symlink to trash: {err}")));
        }
        #[cfg(not(unix))]
        if let Err(err) = fs::write(dest, target.to_string_lossy().as_bytes()) {
            return Err(GitError::Io(format!("copy symlink to trash: {err}")));
        }
    } else {
        if let Err(err) = fs::copy(src, dest) {
            return Err(GitError::Io(format!(
                "copy '{}' to trash: {err}",
                src.display()
            )));
        }
        match fs::File::open(dest) {
            Ok(file) => {
                if let Err(err) = file.sync_all() {
                    return Err(GitError::Io(format!("sync trash copy: {err}")));
                }
            }
            Err(err) => return Err(GitError::Io(format!("open trash copy: {err}"))),
        }
    }
    match fs::remove_file(src) {
        Ok(()) => Ok(()),
        Err(err) => Err(GitError::Io(format!("remove '{}': {err}", src.display()))),
    }
}

/// Moves `src` to `<primary>/<rel>`, falling back to `<fallback>/<rel>` across devices and
/// finally to copy + fsync + remove into the primary location. Returns where it landed.
fn move_to_trash(
    src: &Path,
    rel: &Path,
    primary: &Path,
    fallback: &Path,
) -> Result<PathBuf, GitError> {
    let dest = primary.join(rel);
    if let Err(err) = ensure_parent(&dest) {
        return Err(err);
    }
    match fs::rename(src, &dest) {
        Ok(()) => Ok(dest),
        Err(err) if is_cross_device(&err) => {
            let fallback_dest = fallback.join(rel);
            if let Err(err) = ensure_parent(&fallback_dest) {
                return Err(err);
            }
            match fs::rename(src, &fallback_dest) {
                Ok(()) => Ok(fallback_dest),
                Err(err) if is_cross_device(&err) => match copy_then_remove(src, &dest) {
                    Ok(()) => Ok(dest),
                    Err(err) => Err(err),
                },
                Err(err) => Err(GitError::Io(format!(
                    "move '{}' to trash: {err}",
                    src.display()
                ))),
            }
        }
        Err(err) => Err(GitError::Io(format!(
            "move '{}' to trash: {err}",
            src.display()
        ))),
    }
}

/// A worktree entry moved into the rollback trash before Step A so a stopped rollback can
/// put it back exactly.
struct StashedEntry {
    path: Vec<u8>,
    stash_path: PathBuf,
}

/// Everything rollback changed before its last "stop" point: ignore-rule files restored in
/// Step A and entries stashed into the trash ahead of it. `revert_ignore_rules` undoes both.
#[derive(Default)]
struct IgnoreRuleBackup {
    /// Ignore-rule paths written from the target commit in Step A.
    restored: Vec<Vec<u8>>,
    /// Entries moved aside before Step A (on-disk ignore files the snapshot lacks or that
    /// changed type, and ignore files added since the checkpoint).
    stashed: Vec<StashedEntry>,
}

/// Moves a stashed entry back to its worktree path (replacing an empty directory Step A or
/// Git may have left there).
fn unstash_entry(root: &Path, entry: &StashedEntry) -> Result<(), GitError> {
    let abs = root.join(path_from_bytes(&entry.path));
    if let Ok(meta) = fs::symlink_metadata(&abs)
        && meta.is_dir()
    {
        remove_empty_dir_tree(&abs);
    }
    if let Some(parent) = abs.parent()
        && let Err(err) = fs::create_dir_all(parent)
    {
        return Err(GitError::Io(format!(
            "recreate parent of '{}': {err}",
            lossy(&entry.path)
        )));
    }
    match fs::rename(&entry.stash_path, &abs) {
        Ok(()) => Ok(()),
        Err(err) if is_cross_device(&err) => copy_then_remove(&entry.stash_path, &abs),
        Err(err) => Err(GitError::Io(format!(
            "put back '{}' from '{}': {err}",
            lossy(&entry.path),
            entry.stash_path.display()
        ))),
    }
}

/// Returns whether the entry at `path` still matches the safety snapshot blob `expected`,
/// accepting the unfiltered hash too (restored attributes can change clean filters).
/// `Ok(None)` when the entry is missing.
async fn entry_matches_snapshot(
    runner: &GitRunner,
    ctx: &RepoContext,
    path: &[u8],
    expected: Option<&String>,
) -> Result<Option<bool>, GitError> {
    let filtered = match hash_worktree_entries(runner, ctx, &[path], false).await {
        Ok(hashes) => hashes.into_iter().flatten().next(),
        Err(err) => return Err(err),
    };
    let Some(actual) = filtered else {
        return Ok(None);
    };
    if Some(&actual) == expected {
        return Ok(Some(true));
    }
    match hash_worktree_entries(runner, ctx, &[path], true).await {
        Ok(hashes) => Ok(Some(
            hashes.into_iter().flatten().next().as_ref() == expected,
        )),
        Err(err) => Err(err),
    }
}

/// Returns `true` when Git could only write ignore file `path` by unlinking something: a
/// non-directory (file or symlink) sits at one of its ancestors, or a directory sits at
/// the path itself. Such files are restored in Step F, after the collision check.
fn ignore_restore_would_displace(root: &Path, path: &[u8]) -> bool {
    let ancestor_blocked = ancestor_prefixes(path).into_iter().any(|prefix| {
        matches!(fs::symlink_metadata(root.join(path_from_bytes(prefix))), Ok(meta) if !meta.is_dir())
    });
    ancestor_blocked
        || matches!(fs::symlink_metadata(root.join(path_from_bytes(path))), Ok(meta) if meta.is_dir())
}

/// Removes ancestor directories of moved files that are now empty, deepest first, never
/// touching the worktree root itself. `remove_dir` only succeeds on empty directories.
fn prune_empty_ancestors(root: &Path, moved: &[Vec<u8>]) {
    let unique: HashSet<Vec<u8>> = moved
        .iter()
        .flat_map(|path| ancestor_prefixes(path).into_iter().map(<[u8]>::to_vec))
        .collect();
    let mut dirs: Vec<Vec<u8>> = unique.into_iter().collect();
    dirs.sort_by_key(|dir| std::cmp::Reverse(dir.iter().filter(|b| **b == b'/').count()));
    for dir in dirs {
        let _ = fs::remove_dir(root.join(path_from_bytes(&dir)));
    }
}

/// Removes `dir` if it holds nothing but (nested) empty directories.
fn remove_empty_dir_tree(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(ft) = entry.file_type()
                && ft.is_dir()
            {
                remove_empty_dir_tree(&entry.path());
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

/// Undoes Step A and the pre-Step-A stash when rollback stops before changing anything
/// else: removes or re-restores the ignore files Step A wrote, then puts every stashed entry
/// back and drops the (now empty) trash directories. Keeps going after a failure so as much
/// as possible is put back, and reports the first error.
async fn revert_ignore_rules(
    runner: &GitRunner,
    ctx: &RepoContext,
    current_tree: &str,
    backup: &IgnoreRuleBackup,
    absent_now: &HashSet<Vec<u8>>,
    trash_dirs: [&Path; 2],
) -> Result<(), GitError> {
    let stashed_paths: HashSet<&[u8]> = backup
        .stashed
        .iter()
        .map(|entry| entry.path.as_slice())
        .collect();
    let mut first_error: Option<GitError> = None;
    let mut to_restore: Vec<Vec<u8>> = Vec::new();
    for path in &backup.restored {
        // Paths the snapshot lacks, or whose original entry is stashed, are removed; the
        // rest come back from the safety snapshot.
        if !absent_now.contains(path) && !stashed_paths.contains(path.as_slice()) {
            to_restore.push(path.clone());
            continue;
        }
        let abs = ctx.work_root.join(path_from_bytes(path));
        if let Err(err) = fs::remove_file(&abs)
            && err.kind() != std::io::ErrorKind::NotFound
            && first_error.is_none()
        {
            first_error = Some(GitError::Io(format!("remove '{}': {err}", lossy(path))));
        }
    }
    if let Err(err) = restore_worktree_paths(runner, ctx, current_tree, &to_restore).await
        && first_error.is_none()
    {
        first_error = Some(err);
    }
    for entry in &backup.stashed {
        if let Err(err) = unstash_entry(&ctx.work_root, entry)
            && first_error.is_none()
        {
            first_error = Some(err);
        }
    }
    for dir in trash_dirs {
        remove_empty_dir_tree(dir);
    }
    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// Runs `revert_ignore_rules` and returns `err`, noting any revert failure in the message.
async fn revert_then_fail<T>(
    runner: &GitRunner,
    ctx: &RepoContext,
    current_tree: &str,
    backup: &IgnoreRuleBackup,
    absent_now: &HashSet<Vec<u8>>,
    trash_dirs: [&Path; 2],
    err: GitError,
) -> Result<T, GitError> {
    match revert_ignore_rules(runner, ctx, current_tree, backup, absent_now, trash_dirs).await {
        Ok(()) => Err(err),
        Err(revert_err) => Err(GitError::CommandFailed(format!(
            "{err}; additionally failed to undo the restored ignore rules: {revert_err}"
        ))),
    }
}

/// Restores the real index to `target_index` (staged changes as of the checkpoint).
/// Returns a warning when the current index cannot be compared (unresolved conflicts).
async fn restore_index_to(
    runner: &GitRunner,
    ctx: &RepoContext,
    target_index: &str,
) -> Result<Option<String>, GitError> {
    let current_index = {
        let (temp_index, _) = match TempIndexFile::create(ctx) {
            Ok(pair) => pair,
            Err(err) => return Err(err),
        };
        match write_tree(runner, ctx, &temp_index).await {
            Ok(Some(sha)) => sha,
            Ok(None) => {
                return Ok(Some(
                    "The staged index has unresolved conflicts and was left intact.".to_string(),
                ));
            }
            Err(err) => return Err(err),
        }
    };
    let entries = match diff_tree_entries(runner, ctx, target_index, &current_index).await {
        Ok(entries) => entries,
        Err(err) => return Err(err),
    };
    let mut restage: Vec<Vec<u8>> = Vec::new();
    let mut unstage: Vec<Vec<u8>> = Vec::new();
    for entry in entries {
        if entry.status == b'A' {
            unstage.push(entry.path);
        } else {
            restage.push(entry.path);
        }
    }
    if !restage.is_empty() {
        let source_arg = format!("--source={target_index}");
        let stdin = join_nul(restage.iter().map(Vec::as_slice));
        if let Err(err) = git_ok(
            runner,
            &ctx.work_root,
            &[
                "restore",
                "--staged",
                source_arg.as_str(),
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            Some(&stdin),
            &[],
            false,
        )
        .await
        {
            return Err(err);
        }
    }
    if !unstage.is_empty() {
        let stdin = join_nul(unstage.iter().map(Vec::as_slice));
        // `-f` only skips the "staged content differs" safety check; with `--cached` the
        // worktree is never touched.
        if let Err(err) = git_ok(
            runner,
            &ctx.work_root,
            &[
                "rm",
                "--cached",
                "-f",
                "-q",
                "--ignore-unmatch",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            Some(&stdin),
            &[],
            false,
        )
        .await
        {
            return Err(err);
        }
    }
    Ok(None)
}

/// Deletions planned once ignore rules are in place, or an outcome that stops the rollback.
enum Preflight {
    Proceed {
        deletes: Vec<TrashCandidate>,
        displaced: Vec<TrashCandidate>,
    },
    Stop(RollbackOutcome),
}

/// Steps B-D: drop ignored paths from deletion, enforce the confirmation threshold, and
/// check file/directory collisions. Reads only.
async fn plan_deletions(
    runner: &GitRunner,
    ctx: &RepoContext,
    req: &RollbackRequest,
    candidate_deletes: Vec<TrashCandidate>,
    type_changed: &[TrashCandidate],
    restore_paths: &[Vec<u8>],
    absent_now: &HashSet<Vec<u8>>,
) -> Result<Preflight, GitError> {
    let candidate_paths: Vec<&[u8]> = candidate_deletes
        .iter()
        .map(|c| c.path.as_slice())
        .collect();
    let ignored = match ignored_subset(runner, ctx, &candidate_paths).await {
        Ok(set) => set,
        Err(err) => return Err(err),
    };
    let deletes: Vec<TrashCandidate> = candidate_deletes
        .into_iter()
        .filter(|candidate| !ignored.contains(&candidate.path))
        .collect();

    if deletes.len() > ROLLBACK_DELETE_CONFIRM_THRESHOLD && !req.allow_large_delete {
        return Ok(Preflight::Stop(RollbackOutcome::NeedsConfirmation {
            reason: RollbackConfirmationReason::TooManyDeletions,
            message: format!(
                "Rolling back would move {} files created since this checkpoint to the trash. Confirm to continue.",
                deletes.len()
            ),
            affected_paths: deletes.iter().map(|c| lossy(&c.path)).collect(),
        }));
    }

    // Files on disk at paths the snapshot did not contain (ignored or oversized) are moved to
    // the trash before `git restore` overwrites them.
    let mut displaced: Vec<TrashCandidate> = Vec::new();
    for path in restore_paths {
        // Ignore-rule files are either restored in Step A, already stashed into the trash,
        // or blocked by an entry the collision check below reports; never displaced here.
        if !absent_now.contains(path) || is_ignore_rule_file(path) {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(ctx.work_root.join(path_from_bytes(path)))
            && !meta.is_dir()
        {
            displaced.push(TrashCandidate {
                path: path.clone(),
                expected_sha: None,
            });
        }
    }

    let removable: HashSet<Vec<u8>> = deletes
        .iter()
        .chain(type_changed.iter())
        .chain(displaced.iter())
        .map(|c| c.path.clone())
        .collect();
    if let Err(err) = check_restore_collisions(&ctx.work_root, restore_paths, &removable) {
        return Err(err);
    }
    Ok(Preflight::Proceed { deletes, displaced })
}

/// Rollback body. The caller must hold `lock_repo` for `ctx.work_root`.
async fn rollback_locked(
    runner: &GitRunner,
    ctx: &RepoContext,
    req: &RollbackRequest,
) -> Result<RollbackOutcome, GitError> {
    let root = ctx.work_root.as_path();
    let commit_spec = format!("{}^{{commit}}", req.target_commit_sha);
    match git_raw(
        runner,
        root,
        &[
            "--no-optional-locks",
            "cat-file",
            "-e",
            commit_spec.as_str(),
        ],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) if out.success() => {}
        Ok(_) => {
            return Err(GitError::NotFound(format!(
                "checkpoint commit {}",
                req.target_commit_sha
            )));
        }
        Err(err) => return Err(err),
    }

    let mut warnings: Vec<String> = Vec::new();
    let safety_suffix = format!("safety/{}", req.rollback_id);
    let snapshot = match capture_locked(runner, ctx, &req.thread_id, &safety_suffix).await {
        Ok(result) => result,
        Err(err) => return Err(err),
    };
    let (safety_commit_sha, safety_ref_name, current_tree) = match snapshot {
        CheckpointCaptureResult::Captured {
            commit_sha,
            ref_name,
            warning,
            ..
        } => {
            if let Some(warning) = warning {
                warnings.push(warning);
            }
            (Some(commit_sha.clone()), Some(ref_name), commit_sha)
        }
        CheckpointCaptureResult::Aborted {
            reason,
            untracked_count,
        } => {
            if !req.allow_without_safety_snapshot {
                return Ok(RollbackOutcome::NeedsConfirmation {
                    reason: RollbackConfirmationReason::SafetySnapshotAborted,
                    message: format!(
                        "A safety snapshot of the current files could not be taken: {reason}. Confirm to roll back without one; untracked files will be left in place."
                    ),
                    affected_paths: Vec::new(),
                });
            }
            let tree = match tracked_worktree_tree(runner, ctx).await {
                Ok(tree) => tree,
                Err(err) => return Err(err),
            };
            warnings.push(format!(
                "Rolled back without a safety snapshot ({untracked_count} untracked files); untracked files were left in place."
            ));
            (None, None, tree)
        }
        CheckpointCaptureResult::Skipped { reason } => {
            return Err(GitError::NotARepository(reason));
        }
    };

    let entries = match diff_tree_entries(runner, ctx, &req.target_commit_sha, &current_tree).await
    {
        Ok(entries) => entries,
        Err(err) => return Err(err),
    };
    let mut restore_paths: Vec<Vec<u8>> = Vec::new();
    let mut absent_now: HashSet<Vec<u8>> = HashSet::new();
    let mut candidate_deletes: Vec<TrashCandidate> = Vec::new();
    let mut type_changed: Vec<TrashCandidate> = Vec::new();
    let mut skipped_submodules = 0usize;
    for entry in entries {
        if entry.mode_a == GITLINK_MODE || entry.mode_b == GITLINK_MODE {
            skipped_submodules = skipped_submodules.saturating_add(1);
            continue;
        }
        match entry.status {
            b'A' => candidate_deletes.push(TrashCandidate {
                path: entry.path,
                expected_sha: Some(entry.sha_b),
            }),
            b'M' => restore_paths.push(entry.path),
            b'D' => {
                absent_now.insert(entry.path.clone());
                restore_paths.push(entry.path);
            }
            b'T' => {
                type_changed.push(TrashCandidate {
                    path: entry.path.clone(),
                    expected_sha: Some(entry.sha_b),
                });
                restore_paths.push(entry.path);
            }
            other => {
                return Err(GitError::CommandFailed(format!(
                    "unexpected diff-tree status '{}' for '{}'",
                    char::from(other),
                    lossy(&entry.path)
                )));
            }
        }
    }
    if skipped_submodules > 0 {
        warnings.push(format!(
            "{skipped_submodules} submodule change(s) were not rolled back."
        ));
    }
    for path in restore_paths
        .iter()
        .chain(candidate_deletes.iter().map(|c| &c.path))
    {
        if let Err(err) = safe_relative_path(path) {
            return Err(err);
        }
    }

    let primary_trash = req.trash_root.join(&req.rollback_id);
    let fallback_trash = ctx.git_dir.join("ide-trash").join(&req.rollback_id);
    let trash_dirs = [primary_trash.as_path(), fallback_trash.as_path()];
    let ignore_rule_paths: Vec<Vec<u8>> = restore_paths
        .iter()
        .filter(|path| is_ignore_rule_file(path))
        .cloned()
        .collect();

    // Pre-Step A stash. Entries Step A would overwrite without a copy elsewhere (ignore files
    // the snapshot lacks, or that changed type), and ignore files added since the checkpoint
    // (they could un-ignore files the target's rules ignore, e.g. `app/.gitignore` with
    // `!.env`), are moved into the trash first so a stopped rollback can put them back.
    let mut stash_candidates: Vec<TrashCandidate> = Vec::new();
    for path in &ignore_rule_paths {
        if absent_now.contains(path)
            && let Ok(meta) = fs::symlink_metadata(root.join(path_from_bytes(path)))
            && !meta.is_dir()
        {
            stash_candidates.push(TrashCandidate {
                path: path.clone(),
                expected_sha: None,
            });
        }
    }
    let mut added_ignore_paths: HashSet<Vec<u8>> = HashSet::new();
    for candidate in type_changed.iter().chain(candidate_deletes.iter()) {
        if !is_ignore_rule_file(&candidate.path) {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(root.join(path_from_bytes(&candidate.path)))
            && !meta.is_dir()
        {
            if candidate_deletes.iter().any(|c| c.path == candidate.path) {
                added_ignore_paths.insert(candidate.path.clone());
            }
            stash_candidates.push(TrashCandidate {
                path: candidate.path.clone(),
                expected_sha: candidate.expected_sha.clone(),
            });
        }
    }
    for candidate in &stash_candidates {
        if candidate.expected_sha.is_none() {
            continue;
        }
        match entry_matches_snapshot(
            runner,
            ctx,
            &candidate.path,
            candidate.expected_sha.as_ref(),
        )
        .await
        {
            Ok(Some(false)) => {
                return Err(GitError::CommandFailed(format!(
                    "'{}' was modified after the rollback safety snapshot was taken; nothing was changed. Retry the rollback.",
                    lossy(&candidate.path)
                )));
            }
            Ok(_) => {}
            Err(err) => return Err(err),
        }
    }
    let mut backup = IgnoreRuleBackup::default();
    for candidate in &stash_candidates {
        let rel = match safe_relative_path(&candidate.path) {
            Ok(rel) => rel,
            Err(err) => {
                return revert_then_fail(
                    runner,
                    ctx,
                    &current_tree,
                    &backup,
                    &absent_now,
                    trash_dirs,
                    err,
                )
                .await;
            }
        };
        match move_to_trash(&root.join(&rel), &rel, &primary_trash, &fallback_trash) {
            Ok(stash_path) => backup.stashed.push(StashedEntry {
                path: candidate.path.clone(),
                stash_path,
            }),
            Err(err) => {
                return revert_then_fail(
                    runner,
                    ctx,
                    &current_tree,
                    &backup,
                    &absent_now,
                    trash_dirs,
                    err,
                )
                .await;
            }
        }
    }

    // Step A: ignore rules first, so the deletion filter below sees the target's rules.
    // Files Git could only write by unlinking another entry wait for Step F, after the
    // collision check; nothing can exist beneath a blocked path, so the filter loses nothing.
    backup.restored = ignore_rule_paths
        .iter()
        .filter(|path| !ignore_restore_would_displace(root, path))
        .cloned()
        .collect();
    if let Err(err) =
        restore_worktree_paths(runner, ctx, &req.target_commit_sha, &backup.restored).await
    {
        return revert_then_fail(
            runner,
            ctx,
            &current_tree,
            &backup,
            &absent_now,
            trash_dirs,
            err,
        )
        .await;
    }

    // Steps B-D; any stop undoes Step A so a declined rollback leaves the worktree unchanged.
    let preflight = plan_deletions(
        runner,
        ctx,
        req,
        candidate_deletes,
        &type_changed,
        &restore_paths,
        &absent_now,
    )
    .await;
    let (deletes, displaced) = match preflight {
        Ok(Preflight::Proceed { deletes, displaced }) => (deletes, displaced),
        Ok(Preflight::Stop(outcome)) => {
            return match revert_ignore_rules(
                runner,
                ctx,
                &current_tree,
                &backup,
                &absent_now,
                trash_dirs,
            )
            .await
            {
                Ok(()) => Ok(outcome),
                Err(err) => Err(err),
            };
        }
        Err(err) => {
            return revert_then_fail(
                runner,
                ctx,
                &current_tree,
                &backup,
                &absent_now,
                trash_dirs,
                err,
            )
            .await;
        }
    };

    // Step E: verify every snapshot-backed file still matches the safety snapshot (guards
    // against edits by external processes since then), then move everything to the trash.
    // Stashed entries are already in the trash; Step A may have written the target's
    // version at a stashed type-changed path, which must not be hashed or moved.
    let stashed_paths: HashSet<&[u8]> = backup
        .stashed
        .iter()
        .map(|entry| entry.path.as_slice())
        .collect();
    let verified: Vec<&TrashCandidate> = deletes
        .iter()
        .chain(type_changed.iter())
        .filter(|candidate| !stashed_paths.contains(candidate.path.as_slice()))
        .collect();
    let mut on_disk: Vec<&TrashCandidate> = Vec::new();
    for candidate in verified {
        match entry_matches_snapshot(
            runner,
            ctx,
            &candidate.path,
            candidate.expected_sha.as_ref(),
        )
        .await
        {
            Ok(None) => {}
            Ok(Some(true)) => on_disk.push(candidate),
            Ok(Some(false)) => {
                let err = GitError::CommandFailed(format!(
                    "'{}' was modified after the rollback safety snapshot was taken; nothing was deleted. Retry the rollback.",
                    lossy(&candidate.path)
                ));
                return revert_then_fail(
                    runner,
                    ctx,
                    &current_tree,
                    &backup,
                    &absent_now,
                    trash_dirs,
                    err,
                )
                .await;
            }
            Err(err) => {
                return revert_then_fail(
                    runner,
                    ctx,
                    &current_tree,
                    &backup,
                    &absent_now,
                    trash_dirs,
                    err,
                )
                .await;
            }
        }
    }

    // Stashed entries stay in the trash, except added ignore files that the target's rules
    // ignore: ignored files are never removed, so those go back.
    let delete_paths: HashSet<&[u8]> = deletes.iter().map(|c| c.path.as_slice()).collect();
    let mut moved: Vec<Vec<u8>> = Vec::new();
    for entry in &backup.stashed {
        if added_ignore_paths.contains(&entry.path) && !delete_paths.contains(entry.path.as_slice())
        {
            if let Err(err) = unstash_entry(root, entry) {
                return Err(err);
            }
        } else {
            moved.push(entry.path.clone());
        }
    }
    for candidate in on_disk.into_iter().chain(displaced.iter()) {
        let rel = match safe_relative_path(&candidate.path) {
            Ok(rel) => rel,
            Err(err) => return Err(err),
        };
        let abs = root.join(&rel);
        if fs::symlink_metadata(&abs).is_err() {
            continue;
        }
        if let Err(err) = move_to_trash(&abs, &rel, &primary_trash, &fallback_trash) {
            return Err(err);
        }
        moved.push(candidate.path.clone());
    }
    prune_empty_ancestors(root, &moved);

    // Step F: re-check that no directory blocks a restore target, then restore.
    for path in &restore_paths {
        let abs = root.join(path_from_bytes(path));
        if let Ok(meta) = fs::symlink_metadata(&abs)
            && meta.is_dir()
        {
            remove_empty_dir_tree(&abs);
            if fs::symlink_metadata(&abs).is_ok() {
                return Err(GitError::CommandFailed(format!(
                    "cannot restore '{}': a non-empty directory exists there; removed files are in '{}'",
                    lossy(path),
                    primary_trash.display()
                )));
            }
        }
    }
    let restored_in_step_a: HashSet<&[u8]> = backup.restored.iter().map(Vec::as_slice).collect();
    let remaining_restores: Vec<Vec<u8>> = restore_paths
        .iter()
        .filter(|path| !restored_in_step_a.contains(path.as_slice()))
        .cloned()
        .collect();
    if let Err(err) =
        restore_worktree_paths(runner, ctx, &req.target_commit_sha, &remaining_restores).await
    {
        return Err(err);
    }

    // Step G: index and HEAD.
    let head_now = match current_head(runner, ctx).await {
        Ok(head) => head,
        Err(err) => return Err(err),
    };
    let head_drifted = head_now != req.target_head_sha;
    if head_drifted {
        warnings.push(HEAD_DRIFT_WARNING.to_string());
    } else if req.restore_index {
        match &req.target_index_sha {
            Some(target_index) => match restore_index_to(runner, ctx, target_index).await {
                Ok(Some(warning)) => warnings.push(warning),
                Ok(None) => {}
                Err(err) => return Err(err),
            },
            None => warnings.push(
                "The staged index was not restored because the checkpoint recorded no index tree."
                    .to_string(),
            ),
        }
    }

    Ok(RollbackOutcome::RolledBack {
        safety_commit_sha,
        safety_ref_name,
        head_drifted,
        warning: if warnings.is_empty() {
            None
        } else {
            Some(warnings.join(" "))
        },
        moved_to_trash_count: moved.len(),
        restored_count: restore_paths.len(),
    })
}

/// Restores the worktree to `req.target_commit_sha`.
///
/// Order of operations: safety snapshot (`.../<thread_id>/safety/<rollback_id>`), restore
/// `.gitignore`/`.gitattributes`, keep ignored files out of the deletion set, require
/// confirmation for large deletions, check file/directory collisions, verify and move
/// files created since the checkpoint to `<trash_root>/<rollback_id>/`, `git restore` the
/// rest, and finally restore the staged index unless `HEAD` has moved (reported via
/// `head_drifted` and `warning`). Returns `NeedsConfirmation` without changing anything when
/// the safety snapshot aborts or too many files would be trashed.
///
/// # Errors
/// `InvalidInput` for malformed ids or a relative `trash_root`; `NotFound` when the target
/// commit is missing; `CommandFailed` for collisions with files rollback will not delete,
/// files modified after the safety snapshot, or Git failures.
pub async fn rollback_to_checkpoint(
    runner: &GitRunner,
    watcher: Option<&WorkspaceWatcher>,
    req: &RollbackRequest,
) -> Result<RollbackOutcome, GitError> {
    if let Err(err) = validate_segment(&req.thread_id, "thread_id") {
        return Err(err);
    }
    if let Err(err) = validate_segment(&req.rollback_id, "rollback_id") {
        return Err(err);
    }
    if let Err(err) = validate_object_id(&req.target_commit_sha, "target_commit_sha") {
        return Err(err);
    }
    for (value, label) in [
        (&req.target_head_sha, "target_head_sha"),
        (&req.target_index_sha, "target_index_sha"),
    ] {
        if let Some(sha) = value
            && let Err(err) = validate_object_id(sha, label)
        {
            return Err(err);
        }
    }
    if !req.trash_root.is_absolute() {
        return Err(GitError::InvalidInput(format!(
            "trash_root '{}' must be absolute",
            req.trash_root.display()
        )));
    }
    let ctx = match resolve_repo_context(runner, &req.repo_path).await {
        Ok(Some(ctx)) => ctx,
        Ok(None) => {
            return Err(GitError::NotARepository(
                req.repo_path.display().to_string(),
            ));
        }
        Err(err) => return Err(err),
    };
    let _pause = watcher.map(|w| w.pause(&ctx.work_root));
    let _lock = runner.lock_repo(&ctx.work_root).await;
    rollback_locked(runner, &ctx, req).await
}

/// Deletes every ref under `refs/kingscode/checkpoints/<thread_id>/` and returns how many
/// were removed.
///
/// # Errors
/// `InvalidInput` for a malformed `thread_id`; `CommandFailed` when Git fails (including
/// when `repo_path` is not a repository).
pub async fn delete_thread_checkpoint_refs(
    runner: &GitRunner,
    repo_path: &Path,
    thread_id: &str,
) -> Result<usize, GitError> {
    if let Err(err) = validate_segment(thread_id, "thread_id") {
        return Err(err);
    }
    let prefix = format!("{CHECKPOINT_REF_PREFIX}/{thread_id}/");
    let _lock = runner.lock_repo(repo_path).await;
    let listing = match git_ok(
        runner,
        repo_path,
        &[
            "--no-optional-locks",
            "for-each-ref",
            "--format=%(refname)",
            prefix.as_str(),
        ],
        None,
        &[],
        true,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let listing = lossy(&listing);
    let refs: Vec<&str> = listing
        .lines()
        .map(str::trim)
        .filter(|name| name.starts_with(&prefix))
        .collect();
    if refs.is_empty() {
        return Ok(0);
    }
    let mut commands = String::new();
    for name in &refs {
        commands.push_str("delete ");
        commands.push_str(name);
        commands.push('\n');
    }
    match git_ok(
        runner,
        repo_path,
        &["update-ref", "--stdin"],
        Some(commands.as_bytes()),
        &[],
        false,
    )
    .await
    {
        Ok(_) => Ok(refs.len()),
        Err(err) => Err(err),
    }
}

/// Removes rollback trash directories (`<trash_root>/<rollback_id>`) whose modification time
/// is more than `max_age_ms` before `now_ms`. Symlinks and plain files are ignored. Returns
/// the number of directories removed; a missing `trash_root` yields 0.
///
/// # Errors
/// `Io` when `trash_root` cannot be read or an expired directory cannot be removed.
pub fn gc_expired_trash(
    trash_root: &Path,
    now_ms: i64,
    max_age_ms: i64,
) -> Result<usize, GitError> {
    let entries = match fs::read_dir(trash_root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => {
            return Err(GitError::Io(format!(
                "read trash root '{}': {err}",
                trash_root.display()
            )));
        }
    };
    let mut removed = 0usize;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => return Err(GitError::Io(format!("read trash entry: {err}"))),
        };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let modified_ms = match modified.duration_since(UNIX_EPOCH) {
            Ok(age) => i64::try_from(age.as_millis()).ok(),
            Err(_) => Some(0),
        };
        let Some(modified_ms) = modified_ms else {
            continue;
        };
        if now_ms.saturating_sub(modified_ms) > max_age_ms {
            if let Err(err) = fs::remove_dir_all(&path) {
                return Err(GitError::Io(format!(
                    "remove expired trash '{}': {err}",
                    path.display()
                )));
            }
            removed = removed.saturating_add(1);
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numstat_with_renames_and_binary_entries() {
        let output = b"3\t1\tsrc/a.rs\0-\t-\timg.png\0\x30\t0\t\0old.txt\0new.txt\0";
        let stats = parse_numstat_z(output);
        assert_eq!(
            stats,
            vec![
                (b"src/a.rs".to_vec(), 3, 1),
                (b"img.png".to_vec(), 0, 0),
                (b"new.txt".to_vec(), 0, 0),
            ]
        );
    }

    #[test]
    fn parses_name_status_and_tolerates_truncated_records() {
        let output = b"M\0a.txt\0R100\0old.txt\0new.txt\0T\0link\0A";
        let entries = parse_name_status_z(output);
        assert_eq!(
            entries,
            vec![
                ("modified", b"a.txt".to_vec()),
                ("renamed", b"new.txt".to_vec()),
                ("type_changed", b"link".to_vec()),
            ]
        );
    }

    #[test]
    fn parses_raw_diff_tree_and_rejects_garbage() {
        let output =
            b":100644 000000 aaaa 0000 D\0gone.txt\0:000000 120000 0000 bbbb A\0new link\0";
        match parse_raw_diff_tree(output) {
            Ok(entries) => {
                assert_eq!(entries.len(), 2);
                assert_eq!(entries.first().map(|e| e.status), Some(b'D'));
                assert_eq!(
                    entries.last().map(|e| e.path.clone()),
                    Some(b"new link".to_vec())
                );
                assert_eq!(
                    entries.last().map(|e| e.mode_b.clone()),
                    Some("120000".to_string())
                );
            }
            Err(err) => panic!("parse failed: {err:?}"),
        }
        assert!(parse_raw_diff_tree(b"garbage\0path\0").is_err());
        assert!(parse_raw_diff_tree(b":100644 100644 aa bb M\0").is_err());
    }

    #[test]
    fn rejects_unsafe_relative_paths() {
        assert!(safe_relative_path(b"../escape").is_err());
        assert!(safe_relative_path(b"/abs").is_err());
        assert!(safe_relative_path(b"a/../../b").is_err());
        assert!(safe_relative_path(b"a/b.txt").is_ok());
        assert!(safe_relative_path(b"--upload-pack=evil").is_ok());
    }

    #[test]
    fn computes_ancestor_prefixes() {
        assert_eq!(
            ancestor_prefixes(b"a/b/c"),
            vec![b"a".as_slice(), b"a/b".as_slice()]
        );
        assert!(ancestor_prefixes(b"file").is_empty());
        assert!(is_ignore_rule_file(b"sub/.gitignore"));
        assert!(is_ignore_rule_file(b".gitattributes"));
        assert!(!is_ignore_rule_file(b"x.gitignore"));
    }
}
