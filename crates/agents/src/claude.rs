//! Native Claude Code adapter: a non-blocking Session Actor speaking the Claude Code CLI
//! `stream-json` control protocol (`claude -p --input-format stream-json ...`) over NDJSON
//! stdio, plus the short-lived probe and sign-out used outside any thread.
//!
//! Every inbound line is parsed into a `serde_json::Value` first; unknown or malformed frames
//! are logged and skipped so protocol drift never fails a turn. Inbound `control_request`s are
//! always answered (unknown subtypes with an error) so the CLI never deadlocks.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine;
use kingscode_core::CoreStore;
use kingscode_core::rules::{RuleVerdict, permission_subject_from_claude_tool, rule_candidate};
use kingscode_env::anthropic_base_url::{describe as describe_base_url, detect_anthropic_base_url};
use kingscode_env::default_home_dir;
use kingscode_env::shell::resolved_tokio_command;
use kingscode_protocol::{
    AcpAgentConfig, AgentAccount, AgentAuthMethod, AgentAuthMethodKind, AgentAuthState,
    AgentBackgroundTask, AgentConfigChoice, AgentConfigOption, AgentConfigValue, AgentProbe,
    AgentSlashCommand, AgentUsageLimits, AgentUsageLimitsUnavailableReason, AgentUsageWindow,
    AgentUsageWindowKind, ApprovalDecision, ApprovalStatus, AttachmentRef, ContextBreakdown,
    DurableEvent, EphemeralDelta, InteractionMode, ProviderRetryStatus, ThreadStatus,
    TurnFailureClass, TurnStatus, UserInputAction, UserInputStatus,
};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::acp::{
    RunningProcess, SessionCommand, TurnEndedHook, TurnOutcome, format_prompt_with_attachments,
    now_epoch_ms, spawn_acp_process,
};
use crate::mcp_access::{McpSessionProvider, lease_for_claude, push_claude_mcp_args};
use crate::network_retry::{
    NETWORK_RETRY_CONTINUATION_PROMPT, NetworkRetryPolicy, is_transient_network_error,
    parse_claude_api_retry,
};
use crate::probe::{SPEED_CONFIG_ID, speed_option, wait_for_cancel};
use crate::tool_images::{ToolImages, collect_tool_images, output_with_notes, store_tool_images};
use crate::usage_limit::{claude_rate_limit_event_reset_ms, claude_result_usage_limit};
use crate::{TurnCheckpointHook, record_post_checkpoint, record_pre_checkpoint};

/// Request id of the `initialize` control request sent right after spawn.
const INIT_REQUEST_ID: &str = "init-1";
/// Request id of the probe's `get_usage` control request, sent after `initialize`.
const USAGE_REQUEST_ID: &str = "usage-1";
const PROBE_USAGE_TIMEOUT: Duration = Duration::from_secs(10);
const SESSION_WINDOW_MINS: u32 = 300;
const WEEK_WINDOW_MINS: u32 = 10_080;
const MAX_INLINE_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_INLINE_IMAGE_BYTES_U64: u64 = 10 * 1024 * 1024;
/// Wait after the `interrupt` control request before sending `SIGINT` to the CLI.
const INTERRUPT_SIGINT_AFTER: Duration = Duration::from_secs(1);
/// Further wait after `SIGINT` before killing the process group.
const INTERRUPT_KILL_AFTER: Duration = Duration::from_secs(2);
/// How long the probe waits for Claude Code to answer `initialize`. A cold start can take
/// several seconds on a busy machine (antivirus scanning the CLI, other probes starting at
/// the same time), so this matches the time ACP agents get to finish their probe.
const PROBE_INIT_TIMEOUT: Duration = Duration::from_secs(20);
const AUTH_COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
const STDERR_IN_ERROR_MAX_BYTES: usize = 1024;

/// Flags every Claude Code process gets: NDJSON in and out, permission prompts over stdio,
/// and user-level settings only. Repository `.claude/settings*.json` files are untrusted:
/// their hooks would run commands and their `permissions.allow` rules would pre-approve tools
/// without ever reaching KingsCode's approval flow.
const PROBE_ARGS: [&str; 12] = [
    "-p",
    "--output-format",
    "stream-json",
    "--input-format",
    "stream-json",
    "--verbose",
    "--permission-mode",
    "default",
    "--permission-prompt-tool",
    "stdio",
    "--setting-sources",
    "user",
];

/// Configuration for spawning a Claude Code CLI process for a thread.
#[derive(Debug, Clone)]
pub struct ClaudeLaunchConfig {
    pub thread_id: String,
    pub provider_agent_id: String,
    /// Session to `--resume`, if the thread already has one.
    pub existing_session_id: Option<String>,
    /// Adds `--fork-session` to the first `--resume` (after a rollback).
    pub fork_session: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Each model's launch effort from the agent's last probe (see
    /// [`claude_default_efforts`]), keyed like the model picker (`default` for no model).
    pub default_efforts: BTreeMap<String, Option<String>>,
    pub cwd: PathBuf,
    pub command: String,
    pub extra_args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Whether repository `.claude/settings*.json` files (`project`, `local`) are trusted
    /// for this project's sessions.
    pub trust_claude_settings: bool,
    pub retry_policy: NetworkRetryPolicy,
    /// Whether the CLI may ask, when a long-idle session resumes, to compact it first
    /// (`resume_return`). Off when the thread's idle compaction mode is "off".
    pub resume_return_dialog: bool,
}

/// The `request_user_dialog` kind the CLI sends when a long-idle session resumes.
const RESUME_RETURN_DIALOG_KIND: &str = "resume_return";
/// The resume question's answers, matched by the UI (`packages/shared/src/claudeCompaction.ts`).
const RESUME_COMPACTION_COMPACT_ANSWER: &str = "Compact and continue";
const RESUME_COMPACTION_KEEP_ANSWER: &str = "Keep full history";
const RESUME_COMPACTION_NEVER_ANSWER: &str = "Don't ask again";

/// The resume question, worded exactly as `formatClaudeResumeCompactionQuestion` in the UI,
/// which recognizes it by this text.
fn resume_compaction_question(age_minutes: u64, estimated_tokens: u64) -> String {
    let age = if age_minutes >= 60 {
        format!("{}h {}m", age_minutes / 60, age_minutes % 60)
    } else {
        format!("{age_minutes}m")
    };
    format!(
        "This session is {age} old and uses {} tokens. Compact it before continuing?",
        group_thousands(estimated_tokens)
    )
}

/// `1234567` as `1,234,567`, as `toLocaleString("en-US")` writes it.
fn group_thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// The user-input schema for the resume question: one required choice keyed by the question
/// text, so its answer reads as `{ question: label }` the way the UI looks for it.
fn resume_compaction_schema(question: &str) -> Value {
    let option = |label: &str, description: &str| json!({ "const": label, "title": label, "description": description });
    json!({
        "type": "object",
        "properties": {
            question: {
                "type": "string",
                "title": "Resume session",
                "description": question,
                "oneOf": [
                    option(
                        RESUME_COMPACTION_COMPACT_ANSWER,
                        "Resume with a summary and use fewer tokens.",
                    ),
                    option(
                        RESUME_COMPACTION_KEEP_ANSWER,
                        "Resume without changing the conversation.",
                    ),
                    option(
                        RESUME_COMPACTION_NEVER_ANSWER,
                        "Keep full history and skip future resume prompts.",
                    ),
                ],
            },
        },
        "required": [question],
    })
}

/// The CLI's `resume_return` result for the user's answer: `compact`, `never`, or `continue`
/// (keep full history, also for a declined or unrecognized answer).
fn resume_return_result(question: &str, content: Option<&Value>) -> &'static str {
    match content
        .and_then(|content| content.get(question))
        .and_then(Value::as_str)
    {
        Some(RESUME_COMPACTION_COMPACT_ANSWER) => "compact",
        Some(RESUME_COMPACTION_NEVER_ANSWER) => "never",
        _ => "continue",
    }
}

/// The effort a model runs at when the user has not picked one. Without `--effort` the CLI uses
/// a server-chosen level that can sit well above what everyday work needs, which drains plan
/// limits faster for the same task. `None` leaves the CLI's own choice: an unknown model, one
/// without effort levels, or no model at all (`default` follows the account and the user's
/// settings, so only the probe's resolved model says which one runs; see [`launch_effort`]).
/// The bare aliases name the current models.
pub fn default_claude_effort(model: Option<&str>) -> Option<&'static str> {
    let Some(base) = model.map(normalized_model_id) else {
        return None;
    };
    // Dated ids (`claude-opus-5-5-20260101`) take their model's default.
    let matches = |id: &str| base == id || base.starts_with(&format!("{id}-2"));
    if base.is_empty() || base == "default" {
        return None;
    }
    if base == "opus" || base == "fable" || base == "haiku" {
        return Some("medium");
    }
    if base == "sonnet" {
        return Some("high");
    }
    const MEDIUM: [&str; 5] = [
        "claude-opus-5-5",
        "claude-fable-5-2",
        "claude-fable-5-1",
        "claude-fable-5",
        "claude-haiku-5-5",
    ];
    const HIGH: [&str; 7] = [
        "claude-sonnet-5-5",
        "claude-sonnet-5",
        "claude-sonnet-4-6",
        "claude-opus-5",
        "claude-opus-4-8",
        "claude-opus-4-6",
        "claude-opus-4-5",
    ];
    if MEDIUM.iter().any(|id| matches(id)) {
        Some("medium")
    } else if HIGH.iter().any(|id| matches(id)) {
        Some("high")
    } else if matches("claude-opus-4-7") {
        Some("xhigh")
    } else {
        None
    }
}

/// A model id reduced to the Anthropic name it stands for: lowercased, without the context
/// window suffix (`claude-opus-5-5[1m]`), a Vertex version (`claude-opus-5-5@20260101`), a
/// Bedrock region prefix and version (`us.anthropic.claude-opus-5-5-v1:0`).
fn normalized_model_id(model: &str) -> String {
    let lower = model.trim().to_ascii_lowercase();
    let base = match lower.split_once(['[', '@']) {
        Some((base, _)) => base,
        None => lower.as_str(),
    };
    let base = match base.find("claude-") {
        Some(start) if start > 0 => match base.get(start..) {
            Some(rest) => rest,
            None => base,
        },
        _ => base,
    };
    // Bedrock's `-v1:0` / `-v1` version suffix.
    let base = match base.rsplit_once("-v") {
        Some((name, version))
            if !version.is_empty()
                && version
                    .split(':')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())) =>
        {
            name
        }
        _ => base,
    };
    base.to_string()
}

/// Whether `args` set `flag`, as `--flag value` or `--flag=value`.
fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| {
        arg == flag
            || arg
                .strip_prefix(flag)
                .is_some_and(|rest| rest.starts_with('='))
    })
}

/// Each model's launch effort from a probe's per-model effort options: the model's default
/// when it offers that level, `None` when it does not (so no `--effort` is passed).
pub(crate) fn claude_default_efforts(probe: &AgentProbe) -> BTreeMap<String, Option<String>> {
    probe
        .model_config_options
        .iter()
        .filter_map(|(model, options)| {
            options
                .iter()
                .find(|option| option.id == "effort")
                .map(|option| (model.clone(), option.current_value.clone()))
        })
        .collect()
}

/// The effort a session process launches with: the user's pick, else the model's default as
/// the last probe saw it (which knows what `default` resolves to and which levels the model
/// offers), else the built-in table.
pub(crate) fn launch_effort(
    model: Option<&str>,
    effort: Option<&str>,
    default_efforts: &BTreeMap<String, Option<String>>,
) -> Option<String> {
    if let Some(effort) = effort.map(str::trim).filter(|effort| !effort.is_empty()) {
        return Some(effort.to_string());
    }
    let key = match model.map(str::trim).filter(|model| !model.is_empty()) {
        Some(model) => model,
        None => "default",
    };
    match default_efforts.get(key) {
        Some(probed) => probed.clone(),
        None => default_claude_effort(model).map(str::to_string),
    }
}

