//! Debounced worktree + linked gitdir (`HEAD`, `index`, `refs`) watcher
//! driving live VCS status updates over WebSocket subscriptions.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::{Mutex, RwLock};
use tokio::sync::{broadcast, mpsc};
use tracing::debug;

use crate::runner::{DEFAULT_GIT_READ_TIMEOUT, GitRunner};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(200);
/// Least time between two notifications for one worktree. Each notification makes every
/// subscriber run a full status refresh (about ten `git` processes), so steady churn such as a
/// build writing files must not trigger one per debounce window.
const MIN_NOTIFY_INTERVAL: Duration = Duration::from_secs(1);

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
        // A deleted path reads as a file; its ignored parent directories still match.
        self.matcher
            .read()
            .matched_path_or_any_parents(relative, path.is_dir())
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

/// Whether a filesystem event for `path` can change what `git status` reports.
fn is_relevant_event_path(
    path: &Path,
    git_dirs: &[PathBuf],
    ignore_rules: Option<&IgnoreRules>,
) -> bool {
    // Object and pack writes churn during fetches and commits; HEAD, index and refs carry the change.
    // Compare components, not text, so Windows `\` separators match too.
    let in_objects_dir = path
        .components()
        .zip(path.components().skip(1))
        .any(|(parent, child)| parent.as_os_str() == ".git" && child.as_os_str() == "objects")
        || git_dirs
            .iter()
            .any(|dir| path.starts_with(dir.join("objects")));
    if in_objects_dir {
        return false;
    }
    if git_dirs.iter().any(|dir| path.starts_with(dir)) {
        return true;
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

fn normalize_watch_path(path: &Path) -> PathBuf {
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

        // Discover linked gitdir / common git dir before acquiring the mutex across await.
        let mut extra_dirs: Vec<(PathBuf, RecursiveMode)> = Vec::new();
        if let Ok(gd_out) = runner
            .run(
                &canon,
                base_env,
                &["rev-parse", "--git-dir"],
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            && gd_out.success
        {
            let raw_gd = gd_out.stdout_lossy().trim().to_string();
            if !raw_gd.is_empty() {
                let gd_path = if Path::new(&raw_gd).is_absolute() {
                    PathBuf::from(&raw_gd)
                } else {
                    canon.join(&raw_gd)
                };
                if gd_path.exists() {
                    extra_dirs.push((gd_path.clone(), RecursiveMode::NonRecursive));
                    let refs_dir = gd_path.join("refs");
                    if refs_dir.exists() {
                        extra_dirs.push((refs_dir, RecursiveMode::Recursive));
                    }
                }
            }
        }
        // `info/exclude` lives in the common git dir, shared by linked worktrees.
        let mut common_dir: Option<PathBuf> = None;
        if let Ok(common_out) = runner
            .run(
                &canon,
                base_env,
                &["rev-parse", "--git-common-dir"],
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
            && common_out.success
        {
            let raw_common = common_out.stdout_lossy().trim().to_string();
            if !raw_common.is_empty() {
                let common_path = if Path::new(&raw_common).is_absolute() {
                    PathBuf::from(&raw_common)
                } else {
                    canon.join(&raw_common)
                };
                let common_refs = common_path.join("refs");
                if common_refs.exists() {
                    extra_dirs.push((common_refs, RecursiveMode::Recursive));
                }
                common_dir = Some(common_path);
            }
        }

        let ignore_rules = match runner.repo_root(&canon, base_env).await {
            Ok(repo_root) => {
                let exclude_file = common_dir
                    .as_ref()
                    .map(|dir| dir.join("info").join("exclude"));
                Some(Arc::new(IgnoreRules::new(repo_root, exclude_file)))
            }
            Err(_) => None,
        };
        let git_dirs: Vec<PathBuf> = extra_dirs.iter().map(|(dir, _)| dir.clone()).collect();

        let mut guard = self.watched.lock();
        if let Some(existing) = guard.get_mut(&key) {
            existing.ref_count = existing.ref_count.saturating_add(1);
            return Ok(key);
        }

        let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<()>();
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
                    let relevant = event
                        .paths
                        .iter()
                        .any(|p| is_relevant_event_path(p, &git_dirs, ignore_rules.as_deref()));
                    if relevant {
                        let _ = raw_tx.send(());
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
            while raw_rx.recv().await.is_some() {
                tokio::time::sleep(DEBOUNCE_WINDOW).await;
                if let Some(last) = last_notified_at {
                    tokio::time::sleep_until(last + MIN_NOTIFY_INTERVAL).await;
                }
                while raw_rx.try_recv().is_ok() {}
                // Hold notifications while a checkpoint/rollback pauses this worktree so clients
                // never refresh mid-transaction; emit one coalesced refresh once it resumes.
                while is_path_paused(&paused, &watch_path) {
                    tokio::time::sleep(DEBOUNCE_WINDOW).await;
                    while raw_rx.try_recv().is_ok() {}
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
        let relevant = |path: PathBuf| is_relevant_event_path(&path, &git_dirs, Some(&rules));

        assert!(!relevant(root.join("node_modules")));
        assert!(!relevant(root.join("node_modules/pkg/index.js")));
        assert!(!relevant(root.join("build.log")));
        assert!(!relevant(root.join("scratch/notes.txt")));
        assert!(!relevant(git_dir.join("objects/ab/cdef")));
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
}
