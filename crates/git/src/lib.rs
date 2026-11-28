//! Hardened Git command runner, confined workspace filesystem/search operations,
//! managed worktrees + setup script execution, live diffing, and filesystem/gitdir watchers.

pub mod diff;
pub mod error;
pub mod runner;
pub mod watcher;
pub mod workspace_fs;
pub mod worktree;

pub use error::GitError;
pub use runner::GitRunner;
pub use watcher::WorkspaceWatcher;
pub use worktree::{SetupScriptRunner, SetupSnapshotUpdate};
