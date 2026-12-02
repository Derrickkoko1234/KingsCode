//! Short reservations on workspace folders, so a checkpoint file restore never overlaps a turn
//! starting in the same folder.
//!
//! Several threads may work in one folder at once; turn startups never wait on each other. A
//! restore is exclusive over every overlapping folder (the same folder, a symlink alias, a
//! parent or a child): it waits out turn startups already under way, and turn startups (and
//! other restores) wait until it is done.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use tokio::sync::Notify;

/// What a reservation is held for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationKind {
    /// Checkpoint files are being restored into the folder.
    Restore,
    /// A turn is starting in the folder: its checkpoint is taken and its session launched.
    TurnStart,
}

#[derive(Debug)]
struct Held {
    id: u64,
    cwd: PathBuf,
    kind: ReservationKind,
}

/// The reservations currently held, shared by everything that starts turns or restores files.
#[derive(Debug, Default)]
pub struct WorkspaceReservations {
    held: Mutex<Vec<Held>>,
    next_id: AtomicU64,
    released: Notify,
}

/// Holds a reservation until dropped.
#[derive(Debug)]
pub struct WorkspaceReservation {
    owner: Arc<WorkspaceReservations>,
    id: u64,
}

impl Drop for WorkspaceReservation {
    fn drop(&mut self) {
        self.owner.held.lock().retain(|held| held.id != self.id);
        self.owner.released.notify_waiters();
    }
}

impl WorkspaceReservations {
    /// Reserves `cwd` for `kind`, waiting while a conflicting reservation is held.
    pub async fn reserve(
        self: &Arc<Self>,
        cwd: &Path,
        kind: ReservationKind,
    ) -> WorkspaceReservation {
        let cwd = canonicalize(cwd);
        loop {
            // Registered before checking, so a release between the check and the wait is seen.
            let notified = self.released.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut held = self.held.lock();
                if !held
                    .iter()
                    .any(|other| conflicts(other.kind, &other.cwd, kind, &cwd))
                {
                    let id = self.next_id.fetch_add(1, Ordering::Relaxed);
                    held.push(Held {
                        id,
                        cwd: cwd.clone(),
                        kind,
                    });
                    return WorkspaceReservation {
                        owner: Arc::clone(self),
                        id,
                    };
                }
            }
            notified.await;
        }
    }
}

fn conflicts(a_kind: ReservationKind, a: &Path, b_kind: ReservationKind, b: &Path) -> bool {
    (a_kind == ReservationKind::Restore || b_kind == ReservationKind::Restore)
        && (a.starts_with(b) || b.starts_with(a))
}

/// `path` with symlinks resolved. A missing tail (a worktree removed by cleanup) is resolved
/// through its nearest existing ancestor, so a symlink alias above it still compares equal.
fn canonicalize(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(resolved) => resolved,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if parent != path => canonicalize(parent).join(name),
            _ => path.to_path_buf(),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn temp_dir() -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kingscode-reservation-{}", uuid::Uuid::new_v4()));
        if let Err(err) = std::fs::create_dir_all(dir.join("child")) {
            panic!("create temp dir: {err}");
        }
        dir
    }

    async fn is_pending<F: std::future::Future>(future: F) -> bool {
        tokio::time::timeout(Duration::from_millis(50), future)
            .await
            .is_err()
    }

    #[tokio::test]
    async fn turn_starts_in_one_folder_never_wait_on_each_other() {
        let dir = temp_dir();
        let reservations = Arc::new(WorkspaceReservations::default());
        let _first = reservations.reserve(&dir, ReservationKind::TurnStart).await;
        assert!(
            !is_pending(reservations.reserve(&dir, ReservationKind::TurnStart)).await,
            "a second turn start should not wait"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_restore_excludes_turn_starts_in_overlapping_folders_until_released() {
        let dir = temp_dir();
        let reservations = Arc::new(WorkspaceReservations::default());
        let restore = reservations.reserve(&dir, ReservationKind::Restore).await;
        assert!(is_pending(reservations.reserve(&dir, ReservationKind::TurnStart)).await);
        assert!(
            is_pending(reservations.reserve(&dir.join("child"), ReservationKind::TurnStart)).await
        );
        assert!(is_pending(reservations.reserve(&dir, ReservationKind::Restore)).await);

        let waiting = {
            let reservations = Arc::clone(&reservations);
            let dir = dir.clone();
            tokio::spawn(async move {
                let _start = reservations.reserve(&dir, ReservationKind::TurnStart).await;
            })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiting.is_finished());
        drop(restore);
        if tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .is_err()
        {
            panic!("turn start should proceed once the restore is released");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_restore_waits_out_a_turn_start_under_way() {
        let dir = temp_dir();
        let reservations = Arc::new(WorkspaceReservations::default());
        let start = reservations.reserve(&dir, ReservationKind::TurnStart).await;
        assert!(is_pending(reservations.reserve(&dir, ReservationKind::Restore)).await);
        drop(start);
        assert!(!is_pending(reservations.reserve(&dir, ReservationKind::Restore)).await);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn unrelated_folders_do_not_conflict() {
        let dir = temp_dir();
        let other = temp_dir();
        let reservations = Arc::new(WorkspaceReservations::default());
        let _restore = reservations.reserve(&dir, ReservationKind::Restore).await;
        assert!(!is_pending(reservations.reserve(&other, ReservationKind::TurnStart)).await);
        assert!(!is_pending(reservations.reserve(&other, ReservationKind::Restore)).await);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn a_missing_folder_resolves_through_its_existing_parent() {
        let dir = temp_dir();
        let resolved = canonicalize(&dir.join("gone").join("deeper"));
        let parent = match std::fs::canonicalize(&dir) {
            Ok(path) => path,
            Err(err) => panic!("canonicalize: {err}"),
        };
        assert_eq!(resolved, parent.join("gone").join("deeper"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
