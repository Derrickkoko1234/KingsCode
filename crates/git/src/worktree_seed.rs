//! Best-effort post-checkout seeding for newly created Git worktrees:
//! 1. Copies gitignored files matched by `<repo_root>/.worktreeinclude`.
//! 2. Clones eligible `node_modules` directories via copy-on-write (`cp -cR` on macOS,
//!    `cp --reflink=always -R` on Linux) when lockfiles match between source and worktree.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::Duration;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use sha2::{Digest, Sha256};

use crate::runner::{DEFAULT_GIT_READ_TIMEOUT, GitRunner, path_from_bytes};

const WORKTREE_INCLUDE_FILE: &str = ".worktreeinclude";
const MAX_WORKTREE_INCLUDE_CONFIG_BYTES: u64 = 1024 * 1024;
/// Maximum individual file size copied via `.worktreeinclude` (50 MiB).
const MAX_INCLUDE_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Upper bound on total files copied via `.worktreeinclude` for a single worktree.
const MAX_INCLUDE_COPIED_FILES: usize = 500;
/// Upper bound on directory entries inspected when walking matched ignored directories.
const MAX_IGNORED_DIR_WALK_ENTRIES: usize = 10_000;
/// Maximum directory depth searched for `node_modules` (depth 1 = `node_modules`,
/// depth 3 = `apps/<pkg>/node_modules`).
const MAX_NODE_MODULES_DEPTH: usize = 3;
/// Upper bound on workspace `node_modules` directories cloned for a single worktree.
const MAX_NODE_MODULES_DIRS: usize = 64;
#[cfg(any(target_os = "macos", target_os = "linux"))]
const NODE_MODULES_CLONE_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_CLONE_STDERR_BYTES: usize = 4096;

