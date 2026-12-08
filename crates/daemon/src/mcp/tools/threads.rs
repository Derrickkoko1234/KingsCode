//! Thread tools: list, read, launch, message and interrupt threads.
//!
//! They call the same RPC handlers the UI uses (`thread.list`, `thread.create`, `turn.queue_add`,
//! `turn.interrupt`), so every rule of those paths (worktrees, busy checks, queueing) applies.
//! Scope: only threads in the caller's own project. A launched thread never gets more runtime
//! permission than its launcher, and there is no tool that deletes anything.

use std::sync::Arc;

use kingscode_protocol::{Thread, ThreadStatus};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{ToolContext, ToolResult, ToolSpec, model_choice, optional_text, required_text};
use crate::DaemonState;
use crate::ws::{self, ConnectionSubscriptions};

pub(super) const MAX_ID_CHARS: usize = 128;
pub(super) const MAX_TITLE_CHARS: usize = 120;
pub(super) const MAX_MODEL_CHARS: usize = 200;
pub(super) const MAX_REF_CHARS: usize = 200;
/// Longest prompt or message one call may send.
pub(super) const MAX_PROMPT_CHARS: usize = 20_000;
pub(super) const DEFAULT_LIST_LIMIT: usize = 25;
pub(super) const MAX_LIST_LIMIT: usize = 100;
pub(super) const DEFAULT_READ_LIMIT: usize = 20;
/// Longest message text `thread_read` returns per message.
const MAX_READ_TEXT_CHARS: usize = 4_000;

const OUT_OF_SCOPE: &str = "That thread does not exist in this thread's project";

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "thread_list",
            description: "List the threads in this thread's project, newest first.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "includeArchived": { "type": "boolean", "description": "Include archived threads. Default false." },
                    "limit": {
                        "type": "integer", "minimum": 1, "maximum": MAX_LIST_LIMIT,
                        "description": "How many threads to return. Default 25.",
                    },
                },
            }),
        },
        ToolSpec {
            name: "thread_read",
            description: "Read the most recent messages of a thread in this project, oldest first. Page backwards with beforeSeq.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "threadId": { "type": "string", "maxLength": MAX_ID_CHARS },
                    "limit": {
                        "type": "integer", "minimum": 1, "maximum": 50,
                        "description": "How many messages. Default 20.",
                    },
                    "beforeSeq": {
                        "type": "integer", "minimum": 1,
                        "description": "Only messages older than this position (the `nextBeforeSeq` of the previous page).",
                    },
                },
                "required": ["threadId"],
            }),
        },
        ToolSpec {
            name: "thread_launch",
            description: "Start a new thread in this project with a prompt, optionally on another agent or model. It never has more permissions than this thread. Without worktree it works in the project folder alongside other threads there; set worktree to true to keep its changes apart.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "maxLength": MAX_PROMPT_CHARS, "description": "The first message of the new thread." },
                    "title": { "type": "string", "maxLength": MAX_TITLE_CHARS },
                    "agentId": { "type": "string", "maxLength": MAX_ID_CHARS, "description": "Which agent runs it (for example \"claude-code\", \"codex\", \"opencode\"). Defaults to the app's default agent." },
                    "model": { "type": "string", "maxLength": MAX_MODEL_CHARS, "description": "A `models[].id` the agent offers, from `orchestrator_capabilities`." },
                    "options": model_choice::options_schema(),
                    "worktree": { "type": "boolean", "description": "Run it in its own git worktree. Default false." },
                    "baseRef": { "type": "string", "maxLength": MAX_REF_CHARS, "description": "Git ref a worktree starts from (with worktree: true)." },
                },
                "required": ["prompt"],
            }),
        },
        ToolSpec {
            name: "thread_send",
            description: "Send a message to another thread in this project. It starts right away when that thread is idle and is queued behind its current turn otherwise.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "threadId": { "type": "string", "maxLength": MAX_ID_CHARS },
                    "message": { "type": "string", "maxLength": MAX_PROMPT_CHARS },
                },
                "required": ["threadId", "message"],
            }),
        },
        ToolSpec {
            name: "thread_interrupt",
            description: "Interrupt the running turn of another thread in this project.",
            input_schema: json!({
                "type": "object",
                "properties": { "threadId": { "type": "string", "maxLength": MAX_ID_CHARS } },
                "required": ["threadId"],
            }),
        },
    ]
}

