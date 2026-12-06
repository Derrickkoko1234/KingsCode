//! Debounced worktree + linked gitdir (`HEAD`, `index`, `refs`) watcher
//! driving live VCS status updates over WebSocket subscriptions.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::{Mutex, RwLock};
use tokio::sync::{broadcast, mpsc};
use tracing::debug;

use crate::runner::GitRunner;

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(200);
/// Least time between two notifications for one worktree. Each notification triggers a
/// status refresh, so steady churn such as a build writing files must not trigger one per
/// debounce window.
const MIN_NOTIFY_INTERVAL: Duration = Duration::from_secs(1);

/// Bounded, lock-free coalescing signal (capacity 1) from the synchronous `notify` thread to
/// the async debounce task so event bursts never accumulate in an unbounded queue.
#[derive(Clone)]
struct CoalescingSignalSender {
    tx: mpsc::Sender<()>,
}

impl CoalescingSignalSender {
    fn notify(&self) {
        // Capacity is 1: `Full` means a wakeup is already pending, so dropping is exact coalescing.
        let _ = self.tx.try_send(());
    }
}

struct CoalescingSignalReceiver {
    rx: mpsc::Receiver<()>,
}

impl CoalescingSignalReceiver {
    async fn recv(&mut self) -> Option<()> {
        self.rx.recv().await
    }

    fn drain(&mut self) {
        while self.rx.try_recv().is_ok() {}
    }
}

fn coalescing_signal() -> (CoalescingSignalSender, CoalescingSignalReceiver) {
    let (tx, rx) = mpsc::channel(1);
    (
        CoalescingSignalSender { tx },
        CoalescingSignalReceiver { rx },
    )
}

/// Ignore rules from the repository's root `.gitignore` and `info/exclude`, used to drop
/// filesystem events for ignored paths (`node_modules`, `target`, build output) that cannot
/// change `git status`. Nested `.gitignore` files are not read, which only lets more events
/// through. Rebuilt when a `.gitignore` changes.
struct IgnoreRules {
    repo_root: PathBuf,
    exclude_file: Option<PathBuf>,
    matcher: RwLock<Gitignore>,
}

impl IgnoreRules {
    fn new(repo_root: PathBuf, exclude_file: Option<PathBuf>) -> Self {
        let matcher = build_ignore_matcher(&repo_root, exclude_file.as_deref());
        Self {
            repo_root,
            exclude_file,
            matcher: RwLock::new(matcher),
        }
    }

    fn reload(&self) {
        *self.matcher.write() = build_ignore_matcher(&self.repo_root, self.exclude_file.as_deref());
    }

    fn is_ignored(&self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.repo_root) else {
            return false;
        };
        if relative.as_os_str().is_empty() {
            return false;
        }
        // Check parent directories as dirs and the leaf as a file purely in memory first so paths
        // inside ignored directories (including non-existent/deleted files) avoid `stat()` calls.
        let (is_ignore, is_whitelist) = {
            let matcher = self.matcher.read();
            let leaf_as_file = matcher.matched_path_or_any_parents(relative, false);
            (leaf_as_file.is_ignore(), leaf_as_file.is_whitelist())
        };
        if is_ignore {
            return true;
        }
        if is_whitelist {
            return false;
        }
        if !path.is_dir() {
            return false;
        }
        self.matcher
            .read()
            .matched_path_or_any_parents(relative, true)
            .is_ignore()
    }
}

fn build_ignore_matcher(repo_root: &Path, exclude_file: Option<&Path>) -> Gitignore {
    let mut builder = GitignoreBuilder::new(repo_root);
    // Errors only mean a missing or partly invalid file; whatever parsed still applies.
    let _ = builder.add(repo_root.join(".gitignore"));
    if let Some(exclude) = exclude_file {
        let _ = builder.add(exclude);
    }
    match builder.build() {
        Ok(matcher) => matcher,
        Err(_) => Gitignore::empty(),
    }
}

