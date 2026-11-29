//! Read-only pull request status for the current branch via `gh pr view`, with a per-branch
//! cache (60 s TTL, 5 s cooldown for forced refreshes). Missing `gh`, missing auth, non-GitHub
//! remotes and branches without a PR all resolve to `Ok(None)`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::process::Command;

use crate::GitError;
use crate::runner::{DEFAULT_GIT_READ_TIMEOUT, GitRunner};

/// How long a cached PR lookup (including "no PR") is served.
pub const PR_STATUS_TTL: Duration = Duration::from_secs(60);
/// Minimum age of a cached entry before a forced refresh actually re-runs `gh`.
pub const PR_FORCE_REFRESH_COOLDOWN: Duration = Duration::from_secs(5);
/// `gh pr view` is killed (whole process group) after this long.
pub const GH_TIMEOUT: Duration = Duration::from_secs(10);

const GH_PR_FIELDS: &str = "number,title,url,baseRefName,headRefName,state,isDraft,updatedAt";

/// Pull request associated with the current branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitPullRequestInfo {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub base_ref: String,
    pub head_ref: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub is_draft: bool,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone)]
struct CachedPrEntry {
    value: Option<GitPullRequestInfo>,
    fetched_at: Instant,
}

fn normalize_cwd(cwd: &Path) -> PathBuf {
    match dunce::canonicalize(cwd) {
        Ok(p) => p,
        Err(_) => cwd.to_path_buf(),
    }
}

/// PR lookups keyed by `(canonical cwd, branch)`.
#[derive(Debug, Default)]
pub struct PrStatusCache {
    entries: Mutex<HashMap<(PathBuf, String), CachedPrEntry>>,
}

impl PrStatusCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the cached value when still fresh at `now`: younger than `PR_STATUS_TTL`, or
    /// younger than `PR_FORCE_REFRESH_COOLDOWN` when `force_refresh`. The outer `None` means
    /// "not cached / stale"; `Some(None)` is a cached "no PR".
    pub fn lookup_at(
        &self,
        cwd: &Path,
        branch: &str,
        force_refresh: bool,
        now: Instant,
    ) -> Option<Option<GitPullRequestInfo>> {
        let key = (normalize_cwd(cwd), branch.to_string());
        let guard = self.entries.lock();
        let Some(entry) = guard.get(&key) else {
            return None;
        };
        let max_age = if force_refresh {
            PR_FORCE_REFRESH_COOLDOWN
        } else {
            PR_STATUS_TTL
        };
        if now.saturating_duration_since(entry.fetched_at) < max_age {
            Some(entry.value.clone())
        } else {
            None
        }
    }

    /// Records `value` for `(cwd, branch)` as fetched at `fetched_at`.
    pub fn store_at(
        &self,
        cwd: &Path,
        branch: &str,
        value: Option<GitPullRequestInfo>,
        fetched_at: Instant,
    ) {
        let key = (normalize_cwd(cwd), branch.to_string());
        self.entries
            .lock()
            .insert(key, CachedPrEntry { value, fetched_at });
    }

    /// Drops every cached branch for the repository at `cwd` (e.g. after a push).
    pub fn invalidate_repo(&self, cwd: &Path) {
        let key = normalize_cwd(cwd);
        self.entries.lock().retain(|(path, _), _| *path != key);
    }
}

fn normalize_pr_state(raw: &str) -> Option<&'static str> {
    match raw.to_ascii_uppercase().as_str() {
        "OPEN" => Some("open"),
        "CLOSED" => Some("closed"),
        "MERGED" => Some("merged"),
        _ => None,
    }
}

/// Parses `gh pr view --json number,title,url,baseRefName,headRefName,state,isDraft,updatedAt`
/// output. Returns `None` for malformed JSON, missing required fields, or an unknown state.
pub fn parse_gh_pr_json(stdout: &[u8]) -> Option<GitPullRequestInfo> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(stdout) else {
        return None;
    };
    let Some(obj) = value.as_object() else {
        return None;
    };
    let text = |key: &str| {
        obj.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    let Some(number) = obj.get("number").and_then(serde_json::Value::as_i64) else {
        return None;
    };
    let Some(state) = obj
        .get("state")
        .and_then(serde_json::Value::as_str)
        .and_then(normalize_pr_state)
    else {
        return None;
    };
    let (Some(title), Some(url), Some(base_ref), Some(head_ref)) = (
        text("title"),
        text("url"),
        text("baseRefName"),
        text("headRefName"),
    ) else {
        return None;
    };
    let is_draft = matches!(
        obj.get("isDraft").and_then(serde_json::Value::as_bool),
        Some(true)
    );
    Some(GitPullRequestInfo {
        number,
        title,
        url,
        base_ref,
        head_ref,
        state: state.to_string(),
        is_draft,
        updated_at: text("updatedAt").filter(|s| !s.is_empty()),
    })
}

