//! Read-only pull request status for the current branch via `gh pr view`, with a per-branch
//! cache (60 s TTL, 5 s cooldown for forced refreshes). Missing `gh`, missing auth, non-GitHub
//! remotes and branches without a PR all resolve to `Ok(None)`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::GitError;
use crate::runner::{DEFAULT_GIT_READ_TIMEOUT, DEFAULT_GIT_WRITE_TIMEOUT, GitRunner};

/// How long a cached PR lookup (including "no PR") is served.
pub const PR_STATUS_TTL: Duration = Duration::from_secs(60);
/// Minimum age of a cached entry before a forced refresh actually re-runs `gh`.
pub const PR_FORCE_REFRESH_COOLDOWN: Duration = Duration::from_secs(5);
/// Maximum cached `(cwd, branch)` entries retained in [`PrStatusCache`].
pub const MAX_PR_CACHE_ENTRIES: usize = 256;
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

/// PR lookups keyed by `(canonical cwd, branch)`, bounded by TTL and entry cap.
#[derive(Debug)]
pub struct PrStatusCache {
    entries: Mutex<HashMap<(PathBuf, String), CachedPrEntry>>,
    max_entries: usize,
}

impl Default for PrStatusCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PrStatusCache {
    pub fn new() -> Self {
        Self::with_max_entries(MAX_PR_CACHE_ENTRIES)
    }

    /// Creates a cache capped at `max_entries` (clamped to at least 1).
    pub fn with_max_entries(max_entries: usize) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            max_entries: max_entries.max(1),
        }
    }

    /// Returns the number of currently stored cache entries.
    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }

    /// Returns whether the cache currently holds no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.lock().is_empty()
    }

    /// Removes all entries whose age at `now` is at least `PR_STATUS_TTL`.
    /// Returns the number of pruned entries.
    pub fn prune_expired_at(&self, now: Instant) -> usize {
        let mut guard = self.entries.lock();
        let before = guard.len();
        guard.retain(|_, entry| now.saturating_duration_since(entry.fetched_at) < PR_STATUS_TTL);
        before.saturating_sub(guard.len())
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

    /// Records `value` for `(cwd, branch)` as fetched at `fetched_at`, evicts entries older
    /// than `PR_STATUS_TTL` (`lookup_at` never serves them), and evicts the oldest entries
    /// while the cache exceeds its capacity cap.
    pub fn store_at(
        &self,
        cwd: &Path,
        branch: &str,
        value: Option<GitPullRequestInfo>,
        fetched_at: Instant,
    ) {
        let key = (normalize_cwd(cwd), branch.to_string());
        let mut guard = self.entries.lock();
        guard.retain(|_, entry| {
            fetched_at.saturating_duration_since(entry.fetched_at) < PR_STATUS_TTL
        });
        guard.insert(key, CachedPrEntry { value, fetched_at });
        while guard.len() > self.max_entries {
            let oldest_key = guard
                .iter()
                .min_by_key(|(_, entry)| entry.fetched_at)
                .map(|(k, _)| k.clone());
            match oldest_key {
                Some(evict) => {
                    guard.remove(&evict);
                }
                None => break,
            }
        }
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

/// What a finished `gh` invocation printed.
pub(crate) struct GhOutput {
    pub(crate) success: bool,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

impl GhOutput {
    /// `gh`'s own error text (stderr, else stdout), trimmed, for messages shown to the user.
    pub(crate) fn error_text(&self) -> String {
        let stderr = String::from_utf8_lossy(self.stderr.trim_ascii()).into_owned();
        if stderr.is_empty() {
            String::from_utf8_lossy(self.stdout.trim_ascii()).into_owned()
        } else {
            stderr
        }
    }
}

/// Runs `gh` with `args` in its own process group, with the provided environment only and
/// prompts disabled. `stdin_text` is written to its stdin when given (for `--body-file -`).
///
/// # Errors
/// `NotFound` when `gh` cannot be spawned; `Io` when it cannot be awaited or fed; `Timeout`
/// (after killing the process group) when it runs longer than `timeout`.
pub(crate) async fn run_gh(
    cwd: &Path,
    env_map: &HashMap<String, String>,
    args: &[&str],
    stdin_text: Option<&str>,
    timeout: Duration,
) -> Result<GhOutput, GitError> {
    let mut cmd = Command::new("gh");
    crate::runner::hide_console_window(&mut cmd);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env_map)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if stdin_text.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return Err(GitError::NotFound(format!(
                "GitHub CLI (gh) could not be started: {err}. Install it and run `gh auth login`."
            )));
        }
    };
    if let Some(text) = stdin_text {
        let Some(mut stdin) = child.stdin.take() else {
            return Err(GitError::Io("gh stdin was not available".to_string()));
        };
        if let Err(err) = stdin.write_all(text.as_bytes()).await {
            return Err(GitError::Io(format!("write gh stdin: {err}")));
        }
        // Dropping stdin closes it so `gh` sees the end of the body.
        drop(stdin);
    }
    let pid = child.id();
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(GhOutput {
            success: output.status.success(),
            stdout: output.stdout,
            stderr: output.stderr,
        }),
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
            #[cfg(windows)]
            if let Some(pid) = pid {
                crate::runner::kill_windows_process_tree(pid).await;
            }
            #[cfg(not(any(unix, windows)))]
            let _ = pid;
            Err(GitError::Timeout(format!(
                "gh {} timed out after {}ms",
                args.iter().take(2).copied().collect::<Vec<_>>().join(" "),
                timeout.as_millis()
            )))
        }
    }
}

