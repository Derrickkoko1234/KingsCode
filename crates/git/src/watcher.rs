//! Debounced worktree + linked gitdir (`HEAD`, `index`, `refs`) watcher
//! driving live VCS status updates over WebSocket subscriptions.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use tokio::sync::{broadcast, mpsc};
use tracing::debug;

use crate::runner::{DEFAULT_GIT_READ_TIMEOUT, GitRunner};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(200);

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
            }
        }

        let mut guard = self.watched.lock();
        if let Some(existing) = guard.get_mut(&key) {
            existing.ref_count = existing.ref_count.saturating_add(1);
            return Ok(key);
        }

        let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<()>();
        let mut watcher =
            match notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
                if let Ok(event) = res {
                    let relevant = event.paths.iter().any(|p| {
                        let s = p.to_string_lossy();
                        // Ignore noisy git object pack temp churn unless inside HEAD/index/refs or worktree files.
                        !s.contains("/.git/objects/")
                    });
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
            while raw_rx.recv().await.is_some() {
                tokio::time::sleep(DEBOUNCE_WINDOW).await;
                while raw_rx.try_recv().is_ok() {}
                // Hold notifications while a checkpoint/rollback pauses this worktree so clients
                // never refresh mid-transaction; emit one coalesced refresh once it resumes.
                while is_path_paused(&paused, &watch_path) {
                    tokio::time::sleep(DEBOUNCE_WINDOW).await;
                    while raw_rx.try_recv().is_ok() {}
                }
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
