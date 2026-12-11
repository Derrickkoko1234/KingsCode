//! Two-tier event types: strictly sequenced durable events persisted in SQLite
//! and unsequenced ephemeral deltas for smooth token streaming.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::domain::{
    AgentBackgroundTask, ApprovalDecision, ApprovalRuleCandidate, ApprovalStatus, AttachmentRef,
    CheckpointFileSummary, ContextBreakdown, PlanEntry, Project, ProviderRetryStatus,
    QueuedMessage, Thread, ThreadStatus, ToolOutputImageRef, TurnFailureClass, UserInputStatus,
};
use crate::rpc::AgentSlashCommand;

/// Key in a user-input schema that marks it as a secret request.
pub const SECRET_SCHEMA_MARKER: &str = "x-kingscode-secret";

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
        /// The prompt as the user wrote it, for display.
        text: String,
        attachments: Vec<AttachmentRef>,
        /// Structured client context sent with the message (for example inline diff comments).
        #[serde(default)]
        #[ts(optional = nullable)]
        context_json: Option<serde_json::Value>,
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
        /// The tool call (a Claude Task/Agent call) whose subagent made this call; `None` for
        /// the main agent's own calls.
        #[serde(default)]
        #[ts(optional = nullable)]
        parent_call_id: Option<String>,
    },
    ToolCallUpdated {
        thread_id: String,
        turn_id: String,
        call_id: String,
        status: String,
        title: Option<String>,
        output: Option<String>,
        raw_output: Option<serde_json::Value>,
        /// Images the tool returned, in display order; replaces any earlier list for the call.
        #[serde(default)]
        #[ts(optional, as = "Option<Vec<ToolOutputImageRef>>")]
        images: Vec<ToolOutputImageRef>,
    },
    ToolCallFinished {
        thread_id: String,
        turn_id: String,
        call_id: String,
        status: String,
        output: Option<String>,
        raw_output: Option<serde_json::Value>,
        /// Images the tool returned, in display order; replaces any earlier list for the call.
        #[serde(default)]
        #[ts(optional, as = "Option<Vec<ToolOutputImageRef>>")]
        images: Vec<ToolOutputImageRef>,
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
        /// True when a stored rule or runtime mode handles the request without a user prompt.
        #[serde(default)]
        #[ts(optional = nullable)]
        auto_resolved: Option<bool>,
    },
    PermissionResolved {
        thread_id: String,
        turn_id: Option<String>,
        approval_id: String,
        status: ApprovalStatus,
        decision: Option<ApprovalDecision>,
    },
    UserInputRequested {
        thread_id: String,
        turn_id: Option<String>,
        request_id: String,
        message: String,
        requested_schema: serde_json::Value,
    },
    UserInputResolved {
        thread_id: String,
        turn_id: Option<String>,
        request_id: String,
        status: UserInputStatus,
        content: Option<serde_json::Value>,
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
    /// Plan proposal captured from a plan-mode turn for user review.
    ProposedPlan {
        thread_id: String,
        turn_id: String,
        plan_id: String,
        markdown: String,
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
        /// Context size at which the agent compacts on its own, when it is below `size`.
        #[serde(default)]
        #[ts(optional = nullable, type = "number")]
        auto_compact_threshold: Option<u64>,
        /// How `used` splits into instructions and conversation, when known.
        #[serde(default)]
        #[ts(optional = nullable)]
        breakdown: Option<ContextBreakdown>,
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
        /// Why the turn failed when the agent said so; `None` for an ordinary error. Missing in
        /// events stored before failure classes existed.
        #[serde(default)]
        #[ts(optional = nullable)]
        failure_class: Option<TurnFailureClass>,
        /// When a `usage_limit` failure's limit resets, if known (epoch ms).
        #[serde(default)]
        #[ts(optional = nullable, type = "number")]
        usage_limit_reset_at_ms: Option<i64>,
        #[ts(type = "number")]
        finished_at_ms: i64,
    },
    /// Provider-level retry state within an active turn (transient network cutout or provider
    /// backoff). Repeated updates for the same turn replace the single retry item.
    ProviderRetryUpdated {
        thread_id: String,
        turn_id: String,
        status: ProviderRetryStatus,
        message: String,
        #[ts(type = "number")]
        attempt: u32,
        #[serde(default)]
        #[ts(optional = nullable, type = "number")]
        max_attempts: Option<u32>,
        #[serde(default)]
        #[ts(optional = nullable, type = "number")]
        retry_delay_ms: Option<u64>,
        #[ts(type = "number")]
        updated_at_ms: i64,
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
    /// A pre- or post-turn checkpoint was captured (or skipped, with `warning`).
    CheckpointCaptured {
        thread_id: String,
        turn_id: String,
        /// `pre` or `post`.
        stage: String,
        commit_sha: Option<String>,
        ref_name: Option<String>,
        files: Vec<CheckpointFileSummary>,
        warning: Option<String>,
    },
    /// The thread was rolled back to `target_turn_index`; later turns are now superseded.
    ThreadRolledBack {
        thread_id: String,
        #[ts(type = "number")]
        target_turn_index: i64,
        superseded_turn_ids: Vec<String>,
        restore_files: bool,
        head_drifted: bool,
        warning: Option<String>,
    },
    /// The thread moved to another agent at the start of `turn_id`, which receives the
    /// conversation so far as context.
    AgentHandedOff {
        thread_id: String,
        turn_id: String,
        from_agent_id: String,
        from_model: Option<String>,
        to_agent_id: String,
        to_model: Option<String>,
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
    /// Every background task the agent has running after a change: replaces the previous set.
    /// Not tied to a turn, since background work outlives the turn that started it.
    BackgroundTasksChanged {
        thread_id: String,
        tasks: Vec<AgentBackgroundTask>,
    },
}