/// Fast-path check rejecting paths inside `.git/objects` using only path components — no `stat`
/// syscalls.
pub(crate) fn has_fast_path_ignored_component(path: &Path) -> bool {
    path.components()
        .zip(path.components().skip(1))
        .any(|(parent, child)| parent.as_os_str() == ".git" && child.as_os_str() == "objects")
}

/// Whether `path` is a transient or no-op Git internal file (`FETCH_HEAD`, `*.lock`) that does
/// not alter what `git status` reports.
fn is_transient_git_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name == "FETCH_HEAD" || name.ends_with(".lock")
}

/// Whether a filesystem event at `path` may change cached repository metadata (`.git/HEAD`,
/// `.git/config`, `.git/packed-refs`, or anything under `.git/refs`).
pub(crate) fn is_metadata_invalidation_path(
    path: &Path,
    git_dir: Option<&Path>,
    common_dir: Option<&Path>,
) -> bool {
    if is_transient_git_file(path) {
        return false;
    }
    let matches_git_root = |dir: &Path| -> bool {
        let Ok(rel) = path.strip_prefix(dir) else {
            return false;
        };
        let mut components = rel.components();
        match components.next() {
            Some(Component::Normal(first)) => matches!(
                first.to_str(),
                Some("HEAD" | "config" | "packed-refs" | "refs")
            ),
            _ => false,
        }
    };
    if git_dir.is_some_and(matches_git_root) || common_dir.is_some_and(matches_git_root) {
        return true;
    }
    path.components()
        .zip(path.components().skip(1))
        .any(|(parent, child)| {
            parent.as_os_str() == ".git"
                && child
                    .as_os_str()
                    .to_str()
                    .is_some_and(|name| matches!(name, "HEAD" | "config" | "packed-refs" | "refs"))
        })
}

/// Whether a filesystem event for `path` can change what `git status` reports.
fn is_relevant_event_path(
    path: &Path,
    git_dirs: &[PathBuf],
    git_object_dirs: &[PathBuf],
    ignore_rules: Option<&IgnoreRules>,
) -> bool {
    // Object and pack writes churn during fetches and commits; HEAD, index and refs carry the change.
    if git_object_dirs.iter().any(|dir| path.starts_with(dir)) {
        return false;
    }
    if has_fast_path_ignored_component(path) {
        return false;
    }
    if git_dirs.iter().any(|dir| path.starts_with(dir)) {
        return !is_transient_git_file(path);
    }
    match ignore_rules {
        Some(rules) => !rules.is_ignored(path),
        None => true,
    }
}

struct WatchedEntry {
    _watcher: RecommendedWatcher,
    _debounce_task: tokio::task::JoinHandle<()>,
    ref_count: usize,
}

/// Ref-counted pause registry keyed by canonical worktree path.
type PauseMap = Arc<Mutex<HashMap<PathBuf, usize>>>;

pub fn normalize_watch_path(path: &Path) -> PathBuf {
    match dunce::canonicalize(path) {
        Ok(p) => p,
        Err(_) => path.to_path_buf(),
    }
}

/// A watch is paused when any paused path overlaps it: equal to, inside, or containing the
/// watched worktree, so pausing a repo root also silences watchers on its subdirectories.
fn is_path_paused(paused: &PauseMap, watch_path: &Path) -> bool {
    paused.lock().iter().any(|(paused_path, count)| {
        *count > 0 && (watch_path.starts_with(paused_path) || paused_path.starts_with(watch_path))
    })
}

/// Suppresses `vcs.*` change notifications for a worktree while alive (e.g. during a
/// checkpoint capture or rollback). Dropping it resumes notifications; changes observed while
/// paused are coalesced into a single notification after the last guard drops.
#[must_use = "notifications resume as soon as the guard is dropped"]
pub struct WatcherPauseGuard {
    paused: PauseMap,
    key: PathBuf,
}