/// Runs a UI RPC handler for the tool, returning its result or a readable failure.
pub(super) async fn rpc(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    // These methods open no subscriptions, so the channel and bookkeeping stay unused.
    let (out_tx, _out_rx) = mpsc::channel(1);
    let subs = ConnectionSubscriptions::new();
    let reply_tx = out_tx.downgrade();
    match ws::dispatch_rpc(state, method, params, &reply_tx, &subs, 0).await {
        Ok(value) => Ok(value),
        Err(err) => Err(format!("{}: {}", err.code, err.message)),
    }
}

/// The thread `id` when it exists in the caller's project. A thread elsewhere answers exactly
/// like a missing one.
async fn thread_in_scope(ctx: &ToolContext, id: &str) -> Result<Thread, String> {
    match ctx.state.store.get_thread(id).await {
        Ok(thread) if thread.project_id == ctx.session.project_id => Ok(thread),
        _ => Err(OUT_OF_SCOPE.to_string()),
    }
}

pub(super) fn thread_id_arg(args: &Value) -> Result<String, String> {
    required_text(args, "threadId", MAX_ID_CHARS)
}

pub(super) fn limit_arg(args: &Value, default: usize, max: usize) -> Result<usize, String> {
    match args.get("limit") {
        None | Some(Value::Null) => Ok(default),
        Some(value) => match value.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if (1..=max).contains(&n) => Ok(n),
            _ => Err(format!("`limit` must be a whole number from 1 to {max}")),
        },
    }
}

pub(super) fn bool_arg(args: &Value, key: &str, default: bool) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(format!("`{key}` must be a boolean")),
    }
}

fn status_name(status: ThreadStatus) -> &'static str {
    match status {
        ThreadStatus::Idle => "idle",
        ThreadStatus::SetupRunning => "setup_running",
        ThreadStatus::SetupFailed => "setup_failed",
        ThreadStatus::Running => "running",
        ThreadStatus::WaitingApproval => "waiting_approval",
        ThreadStatus::WorktreeMissing => "worktree_missing",
        ThreadStatus::Error => "error",
    }
}

fn thread_summary(thread: &Thread, current_thread_id: Option<&str>) -> Value {
    let mut summary = json!({
        "threadId": thread.id,
        "title": thread.title,
        "status": status_name(thread.status),
        "agentId": thread.provider_agent_id,
        "model": thread.model,
        "archived": thread.archived,
        "updatedAtMs": thread.updated_at_ms,
    });
    if let Some(id) = current_thread_id
        && let Some(fields) = summary.as_object_mut()
    {
        fields.insert("isThisThread".to_string(), json!(thread.id == id));
    }
    summary
}

fn truncated(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(max_chars).collect();
    cut.push_str("… [truncated]");
    cut
}

pub(super) async fn thread_list(ctx: &ToolContext, args: &Value) -> ToolResult {
    let include_archived = match bool_arg(args, "includeArchived", false) {
        Ok(flag) => flag,
        Err(message) => return ToolResult::Err(message),
    };
    let limit = match limit_arg(args, DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT) {
        Ok(limit) => limit,
        Err(message) => return ToolResult::Err(message),
    };
    list_project_threads(
        &ctx.state,
        &ctx.session.project_id,
        Some(&ctx.session.thread_id),
        include_archived,
        limit,
    )
    .await
}

pub(super) async fn list_project_threads(
    state: &DaemonState,
    project_id: &str,
    current_thread_id: Option<&str>,
    include_archived: bool,
    limit: usize,
) -> ToolResult {
    let threads = match state
        .store
        .list_threads(Some(project_id), include_archived)
        .await
    {
        Ok(threads) => threads,
        Err(err) => {
            return ToolResult::Err(match current_thread_id {
                Some(_) => format!("Could not list threads: {err}"),
                None => "Could not list threads.".to_string(),
            });
        }
    };
    let listed: Vec<Value> = threads
        .iter()
        .take(limit)
        .map(|thread| thread_summary(thread, current_thread_id))
        .collect();
    ToolResult::Ok(json!({ "threads": listed, "total": threads.len() }))
}

