//! Debounced worktree + linked gitdir (`HEAD`, `index`, `refs`) watcher
//! driving live VCS status updates over WebSocket subscriptions.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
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

/// Manages ref-counted filesystem + gitdir watchers keyed by normalized `cwd`.
pub struct WorkspaceWatcher {
    watched: Mutex<HashMap<String, WatchedEntry>>,
    tx: broadcast::Sender<String>,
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
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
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
        let mut watcher = match notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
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
        let debounce_task = tokio::spawn(async move {
            while raw_rx.recv().await.is_some() {
                tokio::time::sleep(DEBOUNCE_WINDOW).await;
                while raw_rx.try_recv().is_ok() {}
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
        if should_remove
            && let Some(entry) = guard.remove(normalized_key)
        {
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