/// Lockfiles checked to verify dependency trees match before cloning `node_modules`.
const LOCKFILE_NAMES: &[&str] = &[
    "pnpm-lock.yaml",
    "package-lock.json",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorktreeIncludeSummary {
    pub(crate) copied: usize,
    pub(crate) skipped: usize,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NodeModulesSeedSummary {
    pub(crate) cloned: usize,
    pub(crate) skipped: usize,
}

struct IncludeMatcher {
    matcher: Gitignore,
    dir_descent: Gitignore,
    allows_node_modules_descent: bool,
}

impl IncludeMatcher {
    fn parse(repo_root: &Path, raw_contents: &str) -> Option<Self> {
        let mut matcher_builder = GitignoreBuilder::new(repo_root);
        let mut dir_descent_builder = GitignoreBuilder::new(repo_root);
        let mut has_positive_pattern = false;
        let mut allows_node_modules_descent = false;

        for raw_line in raw_contents.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Err(err) = matcher_builder.add_line(None, trimmed) {
                tracing::warn!("Ignoring invalid .worktreeinclude pattern '{trimmed}': {err}");
                continue;
            }
            if trimmed.starts_with('!') {
                continue;
            }
            has_positive_pattern = true;
            let unanchored = match trimmed.strip_prefix('/') {
                Some(rest) => rest,
                None => trimmed,
            };
            if unanchored == "node_modules" || unanchored.starts_with("node_modules/") {
                allows_node_modules_descent = true;
            }
            add_directory_descent_prefixes(&mut dir_descent_builder, trimmed);
        }

        if !has_positive_pattern {
            return None;
        }

        let matcher = match matcher_builder.build() {
            Ok(m) => m,
            Err(err) => {
                tracing::warn!("Failed to build .worktreeinclude matcher: {err}");
                return None;
            }
        };
        let dir_descent = match dir_descent_builder.build() {
            Ok(m) => m,
            Err(err) => {
                tracing::warn!("Failed to build .worktreeinclude directory matcher: {err}");
                return None;
            }
        };

        Some(Self {
            matcher,
            dir_descent,
            allows_node_modules_descent,
        })
    }

    fn matches_file(&self, rel_path: &Path) -> bool {
        self.matcher
            .matched_path_or_any_parents(rel_path, false)
            .is_ignore()
    }

    fn matches_dir(&self, rel_dir: &Path) -> bool {
        self.matcher
            .matched_path_or_any_parents(rel_dir, true)
            .is_ignore()
    }

    fn should_descend_dir(&self, rel_dir: &Path) -> bool {
        if self.matches_dir(rel_dir) {
            return true;
        }
        if !self.allows_node_modules_descent && has_component(rel_dir, "node_modules") {
            return false;
        }
        self.dir_descent.matched(rel_dir, true).is_ignore()
    }
}

/// Adds every ancestor directory prefix of a multi-segment pattern (e.g. `apps/*/.env` ->
/// `apps/` and `apps/*/`) so ignored directories can be selectively descended without walking
/// unrelated ignored trees like `node_modules/` or `target/`.
fn add_directory_descent_prefixes(builder: &mut GitignoreBuilder, pattern: &str) {
    let anchored = pattern.starts_with('/');
    let stripped_leading = match pattern.strip_prefix('/') {
        Some(rest) => rest,
        None => pattern,
    };
    let stripped = stripped_leading.trim_end_matches('/');
    if !stripped.contains('/') {
        return;
    }

    let mut prefix = String::new();
    if anchored {
        prefix.push('/');
    }
    let segments: Vec<&str> = stripped.split('/').collect();
    if segments.len() <= 1 {
        return;
    }
    for (idx, seg) in segments.iter().enumerate() {
        if idx + 1 >= segments.len() {
            break;
        }
        if seg.is_empty() {
            continue;
        }
        if idx > 0 {
            prefix.push('/');
        }
        prefix.push_str(seg);
        let dir_pattern = format!("{prefix}/");
        let _ = builder.add_line(None, &dir_pattern);
    }
}

/// Best-effort post-checkout seeding for a newly created worktree:
/// 1. Copies gitignored files matching `<repo_root>/.worktreeinclude`.
/// 2. Clones eligible `node_modules` directories via copy-on-write when lockfiles match.
///
/// Individual failures are logged and never abort worktree creation.
pub(crate) async fn seed_worktree(
    runner: &GitRunner,
    repo_root: &Path,
    dest_path: &Path,
    base_env: &BTreeMap<String, String>,
) {
    let include_summary = copy_worktree_include_files(runner, repo_root, dest_path, base_env).await;
    if include_summary.copied > 0 || include_summary.skipped > 0 {
        tracing::debug!(
            copied = include_summary.copied,
            skipped = include_summary.skipped,
            dest = %dest_path.display(),
            "Finished .worktreeinclude seeding"
        );
    }

    let nm_summary = seed_node_modules(repo_root, dest_path).await;
    if nm_summary.cloned > 0 || nm_summary.skipped > 0 {
        tracing::debug!(
            cloned = nm_summary.cloned,
            skipped = nm_summary.skipped,
            dest = %dest_path.display(),
            "Finished node_modules CoW seeding"
        );
    }
}

/// Copies gitignored files in `repo_root` matched by `<repo_root>/.worktreeinclude` into
/// `dest_path`, skipping `.git`, escaping symlinks, oversized files, and existing targets.
pub(crate) async fn copy_worktree_include_files(
    runner: &GitRunner,
    repo_root: &Path,
    dest_path: &Path,
    base_env: &BTreeMap<String, String>,
) -> WorktreeIncludeSummary {
    let canon_repo_root = match dunce::canonicalize(repo_root) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(
                "Skipping .worktreeinclude seeding: canonicalize repo '{}': {err}",
                repo_root.display()
            );
            return WorktreeIncludeSummary::default();
        }
    };
    let canon_dest_root = match dunce::canonicalize(dest_path) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(
                "Skipping .worktreeinclude seeding: canonicalize dest '{}': {err}",
                dest_path.display()
            );
            return WorktreeIncludeSummary::default();
        }
    };

    let Some(raw_config) = read_worktree_include_config(&canon_repo_root) else {
        return WorktreeIncludeSummary::default();
    };
    let Some(include_matcher) = IncludeMatcher::parse(&canon_repo_root, &raw_config) else {
        return WorktreeIncludeSummary::default();
    };

    let git_out = match runner
        .run(
            &canon_repo_root,
            base_env,
            &[
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
            ],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
    {
        Ok(out) if out.success => out,
        Ok(out) => {
            tracing::warn!(
                "Skipping .worktreeinclude seeding: git ls-files failed (code {}): {}",
                out.status_code,
                out.stderr_lossy().trim()
            );
            return WorktreeIncludeSummary::default();
        }
        Err(err) => {
            tracing::warn!("Skipping .worktreeinclude seeding: git ls-files error: {err}");
            return WorktreeIncludeSummary::default();
        }
    };

    let mut raw_stdout = git_out.stdout;
    if git_out.truncated && raw_stdout.last() != Some(&0) {
        // Drop a potentially truncated trailing path record so we never copy a partial path.
        if let Some(last_nul) = raw_stdout.iter().rposition(|b| *b == 0) {
            raw_stdout.truncate(last_nul);
        } else {
            raw_stdout.clear();
        }
    }

    match tokio::task::spawn_blocking(move || {
        copy_matched_ignored_entries(
            &canon_repo_root,
            &canon_dest_root,
            &include_matcher,
            &raw_stdout,
        )
    })
    .await
    {
        Ok(summary) => summary,
        Err(err) => {
            tracing::warn!("Worktree .worktreeinclude copy task failed: {err}");
            WorktreeIncludeSummary::default()
        }
    }
}

fn read_worktree_include_config(canon_repo_root: &Path) -> Option<String> {
    let config_path = canon_repo_root.join(WORKTREE_INCLUDE_FILE);
    if fs::symlink_metadata(&config_path).is_err() {
        return None;
    }
    let canon_config = match dunce::canonicalize(&config_path) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(
                "Skipping .worktreeinclude '{}': {err}",
                config_path.display()
            );
            return None;
        }
    };
    if !canon_config.starts_with(canon_repo_root) {
        tracing::warn!(
            "Skipping .worktreeinclude '{}': resolves outside repository root",
            config_path.display()
        );
        return None;
    }
    let meta = match fs::metadata(&canon_config) {
        Ok(m) => m,
        Err(err) => {
            tracing::warn!(
                "Skipping .worktreeinclude '{}': stat failed: {err}",
                config_path.display()
            );
            return None;
        }
    };
    if !meta.is_file() {
        return None;
    }
    if meta.len() > MAX_WORKTREE_INCLUDE_CONFIG_BYTES {
        tracing::warn!(
            "Skipping .worktreeinclude '{}': exceeds {} byte limit",
            config_path.display(),
            MAX_WORKTREE_INCLUDE_CONFIG_BYTES
        );
        return None;
    }
    match fs::read_to_string(&canon_config) {
        Ok(contents) => Some(contents),
        Err(err) => {
            tracing::warn!(
                "Skipping .worktreeinclude '{}': read failed: {err}",
                config_path.display()
            );
            None
        }
    }
}

