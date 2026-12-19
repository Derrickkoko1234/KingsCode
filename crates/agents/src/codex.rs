//! Native Codex driver: `codex app-server`, Codex's own JSON-RPC protocol over stdio.
//!
//! One process per thread. The actor opens (or resumes) a Codex thread, starts a Codex turn per
//! KingsCode turn, and turns the server's item notifications into the timeline's durable events.
//! Approvals go through KingsCode's approval rules and cards; questions from Codex's
//! `request_user_input` tool become user-input cards. Input sent while a turn runs is steered
//! into it with `turn/steer` instead of waiting in the queue.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kingscode_core::CoreStore;
use kingscode_core::rules::{RuleVerdict, permission_subject, rule_candidate};
use kingscode_protocol::{
    AcpAgentConfig, AgentAccount, AgentAuthMethod, AgentAuthMethodKind, AgentAuthState,
    AgentConfigChoice, AgentConfigOption, AgentConfigValue, AgentProbe, ApprovalDecision,
    ApprovalStatus, AttachmentRef, ContextBreakdown, DurableEvent, EphemeralDelta, InteractionMode,
    PlanEntry, ProviderRetryStatus, SECRET_SCHEMA_MARKER, ThreadStatus, TurnFailureClass,
    TurnStatus, UserInputAction, UserInputStatus,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::acp::{
    RunningProcess, SecretReplyError, SessionCommand, TurnEndedHook, TurnOutcome,
    format_prompt_with_attachments, now_epoch_ms, spawn_acp_process,
};
use crate::mcp_access::{MCP_SERVER_NAME, McpGrant, McpSessionProvider, lease_for_native};
use crate::probe::{SPEED_CONFIG_ID, STANDARD_SPEED, speed_option, wait_for_cancel};
use crate::tool_output::{StreamedOutput, truncate_middle};
use crate::usage_limit::acp_error_usage_limit;
use crate::{TurnCheckpointHook, record_post_checkpoint};

/// How long an interrupted turn may take to report itself before the process is stopped.
const INTERRUPT_GRACE: Duration = Duration::from_secs(5);
/// Tool output kept on a finished tool call in the timeline.
const MAX_TOOL_OUTPUT_BYTES: usize = 64 * 1024;
/// Images up to this size go to Codex as local image inputs; larger ones are listed as files.
const MAX_INLINE_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
/// How long a probe waits for each app-server answer.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a one-shot generation (such as a commit message) may run.
const TEXT_GENERATION_TIMEOUT: Duration = Duration::from_secs(180);
/// The reasoning effort one-shot generations run at when none is chosen.
const TEXT_GENERATION_DEFAULT_EFFORT: &str = "low";
/// JSON-RPC "method not found".
const METHOD_NOT_FOUND: i64 = -32601;

/// Whether `command` launches the Codex CLI itself (`codex`, not the `codex-acp` adapter), which
/// KingsCode drives through `codex app-server`.
pub fn is_codex_cli_command(command: &str) -> bool {
    let program = command.trim();
    let base = match program.rsplit(['/', '\\']).next() {
        Some(base) => base,
        None => program,
    };
    base.eq_ignore_ascii_case("codex")
        || base.eq_ignore_ascii_case("codex.exe")
        || base.eq_ignore_ascii_case("codex.cmd")
        || base.eq_ignore_ascii_case("codex.bat")
}

/// Arguments for `codex app-server`: the subcommand, then the agent's own launch arguments
/// (such as `-c key=value` overrides).
pub fn app_server_args(extra_args: &[String]) -> Vec<String> {
    let mut args = vec!["app-server".to_string()];
    args.extend(extra_args.iter().cloned());
    args
}

/// `initialize` params: who is connecting. The driver uses experimental fields
/// (`collaborationMode`, `runtimeWorkspaceRoots`) and the `request_user_input` questions, which
/// the app-server rejects or withholds unless the client opts into the experimental API.
fn initialize_params() -> Value {
    json!({
        "clientInfo": { "name": "kingscode", "title": "KingsCode", "version": env!("CARGO_PKG_VERSION") },
        "capabilities": { "experimentalApi": true },
    })
}

/// Whether a `thread/resume` error means the Codex thread cannot be resumed at all (its
/// rollout is gone, or the stored id is not a Codex thread id), so starting a new thread is
/// the only way on. Other errors fail the turn and leave the stored thread for the next one.
fn is_unresumable_thread_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("no rollout found")
        || lower.contains("invalid session id")
        || lower.contains("thread not found")
}

/// Prepended to the first prompt of a thread that had to start over, so the model knows the
/// conversation before it is not in its context.
const FRESH_THREAD_NOTE: &str = "[System note: The previous Codex conversation for this thread \
could not be resumed, so this is a new conversation. Earlier messages in this thread are not in \
your context; ask the user if you need them.]";

/// `(attempt, max_attempts)` from a Codex retry message such as `Reconnecting... 2/5`.
fn retry_progress(message: &str) -> Option<(u32, Option<u32>)> {
    message.split_whitespace().find_map(|word| {
        let word = word.trim_matches(|c: char| !c.is_ascii_digit() && c != '/');
        let Some((attempt, max)) = word.split_once('/') else {
            return None;
        };
        match attempt.parse::<u32>() {
            Ok(attempt) => Some((attempt, max.parse::<u32>().ok())),
            Err(_) => None,
        }
    })
}

/// Config overrides that give a thread KingsCode's MCP server. The bearer token goes in the
/// request body, never on a command line.
fn mcp_config(grant: &McpGrant) -> Value {
    json!({
        "mcp_servers": {
            MCP_SERVER_NAME: {
                "url": grant.url,
                "http_headers": { "Authorization": format!("Bearer {}", grant.token) },
            }
        }
    })
}

/// The reasoning effort a turn asks for, under any of the names providers give it.
fn requested_effort(config_values: &[AgentConfigValue]) -> Option<String> {
    config_values
        .iter()
        .find(|value| crate::probe::is_effort_config_id(&value.config_id))
        .map(|value| value.value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// The `serviceTier` a turn sends when the user picked a speed: the tier id, or `null` for
/// Normal, which clears a tier an earlier turn set (Codex keeps a turn's tier for later turns).
/// `None` when no speed was picked, so Codex keeps its current tier.
fn requested_service_tier(config_values: &[AgentConfigValue]) -> Option<Value> {
    let picked = config_values
        .iter()
        .find(|value| value.config_id == SPEED_CONFIG_ID)
        .map(|value| value.value.trim());
    match picked {
        Some(tier) if !tier.is_empty() && tier != STANDARD_SPEED => Some(json!(tier)),
        Some(_) => Some(Value::Null),
        None => None,
    }
}

/// A model id to send, or `None` for "the account's default".
fn requested_model(model: Option<&str>) -> Option<String> {
    model
        .map(str::trim)
        .filter(|model| !model.is_empty() && *model != "default")
        .map(str::to_string)
}

/// Sets `key` on a JSON object (a no-op on anything else).
fn set_field(target: &mut Value, key: &str, value: Value) {
    if let Some(object) = target.as_object_mut() {
        object.insert(key.to_string(), value);
    }
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    str_field(value, key)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// `UserInput` items for a prompt: the text (listing non-image attachments) and local images.
fn turn_input(text: &str, attachments: &[AttachmentRef]) -> Value {
    let mut images = Vec::new();
    let mut listed = Vec::new();
    for attachment in attachments {
        let mime = attachment.mime_type.trim().to_ascii_lowercase();
        let is_image = matches!(
            mime.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        );
        match (&attachment.path, is_image) {
            (Some(path), true) if attachment.size_bytes <= MAX_INLINE_IMAGE_BYTES => {
                images.push(json!({ "type": "localImage", "path": path }));
            }
            _ => listed.push(attachment.clone()),
        }
    }
    let mut input = vec![json!({
        "type": "text",
        "text": format_prompt_with_attachments(text, &listed),
        "text_elements": [],
    })];
    input.extend(images);
    Value::Array(input)
}

/// The paths a `fileChange` item touches.
fn change_paths(changes: &Value) -> Vec<String> {
    match changes.as_array() {
        Some(items) => items
            .iter()
            .filter_map(|change| string_field(change, "path"))
            .collect(),
        None => Vec::new(),
    }
}

/// The diffs of a `fileChange` item, one block per file.
fn change_diffs(changes: &Value) -> String {
    let Some(items) = changes.as_array() else {
        return String::new();
    };
    let mut out = String::new();
    for change in items {
        let path = match str_field(change, "path") {
            Some(path) => path,
            None => "",
        };
        let diff = match str_field(change, "diff") {
            Some(diff) => diff,
            None => "",
        };
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("--- {path}\n{diff}"));
    }
    out
}

/// Text content of an MCP tool result.
fn mcp_result_text(item: &Value) -> Option<String> {
    if let Some(message) = item.pointer("/error/message").and_then(Value::as_str) {
        return Some(message.to_string());
    }
    let Some(content) = item.pointer("/result/content").and_then(Value::as_array) else {
        return None;
    };
    let text: Vec<&str> = content
        .iter()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect();
    if text.is_empty() {
        None
    } else {
        Some(text.join("\n"))
    }
}

/// A timeline tool call for a Codex item that runs a tool: `(title, tool kind, raw input)`.
fn tool_call_for(item: &Value) -> Option<(String, &'static str, Value)> {
    let Some(kind) = str_field(item, "type") else {
        return None;
    };
    match kind {
        "commandExecution" => {
            let command = match str_field(item, "command") {
                Some(command) => command.to_string(),
                None => String::new(),
            };
            Some((
                command.clone(),
                "execute",
                json!({ "command": command, "cwd": item.get("cwd") }),
            ))
        }
        "fileChange" => {
            let changes = match item.get("changes") {
                Some(changes) => changes.clone(),
                None => json!([]),
            };
            let paths = change_paths(&changes);
            let title = if paths.is_empty() {
                "Edit files".to_string()
            } else {
                format!("Edit {}", paths.join(", "))
            };
            Some((title, "edit", json!({ "changes": changes })))
        }
        "mcpToolCall" => {
            let server = match str_field(item, "server") {
                Some(server) => server,
                None => "mcp",
            };
            let tool = match str_field(item, "tool") {
                Some(tool) => tool,
                None => "tool",
            };
            let arguments = match item.get("arguments") {
                Some(arguments) => arguments.clone(),
                None => Value::Null,
            };
            Some((format!("mcp__{server}__{tool}"), "other", arguments))
        }
        "dynamicToolCall" => {
            let tool = match str_field(item, "tool") {
                Some(tool) => tool.to_string(),
                None => "tool".to_string(),
            };
            let arguments = match item.get("arguments") {
                Some(arguments) => arguments.clone(),
                None => Value::Null,
            };
            Some((tool, "other", arguments))
        }
        "webSearch" => {
            let query = match str_field(item, "query") {
                Some(query) => query,
                None => "",
            };
            Some((
                format!("Search the web: {query}"),
                "fetch",
                json!({ "query": query }),
            ))
        }
        "imageView" => {
            let path = match str_field(item, "path") {
                Some(path) => path,
                None => "",
            };
            Some((format!("View {path}"), "read", json!({ "path": path })))
        }
        _ => None,
    }
}

/// `(status, output)` of a finished tool item.
/// `streamed_output` is the command output streamed by `outputDelta`, already capped the way
/// `truncate_middle` caps a finished output.
fn tool_result_for(
    item: &Value,
    streamed_output: Option<StreamedOutput>,
) -> (String, Option<String>) {
    let status = match str_field(item, "status") {
        Some("failed") | Some("declined") => "failed",
        _ => "completed",
    };
    let cap = |text: String| truncate_middle(text, MAX_TOOL_OUTPUT_BYTES);
    let output = match str_field(item, "type") {
        Some("commandExecution") => match str_field(item, "aggregatedOutput").map(str::to_string) {
            Some(output) => Some(cap(output)),
            // Already cut exactly as `truncate_middle` cuts the whole output.
            None => streamed_output.map(StreamedOutput::finish),
        },
        Some("fileChange") => item.get("changes").map(change_diffs).map(cap),
        Some("mcpToolCall") => mcp_result_text(item).map(cap),
        _ => None,
    };
    let output = output.filter(|text| !text.is_empty());
    (status.to_string(), output)
}

/// Codex plan step status as the timeline names it.
fn plan_status(status: Option<&str>) -> &'static str {
    match status {
        Some("completed") => "completed",
        Some("inProgress") => "in_progress",
        _ => "pending",
    }
}

/// A JSON schema form for Codex's `request_user_input` questions, one field per question,
/// shaped like the forms other providers' questions use (`oneOf` choices with titles).
fn questions_schema(questions: &[Value]) -> Value {
    let single = questions.len() == 1;
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for question in questions {
        let Some(id) = string_field(question, "id") else {
            continue;
        };
        let mut field = serde_json::Map::new();
        field.insert("type".to_string(), json!("string"));
        if let Some(header) = string_field(question, "header") {
            field.insert("title".to_string(), json!(header));
        }
        if !single && let Some(text) = string_field(question, "question") {
            field.insert("description".to_string(), json!(text));
        }
        let choices: Vec<Value> = match question.get("options").and_then(Value::as_array) {
            Some(options) => options
                .iter()
                .filter_map(|option| {
                    let Some(label) = string_field(option, "label") else {
                        return None;
                    };
                    let mut choice = serde_json::Map::new();
                    choice.insert("const".to_string(), json!(label));
                    choice.insert("title".to_string(), json!(label));
                    if let Some(description) = string_field(option, "description") {
                        choice.insert("description".to_string(), json!(description));
                    }
                    Some(Value::Object(choice))
                })
                .collect(),
            None => Vec::new(),
        };
        if !choices.is_empty() {
            field.insert("oneOf".to_string(), Value::Array(choices));
        }
        properties.insert(id.clone(), Value::Object(field));
        required.push(id);
    }
    json!({ "type": "object", "properties": properties, "required": required })
}

/// Whether Codex marked a question's answer as secret.
fn is_secret_question(question: &Value) -> bool {
    question.get("isSecret").and_then(Value::as_bool) == Some(true)
}

/// Longest label for a private input shown by the app.
const MAX_SECRET_LABEL_CHARS: usize = 100;
const MAX_SECRET_REASON_CHARS: usize = 1_000;
const MAX_SECRET_PLACEHOLDER_CHARS: usize = 200;
const MAX_SECRET_FIELD_NAME_CHARS: usize = 64;
/// Longest value one card input accepts.
const MAX_SECRET_CHARS: usize = 16_384;

/// One input of a secret card and the Codex question it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SecretCardField {
    name: String,
    question_id: String,
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// A secret card for questions some of which Codex marked secret: one input per question
/// (masked when secret), and the mapping from inputs back to question ids. Every question goes
/// on the card so no answer of the request is stored.
fn secret_card(questions: &[Value]) -> (Value, Vec<SecretCardField>) {
    let mut fields = Vec::new();
    let mut card_fields = Vec::new();
    for question in questions {
        let Some(question_id) = string_field(question, "id") else {
            continue;
        };
        // Field names are letters, digits, `_` and `-`, unique within the card.
        let mut name: String = question_id
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                    ch
                } else {
                    '_'
                }
            })
            .take(MAX_SECRET_FIELD_NAME_CHARS)
            .collect();
        if name.is_empty()
            || fields
                .iter()
                .any(|field: &SecretCardField| field.name == name)
        {
            name = format!("q{}", fields.len() + 1);
        }
        let label =
            match string_field(question, "header").or_else(|| string_field(question, "question")) {
                Some(label) => label,
                None => question_id.clone(),
            };
        let mut entry = serde_json::Map::new();
        entry.insert("name".to_string(), json!(name));
        entry.insert(
            "label".to_string(),
            json!(truncate_chars(&label, MAX_SECRET_LABEL_CHARS)),
        );
        let options: Vec<String> = match question.get("options").and_then(Value::as_array) {
            Some(options) => options
                .iter()
                .filter_map(|option| string_field(option, "label"))
                .collect(),
            None => Vec::new(),
        };
        if !options.is_empty() {
            entry.insert(
                "placeholder".to_string(),
                json!(truncate_chars(
                    &options.join(" / "),
                    MAX_SECRET_PLACEHOLDER_CHARS
                )),
            );
        }
        entry.insert("secret".to_string(), json!(is_secret_question(question)));
        card_fields.push(Value::Object(entry));
        fields.push(SecretCardField { name, question_id });
    }
    let texts: Vec<String> = questions
        .iter()
        .filter_map(|question| string_field(question, "question"))
        .collect();
    let label = match questions {
        [only] => match string_field(only, "header") {
            Some(header) => header,
            None => "Codex needs a value".to_string(),
        },
        _ => "Codex needs some values".to_string(),
    };
    let reason = if texts.is_empty() {
        "Codex asked for this to continue.".to_string()
    } else {
        texts.join("\n")
    };
    let card = json!({
        "label": truncate_chars(&label, MAX_SECRET_LABEL_CHARS),
        "reason": truncate_chars(&reason, MAX_SECRET_REASON_CHARS),
        // The values go to the agent that asked, not to a file.
        "delivery": "agent",
        "fields": card_fields,
    });
    let mut schema = serde_json::Map::new();
    schema.insert("type".to_string(), json!("object"));
    schema.insert("properties".to_string(), json!({}));
    schema.insert(SECRET_SCHEMA_MARKER.to_string(), card);
    (Value::Object(schema), fields)
}