/// Runs a read-only Git query; `None` on a non-zero exit or empty output.
async fn git_query(
    runner: &GitRunner,
    cwd: &Path,
    args: &[&str],
) -> Result<Option<String>, GitError> {
    match runner
        .run_raw_unlocked(cwd, args, None, &[], true, DEFAULT_GIT_READ_TIMEOUT)
        .await
    {
        Ok(out) if out.success() => {
            let text = String::from_utf8_lossy(out.stdout.trim_ascii()).into_owned();
            Ok(if text.is_empty() { None } else { Some(text) })
        }
        Ok(_) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Runs `gh pr view` in its own process group with the provided environment only.
async fn run_gh_pr_view(
    cwd: &Path,
    env_map: &HashMap<String, String>,
) -> Result<Option<GitPullRequestInfo>, GitError> {
    let mut cmd = Command::new("gh");
    cmd.args(["pr", "view", "--json", GH_PR_FIELDS])
        .current_dir(cwd)
        .env_clear()
        .envs(env_map)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let child = match cmd.spawn() {
        Ok(child) => child,
        // `gh` missing or not executable: PR status is simply unavailable.
        Err(_) => return Ok(None),
    };
    let pid = child.id();
    match tokio::time::timeout(GH_TIMEOUT, child.wait_with_output()).await {
        // Non-zero covers "no PR for this branch", unauthenticated `gh`, and non-GitHub remotes.
        Ok(Ok(output)) if output.status.success() => Ok(parse_gh_pr_json(&output.stdout)),
        Ok(Ok(_)) => Ok(None),
        Ok(Err(err)) => Err(GitError::Io(format!("wait for gh: {err}"))),
        Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = pid
                && let Ok(raw_pid) = i32::try_from(pid)
            {
                let _ = nix::sys::signal::killpg(
                    nix::unistd::Pid::from_raw(raw_pid),
                    nix::sys::signal::Signal::SIGKILL,
                );
            }
            #[cfg(not(unix))]
            let _ = pid;
            Err(GitError::Timeout(format!(
                "gh pr view timed out after {}ms",
                GH_TIMEOUT.as_millis()
            )))
        }
    }
}

/// Returns the pull request for the branch checked out at `cwd`.
///
/// Returns `Ok(None)` without running `gh` for non-repositories, detached `HEAD`, and branches
/// without an upstream. Results (including "no PR") are cached per branch for
/// `PR_STATUS_TTL`; `force_refresh` bypasses the cache only once an entry is older than
/// `PR_FORCE_REFRESH_COOLDOWN`. `env_map` is the complete environment for `gh` (it must
/// carry `PATH` and any auth variables).
///
/// # Errors
/// `Io` when Git cannot be spawned or `gh` cannot be awaited; `Timeout` when `gh` exceeds
/// `GH_TIMEOUT`.
pub async fn fetch_pr_status(
    runner: &GitRunner,
    cache: &PrStatusCache,
    cwd: &Path,
    env_map: &HashMap<String, String>,
    force_refresh: bool,
) -> Result<Option<GitPullRequestInfo>, GitError> {
    let canonical_cwd = normalize_cwd(cwd);
    let branch = match git_query(
        runner,
        &canonical_cwd,
        &["--no-optional-locks", "rev-parse", "--abbrev-ref", "HEAD"],
    )
    .await
    {
        Ok(Some(branch)) if branch != "HEAD" => branch,
        Ok(_) => return Ok(None),
        Err(err) => return Err(err),
    };
    match git_query(
        runner,
        &canonical_cwd,
        &[
            "--no-optional-locks",
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{u}",
        ],
    )
    .await
    {
        Ok(Some(_)) => {}
        // Unpushed branch: there cannot be a PR for it yet.
        Ok(None) => return Ok(None),
        Err(err) => return Err(err),
    }
    if let Some(cached) = cache.lookup_at(&canonical_cwd, &branch, force_refresh, Instant::now()) {
        return Ok(cached);
    }
    match run_gh_pr_view(&canonical_cwd, env_map).await {
        Ok(value) => {
            cache.store_at(&canonical_cwd, &branch, value.clone(), Instant::now());
            Ok(value)
        }
        Err(err) => Err(err),
    }
}