fn copy_matched_ignored_entries(
    canon_repo_root: &Path,
    canon_dest_root: &Path,
    include_matcher: &IncludeMatcher,
    ls_files_stdout: &[u8],
) -> WorktreeIncludeSummary {
    let mut summary = WorktreeIncludeSummary::default();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut walked_entries: usize = 0;

    for record in ls_files_stdout.split(|b| *b == 0) {
        if summary.copied >= MAX_INCLUDE_COPIED_FILES {
            tracing::warn!(
                "Reached .worktreeinclude copy limit ({MAX_INCLUDE_COPIED_FILES} files); stopping early"
            );
            break;
        }
        if record.is_empty() {
            continue;
        }
        if record.last() == Some(&b'/') {
            let trimmed_len = record.len().saturating_sub(1);
            let Some(dir_bytes) = record.get(..trimmed_len) else {
                continue;
            };
            if dir_bytes.is_empty() {
                continue;
            }
            let rel_dir = path_from_bytes(dir_bytes);
            if !is_safe_relative_path(&rel_dir) {
                summary.skipped = summary.skipped.saturating_add(1);
                continue;
            }
            if !include_matcher.should_descend_dir(&rel_dir) {
                continue;
            }
            walk_ignored_dir_and_copy(
                canon_repo_root,
                canon_dest_root,
                include_matcher,
                &rel_dir,
                &mut seen,
                &mut walked_entries,
                &mut summary,
            );
        } else {
            let rel_path = path_from_bytes(record);
            if !is_safe_relative_path(&rel_path) {
                summary.skipped = summary.skipped.saturating_add(1);
                continue;
            }
            if !include_matcher.matches_file(&rel_path) {
                continue;
            }
            copy_single_ignored_file(
                canon_repo_root,
                canon_dest_root,
                &rel_path,
                &mut seen,
                &mut summary,
            );
        }
    }

    summary
}

fn walk_ignored_dir_and_copy(
    canon_repo_root: &Path,
    canon_dest_root: &Path,
    include_matcher: &IncludeMatcher,
    start_rel_dir: &Path,
    seen: &mut HashSet<PathBuf>,
    walked_entries: &mut usize,
    summary: &mut WorktreeIncludeSummary,
) {
    let mut queue = VecDeque::new();
    queue.push_back(start_rel_dir.to_path_buf());

    while let Some(rel_dir) = queue.pop_front() {
        if summary.copied >= MAX_INCLUDE_COPIED_FILES
            || *walked_entries >= MAX_IGNORED_DIR_WALK_ENTRIES
        {
            break;
        }
        let abs_dir = canon_repo_root.join(&rel_dir);
        let dir_meta = match fs::symlink_metadata(&abs_dir) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if !dir_meta.file_type().is_dir() {
            // Never traverse symlinked directories during ignored-dir walks.
            continue;
        }
        let entries = match fs::read_dir(&abs_dir) {
            Ok(rd) => rd,
            Err(err) => {
                tracing::warn!(
                    "Failed reading ignored dir '{}' during .worktreeinclude seeding: {err}",
                    rel_dir.display()
                );
                continue;
            }
        };
        for entry_res in entries {
            if summary.copied >= MAX_INCLUDE_COPIED_FILES
                || *walked_entries >= MAX_IGNORED_DIR_WALK_ENTRIES
            {
                break;
            }
            *walked_entries = walked_entries.saturating_add(1);
            let Ok(entry) = entry_res else {
                continue;
            };
            let file_name = entry.file_name();
            if file_name == ".git" {
                continue;
            }
            let child_rel = rel_dir.join(&file_name);
            if !is_safe_relative_path(&child_rel) {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if include_matcher.should_descend_dir(&child_rel) {
                    queue.push_back(child_rel);
                }
            } else if (ft.is_file() || ft.is_symlink()) && include_matcher.matches_file(&child_rel)
            {
                copy_single_ignored_file(
                    canon_repo_root,
                    canon_dest_root,
                    &child_rel,
                    seen,
                    summary,
                );
            }
        }
    }
}