/// Runs `gh pr view` for the checked-out branch. A missing `gh` and every non-zero exit ("no PR
/// for this branch", unauthenticated `gh`, non-GitHub remotes) mean "no PR".
async fn run_gh_pr_view(
    cwd: &Path,
    env_map: &HashMap<String, String>,
) -> Result<Option<GitPullRequestInfo>, GitError> {
    match run_gh(
        cwd,
        env_map,
        &["pr", "view", "--json", GH_PR_FIELDS],
        None,
        GH_TIMEOUT,
    )
    .await
    {
        Ok(output) if output.success => Ok(parse_gh_pr_json(&output.stdout)),
        Ok(_) | Err(GitError::NotFound(_)) => Ok(None),
        Err(err) => Err(err),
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

/// `gh pr create` pushes nothing itself but talks to the network, so it gets more time than a
/// status lookup.
pub const GH_WRITE_TIMEOUT: Duration = Duration::from_secs(60);

/// Largest PR number accepted in a reference; GitHub numbers are far smaller.
const MAX_PULL_REQUEST_NUMBER: u64 = 1_000_000_000;

/// Reads a user-typed pull request reference into the argument passed to `gh`: `12` and `#12`
/// become `12`; `https://<host>/<owner>/<repo>/pull/12` (optionally followed by `/files`, a
/// query or a fragment) becomes the URL without its suffix. Anything else is `None`, so no
/// option-like or shell-like text ever reaches `gh`.
pub fn parse_pull_request_reference(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let digits = match trimmed.strip_prefix('#') {
        Some(rest) => rest,
        None => trimmed,
    };
    if let Some(number) = parse_pull_request_number(digits) {
        return Some(number.to_string());
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return None;
    };
    let path_end = match rest.find(['?', '#']) {
        Some(index) => index,
        None => rest.len(),
    };
    let Some(without_query) = rest.get(..path_end) else {
        return None;
    };
    let mut segments = without_query.split('/');
    let (Some(host), Some(owner), Some(repo), Some(pull), Some(number_text)) = (
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
    ) else {
        return None;
    };
    let Some(number) = parse_pull_request_number(number_text) else {
        return None;
    };
    let is_safe_segment = |segment: &str| {
        !segment.is_empty()
            && !segment.starts_with('.')
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if pull != "pull" || ![host, owner, repo].iter().all(|s| is_safe_segment(s)) {
        return None;
    }
    // Only a viewer tab (`/files`, `/commits`, ...) may follow the number.
    let tail: Vec<&str> = segments.filter(|s| !s.is_empty()).collect();
    if tail.len() > 1 || !tail.iter().all(|s| is_safe_segment(s)) {
        return None;
    }
    Some(format!("https://{host}/{owner}/{repo}/pull/{number}"))
}

fn parse_pull_request_number(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 10 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match text.parse::<u64>() {
        Ok(number) if number > 0 && number <= MAX_PULL_REQUEST_NUMBER => Some(number),
        _ => None,
    }
}

pub(crate) fn to_gh_env(base_env: &BTreeMap<String, String>) -> HashMap<String, String> {
    base_env
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// Looks up the pull request `reference` names (see [`parse_pull_request_reference`]).
///
/// # Errors
/// `InvalidInput` for a reference that is not a PR number or PR URL; `NotFound` when `gh` is
/// missing; `CommandFailed` with `gh`'s message when the lookup fails (no such PR, not signed
/// in, not a GitHub repository); `Timeout` when `gh` hangs.
pub async fn resolve_pull_request(
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    reference: &str,
) -> Result<GitPullRequestInfo, GitError> {
    let Some(argument) = parse_pull_request_reference(reference) else {
        return Err(GitError::InvalidInput(format!(
            "'{}' is not a pull request number or URL",
            reference.trim()
        )));
    };
    let env_map = to_gh_env(base_env);
    let output = match run_gh(
        cwd,
        &env_map,
        &["pr", "view", &argument, "--json", GH_PR_FIELDS],
        None,
        GH_TIMEOUT,
    )
    .await
    {
        Ok(output) => output,
        Err(err) => return Err(err),
    };
    if !output.success {
        return Err(GitError::CommandFailed(output.error_text()));
    }
    match parse_gh_pr_json(&output.stdout) {
        Some(info) => Ok(info),
        None => Err(GitError::CommandFailed(
            "gh returned pull request details KingsCode could not read".to_string(),
        )),
    }
}

/// Title and body for a new pull request; both `None` lets `gh` fill them from the commits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestDraft {
    pub base_branch: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
}

/// A pull request `create_pull_request` opened, or the open one the branch already had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedPullRequest {
    pub info: GitPullRequestInfo,
    pub already_existed: bool,
}

/// The current branch and the base a pull request for it would target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestBranches {
    pub head_branch: String,
    pub base_branch: String,
}

/// Reads the branch checked out at `cwd` and the base a pull request should target:
/// `requested_base` when given, else the repository's default branch.
///
/// # Errors
/// `InvalidInput` for a detached `HEAD`, an unknown default branch, or when the current branch
/// is the base itself; Git spawn errors otherwise.
pub async fn pull_request_branches(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    requested_base: Option<&str>,
) -> Result<PullRequestBranches, GitError> {
    let root = match runner.repo_root(cwd, base_env).await {
        Ok(root) => root,
        Err(err) => return Err(err),
    };
    let head_branch = match git_query(runner, &root, &["branch", "--show-current"]).await {
        Ok(Some(branch)) => branch,
        Ok(None) => {
            return Err(GitError::InvalidInput(
                "Check out a branch before opening a pull request (HEAD is detached).".to_string(),
            ));
        }
        Err(err) => return Err(err),
    };
    let base_branch = match requested_base.map(str::trim).filter(|b| !b.is_empty()) {
        Some(base) => match runner.validate_branch_name(&root, base_env, base).await {
            Ok(base) => base,
            Err(err) => return Err(err),
        },
        None => match crate::diff::detect_default_branch(runner, &root, base_env).await {
            Some(base) => base,
            None => {
                return Err(GitError::InvalidInput(
                    "Could not tell which branch the pull request should target.".to_string(),
                ));
            }
        },
    };
    if head_branch == base_branch {
        return Err(GitError::InvalidInput(format!(
            "'{head_branch}' is the base branch. Create a feature branch first."
        )));
    }
    Ok(PullRequestBranches {
        head_branch,
        base_branch,
    })
}

/// Opens a pull request from `branches.head_branch` into `branches.base_branch` with `gh pr
/// create`, or returns the open pull request the branch already has. The branch must already
/// be pushed. The body travels on stdin (`--body-file -`), never through argv or a shell.
/// Drops the cached PR status for the repository so the status bar shows the new PR at once.
///
/// # Errors
/// `NotFound` when `gh` is missing; `CommandFailed` with `gh`'s message when creation fails
/// (for example not signed in); `Timeout` when `gh` hangs.
pub async fn create_pull_request(
    cache: &PrStatusCache,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    branches: &PullRequestBranches,
    draft: &PullRequestDraft,
) -> Result<CreatedPullRequest, GitError> {
    let canonical_cwd = normalize_cwd(cwd);
    let env_map = to_gh_env(base_env);
    match run_gh_pr_view(&canonical_cwd, &env_map).await {
        Ok(Some(existing)) if existing.state == "open" => {
            return Ok(CreatedPullRequest {
                info: existing,
                already_existed: true,
            });
        }
        Ok(_) => {}
        Err(err) => return Err(err),
    }
    let title = draft
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let mut args: Vec<&str> = vec![
        "pr",
        "create",
        "--base",
        &branches.base_branch,
        "--head",
        &branches.head_branch,
    ];
    let body_text = match title {
        Some(title) => {
            args.extend(["--title", title, "--body-file", "-"]);
            Some(match draft.body.as_deref() {
                Some(body) => body,
                None => "",
            })
        }
        None => {
            args.push("--fill");
            None
        }
    };
    let output = match run_gh(&canonical_cwd, &env_map, &args, body_text, GH_WRITE_TIMEOUT).await {
        Ok(output) => output,
        Err(err) => return Err(err),
    };
    cache.invalidate_repo(&canonical_cwd);
    if !output.success {
        return Err(GitError::CommandFailed(output.error_text()));
    }
    match run_gh_pr_view(&canonical_cwd, &env_map).await {
        Ok(Some(info)) => Ok(CreatedPullRequest {
            info,
            already_existed: false,
        }),
        Ok(None) => Err(GitError::CommandFailed(format!(
            "gh created the pull request but KingsCode could not read it back: {}",
            String::from_utf8_lossy(output.stdout.trim_ascii())
        ))),
        Err(err) => Err(err),
    }
}

/// The commit log and diff stat of `base...HEAD`, for writing a pull request description.
/// Compares against `origin/<base>` when that ref exists, since the local base may be stale.
/// Either part is empty when Git cannot produce it; this never fails.
pub async fn pull_request_change_summary(
    runner: &GitRunner,
    cwd: &Path,
    branches: &PullRequestBranches,
) -> (String, String) {
    let remote_base = format!("origin/{}", branches.base_branch);
    let base = match git_query(
        runner,
        cwd,
        &["rev-parse", "--verify", "--quiet", &remote_base],
    )
    .await
    {
        Ok(Some(_)) => remote_base,
        _ => branches.base_branch.clone(),
    };
    let range = format!("{base}...HEAD");
    let commit_log = match git_query(
        runner,
        cwd,
        &["log", "--no-merges", "--format=- %s%n%b", &range, "--"],
    )
    .await
    {
        Ok(Some(text)) => text,
        _ => String::new(),
    };
    let diff_stat = match git_query(runner, cwd, &["diff", "--stat", &range, "--"]).await {
        Ok(Some(text)) => text,
        _ => String::new(),
    };
    (commit_log, diff_stat)
}

/// The local branch holding a pull request's head after [`fetch_pull_request_branch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestBranch {
    pub branch: String,
    /// False when the branch already existed with other commits and was left untouched.
    pub is_on_pull_request_head: bool,
}