/// Whether the user turned thinking off, or set its budget, outside the agent's extra args:
/// `MAX_THINKING_TOKENS` in the agent's environment or in a Claude settings file's `env`, or
/// `alwaysThinkingEnabled: false` in the settings the session loads. The session then leaves
/// thinking to the CLI instead of passing `--thinking adaptive`.
async fn thinking_configured_outside(
    env: &BTreeMap<String, String>,
    cwd: &Path,
    trust_claude_settings: bool,
) -> bool {
    if env.contains_key("MAX_THINKING_TOKENS") {
        return true;
    }
    let config_dir = match env
        .get("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.trim().is_empty())
    {
        Some(dir) => Some(PathBuf::from(dir)),
        None => env.get("HOME").map(|home| Path::new(home).join(".claude")),
    };
    // Lowest precedence first: user, then the repository's shared and local settings.
    let mut files: Vec<PathBuf> = config_dir
        .into_iter()
        .map(|dir| dir.join("settings.json"))
        .collect();
    if trust_claude_settings {
        files.push(cwd.join(".claude").join("settings.json"));
        files.push(cwd.join(".claude").join("settings.local.json"));
    }
    let mut always_thinking: Option<bool> = None;
    for file in files {
        let Ok(text) = tokio::fs::read_to_string(&file).await else {
            continue;
        };
        let Ok(settings) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if settings.pointer("/env/MAX_THINKING_TOKENS").is_some() {
            return true;
        }
        if let Some(enabled) = settings
            .get("alwaysThinkingEnabled")
            .and_then(Value::as_bool)
        {
            always_thinking = Some(enabled);
        }
    }
    always_thinking == Some(false)
}

/// CLI arguments for a session process. `--fork-session` is only meaningful with `--resume`,
/// so it is dropped without a session id; `default` (or an empty value) means "no `--model`".
/// `thinking_set_elsewhere` (see [`thinking_configured_outside`]) leaves thinking to the CLI.
pub fn claude_session_args(
    resume_session_id: Option<&str>,
    fork_session: bool,
    model: Option<&str>,
    effort: Option<&str>,
    extra_args: &[String],
    trust_claude_settings: bool,
    thinking_set_elsewhere: bool,
) -> Vec<String> {
    let setting_sources = if trust_claude_settings {
        "user,project,local"
    } else {
        "user"
    };
    let mut args: Vec<String> = vec![
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--include-partial-messages".into(),
        "--replay-user-messages".into(),
        // Current CLIs stream thinking blocks with empty text unless a display mode is set,
        // which leaves the work log with no reasoning. Extra args can still pass `omitted`.
        "--thinking-display".into(),
        "summarized".into(),
        "--permission-mode".into(),
        "default".into(),
        "--permission-prompt-tool".into(),
        "stdio".into(),
        "--setting-sources".into(),
        setting_sources.into(),
    ];
    // Adaptive thinking, as the Agent SDK requests it with summaries on, unless the user chose
    // their own thinking mode or budget (in the extra args, the environment or their Claude
    // settings) or turned the summaries off. `--thinking-display summarized` above already
    // shows the summaries, so no inline `--settings` JSON is needed.
    let thinking_omitted = extra_args.windows(2).any(
        |pair| matches!(pair, [flag, value] if flag == "--thinking-display" && value == "omitted"),
    ) || extra_args
        .iter()
        .any(|arg| arg == "--thinking-display=omitted");
    if !thinking_omitted
        && !thinking_set_elsewhere
        && !has_flag(extra_args, "--thinking")
        && !has_flag(extra_args, "--max-thinking-tokens")
    {
        args.push("--thinking".into());
        args.push("adaptive".into());
    }
    if let Some(sid) = resume_session_id
        .map(str::trim)
        .filter(|sid| !sid.is_empty())
    {
        args.push("--resume".into());
        args.push(sid.to_string());
        if fork_session {
            args.push("--fork-session".into());
        }
    }
    if let Some(model) = model
        .map(str::trim)
        .filter(|model| !model.is_empty() && *model != "default")
    {
        args.push("--model".into());
        args.push(model.to_string());
    }
    if let Some(effort) = effort.map(str::trim).filter(|effort| !effort.is_empty()) {
        args.push("--effort".into());
        args.push(effort.to_string());
    }
    args.extend(extra_args.iter().cloned());
    args
}

/// The speed option's value that runs a Claude Code session in Fast mode.
const CLAUDE_FAST_SPEED: &str = "fast";

/// `extra_args` led by the `--settings` that turns Fast mode on when `fast_mode` is set. Claude
/// Code keeps Fast mode off for SDK clients unless their launch settings opt in. Only the last
/// `--settings` applies, so one the user passes in `extra_args` still wins.
fn with_fast_mode_settings(fast_mode: bool, extra_args: &[String]) -> Vec<String> {
    let mut args = Vec::with_capacity(extra_args.len() + 2);
    if fast_mode {
        args.push("--settings".to_string());
        args.push(r#"{"fastMode":true}"#.to_string());
    }
    args.extend(extra_args.iter().cloned());
    args
}

/// A partially streamed text or thinking block.
struct StreamBlock {
    message_id: String,
    content_index: u32,
    text: String,
    offset: u64,
}

struct ClaudePromptRequest {
    turn_id: String,
    text: String,
    attachments: Vec<AttachmentRef>,
    model: Option<String>,
    config_values: Vec<AgentConfigValue>,
    interaction_mode: InteractionMode,
    pre_commit_sha: Option<String>,
}

struct ClaudeRetryState {
    attempt: u32,
    max_attempts: Option<u32>,
    message: String,
    started_at: Instant,
    is_daemon_managed: bool,
}

struct PendingClaudeRetry {
    deadline: Instant,
}

struct ClaudeTurn {
    turn_id: String,
    pre_commit_sha: Option<String>,
    original_text: String,
    original_attachments: Vec<AttachmentRef>,
    interaction_mode: InteractionMode,
    /// The CLI started this turn itself (a background-task wake); no prompt was sent for it.
    is_continuation: bool,
    has_progress: bool,
    active_retry: Option<ClaudeRetryState>,
    produced_proposed_plan: bool,
    last_assistant_message: Option<String>,
    is_interrupting: bool,
    next_content_index: u32,
    text_block: Option<StreamBlock>,
    thinking_block: Option<StreamBlock>,
    /// Thinking finalized from `content_block_stop`; a later `assistant` frame repeating the
    /// same text is skipped so it is never stored twice.
    stream_finalized_thinking: Vec<String>,
    last_context_used: Option<i64>,
    /// Context occupancy of the turn's latest main-thread API request. The `result` frame's
    /// usage sums every request in the turn, so it overstates the window after tool round-trips.
    last_request_context: Option<u64>,
    last_context_size: Option<i64>,
    last_cost_usd: Option<f64>,
    /// The reset time of a `rate_limit_event` that refused a request this turn (epoch ms).
    rate_limit_reset_at_ms: Option<i64>,
    /// Tool calls started this turn that have no result yet, in start order.
    open_tool_calls: Vec<String>,
}

impl ClaudeTurn {
    fn new(
        turn_id: String,
        pre_commit_sha: Option<String>,
        original_text: String,
        original_attachments: Vec<AttachmentRef>,
        interaction_mode: InteractionMode,
    ) -> Self {
        Self {
            turn_id,
            pre_commit_sha,
            original_text,
            original_attachments,
            interaction_mode,
            is_continuation: false,
            has_progress: false,
            active_retry: None,
            produced_proposed_plan: false,
            last_assistant_message: None,
            is_interrupting: false,
            next_content_index: 0,
            text_block: None,
            thinking_block: None,
            stream_finalized_thinking: Vec::new(),
            last_context_used: None,
            last_request_context: None,
            last_context_size: None,
            last_cost_usd: None,
            rate_limit_reset_at_ms: None,
            open_tool_calls: Vec::new(),
        }
    }

    fn new_block(&mut self) -> StreamBlock {
        let content_index = self.next_content_index;
        self.next_content_index += 1;
        StreamBlock {
            message_id: Uuid::new_v4().to_string(),
            content_index,
            text: String::new(),
            offset: 0,
        }
    }
}

/// An inbound `can_use_tool` request waiting for the user.
struct PendingClaudeApproval {
    request_id: String,
    original_input: Value,
    turn_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AskUserOption {
    label: String,
    description: Option<String>,
    preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AskUserQuestion {
    question: String,
    header: Option<String>,
    options: Vec<AskUserOption>,
    multi_select: bool,
}

/// Prefix of the `get_context_usage` control requests the session sends.
const CONTEXT_USAGE_REQUEST_PREFIX: &str = "ctx";

/// What a `get_context_usage` answer says about the context: tokens of the system prompt, tools,
/// MCP tools, memory files, skills and agents, and room held back for compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClaudeContextSplit {
    instructions: u64,
    reserved: u64,
}

/// A `ContextUsage` event as appended, to append again with a newer breakdown.
#[derive(Debug, Clone, PartialEq)]
struct LastContextUsage {
    turn_id: String,
    used: u64,
    size: u64,
    cost_usd: Option<f64>,
    auto_compact_threshold: Option<u64>,
    breakdown: Option<ContextBreakdown>,
}

/// Reads a `get_context_usage` answer's categories. Each has a `kind` (`used`, `free`,
/// `buffer`, `deferred`); older CLIs leave it out, so it falls back to the category id the way
/// the CLI itself does. Every used category except `messages` is instructions and tools;
/// buffers are reserved. `None` without a category list.
fn parse_context_split(response: &Value) -> Option<ClaudeContextSplit> {
    let Some(categories) = response.get("categories").and_then(Value::as_array) else {
        return None;
    };
    let mut split = ClaudeContextSplit {
        instructions: 0,
        reserved: 0,
    };
    for category in categories {
        let tokens = match category.get("tokens").and_then(Value::as_f64) {
            Some(tokens) if tokens.is_finite() && tokens > 0.0 => tokens.round() as u64,
            _ => continue,
        };
        let id = category.get("id").and_then(Value::as_str);
        let name = category.get("name").and_then(Value::as_str);
        let kind = match category.get("kind").and_then(Value::as_str) {
            Some(kind) => kind,
            None if id == Some("free_space") => "free",
            None if matches!(id, Some("autocompact_buffer" | "compact_buffer")) => "buffer",
            None if category.get("isDeferred").and_then(Value::as_bool) == Some(true) => "deferred",
            None => "used",
        };
        let is_messages = id == Some("messages") || (id.is_none() && name == Some("Messages"));
        match kind {
            "buffer" => split.reserved = split.reserved.saturating_add(tokens),
            "used" if !is_messages => {
                split.instructions = split.instructions.saturating_add(tokens);
            }
            _ => {}
        }
    }
    Some(split)
}

/// An inbound `can_use_tool` (`AskUserQuestion`) or `request_user_dialog` waiting for the
/// user's answers.
struct PendingClaudeUserInput {
    request_id: String,
    original_input: Value,
    questions: Vec<AskUserQuestion>,
    turn_id: Option<String>,
    /// For a `resume_return` dialog, its question text; the answer then goes back as a dialog
    /// result instead of `AskUserQuestion` input.
    resume_question: Option<String>,
}

fn extract_ask_user_questions(input: &Value) -> Option<Vec<AskUserQuestion>> {
    let Some(items) = input.get("questions").and_then(Value::as_array) else {
        return None;
    };
    let mut valid = Vec::new();
    for item in items {
        let Some(question) = item.get("question").and_then(Value::as_str) else {
            continue;
        };
        let Some(raw_options) = item.get("options").and_then(Value::as_array) else {
            continue;
        };
        let mut options = Vec::new();
        for opt in raw_options {
            let Some(label) = opt.get("label").and_then(Value::as_str) else {
                continue;
            };
            let description = opt
                .get("description")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_string);
            let preview = opt
                .get("preview")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_string);
            options.push(AskUserOption {
                label: label.to_string(),
                description,
                preview,
            });
        }
        if options.is_empty() {
            continue;
        }
        let header = item
            .get("header")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let multi_select = item.get("multiSelect").and_then(Value::as_bool) == Some(true);
        valid.push(AskUserQuestion {
            question: question.to_string(),
            header,
            options,
            multi_select,
        });
    }
    if valid.is_empty() { None } else { Some(valid) }
}

/// Converts `AskUserQuestion` input into the ACP form elicitation schema used by `claude-agent-acp`.
fn ask_user_questions_to_schema(questions: &[AskUserQuestion]) -> (String, Value) {
    let single = questions.len() == 1;
    let mut properties = serde_json::Map::new();
    for (index, question) in questions.iter().enumerate() {
        let enum_options: Vec<Value> = question
            .options
            .iter()
            .map(|option| {
                let mut obj = serde_json::Map::new();
                obj.insert("const".to_string(), Value::String(option.label.clone()));
                obj.insert("title".to_string(), Value::String(option.label.clone()));
                if let Some(ref description) = option.description {
                    obj.insert(
                        "description".to_string(),
                        Value::String(description.clone()),
                    );
                }
                if let Some(ref preview) = option.preview {
                    obj.insert(
                        "_meta".to_string(),
                        json!({
                            "_claude/askUserQuestionOption": {
                                "preview": preview,
                            }
                        }),
                    );
                }
                Value::Object(obj)
            })
            .collect();

        let field_key = format!("question_{index}");
        let mut field_obj = serde_json::Map::new();
        if question.multi_select {
            field_obj.insert("type".to_string(), Value::String("array".to_string()));
            field_obj.insert("items".to_string(), json!({ "anyOf": enum_options }));
        } else {
            field_obj.insert("type".to_string(), Value::String("string".to_string()));
            field_obj.insert("oneOf".to_string(), Value::Array(enum_options));
        }
        if let Some(ref header) = question.header {
            field_obj.insert("title".to_string(), Value::String(header.clone()));
        }
        if !single {
            field_obj.insert(
                "description".to_string(),
                Value::String(question.question.clone()),
            );
        }
        properties.insert(field_key, Value::Object(field_obj));

        let custom_key = format!("question_{index}_custom");
        let custom_description = if question.multi_select {
            "Type your own answer to add to your selection above (optional)."
        } else {
            "Type your own answer, or add a note to the option you chose above (optional)."
        };
        properties.insert(
            custom_key,
            json!({
                "type": "string",
                "title": "Other",
                "description": custom_description,
            }),
        );
    }

    let message = match questions.first() {
        Some(first) if single => first.question.clone(),
        _ => "Please answer the following questions.".to_string(),
    };
    (
        message,
        json!({
            "type": "object",
            "properties": properties,
        }),
    )
}

fn scalar_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn join_multi_select_answer(items: &[String]) -> String {
    items
        .iter()
        .map(|item| {
            if item.contains(", ") || item.contains('"') {
                match serde_json::to_string(item) {
                    Ok(quoted) => quoted,
                    Err(_) => item.clone(),
                }
            } else {
                item.clone()
            }
        })
        .collect::<Vec<String>>()
        .join(", ")
}

fn with_empty_answers(original_input: &Value) -> Value {
    let mut updated = match original_input.as_object() {
        Some(obj) => obj.clone(),
        None => serde_json::Map::new(),
    };
    updated.insert("answers".to_string(), json!({}));
    Value::Object(updated)
}

/// Folds accepted form-elicitation `content` back into `AskUserQuestion` `updatedInput`,
/// matching `claude-agent-acp`'s `applyAskElicitationResponse`.
fn apply_ask_elicitation_response(
    original_input: &Value,
    questions: &[AskUserQuestion],
    content: &Value,
) -> Value {
    let mut answers = serde_json::Map::new();
    let mut annotations = serde_json::Map::new();

    for (index, question) in questions.iter().enumerate() {
        let custom_key = format!("question_{index}_custom");
        let custom_text = match content.get(&custom_key).and_then(Value::as_str) {
            Some(text) => text.trim(),
            None => "",
        };

        let field_key = format!("question_{index}");
        let picks: Vec<String> = match content.get(&field_key) {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(scalar_to_string)
                .filter(|item| !item.is_empty())
                .collect(),
            Some(val) => scalar_to_string(val)
                .into_iter()
                .filter(|item| !item.is_empty())
                .collect(),
            None => Vec::new(),
        };

        if question.multi_select {
            let mut combined = picks;
            if !custom_text.is_empty() {
                combined.push(custom_text.to_string());
            }
            let joined = join_multi_select_answer(&combined);
            if !joined.is_empty() {
                answers.insert(question.question.clone(), Value::String(joined));
            }
            continue;
        }

        let picked = picks.join(", ");
        if picked.is_empty() {
            if !custom_text.is_empty() {
                answers.insert(
                    question.question.clone(),
                    Value::String(custom_text.to_string()),
                );
            }
            continue;
        }

        answers.insert(question.question.clone(), Value::String(picked));
        if !custom_text.is_empty() {
            annotations.insert(question.question.clone(), json!({ "notes": custom_text }));
        }
    }

    let mut updated = match original_input.as_object() {
        Some(obj) => obj.clone(),
        None => serde_json::Map::new(),
    };
    updated.insert("answers".to_string(), Value::Object(answers));
    if !annotations.is_empty() {
        updated.insert("annotations".to_string(), Value::Object(annotations));
    }
    Value::Object(updated)
}

/// How a turn ends.
enum TurnEnd {
    Completed {
        stop_reason: String,
    },
    Interrupted {
        reason: String,
    },
    Failed {
        message: String,
        auth_required: bool,
    },
    /// The account's usage limit stopped the turn; `reset_at_ms` is when it resets, if known.
    UsageLimited {
        message: String,
        reset_at_ms: Option<i64>,
    },
}

/// Escalation step armed by an interrupt.
#[derive(Clone, Copy)]
enum InterruptStage {
    SendSigint,
    ForceKill,
}

/// Spawns a non-blocking native Claude Code Session Actor for a thread.
pub fn spawn_claude_session_actor(
    config: ClaudeLaunchConfig,
    store: CoreStore,
    active_turns: Arc<AtomicUsize>,
    active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    turn_ended_hook: Option<TurnEndedHook>,
    checkpoint_hook: Option<Arc<dyn TurnCheckpointHook>>,
    mcp_provider: Option<Arc<dyn McpSessionProvider>>,
) -> mpsc::Sender<SessionCommand> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<SessionCommand>(64);
    tokio::spawn(async move {
        let actor = ClaudeActor {
            session_id: config.existing_session_id.clone(),
            fork_next_spawn: config.fork_session,
            model: config.model.clone(),
            effort: config.effort.clone(),
            // Each turn's config values carry the user's speed pick.
            fast_mode: false,
            config,
            store,
            active_turns,
            active_turns_hook,
            turn_ended_hook,
            checkpoint_hook,
            mcp_provider,
            process: None,
            launched_settings: None,
            current_permission_mode: "default".to_string(),
            initialized: false,
            pending_frames: Vec::new(),
            next_request_seq: 0,
            active_turn: None,
            pending_approvals: HashMap::new(),
            pending_user_inputs: HashMap::new(),
            context_split: None,
            last_context_usage: None,
            pending_retry: None,
            interrupt_stage: None,
            background_tasks: Vec::new(),
            background_task_calls: HashMap::new(),
            wake_pending: false,
        };
        actor.run(cmd_rx).await;
    });
    cmd_tx
}

struct ClaudeActor {
    config: ClaudeLaunchConfig,
    store: CoreStore,
    active_turns: Arc<AtomicUsize>,
    active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    turn_ended_hook: Option<TurnEndedHook>,
    checkpoint_hook: Option<Arc<dyn TurnCheckpointHook>>,
    /// Gives each spawned CLI a token for KingsCode's MCP server (`--mcp-config` file).
    mcp_provider: Option<Arc<dyn McpSessionProvider>>,
    process: Option<RunningProcess>,
    /// Newest session id reported by `system/init` or `result`.
    session_id: Option<String>,
    /// Whether the next spawn adds `--fork-session` (cleared once used).
    fork_next_spawn: bool,
    /// Model, effort and Fast mode the next turn should run with.
    model: Option<String>,
    effort: Option<String>,
    fast_mode: bool,
    /// Model, effort and Fast mode the running process was started with.
    launched_settings: Option<(Option<String>, Option<String>, bool)>,
    /// Last permission mode applied to the running CLI subprocess (`"default"` or `"plan"`).
    current_permission_mode: String,
    /// True once the CLI answered `initialize`; user frames wait until then.
    initialized: bool,
    pending_frames: Vec<Value>,
    next_request_seq: u64,
    active_turn: Option<ClaudeTurn>,
    pending_approvals: HashMap<String, PendingClaudeApproval>,
    pending_user_inputs: HashMap<String, PendingClaudeUserInput>,
    /// The instructions-and-tools and reserved token counts from the CLI's last
    /// `get_context_usage` answer.
    context_split: Option<ClaudeContextSplit>,
    /// The last `ContextUsage` event, so a later `get_context_usage` answer can add or correct
    /// its breakdown.
    last_context_usage: Option<LastContextUsage>,
    pending_retry: Option<PendingClaudeRetry>,
    interrupt_stage: Option<(Instant, InterruptStage)>,
    /// Background tasks the running CLI last reported (`background_tasks_changed`), as published
    /// to the thread. Emptied when the process stops, since its tasks end with it.
    background_tasks: Vec<AgentBackgroundTask>,
    /// The tool call that started each background task, from `task_started`.
    background_task_calls: HashMap<String, String>,
    /// The CLI may start a turn without an app prompt after a completed turn, for example when
    /// a background task finishes. Its output must open a continuation turn, not be dropped.
    wake_pending: bool,
}

impl ClaudeActor {
    /// Replaces the thread's background task set and tells subscribers, if it changed.
    fn set_background_tasks(&mut self, tasks: Vec<AgentBackgroundTask>) {
        if tasks == self.background_tasks {
            return;
        }
        self.background_tasks.clone_from(&tasks);
        self.store.publish_ephemeral_delta(
            &self.config.thread_id,
            EphemeralDelta::BackgroundTasksChanged {
                thread_id: self.config.thread_id.clone(),
                tasks,
            },
        );
    }

    /// Remembers which tool call started a task. `task_started` can arrive after the
    /// `background_tasks_changed` that added the task, so a listed task gets its call then.
    fn record_background_task_call(&mut self, frame: &Value) {
        let (Some(task_id), Some(call_id)) = (
            frame.get("task_id").and_then(Value::as_str),
            frame.get("tool_use_id").and_then(Value::as_str),
        ) else {
            return;
        };
        self.background_task_calls
            .insert(task_id.to_string(), call_id.to_string());
        if self
            .background_tasks
            .iter()
            .any(|task| task.task_id == task_id && task.call_id.is_none())
        {
            let tasks = self
                .background_tasks
                .iter()
                .cloned()
                .map(|mut task| {
                    if task.task_id == task_id {
                        task.call_id = Some(call_id.to_string());
                    }
                    task
                })
                .collect();
            self.set_background_tasks(tasks);
        }
    }

    fn notify_active_turns(&self, count: usize) {
        if let Some(ref hook) = self.active_turns_hook {
            hook(count);
        }
    }

    fn increment_active_turns(&self) {
        let next = self.active_turns.fetch_add(1, Ordering::SeqCst) + 1;
        self.notify_active_turns(next);
    }

    fn decrement_active_turns(&self) {
        let prev = self.active_turns.fetch_sub(1, Ordering::SeqCst);
        self.notify_active_turns(prev.saturating_sub(1));
    }

    fn notify_turn_ended(&self, outcome: TurnOutcome) {
        if let Some(ref hook) = self.turn_ended_hook {
            hook(self.config.thread_id.clone(), outcome);
        }
    }

    async fn append_event(&self, turn_id: Option<&str>, event: DurableEvent) {
        if let Err(err) = self
            .store
            .append_durable_event(&self.config.thread_id, turn_id, event)
            .await
        {
            warn!(thread_id = %self.config.thread_id, error = %err, "failed to append durable event");
        }
    }

    async fn send_json(&self, value: &Value) -> Result<(), String> {
        let Some(ref proc_state) = self.process else {
            return Err("Claude Code process is not running".to_string());
        };
        let Some(ref stdin_tx) = proc_state.stdin_tx else {
            return Err("Claude Code stdin pipe is closed".to_string());
        };
        match stdin_tx.send(value.to_string()).await {
            Ok(()) => Ok(()),
            Err(_) => Err("Claude Code stdin writer task closed".to_string()),
        }
    }

    /// Writes a user frame now, or once the CLI has answered `initialize`.
    async fn send_user_frame(&mut self, frame: Value) -> Result<(), String> {
        if self.initialized {
            self.send_json(&frame).await
        } else {
            self.pending_frames.push(frame);
            Ok(())
        }
    }

    async fn send_control_request(&mut self, prefix: &str, request: Value) -> Result<(), String> {
        self.next_request_seq += 1;
        let request_id = format!("{prefix}-{}", self.next_request_seq);
        self.send_json(&json!({
            "type": "control_request",
            "request_id": request_id,
            "request": request,
        }))
        .await
    }