fn copy_single_ignored_file(
    canon_repo_root: &Path,
    canon_dest_root: &Path,
    rel_path: &Path,
    seen: &mut HashSet<PathBuf>,
    summary: &mut WorktreeIncludeSummary,
) {
    if !seen.insert(rel_path.to_path_buf()) {
        return;
    }

    let src_path = canon_repo_root.join(rel_path);
    let canon_src = match dunce::canonicalize(&src_path) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(
                "Skipping .worktreeinclude file '{}': canonicalize failed: {err}",
                rel_path.display()
            );
            summary.skipped = summary.skipped.saturating_add(1);
            return;
        }
    };
    if !canon_src.starts_with(canon_repo_root) {
        tracing::warn!(
            "Skipping .worktreeinclude file '{}': resolves outside repository root",
            rel_path.display()
        );
        summary.skipped = summary.skipped.saturating_add(1);
        return;
    }

    let meta = match fs::metadata(&canon_src) {
        Ok(m) => m,
        Err(err) => {
            tracing::warn!(
                "Skipping .worktreeinclude file '{}': stat failed: {err}",
                rel_path.display()
            );
            summary.skipped = summary.skipped.saturating_add(1);
            return;
        }
    };
    if !meta.is_file() {
        summary.skipped = summary.skipped.saturating_add(1);
        return;
    }
    if meta.len() > MAX_INCLUDE_FILE_BYTES {
        tracing::warn!(
            "Skipping .worktreeinclude file '{}': size {} exceeds {} byte limit",
            rel_path.display(),
            meta.len(),
            MAX_INCLUDE_FILE_BYTES
        );
        summary.skipped = summary.skipped.saturating_add(1);
        return;
    }

    let dst_path = canon_dest_root.join(rel_path);
    if fs::symlink_metadata(&dst_path).is_ok() {
        summary.skipped = summary.skipped.saturating_add(1);
        return;
    }

    if let Some(parent) = dst_path.parent() {
        if !parent.exists()
            && let Err(err) = fs::create_dir_all(parent)
        {
            tracing::warn!(
                "Failed to create parent dir '{}' for .worktreeinclude file '{}': {err}",
                parent.display(),
                rel_path.display()
            );
            summary.skipped = summary.skipped.saturating_add(1);
            return;
        }
        let canon_parent = match dunce::canonicalize(parent) {
            Ok(p) => p,
            Err(err) => {
                tracing::warn!(
                    "Skipping .worktreeinclude file '{}': canonicalize dest parent failed: {err}",
                    rel_path.display()
                );
                summary.skipped = summary.skipped.saturating_add(1);
                return;
            }
        };
        if !canon_parent.starts_with(canon_dest_root) {
            tracing::warn!(
                "Skipping .worktreeinclude file '{}': destination parent escapes worktree root",
                rel_path.display()
            );
            summary.skipped = summary.skipped.saturating_add(1);
            return;
        }
    }

    match fs::copy(&canon_src, &dst_path) {
        Ok(_) => {
            summary.copied = summary.copied.saturating_add(1);
        }
        Err(err) => {
            tracing::warn!(
                "Failed to copy .worktreeinclude file '{}': {err}",
                rel_path.display()
            );
            summary.skipped = summary.skipped.saturating_add(1);
        }
    }
}

/// Validates that `rel` is a non-empty relative path with only normal components and no `.git`.
fn is_safe_relative_path(rel: &Path) -> bool {
    let mut saw_normal = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                if part == ".git" {
                    return false;
                }
                saw_normal = true;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    saw_normal
}

fn has_component(path: &Path, target: &str) -> bool {
    path.components().any(|comp| match comp {
        Component::Normal(part) => part == target,
        _ => false,
    })
}

/// Best-effort copy-on-write cloning of eligible `node_modules` directories from `repo_root`
/// into `dest_path` when lockfiles match.
pub(crate) async fn seed_node_modules(
    repo_root: &Path,
    dest_path: &Path,
) -> NodeModulesSeedSummary {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return NodeModulesSeedSummary::default();
    }

    let repo_root_owned = repo_root.to_path_buf();
    let dest_path_owned = dest_path.to_path_buf();

    let plan = match tokio::task::spawn_blocking(move || {
        let canon_repo_root = match dunce::canonicalize(&repo_root_owned) {
            Ok(p) => p,
            Err(_) => return None,
        };
        let canon_dest_root = match dunce::canonicalize(&dest_path_owned) {
            Ok(p) => p,
            Err(_) => return None,
        };
        if !lockfiles_match(&canon_repo_root, &canon_dest_root) {
            return None;
        }
        let rel_dirs = discover_node_modules_dirs(&canon_repo_root, MAX_NODE_MODULES_DEPTH);
        Some((canon_repo_root, canon_dest_root, rel_dirs))
    })
    .await
    {
        Ok(Some(plan)) => plan,
        Ok(None) => return NodeModulesSeedSummary::default(),
        Err(err) => {
            tracing::warn!("node_modules discovery task failed: {err}");
            return NodeModulesSeedSummary::default();
        }
    };

    let (canon_repo_root, canon_dest_root, rel_dirs) = plan;
    let mut summary = NodeModulesSeedSummary::default();

    for rel_nm in rel_dirs {
        let src_nm = canon_repo_root.join(&rel_nm);
        let dst_nm = canon_dest_root.join(&rel_nm);

        if fs::symlink_metadata(&dst_nm).is_ok() {
            summary.skipped = summary.skipped.saturating_add(1);
            continue;
        }

        // Only seed into workspace package directories that actually exist in the new worktree.
        let Some(dst_parent) = dst_nm.parent() else {
            summary.skipped = summary.skipped.saturating_add(1);
            continue;
        };
        let dst_parent_meta = match fs::symlink_metadata(dst_parent) {
            Ok(m) => m,
            Err(_) => {
                summary.skipped = summary.skipped.saturating_add(1);
                continue;
            }
        };
        if !dst_parent_meta.file_type().is_dir() {
            summary.skipped = summary.skipped.saturating_add(1);
            continue;
        }
        let canon_dst_parent = match dunce::canonicalize(dst_parent) {
            Ok(p) => p,
            Err(_) => {
                summary.skipped = summary.skipped.saturating_add(1);
                continue;
            }
        };
        if !canon_dst_parent.starts_with(&canon_dest_root) {
            summary.skipped = summary.skipped.saturating_add(1);
            continue;
        }

        // If a nested package directory has its own lockfile in `dest_path`, verify it matches too.
        if let Some(src_parent) = src_nm.parent()
            && canon_dst_parent != canon_dest_root
            && !nested_lockfiles_match_if_present(src_parent, dst_parent)
        {
            summary.skipped = summary.skipped.saturating_add(1);
            continue;
        }

        if clone_directory_cow(&src_nm, &dst_nm).await {
            summary.cloned = summary.cloned.saturating_add(1);
        } else {
            summary.skipped = summary.skipped.saturating_add(1);
        }
    }

    summary
}