pub(super) fn before_seq_arg(args: &Value) -> Result<Option<i64>, String> {
    match args.get("beforeSeq") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_i64() {
            Some(seq) if seq >= 1 => Ok(Some(seq)),
            _ => Err("`beforeSeq` must be a positive whole number".to_string()),
        },
    }
}

pub(super) async fn thread_read(ctx: &ToolContext, args: &Value) -> ToolResult {
    let thread_id = match thread_id_arg(args) {
        Ok(id) => id,
        Err(message) => return ToolResult::Err(message),
    };
    let limit = match limit_arg(args, DEFAULT_READ_LIMIT, 50) {
        Ok(limit) => limit,
        Err(message) => return ToolResult::Err(message),
    };
    let before_seq = match before_seq_arg(args) {
        Ok(seq) => seq,
        Err(message) => return ToolResult::Err(message),
    };
    let thread = match thread_in_scope(ctx, &thread_id).await {
        Ok(thread) => thread,
        Err(message) => return ToolResult::Err(message),
    };
    read_thread_messages(
        &ctx.state,
        &thread,
        Some(&ctx.session.thread_id),
        before_seq,
        limit,
    )
    .await
}

pub(super) async fn read_thread_messages(
    state: &DaemonState,
    thread: &Thread,
    current_thread_id: Option<&str>,
    before_seq: Option<i64>,
    limit: usize,
) -> ToolResult {
    let messages = match state
        .store
        .recent_thread_messages(&thread.id, before_seq, limit)
        .await
    {
        Ok(messages) => messages,
        Err(err) => {
            return ToolResult::Err(match current_thread_id {
                Some(_) => format!("Could not read the thread: {err}"),
                None => "Could not read the thread.".to_string(),
            });
        }
    };
    let next_before_seq = if messages.len() == limit {
        messages.first().map(|message| message.seq)
    } else {
        None
    };
    let messages: Vec<Value> = messages
        .iter()
        .map(|message| {
            json!({
                "seq": message.seq,
                "role": message.role,
                "text": if current_thread_id.is_some() {
                    truncated(&message.text, MAX_READ_TEXT_CHARS)
                } else {
                    message.text.chars().take(MAX_READ_TEXT_CHARS).collect::<String>()
                },
                "createdAtMs": message.created_at_ms,
            })
        })
        .collect();
    ToolResult::Ok(json!({
        "thread": thread_summary(thread, current_thread_id),
        "messages": messages,
        "nextBeforeSeq": next_before_seq,
    }))
}

