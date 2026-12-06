//! Error types for workspace filesystem, Git, and worktree operations.

use thiserror::Error;

/// Structured errors returned by `kingscode-git`.
#[derive(Debug, Clone, Error)]
pub enum GitError {
    #[error("path is outside workspace root: {0}")]
    OutsideRoot(String),
    #[error("invalid Git ref or branch name: {0}")]
    InvalidRef(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("not a Git repository: {0}")]
    NotARepository(String),
    #[error("binary file cannot be opened as text: {0}")]
    BinaryFile(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("git command failed: {0}")]
    CommandFailed(String),
    #[error("git command timed out: {0}")]
    Timeout(String),
    #[error("I/O error: {0}")]
    Io(String),
}