impl Drop for WatcherPauseGuard {
    fn drop(&mut self) {
        let mut guard = self.paused.lock();
        let remaining = match guard.get_mut(&self.key) {
            Some(count) => {
                *count = count.saturating_sub(1);
                *count
            }
            None => 0,
        };
        if remaining == 0 {
            guard.remove(&self.key);
        }
    }
}

/// Manages ref-counted filesystem + gitdir watchers keyed by normalized `cwd`.
pub struct WorkspaceWatcher {
    watched: Mutex<HashMap<String, WatchedEntry>>,
    tx: broadcast::Sender<String>,
    paused: PauseMap,
}

impl Default for WorkspaceWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceWatcher {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self {
            watched: Mutex::new(HashMap::new()),
            tx,
            paused: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Pauses change notifications for `cwd` until the returned guard is dropped.
    /// Pauses nest: notifications resume only after every guard for the path is dropped.
    pub fn pause(&self, cwd: &Path) -> WatcherPauseGuard {
        let key = normalize_watch_path(cwd);
        {
            let mut guard = self.paused.lock();
            let count = guard.entry(key.clone()).or_insert(0);
            *count = count.saturating_add(1);
        }
        WatcherPauseGuard {
            paused: Arc::clone(&self.paused),
            key,
        }
    }

    /// Returns whether notifications for `cwd` are currently suppressed by a pause guard.
    pub fn is_paused(&self, cwd: &Path) -> bool {
        is_path_paused(&self.paused, &normalize_watch_path(cwd))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }

    /// The folders currently watched (normalized `cwd` keys).
    pub fn watched_keys(&self) -> Vec<String> {
        self.watched.lock().keys().cloned().collect()
    }

    /// Starts (or increments ref-count for) watching `cwd` plus its gitdir & `refs`.
    pub async fn watch(
        &self,
        runner: &GitRunner,
        cwd: &str,
        base_env: &BTreeMap<String, String>,
    ) -> Result<String, crate::GitError> {
        let canon = match dunce::canonicalize(cwd.trim()) {
            Ok(p) => p,
            Err(err) => {
                return Err(crate::GitError::NotFound(format!(
                    "watch path '{}': {err}",
                    cwd.trim()
                )));
            }
        };
        let key = canon.to_string_lossy().into_owned();

        // Discover linked gitdir / common git dir / repo root via the cached metadata lookup
        // before acquiring the watcher mutex across an await.
        let mut extra_dirs: Vec<(PathBuf, RecursiveMode)> = Vec::new();
        let mut git_dir_for_cache: Option<PathBuf> = None;
        let mut common_dir_for_cache: Option<PathBuf> = None;
        let mut ignore_rules: Option<Arc<IgnoreRules>> = None;

        if let Ok(meta) = runner.repo_metadata(&canon, base_env).await {
            if meta.git_dir.exists() {
                extra_dirs.push((meta.git_dir.clone(), RecursiveMode::NonRecursive));
                let refs_dir = meta.git_dir.join("refs");
                if refs_dir.exists() {
                    extra_dirs.push((refs_dir, RecursiveMode::Recursive));
                }
            }
            let common_refs = meta.common_dir.join("refs");
            if common_refs.exists() && meta.common_dir != meta.git_dir {
                extra_dirs.push((common_refs, RecursiveMode::Recursive));
            }
            if meta.common_dir != meta.git_dir && meta.common_dir.exists() {
                // Watch common_dir non-recursively so changes to shared `config` or `packed-refs`
                // invalidate cached metadata and refresh worktree status.
                extra_dirs.push((meta.common_dir.clone(), RecursiveMode::NonRecursive));
            }
            let exclude_file = Some(meta.common_dir.join("info").join("exclude"));
            ignore_rules = Some(Arc::new(IgnoreRules::new(meta.toplevel, exclude_file)));
            git_dir_for_cache = Some(meta.git_dir);
            common_dir_for_cache = Some(meta.common_dir);
        }

        let git_dirs: Vec<PathBuf> = extra_dirs.iter().map(|(dir, _)| dir.clone()).collect();
        let git_object_dirs: Vec<PathBuf> =
            git_dirs.iter().map(|dir| dir.join("objects")).collect();
        let metadata_cache = runner.metadata_cache_handle();

        let mut guard = self.watched.lock();
        if let Some(existing) = guard.get_mut(&key) {
            existing.ref_count = existing.ref_count.saturating_add(1);
            return Ok(key);
        }

        let (signal_tx, mut signal_rx) = coalescing_signal();
        let watch_root_for_cb = canon.clone();
        let mut watcher =
            match notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
                if let Ok(event) = res {
                    if let Some(rules) = ignore_rules.as_deref()
                        && event
                            .paths
                            .iter()
                            .any(|p| p.file_name().is_some_and(|name| name == ".gitignore"))
                    {
                        rules.reload();
                    }
                    if event.paths.iter().any(|p| {
                        is_metadata_invalidation_path(
                            p,
                            git_dir_for_cache.as_deref(),
                            common_dir_for_cache.as_deref(),
                        )
                    }) {
                        match (
                            git_dir_for_cache.as_deref(),
                            common_dir_for_cache.as_deref(),
                        ) {
                            (Some(gd), Some(cd)) => metadata_cache.invalidate_for_git_dirs(gd, cd),
                            _ => metadata_cache.invalidate_for_path(&watch_root_for_cb),
                        }
                    }
                    let relevant = event.paths.iter().any(|p| {
                        is_relevant_event_path(
                            p,
                            &git_dirs,
                            &git_object_dirs,
                            ignore_rules.as_deref(),
                        )
                    });
                    if relevant {
                        signal_tx.notify();
                    }
                }
            }) {
                Ok(w) => w,
                Err(err) => return Err(crate::GitError::Io(format!("create fs watcher: {err}"))),
            };