/// The `request_user_input` reply for a secret card's values, after checking they fill exactly
/// the card's inputs.
fn secret_answers(
    fields: &[SecretCardField],
    values: &HashMap<String, String>,
) -> Result<Value, String> {
    if values.len() != fields.len() || fields.iter().any(|field| !values.contains_key(&field.name))
    {
        return Err("The answer does not match the requested inputs".to_string());
    }
    let mut answers = serde_json::Map::new();
    for field in fields {
        let Some(value) = values.get(&field.name) else {
            return Err("The answer does not match the requested inputs".to_string());
        };
        if value.trim().is_empty() {
            return Err("A value is empty".to_string());
        }
        if value.chars().count() > MAX_SECRET_CHARS {
            return Err("A value is too long".to_string());
        }
        answers.insert(field.question_id.clone(), json!({ "answers": [value] }));
    }
    Ok(json!({ "answers": answers }))
}

/// The `request_user_input` reply for the form's answers.
fn questions_answers(question_ids: &[String], content: Option<&Value>) -> Value {
    let mut answers = serde_json::Map::new();
    for id in question_ids {
        let answer =
            content
                .and_then(|content| content.get(id))
                .map(|value| match value.as_str() {
                    Some(text) => text.to_string(),
                    None => value.to_string(),
                });
        if let Some(answer) = answer {
            answers.insert(id.clone(), json!({ "answers": [answer] }));
        }
    }
    json!({ "answers": answers })
}

/// Configuration for spawning `codex app-server` for a thread.
#[derive(Debug, Clone)]
pub struct CodexLaunchConfig {
    pub thread_id: String,
    pub provider_agent_id: String,
    /// The Codex thread to resume, if the KingsCode thread already has one.
    pub existing_session_id: Option<String>,
    /// The thread's stored model. Passed to `thread/start` and `thread/resume` when a turn does
    /// not name a model itself, so Codex resumes directly on the recorded model.
    pub model: Option<String>,
    pub cwd: PathBuf,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Extra folders the thread may read and write (a project's tracked folders).
    pub extra_roots: Vec<PathBuf>,
}

/// Spawns a session actor that drives `codex app-server` for one thread.
pub fn spawn_codex_session_actor(
    config: CodexLaunchConfig,
    store: CoreStore,
    active_turns: Arc<AtomicUsize>,
    active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    turn_ended_hook: Option<TurnEndedHook>,
    checkpoint_hook: Option<Arc<dyn TurnCheckpointHook>>,
    mcp_provider: Option<Arc<dyn McpSessionProvider>>,
) -> mpsc::Sender<SessionCommand> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<SessionCommand>(64);
    tokio::spawn(async move {
        let desired_model = requested_model(config.model.as_deref());
        let actor = CodexActor {
            codex_thread_id: config.existing_session_id.clone(),
            config,
            store,
            active_turns,
            active_turns_hook,
            turn_ended_hook,
            checkpoint_hook,
            mcp_provider,
            process: None,
            thread_ready: false,
            next_rpc_id: 0,
            outgoing: HashMap::new(),
            pending_prompt: None,
            turn: None,
            pending_approvals: HashMap::new(),
            pending_inputs: HashMap::new(),
            interrupt_deadline: None,
            desired_model,
            thread_model: None,
            thread_effort: None,
            plan_mode_active: false,
            mode_known: false,
            fresh_thread_note: false,
            file_changes: HashMap::new(),
            context_instructions: None,
            context_instructions_looked_up: false,
        };
        actor.run(cmd_rx).await;
    });
    cmd_tx
}

/// What an outgoing request was for, so its answer is handled in context.
enum Outgoing {
    Initialize,
    ThreadOpen {
        resumed: bool,
    },
    TurnStart {
        /// Plan mode the turn asked for with `collaborationMode`, if it set one.
        plan_mode: Option<bool>,
        /// The effort the turn asked for, which Codex keeps for later turns.
        effort: Option<String>,
    },
    TurnSteer {
        turn_id: String,
        user_message: Box<DurableEvent>,
        reply: oneshot::Sender<bool>,
    },
    Interrupt,
}

/// A prompt waiting for the Codex thread to be ready.
struct PendingPrompt {
    text: String,
    attachments: Vec<AttachmentRef>,
    model: Option<String>,
    config_values: Vec<AgentConfigValue>,
    interaction_mode: InteractionMode,
}

/// Streamed text or reasoning for one Codex item.
struct OpenBuffer {
    item_id: String,
    message_id: String,
    text: String,
    offset: u64,
}

struct TurnState {
    turn_id: String,
    pre_commit_sha: Option<String>,
    interaction_mode: InteractionMode,
    codex_turn_id: Option<String>,
    interrupt_requested: bool,
    message: Option<OpenBuffer>,
    thinking: Option<OpenBuffer>,
    content_index: u32,
    tool_calls: HashMap<String, String>,
    /// Command output streamed so far, capped while it streams (see `StreamedOutput`).
    tool_output: HashMap<String, StreamedOutput>,
    proposed_plan: bool,
    last_message: Option<String>,
    error: Option<(String, Option<Value>)>,
    context_used: Option<i64>,
    context_size: Option<i64>,
    /// Codex is retrying the model request: `(attempt, max attempts, message)`.
    retry: Option<(u32, Option<u32>, String)>,
    /// A rough token count of the prompt that started the turn (four characters a token).
    prompt_tokens: u64,
}

impl TurnState {
    fn new(
        turn_id: String,
        pre_commit_sha: Option<String>,
        interaction_mode: InteractionMode,
    ) -> Self {
        Self {
            turn_id,
            pre_commit_sha,
            interaction_mode,
            codex_turn_id: None,
            interrupt_requested: false,
            message: None,
            thinking: None,
            content_index: 0,
            tool_calls: HashMap::new(),
            tool_output: HashMap::new(),
            proposed_plan: false,
            last_message: None,
            error: None,
            context_used: None,
            context_size: None,
            retry: None,
            prompt_tokens: 0,
        }
    }
}

/// What a pending approval answers.
enum ApprovalKind {
    Command,
    FileChange,
    /// An MCP tool call Codex asks about through an MCP elicitation.
    McpTool,
    /// Extra sandbox permissions from Codex's `request_permissions` tool.
    Permissions {
        /// The profile asked for, granted back as is when approved.
        requested: Value,
    },
}

impl ApprovalKind {
    /// The reply that approves (or declines) the request.
    fn reply(&self, approved: bool) -> Value {
        match self {
            Self::Command | Self::FileChange => {
                json!({ "decision": if approved { "accept" } else { "decline" } })
            }
            Self::McpTool => json!({ "action": if approved { "accept" } else { "decline" } }),
            Self::Permissions { requested } => {
                if approved {
                    json!({ "permissions": requested, "scope": "turn" })
                } else {
                    json!({ "permissions": {}, "scope": "turn" })
                }
            }
        }
    }

    /// The reply for a request dropped because its turn ended or was interrupted.
    fn cancel_reply(&self) -> Value {
        match self {
            Self::Command | Self::FileChange => json!({ "decision": "cancel" }),
            Self::McpTool => json!({ "action": "cancel" }),
            Self::Permissions { .. } => json!({ "permissions": {}, "scope": "turn" }),
        }
    }
}

/// Whether an MCP elicitation is Codex asking to approve an MCP tool call.
fn is_mcp_tool_approval(params: &Value) -> bool {
    params
        .pointer("/_meta/codex_approval_kind")
        .and_then(Value::as_str)
        == Some("mcp_tool_call")
}

struct PendingApprovalEntry {
    jsonrpc_id: Value,
    turn_id: Option<String>,
    kind: ApprovalKind,
}

struct PendingInputEntry {
    jsonrpc_id: Value,
    turn_id: Option<String>,
    question_ids: Vec<String>,
    /// The card's inputs when the request is a secret card, answered through
    /// [`SessionCommand::RespondSecret`] so its values are never stored.
    secret_card: Option<Vec<SecretCardField>>,
}

/// How a turn ended, from Codex's `turn/completed` or a local failure.
enum TurnEnd {
    Completed,
    Interrupted(String),
    Failed {
        message: String,
        usage_limit_reset_at_ms: Option<i64>,
        is_usage_limit: bool,
    },
}

struct CodexActor {
    config: CodexLaunchConfig,
    store: CoreStore,
    active_turns: Arc<AtomicUsize>,
    active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    turn_ended_hook: Option<TurnEndedHook>,
    checkpoint_hook: Option<Arc<dyn TurnCheckpointHook>>,
    mcp_provider: Option<Arc<dyn McpSessionProvider>>,
    process: Option<RunningProcess>,
    /// The Codex thread is open on the running process.
    thread_ready: bool,
    /// The Codex thread id, persisted as the KingsCode thread's provider session.
    codex_thread_id: Option<String>,
    next_rpc_id: u64,
    outgoing: HashMap<String, Outgoing>,
    pending_prompt: Option<PendingPrompt>,
    turn: Option<TurnState>,
    pending_approvals: HashMap<String, PendingApprovalEntry>,
    pending_inputs: HashMap<String, PendingInputEntry>,
    interrupt_deadline: Option<Instant>,
    /// The model explicitly chosen for this thread, sent on `thread/start` and `thread/resume`
    /// even when a turn omits `model` (as after idle eviction or restart).
    desired_model: Option<String>,
    /// The model the thread runs, from `thread/start|resume`; plan mode names it.
    thread_model: Option<String>,
    /// The effort the thread runs at, from `thread/start|resume` or the last turn that set one.
    /// A collaboration mode replaces the thread's effort, so it carries this one along.
    thread_effort: Option<String>,
    /// Plan mode was switched on with `collaborationMode` and is still in effect.
    plan_mode_active: bool,
    /// Whether the thread's collaboration mode is known: a new thread starts in the default
    /// mode, but a resumed one may still be in plan mode from an earlier process.
    mode_known: bool,
    /// The thread had to start over, so its next prompt says so.
    fresh_thread_note: bool,
    /// Changes of `fileChange` items seen so far, by item id, for their approval requests.
    file_changes: HashMap<String, Value>,
    /// Estimated tokens of Codex's instructions and tools: the thread's first request less its
    /// prompt, or the last estimate stored for a resumed thread.
    context_instructions: Option<u64>,
    /// Whether the stored estimate was looked up already.
    context_instructions_looked_up: bool,
}

