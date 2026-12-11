//! Git status, ref listing, branch/commit/working-tree diffs, hunk staging,
//! file discarding, and commit/push actions.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::GitError;
use crate::checkpoint::{
    TempIndexFile, command_failed, git_ok, resolve_repo_context, trimmed_text,
};
use crate::runner::{
    BranchStats, DEFAULT_GIT_READ_TIMEOUT, DEFAULT_GIT_WRITE_TIMEOUT, GitRunner,
    trim_incomplete_utf8_tail,
};
use crate::workspace_fs::{MAX_READ_FILE_BYTES, write_file};

const MAX_DIFF_PATCH_BYTES: usize = 4 * 1024 * 1024;
const MAX_UNTRACKED_DIFF_FILE_BYTES: usize = 512 * 1024;

/// Controls how [`status_with_options`] computes repository status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusOptions {
    /// Maximum number of untracked files for which [`status_with_options`] reads file bodies to
    /// count added lines (`None` = unlimited, `Some(0)` = never read untracked file bodies).
    pub max_untracked_line_count_files: Option<usize>,
}

impl StatusOptions {
    /// Full status including line counts for untracked files.
    pub const FULL: Self = Self {
        max_untracked_line_count_files: None,
    };

    /// Lightweight status that reports untracked file paths without reading their contents.
    pub const LIGHTWEIGHT: Self = Self {
        max_untracked_line_count_files: Some(0),
    };