/// Fetches pull request `number`'s head from `origin` (`refs/pull/<n>/head`, which GitHub
/// keeps on the base repository, so pull requests from forks work too) into the local branch
/// `pr/<n>`. An existing `pr/<n>` is fast-forwarded when it is behind and not checked out, and
/// otherwise left alone (`is_on_pull_request_head` false) so no local work is lost.
///
/// # Errors
/// `CommandFailed` when the fetch fails (no `origin`, network, or no such pull request).
pub async fn fetch_pull_request_branch(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    number: i64,
) -> Result<PullRequestBranch, GitError> {
    let root = match runner.repo_root(cwd, base_env).await {
        Ok(root) => root,
        Err(err) => return Err(err),
    };
    let branch = format!("pr/{number}");
    let pull_ref = format!("refs/pull/{number}/head");
    if let Err(err) = runner
        .run_ok(
            &root,
            base_env,
            &["fetch", "--quiet", "origin", &pull_ref],
            false,
            GH_WRITE_TIMEOUT,
        )
        .await
    {
        return Err(err);
    }
    let head_sha = match git_query(
        runner,
        &root,
        &["rev-parse", "--verify", "FETCH_HEAD^{commit}"],
    )
    .await
    {
        Ok(Some(sha)) => sha,
        Ok(None) => {
            return Err(GitError::CommandFailed(format!(
                "fetching {pull_ref} returned no commit"
            )));
        }
        Err(err) => return Err(err),
    };
    let local_ref = format!("refs/heads/{branch}");
    let local_sha = match git_query(
        runner,
        &root,
        &["rev-parse", "--verify", "--quiet", &local_ref],
    )
    .await
    {
        Ok(sha) => sha,
        Err(err) => return Err(err),
    };
    match local_sha {
        None => {
            if let Err(err) = runner
                .run_ok(
                    &root,
                    base_env,
                    &["branch", "--end-of-options", &branch, &head_sha],
                    false,
                    DEFAULT_GIT_READ_TIMEOUT,
                )
                .await
            {
                return Err(err);
            }
            Ok(PullRequestBranch {
                branch,
                is_on_pull_request_head: true,
            })
        }
        Some(local) if local == head_sha => Ok(PullRequestBranch {
            branch,
            is_on_pull_request_head: true,
        }),
        Some(local) => {
            let is_behind = runner
                .run(
                    &root,
                    base_env,
                    &["merge-base", "--is-ancestor", &local, &head_sha],
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    None,
                )
                .await
                .is_ok_and(|o| o.success);
            // `branch -f` refuses a branch checked out in any worktree, which keeps that
            // checkout's files and the branch in step; such a branch is reported as off-head.
            let fast_forwarded = is_behind
                && runner
                    .run(
                        &root,
                        base_env,
                        &["branch", "-f", "--end-of-options", &branch, &head_sha],
                        false,
                        DEFAULT_GIT_READ_TIMEOUT,
                        None,
                    )
                    .await
                    .is_ok_and(|o| o.success);
            Ok(PullRequestBranch {
                branch,
                is_on_pull_request_head: fast_forwarded,
            })
        }
    }
}