impl CodexActor {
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
        let Some(ref process) = self.process else {
            return Err("Codex app-server is not running".to_string());
        };
        let Some(ref stdin) = process.stdin_tx else {
            return Err("Codex app-server stdin is closed".to_string());
        };
        let line = match serde_json::to_string(value) {
            Ok(line) => line,
            Err(err) => return Err(format!("serialize JSON-RPC frame: {err}")),
        };
        match stdin.send(line).await {
            Ok(()) => Ok(()),
            Err(_) => Err("Codex app-server stdin writer closed".to_string()),
        }
    }

    async fn send_request(
        &mut self,
        method: &str,
        params: Value,
        kind: Outgoing,
    ) -> Result<(), String> {
        self.next_rpc_id += 1;
        let id = format!("kc-{}", self.next_rpc_id);
        self.outgoing.insert(id.clone(), kind);
        let sent = self
            .send_json(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        if sent.is_err() {
            self.outgoing.remove(&id);
        }
        sent
    }

    async fn reply(&self, id: Value, result: Value) {
        if let Err(err) = self
            .send_json(&json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            .await
        {
            debug!(error = %err, "failed to answer a Codex request");
        }
    }

    async fn reply_error(&self, id: Value, code: i64, message: String) {
        if let Err(err) = self
            .send_json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": message },
            }))
            .await
        {
            debug!(error = %err, "failed to answer a Codex request");
        }
    }

    // ----- text and reasoning buffers ---------------------------------------------------

    async fn flush_message(&self, turn: &mut TurnState) {
        let Some(buffer) = turn.message.take() else {
            return;
        };
        if buffer.text.is_empty() {
            return;
        }
        if !buffer.text.trim().is_empty() {
            turn.last_message = Some(buffer.text.clone());
        }
        let index = turn.content_index;
        turn.content_index += 1;
        self.append_event(
            Some(&turn.turn_id),
            DurableEvent::MessageCompleted {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn.turn_id.clone(),
                message_id: buffer.message_id,
                content_index: index,
                text: buffer.text,
            },
        )
        .await;
    }

    async fn flush_thinking(&self, turn: &mut TurnState) {
        let Some(buffer) = turn.thinking.take() else {
            return;
        };
        if buffer.text.trim().is_empty() {
            return;
        }
        let index = turn.content_index;
        turn.content_index += 1;
        self.append_event(
            Some(&turn.turn_id),
            DurableEvent::ThinkingCompleted {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn.turn_id.clone(),
                message_id: buffer.message_id,
                content_index: index,
                text: buffer.text,
            },
        )
        .await;
    }

    async fn flush_buffers(&self, turn: &mut TurnState) {
        self.flush_thinking(turn).await;
        self.flush_message(turn).await;
    }

    /// Appends a streamed chunk for `item_id`, closing the open buffer of the other kind (and
    /// one for a different item) first so the timeline keeps Codex's order.
    async fn push_delta(&self, turn: &mut TurnState, item_id: &str, chunk: &str, thinking: bool) {
        if chunk.is_empty() {
            return;
        }
        if thinking {
            self.flush_message(turn).await;
            if turn
                .thinking
                .as_ref()
                .is_some_and(|buffer| buffer.item_id != item_id)
            {
                self.flush_thinking(turn).await;
            }
        } else {
            self.flush_thinking(turn).await;
            if turn
                .message
                .as_ref()
                .is_some_and(|buffer| buffer.item_id != item_id)
            {
                self.flush_message(turn).await;
            }
        }
        let slot = if thinking {
            &mut turn.thinking
        } else {
            &mut turn.message
        };
        let buffer = slot.get_or_insert_with(|| OpenBuffer {
            item_id: item_id.to_string(),
            message_id: Uuid::new_v4().to_string(),
            text: String::new(),
            offset: 0,
        });
        let offset = buffer.offset;
        buffer.text.push_str(chunk);
        buffer.offset += chunk.len() as u64;
        let message_id = buffer.message_id.clone();
        let delta = if thinking {
            EphemeralDelta::ThinkingDelta {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn.turn_id.clone(),
                message_id,
                content_index: turn.content_index,
                offset,
                text: chunk.to_string(),
            }
        } else {
            EphemeralDelta::TextDelta {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn.turn_id.clone(),
                message_id,
                content_index: turn.content_index,
                offset,
                text: chunk.to_string(),
            }
        };
        self.store
            .publish_ephemeral_delta(&self.config.thread_id, delta);
    }

    // ----- turn lifecycle ---------------------------------------------------------------

    async fn emit_retry(
        &self,
        turn: &TurnState,
        status: ProviderRetryStatus,
        message: String,
        attempt: u32,
        max_attempts: Option<u32>,
    ) {
        self.append_event(
            Some(&turn.turn_id),
            DurableEvent::ProviderRetryUpdated {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn.turn_id.clone(),
                status,
                message,
                attempt,
                max_attempts,
                retry_delay_ms: None,
                updated_at_ms: now_epoch_ms(),
            },
        )
        .await;
    }

    /// Closes the turn's retry item, if Codex was retrying.
    async fn resolve_retry(&self, turn: &mut TurnState, status: ProviderRetryStatus) {
        if let Some((attempt, max_attempts, message)) = turn.retry.take() {
            self.emit_retry(turn, status, message, attempt, max_attempts)
                .await;
        }
    }

    async fn end_turn(&mut self, end: TurnEnd) {
        self.pending_prompt = None;
        self.interrupt_deadline = None;
        self.cancel_pending_requests().await;
        let Some(mut turn) = self.turn.take() else {
            return;
        };
        let retry_status = match end {
            TurnEnd::Completed => ProviderRetryStatus::Completed,
            TurnEnd::Interrupted(_) => ProviderRetryStatus::Interrupted,
            TurnEnd::Failed { .. } => ProviderRetryStatus::Failed,
        };
        self.resolve_retry(&mut turn, retry_status).await;
        self.flush_buffers(&mut turn).await;
        record_post_checkpoint(
            &self.store,
            self.checkpoint_hook.as_ref(),
            &self.config.thread_id,
            &turn.turn_id,
            self.config.cwd.clone(),
            turn.pre_commit_sha.take(),
        )
        .await;
        let finished_at_ms = now_epoch_ms();
        let (status, thread_status, message) = match end {
            TurnEnd::Completed => (TurnStatus::Completed, ThreadStatus::Idle, None),
            TurnEnd::Interrupted(_) => (TurnStatus::Interrupted, ThreadStatus::Idle, None),
            TurnEnd::Failed { ref message, .. } => (
                TurnStatus::Failed,
                ThreadStatus::Error,
                Some(message.clone()),
            ),
        };
        if matches!(end, TurnEnd::Completed)
            && turn.interaction_mode == InteractionMode::Plan
            && !turn.proposed_plan
            && let Some(markdown) = turn.last_message.take()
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
        if let Err(err) = self
            .store
            .finish_turn(
                &turn.turn_id,
                status,
                turn.context_used,
                turn.context_size,
                None,
            )
            .await
        {
            warn!(error = %err, "failed to finish Codex turn");
        }
        if let Err(err) = self
            .store
            .update_thread_status(&self.config.thread_id, thread_status, message)
            .await
        {
            warn!(error = %err, "failed to update thread status");
        }
        self.decrement_active_turns();
        let (event, outcome) = match end {
            TurnEnd::Completed => (
                DurableEvent::TurnCompleted {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    stop_reason: "end_turn".to_string(),
                    finished_at_ms,
                },
                TurnOutcome::Completed,
            ),
            TurnEnd::Interrupted(reason) => (
                DurableEvent::TurnInterrupted {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    reason,
                    finished_at_ms,
                },
                TurnOutcome::Interrupted,
            ),
            TurnEnd::Failed {
                message,
                usage_limit_reset_at_ms,
                is_usage_limit,
            } => (
                DurableEvent::TurnFailed {
                    thread_id: self.config.thread_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    auth_required: is_auth_error(&message),
                    message,
                    failure_class: if is_usage_limit {
                        Some(TurnFailureClass::UsageLimit)
                    } else {
                        None
                    },
                    usage_limit_reset_at_ms,
                    finished_at_ms,
                },
                TurnOutcome::Failed,
            ),
        };
        self.append_event(Some(&turn.turn_id), event).await;
        self.notify_turn_ended(outcome);
    }

    async fn fail_turn(&mut self, message: String) {
        self.end_turn(TurnEnd::Failed {
            message,
            usage_limit_reset_at_ms: None,
            is_usage_limit: false,
        })
        .await;
    }

    /// The failure for a Codex turn error, classifying usage limits.
    fn failure_from(message: String, info: Option<Value>) -> TurnEnd {
        let data = json!({ "message": message, "codexErrorInfo": info });
        match acp_error_usage_limit(&message, Some(&data), now_epoch_ms()) {
            Some(signal) => TurnEnd::Failed {
                message: signal.message,
                usage_limit_reset_at_ms: signal.reset_at_ms,
                is_usage_limit: true,
            },
            None => TurnEnd::Failed {
                message,
                usage_limit_reset_at_ms: None,
                is_usage_limit: false,
            },
        }
    }

    async fn start_turn(
        &mut self,
        turn_id: String,
        pre_commit_sha: Option<String>,
        mut prompt: PendingPrompt,
    ) {
        // A Stop that arrived with no turn running must not cut this one short.
        self.interrupt_deadline = None;
        if let Some(ref raw_model) = prompt.model {
            self.desired_model = requested_model(Some(raw_model));
        } else if self.process.is_none() {
            prompt.model = self.desired_model.clone();
        }
        self.increment_active_turns();
        let mut turn = TurnState::new(turn_id, pre_commit_sha, prompt.interaction_mode);
        turn.prompt_tokens = match u64::try_from(prompt.text.chars().count().div_ceil(4)) {
            Ok(tokens) => tokens,
            Err(_) => u64::MAX,
        };
        self.turn = Some(turn);
        self.pending_prompt = Some(prompt);
        if self.process.is_none() {
            self.spawn_process().await;
            return;
        }
        if self.thread_ready {
            self.send_pending_prompt().await;
        }
    }

    /// Fails the turn when the app-server could not be started or its thread opened, and stops
    /// the process: one left without an open thread would leave every later turn waiting.
    async fn fail_handshake(&mut self, message: String) {
        self.fail_turn(message).await;
        self.stop_process(false).await;
    }

    async fn spawn_process(&mut self) {
        let args = app_server_args(&self.config.args);
        match spawn_acp_process(
            &self.config.command,
            &args,
            &self.config.cwd,
            &self.config.env,
            Some(&self.config.thread_id),
            &self.store,
        )
        .await
        {
            Ok(process) => {
                self.process = Some(process);
                self.thread_ready = false;
                if let Err(err) = self
                    .send_request("initialize", initialize_params(), Outgoing::Initialize)
                    .await
                {
                    self.fail_handshake(err).await;
                }
            }
            Err(err) => self.fail_turn(err).await,
        }
    }

    /// Thread params shared by `thread/start` and `thread/resume`.
    async fn thread_params(&mut self) -> Value {
        let mut params = json!({
            "cwd": self.config.cwd.to_string_lossy(),
            "approvalPolicy": "on-request",
            "sandbox": "workspace-write",
        });
        if !self.config.extra_roots.is_empty() {
            let mut roots = vec![self.config.cwd.to_string_lossy().into_owned()];
            roots.extend(
                self.config
                    .extra_roots
                    .iter()
                    .map(|root| root.to_string_lossy().into_owned()),
            );
            set_field(&mut params, "runtimeWorkspaceRoots", json!(roots));
        }
        if let Some(provider) = self.mcp_provider.as_ref()
            && let Some((lease, grant)) = lease_for_native(
                provider,
                &self.config.thread_id,
                &self.config.provider_agent_id,
            )
            .await
            && let Some(process) = self.process.as_mut()
        {
            set_field(&mut params, "config", mcp_config(&grant));
            process.mcp_lease = Some(lease);
        }
        params
    }

    async fn open_thread(&mut self) {
        let mut params = self.thread_params().await;
        let open_model = match self
            .pending_prompt
            .as_ref()
            .and_then(|prompt| requested_model(prompt.model.as_deref()))
        {
            Some(model) => Some(model),
            None => self.desired_model.clone(),
        };
        if let Some(model) = open_model {
            set_field(&mut params, "model", json!(model));
        }
        let resume_id = self.codex_thread_id.clone();
        let (method, resumed) = match resume_id {
            Some(id) => {
                set_field(&mut params, "threadId", json!(id));
                set_field(&mut params, "excludeTurns", json!(true));
                ("thread/resume", true)
            }
            None => ("thread/start", false),
        };
        if let Err(err) = self
            .send_request(method, params, Outgoing::ThreadOpen { resumed })
            .await
        {
            self.fail_handshake(err).await;
        }
    }

    async fn on_thread_opened(&mut self, result: &Value, resumed: bool) {
        let Some(thread_id) = result.pointer("/thread/id").and_then(Value::as_str) else {
            self.fail_handshake("Codex did not open a thread".to_string())
                .await;
            return;
        };
        if self.codex_thread_id.as_deref() != Some(thread_id) {
            self.codex_thread_id = Some(thread_id.to_string());
            if let Err(err) = self
                .store
                .update_thread_provider_session_id(&self.config.thread_id, thread_id)
                .await
            {
                warn!(error = %err, "failed to persist the Codex thread id");
            }
        }
        self.thread_model = string_field(result, "model");
        self.thread_effort = string_field(result, "reasoningEffort");
        self.plan_mode_active = false;
        // A resumed thread keeps whatever mode its last turn set, so the next turn names one.
        self.mode_known = !resumed;
        self.thread_ready = true;
        self.send_pending_prompt().await;
    }

    async fn send_pending_prompt(&mut self) {
        let Some(prompt) = self.pending_prompt.take() else {
            return;
        };
        let Some(thread_id) = self.codex_thread_id.clone() else {
            self.fail_handshake("Codex thread is not open".to_string())
                .await;
            return;
        };
        let model = requested_model(prompt.model.as_deref());
        let effort = requested_effort(&prompt.config_values);
        let text = if std::mem::take(&mut self.fresh_thread_note) {
            format!("{FRESH_THREAD_NOTE}\n\n{}", prompt.text)
        } else {
            prompt.text
        };
        let mut params = json!({
            "threadId": thread_id,
            "input": turn_input(&text, &prompt.attachments),
        });
        if let Some(ref model) = model {
            set_field(&mut params, "model", json!(model));
        }
        if let Some(ref effort) = effort {
            set_field(&mut params, "effort", json!(effort));
        }
        if let Some(service_tier) = requested_service_tier(&prompt.config_values) {
            set_field(&mut params, "serviceTier", service_tier);
        }
        let wants_plan = prompt.interaction_mode == InteractionMode::Plan;
        let mut plan_mode = None;
        if wants_plan || self.plan_mode_active || !self.mode_known {
            // A collaboration mode replaces the turn's model and effort, so it names both.
            let mode_model = match model.clone().or_else(|| self.thread_model.clone()) {
                Some(model) => model,
                None => String::new(),
            };
            if !mode_model.is_empty() {
                set_field(
                    &mut params,
                    "collaborationMode",
                    json!({
                        "mode": if wants_plan { "plan" } else { "default" },
                        "settings": {
                            "model": mode_model,
                            "reasoning_effort": effort.clone().or_else(|| self.thread_effort.clone()),
                            "developer_instructions": Value::Null,
                        },
                    }),
                );
                plan_mode = Some(wants_plan);
            }
        }
        if let Some(model) = model {
            self.thread_model = Some(model);
        }
        if let Err(err) = self
            .send_request(
                "turn/start",
                params,
                Outgoing::TurnStart { plan_mode, effort },
            )
            .await
        {
            self.fail_turn(err).await;
        }
    }

    async fn request_interrupt(&mut self) {
        // Nothing is running: a deadline set now would cut the next turn short.
        if self.turn.is_none() {
            return;
        }
        let ids = match (&self.codex_thread_id, &self.turn) {
            (Some(thread_id), Some(turn)) => turn
                .codex_turn_id
                .clone()
                .map(|turn_id| (thread_id.clone(), turn_id)),
            _ => None,
        };
        match ids {
            Some((thread_id, turn_id)) => {
                if let Err(err) = self
                    .send_request(
                        "turn/interrupt",
                        json!({ "threadId": thread_id, "turnId": turn_id }),
                        Outgoing::Interrupt,
                    )
                    .await
                {
                    debug!(error = %err, "failed to send turn/interrupt");
                }
                self.interrupt_deadline = Some(Instant::now() + INTERRUPT_GRACE);
            }
            // Not started on Codex yet: stop here; a late `turn/start` answer is interrupted.
            None => {
                if let Some(turn) = self.turn.as_mut() {
                    turn.interrupt_requested = true;
                }
                if self.pending_prompt.is_some() || self.process.is_none() {
                    self.end_turn(TurnEnd::Interrupted("cancelled".to_string()))
                        .await;
                } else {
                    self.interrupt_deadline = Some(Instant::now() + INTERRUPT_GRACE);
                }
            }
        }
    }

    // ----- approvals and questions ------------------------------------------------------

    async fn cancel_pending_requests(&mut self) {
        let approvals: Vec<(String, PendingApprovalEntry)> =
            self.pending_approvals.drain().collect();
        for (approval_id, entry) in approvals {
            self.reply(entry.jsonrpc_id, entry.kind.cancel_reply())
                .await;
            let _ = self.store.cancel_pending_approval(&approval_id).await;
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
        let inputs: Vec<(String, PendingInputEntry)> = self.pending_inputs.drain().collect();
        for (request_id, entry) in inputs {
            self.reply(entry.jsonrpc_id, json!({ "answers": {} })).await;
            let _ = self.store.cancel_pending_user_input(&request_id).await;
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

    /// Handles an approval Codex asks for (a command, file changes, an MCP tool call or extra
    /// sandbox permissions) through the approval rules, then a card.
    async fn request_approval(&mut self, jsonrpc_id: Value, kind: ApprovalKind, params: &Value) {
        let item_id = match str_field(params, "itemId") {
            Some(id) => id.to_string(),
            None => String::new(),
        };
        let reason = string_field(params, "reason");
        // Shaped like an ACP permission request so the same hardened rule matching applies.
        let (tool_name, summary, request) = match kind {
            ApprovalKind::Command => {
                let command = match string_field(params, "command") {
                    Some(command) => command,
                    None => String::new(),
                };
                let summary = match (command.is_empty(), reason.clone()) {
                    (true, Some(reason)) => reason,
                    (true, None) => "Run a command".to_string(),
                    (false, Some(reason)) => format!("{command}\n{reason}"),
                    (false, None) => command.clone(),
                };
                (
                    "execute",
                    summary,
                    json!({
                        "toolCall": {
                            "kind": "execute",
                            "title": command,
                            "rawInput": { "command": command, "cwd": params.get("cwd") },
                        },
                        "codex": params,
                    }),
                )
            }
            ApprovalKind::FileChange => {
                let changes = match self.file_changes.get(&item_id) {
                    Some(changes) => changes.clone(),
                    None => json!([]),
                };
                let paths = change_paths(&changes);
                let locations: Vec<Value> =
                    paths.iter().map(|path| json!({ "path": path })).collect();
                let summary = match (paths.is_empty(), reason.clone()) {
                    (true, Some(reason)) => reason,
                    (true, None) => "Apply file changes".to_string(),
                    (false, _) => format!("Edit {}", paths.join(", ")),
                };
                (
                    "edit",
                    summary.clone(),
                    json!({
                        "toolCall": {
                            "kind": "edit",
                            "title": summary,
                            "locations": locations,
                            "rawInput": { "changes": changes },
                        },
                        "codex": params,
                    }),
                )
            }
            ApprovalKind::McpTool => {
                let server = match string_field(params, "serverName") {
                    Some(server) => server,
                    None => "mcp".to_string(),
                };
                let tool = match params.pointer("/_meta/tool_name").and_then(Value::as_str) {
                    Some(tool) => tool.to_string(),
                    None => "tool".to_string(),
                };
                let title = format!("mcp__{server}__{tool}");
                let summary = match string_field(params, "message") {
                    Some(message) => message,
                    None => format!("Run {title}"),
                };
                let arguments = match params.pointer("/_meta/tool_params") {
                    Some(arguments) => arguments.clone(),
                    None => Value::Null,
                };
                (
                    "other",
                    summary,
                    json!({
                        "toolCall": { "kind": "other", "title": title, "rawInput": arguments },
                        "codex": params,
                    }),
                )
            }
            ApprovalKind::Permissions { .. } => {
                let summary = match reason.clone() {
                    Some(reason) => format!("Grant extra sandbox permissions\n{reason}"),
                    None => "Grant extra sandbox permissions".to_string(),
                };
                (
                    "other",
                    summary,
                    json!({
                        "toolCall": {
                            "kind": "other",
                            "title": "Grant extra sandbox permissions",
                            "rawInput": params.get("permissions"),
                        },
                        "codex": params,
                    }),
                )
            }
        };
        let turn_id = self.turn.as_ref().map(|turn| turn.turn_id.clone());
        if let Some(mut turn) = self.turn.take() {
            self.flush_buffers(&mut turn).await;
            self.turn = Some(turn);
        }
        let subject = permission_subject(&request, &self.config.cwd);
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
        let approval = match self
            .store
            .insert_pending_approval(
                &self.config.thread_id,
                turn_id.as_deref(),
                tool_name,
                &summary,
                request,
                rule_candidate(&subject),
            )
            .await
        {
            Ok(approval) => approval,
            Err(err) => {
                warn!(error = %err, "failed to persist pending approval; declining");
                self.reply(jsonrpc_id, kind.reply(false)).await;
                return;
            }
        };
        let approval_id = approval.id.clone();
        let auto_decision = match verdict {
            RuleVerdict::Allow => Some(ApprovalDecision::AllowOnce),
            RuleVerdict::Deny => Some(ApprovalDecision::Deny),
            RuleVerdict::Ask => None,
        };
        // The thread shows it is waiting before the card appears.
        if auto_decision.is_none() {
            let _ = self
                .store
                .update_thread_status(&self.config.thread_id, ThreadStatus::WaitingApproval, None)
                .await;
        }
        let event_turn_id = turn_id.clone();
        self.append_event(
            event_turn_id.as_deref(),
            DurableEvent::PermissionRequested {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn_id.clone(),
                approval_id: approval.id,
                tool_name: approval.tool_name,
                summary: approval.summary,
                payload: approval.payload,
                rule_candidate: approval.rule_candidate,
                auto_resolved: auto_decision.is_some().then_some(true),
            },
        )
        .await;
        let entry = PendingApprovalEntry {
            jsonrpc_id,
            turn_id,
            kind,
        };
        match auto_decision {
            Some(decision) => {
                if let Err(err) = self
                    .store
                    .resolve_pending_approval(&approval_id, decision)
                    .await
                {
                    warn!(error = %err, "failed to record rule-based approval");
                }
                self.answer_approval(entry, approval_id, decision).await;
            }
            None => {
                self.pending_approvals.insert(approval_id, entry);
            }
        }
    }

    async fn answer_approval(
        &mut self,
        entry: PendingApprovalEntry,
        approval_id: String,
        decision: ApprovalDecision,
    ) {
        let (approved, status) = match decision {
            ApprovalDecision::AllowOnce | ApprovalDecision::AllowProject => {
                (true, ApprovalStatus::Approved)
            }
            ApprovalDecision::Deny => (false, ApprovalStatus::Denied),
        };
        self.reply(entry.jsonrpc_id, entry.kind.reply(approved))
            .await;
        self.resume_running_status().await;
        let event_turn_id = entry.turn_id.clone();
        self.append_event(
            event_turn_id.as_deref(),
            DurableEvent::PermissionResolved {
                thread_id: self.config.thread_id.clone(),
                turn_id: entry.turn_id,
                approval_id,
                status,
                decision: Some(decision),
            },
        )
        .await;
    }

    /// Back to "running" once nothing waits on the user, or "idle" when the request came in
    /// with no KingsCode turn running (for example from a Codex subagent thread).
    async fn resume_running_status(&self) {
        if !self.pending_approvals.is_empty() || !self.pending_inputs.is_empty() {
            return;
        }
        let status = if self.turn.is_some() {
            ThreadStatus::Running
        } else {
            ThreadStatus::Idle
        };
        let _ = self
            .store
            .update_thread_status(&self.config.thread_id, status, None)
            .await;
    }

    async fn request_user_input(&mut self, jsonrpc_id: Value, params: &Value) {
        let questions: Vec<Value> = match params.get("questions").and_then(Value::as_array) {
            Some(questions) => questions.clone(),
            None => Vec::new(),
        };
        let question_ids: Vec<String> = questions
            .iter()
            .filter_map(|question| string_field(question, "id"))
            .collect();
        let (requested_schema, secret_card) = if questions.iter().any(is_secret_question) {
            let (schema, fields) = secret_card(&questions);
            (schema, Some(fields))
        } else {
            (questions_schema(&questions), None)
        };
        let message = match questions.as_slice() {
            [only] => match string_field(only, "question") {
                Some(text) => text,
                None => "Codex has a question.".to_string(),
            },
            _ => "Codex has some questions.".to_string(),
        };
        let turn_id = self.turn.as_ref().map(|turn| turn.turn_id.clone());
        if let Some(mut turn) = self.turn.take() {
            self.flush_buffers(&mut turn).await;
            self.turn = Some(turn);
        }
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
                warn!(error = %err, "failed to persist pending user input; skipping it");
                self.reply(jsonrpc_id, json!({ "answers": {} })).await;
                return;
            }
        };
        let request_id = pending.id.clone();
        self.pending_inputs.insert(
            request_id.clone(),
            PendingInputEntry {
                jsonrpc_id,
                turn_id: turn_id.clone(),
                question_ids,
                secret_card,
            },
        );
        let _ = self
            .store
            .update_thread_status(&self.config.thread_id, ThreadStatus::WaitingApproval, None)
            .await;
        let event_turn_id = turn_id.clone();
        self.append_event(
            event_turn_id.as_deref(),
            DurableEvent::UserInputRequested {
                thread_id: self.config.thread_id.clone(),
                turn_id,
                request_id,
                message: pending.message,
                requested_schema: pending.requested_schema,
            },
        )
        .await;
    }

    /// Answers a secret card: the values go to Codex and nowhere else.
    async fn respond_secret(
        &mut self,
        request_id: String,
        values: Option<HashMap<String, String>>,
        reply: oneshot::Sender<Result<(), SecretReplyError>>,
    ) {
        let answer = match self.pending_inputs.get(&request_id) {
            Some(PendingInputEntry {
                secret_card: Some(fields),
                ..
            }) => match values {
                Some(ref values) => match secret_answers(fields, values) {
                    Ok(answer) => Some(answer),
                    Err(message) => {
                        let _ = reply.send(Err(SecretReplyError::Invalid(message)));
                        return;
                    }
                },
                None => None,
            },
            _ => {
                let _ = reply.send(Err(SecretReplyError::NotFound));
                return;
            }
        };
        let Some(entry) = self.pending_inputs.remove(&request_id) else {
            let _ = reply.send(Err(SecretReplyError::NotFound));
            return;
        };
        let (payload, action, status) = match answer {
            Some(answer) => (answer, UserInputAction::Accept, UserInputStatus::Answered),
            None => (
                json!({ "answers": {} }),
                UserInputAction::Decline,
                UserInputStatus::Declined,
            ),
        };
        self.reply(entry.jsonrpc_id, payload).await;
        let _ = reply.send(Ok(()));
        if let Err(err) = self
            .store
            .resolve_pending_user_input(&self.config.thread_id, &request_id, action, None)
            .await
        {
            warn!(error = %err, "failed to close the secret card");
        }
        self.resume_running_status().await;
        let event_turn_id = entry.turn_id.clone();
        self.append_event(
            event_turn_id.as_deref(),
            DurableEvent::UserInputResolved {
                thread_id: self.config.thread_id.clone(),
                turn_id: entry.turn_id,
                request_id,
                status,
                content: None,
            },
        )
        .await;
    }

    // ----- messages from the app-server -------------------------------------------------

    async fn handle_line(&mut self, line: &str) {
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(_) => {
                debug!(line = %line, "ignoring a non-JSON line from Codex");
                return;
            }
        };
        let has_id = message.get("id").is_some_and(|id| !id.is_null());
        let has_method = message.get("method").is_some();
        match (has_id, has_method) {
            (true, true) => self.handle_server_request(&message).await,
            (true, false) => self.handle_response(&message).await,
            (false, true) => self.handle_notification(&message).await,
            (false, false) => {}
        }
    }

    async fn handle_response(&mut self, message: &Value) {
        let key = match message.get("id") {
            Some(Value::String(id)) => id.clone(),
            Some(other) => other.to_string(),
            None => return,
        };
        let Some(kind) = self.outgoing.remove(&key) else {
            return;
        };
        let error = message
            .get("error")
            .map(|error| match str_field(error, "message") {
                Some(text) => text.to_string(),
                None => error.to_string(),
            });
        let result = match message.get("result") {
            Some(result) => result.clone(),
            None => Value::Null,
        };
        match kind {
            Outgoing::Initialize => {
                if let Some(error) = error {
                    self.fail_handshake(format!("Codex app-server failed to start: {error}"))
                        .await;
                    return;
                }
                if let Err(err) = self
                    .send_json(&json!({ "jsonrpc": "2.0", "method": "initialized" }))
                    .await
                {
                    self.fail_handshake(err).await;
                    return;
                }
                self.open_thread().await;
            }
            Outgoing::ThreadOpen { resumed } => match error {
                Some(error) if resumed && is_unresumable_thread_error(&error) => {
                    // The rollout is gone (deleted, or another `CODEX_HOME`): start over, and
                    // tell the model its earlier conversation is not in context.
                    warn!(error = %error, "could not resume the Codex thread; starting a new one");
                    self.codex_thread_id = None;
                    self.fresh_thread_note = true;
                    self.open_thread().await;
                }
                Some(error) => {
                    self.fail_handshake(format!("Codex could not open a thread: {error}"))
                        .await
                }
                None => self.on_thread_opened(&result, resumed).await,
            },
            Outgoing::TurnStart { plan_mode, effort } => {
                if let Some(error) = error {
                    let end = Self::failure_from(error, None);
                    self.end_turn(end).await;
                    return;
                }
                // Codex keeps a turn's mode and effort for the turns after it.
                if let Some(plan) = plan_mode {
                    self.plan_mode_active = plan;
                    self.mode_known = true;
                }
                if effort.is_some() {
                    self.thread_effort = effort;
                }
                let codex_turn_id = string_field(&result, "turn").or_else(|| {
                    result
                        .pointer("/turn/id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
                let interrupt = match self.turn.as_mut() {
                    Some(turn) => {
                        turn.codex_turn_id = codex_turn_id;
                        turn.interrupt_requested
                    }
                    None => false,
                };
                if interrupt {
                    self.request_interrupt().await;
                }
            }
            Outgoing::TurnSteer {
                turn_id,
                user_message,
                reply,
            } => {
                if let Some(error) = error {
                    debug!(error = %error, "Codex refused mid-turn input");
                    let _ = reply.send(false);
                    return;
                }
                let mut event = *user_message;
                if let DurableEvent::UserMessage { turn_id: id, .. } = &mut event {
                    id.clone_from(&turn_id);
                }
                self.append_event(Some(&turn_id), event).await;
                let _ = reply.send(true);
            }
            Outgoing::Interrupt => {
                if let Some(error) = error {
                    debug!(error = %error, "turn/interrupt failed");
                }
            }
        }
    }

    async fn handle_server_request(&mut self, message: &Value) {
        let Some(id) = message.get("id").cloned() else {
            return;
        };
        let method = match str_field(message, "method") {
            Some(method) => method.to_string(),
            None => return,
        };
        let params = match message.get("params") {
            Some(params) => params.clone(),
            None => Value::Null,
        };
        match method.as_str() {
            "item/commandExecution/requestApproval" => {
                self.request_approval(id, ApprovalKind::Command, &params)
                    .await;
            }
            "item/fileChange/requestApproval" => {
                self.request_approval(id, ApprovalKind::FileChange, &params)
                    .await;
            }
            "item/tool/requestUserInput" => self.request_user_input(id, &params).await,
            "item/permissions/requestApproval" => {
                let requested = match params.get("permissions") {
                    Some(permissions) => permissions.clone(),
                    None => json!({}),
                };
                self.request_approval(id, ApprovalKind::Permissions { requested }, &params)
                    .await;
            }
            // MCP tool approvals come as elicitations; any other form is declined.
            "mcpServer/elicitation/request" if is_mcp_tool_approval(&params) => {
                self.request_approval(id, ApprovalKind::McpTool, &params)
                    .await;
            }
            "mcpServer/elicitation/request" => {
                self.reply(id, json!({ "action": "decline" })).await;
            }
            // Legacy approval shapes, not sent to v2 threads.
            "execCommandApproval" | "applyPatchApproval" => {
                self.reply(id, json!({ "decision": "denied" })).await;
            }
            _ => {
                self.reply_error(
                    id,
                    METHOD_NOT_FOUND,
                    format!("Method '{method}' is not implemented by KingsCode"),
                )
                .await;
            }
        }
    }

    /// Codex does not say how much of its context is instructions and tools, so this estimates
    /// it once per thread. The thread's first request (its running total is still that one
    /// request) carries the instructions, tools and first prompt, so less the prompt it is the
    /// instructions. A resumed thread reuses the estimate stored with its earlier usage.
    async fn context_instructions(
        &mut self,
        usage: Option<&Value>,
        used: u64,
        prompt_tokens: u64,
    ) -> Option<u64> {
        if self.context_instructions.is_some() {
            return self.context_instructions;
        }
        let total = usage
            .and_then(|usage| usage.pointer("/total/totalTokens"))
            .and_then(Value::as_u64);
        let input = usage
            .and_then(|usage| usage.pointer("/last/inputTokens"))
            .and_then(Value::as_u64);
        if self.config.existing_session_id.is_none()
            && total == Some(used)
            && let Some(input) = input
        {
            self.context_instructions = Some(input.saturating_sub(prompt_tokens));
        } else if !self.context_instructions_looked_up {
            self.context_instructions_looked_up = true;
            match self
                .store
                .latest_context_breakdown(&self.config.thread_id)
                .await
            {
                Ok(breakdown) => {
                    self.context_instructions = breakdown.map(|breakdown| breakdown.instructions);
                }
                Err(err) => warn!(error = %err, "could not read the stored context breakdown"),
            }
        }
        self.context_instructions
    }

    async fn handle_notification(&mut self, message: &Value) {
        let method = match str_field(message, "method") {
            Some(method) => method.to_string(),
            None => return,
        };
        let params = match message.get("params") {
            Some(params) => params.clone(),
            None => Value::Null,
        };
        // Only this thread's events (a server can also report subagent threads).
        if let (Some(thread_id), Some(ours)) = (
            str_field(&params, "threadId"),
            self.codex_thread_id.as_deref(),
        ) && thread_id != ours
        {
            return;
        }
        let Some(mut turn) = self.turn.take() else {
            return;
        };
        // Output after a retry means the retried request went through.
        if turn.retry.is_some() && (method.starts_with("item/") || method == "turn/plan/updated") {
            self.resolve_retry(&mut turn, ProviderRetryStatus::Completed)
                .await;
        }
        let mut end: Option<TurnEnd> = None;
        match method.as_str() {
            "item/agentMessage/delta" => {
                if let (Some(item_id), Some(delta)) =
                    (str_field(&params, "itemId"), str_field(&params, "delta"))
                {
                    self.push_delta(&mut turn, item_id, delta, false).await;
                }
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                if let (Some(item_id), Some(delta)) =
                    (str_field(&params, "itemId"), str_field(&params, "delta"))
                {
                    self.push_delta(&mut turn, item_id, delta, true).await;
                }
            }
            "item/reasoning/summaryPartAdded" => {
                if let Some(item_id) = str_field(&params, "itemId")
                    && turn
                        .thinking
                        .as_ref()
                        .is_some_and(|buffer| buffer.item_id == item_id && !buffer.text.is_empty())
                {
                    self.push_delta(&mut turn, item_id, "\n\n", true).await;
                }
            }
            "item/commandExecution/outputDelta" => {
                if let (Some(item_id), Some(delta)) =
                    (str_field(&params, "itemId"), str_field(&params, "delta"))
                {
                    turn.tool_output
                        .entry(item_id.to_string())
                        .or_insert_with(|| StreamedOutput::new(MAX_TOOL_OUTPUT_BYTES))
                        .push_str(delta);
                }
            }
            "item/started" => {
                if let Some(item) = params.get("item") {
                    self.on_item_started(&mut turn, item).await;
                }
            }
            "item/completed" => {
                if let Some(item) = params.get("item") {
                    self.on_item_completed(&mut turn, item).await;
                }
            }
            "turn/plan/updated" => {
                let entries: Vec<PlanEntry> = match params.get("plan").and_then(Value::as_array) {
                    Some(steps) => steps
                        .iter()
                        .filter_map(|step| {
                            string_field(step, "step").map(|content| PlanEntry {
                                content,
                                priority: None,
                                status: plan_status(str_field(step, "status")).to_string(),
                            })
                        })
                        .collect(),
                    None => Vec::new(),
                };
                self.append_event(
                    Some(&turn.turn_id),
                    DurableEvent::PlanUpdated {
                        thread_id: self.config.thread_id.clone(),
                        turn_id: turn.turn_id.clone(),
                        entries,
                    },
                )
                .await;
            }
            "thread/tokenUsage/updated" => {
                let usage = params.get("tokenUsage");
                let used = usage
                    .and_then(|usage| usage.pointer("/last/totalTokens"))
                    .and_then(Value::as_u64);
                let size = usage
                    .and_then(|usage| usage.get("modelContextWindow"))
                    .and_then(Value::as_u64);
                if let (Some(used), Some(size)) = (used, size) {
                    turn.context_used = i64::try_from(used).ok();
                    turn.context_size = i64::try_from(size).ok();
                    let breakdown = self
                        .context_instructions(usage, used, turn.prompt_tokens)
                        .await
                        .map(|instructions| ContextBreakdown::split(used, instructions, 0, true));
                    self.append_event(
                        Some(&turn.turn_id),
                        DurableEvent::ContextUsage {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: turn.turn_id.clone(),
                            used,
                            size,
                            cost_usd: None,
                            auto_compact_threshold: None,
                            breakdown,
                        },
                    )
                    .await;
                }
            }
            "error" => {
                let will_retry = params.get("willRetry").and_then(Value::as_bool) == Some(true);
                let error = params.get("error");
                let message = match error.and_then(|error| string_field(error, "message")) {
                    Some(message) => message,
                    None => "Codex reported an error".to_string(),
                };
                if will_retry {
                    // Codex retries the request itself; show it like other providers' retries.
                    let (attempt, max_attempts) = match retry_progress(&message) {
                        Some(progress) => progress,
                        None => match turn.retry.as_ref() {
                            Some((attempt, max, _)) => (attempt.saturating_add(1), *max),
                            None => (1, None),
                        },
                    };
                    turn.retry = Some((attempt, max_attempts, message.clone()));
                    self.emit_retry(
                        &turn,
                        ProviderRetryStatus::Running,
                        message,
                        attempt,
                        max_attempts,
                    )
                    .await;
                } else if let Some(error) = error {
                    turn.error = Some((message, error.get("codexErrorInfo").cloned()));
                }
            }
            "turn/completed" => {
                let codex_turn = params.get("turn");
                let same_turn = match (
                    codex_turn.and_then(|t| str_field(t, "id")),
                    turn.codex_turn_id.as_deref(),
                ) {
                    (Some(done), Some(ours)) => done == ours,
                    _ => true,
                };
                if same_turn {
                    let status = codex_turn.and_then(|t| str_field(t, "status"));
                    end = Some(match status {
                        Some("interrupted") => TurnEnd::Interrupted("cancelled".to_string()),
                        Some("failed") => {
                            let error = codex_turn.and_then(|t| t.get("error"));
                            let (message, info) = match (
                                error.and_then(|e| string_field(e, "message")),
                                turn.error.take(),
                            ) {
                                (Some(message), _) => (
                                    message,
                                    error.and_then(|e| e.get("codexErrorInfo")).cloned(),
                                ),
                                (None, Some(recorded)) => recorded,
                                (None, None) => ("Codex turn failed".to_string(), None),
                            };
                            Self::failure_from(message, info)
                        }
                        _ => TurnEnd::Completed,
                    });
                }
            }
            _ => {}
        }
        self.turn = Some(turn);
        if let Some(end) = end {
            self.end_turn(end).await;
        }
    }

    async fn on_item_started(&mut self, turn: &mut TurnState, item: &Value) {
        let Some(item_id) = string_field(item, "id") else {
            return;
        };
        if str_field(item, "type") == Some("fileChange")
            && let Some(changes) = item.get("changes")
        {
            self.file_changes.insert(item_id.clone(), changes.clone());
        }
        let Some((title, tool_kind, raw_input)) = tool_call_for(item) else {
            return;
        };
        self.flush_buffers(turn).await;
        turn.tool_calls.insert(item_id.clone(), title.clone());
        self.append_event(
            Some(&turn.turn_id),
            DurableEvent::ToolCallStarted {
                thread_id: self.config.thread_id.clone(),
                turn_id: turn.turn_id.clone(),
                call_id: item_id,
                title,
                tool_kind: tool_kind.to_string(),
                raw_input,
                parent_call_id: None,
            },
        )
        .await;
    }

    async fn on_item_completed(&mut self, turn: &mut TurnState, item: &Value) {
        let Some(item_id) = string_field(item, "id") else {
            return;
        };
        match str_field(item, "type") {
            Some("agentMessage") => {
                // The completed text is authoritative; deltas may have been dropped.
                if let Some(text) = str_field(item, "text") {
                    let streamed = turn
                        .message
                        .as_ref()
                        .filter(|buffer| buffer.item_id == item_id)
                        .map(|buffer| buffer.text.len());
                    match streamed {
                        Some(_) => {
                            if let Some(buffer) = turn.message.as_mut() {
                                buffer.text = text.to_string();
                            }
                        }
                        None => self.push_delta(turn, &item_id, text, false).await,
                    }
                }
                self.flush_message(turn).await;
            }
            Some("reasoning") => {
                let streamed = turn
                    .thinking
                    .as_ref()
                    .is_some_and(|buffer| buffer.item_id == item_id);
                if !streamed {
                    let summary: Vec<&str> = match item.get("summary").and_then(Value::as_array) {
                        Some(parts) => parts.iter().filter_map(Value::as_str).collect(),
                        None => Vec::new(),
                    };
                    let joined = summary.join("\n\n");
                    self.push_delta(turn, &item_id, &joined, true).await;
                }
                self.flush_thinking(turn).await;
            }
            Some("plan") => {
                if turn.interaction_mode == InteractionMode::Plan
                    && let Some(markdown) = string_field(item, "text")
                {
                    self.flush_buffers(turn).await;
                    turn.proposed_plan = true;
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
            }
            _ => {
                if turn.tool_calls.remove(&item_id).is_none() {
                    return;
                }
                self.file_changes.remove(&item_id);
                let streamed = turn.tool_output.remove(&item_id);
                let (status, output) = tool_result_for(item, streamed);
                let found = match item.pointer("/result/content") {
                    Some(content) => crate::tool_images::collect_tool_images(content),
                    None => crate::tool_images::ToolImages::default(),
                };
                let stored = crate::tool_images::store_tool_images(
                    &self.store,
                    &self.config.thread_id,
                    found,
                )
                .await;
                let output = crate::tool_images::output_with_notes(output, &stored.notes);
                self.append_event(
                    Some(&turn.turn_id),
                    DurableEvent::ToolCallFinished {
                        thread_id: self.config.thread_id.clone(),
                        turn_id: turn.turn_id.clone(),
                        call_id: item_id,
                        status,
                        output,
                        raw_output: None,
                        images: stored.refs,
                    },
                )
                .await;
            }
        }
    }

    // ----- commands from KingsCode ------------------------------------------------------

    async fn handle_command(&mut self, command: SessionCommand) -> Option<oneshot::Sender<()>> {
        match command {
            SessionCommand::SendPrompt {
                turn_id,
                text,
                attachments,
                model,
                config_values,
                interaction_mode,
                pre_commit_sha,
            } => {
                if self.turn.is_some() {
                    // The manager queues follow-ups; a second prompt here would be lost.
                    warn!(thread_id = %self.config.thread_id, "Codex turn already running; failing the new one");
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
                    return None;
                }
                self.start_turn(
                    turn_id,
                    pre_commit_sha,
                    PendingPrompt {
                        text,
                        attachments,
                        model,
                        config_values,
                        interaction_mode,
                    },
                )
                .await;
                None
            }
            SessionCommand::MidTurnInput {
                text,
                attachments,
                user_message,
                reply,
            } => {
                if reply.is_closed() {
                    return None;
                }
                let target = match (&self.codex_thread_id, &self.turn, self.thread_ready) {
                    (Some(thread_id), Some(turn), true) => turn
                        .codex_turn_id
                        .clone()
                        .map(|codex_turn| (thread_id.clone(), codex_turn, turn.turn_id.clone())),
                    _ => None,
                };
                let Some((thread_id, codex_turn_id, turn_id)) = target else {
                    let _ = reply.send(false);
                    return None;
                };
                let params = json!({
                    "threadId": thread_id,
                    "expectedTurnId": codex_turn_id,
                    "input": turn_input(&text, &attachments),
                });
                if let Err(err) = self
                    .send_request(
                        "turn/steer",
                        params,
                        Outgoing::TurnSteer {
                            turn_id,
                            user_message,
                            reply,
                        },
                    )
                    .await
                {
                    // The reply sender went down with the dropped request; the caller sees a
                    // closed channel and falls back to queueing.
                    debug!(error = %err, "failed to send turn/steer");
                }
                None
            }
            SessionCommand::Interrupt => {
                self.cancel_pending_requests().await;
                self.request_interrupt().await;
                None
            }
            SessionCommand::RespondPermission {
                approval_id,
                decision,
            } => {
                if let Some(entry) = self.pending_approvals.remove(&approval_id) {
                    self.answer_approval(entry, approval_id, decision).await;
                }
                None
            }
            SessionCommand::RespondUserInput {
                request_id,
                action,
                content,
            } => {
                if let Some(entry) = self.pending_inputs.remove(&request_id) {
                    let (reply, status, resolved) = match action {
                        UserInputAction::Accept => (
                            questions_answers(&entry.question_ids, content.as_ref()),
                            UserInputStatus::Answered,
                            // A secret card's values never go in the log.
                            if entry.secret_card.is_some() {
                                None
                            } else {
                                content
                            },
                        ),
                        UserInputAction::Decline => {
                            (json!({ "answers": {} }), UserInputStatus::Declined, None)
                        }
                    };
                    self.reply(entry.jsonrpc_id, reply).await;
                    self.resume_running_status().await;
                    let event_turn_id = entry.turn_id.clone();
                    self.append_event(
                        event_turn_id.as_deref(),
                        DurableEvent::UserInputResolved {
                            thread_id: self.config.thread_id.clone(),
                            turn_id: entry.turn_id,
                            request_id,
                            status,
                            content: resolved,
                        },
                    )
                    .await;
                }
                None
            }
            SessionCommand::RespondSecret {
                request_id,
                values,
                reply,
            } => {
                self.respond_secret(request_id, values, reply).await;
                None
            }
            SessionCommand::Shutdown { reply } => Some(reply),
            SessionCommand::ReportIdleState { reply } => {
                let _ = reply.send(crate::acp::SessionIdleState {
                    busy: self.turn.is_some()
                        || self.pending_prompt.is_some()
                        || self.interrupt_deadline.is_some()
                        || !self.pending_approvals.is_empty()
                        || !self.pending_inputs.is_empty(),
                    has_process: self.process.is_some(),
                    can_resume: true,
                });
                None
            }
        }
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
                "failed to close open tool calls on Codex session shutdown"
            );
        }
    }

    /// Stops the process. A running turn ends as interrupted when `cancel_running`.
    async fn stop_process(&mut self, cancel_running: bool) {
        self.cancel_pending_requests().await;
        if cancel_running && self.turn.is_some() {
            self.end_turn(TurnEnd::Interrupted("shutdown".to_string()))
                .await;
        }
        let Some(mut process) = self.process.take() else {
            self.close_open_tool_calls().await;
            return;
        };
        let code = process.terminate(&self.store).await;
        let stderr_tail = process.stderr_tail.lock().clone();
        self.thread_ready = false;
        self.outgoing.clear();
        self.file_changes.clear();
        // Any tool calls this process left running can never finish once it exits.
        self.close_open_tool_calls().await;
        self.append_event(
            None,
            DurableEvent::SessionExited {
                thread_id: self.config.thread_id.clone(),
                code,
                stderr_tail,
            },
        )
        .await;
    }

    async fn on_process_exited(&mut self) {
        let stderr = match self.process.as_ref() {
            Some(process) => process.stderr_tail.lock().clone(),
            None => String::new(),
        };
        if self.turn.is_some() {
            let interrupting = self.interrupt_deadline.is_some();
            if interrupting {
                self.end_turn(TurnEnd::Interrupted(
                    "process exited during interrupt".to_string(),
                ))
                .await;
            } else {
                let trimmed = stderr.trim();
                let message = if trimmed.is_empty() {
                    "Codex exited unexpectedly".to_string()
                } else {
                    format!("Codex exited unexpectedly: {trimmed}")
                };
                self.fail_turn(message).await;
            }
        }
        self.stop_process(false).await;
    }

    async fn run(mut self, mut commands: mpsc::Receiver<SessionCommand>) {
        loop {
            let deadline = self.interrupt_deadline;
            let has_process = self.process.is_some();
            tokio::select! {
                command = commands.recv() => {
                    let Some(command) = command else {
                        self.stop_process(true).await;
                        break;
                    };
                    if let Some(reply) = self.handle_command(command).await {
                        self.stop_process(true).await;
                        let _ = reply.send(());
                        break;
                    }
                }
                line = async {
                    match self.process.as_mut() {
                        Some(process) => process.stdout_rx.recv().await,
                        None => std::future::pending().await,
                    }
                }, if has_process => {
                    match line {
                        Some(Ok(line)) => self.handle_line(&line).await,
                        Some(Err(err)) => {
                            warn!(thread_id = %self.config.thread_id, error = %err, "Codex stdout error");
                            self.fail_turn(err).await;
                            self.stop_process(false).await;
                        }
                        None => self.on_process_exited().await,
                    }
                }
                _ = async {
                    match deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                }, if deadline.is_some() => {
                    self.interrupt_deadline = None;
                    if self.turn.is_some() {
                        warn!(thread_id = %self.config.thread_id, "Codex interrupt timed out; stopping the process");
                        self.end_turn(TurnEnd::Interrupted("cancelled".to_string())).await;
                        self.stop_process(false).await;
                    }
                }
            }
        }
    }
}

/// Whether a failure message means the user must sign in again.
fn is_auth_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("not logged in")
        || lower.contains("unauthorized")
        || lower.contains("401")
        || lower.contains("please log in")
        || lower.contains("login required")
        || lower.contains("refresh token")
}

