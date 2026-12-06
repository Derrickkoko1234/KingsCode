//! Hardened Git command runner, confined workspace filesystem/search operations,
//! managed worktrees + setup script execution, live diffing, filesystem/gitdir watchers,
//! per-turn checkpoints with safe rollback, and read-only pull request status.

pub mod checkpoint;
pub mod diff;
pub mod error;
pub mod gh_cli;
pub mod identity;
pub mod pr;
pub mod runner;
pub mod source_control;
pub mod watcher;
pub mod workspace_fs;
pub mod worktree;
pub mod worktree_seed;

pub use checkpoint::{
    CheckpointCaptureResult, CheckpointFileSummary, RollbackConfirmationReason, RollbackOutcome,
    RollbackRequest, capture_checkpoint, compute_checkpoint_files, compute_checkpoint_unified_diff,
    delete_thread_checkpoint_refs, gc_expired_trash, rollback_to_checkpoint,
};
pub use diff::StatusOptions;
pub use error::GitError;
pub use gh_cli::{GhCliOutput, run_gh_cli, validate_gh_cli_args};
pub use pr::{GitPullRequestInfo, PrStatusCache, fetch_pr_status, parse_gh_pr_json};
pub use runner::{GitRunner, RawGitOutput, RepoMetadata};
pub use source_control::{
    CloneJobManager, CloneJobSnapshot, GhAuthAccountInfo, GitRepositoryMetadata,
    PublishRepositoryOutput, PublishRepositoryRequest, SourceControlDiscovery, StartCloneParams,
    ValidatedCloneSource, derive_clone_directory_name, discover_source_control, lookup_repository,
    publish_repository, validate_clone_url, validate_publish_repository_name,
    validate_repository_reference, validate_single_folder_segment,
};
pub use watcher::{WatcherPauseGuard, WorkspaceWatcher};
pub use worktree::{SetupScriptRunner, SetupSnapshotUpdate};