        if let Err(err) = watcher.watch(&canon, RecursiveMode::Recursive) {
            return Err(crate::GitError::Io(format!(
                "watch worktree '{}': {err}",
                canon.display()
            )));
        }
        for (dir, mode) in extra_dirs {
            if let Err(err) = watcher.watch(&dir, mode) {
                debug!(path = %dir.display(), error = %err, "failed to watch auxiliary git dir");
            }
        }

        let tx_out = self.tx.clone();
        let notify_key = key.clone();
        let paused = Arc::clone(&self.paused);
        let watch_path = canon.clone();
        let debounce_task = tokio::spawn(async move {
            let mut last_notified_at: Option<tokio::time::Instant> = None;
            while signal_rx.recv().await.is_some() {
                tokio::time::sleep(DEBOUNCE_WINDOW).await;
                if let Some(last) = last_notified_at {
                    tokio::time::sleep_until(last + MIN_NOTIFY_INTERVAL).await;
                }
                signal_rx.drain();
                // Hold notifications while a checkpoint/rollback/fetch pauses this worktree so
                // clients never refresh mid-transaction; emit one coalesced refresh once resumed.
                while is_path_paused(&paused, &watch_path) {
                    tokio::time::sleep(DEBOUNCE_WINDOW).await;
                    signal_rx.drain();
                }
                last_notified_at = Some(tokio::time::Instant::now());
                let _ = tx_out.send(notify_key.clone());
            }
        });