// ----- short sessions: probe and one-shot generation --------------------------------------

/// A short-lived app-server used request by request.
struct ShortClient {
    process: RunningProcess,
    next_id: u64,
    /// The last `agentMessage` text of the running turn.
    last_message: Option<String>,
}

impl ShortClient {
    async fn spawn(
        agent: &AcpAgentConfig,
        env: &BTreeMap<String, String>,
        cwd: &Path,
        store: &CoreStore,
    ) -> Result<Self, String> {
        let args = app_server_args(&agent.args);
        let process = match spawn_acp_process(&agent.command, &args, cwd, env, None, store).await {
            Ok(process) => process,
            Err(err) => return Err(err),
        };
        let mut client = Self {
            process,
            next_id: 0,
            last_message: None,
        };
        if let Err(err) = client.request("initialize", initialize_params()).await {
            client.process.terminate(store).await;
            return Err(err);
        }
        if let Err(err) = client.notify("initialized").await {
            client.process.terminate(store).await;
            return Err(err);
        }
        Ok(client)
    }

    async fn write(&self, value: &Value) -> Result<(), String> {
        let Some(ref stdin) = self.process.stdin_tx else {
            return Err("Codex app-server stdin is closed".to_string());
        };
        let line = match serde_json::to_string(value) {
            Ok(line) => line,
            Err(err) => return Err(err.to_string()),
        };
        match stdin.send(line).await {
            Ok(()) => Ok(()),
            Err(_) => Err("Codex app-server exited".to_string()),
        }
    }

