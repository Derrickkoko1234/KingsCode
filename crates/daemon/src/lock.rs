//! Exclusive advisory file lock (`daemon.lock`) preventing concurrent daemon
//! instances from corrupting SQLite or Git worktrees.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use fs4::fs_std::FileExt;

use crate::DaemonError;

const LOCK_FILENAME: &str = "daemon.lock";

/// Holds an exclusive OS advisory lock on `<data_dir>/daemon.lock` for the
/// lifetime of the daemon.
pub struct DaemonLock {
    file: File,
    path: PathBuf,
}

impl DaemonLock {
    /// Acquires `<data_dir>/daemon.lock` exclusively without blocking, failing fast
    /// if another KingsCode instance already owns the workspace data directory.
    pub fn acquire(data_dir: &Path) -> Result<Self, DaemonError> {
        if !data_dir.exists()
            && let Err(err) = fs::create_dir_all(data_dir)
        {
            return Err(DaemonError::Io(format!(
                "failed to create data directory {}: {err}",
                data_dir.display()
            )));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(err) = fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700)) {
                return Err(DaemonError::Io(format!(
                    "failed to set 0700 permissions on {}: {err}",
                    data_dir.display()
                )));
            }
        }

        let lock_path = data_dir.join(LOCK_FILENAME);
        let file = match OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
        {
            Ok(file) => file,
            Err(err) => {
                return Err(DaemonError::Io(format!(
                    "failed to open lock file {}: {err}",
                    lock_path.display()
                )));
            }
        };

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600));
        }

        match file.try_lock_exclusive() {
            Ok(true) => Ok(Self {
                file,
                path: lock_path,
            }),
            Ok(false) => Err(DaemonError::AlreadyRunning(lock_path.display().to_string())),
            Err(err) => Err(DaemonError::Io(format!(
                "failed to lock {}: {err}",
                lock_path.display()
            ))),
        }
    }

    /// Explicitly unlocks `daemon.lock` during graceful shutdown.
    pub fn release(self) {
        drop(self);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for DaemonLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}
