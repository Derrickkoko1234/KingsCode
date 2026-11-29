//! Two-tier event types: strictly sequenced durable events persisted in SQLite
//! and unsequenced ephemeral deltas for smooth token streaming.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::domain::{
    ApprovalDecision, ApprovalRuleCandidate, ApprovalStatus, AttachmentRef, PlanEntry, Project,
    QueuedMessage, Thread, ThreadStatus,
};
use crate::rpc::AgentSlashCommand;

/// Durable event wrapper stored in `thread_events` and replayed on `after_seq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadEventRecord {
    pub thread_id: String,
    #[ts(type = "number")]
    pub seq: i64,
    pub turn_id: Option<String>,
    pub event: DurableEvent,
    #[ts(type = "number")]
    pub created_at_ms: i64,
}

/// Durable events persisted transactionally to SQLite before broadcast.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DurableEvent {
    TurnStarted {
        thread_id: String,
        turn_id: String,
        #[ts(type = "number")]
        turn_index: i64,
        #[ts(type = "number")]
        started_at_ms: i64,
    },
    UserMessage {
        thread_id: String,
        turn_id: String,
        message_id: String,
        text: String,
        attachments: Vec<AttachmentRef>,
    },
    MessageCompleted {
        thread_id: String,
        turn_id: String,
        message_id: String,
        #[ts(type = "number")]
        content_index: u32,
        text: String,
    },
    ThinkingCompleted {
        thread_id: String,
        turn_id: String,
        message_id: String,
        #[ts(type = "number")]
        content_index: u32,
        text: String,
    },
    ToolCallStarted {
        thread_id: String,
        turn_id: String,
        call_id: String,
        title: String,
        tool_kind: String,
        raw_input: serde_json::Value,
    },
    ToolCallUpdated {
        thread_id: String,
        turn_id: String,
        call_id: String,
        status: String,
        title: Option<String>,
        output: Option<String>,
        raw_output: Option<serde_json::Value>,
    },
    ToolCallFinished {
        thread_id: String,
        turn_id: String,
        call_id: String,
        status: String,
        output: Option<String>,
        raw_output: Option<serde_json::Value>,
    },
    PermissionRequested {
        thread_id: String,
        turn_id: Option<String>,
        approval_id: String,
        tool_name: String,
        summary: String,
        payload: serde_json::Value,
        /// Missing in events stored before approval rules existed.
        #[serde(default)]
        rule_candidate: Option<ApprovalRuleCandidate>,
    },
    PermissionResolved {
        thread_id: String,
        turn_id: Option<String>,
        approval_id: String,
        status: ApprovalStatus,
        decision: Option<ApprovalDecision>,
    },
    /// The thread's full message queue after any change, in run order.
    QueueUpdated {
        thread_id: String,
        queued: Vec<QueuedMessage>,
    },
    PlanUpdated {
        thread_id: String,
        turn_id: String,
        entries: Vec<PlanEntry>,
    },
    ModeChanged {
        thread_id: String,
        mode_id: String,
    },
    AvailableCommandsUpdated {
        thread_id: String,
        commands: Vec<AgentSlashCommand>,
    },
    ContextUsage {
        thread_id: String,
        turn_id: String,
        #[ts(type = "number")]
        used: u64,
        #[ts(type = "number")]
        size: u64,
        cost_usd: Option<f64>,
    },
    TurnCompleted {
        thread_id: String,
        turn_id: String,
        stop_reason: String,
        #[ts(type = "number")]
        finished_at_ms: i64,
    },
    TurnInterrupted {
        thread_id: String,
        turn_id: String,
        reason: String,
        #[ts(type = "number")]
        finished_at_ms: i64,
    },
    TurnFailed {
        thread_id: String,
        turn_id: String,
        message: String,
        auth_required: bool,
        #[ts(type = "number")]
        finished_at_ms: i64,
    },
    SessionExited {
        thread_id: String,
        code: Option<i32>,
        stderr_tail: String,
    },
    ThreadStatusChanged {
        thread_id: String,
        status: ThreadStatus,
        message: Option<String>,
    },
    ProjectUpdated {
        project: Project,
    },
    ProjectRemoved {
        project_id: String,
    },
    ThreadUpdated {
        thread: Thread,
    },
    ThreadDeleted {
        thread_id: String,
    },
}

/// Unsequenced ephemeral deltas kept in actor memory until finalized by `*Completed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EphemeralDelta {
    TextDelta {
        thread_id: String,
        turn_id: String,
        message_id: String,
        #[ts(type = "number")]
        content_index: u32,
        #[ts(type = "number")]
        offset: u64,
        text: String,
    },
    ThinkingDelta {
        thread_id: String,
        turn_id: String,
        message_id: String,
        #[ts(type = "number")]
        content_index: u32,
        #[ts(type = "number")]
        offset: u64,
        text: String,
    },
    ToolOutputDelta {
        thread_id: String,
        turn_id: String,
        call_id: String,
        #[ts(type = "number")]
        content_index: u32,
        #[ts(type = "number")]
        offset: u64,
        chunk: String,
    },
}