    async fn notify(&self, method: &str) -> Result<(), String> {
        self.write(&json!({ "jsonrpc": "2.0", "method": method }))
            .await
    }

    /// Next message from the server; `Err` when it exits.
    async fn next_message(&mut self) -> Result<Value, String> {
        loop {
            match self.process.stdout_rx.recv().await {
                Some(Ok(line)) => match serde_json::from_str::<Value>(&line) {
                    Ok(message) => return Ok(message),
                    Err(_) => continue,
                },
                Some(Err(err)) => return Err(err),
                None => {
                    let stderr = self.process.stderr_tail.lock().clone();
                    return Err(if stderr.trim().is_empty() {
                        "Codex app-server exited".to_string()
                    } else {
                        format!("Codex app-server exited: {}", stderr.trim())
                    });
                }
            }
        }
    }

    /// Declines anything the server asks while a short session runs.
    async fn refuse(&self, message: &Value) {
        if let Some(id) = message.get("id").cloned() {
            let _ = self
                .write(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": METHOD_NOT_FOUND, "message": "not available" },
                }))
                .await;
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = format!("kc-{}", self.next_id);
        if let Err(err) = self
            .write(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await
        {
            return Err(err);
        }
        loop {
            let message = match self.next_message().await {
                Ok(message) => message,
                Err(err) => return Err(err),
            };
            let is_ours = message.get("id").and_then(Value::as_str) == Some(id.as_str());
            if is_ours && message.get("method").is_none() {
                if let Some(error) = message.get("error") {
                    return Err(match str_field(error, "message") {
                        Some(text) => text.to_string(),
                        None => error.to_string(),
                    });
                }
                return Ok(match message.get("result") {
                    Some(result) => result.clone(),
                    None => Value::Null,
                });
            }
            self.observe(&message).await;
        }
    }