/// Verifies that at least one common lockfile exists in `dest_path`, and every lockfile present
/// in `dest_path` has identical contents to the corresponding lockfile in `repo_root`.
pub(crate) fn lockfiles_match(repo_root: &Path, dest_path: &Path) -> bool {
    let mut matched_count: usize = 0;
    for name in LOCKFILE_NAMES {
        let dest_file = dest_path.join(name);
        let dest_meta = match fs::symlink_metadata(&dest_file) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if !dest_meta.is_file() {
            return false;
        }
        let src_file = repo_root.join(name);
        let src_meta = match fs::symlink_metadata(&src_file) {
            Ok(meta) => meta,
            Err(_) => return false,
        };
        if !src_meta.is_file() || src_meta.len() != dest_meta.len() {
            return false;
        }
        if !files_have_identical_contents(&src_file, &dest_file) {
            return false;
        }
        matched_count = matched_count.saturating_add(1);
    }
    matched_count > 0
}

/// For nested workspace directories (e.g. `apps/web`), returns `true` if no lockfiles exist in
/// `dest_dir` (normal root-lockfile monorepo) OR if every lockfile in `dest_dir` matches `src_dir`.
fn nested_lockfiles_match_if_present(src_dir: &Path, dest_dir: &Path) -> bool {
    let mut saw_any = false;
    for name in LOCKFILE_NAMES {
        let dest_file = dest_dir.join(name);
        if fs::symlink_metadata(&dest_file).is_ok() {
            saw_any = true;
            break;
        }
    }
    if !saw_any {
        return true;
    }
    lockfiles_match(src_dir, dest_dir)
}

fn files_have_identical_contents(left: &Path, right: &Path) -> bool {
    let Some(left_hash) = file_sha256(left) else {
        return false;
    };
    let Some(right_hash) = file_sha256(right) else {
        return false;
    };
    left_hash == right_hash
}

fn file_sha256(path: &Path) -> Option<[u8; 32]> {
    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return None,
    };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let read_len = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        let Some(chunk) = buf.get(..read_len) else {
            return None;
        };
        hasher.update(chunk);
    }
    Some(hasher.finalize().into())
}

/// Discovers `node_modules` directories inside `repo_root` up to `max_depth` levels deep
/// (depth 1 = `node_modules`, depth 3 = `apps/<pkg>/node_modules`), without descending into
/// `.git`, `node_modules`, or symlinked directories.
pub(crate) fn discover_node_modules_dirs(repo_root: &Path, max_depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if max_depth == 0 {
        return found;
    }

    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((PathBuf::new(), 0));

    while let Some((rel_dir, depth)) = queue.pop_front() {
        if depth >= max_depth || found.len() >= MAX_NODE_MODULES_DIRS {
            break;
        }
        let abs_dir = if rel_dir.as_os_str().is_empty() {
            repo_root.to_path_buf()
        } else {
            repo_root.join(&rel_dir)
        };
        let entries = match fs::read_dir(&abs_dir) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry_res in entries {
            if found.len() >= MAX_NODE_MODULES_DIRS {
                break;
            }
            let Ok(entry) = entry_res else {
                continue;
            };
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                // Skips files and symlinks (file_type does not follow symlinks).
                continue;
            }
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let child_rel = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                rel_dir.join(&name)
            };
            if name == "node_modules" {
                found.push(child_rel);
                continue;
            }
            let next_depth = depth.saturating_add(1);
            if next_depth < max_depth {
                queue.push_back((child_rel, next_depth));
            }
        }
    }

    found.sort();
    found
}