pub(super) async fn thread_launch(ctx: &ToolContext, args: &Value) -> ToolResult {
    let prompt = match required_text(args, "prompt", MAX_PROMPT_CHARS) {
        Ok(prompt) => prompt,
        Err(message) => return ToolResult::Err(message),
    };
    let title = match optional_text(args, "title", MAX_TITLE_CHARS) {
        Ok(title) => title,
        Err(message) => return ToolResult::Err(message),
    };
    let agent_id = match optional_text(args, "agentId", MAX_ID_CHARS) {
        Ok(agent_id) => agent_id,
        Err(message) => return ToolResult::Err(message),
    };
    let model = match optional_text(args, "model", MAX_MODEL_CHARS) {
        Ok(model) => model,
        Err(message) => return ToolResult::Err(message),
    };
    let base_ref = match optional_text(args, "baseRef", MAX_REF_CHARS) {
        Ok(base_ref) => base_ref,
        Err(message) => return ToolResult::Err(message),
    };
    let worktree = match bool_arg(args, "worktree", false) {
        Ok(flag) => flag,
        Err(message) => return ToolResult::Err(message),
    };
    let options = match model_choice::parse_options_arg(args.get("options")) {
        Ok(options) => options,
        Err(message) => return ToolResult::Err(message),
    };
    let state = &ctx.state;
    let parent = match state.store.get_thread(&ctx.session.thread_id).await {
        Ok(parent) => parent,
        Err(_) => return ToolResult::Err("This thread no longer exists".to_string()),
    };
    let settings = match state.store.get_settings().await {
        Ok(settings) => settings,
        Err(err) => return ToolResult::Err(format!("Could not read settings: {err}")),
    };
    if let Some(agent_id) = &agent_id {
        let known = settings
            .acp_agents
            .iter()
            .any(|agent| agent.enabled && agent.id == *agent_id);
        if !known {
            return ToolResult::Err(format!("`{agent_id}` is not an enabled agent"));
        }
    }
    // Without `agentId`, `thread.create` uses the app's default agent.
    let target_agent = match agent_id.as_deref() {
        Some(agent_id) => agent_id,
        None => settings.default_agent_id.as_str(),
    };
    let selection =
        match model_choice::check(state, &settings, target_agent, model.as_deref(), &options).await
        {
            Ok(selection) => selection,
            Err(message) => return ToolResult::Err(message),
        };
    let base_ref = if worktree { base_ref } else { None };
    let create = json!({
        "projectId": parent.project_id,
        "title": title,
        "providerAgentId": agent_id,
        "model": selection.model,
        "workspaceMode": if worktree { "worktree" } else { "local" },
        // Never more permission than the launcher has.
        "runtimeMode": parent.runtime_mode,
        "baseRef": base_ref,
    });
    let created = match rpc(state, "thread.create", create).await {
        Ok(created) => created,
        Err(message) => return ToolResult::Err(format!("Could not create the thread ({message})")),
    };
    let Some(new_thread_id) = created
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return ToolResult::Err("The thread was created without an id".to_string());
    };
    let sent = rpc(
        state,
        "turn.send",
        json!({
            "threadId": new_thread_id,
            "text": prompt,
            "configValues": selection.config_values,
        }),
    )
    .await;
    let mut started = serde_json::Map::new();
    started.insert("threadId".to_string(), json!(new_thread_id));
    started.insert("started".to_string(), json!(true));
    if let Some(model) = &selection.model {
        started.insert("model".to_string(), json!(model));
    }
    if !selection.config_values.is_empty() {
        started.insert(
            "options".to_string(),
            model_choice::options_json(&selection.config_values),
        );
    }
    match sent {
        Ok(_) => ToolResult::Ok(Value::Object(started)),
        Err(message) => ToolResult::Err(format!(
            "Created thread {new_thread_id} but could not start it ({message})"
        )),
    }
}

pub(super) async fn thread_send(ctx: &ToolContext, args: &Value) -> ToolResult {
    let thread_id = match thread_id_arg(args) {
        Ok(id) => id,
        Err(message) => return ToolResult::Err(message),
    };
    let message = match required_text(args, "message", MAX_PROMPT_CHARS) {
        Ok(message) => message,
        Err(message) => return ToolResult::Err(message),
    };
    if thread_id == ctx.session.thread_id {
        return ToolResult::Err("Use this thread's own turn to talk to itself".to_string());
    }
    let thread = match thread_in_scope(ctx, &thread_id).await {
        Ok(thread) => thread,
        Err(message) => return ToolResult::Err(message),
    };
    match rpc(
        &ctx.state,
        "turn.queue_add",
        json!({ "threadId": thread.id, "text": message }),
    )
    .await
    {
        Ok(result) => {
            let started = result.get("turn").is_some_and(|turn| !turn.is_null());
            ToolResult::Ok(json!({
                "threadId": thread.id,
                "delivery": if started { "started" } else { "queued" },
            }))
        }
        Err(message) => ToolResult::Err(format!("Could not send the message ({message})")),
    }
}

pub(super) async fn thread_interrupt(ctx: &ToolContext, args: &Value) -> ToolResult {
    let thread_id = match thread_id_arg(args) {
        Ok(id) => id,
        Err(message) => return ToolResult::Err(message),
    };
    if thread_id == ctx.session.thread_id {
        return ToolResult::Err("A thread cannot interrupt itself".to_string());
    }
    let thread = match thread_in_scope(ctx, &thread_id).await {
        Ok(thread) => thread,
        Err(message) => return ToolResult::Err(message),
    };
    match rpc(
        &ctx.state,
        "turn.interrupt",
        json!({ "threadId": thread.id }),
    )
    .await
    {
        Ok(result) => ToolResult::Ok(json!({
            "threadId": thread.id,
            "interrupted": result.get("interrupted").and_then(Value::as_bool).is_some_and(|flag| flag),
        })),
        Err(message) => ToolResult::Err(format!("Could not interrupt the thread ({message})")),
    }
}