    /// Notes the turn's final message; declines server requests.
    async fn observe(&mut self, message: &Value) {
        if message.get("id").is_some() && message.get("method").is_some() {
            self.refuse(message).await;
            return;
        }
        if str_field(message, "method") == Some("item/completed")
            && let Some(item) = message.pointer("/params/item")
            && str_field(item, "type") == Some("agentMessage")
            && let Some(text) = str_field(item, "text")
        {
            self.last_message = Some(text.to_string());
        }
    }

    /// Waits for `turn/completed`; returns the turn's final message.
    async fn wait_for_turn(&mut self) -> Result<String, String> {
        loop {
            let message = match self.next_message().await {
                Ok(message) => message,
                Err(err) => return Err(err),
            };
            if str_field(&message, "method") == Some("turn/completed") {
                let turn = message.pointer("/params/turn");
                if turn.and_then(|t| str_field(t, "status")) == Some("failed") {
                    let detail = turn
                        .and_then(|t| t.pointer("/error/message"))
                        .and_then(Value::as_str);
                    return Err(match detail {
                        Some(detail) => detail.to_string(),
                        None => "Codex turn failed".to_string(),
                    });
                }
                return match self.last_message.take() {
                    Some(text) => Ok(text),
                    None => Err("Codex returned no answer".to_string()),
                };
            }
            self.observe(&message).await;
        }
    }
}