    async fn send_control_success(&self, request_id: &str, response: Value) {
        if let Err(err) = self
            .send_json(&json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": request_id,
                    "response": response,
                }
            }))
            .await
        {
            debug!(error = %err, "failed to send control_response");
        }
    }

    async fn send_control_error(&self, request_id: &str, error: &str) {
        if let Err(err) = self
            .send_json(&json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": request_id,
                    "error": error,
                }
            }))
            .await
        {
            debug!(error = %err, "failed to send control_response error");
        }
    }

    /// Persists a newly reported session id (they change on `--fork-session` and may change on
    /// `--resume`).
    async fn record_session_id(&mut self, frame: &Value) {
        let Some(sid) = frame
            .get("session_id")
            .and_then(Value::as_str)
            .filter(|sid| !sid.is_empty())
        else {
            return;
        };
        if self.session_id.as_deref() == Some(sid) {
            return;
        }
        self.session_id = Some(sid.to_string());
        if let Err(err) = self
            .store
            .update_thread_provider_session_id(&self.config.thread_id, sid)
            .await
        {
            warn!(error = %err, "failed to persist Claude Code session id");
        }
    }

    // ----- process lifecycle -------------------------------------------------------------

    async fn spawn_process(&mut self) -> Result<(), String> {
        let resume = self.session_id.clone();
        let fork = self.fork_next_spawn && resume.is_some();
        let effort = launch_effort(
            self.model.as_deref(),
            self.effort.as_deref(),
            &self.config.default_efforts,
        );
        let thinking_set_elsewhere = thinking_configured_outside(
            &self.config.env,
            &self.config.cwd,
            self.config.trust_claude_settings,
        )
        .await;
        let extra_args = with_fast_mode_settings(self.fast_mode, &self.config.extra_args);
        let mut args = claude_session_args(
            resume.as_deref(),
            fork,
            self.model.as_deref(),
            effort.as_deref(),
            &extra_args,
            self.config.trust_claude_settings,
            thinking_set_elsewhere,
        );
        // The lease ends with the process (or here, if it never starts). The CLI reads the token
        // from a private file, so it is never on the command line.
        let mcp_lease = match self.mcp_provider {
            Some(ref provider) => {
                lease_for_claude(
                    provider,
                    &self.config.thread_id,
                    &self.config.provider_agent_id,
                )
                .await
            }
            None => None,
        };
        if let Some(path) = mcp_lease.as_ref().and_then(|lease| lease.config_path()) {
            push_claude_mcp_args(&mut args, path);
        }
        let mut process = match spawn_acp_process(
            &self.config.command,
            &args,
            &self.config.cwd,
            &self.config.env,
            Some(&self.config.thread_id),
            &self.store,
        )
        .await
        {
            Ok(process) => process,
            Err(err) => return Err(err),
        };
        process.mcp_lease = mcp_lease;
        self.process = Some(process);
        self.fork_next_spawn = false;
        self.initialized = false;
        self.pending_frames.clear();
        self.current_permission_mode = "default".to_string();
        self.launched_settings = Some((self.model.clone(), self.effort.clone(), self.fast_mode));
        // The CLI asks only with dialog kinds the client declares it can show.
        let initialize = if self.config.resume_return_dialog {
            json!({
                "subtype": "initialize",
                "supportedDialogKinds": [RESUME_RETURN_DIALOG_KIND],
            })
        } else {
            json!({ "subtype": "initialize" })
        };
        self.send_json(&json!({
            "type": "control_request",
            "request_id": INIT_REQUEST_ID,
            "request": initialize,
        }))
        .await
    }

    async fn close_open_tool_calls(&self) {
        if let Err(err) = self
            .store
            .close_open_tool_calls(&self.config.thread_id, "interrupted")
            .await
        {
            warn!(
                thread_id = %self.config.thread_id,
                error = %err,
                "failed to close open tool calls on Claude session shutdown"
            );
        }
    }

    /// Stops the process (stdin EOF, then signal escalation). The session id is kept so the
    /// next spawn resumes it.
    async fn stop_process(&mut self, emit_exit_event: bool, force: bool) {
        let Some(mut proc_state) = self.process.take() else {
            self.close_open_tool_calls().await;
            return;
        };
        let exit_code = if force {
            proc_state.force_kill(&self.store).await
        } else {
            proc_state.terminate(&self.store).await
        };
        self.initialized = false;
        self.pending_frames.clear();
        self.launched_settings = None;
        self.current_permission_mode = "default".to_string();
        // The CLI's background tasks end with it; a new process reports its own from scratch.
        self.background_task_calls.clear();
        self.set_background_tasks(Vec::new());
        self.wake_pending = false;
        // Close any tool calls still open in the log (e.g. if the process died before end_turn).
        self.close_open_tool_calls().await;
        if emit_exit_event {
            let stderr_tail = proc_state.stderr_tail.lock().clone();
            self.append_event(
                None,
                DurableEvent::SessionExited {
                    thread_id: self.config.thread_id.clone(),
                    code: exit_code,
                    stderr_tail,
                },
            )
            .await;
        }
    }

    fn stderr_summary(&self) -> String {
        let Some(ref proc_state) = self.process else {
            return String::new();
        };
        let mut tail = proc_state.stderr_tail.lock().clone();
        crate::process::truncate_to_tail(&mut tail, STDERR_IN_ERROR_MAX_BYTES);
        tail
    }

    // ----- turn lifecycle ----------------------------------------------------------------

    async fn emit_retry_status(
        &self,
        turn_id: &str,
        status: ProviderRetryStatus,
        message: String,
        attempt: u32,
        max_attempts: Option<u32>,
        retry_delay_ms: Option<u64>,
    ) {
        self.append_event(
            Some(turn_id),
            DurableEvent::ProviderRetryUpdated {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn_id.to_string(),
                status,
                message,
                attempt,
                max_attempts,
                retry_delay_ms,
                updated_at_ms: now_epoch_ms(),
            },
        )
        .await;
    }

    async fn resolve_active_retry(&self, turn: &mut ClaudeTurn, status: ProviderRetryStatus) {
        if let Some(retry) = turn.active_retry.take() {
            self.emit_retry_status(
                &turn.turn_id,
                status,
                retry.message,
                retry.attempt,
                retry.max_attempts,
                None,
            )
            .await;
        }
    }

    async fn schedule_network_retry(&mut self, error_message: String) -> bool {
        // A continuation turn has no prompt to resend; let the failure end the turn instead.
        if self
            .active_turn
            .as_ref()
            .is_some_and(|turn| turn.is_continuation)
        {
            return false;
        }
        let Some(mut turn) = self.active_turn.take() else {
            return false;
        };
        let now = Instant::now();
        let (attempt, started_at) = match turn.active_retry.as_ref() {
            Some(prev) if prev.is_daemon_managed => {
                (prev.attempt.saturating_add(1), prev.started_at)
            }
            _ => (1, now),
        };
        let elapsed = now.saturating_duration_since(started_at);
        let cleaned_message = {
            let trimmed = error_message.trim();
            if trimmed.is_empty() {
                "Network connection lost.".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let policy = self.config.retry_policy;
        let Some(delay) = policy.next_delay(attempt, elapsed) else {
            if let Some(ref mut prev) = turn.active_retry {
                prev.message = cleaned_message;
            }
            self.active_turn = Some(turn);
            self.pending_retry = None;
            return false;
        };
        let delay_ms = match u64::try_from(delay.as_millis()) {
            Ok(ms) => ms,
            Err(_) => u64::MAX,
        };
        let max_attempts = Some(policy.max_attempts);
        turn.active_retry = Some(ClaudeRetryState {
            attempt,
            max_attempts,
            message: cleaned_message.clone(),
            started_at,
            is_daemon_managed: true,
        });
        let turn_id = turn.turn_id.clone();
        self.active_turn = Some(turn);
        self.emit_retry_status(
            &turn_id,
            ProviderRetryStatus::Running,
            cleaned_message,
            attempt,
            max_attempts,
            Some(delay_ms),
        )
        .await;
        self.pending_retry = Some(PendingClaudeRetry {
            deadline: now + delay,
        });
        true
    }

    async fn execute_pending_retry(&mut self) {
        let Some(_) = self.pending_retry.take() else {
            return;
        };
        let (text, attachments, interaction_mode) = {
            let Some(turn) = self.active_turn.as_ref() else {
                return;
            };
            let use_continuation =
                turn.has_progress && (self.process.is_some() || self.session_id.is_some());
            if use_continuation {
                (
                    NETWORK_RETRY_CONTINUATION_PROMPT.to_string(),
                    Vec::new(),
                    turn.interaction_mode,
                )
            } else {
                (
                    turn.original_text.clone(),
                    turn.original_attachments.clone(),
                    turn.interaction_mode,
                )
            }
        };
        let frame = user_frame(&text, &attachments).await;
        let desired = (self.model.clone(), self.effort.clone(), self.fast_mode);
        if self.process.is_some() && self.launched_settings.as_ref() != Some(&desired) {
            self.stop_process(false, false).await;
        }
        if self.process.is_none()
            && let Err(err) = self.spawn_process().await
        {
            self.stop_process(false, true).await;
            if is_transient_network_error(&err) && self.schedule_network_retry(err.clone()).await {
                return;
            }
            let auth_required = is_auth_error(&err);
            self.end_turn(TurnEnd::Failed {
                message: err,
                auth_required,
            })
            .await;
            return;
        }
        let desired_permission_mode = match interaction_mode {
            InteractionMode::Plan => "plan",
            InteractionMode::Default => "default",
        };
        if self.current_permission_mode != desired_permission_mode {
            self.next_request_seq += 1;
            let mode_frame = json!({
                "type": "control_request",
                "request_id": format!("kingscode_mode_{}", self.next_request_seq),
                "request": {
                    "subtype": "set_permission_mode",
                    "mode": desired_permission_mode,
                },
            });
            if !self.initialized {
                self.pending_frames.push(mode_frame);
            } else if let Err(err) = self.send_json(&mode_frame).await {
                self.stop_process(false, true).await;
                if is_transient_network_error(&err)
                    && self.schedule_network_retry(err.clone()).await
                {
                    return;
                }
                let auth_required = is_auth_error(&err);
                self.end_turn(TurnEnd::Failed {
                    message: err,
                    auth_required,
                })
                .await;
                return;
            }
            self.current_permission_mode = desired_permission_mode.to_string();
        }
        if let Err(err) = self.send_user_frame(frame).await {
            self.stop_process(false, true).await;
            if is_transient_network_error(&err) && self.schedule_network_retry(err.clone()).await {
                return;
            }
            let auth_required = is_auth_error(&err);
            self.end_turn(TurnEnd::Failed {
                message: err,
                auth_required,
            })
            .await;
        }
    }

    async fn flush_open_buffers(&self, turn: &mut ClaudeTurn) {
        if let Some(block) = turn.thinking_block.take()
            && !block.text.is_empty()
        {
            turn.has_progress = true;
            self.append_event(
                Some(&turn.turn_id),
                DurableEvent::ThinkingCompleted {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    message_id: block.message_id,
                    content_index: block.content_index,
                    text: block.text,
                },
            )
            .await;
        }
        if let Some(block) = turn.text_block.take()
            && !block.text.is_empty()
        {
            turn.has_progress = true;
            if !block.text.trim().is_empty() {
                turn.last_assistant_message = Some(block.text.clone());
            }
            self.append_event(
                Some(&turn.turn_id),
                DurableEvent::MessageCompleted {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    message_id: block.message_id,
                    content_index: block.content_index,
                    text: block.text,
                },
            )
            .await;
        }
    }

    /// Finishes the active turn: flushes streamed text, captures the post-turn checkpoint,
    /// stores the final status and event, then reports the outcome (in that order, so the next
    /// queued turn starts only after the checkpoint is stored).
    async fn end_turn(&mut self, end: TurnEnd) {
        let end =
            with_anthropic_base_url_hint(end, &self.config.env, default_home_dir().as_deref());
        self.pending_retry = None;
        self.interrupt_stage = None;
        self.cancel_all_pending_approvals(false).await;
        self.cancel_all_pending_user_inputs(false).await;
        let Some(mut turn) = self.active_turn.take() else {
            return;
        };
        let completed = matches!(end, TurnEnd::Completed { .. });
        let retry_status = match &end {
            TurnEnd::Completed { .. } => ProviderRetryStatus::Completed,
            TurnEnd::Interrupted { .. } => ProviderRetryStatus::Interrupted,
            TurnEnd::Failed { .. } | TurnEnd::UsageLimited { .. } => ProviderRetryStatus::Failed,
        };
        self.resolve_active_retry(&mut turn, retry_status).await;
        self.flush_open_buffers(&mut turn).await;
        // A call with no result when its turn ends (a stop, a failure, a crash) never gets one;
        // left open, it shows as running in the background-work bar forever. Claude Code's real
        // background work is tracked through `background_tasks_changed`, not open calls.
        let interrupted_status = match &end {
            TurnEnd::Completed { .. } | TurnEnd::Interrupted { .. } => "interrupted",
            TurnEnd::Failed { .. } | TurnEnd::UsageLimited { .. } => "failed",
        };
        for call_id in std::mem::take(&mut turn.open_tool_calls) {
            self.append_event(
                Some(&turn.turn_id),
                DurableEvent::ToolCallFinished {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    call_id,
                    status: interrupted_status.to_string(),
                    output: None,
                    raw_output: None,
                    images: Vec::new(),
                },
            )
            .await;
        }
        if matches!(end, TurnEnd::Completed { .. })
            && turn.interaction_mode == InteractionMode::Plan
            && !turn.produced_proposed_plan
            && let Some(markdown) = turn.last_assistant_message.take()
            && !markdown.trim().is_empty()
        {
            self.append_event(
                Some(&turn.turn_id),
                DurableEvent::ProposedPlan {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    plan_id: Uuid::new_v4().to_string(),
                    markdown,
                },
            )
            .await;
        }
        record_post_checkpoint(
            &self.store,
            self.checkpoint_hook.as_ref(),
            &self.config.thread_id,
            &turn.turn_id,
            self.config.cwd.clone(),
            turn.pre_commit_sha.take(),
        )
        .await;

        let (status, thread_status, thread_message, outcome) = match &end {
            TurnEnd::Completed { .. } => (
                TurnStatus::Completed,
                ThreadStatus::Idle,
                None,
                TurnOutcome::Completed,
            ),
            TurnEnd::Interrupted { .. } => (
                TurnStatus::Interrupted,
                ThreadStatus::Idle,
                None,
                TurnOutcome::Interrupted,
            ),
            TurnEnd::Failed { message, .. } | TurnEnd::UsageLimited { message, .. } => (
                TurnStatus::Failed,
                ThreadStatus::Error,
                Some(message.clone()),
                TurnOutcome::Failed,
            ),
        };
        if let Err(err) = self
            .store
            .finish_turn(
                &turn.turn_id,
                status,
                turn.last_context_used,
                turn.last_context_size,
                turn.last_cost_usd,
            )
            .await
        {
            warn!(error = %err, "failed to finish Claude Code turn");
        }
        if let Err(err) = self
            .store
            .update_thread_status(&self.config.thread_id, thread_status, thread_message)
            .await
        {
            warn!(error = %err, "failed to update thread status");
        }
        self.decrement_active_turns();
        let finished_at_ms = now_epoch_ms();
        let thread_id = self.config.thread_id.clone();
        let turn_id = turn.turn_id.clone();
        let event = match end {
            TurnEnd::Completed { stop_reason } => DurableEvent::TurnCompleted {
                thread_id,
                turn_id,
                stop_reason,
                finished_at_ms,
            },
            TurnEnd::Interrupted { reason } => DurableEvent::TurnInterrupted {
                thread_id,
                turn_id,
                reason,
                finished_at_ms,
            },
            TurnEnd::Failed {
                message,
                auth_required,
            } => DurableEvent::TurnFailed {
                thread_id,
                turn_id,
                message,
                auth_required,
                failure_class: None,
                usage_limit_reset_at_ms: None,
                finished_at_ms,
            },
            TurnEnd::UsageLimited {
                message,
                reset_at_ms,
            } => DurableEvent::TurnFailed {
                thread_id,
                turn_id,
                message,
                auth_required: false,
                failure_class: Some(TurnFailureClass::UsageLimit),
                usage_limit_reset_at_ms: reset_at_ms,
                finished_at_ms,
            },
        };
        self.append_event(Some(&turn.turn_id), event).await;
        // A completed turn leaves the CLI process alive; background work it left running can
        // make it start a turn by itself later, and that output opens a continuation turn
        // instead of vanishing. Without active background work, stray output after the result
        // must not open a turn that no `result` will ever close.
        self.wake_pending =
            completed && self.process.is_some() && !self.background_tasks.is_empty();
        self.notify_turn_ended(outcome);
    }

    /// Answers every pending `can_use_tool` with a deny (`interrupt: true` when the turn is
    /// being interrupted) and marks the approvals cancelled.
    async fn cancel_all_pending_approvals(&mut self, interrupt: bool) {
        let entries: Vec<(String, PendingClaudeApproval)> =
            self.pending_approvals.drain().collect();
        for (approval_id, entry) in entries {
            self.send_control_success(
                &entry.request_id,
                json!({
                    "behavior": "deny",
                    "message": "Turn interrupted by user",
                    "interrupt": interrupt,
                }),
            )
            .await;
            if let Err(err) = self.store.cancel_pending_approval(&approval_id).await {
                warn!(error = %err, "failed to cancel pending approval");
            }
            self.append_event(
                entry.turn_id.as_deref(),
                DurableEvent::PermissionResolved {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: entry.turn_id.clone(),
                    approval_id,
                    status: ApprovalStatus::Cancelled,
                    decision: None,
                },
            )
            .await;
        }
    }

    /// Answers every pending `AskUserQuestion` with a deny (`interrupt: true` when the turn is
    /// being interrupted) and marks the user-input prompts cancelled.
    async fn cancel_all_pending_user_inputs(&mut self, interrupt: bool) {
        let entries: Vec<(String, PendingClaudeUserInput)> =
            self.pending_user_inputs.drain().collect();
        for (request_id, entry) in entries {
            let response = if entry.resume_question.is_some() {
                json!({ "behavior": "cancelled" })
            } else {
                json!({
                    "behavior": "deny",
                    "message": "Turn interrupted by user",
                    "interrupt": interrupt,
                })
            };
            self.send_control_success(&entry.request_id, response).await;
            if let Err(err) = self.store.cancel_pending_user_input(&request_id).await {
                warn!(error = %err, "failed to cancel pending user input");
            }
            self.append_event(
                entry.turn_id.as_deref(),
                DurableEvent::UserInputResolved {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: entry.turn_id.clone(),
                    request_id,
                    status: UserInputStatus::Cancelled,
                    content: None,
                },
            )
            .await;
        }
    }

    /// Marks every pending user-input prompt cancelled after the CLI died.
    async fn cancel_orphaned_user_inputs(&mut self) {
        let entries: Vec<(String, PendingClaudeUserInput)> =
            self.pending_user_inputs.drain().collect();
        for (request_id, entry) in entries {
            if let Err(err) = self.store.cancel_pending_user_input(&request_id).await {
                warn!(error = %err, "failed to cancel orphaned user input");
            }
            self.append_event(
                entry.turn_id.as_deref(),
                DurableEvent::UserInputResolved {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: entry.turn_id.clone(),
                    request_id,
                    status: UserInputStatus::Cancelled,
                    content: None,
                },
            )
            .await;
        }
    }

    /// Marks every pending approval cancelled after the CLI died. Unlike
    /// `cancel_all_pending_approvals`, nothing is written to the (closed) stdin.
    async fn cancel_orphaned_approvals(&mut self) {
        let entries: Vec<(String, PendingClaudeApproval)> =
            self.pending_approvals.drain().collect();
        for (approval_id, entry) in entries {
            if let Err(err) = self.store.cancel_pending_approval(&approval_id).await {
                warn!(error = %err, "failed to cancel orphaned approval");
            }
            self.append_event(
                entry.turn_id.as_deref(),
                DurableEvent::PermissionResolved {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: entry.turn_id.clone(),
                    approval_id,
                    status: ApprovalStatus::Cancelled,
                    decision: None,
                },
            )
            .await;
        }
    }

    // ----- commands ----------------------------------------------------------------------

    /// Opens a turn for output the CLI produced without an app prompt, such as the wake turn it
    /// starts when a background task finishes. The CLI has already started the turn, so no user
    /// frame is sent; the existing frame handlers attach its output to this turn.
    async fn start_continuation_turn(&mut self) -> bool {
        if self.active_turn.is_some() {
            return true;
        }
        if !self.wake_pending && self.background_tasks.is_empty() {
            return false;
        }
        let thread = match self.store.get_thread(&self.config.thread_id).await {
            Ok(thread) => thread,
            Err(err) => {
                warn!(
                    thread_id = %self.config.thread_id,
                    error = %err,
                    "failed to read thread for Claude continuation"
                );
                return false;
            }
        };
        let turn = match self.store.create_turn(&self.config.thread_id).await {
            Ok(turn) => turn,
            Err(err) => {
                warn!(
                    thread_id = %self.config.thread_id,
                    error = %err,
                    "failed to create Claude continuation turn"
                );
                return false;
            }
        };
        if let Err(err) = self
            .store
            .update_thread_status(&self.config.thread_id, ThreadStatus::Running, None)
            .await
        {
            warn!(
                thread_id = %self.config.thread_id,
                error = %err,
                "failed to mark thread running for Claude continuation"
            );
        }
        self.append_event(
            Some(&turn.id),
            DurableEvent::TurnStarted {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn.id.clone(),
                turn_index: turn.turn_index,
                started_at_ms: turn.started_at_ms,
            },
        )
        .await;
        let pre_commit_sha = record_pre_checkpoint(
            &self.store,
            self.checkpoint_hook.as_ref(),
            &self.config.thread_id,
            &turn.id,
            self.config.cwd.clone(),
        )
        .await;
        self.wake_pending = false;
        self.increment_active_turns();
        debug!(
            thread_id = %self.config.thread_id,
            turn_id = %turn.id,
            "started Claude continuation turn"
        );
        let mut continuation = ClaudeTurn::new(
            turn.id,
            pre_commit_sha,
            String::new(),
            Vec::new(),
            thread.interaction_mode,
        );
        continuation.is_continuation = true;
        self.active_turn = Some(continuation);
        true
    }

    async fn start_turn(&mut self, req: ClaudePromptRequest) {
        let ClaudePromptRequest {
            turn_id,
            text,
            attachments,
            model,
            config_values,
            interaction_mode,
            pre_commit_sha,
        } = req;
        if self.active_turn.is_some() {
            warn!(thread_id = %self.config.thread_id, "Claude Code turn already active; rejecting new prompt");
            let _ = self
                .store
                .finish_turn(&turn_id, TurnStatus::Failed, None, None, None)
                .await;
            self.append_event(
                Some(&turn_id),
                DurableEvent::TurnFailed {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn_id.clone(),
                    message: "Another turn is still running".to_string(),
                    auth_required: false,
                    failure_class: None,
                    usage_limit_reset_at_ms: None,
                    finished_at_ms: now_epoch_ms(),
                },
            )
            .await;
            return;
        }
        // A real prompt takes over any wake the CLI was about to start.
        self.wake_pending = false;
        if let Some(model) = model {
            self.model = Some(model);
        }
        for value in config_values {
            match value.config_id.as_str() {
                "effort" => self.effort = Some(value.value),
                "model" => self.model = Some(value.value),
                SPEED_CONFIG_ID => self.fast_mode = value.value.trim() == CLAUDE_FAST_SPEED,
                other => debug!(config_id = %other, "ignoring unsupported Claude Code option"),
            }
        }

        self.pending_retry = None;
        self.increment_active_turns();
        self.active_turn = Some(ClaudeTurn::new(
            turn_id,
            pre_commit_sha,
            text.clone(),
            attachments.clone(),
            interaction_mode,
        ));
        let frame = user_frame(&text, &attachments).await;

        // Model, effort and Fast mode are launch flags; changing them restarts the CLI on the
        // same session.
        let desired = (self.model.clone(), self.effort.clone(), self.fast_mode);
        if self.process.is_some() && self.launched_settings.as_ref() != Some(&desired) {
            self.stop_process(false, false).await;
        }
        if self.process.is_none()
            && let Err(err) = self.spawn_process().await
        {
            self.end_turn(TurnEnd::Failed {
                message: err,
                auth_required: false,
            })
            .await;
            self.stop_process(false, true).await;
            return;
        }
        let desired_permission_mode = match interaction_mode {
            InteractionMode::Plan => "plan",
            InteractionMode::Default => "default",
        };
        if self.current_permission_mode != desired_permission_mode {
            self.next_request_seq += 1;
            let mode_frame = json!({
                "type": "control_request",
                "request_id": format!("kingscode_mode_{}", self.next_request_seq),
                "request": {
                    "subtype": "set_permission_mode",
                    "mode": desired_permission_mode,
                },
            });
            if !self.initialized {
                self.pending_frames.push(mode_frame);
            } else if let Err(err) = self.send_json(&mode_frame).await {
                self.end_turn(TurnEnd::Failed {
                    message: err,
                    auth_required: false,
                })
                .await;
                return;
            }
            self.current_permission_mode = desired_permission_mode.to_string();
        }
        if let Err(err) = self.send_user_frame(frame).await {
            self.end_turn(TurnEnd::Failed {
                message: err,
                auth_required: false,
            })
            .await;
        }
    }

    async fn handle_command(&mut self, cmd: SessionCommand) -> Option<oneshot::Sender<()>> {
        match cmd {
            SessionCommand::SendPrompt {
                turn_id,
                text,
                attachments,
                model,
                config_values,
                interaction_mode,
                pre_commit_sha,
            } => {
                self.start_turn(ClaudePromptRequest {
                    turn_id,
                    text,
                    attachments,
                    model,
                    config_values,
                    interaction_mode,
                    pre_commit_sha,
                })
                .await;
                None
            }
            SessionCommand::MidTurnInput {
                text,
                attachments,
                user_message,
                reply,
            } => {
                // Acknowledge only input the running turn actually received; on `false` the
                // manager queues or starts it instead of losing it. Discard if the caller
                // already timed out and fell back to queueing.
                if reply.is_closed() {
                    return None;
                }
                let active_turn_id = match (&self.active_turn, &self.process, &self.pending_retry) {
                    (Some(turn), Some(_), None) => Some(turn.turn_id.clone()),
                    _ => None,
                };
                let Some(active_turn_id) = active_turn_id else {
                    debug!(thread_id = %self.config.thread_id, "no active Claude Code turn for mid-turn input");
                    let _ = reply.send(false);
                    return None;
                };
                let frame = user_frame(&text, &attachments).await;
                if reply.is_closed() {
                    return None;
                }
                if let Err(err) = self.send_user_frame(frame).await {
                    warn!(error = %err, "failed to send mid-turn input");
                    let _ = reply.send(false);
                    return None;
                }
                // Persisted here, before any output the input causes is handled, so the
                // message always precedes the reply and the turn end in the timeline.
                let mut event = *user_message;
                if let DurableEvent::UserMessage { turn_id, .. } = &mut event {
                    turn_id.clone_from(&active_turn_id);
                }
                self.append_event(Some(&active_turn_id), event).await;
                let _ = reply.send(true);
                None
            }
            SessionCommand::RespondPermission {
                approval_id,
                decision,
            } => {
                self.respond_permission(approval_id, decision).await;
                None
            }
            SessionCommand::RespondUserInput {
                request_id,
                action,
                content,
            } => {
                self.respond_user_input(request_id, action, content).await;
                None
            }
            SessionCommand::Interrupt => {
                self.interrupt().await;
                None
            }
            SessionCommand::RespondSecret { reply, .. } => {
                let _ = reply.send(Err(crate::acp::SecretReplyError::NotFound));
                None
            }
            SessionCommand::Shutdown { reply } => Some(reply),
            SessionCommand::ReportIdleState { reply } => {
                let _ = reply.send(crate::acp::SessionIdleState {
                    busy: self.active_turn.is_some()
                        || self.pending_retry.is_some()
                        || self.interrupt_stage.is_some()
                        || self.wake_pending
                        || !self.pending_approvals.is_empty()
                        || !self.pending_user_inputs.is_empty()
                        || !self.background_tasks.is_empty(),
                    has_process: self.process.is_some(),
                    can_resume: true,
                });
                None
            }
        }
    }

    async fn respond_permission(&mut self, approval_id: String, decision: ApprovalDecision) {
        let Some(entry) = self.pending_approvals.remove(&approval_id) else {
            return;
        };
        let (response, status) = match decision {
            ApprovalDecision::AllowOnce | ApprovalDecision::AllowProject => (
                json!({ "behavior": "allow", "updatedInput": entry.original_input }),
                ApprovalStatus::Approved,
            ),
            ApprovalDecision::Deny => (
                json!({ "behavior": "deny", "message": "Denied by user", "interrupt": false }),
                ApprovalStatus::Denied,
            ),
        };
        self.send_control_success(&entry.request_id, response).await;
        if self.pending_approvals.is_empty() && self.pending_user_inputs.is_empty() {
            let next_status = if self.active_turn.is_some() {
                ThreadStatus::Running
            } else {
                ThreadStatus::Idle
            };
            let _ = self
                .store
                .update_thread_status(&self.config.thread_id, next_status, None)
                .await;
        }
        self.append_event(
            entry.turn_id.as_deref(),
            DurableEvent::PermissionResolved {
                thread_id: self.config.thread_id.clone(),
                turn_id: entry.turn_id.clone(),
                approval_id,
                status,
                decision: Some(decision),
            },
        )
        .await;
    }

    async fn respond_user_input(
        &mut self,
        request_id: String,
        action: UserInputAction,
        content: Option<Value>,
    ) {
        let Some(entry) = self.pending_user_inputs.remove(&request_id) else {
            return;
        };
        if let Some(question) = entry.resume_question.as_deref() {
            let (status, resolved_content) = match action {
                UserInputAction::Accept => (
                    UserInputStatus::Answered,
                    Some(match content {
                        Some(val) if val.is_object() => val,
                        _ => json!({}),
                    }),
                ),
                UserInputAction::Decline => (UserInputStatus::Declined, None),
            };
            let result = resume_return_result(question, resolved_content.as_ref());
            self.send_control_success(
                &entry.request_id,
                json!({ "behavior": "completed", "result": result }),
            )
            .await;
            self.finish_user_input(request_id, entry.turn_id, status, resolved_content)
                .await;
            return;
        }
        let (updated_input, status, resolved_content) = match action {
            UserInputAction::Accept => {
                let reply_content = match content {
                    Some(val) if val.is_object() => val,
                    _ => json!({}),
                };
                let updated = apply_ask_elicitation_response(
                    &entry.original_input,
                    &entry.questions,
                    &reply_content,
                );
                (updated, UserInputStatus::Answered, Some(reply_content))
            }
            UserInputAction::Decline => (
                with_empty_answers(&entry.original_input),
                UserInputStatus::Declined,
                None,
            ),
        };
        self.send_control_success(
            &entry.request_id,
            json!({
                "behavior": "allow",
                "updatedInput": updated_input,
            }),
        )
        .await;
        self.finish_user_input(request_id, entry.turn_id, status, resolved_content)
            .await;
    }

    /// Returns the thread to running once nothing else waits on the user, and records the
    /// answered prompt.
    async fn finish_user_input(
        &mut self,
        request_id: String,
        turn_id: Option<String>,
        status: UserInputStatus,
        content: Option<Value>,
    ) {
        if self.pending_approvals.is_empty() && self.pending_user_inputs.is_empty() {
            let next_status = if self.active_turn.is_some() {
                ThreadStatus::Running
            } else {
                ThreadStatus::Idle
            };
            let _ = self
                .store
                .update_thread_status(&self.config.thread_id, next_status, None)
                .await;
        }
        self.append_event(
            turn_id.as_deref(),
            DurableEvent::UserInputResolved {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn_id.clone(),
                request_id,
                status,
                content,
            },
        )
        .await;
    }

    async fn interrupt(&mut self) {
        let was_waiting_retry = self.pending_retry.take().is_some();
        self.cancel_all_pending_approvals(true).await;
        self.cancel_all_pending_user_inputs(true).await;
        let Some(turn) = self.active_turn.as_mut() else {
            return;
        };
        turn.is_interrupting = true;
        if was_waiting_retry || self.process.is_none() {
            self.end_turn(TurnEnd::Interrupted {
                reason: "cancelled".to_string(),
            })
            .await;
            return;
        }
        if let Err(err) = self
            .send_control_request("int", json!({ "subtype": "interrupt" }))
            .await
        {
            debug!(error = %err, "failed to send interrupt control request");
        }
        if self.interrupt_stage.is_none() {
            self.interrupt_stage = Some((
                Instant::now() + INTERRUPT_SIGINT_AFTER,
                InterruptStage::SendSigint,
            ));
        }
    }

    async fn on_interrupt_timer(&mut self, stage: InterruptStage) {
        self.interrupt_stage = None;
        if self.active_turn.is_none() {
            return;
        }
        match stage {
            InterruptStage::SendSigint => {
                warn!(thread_id = %self.config.thread_id, "Claude Code ignored interrupt; sending SIGINT");
                if let Some(ref proc_state) = self.process {
                    send_sigint(proc_state.leader_pid);
                }
                self.interrupt_stage = Some((
                    Instant::now() + INTERRUPT_KILL_AFTER,
                    InterruptStage::ForceKill,
                ));
            }
            InterruptStage::ForceKill => {
                warn!(thread_id = %self.config.thread_id, "Claude Code still running after SIGINT; killing it");
                // Kill and reap first so the post-turn checkpoint in `end_turn` never captures
                // files a hung process is still writing.
                self.stop_process(true, true).await;
                self.end_turn(TurnEnd::Interrupted {
                    reason: "interrupt timed out".to_string(),
                })
                .await;
            }
        }
    }

    // ----- inbound frames ----------------------------------------------------------------

    async fn handle_stdout_line(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let frame: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(err) => {
                debug!(thread_id = %self.config.thread_id, error = %err, "skipping malformed Claude Code NDJSON line");
                return;
            }
        };
        let frame_type = match frame.get("type").and_then(Value::as_str) {
            Some(kind) => kind.to_string(),
            None => {
                debug!("skipping Claude Code frame without a type");
                return;
            }
        };
        match frame_type.as_str() {
            "system" => {
                let subtype = frame.get("subtype").and_then(Value::as_str);
                if subtype == Some("init") {
                    self.record_session_id(&frame).await;
                } else if subtype == Some("background_tasks_changed") {
                    let had_tasks = !self.background_tasks.is_empty();
                    let tasks = parse_claude_background_tasks(&frame, &self.background_task_calls);
                    for previous in &self.background_tasks {
                        if !tasks.iter().any(|task| task.task_id == previous.task_id) {
                            self.background_task_calls.remove(&previous.task_id);
                        }
                    }
                    self.set_background_tasks(tasks);
                    // A task that settles while the thread is idle makes the CLI start a turn.
                    if had_tasks && self.background_tasks.is_empty() && self.active_turn.is_none() {
                        self.wake_pending = true;
                    }
                } else if subtype == Some("task_started") {
                    self.record_background_task_call(&frame);
                } else if subtype == Some("task_notification") {
                    if let Some(task_id) = frame.get("task_id").and_then(Value::as_str) {
                        self.background_task_calls.remove(task_id);
                        // The notification means the task has ended. The CLI does not always
                        // follow it with a `background_tasks_changed`, so drop the task here or
                        // the bar keeps showing it as running forever.
                        if self
                            .background_tasks
                            .iter()
                            .any(|task| task.task_id == task_id)
                        {
                            let tasks = self
                                .background_tasks
                                .iter()
                                .filter(|task| task.task_id != task_id)
                                .cloned()
                                .collect();
                            self.set_background_tasks(tasks);
                        }
                    }
                    if self.active_turn.is_none() {
                        self.wake_pending = true;
                    }
                } else if let Some(notice) = parse_claude_api_retry(&frame)
                    && let Some(mut turn) = self.active_turn.take()
                {
                    let started_at = match turn.active_retry.as_ref() {
                        Some(retry) => retry.started_at,
                        None => Instant::now(),
                    };
                    turn.active_retry = Some(ClaudeRetryState {
                        attempt: notice.attempt,
                        max_attempts: notice.max_attempts,
                        message: notice.message.clone(),
                        started_at,
                        is_daemon_managed: false,
                    });
                    self.emit_retry_status(
                        &turn.turn_id,
                        ProviderRetryStatus::Running,
                        notice.message,
                        notice.attempt,
                        notice.max_attempts,
                        notice.retry_delay_ms,
                    )
                    .await;
                    self.active_turn = Some(turn);
                }
            }
            "stream_event" => self.handle_stream_event(&frame).await,
            "assistant" => self.handle_assistant(&frame).await,
            "user" => self.handle_user(&frame).await,
            "result" => self.handle_result(&frame).await,
            "rate_limit_event" => {
                if let Some(reset_at_ms) = claude_rate_limit_event_reset_ms(&frame)
                    && let Some(turn) = self.active_turn.as_mut()
                {
                    turn.rate_limit_reset_at_ms = Some(reset_at_ms);
                }
            }
            "control_request" => self.handle_control_request(&frame).await,
            "control_response" => self.handle_control_response(&frame).await,
            other => debug!(frame_type = %other, "skipping unknown Claude Code frame"),
        }
    }

    async fn handle_control_response(&mut self, frame: &Value) {
        let Some(response) = frame.get("response") else {
            return;
        };
        let request_id = match response.get("request_id").and_then(Value::as_str) {
            Some(id) => id,
            None => "",
        };
        let is_error = response.get("subtype").and_then(Value::as_str) == Some("error");
        // A CLI without `get_context_usage` rejects every ask; that only leaves usage unsplit.
        let is_context_request =
            request_id.starts_with(&format!("{CONTEXT_USAGE_REQUEST_PREFIX}-"));
        if is_error && !is_context_request {
            warn!(
                thread_id = %self.config.thread_id,
                request_id = %request_id,
                error = ?response.get("error"),
                "Claude Code rejected a control request"
            );
        }
        if is_context_request {
            if let Some(split) = response.get("response").and_then(parse_context_split) {
                self.apply_context_split(split).await;
            }
            return;
        }
        if request_id == INIT_REQUEST_ID && !self.initialized {
            // A CLI without `initialize` still runs stream-json turns, so an error here is
            // not fatal.
            self.initialized = true;
            // Asked ahead of the first prompt, so the first turn's usage can already split.
            self.request_context_split().await;
            let frames = std::mem::take(&mut self.pending_frames);
            for pending in frames {
                if let Err(err) = self.send_json(&pending).await {
                    self.end_turn(TurnEnd::Failed {
                        message: err,
                        auth_required: false,
                    })
                    .await;
                    return;
                }
            }
        }
    }

    /// Asks the CLI how its context splits up (`detail: summary` answers from local estimates,
    /// without token-count API calls). The answer arrives as a `control_response`.
    async fn request_context_split(&mut self) {
        if let Err(err) = self
            .send_control_request(
                CONTEXT_USAGE_REQUEST_PREFIX,
                json!({ "subtype": "get_context_usage", "detail": "summary" }),
            )
            .await
        {
            debug!(error = %err, "could not ask Claude Code for its context usage");
        }
    }

    /// Records a fresh split. When it changes the last usage event's breakdown (the first
    /// answer of a session, or tools that changed), that usage is appended again with it.
    async fn apply_context_split(&mut self, split: ClaudeContextSplit) {
        self.context_split = Some(split);
        let Some(last) = self.last_context_usage.clone() else {
            return;
        };
        let breakdown = Some(ContextBreakdown::split(
            last.used,
            split.instructions,
            split.reserved,
            false,
        ));
        if breakdown != last.breakdown {
            self.append_context_usage(last).await;
        }
    }

    /// Appends a `ContextUsage` event, split by the latest `get_context_usage` answer.
    async fn append_context_usage(&mut self, mut usage: LastContextUsage) {
        usage.breakdown = self.context_split.map(|split| {
            ContextBreakdown::split(usage.used, split.instructions, split.reserved, false)
        });
        self.append_event(
            Some(&usage.turn_id),
            DurableEvent::ContextUsage {
                thread_id: self.config.thread_id.clone(),
                turn_id: usage.turn_id.clone(),
                used: usage.used,
                size: usage.size,
                cost_usd: usage.cost_usd,
                auto_compact_threshold: usage.auto_compact_threshold,
                breakdown: usage.breakdown,
            },
        )
        .await;
        self.last_context_usage = Some(usage);
    }

    async fn handle_control_request(&mut self, frame: &Value) {
        let is_tool_permission = frame.pointer("/request/subtype").and_then(Value::as_str)
            == Some("can_use_tool")
            && frame.get("request_id").and_then(Value::as_str).is_some();
        let is_subagent_request = frame_parent_tool_use_id(frame).is_some()
            || frame
                .pointer("/request/agent_id")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty());
        if is_tool_permission && !is_subagent_request && self.active_turn.is_none() {
            let _ = self.start_continuation_turn().await;
        }
        if let Some(mut turn) = self.active_turn.take() {
            self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                .await;
            turn.has_progress = true;
            self.active_turn = Some(turn);
        }
        let request_id = match frame.get("request_id").and_then(Value::as_str) {
            Some(id) => id.to_string(),
            None => {
                debug!("skipping Claude Code control_request without request_id");
                return;
            }
        };
        let request = match frame.get("request") {
            Some(request) => request,
            None => &Value::Null,
        };
        let subtype = match request.get("subtype").and_then(Value::as_str) {
            Some(subtype) => subtype,
            None => "",
        };
        if subtype == "can_use_tool" {
            self.handle_can_use_tool(request_id, request).await;
            return;
        }
        if subtype == "request_user_dialog" {
            self.handle_user_dialog(request_id, request).await;
            return;
        }
        self.send_control_error(
            &request_id,
            &format!("Unsupported control_request subtype: {subtype}"),
        )
        .await;
    }

    async fn handle_can_use_tool(&mut self, request_id: String, request: &Value) {
        let tool_name = match request.get("tool_name").and_then(Value::as_str) {
            Some(name) => name.to_string(),
            None => "tool".to_string(),
        };
        let input = match request.get("input") {
            Some(input) if input.is_object() => input.clone(),
            _ => json!({}),
        };
        if tool_name == "ExitPlanMode"
            && let Some(turn_id) = self
                .active_turn
                .as_ref()
                .filter(|turn| turn.interaction_mode == InteractionMode::Plan)
                .map(|turn| turn.turn_id.clone())
        {
            // Intercept ExitPlanMode before approval rules so FullAccess never auto-approves
            // exiting plan mode before the user reviews the plan in KingsCode.
            if let Some(markdown) = input
                .get("plan")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
            {
                if let Some(turn) = self.active_turn.as_mut() {
                    turn.produced_proposed_plan = true;
                }
                self.append_event(
                    Some(&turn_id),
                    DurableEvent::ProposedPlan {
                        thread_id: self.config.thread_id.clone(),
                        turn_id: turn_id.clone(),
                        plan_id: Uuid::new_v4().to_string(),
                        markdown,
                    },
                )
                .await;
            }
            self.send_control_success(
                &request_id,
                json!({
                    "behavior": "deny",
                    "message": "The user will review this plan in KingsCode before implementation.",
                    "interrupt": false,
                }),
            )
            .await;
            return;
        }
        if tool_name == "AskUserQuestion" {
            self.handle_ask_user_question(request_id, input).await;
            return;
        }
        let subject = permission_subject_from_claude_tool(&tool_name, &input, &self.config.cwd);
        let verdict = match self
            .store
            .evaluate_approval_rules(&self.config.thread_id, &subject)
            .await
        {
            Ok(verdict) => verdict,
            Err(err) => {
                warn!(error = %err, "failed to evaluate approval rules; asking the user");
                RuleVerdict::Ask
            }
        };

        let turn_id = self.active_turn.as_ref().map(|turn| turn.turn_id.clone());
        let payload = json!({
            "toolName": tool_name,
            "input": input,
            "toolUseId": request.get("tool_use_id"),
            "decisionReason": request.get("decision_reason"),
            "blockedPath": request.get("blocked_path"),
        });
        let summary = tool_title(&tool_name, &input);
        let approval = match self
            .store
            .insert_pending_approval(
                &self.config.thread_id,
                turn_id.as_deref(),
                &tool_name,
                &summary,
                payload,
                rule_candidate(&subject),
            )
            .await
        {
            Ok(approval) => approval,
            Err(err) => {
                warn!(error = %err, "failed to persist pending approval; denying");
                self.send_control_success(
                    &request_id,
                    json!({
                        "behavior": "deny",
                        "message": "KingsCode could not record the approval request",
                        "interrupt": false,
                    }),
                )
                .await;
                return;
            }
        };
        let approval_id = approval.id.clone();
        let auto_decision = match verdict {
            RuleVerdict::Allow => Some(ApprovalDecision::AllowOnce),
            RuleVerdict::Deny => Some(ApprovalDecision::Deny),
            RuleVerdict::Ask => None,
        };
        let requested = DurableEvent::PermissionRequested {
            thread_id: self.config.thread_id.clone(),
            turn_id: turn_id.clone(),
            approval_id: approval.id,
            tool_name: approval.tool_name,
            summary: approval.summary,
            payload: approval.payload,
            rule_candidate: approval.rule_candidate,
            auto_resolved: auto_decision.is_some().then_some(true),
        };

        // Stored rules and thread runtime modes settle the request without pausing on a prompt,
        // while keeping the request + resolution recorded in the thread timeline.
        if let Some(decision) = auto_decision {
            self.append_event(turn_id.as_deref(), requested).await;
            if let Err(err) = self
                .store
                .resolve_pending_approval(&approval_id, decision)
                .await
            {
                warn!(error = %err, "failed to record rule-based approval");
            }
            let (response, status) = match decision {
                ApprovalDecision::AllowOnce | ApprovalDecision::AllowProject => (
                    json!({ "behavior": "allow", "updatedInput": input }),
                    ApprovalStatus::Approved,
                ),
                ApprovalDecision::Deny => (
                    json!({
                        "behavior": "deny",
                        "message": "Denied by KingsCode approval rule",
                        "interrupt": false,
                    }),
                    ApprovalStatus::Denied,
                ),
            };
            self.send_control_success(&request_id, response).await;
            self.append_event(
                turn_id.as_deref(),
                DurableEvent::PermissionResolved {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn_id.clone(),
                    approval_id,
                    status,
                    decision: Some(decision),
                },
            )
            .await;
            return;
        }

        self.pending_approvals.insert(
            approval_id,
            PendingClaudeApproval {
                request_id,
                original_input: input,
                turn_id: turn_id.clone(),
            },
        );
        let _ = self
            .store
            .update_thread_status(&self.config.thread_id, ThreadStatus::WaitingApproval, None)
            .await;
        self.append_event(turn_id.as_deref(), requested).await;
    }

    /// Converts an `AskUserQuestion` `can_use_tool` into a durable user-input prompt before any
    /// runtime-mode or approval-rule evaluation so `full-access` never auto-approves empty answers.
    async fn handle_ask_user_question(&mut self, control_request_id: String, input: Value) {
        let Some(questions) = extract_ask_user_questions(&input) else {
            self.send_control_success(
                &control_request_id,
                json!({
                    "behavior": "deny",
                    "message": "AskUserQuestion had no valid questions",
                    "interrupt": false,
                }),
            )
            .await;
            return;
        };

        let (message, requested_schema) = ask_user_questions_to_schema(&questions);
        let failure = json!({
            "behavior": "deny",
            "message": "KingsCode could not record the user input request",
            "interrupt": false,
        });
        self.request_user_input(
            message,
            requested_schema,
            failure,
            PendingClaudeUserInput {
                request_id: control_request_id,
                original_input: input,
                questions,
                turn_id: None,
                resume_question: None,
            },
        )
        .await;
    }

    /// Answers a `request_user_dialog`. A `resume_return` (a long-idle session resuming) asks
    /// the user whether to compact first; the CLI only sends kinds the `initialize` declared, so
    /// any other kind is cancelled.
    async fn handle_user_dialog(&mut self, control_request_id: String, request: &Value) {
        if request.get("dialog_kind").and_then(Value::as_str) != Some(RESUME_RETURN_DIALOG_KIND) {
            self.send_control_success(&control_request_id, json!({ "behavior": "cancelled" }))
                .await;
            return;
        }
        let number = |key: &str| {
            request
                .pointer(&format!("/payload/{key}"))
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite() && *value > 0.0)
                .map_or(0, |value| value.floor() as u64)
        };
        let question =
            resume_compaction_question(number("sessionAgeMinutes"), number("estimatedTokens"));
        let schema = resume_compaction_schema(&question);
        self.request_user_input(
            question.clone(),
            schema,
            // Without a prompt to show, the session resumes as it is.
            json!({ "behavior": "completed", "result": "continue" }),
            PendingClaudeUserInput {
                request_id: control_request_id,
                original_input: Value::Null,
                questions: Vec::new(),
                turn_id: None,
                resume_question: Some(question),
            },
        )
        .await;
    }

    /// Records a durable user-input prompt for `entry` and waits on the user's answer, or
    /// answers the CLI with `failure` when the prompt cannot be recorded.
    async fn request_user_input(
        &mut self,
        message: String,
        requested_schema: Value,
        failure: Value,
        mut entry: PendingClaudeUserInput,
    ) {
        let turn_id = self.active_turn.as_ref().map(|turn| turn.turn_id.clone());
        let pending = match self
            .store
            .insert_pending_user_input(
                &self.config.thread_id,
                turn_id.as_deref(),
                &message,
                requested_schema,
            )
            .await
        {
            Ok(pending) => pending,
            Err(err) => {
                warn!(error = %err, "failed to persist pending user input");
                self.send_control_success(&entry.request_id, failure).await;
                return;
            }
        };

        let user_input_id = pending.id.clone();
        entry.turn_id = turn_id.clone();
        self.pending_user_inputs
            .insert(user_input_id.clone(), entry);
        let _ = self
            .store
            .update_thread_status(&self.config.thread_id, ThreadStatus::WaitingApproval, None)
            .await;
        self.append_event(
            turn_id.as_deref(),
            DurableEvent::UserInputRequested {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn_id.clone(),
                request_id: user_input_id,
                message: pending.message,
                requested_schema: pending.requested_schema,
            },
        )
        .await;
    }

    async fn handle_stream_event(&mut self, frame: &Value) {
        let Some(event) = frame.get("event") else {
            return;
        };
        if self.active_turn.is_none() {
            if frame_parent_tool_use_id(frame).is_some() {
                return;
            }
            if !self.start_continuation_turn().await {
                return;
            }
        }
        let Some(mut turn) = self.active_turn.take() else {
            return;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("content_block_start") => {
                match event.pointer("/content_block/type").and_then(Value::as_str) {
                    Some("text") if turn.text_block.is_none() => {
                        self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                            .await;
                        turn.has_progress = true;
                        turn.text_block = Some(turn.new_block());
                    }
                    Some("thinking") if turn.thinking_block.is_none() => {
                        self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                            .await;
                        turn.has_progress = true;
                        turn.thinking_block = Some(turn.new_block());
                    }
                    _ => {}
                }
            }
            Some("content_block_delta") => {
                let delta = event.get("delta");
                match delta.and_then(|d| d.get("type")).and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(text) =
                            delta.and_then(|d| d.get("text")).and_then(Value::as_str)
                        {
                            if !text.is_empty() {
                                self.resolve_active_retry(
                                    &mut turn,
                                    ProviderRetryStatus::Completed,
                                )
                                .await;
                                turn.has_progress = true;
                            }
                            self.push_delta(&mut turn, text, false);
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(text) = delta
                            .and_then(|d| d.get("thinking"))
                            .and_then(Value::as_str)
                        {
                            if !text.is_empty() {
                                self.resolve_active_retry(
                                    &mut turn,
                                    ProviderRetryStatus::Completed,
                                )
                                .await;
                                turn.has_progress = true;
                            }
                            self.push_delta(&mut turn, text, true);
                        }
                    }
                    _ => {}
                }
            }
            Some("content_block_stop") => {
                // Thinking may never be repeated in an `assistant` frame, so finalize it here.
                if let Some(block) = turn.thinking_block.take() {
                    if block.text.is_empty() {
                        turn.thinking_block = Some(block);
                    } else {
                        turn.stream_finalized_thinking.push(block.text.clone());
                        self.append_event(
                            Some(&turn.turn_id),
                            DurableEvent::ThinkingCompleted {
                                thread_id: self.config.thread_id.clone(),
                                turn_id: turn.turn_id.clone(),
                                message_id: block.message_id,
                                content_index: block.content_index,
                                text: block.text,
                            },
                        )
                        .await;
                    }
                }
            }
            _ => {}
        }
        self.active_turn = Some(turn);
    }

    fn push_delta(&self, turn: &mut ClaudeTurn, text: &str, is_thinking: bool) {
        let mut block = match if is_thinking {
            turn.thinking_block.take()
        } else {
            turn.text_block.take()
        } {
            Some(block) => block,
            None => turn.new_block(),
        };
        let offset = block.offset;
        block.offset += match u64::try_from(text.len()) {
            Ok(len) => len,
            Err(_) => 0,
        };
        block.text.push_str(text);
        let thread_id = self.config.thread_id.clone();
        let turn_id = turn.turn_id.clone();
        let message_id = block.message_id.clone();
        let content_index = block.content_index;
        let delta = if is_thinking {
            EphemeralDelta::ThinkingDelta {
                thread_id,
                turn_id,
                message_id,
                content_index,
                offset,
                text: text.to_string(),
            }
        } else {
            EphemeralDelta::TextDelta {
                thread_id,
                turn_id,
                message_id,
                content_index,
                offset,
                text: text.to_string(),
            }
        };
        self.store
            .publish_ephemeral_delta(&self.config.thread_id, delta);
        if is_thinking {
            turn.thinking_block = Some(block);
        } else {
            turn.text_block = Some(block);
        }
    }

    async fn handle_assistant(&mut self, frame: &Value) {
        self.record_session_id(frame).await;
        let Some(items) = frame.pointer("/message/content").and_then(Value::as_array) else {
            return;
        };
        // Set on messages a subagent (Task/Agent tool) produced, naming that tool call.
        let parent_call_id = frame_parent_tool_use_id(frame).map(str::to_string);
        if self.active_turn.is_none() {
            // Subagent messages do not end with a main-thread `result` frame, so they must not
            // open a continuation turn on an idle main thread.
            if items.is_empty() || parent_call_id.is_some() {
                return;
            }
            if !self.start_continuation_turn().await {
                return;
            }
        }
        let Some(mut turn) = self.active_turn.take() else {
            return;
        };
        let has_frame_error = frame.get("error").is_some_and(|v| !v.is_null());
        if !has_frame_error && !items.is_empty() {
            self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                .await;
            turn.has_progress = true;
        }
        // A subagent's requests run in their own context, so only the main thread's count.
        if let (None, Some(usage)) = (
            &parent_call_id,
            frame
                .pointer("/message/usage")
                .filter(|usage| usage.is_object()),
        ) {
            turn.last_request_context = Some(context_tokens(usage));
        }
        for item in items {
            match item.get("type").and_then(Value::as_str) {
                Some("thinking") => {
                    let Some(text) = item.get("thinking").and_then(Value::as_str) else {
                        continue;
                    };
                    let block = match turn.thinking_block.take() {
                        Some(block) => block,
                        None => {
                            if let Some(pos) = turn
                                .stream_finalized_thinking
                                .iter()
                                .position(|done| done == text)
                            {
                                turn.stream_finalized_thinking.remove(pos);
                                continue;
                            }
                            turn.new_block()
                        }
                    };
                    if text.is_empty() {
                        continue;
                    }
                    if !text.trim().is_empty() {
                        turn.last_assistant_message = Some(text.to_string());
                    }
                    self.append_event(
                        Some(&turn.turn_id),
                        DurableEvent::ThinkingCompleted {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: turn.turn_id.clone(),
                            message_id: block.message_id,
                            content_index: block.content_index,
                            text: text.to_string(),
                        },
                    )
                    .await;
                }
                Some("text") => {
                    let Some(text) = item.get("text").and_then(Value::as_str) else {
                        continue;
                    };
                    // Reuse the streamed block's id so the UI swaps its buffer for the final text.
                    let block = match turn.text_block.take() {
                        Some(block) => block,
                        None => turn.new_block(),
                    };
                    if text.is_empty() {
                        continue;
                    }
                    if !text.trim().is_empty() {
                        turn.last_assistant_message = Some(text.to_string());
                    }
                    self.append_event(
                        Some(&turn.turn_id),
                        DurableEvent::MessageCompleted {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: turn.turn_id.clone(),
                            message_id: block.message_id,
                            content_index: block.content_index,
                            text: text.to_string(),
                        },
                    )
                    .await;
                }
                Some("tool_use") => {
                    let call_id = match item.get("id").and_then(Value::as_str) {
                        Some(id) => id.to_string(),
                        None => Uuid::new_v4().to_string(),
                    };
                    let name = match item.get("name").and_then(Value::as_str) {
                        Some(name) => name,
                        None => "tool",
                    };
                    let raw_input = match item.get("input") {
                        Some(input) => input.clone(),
                        None => json!({}),
                    };
                    if !turn.open_tool_calls.contains(&call_id) {
                        turn.open_tool_calls.push(call_id.clone());
                    }
                    // Large inputs are spilled to blobs by `append_durable_event`.
                    self.append_event(
                        Some(&turn.turn_id),
                        DurableEvent::ToolCallStarted {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: turn.turn_id.clone(),
                            call_id,
                            title: tool_title(name, &raw_input),
                            tool_kind: claude_tool_kind(name).to_string(),
                            raw_input,
                            parent_call_id: parent_call_id.clone(),
                        },
                    )
                    .await;
                }
                _ => {}
            }
        }
        self.active_turn = Some(turn);
    }

    async fn handle_user(&mut self, frame: &Value) {
        // Echo of our own prompt from `--replay-user-messages`; the UserMessage is already stored.
        if frame.get("isReplay") == Some(&Value::Bool(true)) {
            return;
        }
        let Some(items) = frame.pointer("/message/content").and_then(Value::as_array) else {
            return;
        };
        if self.active_turn.is_none() {
            if frame_parent_tool_use_id(frame).is_some() {
                return;
            }
            if items
                .iter()
                .any(|item| item.get("type").and_then(Value::as_str) == Some("tool_result"))
                && !self.start_continuation_turn().await
            {
                return;
            }
        }
        let Some(turn_id) = self.active_turn.as_ref().map(|turn| turn.turn_id.clone()) else {
            return;
        };
        let mut resolved_in_user = false;
        for item in items {
            if item.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            if !resolved_in_user {
                if let Some(mut turn) = self.active_turn.take() {
                    self.resolve_active_retry(&mut turn, ProviderRetryStatus::Completed)
                        .await;
                    turn.has_progress = true;
                    self.active_turn = Some(turn);
                }
                resolved_in_user = true;
            }
            let call_id = match item.get("tool_use_id").and_then(Value::as_str) {
                Some(id) => id.to_string(),
                None => continue,
            };
            if let Some(turn) = self.active_turn.as_mut() {
                turn.open_tool_calls.retain(|open| open != &call_id);
            }
            // Foreground subagents emit `task_started` without a `task_notification`; drop their
            // call mapping once the tool result lands unless the task is still live in the background.
            self.background_task_calls
                .retain(|task_id, mapped_call_id| {
                    mapped_call_id != &call_id
                        || self
                            .background_tasks
                            .iter()
                            .any(|task| task.task_id == *task_id)
                });
            let is_error = item.get("is_error").and_then(Value::as_bool) == Some(true);
            let content = item.get("content");
            let found = match content {
                Some(content) => collect_tool_images(content),
                None => ToolImages::default(),
            };
            let stored = store_tool_images(&self.store, &self.config.thread_id, found).await;
            let output = output_with_notes(tool_result_text(content), &stored.notes);
            self.append_event(
                Some(&turn_id),
                DurableEvent::ToolCallFinished {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn_id.clone(),
                    call_id,
                    status: if is_error { "failed" } else { "completed" }.to_string(),
                    output,
                    raw_output: None,
                    images: stored.refs,
                },
            )
            .await;
        }
    }

    async fn handle_result(&mut self, frame: &Value) {
        self.record_session_id(frame).await;
        if self.active_turn.is_none() {
            // The CLI emits empty no-query results for task notifications it answered without
            // a model call; there is no work to show for those.
            if frame.get("num_turns").and_then(Value::as_u64) == Some(0) {
                return;
            }
            if !self.start_continuation_turn().await {
                debug!("ignoring Claude Code result outside an active turn");
                return;
            }
        }
        let Some(turn) = self.active_turn.as_mut() else {
            debug!("ignoring Claude Code result outside an active turn");
            return;
        };
        let usage = parse_result_usage(frame);
        let turn_id = turn.turn_id.clone();
        let is_interrupting = turn.is_interrupting;
        let rate_limit_reset_at_ms = turn.rate_limit_reset_at_ms;
        if let Some((summed, size, cost_usd)) = usage {
            let used = match turn.last_request_context {
                Some(request) => request,
                None => summed,
            };
            turn.last_context_used = i64::try_from(used).ok();
            turn.last_context_size = if size > 0 {
                i64::try_from(size).ok()
            } else {
                None
            };
            turn.last_cost_usd = cost_usd;
            let auto_compact_threshold = claude_auto_compact_threshold(&self.config.env, size);
            self.append_context_usage(LastContextUsage {
                turn_id: turn_id.clone(),
                used,
                size,
                cost_usd,
                auto_compact_threshold,
                breakdown: None,
            })
            .await;
            // The turn may have changed the tools (an MCP server connected) or compacted, so
            // the next usage splits by a fresh answer.
            self.request_context_split().await;
        }

        let subtype = match frame.get("subtype").and_then(Value::as_str) {
            Some(subtype) => subtype,
            None => "",
        };
        let stop_reason = frame.get("stop_reason").and_then(Value::as_str);
        let is_interrupted =
            subtype == "interrupted" || stop_reason == Some("interrupted") || is_interrupting;
        if !is_interrupted && frame.get("is_error").and_then(Value::as_bool) == Some(true) {
            let message = result_error_message(frame, subtype);
            let limit =
                claude_result_usage_limit(frame, &message, rate_limit_reset_at_ms, now_epoch_ms());
            if limit.is_none() && !is_auth_error(&message) && is_transient_network_error(&message) {
                if let Some(mut turn) = self.active_turn.take() {
                    self.flush_open_buffers(&mut turn).await;
                    self.active_turn = Some(turn);
                }
                if self.schedule_network_retry(message.clone()).await {
                    return;
                }
            }
        }
        let end = if is_interrupted {
            TurnEnd::Interrupted {
                reason: "cancelled".to_string(),
            }
        } else if frame.get("is_error").and_then(Value::as_bool) == Some(true) {
            let message = result_error_message(frame, subtype);
            let limit =
                claude_result_usage_limit(frame, &message, rate_limit_reset_at_ms, now_epoch_ms());
            if let Some(limit) = limit {
                TurnEnd::UsageLimited {
                    message,
                    reset_at_ms: limit.reset_at_ms,
                }
            } else {
                let auth_required = is_auth_error(&message);
                TurnEnd::Failed {
                    message,
                    auth_required,
                }
            }
        } else {
            TurnEnd::Completed {
                stop_reason: match stop_reason {
                    Some(reason) if !reason.is_empty() => reason.to_string(),
                    _ => "end_turn".to_string(),
                },
            }
        };
        self.end_turn(end).await;
    }

    /// Stdout closed: the CLI exited (or crashed).
    async fn on_process_exited(&mut self) {
        self.cancel_orphaned_approvals().await;
        self.cancel_orphaned_user_inputs().await;
        if self.pending_retry.is_some() {
            self.stop_process(true, false).await;
            return;
        }
        // On early exit, stdout EOF can race the task collecting the startup diagnostic.
        // Bound the wait in case a descendant still holds the stderr pipe.
        if !self.initialized
            && let Some(reader) = self
                .process
                .as_mut()
                .and_then(|proc| proc.stderr_reader.take())
        {
            let _ = tokio::time::timeout(Duration::from_millis(200), reader).await;
        }
        let stderr = self.stderr_summary();
        if self.active_turn.is_some() {
            let is_interrupting = self
                .active_turn
                .as_ref()
                .is_some_and(|turn| turn.is_interrupting);
            let can_retry = !is_interrupting
                && is_transient_network_error(&stderr)
                && (self
                    .active_turn
                    .as_ref()
                    .is_some_and(|turn| !turn.has_progress)
                    || self.session_id.is_some());
            if can_retry {
                if let Some(mut turn) = self.active_turn.take() {
                    self.flush_open_buffers(&mut turn).await;
                    self.active_turn = Some(turn);
                }
                self.stop_process(true, false).await;
                if self.schedule_network_retry(stderr.clone()).await {
                    return;
                }
            }
            let end = if is_interrupting {
                TurnEnd::Interrupted {
                    reason: "process exited during interrupt".to_string(),
                }
            } else {
                let trimmed = stderr.trim();
                let message = if trimmed.is_empty() {
                    "Claude Code exited unexpectedly".to_string()
                } else {
                    format!("Claude Code exited unexpectedly: {trimmed}")
                };
                let auth_required = is_auth_error(&message);
                TurnEnd::Failed {
                    message,
                    auth_required,
                }
            };
            self.end_turn(end).await;
        }
        self.stop_process(true, false).await;
    }

    async fn shutdown(&mut self) {
        self.pending_retry = None;
        if self.active_turn.is_some() {
            self.cancel_all_pending_approvals(true).await;
            self.cancel_all_pending_user_inputs(true).await;
            if self.process.is_some()
                && let Err(err) = self
                    .send_control_request("int", json!({ "subtype": "interrupt" }))
                    .await
            {
                debug!(error = %err, "failed to send interrupt during shutdown");
            }
            self.end_turn(TurnEnd::Interrupted {
                reason: "shutdown".to_string(),
            })
            .await;
        }
        self.stop_process(true, false).await;
    }

    async fn run(mut self, mut cmd_rx: mpsc::Receiver<SessionCommand>) {
        loop {
            let timer = self.interrupt_stage;
            let pending_retry_deadline = self.pending_retry.as_ref().map(|retry| retry.deadline);
            let has_process = self.process.is_some();
            tokio::select! {
                cmd_opt = cmd_rx.recv() => {
                    let Some(cmd) = cmd_opt else {
                        self.shutdown().await;
                        break;
                    };
                    if let Some(reply) = self.handle_command(cmd).await {
                        self.shutdown().await;
                        let _ = reply.send(());
                        break;
                    }
                }
                line_opt = async {
                    match self.process.as_mut() {
                        Some(proc_state) => proc_state.stdout_rx.recv().await,
                        None => std::future::pending().await,
                    }
                }, if has_process => {
                    match line_opt {
                        Some(Ok(line)) => self.handle_stdout_line(&line).await,
                        Some(Err(err)) => {
                            warn!(thread_id = %self.config.thread_id, error = %err, "Claude Code stdout stream error");
                            self.on_process_exited().await;
                        }
                        None => self.on_process_exited().await,
                    }
                }
                _ = async {
                    match timer {
                        Some((deadline, _)) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                }, if timer.is_some() => {
                    if let Some((_, stage)) = timer {
                        self.on_interrupt_timer(stage).await;
                    }
                }
                _ = async {
                    match pending_retry_deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                }, if pending_retry_deadline.is_some() => {
                    self.execute_pending_retry().await;
                }
            }
        }
    }
}