        guard.insert(
            key.clone(),
            WatchedEntry {
                _watcher: watcher,
                _debounce_task: debounce_task,
                ref_count: 1,
            },
        );
        Ok(key)
    }

    pub fn unwatch(&self, normalized_key: &str) {
        let mut guard = self.watched.lock();
        let should_remove = match guard.get_mut(normalized_key) {
            Some(entry) => {
                entry.ref_count = entry.ref_count.saturating_sub(1);
                entry.ref_count == 0
            }
            None => false,
        };
        if should_remove && let Some(entry) = guard.remove(normalized_key) {
            entry._debounce_task.abort();
        }
    }

    pub fn shutdown_all(&self) {
        let mut guard = self.watched.lock();
        for (_, entry) in guard.drain() {
            entry._debounce_task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignored_paths_are_not_relevant_but_git_dir_and_tracked_paths_are() {
        let repo = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let root = repo.path().to_path_buf();
        let git_dir = root.join(".git");
        for dir in [
            git_dir.join("info"),
            root.join("node_modules/pkg"),
            root.join("src"),
        ] {
            if let Err(err) = std::fs::create_dir_all(&dir) {
                panic!("create {}: {err}", dir.display());
            }
        }
        if let Err(err) = std::fs::write(root.join(".gitignore"), "node_modules/\n*.log\n") {
            panic!("write .gitignore: {err}");
        }
        if let Err(err) = std::fs::write(git_dir.join("info/exclude"), "scratch/\n") {
            panic!("write exclude: {err}");
        }
        let rules = IgnoreRules::new(root.clone(), Some(git_dir.join("info/exclude")));
        let git_dirs = vec![git_dir.clone()];
        let git_object_dirs = vec![git_dir.join("objects")];
        let relevant = |path: PathBuf| {
            is_relevant_event_path(&path, &git_dirs, &git_object_dirs, Some(&rules))
        };

        assert!(!relevant(root.join("node_modules")));
        assert!(!relevant(root.join("node_modules/pkg/index.js")));
        assert!(!relevant(root.join("build.log")));
        assert!(!relevant(root.join("scratch/notes.txt")));
        assert!(!relevant(git_dir.join("objects/ab/cdef")));
        assert!(!relevant(git_dir.join("FETCH_HEAD")));
        assert!(!relevant(git_dir.join("index.lock")));
        assert!(relevant(root.join("src/main.rs")));
        assert!(relevant(root.join(".gitignore")));
        assert!(relevant(git_dir.join("index")));
        assert!(relevant(git_dir.join("HEAD")));

        // A new rule applies once the rules are reloaded after `.gitignore` changes.
        if let Err(err) = std::fs::write(root.join(".gitignore"), "node_modules/\n*.log\nsrc/\n") {
            panic!("rewrite .gitignore: {err}");
        }
        rules.reload();
        assert!(!relevant(root.join("src/main.rs")));
    }

    #[test]
    fn tracked_build_target_dist_paths_are_relevant_when_not_gitignored() {
        let repo = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let root = repo.path().to_path_buf();
        let git_dir = root.join(".git");
        if let Err(err) = std::fs::create_dir_all(&git_dir) {
            panic!("create .git: {err}");
        }
        if let Err(err) = std::fs::write(root.join(".gitignore"), "*.log\n") {
            panic!("write .gitignore: {err}");
        }
        let rules = IgnoreRules::new(root.clone(), None);
        let git_dirs = vec![git_dir.clone()];
        let git_object_dirs = vec![git_dir.join("objects")];
        let relevant = |rel: &str| {
            is_relevant_event_path(&root.join(rel), &git_dirs, &git_object_dirs, Some(&rules))
        };

        for tracked in [
            "scripts/build/ci.sh",
            "src/target/mod.rs",
            "scripts/build",
            "dist/bundle.js",
        ] {
            assert!(relevant(tracked), "expected {tracked} to be relevant");
        }
    }

    #[test]
    fn gitignore_rejects_heavy_paths_without_existing_on_disk() {
        let repo = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let root = repo.path().to_path_buf();
        let git_dir = root.join(".git");
        if let Err(err) = std::fs::create_dir_all(&git_dir) {
            panic!("create .git: {err}");
        }
        if let Err(err) = std::fs::write(
            root.join(".gitignore"),
            "node_modules/\ntarget/\ndist/\n.next/\nbuild/\n",
        ) {
            panic!("write .gitignore: {err}");
        }
        let rules = IgnoreRules::new(root.clone(), None);
        let git_dirs = vec![git_dir.clone()];
        let git_object_dirs = vec![git_dir.join("objects")];
        let relevant = |rel: &str| {
            is_relevant_event_path(&root.join(rel), &git_dirs, &git_object_dirs, Some(&rules))
        };

        for ignored in [
            "node_modules/pkg/index.js",
            "target/debug/deps/libfoo.rlib",
            "dist/bundle.js",
            ".next/cache/chunk.js",
            "build/output.o",
            "packages/web/node_modules/react/index.js",
        ] {
            assert!(
                !relevant(ignored),
                "expected {ignored} to be rejected from .gitignore without disk stat"
            );
        }
    }

    #[test]
    fn fast_path_filter_rejects_git_objects_only() {
        let root = Path::new("/tmp/build/my-repo");
        assert!(has_fast_path_ignored_component(
            &root.join(".git/objects/pack/pack-123.idx"),
        ));
        for allowed in [
            "src/main.rs",
            "build.rs",
            "scripts/build/ci.sh",
            "src/target/mod.rs",
            "dist/bundle.js",
            ".git/HEAD",
        ] {
            assert!(
                !has_fast_path_ignored_component(&root.join(allowed)),
                "did not expect fast-path ignore for {allowed}"
            );
        }
    }

    #[test]
    fn metadata_invalidation_path_matches_head_config_and_refs_only() {
        let git_dir = Path::new("/repo/.git/worktrees/wt1");
        let common_dir = Path::new("/repo/.git");
        assert!(is_metadata_invalidation_path(
            &git_dir.join("HEAD"),
            Some(git_dir),
            Some(common_dir)
        ));
        assert!(is_metadata_invalidation_path(
            &common_dir.join("config"),
            Some(git_dir),
            Some(common_dir)
        ));
        assert!(is_metadata_invalidation_path(
            &common_dir.join("refs/heads/main"),
            Some(git_dir),
            Some(common_dir)
        ));
        assert!(is_metadata_invalidation_path(
            &common_dir.join("packed-refs"),
            Some(git_dir),
            Some(common_dir)
        ));
        assert!(!is_metadata_invalidation_path(
            &git_dir.join("index"),
            Some(git_dir),
            Some(common_dir)
        ));
        assert!(!is_metadata_invalidation_path(
            &common_dir.join("objects/ab/cdef"),
            Some(git_dir),
            Some(common_dir)
        ));
        assert!(!is_metadata_invalidation_path(
            &common_dir.join("FETCH_HEAD"),
            Some(git_dir),
            Some(common_dir)
        ));
        assert!(!is_metadata_invalidation_path(
            &common_dir.join("config.lock"),
            Some(git_dir),
            Some(common_dir)
        ));
        assert!(!is_metadata_invalidation_path(
            Path::new("/repo/src/lib.rs"),
            Some(git_dir),
            Some(common_dir)
        ));
    }

    #[tokio::test]
    async fn coalescing_signal_collapses_bursts_to_single_wakeup() {
        let (tx, mut rx) = coalescing_signal();
        for _ in 0..10_000 {
            tx.notify();
        }
        assert_eq!(rx.recv().await, Some(()));
        // Channel must now be empty because all 10,000 bursts collapsed into slot 1.
        assert!(
            tokio::time::timeout(Duration::from_millis(20), rx.recv())
                .await
                .is_err()
        );
        // Subsequent notify after drain wakes cleanly, and dropping sender closes receiver.
        tx.notify();
        rx.drain();
        tx.notify();
        assert_eq!(rx.recv().await, Some(()));
        drop(tx);
        assert_eq!(rx.recv().await, None);
    }
}
