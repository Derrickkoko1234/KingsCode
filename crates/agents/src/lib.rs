//! Agent runtime abstractions, ACP and native Claude Code session actors, per-turn checkpoint
//! hooks, and process-group lifecycle management.

pub mod acp;
pub mod claude;
mod install;
mod login;
pub mod manager;
pub mod mcp_access;
pub mod network_retry;
pub mod probe;
pub mod process;
pub mod skills;
pub mod text_generation;
mod tool_images;
pub mod usage_limit;

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use kingscode_core::{CoreError, CoreStore};
use kingscode_protocol::{CheckpointFileSummary, DurableEvent, Thread, ThreadStatus};
use thiserror::Error;
use tracing::warn;

pub use manager::AgentManager;
pub use mcp_access::{McpGrant, McpGrantFuture, McpLease, McpSessionProvider};
pub use probe::probe_acp_agent;

/// Errors returned by `kingscode-agents` orchestration operations.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("core error: {0}")]
    Core(CoreError),
    #[error("thread already has an active turn running")]
    ThreadBusy,
    /// Another local thread is working in the project folder.
    #[error(
        "\"{title}\" is {} in this project folder. {}, or start this thread in a worktree.",
        if *is_waiting_on_user { "waiting for your answer" } else { "still running" },
        if *is_waiting_on_user { "Answer or stop it" } else { "Stop it" }
    )]
    LocalWorkspaceBusy {
        thread_id: String,
        title: String,
        /// True when the thread waits on an approval or a question rather than working.
        is_waiting_on_user: bool,
    },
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
    /// A provider could not write requested text (such as a commit message), worded for the user.
    #[error("{0}")]
    TextGeneration(String),
}

impl AgentError {
    /// The error for starting a local turn while `busy` already works in the project folder.
    pub fn local_workspace_busy(busy: &Thread) -> Self {
        Self::LocalWorkspaceBusy {
            thread_id: busy.id.clone(),
            title: busy.title.clone(),
            is_waiting_on_user: busy.status == ThreadStatus::WaitingApproval,
        }
    }
}

/// What a pre-turn checkpoint captured (or why it did not, via `status` and `warning`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreCheckpointOutcome {
    pub head_sha: Option<String>,
    pub pre_commit_sha: Option<String>,
    pub pre_index_sha: Option<String>,
    pub pre_ref: Option<String>,
    /// For example `captured`, `aborted` or `failed`.
    pub status: String,
    pub warning: Option<String>,
}

/// What a post-turn checkpoint captured and the files the turn changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostCheckpointOutcome {
    pub post_commit_sha: Option<String>,
    pub post_ref: Option<String>,
    pub files: Vec<CheckpointFileSummary>,
    pub status: String,
    pub warning: Option<String>,
}

/// Boxed future returned by [`TurnCheckpointHook`] methods.
pub type CheckpointFuture<T> = Pin<Box<dyn Future<Output = Option<T>> + Send>>;

/// Snapshots the workspace around each turn. Implemented by the daemon (with Git) so this crate
/// stays independent of `kingscode-git`. Returning `None` records nothing (for example outside
/// a Git repository).
pub trait TurnCheckpointHook: Send + Sync {
    fn before_turn(
        &self,
        thread_id: String,
        turn_id: String,
        cwd: PathBuf,
    ) -> CheckpointFuture<PreCheckpointOutcome>;

    fn after_turn(
        &self,
        thread_id: String,
        turn_id: String,
        cwd: PathBuf,
        pre_commit_sha: Option<String>,
    ) -> CheckpointFuture<PostCheckpointOutcome>;
}

/// Runs the pre-turn hook, stores the result on the turn, emits `CheckpointCaptured`, and
/// returns the pre-turn commit for the matching post-turn diff.
pub(crate) async fn record_pre_checkpoint(
    store: &CoreStore,
    hook: Option<&Arc<dyn TurnCheckpointHook>>,
    thread_id: &str,
    turn_id: &str,
    cwd: PathBuf,
) -> Option<String> {
    let Some(hook) = hook else {
        return None;
    };
    let Some(outcome) = hook
        .before_turn(thread_id.to_string(), turn_id.to_string(), cwd)
        .await
    else {
        return None;
    };
    if let Err(err) = store
        .set_turn_pre_checkpoint(
            turn_id,
            outcome.head_sha.as_deref(),
            outcome.pre_commit_sha.as_deref(),
            outcome.pre_index_sha.as_deref(),
            outcome.pre_ref.as_deref(),
            &outcome.status,
            outcome.warning.as_deref(),
        )
        .await
    {
        warn!(error = %err, "failed to store pre-turn checkpoint");
    }
    if let Err(err) = store
        .append_durable_event(
            thread_id,
            Some(turn_id),
            DurableEvent::CheckpointCaptured {
                thread_id: thread_id.to_string(),
                turn_id: turn_id.to_string(),
                stage: "pre".to_string(),
                commit_sha: outcome.pre_commit_sha.clone(),
                ref_name: outcome.pre_ref,
                files: Vec::new(),
                warning: outcome.warning,
            },
        )
        .await
    {
        warn!(error = %err, "failed to record pre-turn checkpoint event");
    }
    outcome.pre_commit_sha
}

/// Runs the post-turn hook, stores the result on the turn and emits `CheckpointCaptured`.
/// Actors call this before reporting the turn as ended, so the next queued turn's pre-turn
/// checkpoint can never run first.
pub(crate) async fn record_post_checkpoint(
    store: &CoreStore,
    hook: Option<&Arc<dyn TurnCheckpointHook>>,
    thread_id: &str,
    turn_id: &str,
    cwd: PathBuf,
    pre_commit_sha: Option<String>,
) {
    let Some(hook) = hook else {
        return;
    };
    let Some(outcome) = hook
        .after_turn(
            thread_id.to_string(),
            turn_id.to_string(),
            cwd,
            pre_commit_sha,
        )
        .await
    else {
        return;
    };
    if let Err(err) = store
        .set_turn_post_checkpoint(
            turn_id,
            outcome.post_commit_sha.as_deref(),
            outcome.post_ref.as_deref(),
            &outcome.files,
            &outcome.status,
            outcome.warning.as_deref(),
        )
        .await
    {
        warn!(error = %err, "failed to store post-turn checkpoint");
    }
    if let Err(err) = store
        .append_durable_event(
            thread_id,
            Some(turn_id),
            DurableEvent::CheckpointCaptured {
                thread_id: thread_id.to_string(),
                turn_id: turn_id.to_string(),
                stage: "post".to_string(),
                commit_sha: outcome.post_commit_sha,
                ref_name: outcome.post_ref,
                files: outcome.files,
                warning: outcome.warning,
            },
        )
        .await
    {
        warn!(error = %err, "failed to record post-turn checkpoint event");
    }
}

#[cfg(test)]
mod tests {
    use super::AgentError;

    #[test]
    fn local_workspace_busy_names_the_thread_and_what_it_waits_on() {
        let waiting = AgentError::LocalWorkspaceBusy {
            thread_id: "thread-1".to_string(),
            title: "Review features".to_string(),
            is_waiting_on_user: true,
        };
        assert_eq!(
            waiting.to_string(),
            "\"Review features\" is waiting for your answer in this project folder. Answer or stop it, or start this thread in a worktree."
        );
        let running = AgentError::LocalWorkspaceBusy {
            thread_id: "thread-1".to_string(),
            title: "Review features".to_string(),
            is_waiting_on_user: false,
        };
        assert_eq!(
            running.to_string(),
            "\"Review features\" is still running in this project folder. Stop it, or start this thread in a worktree."
        );
    }
}