/// Sends `SIGINT` to the CLI leader only (not its process group), like Ctrl-C in a terminal.
fn send_sigint(leader_pid: u32) {
    #[cfg(unix)]
    {
        if let Ok(pid) = i32::try_from(leader_pid)
            && pid > 0
        {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGINT,
            );
        }
    }
    #[cfg(not(unix))]
    {
        let _ = leader_pid;
    }
}

/// Builds a `{"type":"user"}` stdin frame: one text block (listing non-image attachments)
/// plus base64 image blocks for supported images.
async fn user_frame(text: &str, attachments: &[AttachmentRef]) -> Value {
    let mut path_only = Vec::new();
    let mut image_blocks = Vec::new();
    for att in attachments {
        let mime = att.mime_type.trim().to_ascii_lowercase();
        let is_supported_image = matches!(
            mime.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        );
        if is_supported_image
            && att.size_bytes <= MAX_INLINE_IMAGE_BYTES_U64
            && let Some(ref path) = att.path
            && let Ok(bytes) = tokio::fs::read(path).await
            && bytes.len() <= MAX_INLINE_IMAGE_BYTES
        {
            image_blocks.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": mime,
                    "data": base64::engine::general_purpose::STANDARD.encode(&bytes),
                }
            }));
        } else {
            path_only.push(att.clone());
        }
    }
    let mut blocks = vec![json!({
        "type": "text",
        "text": format_prompt_with_attachments(text, &path_only),
    })];
    blocks.extend(image_blocks);
    json!({
        "type": "user",
        "message": { "role": "user", "content": blocks },
    })
}

