//! Typed RPC request parameter and response result schemas for Phase 1 methods.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::domain::{
    AppSettings, ApprovalDecision, ApprovalRuleDecision, ApprovalRuleRecord, AttachmentRef,
    InFlightSnapshot, InteractionMode, PendingApproval, PendingUserInput, Project,
    ProjectTrackedFolder, ProviderKind, QueuedMessage, RuntimeMode, Thread, Turn, UserInputAction,
    WorkspaceMode,
};
use crate::events::ThreadEventRecord;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemSettingsGetResult {
    pub settings: AppSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemSettingsSetParams {
    pub settings: AppSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemSettingsSetResult {
    pub settings: AppSettings,
}

/// UI-owned server settings (everything except the daemon-owned provider list), stored as an
/// opaque JSON object. `settings` is `null` until the UI saves for the first time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemUiSettingsGetResult {
    #[ts(type = "unknown")]
    pub settings: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemUiSettingsSetParams {
    #[ts(type = "unknown")]
    pub settings: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemUiSettingsSetResult {
    #[ts(type = "unknown")]
    pub settings: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemKeybindingsGetResult {
    pub rules: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemKeybindingsSetParams {
    pub rules: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemKeybindingsSetResult {
    pub rules: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListResult {
    pub projects: Vec<Project>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAddParams {
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    pub root_path: String,
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub setup_script: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAddResult {
    pub project: Project,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateParams {
    pub project_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub setup_script: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub trust_claude_settings: Option<bool>,
    /// Favicon file relative to the project root.
    #[serde(default)]
    #[ts(optional)]
    pub favicon_path: Option<String>,
    /// Returns to the automatically detected favicon; wins over `favicon_path`.
    #[serde(default)]
    #[ts(optional)]
    pub clear_favicon_path: Option<bool>,
    #[serde(default)]
    #[ts(optional, type = "unknown")]
    pub project_icon: Option<serde_json::Value>,
    /// Removes the icon override; wins over `project_icon`.
    #[serde(default)]
    #[ts(optional)]
    pub clear_project_icon: Option<bool>,
    /// Replaces the whole folder list.
    #[serde(default)]
    #[ts(optional)]
    pub tracked_folders: Option<Vec<ProjectTrackedFolder>>,
    /// Adds folders to the stored list.
    #[serde(default)]
    #[ts(optional)]
    pub track_folders: Option<Vec<ProjectTrackedFolder>>,
    /// Removes folders (by path) from the stored list.
    #[serde(default)]
    #[ts(optional)]
    pub untrack_folders: Option<Vec<String>>,
    /// Replaces the project's environment variable map when present.
    #[serde(default)]
    #[ts(optional)]
    pub env_vars: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateResult {
    pub project: Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRemoveParams {
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRemoveResult {
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEnsureScratchResult {
    pub project: Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListParams {
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub include_archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListResult {
    pub threads: Vec<Thread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCreateParams {
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    pub project_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub provider: Option<ProviderKind>,
    #[serde(default)]
    #[ts(optional)]
    pub provider_agent_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub workspace_mode: Option<WorkspaceMode>,
    #[serde(default)]
    #[ts(optional)]
    pub runtime_mode: Option<RuntimeMode>,
    #[serde(default)]
    #[ts(optional)]
    pub interaction_mode: Option<InteractionMode>,
    #[serde(default)]
    #[ts(optional)]
    pub branch: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub base_ref: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub start_from_origin: Option<bool>,
    /// The first message, which names the thread's own folder in the "No project" project.
    #[serde(default)]
    #[ts(optional)]
    pub initial_message: Option<String>,
    /// Submodules a new worktree initializes before its setup script; none when absent.
    #[serde(default)]
    #[ts(optional)]
    pub worktree_submodules: Option<WorktreeSubmodulesMode>,
}

/// How a new worktree initializes submodules (Settings → Projects → Worktree submodules).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum WorktreeSubmodulesMode {
    #[serde(rename = "recursive")]
    Recursive,
    #[serde(rename = "top-level")]
    TopLevel,
    #[serde(rename = "none")]
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCreateResult {
    pub thread: Thread,
}

/// One sidebar filing action for `thread.organize`, mirroring T3's thread commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ThreadOrganizeAction {
    Pin {
        #[serde(default)]
        #[ts(optional)]
        order_key: Option<String>,
    },
    Unpin,
    PinReorder {
        order_key: String,
    },
    ActiveReorder {
        order_key: String,
    },
    /// Ignored when `expected_latest_turn_id` is set and a newer turn has started.
    Settle {
        #[serde(default)]
        #[ts(optional)]
        expected_latest_turn_id: Option<String>,
        #[serde(default)]
        #[ts(optional, type = "number")]
        settled_at_ms: Option<i64>,
    },
    /// Ignored when the user already chose, or a turn started after `snapshot_at_ms`.
    AutoSettle {
        #[ts(type = "number")]
        snapshot_at_ms: i64,
        #[serde(default)]
        #[ts(optional, type = "number")]
        settled_at_ms: Option<i64>,
    },
    Unsettle {
        #[serde(default)]
        #[ts(optional, type = "number")]
        restore_unsettled_at_ms: Option<i64>,
    },
    SetAutoSettle {
        enabled: bool,
    },
    Snooze {
        #[ts(type = "number")]
        snoozed_until_ms: i64,
    },
    Unsnooze,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadOrganizeParams {
    pub thread_id: String,
    pub action: ThreadOrganizeAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadOrganizeResult {
    pub thread: Thread,
}

/// `thread.limit_recovery`: what to do about a thread stopped by a usage limit. Rejected as
/// stale when `turn_id` or `reset_at_ms` no longer matches the thread's current limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLimitRecoveryParams {
    pub thread_id: String,
    pub turn_id: String,
    #[ts(type = "number")]
    pub reset_at_ms: i64,
    /// Resume the thread when the limit resets (or now, once it has).
    #[serde(default)]
    #[ts(optional)]
    pub auto_resume: Option<bool>,
    /// Snooze the thread until the limit resets (`false` wakes it).
    #[serde(default)]
    #[ts(optional)]
    pub snooze: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLimitRecoveryResult {
    pub thread: Thread,
}

/// `thread.fork`: a new thread with a copy of the source's conversation up to a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForkParams {
    pub source_thread_id: String,
    /// The new thread's id; generated when absent.
    #[serde(default)]
    #[ts(optional)]
    pub target_thread_id: Option<String>,
    /// Copy through this turn. Wins over `up_to_turn_index`.
    #[serde(default)]
    #[ts(optional)]
    pub up_to_turn_id: Option<String>,
    /// Copy every turn at or before this index (a checkpoint position).
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub up_to_turn_index: Option<i64>,
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    /// Opens the fork as a side chat of the source.
    #[serde(default)]
    #[ts(optional)]
    pub side_chat: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForkResult {
    pub thread: Thread,
}

/// `thread.merge_back`: sends what a side chat (or fork) discussed since it was opened to the
/// thread it came from, as a message that thread's agent reads next. Answers like
/// `turn.queue`: the started turn, or the queued message when the target is busy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMergeBackParams {
    pub source_thread_id: String,
    pub target_thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGetParams {
    pub thread_id: String,
}

/// `thread.retry_setup`: runs a worktree thread's failed setup (submodules, then the project's
/// setup script) again. Answers with the thread as it is when the retry starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRetrySetupParams {
    pub thread_id: String,
    /// Submodules to initialize first; none when absent.
    #[serde(default)]
    #[ts(optional)]
    pub worktree_submodules: Option<WorktreeSubmodulesMode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRetrySetupResult {
    pub thread: Thread,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGetResult {
    pub thread: Thread,
    pub turns: Vec<Turn>,
    pub pending_approvals: Vec<PendingApproval>,
    #[serde(default)]
    #[ts(optional)]
    pub pending_user_inputs: Option<Vec<PendingUserInput>>,
}

/// `thread.native_child_work`: reads provider-native subagent transcripts on disk
/// (such as Antigravity CLI `brain/<conversationId>/.system_generated/logs/transcript.jsonl`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadNativeChildWorkParams {
    /// Parent thread id to inspect for native subagent calls when `conversation_ids` is empty.
    pub thread_id: String,
    /// Optional explicit native conversation ids (for example from `invoke_subagent` output).
    #[serde(default)]
    #[ts(optional)]
    pub conversation_ids: Option<Vec<String>>,
}

/// One tool call inside a provider-native subagent transcript step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeChildToolCall {
    pub name: String,
    pub input: String,
}

/// One step from a provider-native subagent transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeChildStep {
    #[ts(type = "number")]
    pub index: u32,
    pub r#type: String,
    pub status: Option<String>,
    pub text: Option<String>,
    pub tool_calls: Vec<NativeChildToolCall>,
}

/// Parsed transcript summary for one provider-native subagent conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeChildWork {
    pub conversation_id: String,
    pub role: String,
    pub prompt: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub model: Option<String>,
    pub steps: Option<Vec<NativeChildStep>>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadNativeChildWorkResult {
    pub children: Vec<NativeChildWork>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRenameParams {
    pub thread_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRenameResult {
    pub thread: Thread,
}

/// Parameters for `thread.generate_title`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGenerateTitleParams {
    pub thread_id: String,
    pub text_generation_agent_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub text_generation_model: Option<String>,
    /// Options (effort, other traits) for `text_generation_model`.
    #[serde(default)]
    #[ts(optional)]
    pub text_generation_config_values: Option<Vec<AgentConfigValue>>,
    #[serde(default)]
    #[ts(optional)]
    pub instructions: Option<String>,
    /// Rename only if the thread is still titled this when the title is ready, so an automatic
    /// title never replaces a rename the user made meanwhile. Unset: always rename.
    #[serde(default)]
    #[ts(optional)]
    pub only_if_title_is: Option<String>,
}

/// Result of `thread.generate_title`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGenerateTitleResult {
    pub thread: Thread,
}

/// Parameters for `thread.suggest_prompt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSuggestPromptParams {
    pub thread_id: String,
    pub text_generation_agent_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub text_generation_model: Option<String>,
    /// Options (effort, other traits) for `text_generation_model`.
    #[serde(default)]
    #[ts(optional)]
    pub text_generation_config_values: Option<Vec<AgentConfigValue>>,
}

/// Result for `thread.suggest_prompt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSuggestPromptResult {
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUpdateModelParams {
    pub thread_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub provider_agent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUpdateModelResult {
    pub thread: Thread,
}

/// Parameters for `thread.update_workspace`: moves a started thread to another branch or
/// worktree after the checkout already happened on disk. A field left out keeps the stored
/// value; its `clear_*` flag removes it instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUpdateWorkspaceParams {
    pub thread_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub branch: Option<String>,
    /// Removes the branch; wins over `branch`.
    #[serde(default)]
    #[ts(optional)]
    pub clear_branch: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub worktree_path: Option<String>,
    /// Returns the thread to the project folder; wins over `worktree_path`.
    #[serde(default)]
    #[ts(optional)]
    pub clear_worktree_path: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUpdateWorkspaceResult {
    pub thread: Thread,
}

/// Parameters for `thread.set_runtime_mode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSetRuntimeModeParams {
    pub thread_id: String,
    pub runtime_mode: RuntimeMode,
}

/// Result of `thread.set_runtime_mode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSetRuntimeModeResult {
    pub thread: Thread,
}

/// Parameters for `thread.set_interaction_mode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSetInteractionModeParams {
    pub thread_id: String,
    pub interaction_mode: InteractionMode,
}

/// Result of `thread.set_interaction_mode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSetInteractionModeResult {
    pub thread: Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadArchiveParams {
    pub thread_id: String,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadArchiveResult {
    pub thread: Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeleteParams {
    pub thread_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub delete_worktree: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub delete_branch: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub force_delete_branch: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSubscribeParams {
    pub thread_id: String,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub after_seq: Option<i64>,
    /// On a first subscribe (`after_seq` 0), replay only the content of the newest this many
    /// turns; thread state such as the queue or mode is always replayed. Older turns come from
    /// `thread.history_page`. Absent replays the whole thread.
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub tail_turns: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSubscribeResult {
    pub thread: Thread,
    pub turns: Vec<Turn>,
    pub events: Vec<ThreadEventRecord>,
    pub in_flight: InFlightSnapshot,
    #[ts(type = "number")]
    pub last_replayed_seq: i64,
    /// The oldest `turn_index` whose content `events` holds when older turns were left out;
    /// absent when the replay covers the whole thread.
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub history_start_turn_index: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadHistoryPageParams {
    pub thread_id: String,
    /// Load turns older than this `turn_index` (a previous `history_start_turn_index`).
    #[ts(type = "number")]
    pub before_turn_index: i64,
    /// How many turns to load, counting turns that were not rolled back; absent loads every
    /// remaining turn.
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub turn_count: Option<u32>,
}

/// The content events of a range of older turns, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadHistoryPageResult {
    pub events: Vec<ThreadEventRecord>,
    /// The oldest `turn_index` now loaded when still older turns remain; absent once the
    /// thread is complete.
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub history_start_turn_index: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUnsubscribeParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUnsubscribeResult {
    pub unsubscribed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadsSubscribeResult {
    pub projects: Vec<Project>,
    pub threads: Vec<Thread>,
    pub pending_approvals_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSearchMessagesParams {
    pub query: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub project_ids: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub limit: Option<i64>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub titles_only: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSearchMatch {
    pub thread_id: String,
    pub project_id: String,
    pub source: String,
    pub snippet: String,
    #[ts(type = "number")]
    pub created_at_ms: i64,
    pub message_id: Option<String>,
    #[ts(type = "number")]
    pub hits: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSearchMessagesResult {
    pub matches: Vec<ThreadSearchMatch>,
    pub threads: Vec<Thread>,
}

/// Request parameters for `thread.tool_output`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadToolOutputParams {
    pub thread_id: String,
    pub call_id: String,
}

/// Full tool output for a single tool call, with spilled blob references resolved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadToolOutputResult {
    pub found: bool,
    pub output: Option<String>,
    #[ts(type = "unknown | null")]
    pub raw_output: Option<serde_json::Value>,
    pub truncated: bool,
    /// The images the call returned (from its latest event that carried any), in display order.
    #[serde(default)]
    #[ts(optional, as = "Option<Vec<crate::domain::ToolOutputImageRef>>")]
    pub images: Vec<crate::domain::ToolOutputImageRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnSendParams {
    pub thread_id: String,
    pub text: String,
    #[serde(default)]
    #[ts(optional)]
    pub attachments: Option<Vec<AttachmentRef>>,
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<String>,
    /// The client's id for this user message, stored so the client can match it to its own copy.
    #[serde(default)]
    #[ts(optional)]
    pub message_id: Option<String>,
    /// ACP session config values (for example `effort`) to apply before the prompt.
    #[serde(default)]
    #[ts(optional)]
    pub config_values: Option<Vec<AgentConfigValue>>,
    /// Prompt sent to the agent when it differs from the displayed `text` (for example with
    /// inline diff comments expanded).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub provider_text: Option<String>,
    /// Structured client context sent with the message (for example inline diff comments).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub context_json: Option<serde_json::Value>,
    /// The agent to run this message on. When it differs from the thread's agent, the thread is
    /// handed to it (with the conversation so far) before the message starts; a steer or queued
    /// message waits for the running turn to end first.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub provider_agent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnSendResult {
    pub turn: Turn,
}

/// Result of `turn.queue_add`, `turn.steer` and `turn.queue_start`: the turn that started now,
/// or the queued message that will start once the active turn ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnFollowUpResult {
    pub turn: Option<Turn>,
    pub queued: Option<QueuedMessage>,
}

/// `turn.queue_start`: sends a queued message now (the first one when no ID is given). While a
/// turn runs, this steers: the active turn is interrupted and the message starts next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnQueueStartParams {
    pub thread_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub queued_message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnQueueCancelParams {
    pub thread_id: String,
    pub queued_message_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnQueueCancelResult {
    pub cancelled: bool,
}

/// `turn.queue_reorder`: moves a queued message before another, or to the end when
/// `before_queued_message_id` is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnQueueReorderParams {
    pub thread_id: String,
    pub queued_message_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub before_queued_message_id: Option<String>,
}

/// `turn.queue_edit`: replaces a queued message's text, and its attachments when given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnQueueEditParams {
    pub thread_id: String,
    pub queued_message_id: String,
    pub text: String,
    #[serde(default)]
    #[ts(optional)]
    pub attachments: Option<Vec<AttachmentRef>>,
    /// Prompt sent to the agent when it differs from the displayed `text` (for example with
    /// inline diff comments expanded).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub provider_text: Option<String>,
    /// Structured client context sent with the message (for example inline diff comments).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub context_json: Option<serde_json::Value>,
}

/// The thread's queue, in run order, after a reorder or edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnQueueResult {
    pub queued: Vec<QueuedMessage>,
}

/// `turn.rollback`: rewinds a thread to `target_turn_index`, optionally restoring files from
/// that turn's checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnRollbackParams {
    pub thread_id: String,
    #[ts(type = "number")]
    pub target_turn_index: i64,
    pub restore_files: bool,
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub restore_index: bool,
    #[serde(default)]
    #[ts(optional)]
    pub fork_session: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub allow_without_safety_snapshot: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub allow_large_delete: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnRollbackResult {
    /// `completed` or `needs_confirmation`.
    pub status: String,
    #[ts(type = "number")]
    pub rolled_back_to_turn_index: i64,
    pub superseded_turn_ids: Vec<String>,
    pub safety_commit_sha: Option<String>,
    pub head_drifted: bool,
    pub warning: Option<String>,
    /// Why the rollback needs confirmation when `status` is `needs_confirmation`.
    pub confirmation_reason: Option<String>,
    pub affected_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnInterruptParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnInterruptResult {
    pub interrupted: bool,
}

/// `turn.force_stop`: kills a thread's agent processes when it ignores a normal interrupt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnForceStopParams {
    pub thread_id: String,
    /// The turn the user saw ignore Stop; nothing is stopped once a newer turn has started.
    #[serde(default)]
    #[ts(optional)]
    pub turn_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnForceStopResult {
    /// True when at least one agent process was killed; false when none was running.
    pub killed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRespondParams {
    pub approval_id: String,
    pub decision: ApprovalDecision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRespondResult {
    pub approval: PendingApproval,
    pub already_resolved: bool,
}

/// Parameters for `user_input.respond`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UserInputRespondParams {
    pub thread_id: String,
    pub request_id: String,
    pub action: UserInputAction,
    #[serde(default)]
    #[ts(optional)]
    pub content: Option<serde_json::Value>,
}

/// Result of `user_input.respond`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UserInputRespondResult {
    pub user_input: PendingUserInput,
    pub already_resolved: bool,
}

/// `approval_rules.list`: rules for one project plus global rules, or every rule when
/// `project_id` is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRulesListParams {
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRulesListResult {
    pub rules: Vec<ApprovalRuleRecord>,
}

/// `approval_rules.upsert`: creates a rule, or changes the decision of the rule with the same
/// scope, agent, tool kind and pattern.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRulesUpsertParams {
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
    pub provider_agent_id: String,
    pub tool_kind: String,
    pub pattern: String,
    pub decision: ApprovalRuleDecision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRulesUpsertResult {
    pub rule: ApprovalRuleRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRulesDeleteParams {
    pub rule_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRulesDeleteResult {
    pub deleted: bool,
}

/// One ACP session config value to set with `session/set_config_option`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfigValue {
    pub config_id: String,
    pub value: String,
}

/// One selectable value of an ACP session config option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfigChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

/// An ACP `select` session config option (model, effort, mode, ...) reported by `session/new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfigOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// ACP category such as `model`, `thought_level`, `mode`, or `speed`.
    pub category: Option<String>,
    pub current_value: Option<String>,
    pub choices: Vec<AgentConfigChoice>,
}

/// Whether an ACP agent reports a signed-in account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentAuthState {
    Authenticated,
    Unauthenticated,
    Unknown,
}

/// The signed-in account an ACP agent reports through `auth/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccount {
    pub label: String,
    pub email: Option<String>,
    pub organization: Option<String>,
    pub plan: Option<String>,
}

/// How KingsCode drives an agent's advertised sign-in method.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentAuthMethodKind {
    /// Runs `command` + `args` over pipes (ACP terminal auth).
    #[default]
    Terminal,
    /// Spawns the agent and sends an ACP `authenticate` request for `id`,
    /// forwarding any `elicitation/create` URL prompts to the UI.
    Agent,
}

/// A sign-in method an ACP agent advertises in `initialize.authMethods`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthMethod {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub kind: AgentAuthMethodKind,
    /// Command from `_meta["terminal-auth"]`, or the agent's own command when absent.
    pub command: String,
    pub args: Vec<String>,
}

/// A slash command advertised by an ACP agent via `available_commands_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSlashCommand {
    pub name: String,
    pub description: Option<String>,
    pub input_hint: Option<String>,
}

/// What a short-lived ACP handshake learned about an agent: models, options, and sign-in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentProbe {
    pub agent_id: String,
    #[ts(type = "number")]
    pub probed_at_ms: i64,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub config_options: Vec<AgentConfigOption>,
    /// Non-model config options keyed by model value when the agent advertises
    /// model-specific options (such as per-model reasoning levels). Models absent
    /// from this map fall back to `config_options`.
    #[serde(default)]
    #[ts(
        optional,
        as = "Option<std::collections::BTreeMap<String, Vec<AgentConfigOption>>>"
    )]
    pub model_config_options: std::collections::BTreeMap<String, Vec<AgentConfigOption>>,
    #[serde(default)]
    pub slash_commands: Vec<AgentSlashCommand>,
    pub auth_state: AgentAuthState,
    pub account: Option<AgentAccount>,
    pub auth_methods: Vec<AgentAuthMethod>,
    /// True when the agent advertises `agentCapabilities.auth.logout`.
    pub can_logout: bool,
    /// Why the probe could not finish, such as a spawn failure or timeout.
    pub error: Option<String>,
    /// Account usage limits (Claude Code and Codex); `None` when the agent has none to report.
    #[serde(default)]
    pub usage_limits: Option<crate::usage::AgentUsageLimits>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentProbeParams {
    pub agent_id: String,
    /// When false, a cached probe is returned if one exists.
    #[serde(default)]
    #[ts(optional)]
    pub refresh: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentProbeResult {
    pub probe: AgentProbe,
}

/// Lifecycle of a sign-in command started by `agent.login.start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentLoginPhase {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// A running or finished sign-in command and the output it printed so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogin {
    pub login_id: String,
    pub agent_id: String,
    pub method_id: String,
    pub phase: AgentLoginPhase,
    /// Combined stdout and stderr, capped to the last 16 KiB.
    pub output: String,
    /// First `https://` URL the command printed, for opening in a browser.
    pub authorization_url: Option<String>,
    /// One-time code from an `elicitation/create` device-code prompt, if any.
    #[serde(default)]
    pub user_code: Option<String>,
    pub exit_code: Option<i32>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoginStartParams {
    pub agent_id: String,
    /// Defaults to the agent's first advertised method.
    #[serde(default)]
    #[ts(optional)]
    pub method_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoginIdParams {
    pub login_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoginInputParams {
    pub login_id: String,
    /// Text written to the sign-in command's stdin, such as a pasted OAuth code plus newline.
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoginResult {
    pub login: AgentLogin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogoutParams {
    pub agent_id: String,
}

/// Lifecycle of a KingsCode-managed agent install started by `agent.install.start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentInstallPhase {
    /// No install is running; `installed_version` says whether one finished earlier.
    Idle,
    Downloading,
    Verifying,
    /// Unpacking the download, or installing packages with npm.
    Extracting,
    Succeeded,
    Failed,
    Cancelled,
}

/// The state of an agent's managed install, kept under KingsCode's data directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstall {
    pub agent_id: String,
    /// Set while an install runs and after it finishes; cancel uses it to target that run.
    pub install_id: Option<String>,
    pub phase: AgentInstallPhase,
    /// False when KingsCode has no managed install for this agent's command.
    pub can_install: bool,
    #[ts(type = "number")]
    pub downloaded_bytes: u64,
    #[ts(type = "number | null")]
    pub total_bytes: Option<u64>,
    /// The version being installed, or the newest one installed.
    pub version: Option<String>,
    /// The version of the finished managed install, if any.
    pub installed_version: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstallParams {
    pub agent_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstallResult {
    pub install: AgentInstall,
}

/// The newest release of an agent's managed install, answered by `agent.install.latest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstallLatest {
    pub agent_id: String,
    /// `None` when KingsCode has no managed install for this agent's command.
    pub latest_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BlobReadParams {
    pub blob_id: String,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub offset: Option<u64>,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BlobReadResult {
    pub blob_id: String,
    pub mime_type: String,
    #[ts(type = "number")]
    pub total_bytes: i64,
    #[ts(type = "number")]
    pub offset: u64,
    pub data_base64: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCreateUploadParams {
    pub attachment_type: String,
    pub name: String,
    pub mime_type: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCreateUploadResult {
    pub attachment_id: String,
    pub relative_url: String,
    #[ts(type = "number")]
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDeleteParams {
    pub attachment_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInlineInput {
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    pub attachment_type: String,
    pub name: String,
    pub mime_type: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentPersistInlineParams {
    pub thread_id: String,
    pub attachments: Vec<AttachmentInlineInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentPersistInlineResult {
    pub attachments: Vec<AttachmentRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCreateAssetUrlParams {
    #[serde(default)]
    #[ts(optional)]
    pub attachment_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub cwd: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub path: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub file_name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub mime_type: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub disposition: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCreateAssetUrlResult {
    pub relative_url: String,
    #[ts(type = "number")]
    pub expires_at_ms: i64,
    #[serde(default)]
    #[ts(optional)]
    pub source_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWorktreeOccupantsParams {
    pub worktree_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWorktreeOccupantsResult {
    pub thread_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListEntriesParams {
    pub cwd: String,
    #[serde(default)]
    #[ts(optional)]
    pub directory_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntryItem {
    pub path: String,
    pub kind: String,
    pub ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListEntriesResult {
    pub entries: Vec<WorkspaceEntryItem>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceReadFileParams {
    pub cwd: String,
    pub relative_path: String,
    #[serde(default)]
    #[ts(optional)]
    pub allow_missing: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceReadFileResult {
    pub relative_path: String,
    pub contents: String,
    #[ts(type = "number")]
    pub byte_length: u64,
    pub truncated: bool,
    pub exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceWriteFileParams {
    pub cwd: String,
    pub relative_path: String,
    pub contents: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceWriteFileResult {
    pub relative_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSearchEntriesParams {
    pub cwd: String,
    pub query: String,
    #[ts(type = "number")]
    pub limit: u32,
    #[serde(default)]
    #[ts(optional)]
    pub kind: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub image_only: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSearchEntriesResult {
    pub entries: Vec<WorkspaceEntryItem>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSearchContentsParams {
    pub cwd: String,
    pub query: String,
    #[ts(type = "number")]
    pub limit: u32,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceContentMatchRange {
    #[ts(type = "number")]
    pub start: u32,
    #[ts(type = "number")]
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceContentMatch {
    pub path: String,
    #[ts(type = "number")]
    pub line_number: u32,
    pub line_content: String,
    pub match_ranges: Vec<WorkspaceContentMatchRange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSearchContentsResult {
    pub matches: Vec<WorkspaceContentMatch>,
    pub truncated: bool,
    #[serde(default)]
    #[ts(optional)]
    pub regex_fallback_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListIgnoredParams {
    pub cwd: String,
    #[serde(default)]
    #[ts(optional)]
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceIgnoredFile {
    pub path: String,
    #[ts(type = "number")]
    pub byte_length: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListIgnoredResult {
    pub files: Vec<WorkspaceIgnoredFile>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceGetMetadataParams {
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspacePathMetadata {
    pub kind: String,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub byte_length: Option<u64>,
    #[serde(default)]
    #[ts(optional)]
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceGetMetadataResult {
    pub entries: Vec<Option<WorkspacePathMetadata>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FilesystemBrowseParams {
    pub partial_path: String,
    #[serde(default)]
    #[ts(optional)]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FilesystemBrowseEntry {
    pub name: String,
    pub full_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FilesystemBrowseResult {
    pub parent_path: String,
    pub entries: Vec<FilesystemBrowseEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCwdParams {
    pub cwd: String,
}

/// `system.env_health` parameters; `cwd` adds that workspace's `.claude` settings files to
/// `claudeSettingsSources`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
pub struct SystemEnvHealthParams {
    #[serde(default)]
    #[ts(optional)]
    pub refresh: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub cwd: Option<String>,
}

/// `git.turn_diff`: unified diff between two turns' checkpoints in a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitTurnDiffParams {
    pub thread_id: String,
    #[ts(type = "number")]
    pub from_turn_index: i64,
    #[ts(type = "number")]
    pub to_turn_index: i64,
    #[serde(default)]
    #[ts(optional)]
    pub ignore_whitespace: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitTurnDiffResult {
    pub thread_id: String,
    #[ts(type = "number")]
    pub from_turn_index: i64,
    #[ts(type = "number")]
    pub to_turn_index: i64,
    pub diff: String,
    pub truncated: bool,
}

/// Read-only summary of the GitHub pull request for the current branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPullRequestStatus {
    #[ts(type = "number")]
    pub number: i64,
    pub title: String,
    pub url: String,
    pub base_ref: String,
    pub head_ref: String,
    pub state: String,
    pub is_draft: bool,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPrStatusParams {
    pub cwd: String,
    #[serde(default)]
    #[ts(optional)]
    pub force_refresh: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPrStatusResult {
    pub pr: Option<GitPullRequestStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusFileStat {
    pub path: String,
    #[ts(type = "number")]
    pub insertions: u32,
    #[ts(type = "number")]
    pub deletions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusResult {
    pub is_repo: bool,
    pub has_primary_remote: bool,
    pub is_default_ref: bool,
    pub ref_name: Option<String>,
    pub has_working_tree_changes: bool,
    pub root_path: Option<String>,
    pub files: Vec<GitStatusFileStat>,
    #[ts(type = "number")]
    pub insertions: u32,
    #[ts(type = "number")]
    pub deletions: u32,
    pub default_base_ref: Option<String>,
    #[ts(type = "number")]
    pub branch_insertions: u32,
    #[ts(type = "number")]
    pub branch_deletions: u32,
    pub has_upstream: bool,
    #[ts(type = "number")]
    pub ahead_count: u32,
    #[ts(type = "number")]
    pub behind_count: u32,
    #[ts(type = "number")]
    pub ahead_of_default_count: u32,
    pub refs_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitListRefsParams {
    pub cwd: String,
    #[serde(default)]
    #[ts(optional)]
    pub query: Option<String>,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub cursor: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub include_matching_remote_refs: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub ref_kind: Option<String>,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitRefItem {
    pub name: String,
    pub is_remote: bool,
    #[serde(default)]
    #[ts(optional)]
    pub remote_name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub upstream_ref: Option<String>,
    pub current: bool,
    pub is_default: bool,
    pub worktree_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitListRefsResult {
    pub is_at_repository_root: bool,
    pub refs: Vec<GitRefItem>,
    pub is_repo: bool,
    pub has_primary_remote: bool,
    #[ts(type = "number | null")]
    pub next_cursor: Option<u32>,
    #[ts(type = "number")]
    pub total_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCreateRefParams {
    pub cwd: String,
    pub ref_name: String,
    #[serde(default)]
    #[ts(optional)]
    pub switch_ref: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCreateRefResult {
    pub ref_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitSwitchRefParams {
    pub cwd: String,
    pub ref_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitSwitchRefResult {
    pub ref_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPullResult {
    pub status: String,
    pub ref_name: String,
    pub upstream_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCreateWorktreeParams {
    pub cwd: String,
    pub ref_name: String,
    #[serde(default)]
    #[ts(optional)]
    pub new_ref_name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub base_ref_name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub path: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub start_from_origin: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCreateWorktreeResult {
    pub path: String,
    pub ref_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitRemoveWorktreeParams {
    pub cwd: String,
    pub path: String,
    #[serde(default)]
    #[ts(optional)]
    pub force: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub branch: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub delete_branch: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub force_delete_branch: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitRemoveWorktreeResult {
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchMergedParams {
    pub cwd: String,
    pub branch: String,
    #[serde(default)]
    #[ts(optional)]
    pub base_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchMergedResult {
    pub merged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffFileFilter {
    pub path: String,
    pub previous_path: Option<String>,
    pub source_kind: String,
    #[serde(default)]
    #[ts(optional)]
    pub change_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffPreviewParams {
    pub cwd: String,
    #[serde(default)]
    #[ts(optional)]
    pub base_ref: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub merge_base: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub commit_sha: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub ignore_whitespace: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub source_kind: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub metadata_only: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub file: Option<GitDiffFileFilter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffFileStat {
    pub path: String,
    pub previous_path: Option<String>,
    pub change_type: String,
    #[ts(type = "number")]
    pub additions: u32,
    #[ts(type = "number")]
    pub deletions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffSource {
    pub id: String,
    pub kind: String,
    pub title: String,
    #[serde(default)]
    #[ts(optional)]
    pub commit_subject: Option<String>,
    pub base_ref: Option<String>,
    pub head_ref: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub merge_base: Option<String>,
    pub diff: String,
    pub diff_hash: String,
    pub truncated: bool,
    pub patches_deferred: bool,
    pub files: Vec<GitDiffFileStat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffPreviewResult {
    pub cwd: String,
    #[ts(type = "number")]
    pub generated_at_ms: i64,
    pub sources: Vec<GitDiffSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffFileContentsParams {
    pub cwd: String,
    pub source_kind: String,
    pub change_type: String,
    pub base_ref: Option<String>,
    pub head_ref: Option<String>,
    pub old_path: String,
    pub new_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffFileContentsResult {
    pub old_contents: String,
    pub new_contents: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchCommitsParams {
    pub cwd: String,
    #[serde(default)]
    #[ts(optional)]
    pub base_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchCommit {
    pub sha: String,
    pub subject: String,
    pub committed_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchCommitsResult {
    pub commits: Vec<GitBranchCommit>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitStageHunkParams {
    pub cwd: String,
    pub patch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitDiscardFileParams {
    pub cwd: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitRunStackedActionParams {
    pub action_id: String,
    pub cwd: String,
    pub action: String,
    #[serde(default)]
    #[ts(optional)]
    pub commit_message: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub feature_branch: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub file_paths: Option<Vec<String>>,
    /// Agent that writes the commit message when `commit_message` is blank.
    #[serde(default)]
    #[ts(optional)]
    pub text_generation_agent_id: Option<String>,
    /// Model for `text_generation_agent_id`; the agent's default when absent.
    #[serde(default)]
    #[ts(optional)]
    pub text_generation_model: Option<String>,
    /// Options (effort, other traits) for `text_generation_model`.
    #[serde(default)]
    #[ts(optional)]
    pub text_generation_config_values: Option<Vec<AgentConfigValue>>,
    /// How a generated commit message is styled; repository conventions when absent.
    #[serde(default)]
    #[ts(optional)]
    pub commit_style: Option<GitCommitStyle>,
}

/// The Source Control writing style setting, as it applies to generated commit messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitStyle {
    /// `repo_conventions`, `conventional_commits` or `custom`; unknown values act as
    /// `repo_conventions`.
    pub mode: String,
    /// Used when `mode` is `custom`.
    #[serde(default)]
    #[ts(optional)]
    pub custom_instructions: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitRunStackedActionResult {
    pub action: String,
    pub branch_created: Option<String>,
    pub commit_status: String,
    pub commit_sha: Option<String>,
    pub commit_subject: Option<String>,
    pub push_status: String,
    pub pushed_branch: Option<String>,
    pub upstream_branch: Option<String>,
    pub set_upstream: bool,
    /// `created`, `opened_existing` or `skipped_not_requested`.
    #[serde(default = "default_skipped_not_requested")]
    pub pr_status: String,
    /// The pull request a `create_pr` / `commit_push_pr` action opened or found.
    #[serde(default)]
    pub pull_request: Option<GitPullRequestStatus>,
}

fn default_skipped_not_requested() -> String {
    "skipped_not_requested".to_string()
}

/// `git.resolve_pull_request`: a PR number, `#123`, or a pull request URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitResolvePullRequestParams {
    pub cwd: String,
    pub reference: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitResolvePullRequestResult {
    pub pull_request: GitPullRequestStatus,
}

/// `git.prepare_pull_request_thread`: puts a pull request's head on a local branch, either
/// checked out in the repository (`local`) or in a new managed worktree (`worktree`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPreparePullRequestThreadParams {
    pub cwd: String,
    pub reference: String,
    /// `local` or `worktree`.
    pub mode: String,
    #[serde(default)]
    #[ts(optional)]
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPreparePullRequestThreadResult {
    pub pull_request: GitPullRequestStatus,
    pub branch: String,
    pub worktree_path: Option<String>,
    /// False when an existing local `pr/<n>` branch with other commits was left as it was.
    pub is_on_pull_request_head: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeSetupStage {
    pub id: String,
    pub status: String,
    #[ts(type = "number | null")]
    pub started_at_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub ended_at_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub percent: Option<u8>,
    pub detail: Option<String>,
    pub tail: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeSetupSnapshot {
    pub thread_id: String,
    pub phase: String,
    #[ts(type = "number")]
    pub started_at_ms: i64,
    #[ts(type = "number | null")]
    pub ended_at_ms: Option<i64>,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub worktree_path: Option<String>,
    pub setup_script_command: Option<String>,
    pub stages: Vec<WorktreeSetupStage>,
    pub error: Option<String>,
    #[ts(type = "number")]
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeSetupThreadParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeSetupCancelResult {
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyOpenParams {
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    #[serde(default)]
    #[ts(optional)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub cols: Option<u16>,
    #[serde(default)]
    #[ts(optional)]
    pub rows: Option<u16>,
    #[serde(default)]
    #[ts(optional)]
    pub env: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyAttachParams {
    pub thread_id: String,
    pub terminal_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub cwd: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub cols: Option<u16>,
    #[serde(default)]
    #[ts(optional)]
    pub rows: Option<u16>,
    #[serde(default)]
    #[ts(optional)]
    pub env: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    #[ts(optional)]
    pub restart_if_not_running: Option<bool>,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub max_history_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyObserveParams {
    pub thread_id: String,
    pub terminal_id: String,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub max_history_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyDetachParams {
    pub pty_id: String,
    #[ts(type = "number")]
    pub subscriber_id: u64,
    pub is_attached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyWriteParams {
    pub pty_id: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyResizeParams {
    pub pty_id: String,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyClearParams {
    pub pty_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyCloseParams {
    pub thread_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub terminal_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyCreditParams {
    pub pty_id: String,
    #[ts(type = "number")]
    pub bytes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtySessionSnapshot {
    pub pty_id: String,
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub status: String,
    pub pid: Option<u32>,
    pub history_base64: String,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    pub label: String,
    #[ts(type = "number")]
    pub updated_at_ms: i64,
    #[ts(type = "number")]
    pub sequence: u64,
    pub cols: u16,
    pub rows: u16,
    pub has_running_subprocess: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyAttachResult {
    pub snapshot: PtySessionSnapshot,
    #[ts(type = "number")]
    pub subscriber_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtySummary {
    pub pty_id: String,
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub status: String,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    pub has_running_subprocess: bool,
    pub label: String,
    #[ts(type = "number")]
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyListResult {
    pub terminals: Vec<PtySummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyLifecycleEvent {
    pub kind: String,
    pub pty_id: String,
    pub thread_id: String,
    pub terminal_id: String,
    #[ts(type = "number")]
    pub sequence: u64,
    #[serde(default)]
    #[ts(optional)]
    pub snapshot: Option<PtySessionSnapshot>,
    #[serde(default)]
    #[ts(optional)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    #[ts(optional)]
    pub exit_signal: Option<i32>,
    #[serde(default)]
    #[ts(optional)]
    pub message: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub has_running_subprocess: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub cols: Option<u16>,
    #[serde(default)]
    #[ts(optional)]
    pub rows: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PtyMetadataEvent {
    pub kind: String,
    #[serde(default)]
    #[ts(optional)]
    pub terminals: Option<Vec<PtySummary>>,
    #[serde(default)]
    #[ts(optional)]
    pub terminal: Option<PtySummary>,
    #[serde(default)]
    #[ts(optional)]
    pub thread_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub terminal_id: Option<String>,
}

fn default_project_create_init_git() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateNewParams {
    #[serde(default)]
    #[ts(optional)]
    pub parent_path: Option<String>,
    pub name: String,
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default = "default_project_create_init_git")]
    pub init_git: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateNewResult {
    pub project: Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCloneParams {
    pub url: String,
    pub parent_path: String,
    #[serde(default)]
    #[ts(optional)]
    pub directory_name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub protocol: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub wait: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub register_project: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCloneJobSnapshot {
    pub project_id: String,
    pub workspace_root: String,
    pub title: String,
    pub url: String,
    pub parent_path: String,
    pub directory_name: String,
    pub stage: String,
    pub phase: String,
    #[ts(type = "number | null")]
    pub percent: Option<u8>,
    pub detail: Option<String>,
    #[ts(type = "number")]
    pub started_at_ms: i64,
    #[ts(type = "number | null")]
    pub ended_at_ms: Option<i64>,
    pub error: Option<String>,
    #[ts(type = "number")]
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCloneResult {
    pub snapshot: GitCloneJobSnapshot,
    pub project: Option<Project>,
    pub workspace_root: String,
    pub title: String,
    pub already_cloned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCloneActionParams {
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCloneActionResult {
    pub accepted: bool,
    pub snapshot: Option<GitCloneJobSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCloneListResult {
    pub clones: Vec<GitCloneJobSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitLookupRepositoryParams {
    pub reference: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitRepositoryInfo {
    pub provider: String,
    pub host: String,
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub description: Option<String>,
    pub default_branch: Option<String>,
    pub is_private: bool,
    pub html_url: String,
    pub https_clone_url: String,
    pub ssh_clone_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPublishRepositoryParams {
    pub cwd: String,
    pub name: String,
    pub visibility: String,
    #[serde(default)]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub remote_name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub protocol: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPublishRepositoryResult {
    pub provider: String,
    pub remote_name: String,
    pub remote_url: String,
    pub status: String,
    pub branch: Option<String>,
    pub repository: GitRepositoryInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GhAuthAccount {
    pub host: String,
    pub login: String,
    pub active: bool,
    #[serde(default)]
    #[ts(optional)]
    pub protocol: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemSourceControlDiscoveryResult {
    pub git_available: bool,
    pub git_version: Option<String>,
    pub git_detail: Option<String>,
    pub gh_available: bool,
    pub gh_version: Option<String>,
    pub gh_detail: Option<String>,
    pub gh_authenticated: bool,
    pub gh_account: Option<GhAuthAccount>,
    pub gh_auth_detail: Option<String>,
}

/// `git.project_identities`: each project's repository root and primary remote, for grouping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitProjectIdentitiesParams {
    /// Only these projects; all when absent.
    #[serde(default)]
    #[ts(optional)]
    pub project_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitProjectIdentity {
    pub project_id: String,
    /// Work tree root of the repository holding the project folder.
    pub root_path: String,
    pub remote_name: Option<String>,
    pub remote_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitProjectIdentitiesResult {
    /// Projects outside a git repository are left out.
    pub identities: Vec<GitProjectIdentity>,
}

/// How `thread.generate_branch_name` names the branch (Settings → Worktrees → Branch naming).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BranchNamingModeParam {
    Static,
    Semantic,
    Custom,
}

/// `thread.generate_branch_name`: renames a worktree thread's temporary branch
/// (`kc/<thread id>/…`) to one generated from its first message. A branch the user already
/// renamed, or one with an upstream, is left alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGenerateBranchNameParams {
    pub thread_id: String,
    pub text_generation_agent_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub text_generation_model: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub text_generation_config_values: Option<Vec<AgentConfigValue>>,
    pub mode: BranchNamingModeParam,
    /// Static mode's prefix.
    #[serde(default)]
    #[ts(optional)]
    pub prefix: Option<String>,
    /// Custom mode's instructions.
    #[serde(default)]
    #[ts(optional)]
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGenerateBranchNameResult {
    pub thread: Thread,
    /// Whether the branch was renamed.
    pub renamed: bool,
}

/// `system.background_status`: what the daemon's background activity is doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemBackgroundStatus {
    /// Background work (git fetch, provider health checks) is paused by a power policy.
    pub paused: bool,
    /// `on_battery`, `low_power` or `locked`.
    pub pause_reasons: Vec<String>,
    pub on_battery: bool,
    pub low_power: bool,
    pub locked: bool,
    /// A sleep inhibitor is held because agents are working.
    pub keeping_awake: bool,
    #[ts(type = "number")]
    pub git_fetch_interval_ms: i64,
    #[ts(type = "number")]
    pub provider_health_interval_ms: i64,
    #[ts(type = "number | null")]
    pub last_git_fetch_at_ms: Option<i64>,
}

/// `system.host_resources`: how busy the machine running the daemon is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemHostResourcesResult {
    #[ts(type = "number")]
    pub sampled_at_ms: u64,
    /// Share of all CPU time in use since the previous sample, from 0 to 1.
    pub cpu_utilization: Option<f64>,
    pub cpu_count: u32,
    #[ts(type = "number")]
    pub available_memory_bytes: u64,
    #[ts(type = "number")]
    pub total_memory_bytes: u64,
    /// The volume holding the daemon's data directory; null when it cannot be read.
    pub disk: Option<SystemHostDiskUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemHostDiskUsage {
    #[ts(type = "number")]
    pub available_bytes: u64,
    #[ts(type = "number")]
    pub total_bytes: u64,
}

/// `workspace.list_folders`: a project's folders as they are on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListFoldersParams {
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFolderInfo {
    pub name: String,
    pub path: String,
    /// `git`, `plain` or `missing`.
    pub state: String,
    /// A repository found directly inside the project folder, not one someone added.
    pub discovered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListFoldersResult {
    pub folders: Vec<WorkspaceFolderInfo>,
}

/// `workspace.scan_folders`: the folders one level under `workspace_root`, or the ones a
/// `.code-workspace` file there lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceScanFoldersParams {
    pub workspace_root: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceScannedFolderInfo {
    pub path: String,
    pub name: String,
    pub is_git_repository: bool,
    /// `child` or `code-workspace`.
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceScanFoldersResult {
    pub workspace_root: String,
    pub is_git_repository: bool,
    pub code_workspace_file: Option<String>,
    pub folders: Vec<WorkspaceScannedFolderInfo>,
}

/// `workspace.find_favicon`: the icon file a project folder most likely uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFindFaviconParams {
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFindFaviconResult {
    /// Relative to `cwd`; null when none was found.
    pub path: Option<String>,
}

/// `workspace.app_icon`: a native app's icon as a PNG. Exactly one of the fields names the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceAppIconParams {
    /// A `.app` bundle path.
    #[serde(default)]
    #[ts(optional)]
    pub app_path: Option<String>,
    /// A bundle identifier, such as `com.apple.Safari`.
    #[serde(default)]
    #[ts(optional)]
    pub app_id: Option<String>,
    /// The app's name, as in `/Applications/<name>.app`.
    #[serde(default)]
    #[ts(optional)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceAppIconResult {
    /// The folder holding the converted icon, for `attachment.create_asset_url`'s `cwd`; null
    /// when the app or its icon was not found or this platform cannot convert it.
    pub cwd: Option<String>,
    /// The PNG's file name inside `cwd`.
    pub path: Option<String>,
}

/// A skill an agent can use (`SKILL.md` frontmatter).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSkill {
    pub name: String,
    pub description: Option<String>,
    /// The skill's `SKILL.md`.
    pub path: String,
    /// `user` or `project`.
    pub scope: String,
    /// Only the user can invoke it (Claude `disable-model-invocation: true`).
    pub disable_model_invocation: bool,
    /// The user can invoke it (Claude `user-invocable`, default true).
    pub user_invocable: bool,
}

/// `agent.list_skills`: each agent's skills, with `cwd`'s project skills when given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentListSkillsParams {
    pub agent_ids: Vec<String>,
    #[serde(default)]
    #[ts(optional)]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSkillList {
    pub agent_id: String,
    pub skills: Vec<AgentSkill>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentListSkillsResult {
    pub agents: Vec<AgentSkillList>,
}

/// `gh.run`: one vetted GitHub CLI command run in `cwd` (a project or worktree root) for the
/// pull request and issue pages. `args` starts with the `gh` command (`pr list`, `api ...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GhRunParams {
    pub cwd: String,
    pub args: Vec<String>,
    /// Written to `gh`'s stdin, for `--body-file -` and `--input -`.
    #[serde(default)]
    #[ts(optional)]
    pub stdin: Option<String>,
}

/// What `gh.run` printed. A non-zero exit is still a result (`success: false`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GhRunResult {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// `thread.set_links`: replaces a thread's linked pull requests and/or issues. An absent list
/// is left unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSetLinksParams {
    pub thread_id: String,
    #[serde(default)]
    #[ts(optional, type = "Array<unknown>")]
    pub pull_requests: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    #[ts(optional, type = "Array<unknown>")]
    pub issues: Option<Vec<serde_json::Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSetLinksResult {
    pub thread: Thread,
}

/// `agent.registry.search`: agents in the ACP registry that KingsCode can install on this
/// computer, matching `query` (case-insensitive, against id, name and description). An empty
/// query lists them all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentRegistrySearchParams {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub limit: Option<u32>,
}

/// One ACP registry agent as listed by `agent.registry.search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentRegistryAgent {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: Vec<String>,
    pub license: Option<String>,
    pub website: Option<String>,
    pub repository: Option<String>,
    pub icon: Option<String>,
    /// `binary`, `npx` or `uvx`: how this computer would install it.
    pub distribution: String,
    /// `sha256` when the download is checked against a published checksum, else `registry`.
    pub integrity: String,
    /// The command a saved agent runs to start it (`kingscode-acp-<id>`).
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentRegistrySearchResult {
    pub agents: Vec<AgentRegistryAgent>,
}

/// Terminal attribution for a listening local dev server (`local_servers.subscribe`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LocalServerTerminalAttribution {
    pub thread_id: String,
    pub terminal_id: String,
}

/// Agent attribution for a listening local dev server (`local_servers.subscribe`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LocalServerAgentAttribution {
    pub thread_id: String,
}

/// A local TCP server started by a KingsCode thread's terminal, project action, or agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredLocalServerInfo {
    pub host: String,
    pub port: u16,
    pub url: String,
    pub process_name: Option<String>,
    pub pid: Option<u32>,
    pub terminal: Option<LocalServerTerminalAttribution>,
    pub agent: Option<LocalServerAgentAttribution>,
}

/// Snapshot and topic payload for `local_servers.subscribe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LocalServersListResult {
    pub servers: Vec<DiscoveredLocalServerInfo>,
    #[ts(type = "number")]
    pub scanned_at_ms: i64,
}

/// Parameters for opening a preview tunnel to a local server.
/// Omit the loopback host to prefer IPv4 and fall back to IPv6.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewOpenTunnelParams {
    /// Local TCP port to forward through the tunnel.
    pub port: u16,
    #[ts(optional)]
    pub host: Option<String>,
}

/// Connection details returned when a preview tunnel is opened.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewOpenTunnelResult {
    /// Token identifying the newly opened tunnel.
    pub token: String,
    /// Local TCP port forwarded by the tunnel.
    pub port: u16,
    /// Path used to connect to the tunnel.
    pub tunnel_path: String,
    /// Path used to access the preview through the proxy.
    pub proxy_path: String,
}

impl std::fmt::Debug for PreviewOpenTunnelResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Both paths embed independently usable credentials.
        formatter
            .debug_struct("PreviewOpenTunnelResult")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// Parameters for closing an existing preview tunnel.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewCloseTunnelParams {
    /// Token returned when the tunnel was opened.
    pub token: String,
}

impl std::fmt::Debug for PreviewCloseTunnelParams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreviewCloseTunnelParams")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[test]
fn preview_debug_omits_credentials_and_paths() {
    let opened = PreviewOpenTunnelResult {
        token: String::from("secret-tunnel"),
        port: 3000,
        tunnel_path: String::from("/api/preview-tunnel/secret-tunnel"),
        proxy_path: String::from("/api/preview-proxy/secret-proxy"),
    };
    assert!(!format!("{opened:?}").contains("secret"));
    let closed = PreviewCloseTunnelParams {
        token: opened.token,
    };
    assert!(!format!("{closed:?}").contains("secret"));
}

/// Empty response returned when a preview tunnel is closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PreviewCloseTunnelResult {}

/// User consent preference for anonymous product telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryConsent {
    Unset,
    OptedIn,
    OptedOut,
}

/// Reason anonymous telemetry emission is currently inactive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryDisabledReason {
    EnvDoNotTrack,
    EnvDisabled,
    CiEnvironment,
    NotConfigured,
    ConsentUnset,
    ConsentOptedOut,
}

/// Current telemetry consent and effective delivery state (`telemetry.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryStatusResult {
    pub consent: TelemetryConsent,
    pub effective_enabled: bool,
    pub disabled_reason: Option<TelemetryDisabledReason>,
    pub install_id_hash: String,
    pub endpoint_configured: bool,
}

/// Params for `telemetry.set_consent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySetConsentParams {
    pub consent: TelemetryConsent,
}

/// Response for `telemetry.set_consent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySetConsentResult {
    pub status: TelemetryStatusResult,
}

/// Closed allowlist of UI-originated telemetry events (`telemetry.track`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryUiEventKind {
    OnboardingStarted,
    OnboardingStepViewed,
    OnboardingCompleted,
    OnboardingSkipped,
    PreviewOpened,
    TerminalOpened,
}

/// Params for `telemetry.track`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryTrackParams {
    pub event: TelemetryUiEventKind,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub step: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub mode: Option<String>,
}

/// Response for `telemetry.track`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryTrackResult {
    pub accepted: bool,
}