/// Model and effort options from `model/list`: the shared options, and each model's own.
fn model_options(
    models: &[Value],
) -> (
    Vec<AgentConfigOption>,
    BTreeMap<String, Vec<AgentConfigOption>>,
) {
    let mut choices = Vec::new();
    let mut default_model: Option<String> = None;
    let mut all_efforts: Vec<String> = Vec::new();
    let mut per_model = BTreeMap::new();
    for model in models {
        if model.get("hidden").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(id) = string_field(model, "model").or_else(|| string_field(model, "id")) else {
            continue;
        };
        let name = match string_field(model, "displayName") {
            Some(name) => name,
            None => id.clone(),
        };
        if model.get("isDefault").and_then(Value::as_bool) == Some(true) {
            default_model = Some(id.clone());
        }
        choices.push(AgentConfigChoice {
            value: id.clone(),
            name,
            description: string_field(model, "description"),
        });
        let efforts: Vec<String> = match model
            .get("supportedReasoningEfforts")
            .and_then(Value::as_array)
        {
            Some(options) => options
                .iter()
                .filter_map(|option| {
                    string_field(option, "reasoningEffort")
                        .or_else(|| option.as_str().map(str::to_string))
                })
                .collect(),
            None => Vec::new(),
        };
        for effort in &efforts {
            if !all_efforts.contains(effort) {
                all_efforts.push(effort.clone());
            }
        }
        // Effort stays first: the shared effort default below and the picker's effort control
        // both read a model's first option.
        let mut model_specific = Vec::new();
        if !efforts.is_empty() {
            model_specific.push(effort_option(
                &efforts,
                string_field(model, "defaultReasoningEffort"),
            ));
        }
        let tiers = service_tier_choices(model);
        if !tiers.is_empty() {
            model_specific.push(speed_option(
                tiers,
                string_field(model, "defaultServiceTier"),
            ));
        }
        if !model_specific.is_empty() {
            per_model.insert(id, model_specific);
        }
    }
    let mut options = Vec::new();
    if !choices.is_empty() {
        let current = match default_model.clone() {
            Some(model) => Some(model),
            None => choices.first().map(|choice| choice.value.clone()),
        };
        options.push(AgentConfigOption {
            id: "model".to_string(),
            name: "Model".to_string(),
            description: None,
            category: Some("model".to_string()),
            current_value: current,
            choices,
        });
    }
    if !all_efforts.is_empty() {
        let default_effort = default_model
            .as_ref()
            .and_then(|model| per_model.get(model))
            .and_then(|options: &Vec<AgentConfigOption>| options.first())
            .and_then(|option| option.current_value.clone());
        options.push(effort_option(&all_efforts, default_effort));
    }
    (options, per_model)
}

/// A `model/list` entry's `serviceTiers` (such as `priority`, named "Fast") as speed choices.
fn service_tier_choices(model: &Value) -> Vec<AgentConfigChoice> {
    let Some(tiers) = model.get("serviceTiers").and_then(Value::as_array) else {
        return Vec::new();
    };
    tiers
        .iter()
        .filter_map(|tier| {
            let Some(value) = string_field(tier, "id") else {
                return None;
            };
            Some(AgentConfigChoice {
                name: match string_field(tier, "name") {
                    Some(name) => name,
                    None => value.clone(),
                },
                value,
                description: string_field(tier, "description"),
            })
        })
        .collect()
}