/// Switches the repository at `cwd` to `branch`, refusing when tracked files have uncommitted
/// changes so a checkout never mixes local edits into the pull request.
///
/// # Errors
/// `InvalidInput` when the working tree has tracked changes; `CommandFailed` when the switch
/// fails.
pub async fn switch_to_clean_branch(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    branch: &str,
) -> Result<(), GitError> {
    let root = match runner.repo_root(cwd, base_env).await {
        Ok(root) => root,
        Err(err) => return Err(err),
    };
    match git_query(
        runner,
        &root,
        &["status", "--porcelain", "--untracked-files=no"],
    )
    .await
    {
        Ok(None) => {}
        Ok(Some(_)) => {
            return Err(GitError::InvalidInput(
                "Commit or stash your changes before checking out the pull request here, or check it out in a new worktree.".to_string(),
            ));
        }
        Err(err) => return Err(err),
    }
    match runner
        .run_ok(
            &root,
            base_env,
            &["switch", "--end-of-options", branch],
            false,
            DEFAULT_GIT_WRITE_TIMEOUT,
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_cache_store_evicts_entries_past_ttl() {
        let cache = PrStatusCache::new();
        let cwd = Path::new("/nonexistent/kingscode-pr-cache");
        let start = Instant::now();
        cache.store_at(cwd, "old", None, start);
        cache.store_at(cwd, "recent", None, start + PR_STATUS_TTL / 2);
        assert_eq!(cache.len(), 2);

        let later = start + PR_STATUS_TTL + Duration::from_secs(1);
        cache.store_at(cwd, "new", None, later);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.lookup_at(cwd, "old", false, later), None);
        assert_eq!(cache.lookup_at(cwd, "recent", false, later), Some(None));
        assert_eq!(cache.lookup_at(cwd, "new", false, later), Some(None));
    }

    #[test]
    fn parses_numbers_and_github_urls() {
        assert_eq!(parse_pull_request_reference("12"), Some("12".to_string()));
        assert_eq!(
            parse_pull_request_reference(" #12 "),
            Some("12".to_string())
        );
        assert_eq!(
            parse_pull_request_reference("https://github.com/o/r/pull/12"),
            Some("https://github.com/o/r/pull/12".to_string())
        );
        assert_eq!(
            parse_pull_request_reference("https://github.com/o/r.js/pull/12/files?w=1#diff"),
            Some("https://github.com/o/r.js/pull/12".to_string())
        );
    }

    #[test]
    fn rejects_option_and_shell_like_references() {
        for raw in [
            "",
            "-x",
            "0",
            "12;rm -rf /",
            "#-1",
            "12abc",
            "http://github.com/o/r/pull/12",
            "https://github.com/o/r/issues/12",
            "https://github.com/o/r/pull/12/files/extra",
            "https://github.com/../r/pull/12",
            "https://github.com/o/r/pull/-1",
            "https://github.com/o/r/pull/12 --web",
        ] {
            assert_eq!(parse_pull_request_reference(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn pr_status_cache_prunes_expired_and_enforces_size_cap() {
        let cache = PrStatusCache::with_max_entries(2);
        let t0 = Instant::now();
        let repo = Path::new("/tmp/repo-pr-cache-test");

        cache.store_at(repo, "b1", None, t0);
        cache.store_at(repo, "b2", None, t0 + Duration::from_secs(5));
        assert_eq!(cache.len(), 2);

        // Storing a 3rd entry evicts the oldest (`b1`).
        cache.store_at(repo, "b3", None, t0 + Duration::from_secs(10));
        assert_eq!(cache.len(), 2);
        assert_eq!(
            cache.lookup_at(repo, "b1", false, t0 + Duration::from_secs(10)),
            None
        );
        assert_eq!(
            cache.lookup_at(repo, "b2", false, t0 + Duration::from_secs(10)),
            Some(None)
        );
        assert_eq!(
            cache.lookup_at(repo, "b3", false, t0 + Duration::from_secs(10)),
            Some(None)
        );

        // After TTL passes, prune_expired_at drops expired entries and store_at sweeps stale ones.
        let after_b2_ttl = t0 + Duration::from_secs(5) + PR_STATUS_TTL;
        assert_eq!(cache.lookup_at(repo, "b2", false, after_b2_ttl), None);
        assert_eq!(cache.prune_expired_at(after_b2_ttl), 1);
        assert_eq!(cache.len(), 1);
        let after_all = t0 + Duration::from_secs(10) + PR_STATUS_TTL;
        cache.store_at(repo, "b4", None, after_all);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.lookup_at(repo, "b3", false, after_all), None);
        assert_eq!(cache.lookup_at(repo, "b4", false, after_all), Some(None));
    }
}
