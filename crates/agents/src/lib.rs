//! Agent runtime abstractions, ACP session actors, and process-group lifecycle management.

pub mod acp;
mod install;
mod login;
pub mod manager;
pub mod probe;
pub mod process;

use kingscode_core::CoreError;
use thiserror::Error;

pub use manager::AgentManager;
pub use probe::probe_acp_agent;

/// Errors returned by `kingscode-agents` orchestration operations.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("core error: {0}")]
    Core(CoreError),
    #[error("thread already has an active turn running")]
    ThreadBusy,
    #[error("another local thread ({0}) is already running in this project; stop it or use a worktree thread")]
    LocalWorkspaceBusy(String),
    #[error("daemon is shutting down")]
    ShuttingDown,
    #[error("agent session actor is unavailable")]
    ActorUnavailable,
    #[error("invalid agent state: {0}")]
    InvalidState(String),
    /// A sign-in or sign-out failure, worded for the user.
    #[error("{0}")]
    SignIn(String),
    /// A managed agent install or removal failure, worded for the user.
    #[error("{0}")]
    Install(String),
}