/// ACP-style tool kind for a Claude Code tool name.
pub(crate) fn claude_tool_kind(name: &str) -> &'static str {
    match name {
        "Bash" | "BashOutput" | "KillShell" => "execute",
        "Read" => "read",
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => "edit",
        "Glob" | "Grep" => "search",
        "WebFetch" | "WebSearch" => "fetch",
        "Task" | "TodoWrite" => "think",
        _ => "other",
    }
}

/// Short label for a tool call: the tool name plus its command, path or pattern.
pub(crate) fn tool_title(name: &str, input: &Value) -> String {
    let detail = [
        "command",
        "file_path",
        "notebook_path",
        "path",
        "pattern",
        "url",
    ]
    .iter()
    .find_map(|key| input.get(*key).and_then(Value::as_str))
    .and_then(|text| text.lines().next())
    .map(str::trim)
    .filter(|text| !text.is_empty())
    .map(str::to_string);
    match detail {
        Some(detail) => format!("{name}: {detail}"),
        None => name.to_string(),
    }
}

/// Text of a `tool_result` content: a string, or the text blocks of an array.
fn tool_result_text(content: Option<&Value>) -> Option<String> {
    match content {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Array(blocks)) => {
            let text: Vec<&str> = blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect();
            if text.is_empty() {
                None
            } else {
                Some(text.join("\n"))
            }
        }
        _ => None,
    }
}