    /// Watcher refresh status that counts untracked lines when at most 32 untracked files exist.
    pub const WATCHED: Self = Self {
        max_untracked_line_count_files: Some(32),
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingTreeFileStat {
    pub path: String,
    pub insertions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStatusSummary {
    pub is_repo: bool,
    pub has_primary_remote: bool,
    pub is_default_ref: bool,
    pub ref_name: Option<String>,
    pub has_working_tree_changes: bool,
    pub root_path: Option<String>,
    pub files: Vec<WorkingTreeFileStat>,
    pub insertions: u32,
    pub deletions: u32,
    pub default_base_ref: Option<String>,
    pub branch_insertions: u32,
    pub branch_deletions: u32,
    pub has_upstream: bool,
    pub ahead_count: u32,
    pub behind_count: u32,
    pub ahead_of_default_count: u32,
    pub refs_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRefItem {
    pub name: String,
    pub is_remote: bool,
    pub remote_name: Option<String>,
    pub upstream_ref: Option<String>,
    pub current: bool,
    pub is_default: bool,
    pub worktree_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRefsList {
    pub is_at_repository_root: bool,
    pub refs: Vec<GitRefItem>,
    pub is_repo: bool,
    pub has_primary_remote: bool,
    pub next_cursor: Option<u32>,
    pub total_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFileStatItem {
    pub path: String,
    pub previous_path: Option<String>,
    pub change_type: String,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffSourceItem {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub commit_subject: Option<String>,
    pub base_ref: Option<String>,
    pub head_ref: Option<String>,
    pub merge_base: Option<String>,
    pub diff: String,
    pub diff_hash: String,
    pub truncated: bool,
    pub patches_deferred: bool,
    pub files: Vec<DiffFileStatItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchCommitItem {
    pub sha: String,
    pub subject: String,
    pub committed_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFileContents {
    pub old_contents: String,
    pub new_contents: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackedActionOutcome {
    pub branch_created: Option<String>,
    pub commit_sha: Option<String>,
    pub commit_subject: Option<String>,
    pub commit_status: &'static str,
    pub push_status: &'static str,
    pub pushed_branch: Option<String>,
    pub upstream_branch: Option<String>,
    pub set_upstream: bool,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn clamp_u32(val: usize) -> u32 {
    match u32::try_from(val) {
        Ok(n) => n,
        Err(_) => u32::MAX,
    }
}

fn parse_u32(raw: &str) -> u32 {
    match raw.trim().parse::<u32>() {
        Ok(n) => n,
        Err(_) => 0,
    }
}

async fn has_head_commit(
    runner: &GitRunner,
    root: &Path,
    base_env: &BTreeMap<String, String>,
) -> bool {
    runner
        .run(
            root,
            base_env,
            &["rev-parse", "--verify", "--quiet", "HEAD"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
        .is_ok_and(|o| o.success)
}

pub(crate) async fn detect_default_branch(
    runner: &GitRunner,
    root: &Path,
    base_env: &BTreeMap<String, String>,
) -> Option<String> {
    match runner.repo_metadata(root, base_env).await {
        Ok(meta) => meta.default_branch,
        Err(_) => None,
    }
}

fn parse_numstat_z(bytes: &[u8], out: &mut HashMap<String, (u32, u32)>) {
    let parts: Vec<&[u8]> = bytes.split(|b| *b == 0).collect();
    let mut idx = 0usize;
    while let Some(rec) = parts.get(idx) {
        idx += 1;
        if rec.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(rec);
        let mut tabs = line.splitn(3, '\t');
        let add_s = match tabs.next() {
            Some(s) => s,
            None => continue,
        };
        let del_s = match tabs.next() {
            Some(s) => s,
            None => continue,
        };
        let path_part = match tabs.next() {
            Some(s) => s,
            None => continue,
        };
        let add = parse_u32(add_s);
        let del = parse_u32(del_s);
        // Under -z -M/-C renames/copies have empty path_part followed by two NUL-separated paths.
        let path = if path_part.is_empty() {
            let _old_path = parts.get(idx);
            idx += 1;
            let Some(new_bytes) = parts.get(idx) else {
                continue;
            };
            idx += 1;
            String::from_utf8_lossy(new_bytes).into_owned()
        } else {
            path_part.to_string()
        };
        if !path.is_empty() {
            let entry = out.entry(path).or_insert((0, 0));
            entry.0 = entry.0.saturating_add(add);
            entry.1 = entry.1.saturating_add(del);
        }
    }
}

fn count_file_lines_capped(path: &Path) -> Option<u32> {
    let Ok(file) = File::open(path) else {
        return None;
    };
    let Ok(limit) = u64::try_from(MAX_UNTRACKED_DIFF_FILE_BYTES) else {
        return None;
    };
    let mut buf = Vec::new();
    if file.take(limit).read_to_end(&mut buf).is_err() {
        return None;
    }
    if buf.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);
    Some(clamp_u32(text.lines().count()))
}

fn worktree_map(porcelain: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut current_wt: Option<String> = None;
    for line in porcelain.lines() {
        if line.is_empty() {
            current_wt = None;
            continue;
        }
        if let Some(wt) = line.strip_prefix("worktree ") {
            current_wt = Some(wt.trim().to_string());
        } else if let Some(branch_ref) = line.strip_prefix("branch ")
            && let Some(ref wt) = current_wt
            && let Some(short) = branch_ref.trim().strip_prefix("refs/heads/")
        {
            map.insert(short.to_string(), wt.clone());
        }
    }
    map
}

/// Computes local repository status summary (working tree changes, branch stats, ahead/behind),
/// including untracked file line counts.
pub async fn status(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
) -> Result<GitStatusSummary, GitError> {
    status_with_options(runner, cwd, base_env, StatusOptions::FULL).await
}

/// Computes local repository status summary with configurable [`StatusOptions`].
///
/// Uses cached stable repository metadata (`toplevel`, default branch, origin remote) to avoid
/// redundant Git queries, and offloads untracked-file reads to a blocking worker thread when
/// enabled by `options.max_untracked_line_count_files`.
pub async fn status_with_options(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    options: StatusOptions,
) -> Result<GitStatusSummary, GitError> {
    let metadata = match runner.repo_metadata(cwd, base_env).await {
        Ok(meta) => meta,
        Err(GitError::NotARepository(_)) => {
            return Ok(GitStatusSummary {
                is_repo: false,
                has_primary_remote: false,
                is_default_ref: false,
                ref_name: None,
                has_working_tree_changes: false,
                root_path: None,
                files: Vec::new(),
                insertions: 0,
                deletions: 0,
                default_base_ref: None,
                branch_insertions: 0,
                branch_deletions: 0,
                has_upstream: false,
                ahead_count: 0,
                behind_count: 0,
                ahead_of_default_count: 0,
                refs_digest: None,
            });
        }
        Err(err) => return Err(err),
    };
    let root = metadata.toplevel;
    let default_branch = metadata.default_branch;
    let has_primary_remote = metadata.origin_remote_url.is_some();

    let (status_res, show_ref_res) = tokio::join!(
        runner.run_ok(
            &root,
            base_env,
            &["status", "--porcelain=v2", "--branch", "-z"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
        ),
        runner.run(
            &root,
            base_env,
            &["show-ref", "--head"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        ),
    );

    let status_out = match status_res {
        Ok(o) => o,
        Err(err) => return Err(err),
    };

    let mut head_exists_from_status: Option<bool> = None;
    let mut ref_name: Option<String> = None;
    let mut has_upstream = false;
    let mut ahead_count = 0u32;
    let mut behind_count = 0u32;
    let mut changed_paths: Vec<String> = Vec::new();
    let mut untracked_paths: Vec<String> = Vec::new();

    let records: Vec<&[u8]> = status_out.stdout.split(|b| *b == 0).collect();
    let mut idx = 0usize;
    while let Some(rec) = records.get(idx) {
        idx += 1;
        if rec.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(rec);
        if let Some(oid) = line.strip_prefix("# branch.oid ") {
            let trimmed = oid.trim();
            head_exists_from_status = Some(trimmed != "(initial)" && !trimmed.is_empty());
        } else if let Some(head) = line.strip_prefix("# branch.head ") {
            let trimmed = head.trim();
            if trimmed != "(detached)" && !trimmed.is_empty() {
                ref_name = Some(trimmed.to_string());
            }
        } else if line.starts_with("# branch.upstream ") {
            has_upstream = true;
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for tok in ab.split_whitespace() {
                if let Some(a) = tok.strip_prefix('+') {
                    ahead_count = parse_u32(a);
                } else if let Some(b) = tok.strip_prefix('-') {
                    behind_count = parse_u32(b);
                }
            }
        } else if let Some(untracked) = line.strip_prefix("? ") {
            let path = untracked.trim().to_string();
            if !path.is_empty() {
                untracked_paths.push(path);
            }
        } else if line.starts_with("2 ") {
            // Porcelain v2 rename/copy format puts path at end of record, plus extra orig_path record after NUL.
            if let Some(path) = line
                .split('\t')
                .next_back()
                .or_else(|| line.split_whitespace().last())
            {
                let trimmed = path.trim();
                if !trimmed.is_empty() {
                    changed_paths.push(trimmed.to_string());
                }
            }
            idx += 1;
        } else if (line.starts_with("1 ") || line.starts_with("u "))
            && let Some(path) = line.split_whitespace().last()
        {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                changed_paths.push(trimmed.to_string());
            }
        }
    }

    let head_exists = match head_exists_from_status {
        Some(exists) => exists,
        None => has_head_commit(runner, &root, base_env).await,
    };

    let mut stats_map: HashMap<String, (u32, u32)> = HashMap::new();
    if !changed_paths.is_empty() {
        if head_exists {
            if let Ok(numstat) = runner
                .run(
                    &root,
                    base_env,
                    &["diff", "--numstat", "-z", "HEAD"],
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    None,
                )
                .await
                && numstat.success
            {
                parse_numstat_z(&numstat.stdout, &mut stats_map);
            }
        } else {
            if let Ok(numstat) = runner
                .run(
                    &root,
                    base_env,
                    &["diff", "--numstat", "-z", "--cached"],
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    None,
                )
                .await
                && numstat.success
            {
                parse_numstat_z(&numstat.stdout, &mut stats_map);
            }
            if let Ok(numstat) = runner
                .run(
                    &root,
                    base_env,
                    &["diff", "--numstat", "-z"],
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    None,
                )
                .await
                && numstat.success
            {
                parse_numstat_z(&numstat.stdout, &mut stats_map);
            }
        }
    }

    let mut files = Vec::with_capacity(changed_paths.len().saturating_add(untracked_paths.len()));
    let mut total_ins = 0u32;
    let mut total_del = 0u32;

    for path in changed_paths {
        let (ins, del) = match stats_map.get(&path) {
            Some(pair) => *pair,
            None => (0, 0),
        };
        total_ins = total_ins.saturating_add(ins);
        total_del = total_del.saturating_add(del);
        files.push(WorkingTreeFileStat {
            path,
            insertions: ins,
            deletions: del,
        });
    }
    if !untracked_paths.is_empty() {
        let should_count_untracked = match options.max_untracked_line_count_files {
            None => true,
            Some(limit) => limit > 0 && untracked_paths.len() <= limit,
        };
        if should_count_untracked {
            let root_for_blocking = root.clone();
            let paths_for_blocking = untracked_paths;
            let counted = tokio::task::spawn_blocking(move || {
                paths_for_blocking
                    .into_iter()
                    .map(|path| {
                        let ins = match count_file_lines_capped(&root_for_blocking.join(&path)) {
                            Some(lines) => lines,
                            None => 0,
                        };
                        (path, ins)
                    })
                    .collect::<Vec<(String, u32)>>()
            })
            .await;
            if let Ok(entries) = counted {
                for (path, ins) in entries {
                    total_ins = total_ins.saturating_add(ins);
                    files.push(WorkingTreeFileStat {
                        path,
                        insertions: ins,
                        deletions: 0,
                    });
                }
            }
        } else {
            for path in untracked_paths {
                files.push(WorkingTreeFileStat {
                    path,
                    insertions: 0,
                    deletions: 0,
                });
            }
        }
    }

    let has_working_tree_changes = !files.is_empty();
    let is_default_ref = matches!(
        (ref_name.as_deref(), default_branch.as_deref()),
        (Some(cur), Some(def)) if cur == def
    );

    let refs_digest = show_ref_res
        .ok()
        .filter(|o| o.success)
        .map(|o| sha256_hex(&o.stdout));

    let mut branch_insertions = 0u32;
    let mut branch_deletions = 0u32;
    let mut ahead_of_default_count = 0u32;
    let cached_branch_stats = match (default_branch.as_deref(), refs_digest.as_deref()) {
        (Some(def), Some(digest)) => runner.cached_branch_stats(&root, def, digest),
        _ => None,
    };
    if head_exists
        && let Some(ref def) = default_branch
        && ref_name.as_deref() != Some(def.as_str())
        && let Some(stats) = cached_branch_stats
    {
        ahead_of_default_count = stats.ahead_of_default_count;
        branch_insertions = stats.insertions;
        branch_deletions = stats.deletions;
    } else if head_exists
        && let Some(ref def) = default_branch
        && ref_name.as_deref() != Some(def.as_str())
        && let Ok(mb_out) = runner
            .run(
                &root,
                base_env,
                &["merge-base", "HEAD", def],
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
        && mb_out.success
    {
        let mb = mb_out.stdout_lossy().trim().to_string();
        if !mb.is_empty() {
            let range = format!("{mb}..HEAD");
            let rev_list_args = ["rev-list", "--count", range.as_str()];
            let numstat_args = ["diff", "--numstat", "-z", range.as_str()];
            let (cnt_res, br_num_res) = tokio::join!(
                runner.run(
                    &root,
                    base_env,
                    &rev_list_args,
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    None,
                ),
                runner.run(
                    &root,
                    base_env,
                    &numstat_args,
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    None,
                ),
            );
            let mut counted = false;
            let mut diffed = false;
            if let Ok(cnt_out) = cnt_res
                && cnt_out.success
            {
                ahead_of_default_count = parse_u32(&cnt_out.stdout_lossy());
                counted = true;
            }
            if let Ok(br_num) = br_num_res
                && br_num.success
            {
                let mut br_map = HashMap::new();
                parse_numstat_z(&br_num.stdout, &mut br_map);
                for (ins, del) in br_map.values() {
                    branch_insertions = branch_insertions.saturating_add(*ins);
                    branch_deletions = branch_deletions.saturating_add(*del);
                }
                diffed = true;
            }
            // Only complete results are reused; a failed or timed-out command runs again.
            if counted
                && diffed
                && let Some(digest) = refs_digest.as_deref()
            {
                runner.store_branch_stats(
                    &root,
                    def,
                    digest,
                    BranchStats {
                        ahead_of_default_count,
                        insertions: branch_insertions,
                        deletions: branch_deletions,
                    },
                );
            }
        }
    }

    Ok(GitStatusSummary {
        is_repo: true,
        has_primary_remote,
        is_default_ref,
        ref_name,
        has_working_tree_changes,
        root_path: Some(root.to_string_lossy().into_owned()),
        files,
        insertions: total_ins,
        deletions: total_del,
        default_base_ref: default_branch,
        branch_insertions,
        branch_deletions,
        has_upstream,
        ahead_count,
        behind_count,
        ahead_of_default_count,
        refs_digest,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn list_refs(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    query: Option<&str>,
    cursor: Option<u32>,
    include_matching_remote_refs: bool,
    ref_kind: Option<&str>,
    limit: Option<u32>,
) -> Result<GitRefsList, GitError> {
    let metadata = match runner.repo_metadata(cwd, base_env).await {
        Ok(meta) => meta,
        Err(GitError::NotARepository(_)) => {
            return Ok(GitRefsList {
                is_at_repository_root: false,
                refs: Vec::new(),
                is_repo: false,
                has_primary_remote: false,
                next_cursor: None,
                total_count: 0,
            });
        }
        Err(err) => return Err(err),
    };
    let root = metadata.toplevel;
    let default_branch = metadata.default_branch;
    let primary_remote = metadata.origin_remote_url.is_some();
    let cwd_canon = match dunce::canonicalize(cwd) {
        Ok(p) => p,
        Err(_) => cwd.to_path_buf(),
    };

    let (current_res, wt_res, refs_res) = tokio::join!(
        runner.run(
            &root,
            base_env,
            &["branch", "--show-current"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        ),
        runner.run(
            &root,
            base_env,
            &["worktree", "list", "--porcelain"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        ),
        runner.run_ok(
            &root,
            base_env,
            &[
                "for-each-ref",
                "--format=%(refname)%00%(upstream)%00%(symref)",
                "refs/heads",
                "refs/remotes",
            ],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
        ),
    );
    let current = current_res
        .ok()
        .map(|o| o.stdout_lossy().trim().to_string())
        .unwrap_or_exact_empty();
    let wt_porcelain = wt_res.ok().map(|o| worktree_map(&o.stdout_lossy()));
    let wt_by_branch = wt_porcelain.unwrap_or_empty_map();

    let refs_out = match refs_res {
        Ok(o) => o,
        Err(err) => return Err(err),
    };

    let kind_str = match ref_kind {
        Some(k) => k,
        None => "all",
    };
    let allow_remote = kind_str != "local" || include_matching_remote_refs;
    let allow_local = kind_str != "remote";
    let query_lower = match query {
        Some(q) => q.trim().to_ascii_lowercase(),
        None => String::new(),
    };

    let mut refs = Vec::new();
    for line in refs_out.stdout_lossy().lines() {
        let mut fields = line.split('\0');
        let Some(full_name) = fields.next() else {
            continue;
        };
        let upstream = match fields.next() {
            Some(u) => u,
            None => "",
        };
        let symref = match fields.next() {
            Some(s) => s,
            None => "",
        };
        if !symref.is_empty() || full_name.ends_with("/HEAD") {
            continue;
        }
        let (name, is_remote, remote_name) = if let Some(n) = full_name.strip_prefix("refs/heads/")
        {
            if !allow_local {
                continue;
            }
            (n.to_string(), false, None)
        } else if let Some(n) = full_name.strip_prefix("refs/remotes/") {
            if !allow_remote {
                continue;
            }
            let Some((remote, branch)) = n.split_once('/') else {
                continue;
            };
            (format!("{remote}/{branch}"), true, Some(remote.to_string()))
        } else {
            continue;
        };

        if !query_lower.is_empty() && !name.to_ascii_lowercase().contains(&query_lower) {
            continue;
        }
        let current_ref = !is_remote && name == current;
        let is_default = !is_remote && default_branch.as_deref() == Some(name.as_str());
        let upstream_remote = upstream
            .strip_prefix("refs/remotes/")
            .and_then(|s| s.split('/').next())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let worktree_path = if !is_remote {
            wt_by_branch.get(&name).cloned()
        } else {
            None
        };
        refs.push(GitRefItem {
            name,
            is_remote,
            remote_name: if is_remote {
                remote_name
            } else {
                upstream_remote
            },
            upstream_ref: if upstream.is_empty() {
                None
            } else {
                Some(upstream.to_string())
            },
            current: current_ref,
            is_default,
            worktree_path,
        });
    }

    refs.sort_by_key(|a| a.name.to_lowercase());
    let total_count = clamp_u32(refs.len());
    let start = match cursor {
        Some(c) => usize::try_from(c).unwrap_or_max(refs.len()).min(refs.len()),
        None => 0,
    };
    let page_limit = match limit {
        Some(l) => usize::try_from(l.clamp(1, 200)).unwrap_or_max(100),
        None => 100,
    };
    let end = start.saturating_add(page_limit).min(refs.len());
    let next_cursor = if end < refs.len() {
        Some(clamp_u32(end))
    } else {
        None
    };
    let page: Vec<GitRefItem> = refs
        .into_iter()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect();

    Ok(GitRefsList {
        is_at_repository_root: cwd_canon == root,
        refs: page,
        is_repo: true,
        has_primary_remote: primary_remote,
        next_cursor,
        total_count,
    })
}

trait OptStringExt {
    fn unwrap_or_exact_empty(self) -> String;
}
impl OptStringExt for Option<String> {
    fn unwrap_or_exact_empty(self) -> String {
        match self {
            Some(s) => s,
            None => String::new(),
        }
    }
}

trait OptMapExt {
    fn unwrap_or_empty_map(self) -> HashMap<String, String>;
}
impl OptMapExt for Option<HashMap<String, String>> {
    fn unwrap_or_empty_map(self) -> HashMap<String, String> {
        match self {
            Some(m) => m,
            None => HashMap::new(),
        }
    }
}

trait UsizeResExt {
    fn unwrap_or_max(self, fallback: usize) -> usize;
}
impl<E> UsizeResExt for Result<usize, E> {
    fn unwrap_or_max(self, fallback: usize) -> usize {
        match self {
            Ok(v) => v,
            Err(_) => fallback,
        }
    }
}

pub async fn create_ref(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    ref_name: &str,
    switch_ref: bool,
) -> Result<String, GitError> {
    let valid = match runner.validate_branch_name(cwd, base_env, ref_name).await {
        Ok(name) => name,
        Err(err) => return Err(err),
    };
    if switch_ref {
        if let Err(err) = runner
            .run_ok(
                cwd,
                base_env,
                &["checkout", "-b", &valid],
                false,
                DEFAULT_GIT_WRITE_TIMEOUT,
            )
            .await
        {
            return Err(err);
        }
    } else if let Err(err) = runner
        .run_ok(
            cwd,
            base_env,
            &["branch", &valid],
            false,
            DEFAULT_GIT_WRITE_TIMEOUT,
        )
        .await
    {
        return Err(err);
    }
    Ok(valid)
}

pub async fn switch_ref(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    ref_name: &str,
) -> Result<Option<String>, GitError> {
    let valid = match runner.validate_branch_name(cwd, base_env, ref_name).await {
        Ok(name) => name,
        Err(err) => return Err(err),
    };
    if let Err(err) = runner
        .run_ok(
            cwd,
            base_env,
            &["checkout", &valid],
            false,
            DEFAULT_GIT_WRITE_TIMEOUT,
        )
        .await
    {
        return Err(err);
    }
    let cur = runner
        .run(
            cwd,
            base_env,
            &["branch", "--show-current"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
        .ok()
        .map(|o| o.stdout_lossy().trim().to_string())
        .filter(|s| !s.is_empty());
    Ok(cur)
}

pub async fn init_repo(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
) -> Result<(), GitError> {
    match runner
        .run_ok(cwd, base_env, &["init"], false, DEFAULT_GIT_WRITE_TIMEOUT)
        .await
    {
        Ok(_) => Ok(()),
        Err(err) => Err(err),
    }
}

pub async fn pull(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
) -> Result<(String, String, Option<String>), GitError> {
    let branch = runner
        .run(
            cwd,
            base_env,
            &["branch", "--show-current"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
        .ok()
        .map(|o| o.stdout_lossy().trim().to_string())
        .unwrap_or_exact_empty();
    let upstream = runner
        .run(
            cwd,
            base_env,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
        .ok()
        .filter(|o| o.success)
        .map(|o| o.stdout_lossy().trim().to_string())
        .filter(|s| !s.is_empty());
    let out = match runner
        .run_ok(
            cwd,
            base_env,
            &["pull", "--ff-only"],
            false,
            DEFAULT_GIT_WRITE_TIMEOUT,
        )
        .await
    {
        Ok(o) => o,
        Err(err) => return Err(err),
    };
    let text = out.stdout_lossy();
    let status = if text.contains("Already up to date.") {
        "skipped_up_to_date".to_string()
    } else {
        "pulled".to_string()
    };
    let effective_branch = if branch.is_empty() {
        "HEAD".to_string()
    } else {
        branch
    };
    Ok((status, effective_branch, upstream))
}

fn parse_name_status_z(bytes: &[u8]) -> Vec<(String, String, Option<String>)> {
    let parts: Vec<&[u8]> = bytes.split(|b| *b == 0).collect();
    let mut out = Vec::new();
    let mut idx = 0usize;
    while let Some(code_bytes) = parts.get(idx) {
        idx += 1;
        if code_bytes.is_empty() {
            continue;
        }
        let code = String::from_utf8_lossy(code_bytes).into_owned();
        if code.starts_with('R') || code.starts_with('C') {
            let Some(old_b) = parts.get(idx) else {
                break;
            };
            idx += 1;
            let Some(new_b) = parts.get(idx) else {
                break;
            };
            idx += 1;
            let change_type = if code == "R100" || code == "C100" {
                "rename-pure"
            } else {
                "rename-changed"
            };
            out.push((
                change_type.to_string(),
                String::from_utf8_lossy(new_b).into_owned(),
                Some(String::from_utf8_lossy(old_b).into_owned()),
            ));
        } else {
            let Some(path_b) = parts.get(idx) else {
                break;
            };
            idx += 1;
            let change_type = if code.starts_with('A') {
                "new"
            } else if code.starts_with('D') {
                "deleted"
            } else {
                "change"
            };
            out.push((
                change_type.to_string(),
                String::from_utf8_lossy(path_b).into_owned(),
                None,
            ));
        }
    }
    out
}

fn synthesize_untracked_patch(root: &Path, rel_path: &str) -> Option<(String, u32)> {
    let full = root.join(rel_path);
    let Ok(file) = File::open(full) else {
        return None;
    };
    let Ok(limit) = u64::try_from(MAX_UNTRACKED_DIFF_FILE_BYTES) else {
        return None;
    };
    let mut buf = Vec::new();
    if file.take(limit).read_to_end(&mut buf).is_err() {
        return None;
    }
    if buf.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);
    let lines: Vec<&str> = text.lines().collect();
    let count = lines.len();
    let mut patch = format!(
        "diff --git a/{rel_path} b/{rel_path}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel_path}\n"
    );
    if count > 0 {
        let _ = writeln!(patch, "@@ -0,0 +1,{count} @@");
        for line in lines {
            patch.push('+');
            patch.push_str(line);
            patch.push('\n');
        }
    }
    Some((patch, clamp_u32(count)))
}

/// Reads untracked files on a blocking worker thread, building `DiffFileStatItem`s and
/// (when `!metadata_only`) appending synthesized unified diff patches up to `remaining_patch_bytes`.
/// Returns `(file_stats, synthesized_patch, patch_truncated)`.
async fn collect_untracked_diff_entries(
    root: PathBuf,
    untracked_rel_paths: Vec<String>,
    metadata_only: bool,
    remaining_patch_bytes: usize,
) -> (Vec<DiffFileStatItem>, String, bool) {
    if untracked_rel_paths.is_empty() {
        return (Vec::new(), String::new(), false);
    }
    let res = tokio::task::spawn_blocking(move || {
        let mut stats = Vec::with_capacity(untracked_rel_paths.len());
        let mut combined_patch = String::new();
        let mut truncated = false;
        for rel in untracked_rel_paths {
            if metadata_only || truncated || combined_patch.len() >= remaining_patch_bytes {
                if let Some(lines) = count_file_lines_capped(&root.join(&rel)) {
                    stats.push(DiffFileStatItem {
                        path: rel,
                        previous_path: None,
                        change_type: "new".to_string(),
                        additions: lines,
                        deletions: 0,
                    });
                    if !metadata_only {
                        truncated = true;
                    }
                }
            } else if let Some((patch, lines)) = synthesize_untracked_patch(&root, &rel) {
                stats.push(DiffFileStatItem {
                    path: rel,
                    previous_path: None,
                    change_type: "new".to_string(),
                    additions: lines,
                    deletions: 0,
                });
                let budget = remaining_patch_bytes.saturating_sub(combined_patch.len());
                if patch.len() > budget {
                    let (piece, _) = clamp_utf8(patch, budget);
                    combined_patch.push_str(&piece);
                    truncated = true;
                } else {
                    combined_patch.push_str(&patch);
                }
            }
        }
        (stats, combined_patch, truncated)
    })
    .await;
    match res {
        Ok(tuple) => tuple,
        Err(_) => (Vec::new(), String::new(), false),
    }
}

fn clamp_diff_patch(diff: String) -> (String, bool) {
    clamp_utf8(diff, MAX_DIFF_PATCH_BYTES)
}

/// Truncates `text` to at most `max_bytes` on a UTF-8 char boundary; returns whether it was cut.
pub(crate) fn clamp_utf8(mut text: String, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (text, true)
}

fn compute_diff_hash(clamped_diff: &str, files: &[DiffFileStatItem]) -> String {
    if !clamped_diff.is_empty() {
        return sha256_hex(clamped_diff.as_bytes());
    }
    if files.is_empty() {
        return sha256_hex(b"empty");
    }
    let mut summary = String::new();
    for file in files {
        let prev = match file.previous_path.as_deref() {
            Some(p) => p,
            None => "",
        };
        let _ = writeln!(
            summary,
            "{}|{}|{}|+{}|-{}",
            file.path, prev, file.change_type, file.additions, file.deletions
        );
    }
    sha256_hex(summary.as_bytes())
}

fn is_valid_object_or_head(raw: &str) -> bool {
    if raw == "HEAD" {
        return true;
    }
    let len = raw.len();
    (len == 40 || len == 64 || (7..=40).contains(&len))
        && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[allow(clippy::too_many_arguments)]
pub async fn diff_preview(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    base_ref: Option<&str>,
    merge_base: Option<&str>,
    commit_sha: Option<&str>,
    ignore_whitespace: bool,
    source_kind: Option<&str>,
    metadata_only: bool,
    file_path_filter: Option<(&str, Option<&str>, &str)>,
) -> Result<Vec<DiffSourceItem>, GitError> {
    let root = match runner.repo_root(cwd, base_env).await {
        Ok(r) => r,
        Err(err) => return Err(err),
    };

    if let Some(sha_raw) = commit_sha.map(str::trim).filter(|s| !s.is_empty()) {
        if !is_valid_object_or_head(sha_raw) {
            return Err(GitError::InvalidRef(format!(
                "invalid commitSha '{sha_raw}'"
            )));
        }
        let file_filter = file_path_filter.map(|(p, _, _)| p);
        let src = match build_commit_diff_source(
            runner,
            &root,
            base_env,
            sha_raw,
            ignore_whitespace,
            metadata_only,
            file_filter,
        )
        .await
        {
            Ok(s) => s,
            Err(err) => return Err(err),
        };
        return Ok(vec![src]);
    }

    let head_exists = has_head_commit(runner, &root, base_env).await;
    let current_branch = runner
        .run(
            &root,
            base_env,
            &["branch", "--show-current"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
        .ok()
        .map(|o| o.stdout_lossy().trim().to_string())
        .filter(|s| !s.is_empty());

    let mut sources = Vec::new();
    let explicit_branch_range = source_kind == Some("branch-range")
        || file_path_filter.is_some_and(|(_, _, sk)| sk == "branch-range");
    let want_working = source_kind.is_none()
        || source_kind == Some("working-tree")
        || file_path_filter.is_some_and(|(_, _, sk)| sk == "working-tree");
    let want_branch = (source_kind.is_none() || source_kind == Some("branch-range"))
        && file_path_filter.is_none_or(|(_, _, sk)| sk == "branch-range");

    if want_working {
        let filter_path = file_path_filter.map(|(p, _, _)| p);
        let wt_source = match build_working_tree_diff_source(
            runner,
            &root,
            base_env,
            head_exists,
            current_branch.as_deref(),
            ignore_whitespace,
            metadata_only,
            filter_path,
        )
        .await
        {
            Ok(s) => s,
            Err(err) => return Err(err),
        };
        if !wt_source.files.is_empty() || source_kind == Some("working-tree") {
            sources.push(wt_source);
        }
    }

    if want_branch {
        let detected_def = if head_exists {
            detect_default_branch(runner, &root, base_env).await
        } else {
            None
        };
        let resolved_base = match base_ref.map(str::trim).filter(|s| !s.is_empty()) {
            Some(b) => Some(
                match runner.validate_branch_name(&root, base_env, b).await {
                    Ok(valid) => valid,
                    Err(err) => return Err(err),
                },
            ),
            None => detected_def,
        };
        let effective_base = resolved_base
            .as_deref()
            .filter(|b| current_branch.as_deref() != Some(*b));
        if effective_base.is_some() || explicit_branch_range {
            let filter_path = file_path_filter.map(|(p, _, _)| p);
            let br_source = match build_branch_range_diff_source(
                runner,
                &root,
                base_env,
                head_exists,
                effective_base,
                current_branch.as_deref(),
                merge_base,
                ignore_whitespace,
                metadata_only,
                filter_path,
            )
            .await
            {
                Ok(s) => s,
                Err(err) => return Err(err),
            };
            if !br_source.files.is_empty() || explicit_branch_range {
                sources.push(br_source);
            }
        }
    }

    Ok(sources)
}

#[allow(clippy::too_many_arguments)]
async fn build_working_tree_diff_source(
    runner: &GitRunner,
    root: &Path,
    base_env: &BTreeMap<String, String>,
    head_exists: bool,
    current_branch: Option<&str>,
    ignore_whitespace: bool,
    metadata_only: bool,
    file_filter: Option<&str>,
) -> Result<DiffSourceItem, GitError> {
    let mut numstat_map = HashMap::new();
    let mut files = Vec::new();
    let mut full_diff = String::new();
    let mut stream_truncated = false;

    if head_exists {
        let mut ns_args = vec!["diff", "--numstat", "-z"];
        let mut st_args = vec!["diff", "--name-status", "-z", "-M"];
        if ignore_whitespace {
            ns_args.push("-w");
            st_args.push("-w");
        }
        ns_args.push("HEAD");
        st_args.push("HEAD");
        if let Some(path) = file_filter {
            ns_args.push("--");
            ns_args.push(path);
            st_args.push("--");
            st_args.push(path);
        }
        if let Ok(ns_out) = runner
            .run(
                root,
                base_env,
                &ns_args,
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            && ns_out.success
        {
            parse_numstat_z(&ns_out.stdout, &mut numstat_map);
        }
        if let Ok(st_out) = runner
            .run(
                root,
                base_env,
                &st_args,
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            && st_out.success
        {
            for (change_type, path, previous_path) in parse_name_status_z(&st_out.stdout) {
                let (additions, deletions) = match numstat_map.get(&path) {
                    Some(pair) => *pair,
                    None => (0, 0),
                };
                files.push(DiffFileStatItem {
                    path,
                    previous_path,
                    change_type,
                    additions,
                    deletions,
                });
            }
        }
        if !metadata_only {
            let mut p_args = vec!["diff", "--no-color"];
            if ignore_whitespace {
                p_args.push("-w");
            }
            p_args.push("HEAD");
            if let Some(path) = file_filter {
                p_args.push("--");
                p_args.push(path);
            }
            if let Ok(mut p_out) = runner
                .run_with_stdout_limit(
                    root,
                    base_env,
                    &p_args,
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    MAX_DIFF_PATCH_BYTES,
                )
                .await
                && p_out.success
            {
                if p_out.truncated {
                    trim_incomplete_utf8_tail(&mut p_out.stdout);
                    stream_truncated = true;
                }
                full_diff.push_str(&p_out.stdout_lossy());
            }
        }
    }

    let untracked_out = runner
        .run(
            root,
            base_env,
            &["ls-files", "--others", "--exclude-standard", "-z"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await;
    if let Ok(u_out) = untracked_out
        && u_out.success
    {
        let mut untracked_rel_paths = Vec::new();
        for slice in u_out.stdout.split(|b| *b == 0) {
            if slice.is_empty() {
                continue;
            }
            let rel = String::from_utf8_lossy(slice).into_owned();
            if let Some(expected) = file_filter
                && rel != expected
            {
                continue;
            }
            untracked_rel_paths.push(rel);
        }
        let remaining_bytes = if stream_truncated {
            0
        } else {
            MAX_DIFF_PATCH_BYTES.saturating_sub(full_diff.len())
        };
        let (untracked_stats, untracked_patch, untracked_truncated) =
            collect_untracked_diff_entries(
                root.to_path_buf(),
                untracked_rel_paths,
                metadata_only,
                remaining_bytes,
            )
            .await;
        files.extend(untracked_stats);
        if !metadata_only {
            full_diff.push_str(&untracked_patch);
        }
        if untracked_truncated {
            stream_truncated = true;
        }
    }

    let (clamped_diff, clamped) = clamp_diff_patch(full_diff);
    let truncated = stream_truncated || clamped;
    let diff_hash = compute_diff_hash(&clamped_diff, &files);
    Ok(DiffSourceItem {
        id: "working-tree".to_string(),
        kind: "working-tree".to_string(),
        title: "Working Tree".to_string(),
        commit_subject: None,
        base_ref: current_branch.map(str::to_string),
        head_ref: None,
        merge_base: None,
        diff: clamped_diff,
        diff_hash,
        truncated,
        patches_deferred: metadata_only,
        files,
    })
}

#[allow(clippy::too_many_arguments)]
async fn build_branch_range_diff_source(
    runner: &GitRunner,
    root: &Path,
    base_env: &BTreeMap<String, String>,
    head_exists: bool,
    base_ref: Option<&str>,
    head_ref: Option<&str>,
    merge_base_override: Option<&str>,
    ignore_whitespace: bool,
    metadata_only: bool,
    file_filter: Option<&str>,
) -> Result<DiffSourceItem, GitError> {
    let mb = if !head_exists {
        String::new()
    } else {
        match merge_base_override.map(str::trim).filter(|s| !s.is_empty()) {
            Some(m) if is_valid_object_or_head(m) => m.to_string(),
            _ => match base_ref {
                Some(b) if head_ref != Some(b) => {
                    let out = match runner
                        .run_ok(
                            root,
                            base_env,
                            &["merge-base", "HEAD", b],
                            false,
                            DEFAULT_GIT_READ_TIMEOUT,
                        )
                        .await
                    {
                        Ok(o) => o,
                        Err(err) => return Err(err),
                    };
                    out.stdout_lossy().trim().to_string()
                }
                _ => "HEAD".to_string(),
            },
        }
    };

    let mut files = Vec::new();
    let mut seen_paths = HashSet::new();
    let mut full_diff = String::new();
    let mut stream_truncated = false;

    if head_exists && !mb.is_empty() {
        let mut numstat_map = HashMap::new();
        let mut ns_args = vec!["diff", "--numstat", "-z"];
        let mut st_args = vec!["diff", "--name-status", "-z", "-M"];
        if ignore_whitespace {
            ns_args.push("-w");
            st_args.push("-w");
        }
        ns_args.push(&mb);
        st_args.push(&mb);
        if let Some(path) = file_filter {
            ns_args.push("--");
            ns_args.push(path);
            st_args.push("--");
            st_args.push(path);
        }

        if let Ok(ns_out) = runner
            .run(
                root,
                base_env,
                &ns_args,
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            && ns_out.success
        {
            parse_numstat_z(&ns_out.stdout, &mut numstat_map);
        }
        if let Ok(st_out) = runner
            .run(
                root,
                base_env,
                &st_args,
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            && st_out.success
        {
            for (change_type, path, previous_path) in parse_name_status_z(&st_out.stdout) {
                let (additions, deletions) = match numstat_map.get(&path) {
                    Some(pair) => *pair,
                    None => (0, 0),
                };
                seen_paths.insert(path.clone());
                files.push(DiffFileStatItem {
                    path,
                    previous_path,
                    change_type,
                    additions,
                    deletions,
                });
            }
        }

        if !metadata_only {
            let mut p_args = vec!["diff", "--no-color"];
            if ignore_whitespace {
                p_args.push("-w");
            }
            p_args.push(&mb);
            if let Some(path) = file_filter {
                p_args.push("--");
                p_args.push(path);
            }
            if let Ok(mut p_out) = runner
                .run_with_stdout_limit(
                    root,
                    base_env,
                    &p_args,
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    MAX_DIFF_PATCH_BYTES,
                )
                .await
                && p_out.success
            {
                if p_out.truncated {
                    trim_incomplete_utf8_tail(&mut p_out.stdout);
                    stream_truncated = true;
                }
                full_diff.push_str(&p_out.stdout_lossy());
            }
        }
    }

    let untracked_out = runner
        .run(
            root,
            base_env,
            &["ls-files", "--others", "--exclude-standard", "-z"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await;
    if let Ok(u_out) = untracked_out
        && u_out.success
    {
        let mut untracked_rel_paths = Vec::new();
        for slice in u_out.stdout.split(|b| *b == 0) {
            if slice.is_empty() {
                continue;
            }
            let rel = String::from_utf8_lossy(slice).into_owned();
            if let Some(expected) = file_filter
                && rel != expected
            {
                continue;
            }
            if !seen_paths.insert(rel.clone()) {
                continue;
            }
            untracked_rel_paths.push(rel);
        }
        let remaining_bytes = if stream_truncated {
            0
        } else {
            MAX_DIFF_PATCH_BYTES.saturating_sub(full_diff.len())
        };
        let (untracked_stats, untracked_patch, untracked_truncated) =
            collect_untracked_diff_entries(
                root.to_path_buf(),
                untracked_rel_paths,
                metadata_only,
                remaining_bytes,
            )
            .await;
        files.extend(untracked_stats);
        if !metadata_only {
            full_diff.push_str(&untracked_patch);
        }
        if untracked_truncated {
            stream_truncated = true;
        }
    }

    let (clamped_diff, clamped) = clamp_diff_patch(full_diff);
    let truncated = stream_truncated || clamped;
    let diff_hash = compute_diff_hash(&clamped_diff, &files);
    let mb_valid = if head_exists && is_valid_object_or_head(&mb) {
        Some(mb)
    } else {
        None
    };
    let id = match base_ref {
        Some(b) => format!("branch-range:{b}"),
        None => "branch-range".to_string(),
    };
    let title = match base_ref {
        Some(b) => format!("Branch Changes vs {b}"),
        None => "Changes".to_string(),
    };

    Ok(DiffSourceItem {
        id,
        kind: "branch-range".to_string(),
        title,
        commit_subject: None,
        base_ref: base_ref.map(str::to_string),
        head_ref: head_ref.map(str::to_string),
        merge_base: mb_valid,
        diff: clamped_diff,
        diff_hash,
        truncated,
        patches_deferred: metadata_only,
        files,
    })
}

async fn build_commit_diff_source(
    runner: &GitRunner,
    root: &Path,
    base_env: &BTreeMap<String, String>,
    sha: &str,
    ignore_whitespace: bool,
    metadata_only: bool,
    file_filter: Option<&str>,
) -> Result<DiffSourceItem, GitError> {
    let subj_out = runner
        .run(
            root,
            base_env,
            &["log", "-1", "--format=%s", sha],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await;
    let subject = subj_out
        .ok()
        .filter(|o| o.success)
        .map(|o| o.stdout_lossy().trim().to_string())
        .filter(|s| !s.is_empty());

    let mut numstat_map = HashMap::new();
    let mut ns_args = vec!["show", "--format=", "--numstat", "-z"];
    let mut st_args = vec!["show", "--format=", "--name-status", "-z", "-M"];
    if ignore_whitespace {
        ns_args.push("-w");
        st_args.push("-w");
    }
    ns_args.push(sha);
    st_args.push(sha);
    if let Some(path) = file_filter {
        ns_args.push("--");
        ns_args.push(path);
        st_args.push("--");
        st_args.push(path);
    }

    if let Ok(ns_out) = runner
        .run(
            root,
            base_env,
            &ns_args,
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
        && ns_out.success
    {
        parse_numstat_z(&ns_out.stdout, &mut numstat_map);
    }
    let mut files = Vec::new();
    if let Ok(st_out) = runner
        .run(
            root,
            base_env,
            &st_args,
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
        && st_out.success
    {
        for (change_type, path, previous_path) in parse_name_status_z(&st_out.stdout) {
            let (additions, deletions) = match numstat_map.get(&path) {
                Some(pair) => *pair,
                None => (0, 0),
            };
            files.push(DiffFileStatItem {
                path,
                previous_path,
                change_type,
                additions,
                deletions,
            });
        }
    }

    let mut full_diff = String::new();
    let mut stream_truncated = false;
    if !metadata_only {
        let mut p_args = vec!["show", "--format=", "--no-color"];
        if ignore_whitespace {
            p_args.push("-w");
        }
        p_args.push(sha);
        if let Some(path) = file_filter {
            p_args.push("--");
            p_args.push(path);
        }
        if let Ok(mut p_out) = runner
            .run_with_stdout_limit(
                root,
                base_env,
                &p_args,
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                MAX_DIFF_PATCH_BYTES,
            )
            .await
            && p_out.success
        {
            if p_out.truncated {
                trim_incomplete_utf8_tail(&mut p_out.stdout);
                stream_truncated = true;
            }
            full_diff = p_out.stdout_lossy();
        }
    }
    let (clamped_diff, clamped) = clamp_diff_patch(full_diff);
    let truncated = stream_truncated || clamped;
    let diff_hash = compute_diff_hash(&clamped_diff, &files);
    let short_sha = match sha.get(..8) {
        Some(s) => s,
        None => sha,
    };
    Ok(DiffSourceItem {
        id: format!("commit:{sha}"),
        kind: "commit".to_string(),
        title: format!("Commit {short_sha}"),
        commit_subject: subject,
        base_ref: None,
        head_ref: None,
        merge_base: None,
        diff: clamped_diff,
        diff_hash,
        truncated,
        patches_deferred: metadata_only,
        files,
    })
}

async fn git_show_file(
    runner: &GitRunner,
    root: &Path,
    base_env: &BTreeMap<String, String>,
    rev: &str,
    rel_path: &str,
) -> Result<String, GitError> {
    let spec = format!("{rev}:{rel_path}");
    match runner
        .run_with_stdout_limit(
            root,
            base_env,
            &["show", &spec],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            MAX_READ_FILE_BYTES,
        )
        .await
    {
        Ok(out) => {
            if out.truncated {
                return Err(GitError::InvalidInput(format!(
                    "File '{rel_path}' exceeds the 2 MiB full-file diff limit."
                )));
            }
            if out.success && !out.stdout.contains(&0) {
                Ok(out.stdout_lossy())
            } else {
                Ok(String::new())
            }
        }
        Err(_) => Ok(String::new()),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn diff_file_contents(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    source_kind: &str,
    change_type: &str,
    base_ref: Option<&str>,
    head_ref: Option<&str>,
    old_path: &str,
    new_path: &str,
) -> Result<DiffFileContents, GitError> {
    let root = match runner.repo_root(cwd, base_env).await {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let old_contents = if change_type == "new" {
        String::new()
    } else {
        let rev = match source_kind {
            "branch-range" => match base_ref {
                Some(b) if !b.trim().is_empty() => {
                    match runner
                        .run(
                            &root,
                            base_env,
                            &["merge-base", "HEAD", b.trim()],
                            true,
                            DEFAULT_GIT_READ_TIMEOUT,
                            None,
                        )
                        .await
                    {
                        Ok(o) if o.success => o.stdout_lossy().trim().to_string(),
                        _ => b.trim().to_string(),
                    }
                }
                _ => "HEAD".to_string(),
            },
            "commit" => format!("{}^", non_empty_or(head_ref, "HEAD")),
            _ => "HEAD".to_string(),
        };
        match git_show_file(runner, &root, base_env, &rev, old_path).await {
            Ok(contents) => contents,
            Err(err) => return Err(err),
        }
    };

    let new_contents = if change_type == "deleted" {
        String::new()
    } else if source_kind == "working-tree" || source_kind == "branch-range" {
        match crate::workspace_fs::read_file(&root.to_string_lossy(), new_path, true) {
            Ok(res) => {
                if res.truncated {
                    return Err(GitError::InvalidInput(format!(
                        "File '{new_path}' exceeds the 2 MiB full-file diff limit."
                    )));
                }
                res.contents
            }
            Err(_) => String::new(),
        }
    } else {
        let rev = match head_ref {
            Some(h) if !h.trim().is_empty() => h.trim(),
            _ => "HEAD",
        };
        match git_show_file(runner, &root, base_env, rev, new_path).await {
            Ok(contents) => contents,
            Err(err) => return Err(err),
        }
    };

    Ok(DiffFileContents {
        old_contents,
        new_contents,
    })
}

fn non_empty_or<'a>(opt: Option<&'a str>, fallback: &'a str) -> &'a str {
    match opt {
        Some(s) if !s.trim().is_empty() => s.trim(),
        _ => fallback,
    }
}

pub async fn branch_commits(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    base_ref: Option<&str>,
) -> Result<(Vec<BranchCommitItem>, bool), GitError> {
    let root = match runner.repo_root(cwd, base_env).await {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    if !has_head_commit(runner, &root, base_env).await {
        return Ok((Vec::new(), false));
    }
    let resolved_base = match base_ref.map(str::trim).filter(|s| !s.is_empty()) {
        Some(b) => Some(
            match runner.validate_branch_name(&root, base_env, b).await {
                Ok(v) => v,
                Err(err) => return Err(err),
            },
        ),
        None => detect_default_branch(runner, &root, base_env).await,
    };
    let range = match resolved_base {
        Some(b) => format!("{b}..HEAD"),
        None => "HEAD".to_string(),
    };
    let out = match runner
        .run(
            &root,
            base_env,
            &["log", "-n", "101", "--format=%H%x00%s%x00%cI", &range],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
    {
        Ok(o) => o,
        Err(err) => return Err(err),
    };
    if !out.success {
        return Ok((Vec::new(), false));
    }
    let mut commits = Vec::new();
    let mut truncated = false;
    for line in out.stdout_lossy().lines() {
        let mut fields = line.split('\0');
        let Some(sha) = fields.next() else {
            continue;
        };
        let Some(subject) = fields.next() else {
            continue;
        };
        let Some(committed_at) = fields.next() else {
            continue;
        };
        if commits.len() >= 100 {
            truncated = true;
            break;
        }
        commits.push(BranchCommitItem {
            sha: sha.to_string(),
            subject: subject.to_string(),
            committed_at: committed_at.to_string(),
        });
    }
    Ok((commits, truncated))
}

pub async fn stage_hunk(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    patch: &str,
) -> Result<(), GitError> {
    let root = match runner.repo_root(cwd, base_env).await {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let out = match runner
        .run(
            &root,
            base_env,
            &["apply", "--cached", "--unidiff-zero", "-"],
            false,
            DEFAULT_GIT_WRITE_TIMEOUT,
            Some(patch.as_bytes()),
        )
        .await
    {
        Ok(o) => o,
        Err(err) => return Err(err),
    };
    if !out.success {
        return Err(GitError::CommandFailed(
            out.stderr_lossy().trim().to_string(),
        ));
    }
    Ok(())
}

pub async fn discard_file(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    rel_path: &str,
) -> Result<(), GitError> {
    let root = match runner.repo_root(cwd, base_env).await {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let trimmed = rel_path.trim();
    if trimmed.is_empty() {
        return Err(GitError::InvalidInput("path must not be empty".to_string()));
    }
    let tracked = runner
        .run(
            &root,
            base_env,
            &["ls-files", "--error-unmatch", "--", trimmed],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
        .is_ok_and(|o| o.success);

    if tracked {
        if let Err(err) = runner
            .run_ok(
                &root,
                base_env,
                &["checkout", "--", trimmed],
                false,
                DEFAULT_GIT_WRITE_TIMEOUT,
            )
            .await
        {
            return Err(err);
        }
    } else {
        // Confine untracked deletion inside `root` by verifying canonical path / write_file check.
        let target = root.join(trimmed);
        if let Ok(canon) = dunce::canonicalize(&target)
            && canon.starts_with(&root)
            && canon.is_file()
        {
            let _ = write_file(&root.to_string_lossy(), trimmed, "");
            let _ = fs::remove_file(canon);
        }
    }
    Ok(())
}

/// `git add` arguments staging what a commit takes: the given paths, or every change.
fn commit_stage_args(file_paths: Option<&[String]>) -> Vec<&str> {
    match file_paths.filter(|paths| !paths.is_empty()) {
        Some(paths) => {
            let mut args = vec!["add", "--"];
            args.extend(paths.iter().map(String::as_str));
            args
        }
        None => vec!["add", "-A"],
    }
}

/// What a commit of the current changes would contain, for writing its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitContext {
    /// Current branch; `None` when HEAD is detached.
    pub branch: Option<String>,
    /// `git diff --cached --name-status` of the commit.
    pub staged_summary: String,
    /// The commit's patch. Cut short, not rejected, when Git's output exceeds the capture limit.
    pub staged_patch: String,
}

/// Stages what `run_stacked_action` would commit into a throwaway copy of the index and
/// describes it, leaving the real index untouched. `Ok(None)` when nothing would be committed.
///
/// # Errors
/// Fails outside a Git worktree or when a Git command fails.
pub async fn prepare_commit_context(
    runner: &GitRunner,
    cwd: &Path,
    file_paths: Option<&[String]>,
) -> Result<Option<CommitContext>, GitError> {
    let ctx = match resolve_repo_context(runner, cwd).await {
        Ok(Some(ctx)) => ctx,
        Ok(None) => return Err(GitError::NotARepository(cwd.display().to_string())),
        Err(err) => return Err(err),
    };
    let temp_index = match TempIndexFile::create(&ctx) {
        Ok((temp_index, _)) => temp_index,
        Err(err) => return Err(err),
    };
    let env = temp_index.env();
    let root = ctx.work_root.as_path();
    {
        // `git add` writes objects even into a scratch index, so it takes the repository lock.
        let _lock = runner.lock_repo(root).await;
        if let Err(err) = git_ok(
            runner,
            root,
            &commit_stage_args(file_paths),
            None,
            &env,
            false,
        )
        .await
        {
            return Err(err);
        }
    }
    let summary = match git_ok(
        runner,
        root,
        &[
            "-c",
            "diff.relative=false",
            "diff",
            "--cached",
            "--name-status",
        ],
        None,
        &env,
        true,
    )
    .await
    {
        Ok(out) => trimmed_text(&out),
        Err(err) => return Err(err),
    };
    if summary.is_empty() {
        return Ok(None);
    }
    let patch_args = [
        "-c",
        "diff.relative=false",
        "diff",
        "--cached",
        "--no-color",
        "--no-ext-diff",
    ];
    let patch = match runner
        .run_raw_unlocked_with_stdout_limit(
            root,
            &patch_args,
            None,
            &env,
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            MAX_DIFF_PATCH_BYTES,
        )
        .await
    {
        Ok(mut out) if out.success() => {
            if out.truncated {
                trim_incomplete_utf8_tail(&mut out.stdout);
            }
            String::from_utf8_lossy(&out.stdout).into_owned()
        }
        Ok(out) => return Err(command_failed(&patch_args, &out)),
        Err(err) => return Err(err),
    };
    let branch = match git_ok(runner, root, &["branch", "--show-current"], None, &[], true).await {
        Ok(out) => Some(trimmed_text(&out)).filter(|name| !name.is_empty()),
        Err(err) => return Err(err),
    };
    Ok(Some(CommitContext {
        branch,
        staged_summary: summary,
        staged_patch: patch,
    }))
}

/// The last 20 non-merge commit subjects on HEAD, newest first, as examples of the
/// repository's commit style.
///
/// # Errors
/// Fails when Git fails, including in a repository with no commits yet.
pub async fn recent_commit_subjects(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
) -> Result<Vec<String>, GitError> {
    match runner
        .run_ok(
            cwd,
            base_env,
            &[
                "log",
                "-n",
                "20",
                "--no-merges",
                "--no-show-signature",
                "--pretty=format:%s",
            ],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
        )
        .await
    {
        Ok(out) => Ok(out
            .stdout_lossy()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect()),
        Err(err) => Err(err),
    }
}

pub async fn run_stacked_action(
    runner: &GitRunner,
    cwd: &Path,
    base_env: &BTreeMap<String, String>,
    action: &str,
    commit_message: Option<&str>,
    feature_branch: bool,
    file_paths: Option<&[String]>,
) -> Result<StackedActionOutcome, GitError> {
    let root = match runner.repo_root(cwd, base_env).await {
        Ok(r) => r,
        Err(err) => return Err(err),
    };

    let mut branch_created = None;
    if feature_branch {
        let uid = uuid::Uuid::new_v4().to_string();
        let short_uid = non_empty_or(uid.split('-').next(), "work");
        let branch_name = format!("feat/{short_uid}");
        if let Err(err) = runner
            .run_ok(
                &root,
                base_env,
                &["checkout", "-b", &branch_name],
                false,
                DEFAULT_GIT_WRITE_TIMEOUT,
            )
            .await
        {
            return Err(err);
        }
        branch_created = Some(branch_name);
    }

    // The pull request itself is opened by the caller once the branch is pushed; here the PR
    // actions only commit and push like their non-PR counterparts.
    let wants_commit = matches!(action, "commit" | "commit_push" | "commit_push_pr");
    let wants_push = matches!(
        action,
        "push" | "commit_push" | "create_pr" | "commit_push_pr"
    );

    let mut commit_sha = None;
    let mut commit_subject = None;
    let mut commit_status = "skipped_not_requested";

    if wants_commit {
        if let Err(err) = runner
            .run_ok(
                &root,
                base_env,
                &commit_stage_args(file_paths),
                false,
                DEFAULT_GIT_WRITE_TIMEOUT,
            )
            .await
        {
            return Err(err);
        }

        let has_staged = !runner
            .run(
                &root,
                base_env,
                &["diff", "--cached", "--quiet"],
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            .is_ok_and(|o| o.success);

        if has_staged {
            let msg = match commit_message.map(str::trim).filter(|s| !s.is_empty()) {
                Some(m) => m.to_string(),
                None => "chore: commit workspace changes".to_string(),
            };
            if let Err(err) = runner
                .run_ok(
                    &root,
                    base_env,
                    &["commit", "-m", &msg],
                    false,
                    DEFAULT_GIT_WRITE_TIMEOUT,
                )
                .await
            {
                return Err(err);
            }
            commit_sha = runner
                .run(
                    &root,
                    base_env,
                    &["rev-parse", "HEAD"],
                    true,
                    DEFAULT_GIT_READ_TIMEOUT,
                    None,
                )
                .await
                .ok()
                .filter(|o| o.success)
                .map(|o| o.stdout_lossy().trim().to_string());
            commit_subject = Some(non_empty_or(msg.lines().next(), "commit").to_string());
            commit_status = "created";
        } else {
            commit_status = "skipped_no_changes";
        }
    }

    let mut push_status = "skipped_not_requested";
    let mut pushed_branch = None;
    let mut upstream_branch = None;
    let mut set_upstream = false;

    if wants_push {
        let cur_branch = runner
            .run(
                &root,
                base_env,
                &["branch", "--show-current"],
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            .ok()
            .filter(|o| o.success)
            .map(|o| o.stdout_lossy().trim().to_string())
            .filter(|s| !s.is_empty());
        let Some(br) = cur_branch else {
            return Err(GitError::CommandFailed(
                "Cannot push detached HEAD".to_string(),
            ));
        };
        let has_up = runner
            .run(
                &root,
                base_env,
                &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            .is_ok_and(|o| o.success);

        let push_args: Vec<&str> = if has_up {
            vec!["push"]
        } else {
            set_upstream = true;
            vec!["push", "-u", "origin", &br]
        };
        if let Err(err) = runner
            .run_ok(
                &root,
                base_env,
                &push_args,
                false,
                DEFAULT_GIT_WRITE_TIMEOUT,
            )
            .await
        {
            return Err(err);
        }
        push_status = "pushed";
        upstream_branch = Some(format!("origin/{br}"));
        pushed_branch = Some(br);
    }

    Ok(StackedActionOutcome {
        branch_created,
        commit_sha,
        commit_subject,
        commit_status,
        push_status,
        pushed_branch,
        upstream_branch,
        set_upstream,
    })
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn git_sync(cwd: &Path, args: &[&str]) {
        let output = match Command::new("git").arg("-C").arg(cwd).args(args).output() {
            Ok(out) => out,
            Err(err) => panic!("git {}: {err}", args.join(" ")),
        };
        if !output.status.success() {
            panic!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[tokio::test]
    async fn lightweight_status_skips_untracked_line_counting_while_full_counts_them() {
        let repo = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        git_sync(repo.path(), &["init", "-b", "main"]);
        git_sync(repo.path(), &["config", "user.email", "test@local"]);
        git_sync(repo.path(), &["config", "user.name", "Test"]);
        if let Err(err) = fs::write(repo.path().join("README.md"), "hello\n") {
            panic!("write README: {err}");
        }
        git_sync(repo.path(), &["add", "."]);
        git_sync(repo.path(), &["commit", "-m", "init"]);
        if let Err(err) = fs::write(repo.path().join("notes.txt"), "line1\nline2\nline3\n") {
            panic!("write untracked: {err}");
        }

        let runner = GitRunner::new();
        let env = BTreeMap::new();

        let light =
            match status_with_options(&runner, repo.path(), &env, StatusOptions::LIGHTWEIGHT).await
            {
                Ok(summary) => summary,
                Err(err) => panic!("lightweight status: {err}"),
            };
        assert!(light.is_repo);
        assert!(light.has_working_tree_changes);
        assert_eq!(light.insertions, 0);
        assert!(
            light
                .files
                .iter()
                .any(|f| f.path == "notes.txt" && f.insertions == 0)
        );

        let full = match status(&runner, repo.path(), &env).await {
            Ok(summary) => summary,
            Err(err) => panic!("full status: {err}"),
        };
        assert!(full.has_working_tree_changes);
        assert_eq!(full.insertions, 3);
        assert!(
            full.files
                .iter()
                .any(|f| f.path == "notes.txt" && f.insertions == 3)
        );
    }

    #[tokio::test]
    async fn watched_status_counts_up_to_limit_and_skips_above_limit() {
        let repo = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        git_sync(repo.path(), &["init", "-b", "main"]);
        git_sync(repo.path(), &["config", "user.email", "test@local"]);
        git_sync(repo.path(), &["config", "user.name", "Test"]);
        if let Err(err) = fs::write(repo.path().join("README.md"), "hello\n") {
            panic!("write README: {err}");
        }
        git_sync(repo.path(), &["add", "."]);
        git_sync(repo.path(), &["commit", "-m", "init"]);

        for i in 0..2 {
            if let Err(err) = fs::write(repo.path().join(format!("note-{i}.txt")), "a\nb\n") {
                panic!("write untracked: {err}");
            }
        }

        let runner = GitRunner::new();
        let env = BTreeMap::new();

        let within =
            match status_with_options(&runner, repo.path(), &env, StatusOptions::WATCHED).await {
                Ok(summary) => summary,
                Err(err) => panic!("watched status <= 32: {err}"),
            };
        assert_eq!(within.files.len(), 2);
        assert_eq!(within.insertions, 4);

        for i in 2..33 {
            if let Err(err) = fs::write(repo.path().join(format!("note-{i}.txt")), "a\nb\n") {
                panic!("write untracked {i}: {err}");
            }
        }

        let above =
            match status_with_options(&runner, repo.path(), &env, StatusOptions::WATCHED).await {
                Ok(summary) => summary,
                Err(err) => panic!("watched status > 32: {err}"),
            };
        assert_eq!(above.files.len(), 33);
        assert_eq!(above.insertions, 0);
        assert!(above.files.iter().all(|f| f.insertions == 0));
    }

    #[tokio::test]
    async fn diff_file_contents_rejects_files_exceeding_two_mib_limit() {
        let repo = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        git_sync(repo.path(), &["init", "-b", "main"]);
        git_sync(repo.path(), &["config", "user.email", "test@local"]);
        git_sync(repo.path(), &["config", "user.name", "Test"]);
        if let Err(err) = fs::write(repo.path().join("big.txt"), "small\n") {
            panic!("write initial big.txt: {err}");
        }
        git_sync(repo.path(), &["add", "."]);
        git_sync(repo.path(), &["commit", "-m", "init"]);

        let oversized = vec![b'a'; MAX_READ_FILE_BYTES + 1];
        if let Err(err) = fs::write(repo.path().join("big.txt"), &oversized) {
            panic!("write oversized big.txt: {err}");
        }

        let runner = GitRunner::new();
        let env = BTreeMap::new();

        let wt_res = diff_file_contents(
            &runner,
            repo.path(),
            &env,
            "working-tree",
            "modified",
            None,
            None,
            "big.txt",
            "big.txt",
        )
        .await;
        assert!(
            matches!(wt_res, Err(GitError::InvalidInput(_))),
            "expected working-tree >2 MiB file to return InvalidInput, got {wt_res:?}"
        );

        git_sync(repo.path(), &["add", "big.txt"]);
        git_sync(repo.path(), &["commit", "-m", "oversized"]);

        let commit_res = diff_file_contents(
            &runner,
            repo.path(),
            &env,
            "commit",
            "modified",
            None,
            Some("HEAD"),
            "big.txt",
            "big.txt",
        )
        .await;
        assert!(
            matches!(commit_res, Err(GitError::InvalidInput(_))),
            "expected committed >2 MiB file to return InvalidInput, got {commit_res:?}"
        );
    }
}