fn effort_option(efforts: &[String], current: Option<String>) -> AgentConfigOption {
    AgentConfigOption {
        id: "reasoning_effort".to_string(),
        name: "Reasoning effort".to_string(),
        description: None,
        category: Some("thought_level".to_string()),
        current_value: current.filter(|value| efforts.contains(value)),
        choices: efforts
            .iter()
            .map(|effort| AgentConfigChoice {
                value: effort.clone(),
                name: capitalize(effort),
                description: None,
            })
            .collect(),
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Sign-in state and account from `account/read`.
fn apply_account(result: &Value, probe: &mut AgentProbe) {
    match result.get("account").filter(|account| account.is_object()) {
        Some(account) => {
            probe.auth_state = AgentAuthState::Authenticated;
            let email = string_field(account, "email");
            let plan = string_field(account, "planType");
            let label = match (&email, str_field(account, "type")) {
                (Some(email), _) => email.clone(),
                (None, Some("apiKey")) => "API key".to_string(),
                (None, _) => "ChatGPT account".to_string(),
            };
            probe.account = Some(AgentAccount {
                label,
                email,
                organization: string_field(account, "workspaceName"),
                plan,
            });
        }
        None => {
            let requires_auth =
                result.get("requiresOpenaiAuth").and_then(Value::as_bool) == Some(true);
            probe.auth_state = if requires_auth {
                AgentAuthState::Unauthenticated
            } else {
                AgentAuthState::Unknown
            };
        }
    }
}

/// Asks `codex app-server` for its models, efforts and account, then stops it.
pub(crate) async fn probe_codex_until_cancelled(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    store: &CoreStore,
    cwd: &Path,
    cancel: watch::Receiver<bool>,
) -> AgentProbe {
    let mut probe = AgentProbe {
        agent_id: agent.id.clone(),
        probed_at_ms: now_epoch_ms(),
        agent_name: Some("Codex".to_string()),
        agent_version: None,
        config_options: Vec::new(),
        model_config_options: BTreeMap::new(),
        slash_commands: Vec::new(),
        auth_state: AgentAuthState::Unknown,
        account: None,
        auth_methods: vec![AgentAuthMethod {
            id: "codex-login".to_string(),
            name: "Sign in with ChatGPT".to_string(),
            description: Some("Runs `codex login`".to_string()),
            kind: AgentAuthMethodKind::Terminal,
            command: agent.command.clone(),
            args: vec!["login".to_string()],
        }],
        can_logout: true,
        error: None,
        usage_limits: None,
    };
    let steps = async {
        let mut client = match ShortClient::spawn(agent, env, cwd, store).await {
            Ok(client) => client,
            Err(err) => return Err(err),
        };
        let models = client.request("model/list", json!({})).await;
        let account = client.request("account/read", json!({})).await;
        client.process.terminate(store).await;
        Ok((models, account))
    };
    let outcome = tokio::select! {
        finished = tokio::time::timeout(PROBE_TIMEOUT, steps) => match finished {
            Ok(result) => result,
            Err(_) => Err("Timed out waiting for Codex".to_string()),
        },
        _ = wait_for_cancel(cancel) => Err("KingsCode is shutting down".to_string()),
    };
    match outcome {
        Ok((models, account)) => {
            match models {
                Ok(result) => {
                    let data = match result.get("data").and_then(Value::as_array) {
                        Some(data) => data.clone(),
                        None => Vec::new(),
                    };
                    let (options, per_model) = model_options(&data);
                    probe.config_options = options;
                    probe.model_config_options = per_model;
                }
                Err(err) => probe.error = Some(format!("Codex could not list models: {err}")),
            }
            match account {
                Ok(result) => apply_account(&result, &mut probe),
                Err(err) => debug!(error = %err, "Codex account/read failed"),
            }
        }
        Err(err) => probe.error = Some(err),
    }
    probe.usage_limits = crate::probe::codex_usage_limits(agent, env).await;
    probe
}

/// Signs Codex out with `codex logout`.
pub(crate) async fn logout_codex(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    cwd: &Path,
) -> Result<(), String> {
    let mut command = kingscode_env::shell::resolved_tokio_command(&agent.command, env);
    command
        .arg("logout")
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(PROBE_TIMEOUT, command.output()).await {
        Ok(Ok(output)) if output.status.success() => Ok(()),
        Ok(Ok(output)) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(if stderr.is_empty() {
                "codex logout failed".to_string()
            } else {
                stderr
            })
        }
        Ok(Err(err)) => Err(format!("failed to run '{} logout': {err}", agent.command)),
        Err(_) => Err("Timed out signing out of Codex".to_string()),
    }
}

/// Runs one prompt in a throwaway, read-only Codex thread and returns the JSON object matching
/// `schema`. Effort defaults to low: these are short structured answers.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_codex_json_until_cancelled(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    store: &CoreStore,
    cwd: &Path,
    model: Option<&str>,
    config_values: &[AgentConfigValue],
    prompt: &str,
    schema: &Value,
    cancel: watch::Receiver<bool>,
) -> Result<Value, String> {
    let effort = match requested_effort(config_values) {
        Some(effort) => effort,
        None => TEXT_GENERATION_DEFAULT_EFFORT.to_string(),
    };
    let model = requested_model(model);
    let steps = async {
        let mut client = match ShortClient::spawn(agent, env, cwd, store).await {
            Ok(client) => client,
            Err(err) => return Err(err),
        };
        let reply = async {
            let mut thread = json!({
                "cwd": cwd.to_string_lossy(),
                "ephemeral": true,
                "approvalPolicy": "never",
                "sandbox": "read-only",
            });
            if let Some(ref model) = model {
                set_field(&mut thread, "model", json!(model));
            }
            let opened = match client.request("thread/start", thread).await {
                Ok(opened) => opened,
                Err(err) => return Err(err),
            };
            let Some(thread_id) = opened.pointer("/thread/id").and_then(Value::as_str) else {
                return Err("Codex did not open a thread".to_string());
            };
            let mut turn = json!({
                "threadId": thread_id,
                "input": [{ "type": "text", "text": prompt, "text_elements": [] }],
                "effort": effort,
                "outputSchema": schema,
            });
            if let Some(ref model) = model {
                set_field(&mut turn, "model", json!(model));
            }
            if let Err(err) = client.request("turn/start", turn).await {
                return Err(err);
            }
            client.wait_for_turn().await
        }
        .await;
        client.process.terminate(store).await;
        reply
    };
    let text = tokio::select! {
        finished = tokio::time::timeout(TEXT_GENERATION_TIMEOUT, steps) => match finished {
            Ok(result) => result,
            Err(_) => Err(format!(
                "Timed out after {}s waiting for Codex",
                TEXT_GENERATION_TIMEOUT.as_secs()
            )),
        },
        _ = wait_for_cancel(cancel) => Err("KingsCode is shutting down".to_string()),
    };
    match text {
        Ok(text) => match serde_json::from_str::<Value>(text.trim()) {
            Ok(value) => Ok(value),
            Err(err) => Err(format!("Codex did not return JSON: {err}")),
        },
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_codex_cli_runs_the_app_server() {
        assert!(is_codex_cli_command("codex"));
        assert!(is_codex_cli_command("/opt/homebrew/bin/codex"));
        assert!(is_codex_cli_command("C:\\tools\\codex.exe"));
        assert!(is_codex_cli_command(
            "C:\\Users\\me\\AppData\\Roaming\\npm\\codex.cmd"
        ));
        assert!(is_codex_cli_command("C:\\tools\\CODEX.BAT"));
        assert!(!is_codex_cli_command("codex-acp"));
        assert!(!is_codex_cli_command("/usr/local/bin/codex-acp"));
        assert!(!is_codex_cli_command("claude"));
        assert_eq!(
            app_server_args(&["-c".to_string(), "a=1".to_string()]),
            vec!["app-server", "-c", "a=1"]
        );
    }

    #[test]
    fn retry_messages_and_resume_errors() {
        assert_eq!(
            retry_progress("Reconnecting... 2/5 (stream disconnected)"),
            Some((2, Some(5)))
        );
        assert_eq!(retry_progress("stream disconnected"), None);
        assert!(is_unresumable_thread_error(
            "no rollout found for thread id 01a2"
        ));
        assert!(is_unresumable_thread_error(
            "invalid session id: invalid character"
        ));
        assert!(!is_unresumable_thread_error(
            "thread/resume.runtimeWorkspaceRoots requires experimentalApi capability"
        ));
    }

    #[test]
    fn approval_replies_match_each_request() {
        assert_eq!(
            ApprovalKind::Command.reply(true),
            json!({ "decision": "accept" })
        );
        assert_eq!(
            ApprovalKind::FileChange.cancel_reply(),
            json!({ "decision": "cancel" })
        );
        assert_eq!(
            ApprovalKind::McpTool.reply(false),
            json!({ "action": "decline" })
        );
        let requested = json!({ "network": { "enabled": true } });
        let permissions = ApprovalKind::Permissions {
            requested: requested.clone(),
        };
        assert_eq!(
            permissions.reply(true),
            json!({ "permissions": requested, "scope": "turn" })
        );
        assert_eq!(
            permissions.reply(false),
            json!({ "permissions": {}, "scope": "turn" })
        );
        assert!(is_mcp_tool_approval(
            &json!({ "_meta": { "codex_approval_kind": "mcp_tool_call" } })
        ));
        assert!(!is_mcp_tool_approval(&json!({ "message": "Your name?" })));
        let (card, fields) = secret_card(&[
            json!({ "id": "api.token", "header": "Token", "question": "API token?", "isSecret": true }),
            json!({ "id": "region", "header": "Region", "question": "Which region?", "isSecret": false,
                "options": [{ "label": "us" }, { "label": "eu" }] }),
        ]);
        assert_eq!(
            card.pointer("/x-kingscode-secret/fields"),
            Some(&json!([
                { "name": "api_token", "label": "Token", "secret": true },
                { "name": "region", "label": "Region", "placeholder": "us / eu", "secret": false },
            ]))
        );
        assert_eq!(
            card.pointer("/x-kingscode-secret/delivery"),
            Some(&json!("agent"))
        );
        let values: HashMap<String, String> = [
            ("api_token".to_string(), "abc".to_string()),
            ("region".to_string(), "eu".to_string()),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            secret_answers(&fields, &values),
            Ok(json!({ "answers": {
                "api.token": { "answers": ["abc"] }, "region": { "answers": ["eu"] } } }))
        );
        let missing: HashMap<String, String> = [("api_token".to_string(), "abc".to_string())]
            .into_iter()
            .collect();
        assert!(secret_answers(&fields, &missing).is_err());
    }

    #[test]
    fn effort_and_model_requests() {
        let values = |id: &str, value: &str| {
            vec![AgentConfigValue {
                config_id: id.to_string(),
                value: value.to_string(),
            }]
        };
        assert_eq!(
            requested_effort(&values("reasoning_effort", "high")).as_deref(),
            Some("high")
        );
        assert_eq!(
            requested_effort(&values("reasoningEffort", "low")).as_deref(),
            Some("low")
        );
        assert_eq!(requested_effort(&values("mode", "agent")), None);
        assert_eq!(
            requested_service_tier(&values("serviceTier", "priority")),
            Some(json!("priority"))
        );
        // Normal sends `null`, which clears a tier an earlier turn set.
        assert_eq!(
            requested_service_tier(&values("serviceTier", "default")),
            Some(Value::Null)
        );
        assert_eq!(requested_service_tier(&values("mode", "agent")), None);
        assert_eq!(requested_model(Some("default")), None);
        assert_eq!(
            requested_model(Some(" gpt-6-luna ")).as_deref(),
            Some("gpt-6-luna")
        );
    }

    #[test]
    fn prompt_input_sends_images_and_lists_other_files() {
        let attachment = |name: &str, mime: &str, size: u64| AttachmentRef {
            id: name.to_string(),
            name: name.to_string(),
            mime_type: mime.to_string(),
            size_bytes: size,
            path: Some(format!("/tmp/{name}")),
        };
        let input = turn_input(
            "look",
            &[
                attachment("a.png", "image/png", 10),
                attachment("b.pdf", "application/pdf", 10),
            ],
        );
        let items = match input.as_array() {
            Some(items) => items.clone(),
            None => Vec::new(),
        };
        assert_eq!(items.len(), 2);
        let text = items
            .first()
            .and_then(|item| item.get("text"))
            .and_then(Value::as_str);
        assert!(text.is_some_and(|text| text.contains("b.pdf") && !text.contains("a.png")));
        assert_eq!(
            items.get(1),
            Some(&json!({ "type": "localImage", "path": "/tmp/a.png" }))
        );
    }

    #[test]
    fn tool_items_become_timeline_calls() {
        let command = json!({ "type": "commandExecution", "id": "c1", "command": "ls -la", "cwd": "/w", "status": "inProgress" });
        let Some((title, kind, input)) = tool_call_for(&command) else {
            panic!("expected a tool call");
        };
        assert_eq!((title.as_str(), kind), ("ls -la", "execute"));
        assert_eq!(input.get("command"), Some(&json!("ls -la")));

        let edit = json!({ "type": "fileChange", "id": "f1", "status": "inProgress",
            "changes": [{ "path": "/w/a.rs", "kind": { "type": "update" }, "diff": "@@ -1 +1 @@" }] });
        let Some((title, kind, _)) = tool_call_for(&edit) else {
            panic!("expected a tool call");
        };
        assert_eq!((title.as_str(), kind), ("Edit /w/a.rs", "edit"));

        let mcp = json!({ "type": "mcpToolCall", "id": "m1", "server": "kingscode", "tool": "send_to_user", "arguments": {} });
        assert_eq!(
            tool_call_for(&mcp).map(|(title, _, _)| title).as_deref(),
            Some("mcp__kingscode__send_to_user")
        );
        assert!(tool_call_for(&json!({ "type": "agentMessage", "id": "x" })).is_none());

        let done =
            json!({ "type": "commandExecution", "status": "declined", "aggregatedOutput": null });
        let mut streamed = StreamedOutput::new(MAX_TOOL_OUTPUT_BYTES);
        streamed.push_str("partial");
        assert_eq!(
            tool_result_for(&done, Some(streamed)),
            ("failed".to_string(), Some("partial".to_string()))
        );
        let mcp_done = json!({ "type": "mcpToolCall", "status": "completed",
            "result": { "content": [{ "type": "text", "text": "sent" }] } });
        assert_eq!(
            tool_result_for(&mcp_done, None),
            ("completed".to_string(), Some("sent".to_string()))
        );
    }

    #[test]
    fn streamed_command_output_is_capped_while_streaming_like_at_completion() {
        let delta = "line of output with ünïcödé and 😀\n";
        let mut streamed = StreamedOutput::new(MAX_TOOL_OUTPUT_BYTES);
        let mut whole = String::new();
        for _ in 0..20_000 {
            streamed.push_str(delta);
            whole.push_str(delta);
        }
        let done = json!({ "type": "commandExecution", "status": "completed" });
        let (status, output) = tool_result_for(&done, Some(streamed));
        assert_eq!(status, "completed");
        assert_eq!(output, Some(truncate_middle(whole, MAX_TOOL_OUTPUT_BYTES)));
    }

    #[test]
    fn questions_round_trip_through_a_form() {
        let questions = vec![
            json!({ "id": "q1", "header": "Color", "question": "Pick one", "isOther": false, "isSecret": false,
                "options": [{ "label": "Red", "description": "" }, { "label": "Blue", "description": "" }] }),
            json!({ "id": "q2", "header": "Name", "question": "Your name?", "isOther": true, "isSecret": false, "options": [] }),
        ];
        let schema = questions_schema(&questions);
        assert_eq!(
            schema.pointer("/properties/q1/oneOf/1/const"),
            Some(&json!("Blue"))
        );
        assert_eq!(
            schema.pointer("/properties/q1/description"),
            Some(&json!("Pick one"))
        );
        assert!(schema.pointer("/properties/q2/oneOf").is_none());
        let answers = questions_answers(
            &["q1".to_string(), "q2".to_string()],
            Some(&json!({ "q1": "Blue", "q2": "Ada" })),
        );
        assert_eq!(
            answers,
            json!({ "answers": { "q1": { "answers": ["Blue"] }, "q2": { "answers": ["Ada"] } } })
        );
    }

    #[test]
    fn models_yield_model_and_effort_options() {
        let (options, per_model) = model_options(&[
            json!({ "id": "gpt-6-luna", "model": "gpt-6-luna", "displayName": "GPT-6 Luna", "isDefault": true, "hidden": false,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [{ "reasoningEffort": "low" }, { "reasoningEffort": "medium" }, { "reasoningEffort": "high" }] }),
            json!({ "id": "old", "model": "old", "displayName": "Old", "isDefault": false, "hidden": true }),
            json!({ "id": "gpt-6.3-astra", "model": "gpt-6.3-astra", "displayName": "GPT-6.3-Astra",
                "defaultReasoningEffort": "low",
                "supportedReasoningEfforts": [{ "reasoningEffort": "low" }, { "reasoningEffort": "high" }],
                "serviceTiers": [{ "id": "priority", "name": "Fast", "description": "2x speed, increased usage" }],
                "defaultServiceTier": null }),
        ]);
        let ids: Vec<&str> = options.iter().map(|option| option.id.as_str()).collect();
        assert_eq!(ids, vec!["model", "reasoning_effort"]);
        assert_eq!(
            options
                .first()
                .and_then(|option| option.current_value.as_deref()),
            Some("gpt-6-luna")
        );
        assert_eq!(
            options
                .get(1)
                .and_then(|option| option.current_value.as_deref()),
            Some("medium")
        );
        assert_eq!(per_model.len(), 2);
        // Only a model with service tiers gets a speed option, after its effort.
        let ids_for = |model: &str| -> Vec<String> {
            match per_model.get(model) {
                Some(options) => options.iter().map(|option| option.id.clone()).collect(),
                None => Vec::new(),
            }
        };
        assert_eq!(ids_for("gpt-6-luna"), vec!["reasoning_effort"]);
        assert_eq!(
            ids_for("gpt-6.3-astra"),
            vec!["reasoning_effort", "serviceTier"]
        );
        let Some(speed) = per_model
            .get("gpt-6.3-astra")
            .and_then(|options| options.get(1))
        else {
            panic!("gpt-6.3-astra has no speed option");
        };
        let choices: Vec<(&str, &str)> = speed
            .choices
            .iter()
            .map(|choice| (choice.value.as_str(), choice.name.as_str()))
            .collect();
        assert_eq!(choices, vec![("default", "Normal"), ("priority", "Fast")]);
        assert_eq!(speed.current_value.as_deref(), Some("default"));
    }

    #[test]
    fn signed_in_accounts_are_reported() {
        let mut probe = AgentProbe {
            agent_id: "codex".to_string(),
            probed_at_ms: 0,
            agent_name: None,
            agent_version: None,
            config_options: Vec::new(),
            model_config_options: BTreeMap::new(),
            slash_commands: Vec::new(),
            auth_state: AgentAuthState::Unknown,
            account: None,
            auth_methods: Vec::new(),
            can_logout: true,
            error: None,
            usage_limits: None,
        };
        apply_account(
            &json!({ "account": { "type": "chatgpt", "email": "a@b.c", "planType": "plus" }, "requiresOpenaiAuth": true }),
            &mut probe,
        );
        assert_eq!(probe.auth_state, AgentAuthState::Authenticated);
        assert_eq!(
            probe.account.as_ref().map(|account| account.label.as_str()),
            Some("a@b.c")
        );
        apply_account(
            &json!({ "account": null, "requiresOpenaiAuth": true }),
            &mut probe,
        );
        assert_eq!(probe.auth_state, AgentAuthState::Unauthenticated);
    }
}