/// Environment variable that sets the context size Claude Code auto-compacts at.
pub const CLAUDE_AUTO_COMPACT_WINDOW_ENV: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";
/// Claude Code compacts this many tokens short of its auto-compact window.
const CLAUDE_AUTO_COMPACT_RESERVE_TOKENS: u64 = 33_000;

/// Claude Code's `isEnvTruthy`.
fn is_claude_env_truthy(value: Option<&String>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// The context size at which Claude Code auto-compacts under `env`, or `None` when the
/// window is unset, invalid (outside 100,000 to 1,000,000), at or above the model's
/// `context_window` (Claude caps it there, so it never applies), or auto-compaction is off.
pub fn claude_auto_compact_threshold(
    env: &BTreeMap<String, String>,
    context_window: u64,
) -> Option<u64> {
    if ["DISABLE_COMPACT", "DISABLE_AUTO_COMPACT"]
        .iter()
        .any(|name| is_claude_env_truthy(env.get(*name)))
    {
        return None;
    }
    env.get(CLAUDE_AUTO_COMPACT_WINDOW_ENV)
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|window| (100_000..=1_000_000).contains(window))
        .filter(|window| context_window == 0 || *window < context_window)
        .map(|window| window - CLAUDE_AUTO_COMPACT_RESERVE_TOKENS)
}

/// `(used_tokens, context_window, cost_usd)` from a `result` frame, or `None` without `usage`.
/// Used tokens count input plus cache reads and writes; the window comes from `modelUsage`
/// (0 when unknown).
/// Prompt tokens of an API usage block: fresh input plus cache reads and writes.
fn context_tokens(usage: &Value) -> u64 {
    let field = |key: &str| match usage.get(key).and_then(Value::as_u64) {
        Some(value) => value,
        None => 0,
    };
    field("input_tokens")
        .saturating_add(field("cache_read_input_tokens"))
        .saturating_add(field("cache_creation_input_tokens"))
}

fn parse_result_usage(frame: &Value) -> Option<(u64, u64, Option<f64>)> {
    let Some(usage) = frame.get("usage").filter(|usage| usage.is_object()) else {
        return None;
    };
    let used = context_tokens(usage);
    let largest_window = frame
        .get("modelUsage")
        .and_then(Value::as_object)
        .and_then(|models| {
            models
                .values()
                .filter_map(|model| model.get("contextWindow").and_then(Value::as_u64))
                .max()
        });
    let size = match largest_window {
        Some(window) => window,
        None => 0,
    };
    Some((
        used,
        size,
        frame.get("total_cost_usd").and_then(Value::as_f64),
    ))
}

fn result_error_message(frame: &Value, subtype: &str) -> String {
    if let Some(text) = frame
        .get("result")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
    {
        return text.to_string();
    }
    if let Some(errors) = frame.get("errors").and_then(Value::as_array) {
        let joined: Vec<&str> = errors.iter().filter_map(Value::as_str).collect();
        if !joined.is_empty() {
            return joined.join("; ");
        }
    }
    format!("Claude Code turn failed ({subtype})")
}

/// Adds one line naming the host to an auth failure while `ANTHROPIC_BASE_URL` sends Claude Code
/// somewhere other than Anthropic: the failed turn is where users notice it, and a leftover proxy
/// variable otherwise looks exactly like a broken sign-in.
fn with_anthropic_base_url_hint(
    end: TurnEnd,
    env: &BTreeMap<String, String>,
    home_dir: Option<&Path>,
) -> TurnEnd {
    match end {
        TurnEnd::Failed {
            message,
            auth_required: true,
        } => {
            let message = match detect_anthropic_base_url(env, home_dir) {
                Some(base_url) => format!("{message}\n\n{}", describe_base_url(&base_url)),
                None => message,
            };
            TurnEnd::Failed {
                message,
                auth_required: true,
            }
        }
        other => other,
    }
}

fn is_auth_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "authentication",
        // "Failed to authenticate: OAuth session expired and could not be refreshed"
        // (no "authentication" in it), which the CLI reports when its saved sign-in lapses.
        "failed to authenticate",
        "oauth session expired",
        "auth login",
        "not logged in",
        "/login",
        "invalid api key",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

// ----- probe and sign-out ----------------------------------------------------------------

/// Reads stdout until the control response to `request_id` (`label` names it in errors),
/// refusing any inbound control request and skipping hook or other frames. Returns the
/// response payload.
async fn read_control_response(
    process: &mut RunningProcess,
    request_id: &str,
    label: &str,
) -> Result<Value, String> {
    loop {
        let line = match process.stdout_rx.recv().await {
            Some(Ok(line)) => line,
            Some(Err(err)) => return Err(err),
            None => {
                let mut stderr = process.stderr_tail.lock().clone();
                crate::process::truncate_to_tail(&mut stderr, STDERR_IN_ERROR_MAX_BYTES);
                return Err(if stderr.is_empty() {
                    format!("Claude Code exited during {label}")
                } else {
                    format!("Claude Code exited during {label}: {stderr}")
                });
            }
        };
        let Ok(frame) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        match frame.get("type").and_then(Value::as_str) {
            Some("control_response")
                if frame
                    .pointer("/response/request_id")
                    .and_then(Value::as_str)
                    == Some(request_id) =>
            {
                if frame.pointer("/response/subtype").and_then(Value::as_str) == Some("error") {
                    let detail = match frame.pointer("/response/error").and_then(Value::as_str) {
                        Some(text) => text.to_string(),
                        None => format!("{label} failed"),
                    };
                    return Err(detail);
                }
                return Ok(match frame.pointer("/response/response") {
                    Some(payload) => payload.clone(),
                    None => Value::Null,
                });
            }
            Some("control_request") => {
                if let (Some(request_id), Some(stdin_tx)) = (
                    frame.get("request_id").and_then(Value::as_str),
                    process.stdin_tx.as_ref(),
                ) {
                    let refusal = json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "error",
                            "request_id": request_id,
                            "error": "KingsCode probe does not handle control requests",
                        }
                    });
                    let _ = stdin_tx.send(refusal.to_string()).await;
                }
            }
            _ => {}
        }
    }
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Model and effort options from the `initialize` response's `models`.
pub(crate) fn parse_claude_models(models: &[Value]) -> Vec<AgentConfigOption> {
    let mut model_choices = Vec::new();
    let mut effort_levels: Vec<String> = Vec::new();
    for model in models {
        let Some(value) = string_field(model, "value") else {
            continue;
        };
        let name = match string_field(model, "displayName") {
            Some(name) => name,
            None => value.clone(),
        };
        let description = match string_field(model, "description") {
            Some(description) => Some(description),
            None => string_field(model, "resolvedModel"),
        };
        if let Some(levels) = model.get("supportedEffortLevels").and_then(Value::as_array) {
            for level in levels.iter().filter_map(Value::as_str) {
                if !effort_levels.iter().any(|known| known == level) {
                    effort_levels.push(level.to_string());
                }
            }
        }
        model_choices.push(AgentConfigChoice {
            value,
            name,
            description,
        });
    }
    let mut options = Vec::new();
    if !model_choices.is_empty() {
        let current = if model_choices.iter().any(|choice| choice.value == "default") {
            Some("default".to_string())
        } else {
            model_choices.first().map(|choice| choice.value.clone())
        };
        options.push(AgentConfigOption {
            id: "model".to_string(),
            name: "Model".to_string(),
            description: None,
            category: Some("model".to_string()),
            current_value: current,
            choices: model_choices,
        });
    }
    if !effort_levels.is_empty() {
        options.push(AgentConfigOption {
            id: "effort".to_string(),
            name: "Effort".to_string(),
            description: None,
            category: Some("thought_level".to_string()),
            current_value: None,
            choices: effort_levels
                .into_iter()
                .map(|level| AgentConfigChoice {
                    name: capitalize(&level),
                    value: level,
                    description: None,
                })
                .collect(),
        });
    }
    options
}

