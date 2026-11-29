//! Hardened Git command runner, confined workspace filesystem/search operations,
//! managed worktrees + setup script execution, live diffing, filesystem/gitdir watchers,
//! per-turn checkpoints with safe rollback, and read-only pull request status.

pub mod checkpoint;
pub mod diff;
pub mod error;
pub mod pr;
pub mod runner;
pub mod watcher;
pub mod workspace_fs;
pub mod worktree;

pub use checkpoint::{
    CheckpointCaptureResult, CheckpointFileSummary, RollbackConfirmationReason, RollbackOutcome,
    RollbackRequest, capture_checkpoint, compute_checkpoint_files, compute_checkpoint_unified_diff,
    delete_thread_checkpoint_refs, gc_expired_trash, rollback_to_checkpoint,
};
pub use error::GitError;
pub use pr::{GitPullRequestInfo, PrStatusCache, fetch_pr_status, parse_gh_pr_json};
pub use runner::{GitRunner, RawGitOutput};
pub use watcher::{WatcherPauseGuard, WorkspaceWatcher};
pub use worktree::{SetupScriptRunner, SetupSnapshotUpdate};