/// Clones `src` to `dst` using OS copy-on-write cloning without ever falling back to a full copy.
/// Cleans up any partial `dst` directory on error or timeout.
#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn clone_directory_cow(src: &Path, dst: &Path) -> bool {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt as _;
    use tokio::process::Command;

    let mut cmd = Command::new("cp");
    #[cfg(target_os = "macos")]
    {
        // APFS clonefile copy-on-write; fails fast on non-APFS or cross-device targets.
        cmd.arg("-cR").arg("--").arg(src).arg(dst);
    }
    #[cfg(target_os = "linux")]
    {
        // Btrfs/XFS reflink copy-on-write; `--reflink=always` fails fast without byte copying.
        cmd.arg("--reflink=always")
            .arg("-R")
            .arg("--")
            .arg(src)
            .arg(dst);
    }
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::piped());
    cmd.kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            tracing::warn!("Failed to spawn CoW cp for '{}': {err}", dst.display());
            return false;
        }
    };

    let stderr_handle = child.stderr.take().map(|mut pipe| {
        tokio::spawn(async move {
            let mut captured = Vec::new();
            let mut scratch = [0u8; 1024];
            loop {
                match pipe.read(&mut scratch).await {
                    Ok(0) => break,
                    Ok(n) => {
                        if captured.len() < MAX_CLONE_STDERR_BYTES {
                            let remaining = MAX_CLONE_STDERR_BYTES.saturating_sub(captured.len());
                            let take_len = n.min(remaining);
                            if let Some(slice) = scratch.get(..take_len) {
                                captured.extend_from_slice(slice);
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            captured
        })
    });

    let wait_result = tokio::time::timeout(NODE_MODULES_CLONE_TIMEOUT, child.wait()).await;
    match wait_result {
        Ok(Ok(status)) if status.success() => {
            if let Some(handle) = stderr_handle {
                let _ = handle.await;
            }
            true
        }
        Ok(Ok(status)) => {
            let stderr_bytes = match stderr_handle {
                Some(handle) => match handle.await {
                    Ok(bytes) => bytes,
                    Err(_) => Vec::new(),
                },
                None => Vec::new(),
            };
            cleanup_partial_dir(dst);
            tracing::debug!(
                status = ?status.code(),
                dst = %dst.display(),
                stderr = %String::from_utf8_lossy(&stderr_bytes).trim(),
                "CoW node_modules clone did not succeed"
            );
            false
        }
        Ok(Err(err)) => {
            if let Some(handle) = stderr_handle {
                handle.abort();
            }
            cleanup_partial_dir(dst);
            tracing::warn!("Failed waiting for CoW cp on '{}': {err}", dst.display());
            false
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            if let Some(handle) = stderr_handle {
                handle.abort();
            }
            cleanup_partial_dir(dst);
            tracing::warn!(
                timeout_secs = NODE_MODULES_CLONE_TIMEOUT.as_secs(),
                dst = %dst.display(),
                "CoW node_modules clone timed out"
            );
            false
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
async fn clone_directory_cow(_src: &Path, _dst: &Path) -> bool {
    false
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn cleanup_partial_dir(dst: &Path) {
    if let Ok(meta) = fs::symlink_metadata(dst) {
        if meta.file_type().is_dir() {
            if let Err(err) = fs::remove_dir_all(dst) {
                tracing::warn!(
                    "Failed cleaning up partial cloned directory '{}': {err}",
                    dst.display()
                );
            }
        } else if let Err(err) = fs::remove_file(dst) {
            tracing::warn!(
                "Failed cleaning up partial cloned entry '{}': {err}",
                dst.display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::create_worktree;
    use tempfile::TempDir;

    fn test_env() -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        env.insert("GIT_AUTHOR_NAME".to_string(), "Test Author".to_string());
        env.insert(
            "GIT_AUTHOR_EMAIL".to_string(),
            "test@example.com".to_string(),
        );
        env.insert(
            "GIT_COMMITTER_NAME".to_string(),
            "Test Committer".to_string(),
        );
        env.insert(
            "GIT_COMMITTER_EMAIL".to_string(),
            "test@example.com".to_string(),
        );
        env
    }

    async fn init_temp_repo() -> (TempDir, PathBuf, GitRunner, BTreeMap<String, String>) {
        let dir = match TempDir::new() {
            Ok(d) => d,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let repo_path = dir.path().join("repo");
        if let Err(err) = fs::create_dir_all(&repo_path) {
            panic!("failed to create repo dir: {err}");
        }
        let runner = GitRunner::new();
        let env = test_env();
        if let Err(err) = runner
            .run_ok(
                &repo_path,
                &env,
                &["init", "-b", "main"],
                false,
                DEFAULT_GIT_READ_TIMEOUT,
            )
            .await
        {
            panic!("git init failed: {err}");
        }
        (dir, repo_path, runner, env)
    }

    async fn commit_all(
        runner: &GitRunner,
        repo_path: &Path,
        env: &BTreeMap<String, String>,
        message: &str,
    ) {
        if let Err(err) = runner
            .run_ok(
                repo_path,
                env,
                &["add", "-A"],
                false,
                DEFAULT_GIT_READ_TIMEOUT,
            )
            .await
        {
            panic!("git add failed: {err}");
        }
        if let Err(err) = runner
            .run_ok(
                repo_path,
                env,
                &[
                    "-c",
                    "user.name=KingsCode Test",
                    "-c",
                    "user.email=test@kingscode.invalid",
                    "commit",
                    "-m",
                    message,
                    "--no-gpg-sign",
                ],
                false,
                DEFAULT_GIT_READ_TIMEOUT,
            )
            .await
        {
            panic!("git commit failed: {err}");
        }
    }

    fn write_test_file(path: &Path, contents: &str) {
        if let Some(parent) = path.parent()
            && let Err(err) = fs::create_dir_all(parent)
        {
            panic!("create_dir_all '{}' failed: {err}", parent.display());
        }
        if let Err(err) = fs::write(path, contents) {
            panic!("write '{}' failed: {err}", path.display());
        }
    }

    fn read_test_file(path: &Path) -> String {
        match fs::read_to_string(path) {
            Ok(s) => s,
            Err(err) => panic!("read '{}' failed: {err}", path.display()),
        }
    }

    #[tokio::test]
    async fn worktreeinclude_copies_matching_ignored_files_and_blocks_escaping_symlinks() {
        let (tmp, repo, runner, env) = init_temp_repo().await;

        // Tracked files + .gitignore + .worktreeinclude
        write_test_file(
            &repo.join(".gitignore"),
            ".env\n.env.*\n.npmrc\nsecrets/\n*.log\nignored_escape.env\n",
        );
        write_test_file(
            &repo.join(".worktreeinclude"),
            "# local secrets\n\n.env\n.env.local\n.npmrc\napps/*/.env\nsecrets/\n!secrets/skip.txt\nignored_escape.env\n",
        );
        write_test_file(&repo.join("apps/web/index.ts"), "export const x = 1;\n");
        write_test_file(&repo.join("README.md"), "hello\n");
        commit_all(&runner, &repo, &env, "initial commit").await;

        // Ignored files matching .worktreeinclude
        write_test_file(&repo.join(".env"), "ROOT_SECRET=123\n");
        write_test_file(&repo.join(".env.local"), "LOCAL_SECRET=456\n");
        write_test_file(&repo.join(".npmrc"), "//registry/:_authToken=tok\n");
        write_test_file(&repo.join("apps/web/.env"), "WEB_SECRET=789\n");
        write_test_file(&repo.join("secrets/api.key"), "KEY_DATA\n");
        write_test_file(&repo.join("secrets/skip.txt"), "NEGATED\n");

        // Ignored file NOT matching .worktreeinclude
        write_test_file(&repo.join("debug.log"), "noisy log\n");
        write_test_file(&repo.join(".env.staging"), "STAGING=0\n");

        // Outside file + escaping symlink inside repo
        let outside_file = tmp.path().join("outside_secret.txt");
        write_test_file(&outside_file, "DO_NOT_COPY\n");
        #[cfg(unix)]
        if let Err(err) = std::os::unix::fs::symlink(&outside_file, repo.join("ignored_escape.env"))
        {
            panic!("failed to create symlink: {err}");
        }

        let worktrees_base = tmp.path().join("worktrees");
        let created = match create_worktree(
            &runner,
            &repo,
            &env,
            &worktrees_base,
            "thread_include_test",
            "main",
            Some("feat-include"),
            None,
            None,
            false,
        )
        .await
        {
            Ok(wt) => wt,
            Err(err) => panic!("create_worktree failed: {err}"),
        };
        let wt_path = PathBuf::from(&created.path);

        assert_eq!(read_test_file(&wt_path.join(".env")), "ROOT_SECRET=123\n");
        assert_eq!(
            read_test_file(&wt_path.join(".env.local")),
            "LOCAL_SECRET=456\n"
        );
        assert_eq!(
            read_test_file(&wt_path.join(".npmrc")),
            "//registry/:_authToken=tok\n"
        );
        assert_eq!(
            read_test_file(&wt_path.join("apps/web/.env")),
            "WEB_SECRET=789\n"
        );
        assert_eq!(
            read_test_file(&wt_path.join("secrets/api.key")),
            "KEY_DATA\n"
        );

        // Negated, non-matching, and escaping symlink files must NOT be copied.
        assert!(!wt_path.join("secrets/skip.txt").exists());
        assert!(!wt_path.join("debug.log").exists());
        assert!(!wt_path.join(".env.staging").exists());
        assert!(fs::symlink_metadata(wt_path.join("ignored_escape.env")).is_err());
    }

    #[tokio::test]
    async fn worktreeinclude_selective_ignored_dir_descent_and_preserves_existing_dest_files() {
        let (tmp, repo, runner, env) = init_temp_repo().await;

        write_test_file(&repo.join(".gitignore"), "secrets/\n.env\n");
        write_test_file(
            &repo.join(".worktreeinclude"),
            "secrets/nested/token.env\n.env\n.git/config\n",
        );
        write_test_file(&repo.join("README.md"), "repo\n");
        commit_all(&runner, &repo, &env, "initial commit").await;

        write_test_file(&repo.join("secrets/nested/token.env"), "TOKEN=abc\n");
        write_test_file(&repo.join("secrets/other.txt"), "SHOULD_SKIP\n");
        write_test_file(&repo.join(".env"), "FROM_REPO=1\n");

        // Pre-populate a manual destination directory to test direct copy_worktree_include_files
        // preserving already-existing files in dest_path.
        let manual_dest = tmp.path().join("manual_dest");
        write_test_file(&manual_dest.join(".env"), "EXISTING_DEST=1\n");

        let summary = copy_worktree_include_files(&runner, &repo, &manual_dest, &env).await;
        assert_eq!(summary.copied, 1);
        assert_eq!(
            read_test_file(&manual_dest.join("secrets/nested/token.env")),
            "TOKEN=abc\n"
        );
        assert!(!manual_dest.join("secrets/other.txt").exists());
        // Must never overwrite an already-existing file in dest_path.
        assert_eq!(
            read_test_file(&manual_dest.join(".env")),
            "EXISTING_DEST=1\n"
        );
        // Must never touch `.git`.
        assert!(!manual_dest.join(".git/config").exists());
    }

    #[test]
    fn safe_relative_path_rejects_traversal_and_git_dir() {
        assert!(is_safe_relative_path(Path::new(".env")));
        assert!(is_safe_relative_path(Path::new("apps/web/.env")));
        assert!(!is_safe_relative_path(Path::new("")));
        assert!(!is_safe_relative_path(Path::new("../outside")));
        assert!(!is_safe_relative_path(Path::new("apps/../../outside")));
        assert!(!is_safe_relative_path(Path::new("/etc/passwd")));
        assert!(!is_safe_relative_path(Path::new(".git/config")));
        assert!(!is_safe_relative_path(Path::new("sub/.git/HEAD")));
    }

    #[test]
    fn lockfile_matching_requires_at_least_one_and_rejects_mismatches() {
        let tmp = match TempDir::new() {
            Ok(d) => d,
            Err(err) => panic!("tempdir failed: {err}"),
        };
        let src = tmp.path().join("src");
        let dst = tmp.path().join("dst");
        if let Err(err) = fs::create_dir_all(&src) {
            panic!("mkdir src failed: {err}");
        }
        if let Err(err) = fs::create_dir_all(&dst) {
            panic!("mkdir dst failed: {err}");
        }

        // Missing lockfiles in both -> false
        assert!(!lockfiles_match(&src, &dst));

        // Lockfile only in src -> false
        write_test_file(&src.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n");
        assert!(!lockfiles_match(&src, &dst));

        // Matching lockfile in both -> true
        write_test_file(&dst.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n");
        assert!(lockfiles_match(&src, &dst));

        // Mismatched lockfile contents -> false
        write_test_file(&dst.join("pnpm-lock.yaml"), "lockfileVersion: '9.1'\n");
        assert!(!lockfiles_match(&src, &dst));

        // Restore match, add second lockfile only in dst -> false
        write_test_file(&dst.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n");
        write_test_file(&dst.join("package-lock.json"), "{\"lockfileVersion\":3}\n");
        assert!(!lockfiles_match(&src, &dst));

        // Matching both lockfiles -> true
        write_test_file(&src.join("package-lock.json"), "{\"lockfileVersion\":3}\n");
        assert!(lockfiles_match(&src, &dst));
    }

    #[test]
    fn discover_node_modules_respects_depth_and_skips_nested_and_git() {
        let tmp = match TempDir::new() {
            Ok(d) => d,
            Err(err) => panic!("tempdir failed: {err}"),
        };
        let root = tmp.path();

        write_test_file(&root.join("node_modules/pkg/index.js"), "");
        write_test_file(&root.join("node_modules/pkg/node_modules/nested/a.js"), "");
        write_test_file(&root.join("apps/web/node_modules/react/index.js"), "");
        write_test_file(&root.join("packages/ui/node_modules/clsx/index.js"), "");
        write_test_file(&root.join("a/b/c/node_modules/too_deep/index.js"), "");
        write_test_file(&root.join(".git/node_modules/ignored/index.js"), "");

        let discovered = discover_node_modules_dirs(root, MAX_NODE_MODULES_DEPTH);
        assert_eq!(
            discovered,
            vec![
                PathBuf::from("apps/web/node_modules"),
                PathBuf::from("node_modules"),
                PathBuf::from("packages/ui/node_modules"),
            ]
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn macos_apfs_clones_node_modules_when_lockfile_matches_and_skips_on_mismatch() {
        let (tmp, repo, runner, env) = init_temp_repo().await;

        write_test_file(&repo.join(".gitignore"), "node_modules/\n");
        write_test_file(&repo.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n");
        write_test_file(&repo.join("apps/web/package.json"), "{\"name\":\"web\"}\n");
        commit_all(&runner, &repo, &env, "initial commit").await;

        // Populate root and workspace node_modules in repo_root (including a pnpm-style symlink).
        write_test_file(
            &repo.join("node_modules/.pnpm/demo@1.0.0/node_modules/demo/index.js"),
            "module.exports = 'ok';\n",
        );
        if let Err(err) = std::os::unix::fs::symlink(
            ".pnpm/demo@1.0.0/node_modules/demo",
            repo.join("node_modules/demo"),
        ) {
            panic!("failed creating pnpm symlink: {err}");
        }
        write_test_file(
            &repo.join("apps/web/node_modules/local-dep/index.js"),
            "module.exports = 'web';\n",
        );

        let worktrees_base = tmp.path().join("worktrees");
        let created_matching = match create_worktree(
            &runner,
            &repo,
            &env,
            &worktrees_base,
            "thread_nm_match",
            "main",
            Some("feat-nm-match"),
            None,
            None,
            false,
        )
        .await
        {
            Ok(wt) => wt,
            Err(err) => panic!("create_worktree matching failed: {err}"),
        };
        let wt_matching = PathBuf::from(&created_matching.path);
        assert_eq!(
            read_test_file(&wt_matching.join("node_modules/demo/index.js")),
            "module.exports = 'ok';\n"
        );
        let link_meta = match fs::symlink_metadata(wt_matching.join("node_modules/demo")) {
            Ok(m) => m,
            Err(err) => panic!("symlink_metadata failed: {err}"),
        };
        assert!(link_meta.file_type().is_symlink());
        assert_eq!(
            read_test_file(&wt_matching.join("apps/web/node_modules/local-dep/index.js")),
            "module.exports = 'web';\n"
        );

        // Now modify the lockfile in repo_root without committing so it diverges from `main`.
        write_test_file(&repo.join("pnpm-lock.yaml"), "lockfileVersion: '9.9'\n");
        let created_mismatch = match create_worktree(
            &runner,
            &repo,
            &env,
            &worktrees_base,
            "thread_nm_mismatch",
            "main",
            Some("feat-nm-mismatch"),
            None,
            None,
            false,
        )
        .await
        {
            Ok(wt) => wt,
            Err(err) => panic!("create_worktree mismatch failed: {err}"),
        };
        let wt_mismatch = PathBuf::from(&created_mismatch.path);
        assert!(!wt_mismatch.join("node_modules").exists());
        assert!(!wt_mismatch.join("apps/web/node_modules").exists());
    }
}