/// Each model's own options: its effort levels, marking the level a session launches with when
/// the user has not picked one (see [`default_claude_effort`]) so the picker shows what will run,
/// then a Normal / Fast speed option when the model supports Fast mode.
pub(crate) fn claude_model_options(models: &[Value]) -> BTreeMap<String, Vec<AgentConfigOption>> {
    let mut by_model = BTreeMap::new();
    for model in models {
        let Some(value) = string_field(model, "value") else {
            continue;
        };
        let levels: Vec<&str> = match model.get("supportedEffortLevels").and_then(Value::as_array) {
            Some(levels) => levels.iter().filter_map(Value::as_str).collect(),
            None => Vec::new(),
        };
        // Effort stays first: the picker takes a model's first option as its effort control.
        let mut options = Vec::new();
        if !levels.is_empty() {
            let resolved = string_field(model, "resolvedModel");
            let default = default_claude_effort(Some(&value))
                .or_else(|| default_claude_effort(resolved.as_deref()))
                .filter(|effort| levels.contains(effort));
            options.push(AgentConfigOption {
                id: "effort".to_string(),
                name: "Effort".to_string(),
                description: None,
                category: Some("thought_level".to_string()),
                current_value: default.map(str::to_string),
                choices: levels
                    .into_iter()
                    .map(|level| AgentConfigChoice {
                        name: capitalize(level),
                        value: level.to_string(),
                        description: None,
                    })
                    .collect(),
            });
        }
        if model.get("supportsFastMode").and_then(Value::as_bool) == Some(true) {
            let fast = AgentConfigChoice {
                value: CLAUDE_FAST_SPEED.to_string(),
                name: "Fast".to_string(),
                description: None,
            };
            options.push(speed_option(vec![fast], None));
        }
        if !options.is_empty() {
            by_model.insert(value, options);
        }
    }
    by_model
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn parse_claude_commands(commands: &[Value]) -> Vec<AgentSlashCommand> {
    commands
        .iter()
        .filter_map(|item| {
            let raw_name = string_field(item, "name");
            let name = match raw_name {
                Some(raw) => raw.trim_start_matches('/').to_string(),
                None => return None,
            };
            if name.is_empty() {
                return None;
            }
            Some(AgentSlashCommand {
                name,
                description: string_field(item, "description"),
                input_hint: string_field(item, "argumentHint"),
            })
        })
        .collect()
}

fn account_from(
    email: Option<String>,
    organization: Option<String>,
    plan: Option<String>,
) -> AgentAccount {
    let label = match (&email, &organization) {
        (Some(email), _) => email.clone(),
        (None, Some(org)) => org.clone(),
        (None, None) => "Claude account".to_string(),
    };
    AgentAccount {
        label,
        email,
        organization,
        plan,
    }
}

/// How long a one-shot generation (such as a commit message) may run.
const TEXT_GENERATION_TIMEOUT: Duration = Duration::from_secs(180);

/// Runs one prompt through `claude -p` with no tools, hooks, MCP servers or saved session, and
/// returns the JSON object matching `schema`. Stops early when `cancel` turns true.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_claude_json_until_cancelled(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    cwd: &Path,
    model: Option<&str>,
    effort: Option<&str>,
    prompt: &str,
    schema: &Value,
    cancel: watch::Receiver<bool>,
) -> Result<Value, String> {
    let schema_json = schema.to_string();
    let mut args: Vec<&str> = vec![
        "-p",
        "--output-format",
        "json",
        "--json-schema",
        &schema_json,
        "--tools",
        "",
        "--setting-sources",
        "user",
        "--settings",
        r#"{"disableAllHooks":true}"#,
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-session-persistence",
        "--permission-mode",
        "dontAsk",
    ];
    if let Some(model) = model
        .map(str::trim)
        .filter(|model| !model.is_empty() && *model != "default")
    {
        args.extend(["--model", model]);
    }
    if let Some(effort) = effort.map(str::trim).filter(|effort| !effort.is_empty()) {
        args.extend(["--effort", effort]);
    }
    let mut cmd = resolved_tokio_command(&agent.command, env);
    cmd.args(&agent.args)
        .args(&args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return Err(format!("failed to start '{}': {err}", agent.command)),
    };
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(err) = stdin.write_all(prompt.as_bytes()).await {
            return Err(format!("failed to send the prompt to Claude Code: {err}"));
        }
        // Dropping stdin closes it, which tells `claude -p` the prompt is complete.
        drop(stdin);
    }
    let output = tokio::select! {
        finished = tokio::time::timeout(TEXT_GENERATION_TIMEOUT, child.wait_with_output()) => {
            match finished {
                Ok(Ok(output)) => output,
                Ok(Err(err)) => return Err(format!("failed to read Claude Code output: {err}")),
                Err(_) => return Err(format!(
                    "Claude Code did not answer within {}s",
                    TEXT_GENERATION_TIMEOUT.as_secs()
                )),
            }
        }
        _ = wait_for_cancel(cancel) => return Err("KingsCode is shutting down".to_string()),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let envelope = serde_json::from_str::<Value>(stdout.trim()).ok();
    let result_text = envelope
        .as_ref()
        .and_then(|value| value.get("result"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let is_error = envelope
        .as_ref()
        .and_then(|value| value.get("is_error"))
        .and_then(Value::as_bool)
        == Some(true);
    if !output.status.success() || is_error {
        let raw_stderr = String::from_utf8_lossy(&output.stderr);
        let mut stderr = crate::process::strip_ansi_escapes(raw_stderr.trim());
        crate::process::truncate_to_tail(&mut stderr, STDERR_IN_ERROR_MAX_BYTES);
        return Err(match result_text {
            Some(text) => text.to_string(),
            None if !stderr.is_empty() => stderr,
            None => format!("Claude Code exited with {}", output.status),
        });
    }
    if let Some(structured) = envelope
        .as_ref()
        .and_then(|value| value.get("structured_output"))
        .filter(|value| value.is_object())
    {
        return Ok(structured.clone());
    }
    // Older CLIs ignore `--json-schema` and put the JSON in the plain result text.
    match result_text.and_then(crate::text_generation::extract_json_object) {
        Some(value) => Ok(value),
        None => Err("Claude Code returned no structured output".to_string()),
    }
}

/// Runs `<command> <args> auth <subcommand...>` and returns its stdout, stderr and success.
async fn run_auth_command(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    cwd: &Path,
    subcommand: &[&str],
) -> Result<(String, String, bool), String> {
    let mut cmd = resolved_tokio_command(&agent.command, env);
    cmd.args(&agent.args)
        .arg("auth")
        .args(subcommand)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(AUTH_COMMAND_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) => Ok((
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
            output.status.success(),
        )),
        Ok(Err(err)) => Err(format!("failed to run '{} auth': {err}", agent.command)),
        Err(_) => Err(format!(
            "Timed out after {}s running '{} auth'",
            AUTH_COMMAND_TIMEOUT.as_secs(),
            agent.command
        )),
    }
}

/// Fills sign-in state from `claude auth status --json` (it exits non-zero when signed out but
/// still prints JSON).
async fn apply_auth_status(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    cwd: &Path,
    probe: &mut AgentProbe,
) {
    let (stdout, _, _) = match run_auth_command(agent, env, cwd, &["status", "--json"]).await {
        Ok(output) => output,
        Err(err) => {
            debug!(error = %err, "claude auth status failed");
            return;
        }
    };
    let Ok(status) = serde_json::from_str::<Value>(stdout.trim()) else {
        return;
    };
    match status.get("loggedIn").and_then(Value::as_bool) {
        Some(true) => {
            probe.auth_state = AgentAuthState::Authenticated;
            let plan = match string_field(&status, "subscriptionType") {
                Some(plan) => Some(plan),
                None => string_field(&status, "planTier"),
            };
            probe.account = Some(account_from(
                string_field(&status, "email"),
                string_field(&status, "orgName"),
                plan,
            ));
        }
        Some(false) => {
            probe.auth_state = AgentAuthState::Unauthenticated;
            probe.account = None;
        }
        None => {}
    }
}

fn usage_window(
    id: String,
    kind: AgentUsageWindowKind,
    label: String,
    window: &Value,
    used_key: &str,
    duration_mins: Option<u32>,
) -> Option<AgentUsageWindow> {
    let Some(used_percent) = window.get(used_key).and_then(Value::as_f64) else {
        return None;
    };
    Some(AgentUsageWindow {
        id,
        kind,
        label,
        used_percent: used_percent.clamp(0.0, 100.0),
        resets_at: string_field(window, "resets_at"),
        window_duration_mins: duration_mins,
    })
}

/// Monthly extra-usage spend as a percentage of its cap, from `spend` (minor currency units)
/// or the older `extra_usage` block.
fn spend_percent(rate_limits: &Value) -> Option<f64> {
    let percent_of = |used: Option<f64>, limit: Option<f64>| match (used, limit) {
        (Some(used), Some(limit)) if used >= 0.0 && limit > 0.0 => {
            Some((used / limit * 100.0).clamp(0.0, 100.0))
        }
        _ => None,
    };
    if let Some(spend) = rate_limits.get("spend")
        && spend.get("enabled").and_then(Value::as_bool) == Some(true)
        && spend.pointer("/used/currency") == spend.pointer("/limit/currency")
        && spend.pointer("/used/exponent") == spend.pointer("/limit/exponent")
        && let Some(percent) = percent_of(
            spend.pointer("/used/amount_minor").and_then(Value::as_f64),
            spend.pointer("/limit/amount_minor").and_then(Value::as_f64),
        )
    {
        return Some(percent);
    }
    let Some(extra) = rate_limits.get("extra_usage") else {
        return None;
    };
    if extra.get("is_enabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    match percent_of(
        extra.get("used_credits").and_then(Value::as_f64),
        extra.get("monthly_limit").and_then(Value::as_f64),
    ) {
        Some(percent) => Some(percent),
        None => extra
            .get("utilization")
            .and_then(Value::as_f64)
            .filter(|percent| *percent >= 0.0)
            .map(|percent| percent.clamp(0.0, 100.0)),
    }
}

/// Maps a `get_usage` response (percentages already 0-100) to usage limits: the 5-hour
/// session, the week, per-model weekly allowances, and monthly extra-usage spend.
fn usage_limits_from_response(response: &Value, checked_at_ms: i64) -> AgentUsageLimits {
    let available = response
        .get("rate_limits_available")
        .and_then(Value::as_bool)
        == Some(true);
    let Some(rate_limits) = response
        .get("rate_limits")
        .filter(|value| value.is_object())
    else {
        return unavailable_usage_limits(
            checked_at_ms,
            if available {
                AgentUsageLimitsUnavailableReason::ProbeFailed
            } else {
                AgentUsageLimitsUnavailableReason::Unsupported
            },
        );
    };
    if !available {
        return unavailable_usage_limits(
            checked_at_ms,
            AgentUsageLimitsUnavailableReason::Unsupported,
        );
    }
    let mut windows: Vec<AgentUsageWindow> = Vec::new();
    for (id, kind, label, minutes) in [
        (
            "five_hour",
            AgentUsageWindowKind::Session,
            "Session",
            SESSION_WINDOW_MINS,
        ),
        (
            "seven_day",
            AgentUsageWindowKind::Weekly,
            "Weekly",
            WEEK_WINDOW_MINS,
        ),
    ] {
        if let Some(window) = rate_limits.get(id).and_then(|window| {
            usage_window(
                id.to_string(),
                kind,
                label.to_string(),
                window,
                "utilization",
                Some(minutes),
            )
        }) {
            windows.push(window);
        }
    }
    if let Some(scoped) = rate_limits.get("model_scoped").and_then(Value::as_array) {
        for entry in scoped {
            let Some(name) = string_field(entry, "display_name") else {
                continue;
            };
            let token: String = name
                .to_lowercase()
                .split(|character: char| !character.is_ascii_alphanumeric())
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("_");
            if let Some(window) = usage_window(
                format!("seven_day_{token}"),
                AgentUsageWindowKind::Weekly,
                format!("Weekly \u{b7} {name}"),
                entry,
                "utilization",
                Some(WEEK_WINDOW_MINS),
            ) {
                windows.push(window);
            }
        }
    }
    if let Some(percent) = spend_percent(rate_limits) {
        windows.push(AgentUsageWindow {
            id: "monthly_spend".to_string(),
            kind: AgentUsageWindowKind::Monthly,
            label: "Monthly spend".to_string(),
            used_percent: percent,
            resets_at: None,
            window_duration_mins: None,
        });
    }
    let zero_spend_cap = rate_limits.get("extra_usage").is_some_and(|extra| {
        extra.get("is_enabled").and_then(Value::as_bool) == Some(true)
            && extra.get("monthly_limit").and_then(Value::as_f64) == Some(0.0)
    });
    AgentUsageLimits {
        checked_at_ms,
        windows,
        zero_spend_cap,
        unavailable: None,
    }
}

fn unavailable_usage_limits(
    checked_at_ms: i64,
    reason: AgentUsageLimitsUnavailableReason,
) -> AgentUsageLimits {
    AgentUsageLimits {
        checked_at_ms,
        windows: Vec::new(),
        zero_spend_cap: false,
        unavailable: Some(reason),
    }
}

/// Asks an initialized probe process for the account's usage limits. Claude Code versions
/// without `get_usage`, timeouts, and cancellation report the probe as failed.
async fn request_usage_limits(
    process: &mut RunningProcess,
    cancel: watch::Receiver<bool>,
) -> AgentUsageLimits {
    let checked_at_ms = now_epoch_ms();
    let failed = unavailable_usage_limits(
        checked_at_ms,
        AgentUsageLimitsUnavailableReason::ProbeFailed,
    );
    let Some(stdin_tx) = process.stdin_tx.as_ref() else {
        return failed;
    };
    let request = json!({
        "type": "control_request",
        "request_id": USAGE_REQUEST_ID,
        "request": { "subtype": "get_usage", "skip_behaviors": true },
    });
    if stdin_tx.send(request.to_string()).await.is_err() {
        return failed;
    }
    tokio::select! {
        finished = tokio::time::timeout(
            PROBE_USAGE_TIMEOUT,
            read_control_response(process, USAGE_REQUEST_ID, "get_usage"),
        ) => match finished {
            Ok(Ok(response)) => usage_limits_from_response(&response, checked_at_ms),
            Ok(Err(err)) => {
                debug!(error = %err, "Claude Code did not report usage limits");
                failed
            }
            Err(_) => failed,
        },
        _ = wait_for_cancel(cancel) => failed,
    }
}

fn apply_initialize(init: &Value, probe: &mut AgentProbe) {
    probe.agent_version = string_field(init, "claude_code_version");
    if let Some(models) = init.get("models").and_then(Value::as_array) {
        probe.config_options = parse_claude_models(models);
        probe.model_config_options = claude_model_options(models);
    }
    if let Some(commands) = init.get("commands").and_then(Value::as_array) {
        probe.slash_commands = parse_claude_commands(commands);
    }
    if let Some(account) = init.get("account").filter(|account| account.is_object()) {
        probe.auth_state = AgentAuthState::Authenticated;
        probe.account = Some(account_from(
            string_field(account, "email"),
            string_field(account, "organization"),
            string_field(account, "subscriptionType"),
        ));
    }
}

/// Spawns Claude Code for an `initialize` handshake (models, effort levels, slash commands,
/// account), falling back to `claude auth status --json` for sign-in state, then stops it.
/// Stops early, still terminating the CLI, when `cancel` turns true. Failures are reported in
/// `AgentProbe::error`.
pub(crate) async fn probe_claude_until_cancelled(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    store: &CoreStore,
    cwd: &Path,
    cancel: watch::Receiver<bool>,
) -> AgentProbe {
    let mut login_args = agent.args.clone();
    login_args.extend(["auth".to_string(), "login".to_string()]);
    let mut probe = AgentProbe {
        agent_id: agent.id.clone(),
        probed_at_ms: now_epoch_ms(),
        agent_name: Some("Claude Code".to_string()),
        agent_version: None,
        config_options: Vec::new(),
        model_config_options: BTreeMap::new(),
        slash_commands: Vec::new(),
        auth_state: AgentAuthState::Unknown,
        account: None,
        auth_methods: vec![AgentAuthMethod {
            id: "claude-auth-login".to_string(),
            name: "Sign in with Claude".to_string(),
            description: Some("Runs `claude auth login`".to_string()),
            kind: AgentAuthMethodKind::Terminal,
            command: agent.command.clone(),
            args: login_args,
        }],
        can_logout: true,
        error: None,
        usage_limits: None,
    };

    let mut args: Vec<String> = PROBE_ARGS.iter().map(|arg| (*arg).to_string()).collect();
    args.extend(agent.args.iter().cloned());
    let mut process = match spawn_acp_process(&agent.command, &args, cwd, env, None, store).await {
        Ok(process) => process,
        Err(err) => {
            probe.error = Some(err);
            return probe;
        }
    };
    if let Some(ref stdin_tx) = process.stdin_tx {
        let init = json!({
            "type": "control_request",
            "request_id": INIT_REQUEST_ID,
            "request": { "subtype": "initialize" },
        });
        let _ = stdin_tx.send(init.to_string()).await;
    }
    let cancel_for_auth = cancel.clone();
    let outcome = tokio::select! {
        finished = tokio::time::timeout(
            PROBE_INIT_TIMEOUT,
            read_control_response(&mut process, INIT_REQUEST_ID, "initialize"),
        ) => {
            match finished {
                Ok(result) => result,
                Err(_) => Err(format!(
                    "Timed out after {}s waiting for Claude Code",
                    PROBE_INIT_TIMEOUT.as_secs()
                )),
            }
        }
        _ = wait_for_cancel(cancel.clone()) => Err("KingsCode is shutting down".to_string()),
    };
    if outcome.is_ok() {
        probe.usage_limits = Some(request_usage_limits(&mut process, cancel).await);
    }
    process.terminate(store).await;

    match outcome {
        Ok(init) => apply_initialize(&init, &mut probe),
        Err(err) => probe.error = Some(err),
    }
    if probe.account.is_none() && !*cancel_for_auth.borrow() {
        apply_auth_status(agent, env, cwd, &mut probe).await;
    }
    probe
}

/// Signs Claude Code out with `claude auth logout`.
pub(crate) async fn logout_claude_until_cancelled(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    cwd: &Path,
    cancel: watch::Receiver<bool>,
) -> Result<(), String> {
    tokio::select! {
        result = run_auth_command(agent, env, cwd, &["logout"]) => match result {
            Ok((_, _, true)) => Ok(()),
            Ok((stdout, stderr, false)) => {
                let detail = if stderr.trim().is_empty() { stdout } else { stderr };
                Err(format!("Claude Code sign-out failed: {}", detail.trim()))
            }
            Err(err) => Err(err),
        },
        _ = wait_for_cancel(cancel) => Err("KingsCode is shutting down".to_string()),
    }
}

/// Returns the parent tool call id when a Claude Code stream frame was produced by a subagent.
fn frame_parent_tool_use_id(frame: &Value) -> Option<&str> {
    frame
        .get("parent_tool_use_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

/// The background tasks in a `background_tasks_changed` frame (the CLI's full live set), each
/// with the tool call that started it when `task_started` named one. Ambient tasks (housekeeping
/// and live-update watchers) are left out, as the CLI asks of activity indicators.
fn parse_claude_background_tasks(
    frame: &Value,
    calls: &HashMap<String, String>,
) -> Vec<AgentBackgroundTask> {
    let Some(entries) = frame.get("tasks").and_then(Value::as_array) else {
        return Vec::new();
    };
    let text = |entry: &Value, key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    entries
        .iter()
        .filter(|entry| entry.get("ambient").and_then(Value::as_bool) != Some(true))
        .filter_map(|entry| {
            let Some(task_id) = text(entry, "task_id") else {
                return None;
            };
            Some(AgentBackgroundTask {
                task_type: match text(entry, "task_type") {
                    Some(task_type) => task_type,
                    None => "task".to_string(),
                },
                description: match text(entry, "description") {
                    Some(description) => description,
                    None => String::new(),
                },
                command: text(entry, "command"),
                parent_task_id: text(entry, "parent_task_id"),
                call_id: calls.get(&task_id).cloned(),
                task_id,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        AgentAuthState, AgentProbe, BTreeMap, CLAUDE_AUTO_COMPACT_WINDOW_ENV, ClaudeContextSplit,
        HashMap, TurnEnd, apply_ask_elicitation_response, ask_user_questions_to_schema,
        claude_auto_compact_threshold, claude_default_efforts, claude_model_options,
        claude_session_args, default_claude_effort, extract_ask_user_questions, is_auth_error,
        launch_effort, parse_claude_background_tasks, parse_claude_models, parse_context_split,
        parse_result_usage, resume_compaction_question, resume_compaction_schema,
        resume_return_result, thinking_configured_outside, usage_limits_from_response,
        with_anthropic_base_url_hint, with_fast_mode_settings,
    };
    use kingscode_protocol::AgentBackgroundTask;
    use kingscode_protocol::AgentUsageLimitsUnavailableReason;
    use serde_json::json;

    #[test]
    fn context_split_counts_used_categories_but_messages_as_instructions() {
        // Captured from Claude Code 2.1.337 (`get_context_usage`, `detail: summary`) before any
        // message, plus a `messages` row and an MCP tool row without `kind`.
        let response = json!({
            "categories": [
                { "id": "system_prompt", "name": "System prompt", "tokens": 2769, "kind": "used" },
                { "id": "system_tools", "name": "System tools", "tokens": 2844, "kind": "used" },
                { "id": "system_tools_deferred", "name": "System tools (deferred)", "tokens": 16388, "isDeferred": true, "kind": "deferred" },
                { "id": "skills", "name": "Skills", "tokens": 5585, "kind": "used" },
                { "id": "mcp_tools", "name": "MCP tools", "tokens": 400 },
                { "name": "Messages", "tokens": 1200 },
                { "id": "autocompact_buffer", "name": "Autocompact buffer", "tokens": 33000, "kind": "buffer" },
                { "id": "free_space", "name": "Free space", "tokens": 955802, "kind": "free" }
            ],
            "totalTokens": 12798,
            "maxTokens": 1000000
        });
        assert_eq!(
            parse_context_split(&response),
            Some(ClaudeContextSplit {
                instructions: 2769 + 2844 + 5585 + 400,
                reserved: 33_000,
            })
        );
        assert_eq!(parse_context_split(&json!({ "totalTokens": 5 })), None);
    }

    #[test]
    fn resume_compaction_question_matches_the_ui_wording() {
        assert_eq!(
            resume_compaction_question(134, 312_000),
            "This session is 2h 14m old and uses 312,000 tokens. Compact it before continuing?"
        );
        assert_eq!(
            resume_compaction_question(45, 1_234_567),
            "This session is 45m old and uses 1,234,567 tokens. Compact it before continuing?"
        );
        assert_eq!(
            resume_compaction_question(0, 999),
            "This session is 0m old and uses 999 tokens. Compact it before continuing?"
        );
    }

    #[test]
    fn resume_compaction_answers_map_to_dialog_results() {
        let question = resume_compaction_question(90, 250_000);
        let schema = resume_compaction_schema(&question);
        // Keyed by the question text so the UI can recognize the answer.
        assert!(
            schema
                .pointer("/properties")
                .is_some_and(|properties| { properties.get(&question).is_some() })
        );
        let answer = |label: &str| json!({ question.clone(): label });
        assert_eq!(
            resume_return_result(&question, Some(&answer("Compact and continue"))),
            "compact"
        );
        assert_eq!(
            resume_return_result(&question, Some(&answer("Don't ask again"))),
            "never"
        );
        assert_eq!(
            resume_return_result(&question, Some(&answer("Keep full history"))),
            "continue"
        );
        assert_eq!(resume_return_result(&question, None), "continue");
    }

    #[test]
    fn background_tasks_frame_lists_live_tasks_with_their_calls_and_skips_ambient_ones() {
        // Shape captured from Claude Code 2.1.332 (`claude -p --output-format stream-json`).
        let frame = json!({
            "type": "system",
            "subtype": "background_tasks_changed",
            "tasks": [
                {
                    "task_id": "bnh08klrp",
                    "run_id": "0mx6mqc9o-f519b67e",
                    "task_type": "local_bash",
                    "command": "sleep 8",
                    "description": "Sleep 8 seconds in background"
                },
                {
                    "task_id": "agent-1",
                    "task_type": "local_agent",
                    "subagent_type": "Explore",
                    "description": "Find the parser",
                    "parent_task_id": "agent-0"
                },
                { "task_id": "watch-1", "task_type": "monitor", "description": "x", "ambient": true },
                { "task_type": "local_bash", "description": "no id" }
            ],
            "session_id": "s"
        });
        let mut calls = HashMap::new();
        calls.insert("bnh08klrp".to_string(), "toolu_015s".to_string());

        assert_eq!(
            parse_claude_background_tasks(&frame, &calls),
            vec![
                AgentBackgroundTask {
                    task_id: "bnh08klrp".to_string(),
                    task_type: "local_bash".to_string(),
                    description: "Sleep 8 seconds in background".to_string(),
                    command: Some("sleep 8".to_string()),
                    parent_task_id: None,
                    call_id: Some("toolu_015s".to_string()),
                },
                AgentBackgroundTask {
                    task_id: "agent-1".to_string(),
                    task_type: "local_agent".to_string(),
                    description: "Find the parser".to_string(),
                    command: None,
                    parent_task_id: Some("agent-0".to_string()),
                    call_id: None,
                },
            ]
        );
        let emptied =
            json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": [] });
        assert!(parse_claude_background_tasks(&emptied, &calls).is_empty());
    }

    #[test]
    fn session_args_resume_fork_model_and_effort() {
        let args = claude_session_args(
            Some("sid-1"),
            true,
            Some("sonnet"),
            Some("high"),
            &[],
            false,
            false,
        );
        let tail: Vec<&str> = args.iter().skip(18).map(String::as_str).collect();
        assert_eq!(
            tail,
            vec![
                "--resume",
                "sid-1",
                "--fork-session",
                "--model",
                "sonnet",
                "--effort",
                "high"
            ]
        );
    }

    #[test]
    fn session_args_skip_fork_without_resume_and_default_model() {
        let args = claude_session_args(
            None,
            true,
            Some("default"),
            None,
            &["--x".to_string()],
            false,
            false,
        );
        assert!(!args.iter().any(|arg| arg == "--fork-session"));
        assert!(!args.iter().any(|arg| arg == "--model"));
        assert_eq!(args.last().map(String::as_str), Some("--x"));
        assert!(args.iter().any(|arg| arg == "--replay-user-messages"));
        let display = args
            .iter()
            .position(|arg| arg == "--thinking-display")
            .and_then(|index| args.get(index + 1));
        assert_eq!(display.map(String::as_str), Some("summarized"));
    }

    #[test]
    fn session_args_request_adaptive_thinking_with_summaries() {
        let thinking = |args: &[String]| {
            args.iter()
                .position(|arg| arg == "--thinking")
                .and_then(|index| args.get(index + 1))
                .cloned()
        };
        let args = claude_session_args(None, false, None, None, &[], false, false);
        assert_eq!(thinking(&args).as_deref(), Some("adaptive"));
        // No inline JSON settings on the command line.
        assert!(!args.iter().any(|arg| arg == "--settings"));

        // Extra args choosing their own mode keep it.
        let own = ["--thinking=enabled".to_string()];
        let args = claude_session_args(None, false, None, None, &own, false, false);
        assert_eq!(thinking(&args), None);

        // Summaries turned off: no thinking mode is added.
        let omitted = ["--thinking-display".to_string(), "omitted".to_string()];
        let args = claude_session_args(None, false, None, None, &omitted, false, false);
        assert_eq!(thinking(&args), None);

        // A thinking budget in the extra args, or thinking set in the environment or settings,
        // is left to the CLI.
        let budget = ["--max-thinking-tokens".to_string(), "0".to_string()];
        let args = claude_session_args(None, false, None, None, &budget, false, false);
        assert_eq!(thinking(&args), None);
        let args = claude_session_args(None, false, None, None, &[], false, true);
        assert_eq!(thinking(&args), None);
    }

    #[tokio::test]
    async fn thinking_set_outside_the_args_is_detected() {
        let home = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let repo = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let env: BTreeMap<String, String> = [(
            "HOME".to_string(),
            home.path().to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect();
        let write = |path: &std::path::Path, text: &str| {
            if let Some(parent) = path.parent()
                && let Err(err) = std::fs::create_dir_all(parent)
            {
                panic!("mkdir: {err}");
            }
            if let Err(err) = std::fs::write(path, text) {
                panic!("write: {err}");
            }
        };
        assert!(!thinking_configured_outside(&env, repo.path(), true).await);

        let mut with_budget = env.clone();
        with_budget.insert("MAX_THINKING_TOKENS".to_string(), "0".to_string());
        assert!(thinking_configured_outside(&with_budget, repo.path(), false).await);

        let user = home.path().join(".claude").join("settings.json");
        write(&user, r#"{ "alwaysThinkingEnabled": false }"#);
        assert!(thinking_configured_outside(&env, repo.path(), false).await);
        // Trusted repository settings override the user's.
        let local = repo.path().join(".claude").join("settings.local.json");
        write(&local, r#"{ "alwaysThinkingEnabled": true }"#);
        assert!(!thinking_configured_outside(&env, repo.path(), true).await);
        assert!(thinking_configured_outside(&env, repo.path(), false).await);

        write(&user, r#"{ "env": { "MAX_THINKING_TOKENS": "4000" } }"#);
        assert!(thinking_configured_outside(&env, repo.path(), false).await);
    }

    #[test]
    fn auth_failures_name_a_custom_anthropic_base_url_host() {
        let env: BTreeMap<String, String> = [(
            "ANTHROPIC_BASE_URL".to_string(),
            "https://proxy.example.com/v1?token=secret".to_string(),
        )]
        .into_iter()
        .collect();
        let failed = |auth_required| TurnEnd::Failed {
            message: "authentication_failed (HTTP 401)".to_string(),
            auth_required,
        };
        let message_of = |end: TurnEnd| match end {
            TurnEnd::Failed { message, .. } => message,
            _ => panic!("expected a failed turn"),
        };

        let hinted = message_of(with_anthropic_base_url_hint(failed(true), &env, None));
        assert!(hinted.starts_with("authentication_failed (HTTP 401)\n\n"));
        assert!(hinted.contains("proxy.example.com"));
        assert!(!hinted.contains("secret"));

        let unrelated = message_of(with_anthropic_base_url_hint(failed(false), &env, None));
        assert_eq!(unrelated, "authentication_failed (HTTP 401)");
        let no_override = message_of(with_anthropic_base_url_hint(
            failed(true),
            &BTreeMap::new(),
            None,
        ));
        assert_eq!(no_override, "authentication_failed (HTTP 401)");
    }

    #[test]
    fn auth_errors_include_expired_oauth_sessions() {
        assert!(is_auth_error(
            "Failed to authenticate: OAuth session expired and could not be refreshed"
        ));
        assert!(is_auth_error("authentication_failed (HTTP 401)"));
        assert!(is_auth_error("Not logged in · Please run /login"));
        assert!(!is_auth_error("Claude Code turn failed (error_max_turns)"));
    }

    #[test]
    fn session_args_load_only_user_settings_when_untrusted() {
        let args = claude_session_args(Some("sid-1"), false, None, None, &[], false, false);
        let position = args.iter().position(|arg| arg == "--setting-sources");
        let value = position.and_then(|index| args.get(index + 1));
        assert_eq!(value.map(String::as_str), Some("user"));
        assert_eq!(
            args.iter()
                .filter(|arg| *arg == "--setting-sources")
                .count(),
            1
        );
    }

    #[test]
    fn session_args_load_project_and_local_settings_when_trusted() {
        let args = claude_session_args(Some("sid-1"), false, None, None, &[], true, false);
        let position = args.iter().position(|arg| arg == "--setting-sources");
        let value = position.and_then(|index| args.get(index + 1));
        assert_eq!(value.map(String::as_str), Some("user,project,local"));
        assert_eq!(
            args.iter()
                .filter(|arg| *arg == "--setting-sources")
                .count(),
            1
        );
    }

    #[test]
    fn models_yield_model_and_effort_options() {
        let options = parse_claude_models(&[
            json!({ "value": "default", "displayName": "Default", "supportedEffortLevels": ["low", "high"] }),
            json!({ "value": "sonnet", "supportedEffortLevels": ["high", "max"] }),
        ]);
        let ids: Vec<&str> = options.iter().map(|option| option.id.as_str()).collect();
        assert_eq!(ids, vec!["model", "effort"]);
        let Some(effort) = options.get(1) else {
            panic!("expected an effort option");
        };
        let efforts: Vec<&str> = effort.choices.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(efforts, vec!["low", "high", "max"]);
    }

    #[test]
    fn unpicked_effort_takes_the_model_default() {
        // No model, or `default`: the account picks the model, so the table cannot say.
        assert_eq!(default_claude_effort(None), None);
        assert_eq!(default_claude_effort(Some("default")), None);
        assert_eq!(default_claude_effort(Some("sonnet[1m]")), Some("high"));
        // Vertex and Bedrock ids name the same models.
        assert_eq!(
            default_claude_effort(Some("claude-opus-5-5@20260101")),
            Some("medium")
        );
        assert_eq!(
            default_claude_effort(Some("us.anthropic.claude-sonnet-5-5-v1:0")),
            Some("high")
        );
        assert_eq!(default_claude_effort(Some("opus")), Some("medium"));
        assert_eq!(
            default_claude_effort(Some("claude-opus-5-5[1m]")),
            Some("medium")
        );
        assert_eq!(
            default_claude_effort(Some("claude-opus-5-5-20260101")),
            Some("medium")
        );
        assert_eq!(
            default_claude_effort(Some("claude-fable-5-2")),
            Some("medium")
        );
        assert_eq!(default_claude_effort(Some("haiku")), Some("medium"));
        assert_eq!(default_claude_effort(Some("sonnet")), Some("high"));
        assert_eq!(
            default_claude_effort(Some("claude-sonnet-5-5")),
            Some("high")
        );
        // `claude-opus-5` is its own model, not a prefix of `claude-opus-5-5`.
        assert_eq!(default_claude_effort(Some("claude-opus-5")), Some("high"));
        assert_eq!(
            default_claude_effort(Some("claude-opus-4-7")),
            Some("xhigh")
        );
        assert_eq!(
            default_claude_effort(Some("claude-haiku-4-5-20251001")),
            None
        );
        assert_eq!(default_claude_effort(Some("some-custom-model")), None);

        // A pick wins; an empty pick falls back to the default.
        let none = BTreeMap::new();
        assert_eq!(
            launch_effort(Some("opus"), Some("max"), &none).as_deref(),
            Some("max")
        );
        assert_eq!(
            launch_effort(Some("opus"), Some(" "), &none).as_deref(),
            Some("medium")
        );
        assert_eq!(launch_effort(Some("some-custom-model"), None, &none), None);
        assert_eq!(launch_effort(None, None, &none), None);

        // The probe knows what `default` resolves to and which levels a model offers.
        let probed: BTreeMap<String, Option<String>> = [
            ("default".to_string(), Some("high".to_string())),
            ("claude-opus-4-7".to_string(), None),
        ]
        .into_iter()
        .collect();
        assert_eq!(launch_effort(None, None, &probed).as_deref(), Some("high"));
        assert_eq!(
            launch_effort(Some("default"), None, &probed).as_deref(),
            Some("high")
        );
        assert_eq!(launch_effort(Some("claude-opus-4-7"), None, &probed), None);
        assert_eq!(
            launch_effort(Some("sonnet"), None, &probed).as_deref(),
            Some("high")
        );
    }

    #[test]
    fn each_model_marks_its_default_effort() {
        let options = claude_model_options(&[
            json!({ "value": "default", "resolvedModel": "claude-opus-5-5", "supportedEffortLevels": ["low", "medium", "high"] }),
            json!({ "value": "sonnet", "supportedEffortLevels": ["low", "medium", "high"] }),
            json!({ "value": "claude-opus-4-7", "supportedEffortLevels": ["low", "high"] }),
            json!({ "value": "claude-haiku-4-5-20251001" }),
        ]);
        let current = |model: &str| {
            options
                .get(model)
                .and_then(|options| options.first())
                .and_then(|option| option.current_value.clone())
        };
        assert_eq!(current("default").as_deref(), Some("medium"));
        assert_eq!(current("sonnet").as_deref(), Some("high"));
        // A default the model does not offer is not marked.
        assert_eq!(current("claude-opus-4-7"), None);
        assert!(options.contains_key("claude-opus-4-7"));
        assert!(!options.contains_key("claude-haiku-4-5-20251001"));

        // `default` takes the default of the model it resolves to.
        let sonnet_default = claude_model_options(&[json!({
            "value": "default", "resolvedModel": "claude-sonnet-5-5",
            "supportedEffortLevels": ["low", "medium", "high"] })]);
        assert_eq!(
            sonnet_default
                .get("default")
                .and_then(|options| options.first())
                .and_then(|option| option.current_value.as_deref()),
            Some("high")
        );

        // A session launches with what the probe marked, per model.
        let probe = AgentProbe {
            agent_id: "claude".to_string(),
            probed_at_ms: 0,
            agent_name: None,
            agent_version: None,
            config_options: Vec::new(),
            model_config_options: options,
            slash_commands: Vec::new(),
            auth_state: AgentAuthState::Unknown,
            account: None,
            auth_methods: Vec::new(),
            can_logout: false,
            error: None,
            usage_limits: None,
        };
        let defaults = claude_default_efforts(&probe);
        assert_eq!(defaults.get("default"), Some(&Some("medium".to_string())));
        assert_eq!(defaults.get("claude-opus-4-7"), Some(&None));
    }

    #[test]
    fn fast_mode_models_offer_a_speed_option_after_effort() {
        let options = claude_model_options(&[
            json!({ "value": "opus", "supportedEffortLevels": ["low", "high"], "supportsFastMode": true }),
            json!({ "value": "sonnet", "supportedEffortLevels": ["low", "high"], "supportsFastMode": false }),
        ]);
        let ids = |model: &str| -> Vec<String> {
            match options.get(model) {
                Some(options) => options.iter().map(|option| option.id.clone()).collect(),
                None => Vec::new(),
            }
        };
        assert_eq!(ids("opus"), vec!["effort", "serviceTier"]);
        assert_eq!(ids("sonnet"), vec!["effort"]);
        let Some(speed) = options.get("opus").and_then(|options| options.get(1)) else {
            panic!("opus has no speed option");
        };
        let choices: Vec<(&str, &str)> = speed
            .choices
            .iter()
            .map(|choice| (choice.value.as_str(), choice.name.as_str()))
            .collect();
        assert_eq!(choices, vec![("default", "Normal"), ("fast", "Fast")]);
        assert_eq!(speed.current_value.as_deref(), Some("default"));
    }

    #[test]
    fn fast_mode_opts_in_ahead_of_the_users_extra_args() {
        let extra = vec!["--settings".to_string(), "{}".to_string()];
        assert_eq!(with_fast_mode_settings(false, &extra), extra);
        assert_eq!(
            with_fast_mode_settings(true, &extra),
            vec!["--settings", r#"{"fastMode":true}"#, "--settings", "{}"]
        );
    }

    #[test]
    fn auto_compact_threshold_follows_the_window_env() {
        let env = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect()
        };
        let window = |value: &str| env(&[(CLAUDE_AUTO_COMPACT_WINDOW_ENV, value)]);
        assert_eq!(
            claude_auto_compact_threshold(&window("400000"), 1_000_000),
            Some(367_000)
        );
        // An unknown model window still reports the threshold.
        assert_eq!(
            claude_auto_compact_threshold(&window(" 150000 "), 0),
            Some(117_000)
        );
        assert_eq!(claude_auto_compact_threshold(&env(&[]), 1_000_000), None);
        // Claude caps the window at the model's, so it never applies there.
        assert_eq!(
            claude_auto_compact_threshold(&window("200000"), 200_000),
            None
        );
        for invalid in ["99999", "1000001", "abc", ""] {
            assert_eq!(
                claude_auto_compact_threshold(&window(invalid), 1_000_000),
                None
            );
        }
        let disabled = env(&[
            (CLAUDE_AUTO_COMPACT_WINDOW_ENV, "400000"),
            ("DISABLE_AUTO_COMPACT", "true"),
        ]);
        assert_eq!(claude_auto_compact_threshold(&disabled, 1_000_000), None);
    }

    #[test]
    fn usage_sums_cache_tokens_and_reads_context_window() {
        let usage = parse_result_usage(&json!({
            "usage": { "input_tokens": 10, "cache_read_input_tokens": 5, "cache_creation_input_tokens": 2 },
            "modelUsage": { "m": { "contextWindow": 200000 } },
            "total_cost_usd": 0.5
        }));
        assert_eq!(usage, Some((17, 200_000, Some(0.5))));
    }

    #[test]
    fn usage_response_maps_session_weekly_model_and_spend_windows() {
        let limits = usage_limits_from_response(
            &json!({
                "rate_limits_available": true,
                "rate_limits": {
                    "five_hour": { "utilization": 42.0, "resets_at": "2026-11-29T20:00:00Z" },
                    "seven_day": { "utilization": 130.0, "resets_at": null },
                    "model_scoped": [{ "display_name": "Opus 5", "utilization": 10.0 }],
                    "extra_usage": { "is_enabled": true, "monthly_limit": 0, "used_credits": 0 }
                }
            }),
            7,
        );
        let ids: Vec<&str> = limits
            .windows
            .iter()
            .map(|window| window.id.as_str())
            .collect();
        assert_eq!(ids, vec!["five_hour", "seven_day", "seven_day_opus_5"]);
        let Some(weekly) = limits.windows.get(1) else {
            panic!("expected a weekly window");
        };
        assert!((weekly.used_percent - 100.0).abs() < f64::EPSILON);
        assert!(limits.zero_spend_cap);

        let api_key = usage_limits_from_response(&json!({ "rate_limits_available": false }), 7);
        assert_eq!(
            api_key.unavailable,
            Some(AgentUsageLimitsUnavailableReason::Unsupported)
        );
    }

    #[test]
    fn ask_user_question_schema_and_response_folding() {
        let input = json!({
            "questions": [
                {
                    "question": "Which database should we use?",
                    "header": "Database",
                    "multiSelect": false,
                    "options": [
                        { "label": "Postgres", "description": "Relational DB" },
                        { "label": "SQLite", "description": "Embedded DB" }
                    ]
                },
                {
                    "question": "Which environments need setup?",
                    "header": "Targets",
                    "multiSelect": true,
                    "options": [
                        { "label": "Staging", "description": "Staging env" },
                        { "label": "Prod, EU", "description": "European prod" }
                    ]
                }
            ]
        });
        let Some(questions) = extract_ask_user_questions(&input) else {
            panic!("expected valid questions");
        };
        let (message, schema) = ask_user_questions_to_schema(&questions);
        assert_eq!(message, "Please answer the following questions.");
        assert_eq!(
            schema.pointer("/properties/question_0/oneOf/0/const"),
            Some(&json!("Postgres"))
        );
        assert_eq!(
            schema.pointer("/properties/question_1/items/anyOf/1/const"),
            Some(&json!("Prod, EU"))
        );
        assert_eq!(
            schema.pointer("/properties/question_0_custom/type"),
            Some(&json!("string"))
        );

        let updated = apply_ask_elicitation_response(
            &input,
            &questions,
            &json!({
                "question_0": "Postgres",
                "question_0_custom": "Use pooling",
                "question_1": ["Prod, EU"],
                "question_1_custom": "Local, too"
            }),
        );
        assert_eq!(
            updated.pointer("/answers/Which database should we use?"),
            Some(&json!("Postgres"))
        );
        assert_eq!(
            updated.pointer("/annotations/Which database should we use?/notes"),
            Some(&json!("Use pooling"))
        );
        assert_eq!(
            updated.pointer("/answers/Which environments need setup?"),
            Some(&json!("\"Prod, EU\", \"Local, too\""))
        );

        let custom_only = apply_ask_elicitation_response(
            &input,
            &questions,
            &json!({ "question_0_custom": "DuckDB" }),
        );
        assert_eq!(
            custom_only.pointer("/answers/Which database should we use?"),
            Some(&json!("DuckDB"))
        );
    }
}
