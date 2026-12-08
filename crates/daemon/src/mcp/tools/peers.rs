//! Separate inbound peer tools and local tools that can call an outbound link.

use std::sync::Arc;

use kingscode_core::PeerThreadOrigin;
use kingscode_core::queue::NewQueuedMessage;
use kingscode_protocol::{
    InteractionMode, RuntimeMode, ThreadCreateParams, TurnStatus, WorkspaceMode,
};
use serde_json::{Value, json};

use super::delegation::runtime_mode_rank;
use super::threads::{
    DEFAULT_LIST_LIMIT, DEFAULT_READ_LIMIT, MAX_ID_CHARS, MAX_LIST_LIMIT, MAX_MODEL_CHARS,
    MAX_PROMPT_CHARS, MAX_REF_CHARS, MAX_TITLE_CHARS, before_seq_arg, bool_arg, limit_arg,
    list_project_threads, read_thread_messages, thread_id_arg,
};
use super::{ToolContext, ToolResult, ToolSpec, model_choice, optional_text, required_text};
use crate::DaemonState;
use crate::auth_scope::AuthScope;
use crate::peer_access::{
    PeerAccess, PeerPrincipal, PeerWorkspace, recheck_peer_thread, require_peer_project,
    require_peer_thread,
};
use crate::peer_links::{call_peer_mcp, discover_peers, mode_literal, request_link};

const PROJECT_MISSING: &str = "The project does not exist or is outside this peer grant.";
const THREAD_MISSING: &str = "The thread was not found.";
const MODE_HEADER_REQUIRED: &str = "A valid T3-Mode-Limit is required for peer mutations.";

#[derive(Clone, Copy)]
enum ThreadTool {
    List,
    Read,
    Launch,
    Send,
}

impl ThreadTool {
    fn resolve(name: &str) -> Option<Self> {
        match name {
            "thread_list" => Some(Self::List),
            "thread_read" => Some(Self::Read),
            "thread_launch" => Some(Self::Launch),
            "thread_send" => Some(Self::Send),
            _ => None,
        }
    }

    fn is_write(self) -> bool {
        matches!(self, Self::Launch | Self::Send)
    }

    fn docs(self, outbound: bool) -> (&'static str, &'static str) {
        match (self, outbound) {
            (Self::List, false) => (
                "thread_list",
                "List threads in a project allowed by this peer link.",
            ),
            (Self::Read, false) => (
                "thread_read",
                "Read recent messages in an allowed thread, oldest first. Page backwards with beforeSeq.",
            ),
            (Self::Launch, false) => (
                "thread_launch",
                "Launch a thread with its first prompt in an allowed project. Worktree defaults to true.",
            ),
            (Self::Send, false) => (
                "thread_send",
                "Send or queue a message to a thread created by this peer credential.",
            ),
            (Self::List, true) => (
                "peer_thread_list",
                "List threads in a linked environment's allowed project.",
            ),
            (Self::Read, true) => (
                "peer_thread_read",
                "Read recent messages in a linked thread, oldest first. Page backwards with beforeSeq.",
            ),
            (Self::Launch, true) => (
                "peer_thread_launch",
                "Launch a thread with its first prompt in a linked environment. Worktree defaults to true.",
            ),
            (Self::Send, true) => (
                "peer_thread_send",
                "Send or queue a message to a linked thread created with this link.",
            ),
        }
    }
}

fn thread_specs(outbound: bool, write: bool) -> Vec<ToolSpec> {
    super::threads::specs()
        .into_iter()
        .filter_map(|mut spec| {
            let tool = ThreadTool::resolve(spec.name);
            let Some(tool) = tool else {
                return None;
            };
            if tool.is_write() && !write {
                return None;
            }
            (spec.name, spec.description) = tool.docs(outbound);
            let Some(properties) = spec
                .input_schema
                .get_mut("properties")
                .and_then(Value::as_object_mut)
            else {
                return None;
            };
            let mut required = Vec::new();
            if outbound {
                properties.insert(
                    "environmentId".to_string(),
                    json!({"type": "string", "maxLength": MAX_ID_CHARS}),
                );
                required.push("environmentId");
            }
            match tool {
                ThreadTool::List | ThreadTool::Launch => {
                    properties.insert(
                        "projectId".to_string(),
                        json!({"type": "string", "maxLength": MAX_ID_CHARS}),
                    );
                    required.push("projectId");
                    if matches!(tool, ThreadTool::Launch) {
                        properties.insert(
                            "worktree".to_string(),
                            json!({"type": "boolean", "default": true}),
                        );
                        required.push("prompt");
                    }
                }
                ThreadTool::Read => required.push("threadId"),
                ThreadTool::Send => required.extend(["threadId", "message"]),
            }
            let Some(schema) = spec.input_schema.as_object_mut() else {
                return None;
            };
            schema.insert("required".to_string(), json!(required));
            Some(spec)
        })
        .collect()
}

pub(super) fn outbound_specs(write: bool) -> Vec<ToolSpec> {
    let mut specs = thread_specs(true, write);
    specs.extend([
        ToolSpec {
            name: "peer_list",
            description: "List reachable linked KingsCode environments and their allowed projects.",
            input_schema: json!({"type": "object", "properties": {}}),
        },
        ToolSpec {
            name: "peer_link_request",
            description: "Ask the user to link a KingsCode environment. Never include a pairing credential.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "reason": {"type": "string", "maxLength": MAX_PROMPT_CHARS},
                    "url": {"type": "string", "maxLength": 2048},
                    "environmentId": {"type": "string", "maxLength": MAX_ID_CHARS},
                    "hint": {"type": "string", "maxLength": MAX_PROMPT_CHARS},
                    "requestedAccess": {"enum": ["read-only", "approval-required", "auto-accept-edits", "auto", "full-access"]},
                },
                "required": ["reason"]
            }),
        },
    ]);
    specs
}

/// Lists the tools allowed by this inbound peer grant.
pub(in crate::mcp) fn inbound_specs(principal: &PeerPrincipal) -> Vec<Value> {
    if !principal.has(AuthScope::OrchestrationRead) {
        return Vec::new();
    }
    let mut specs = thread_specs(false, principal.has(AuthScope::OrchestrationOperate));
    specs.push(ToolSpec {
        name: "project_list",
        description: "List only the projects that this peer link can access.",
        input_schema: json!({"type": "object", "properties": {}}),
    });
    specs.iter().map(ToolSpec::to_json).collect()
}

struct ListArgs {
    project_id: String,
    include_archived: bool,
    limit: usize,
}

struct ReadArgs {
    thread_id: String,
    before_seq: Option<i64>,
    limit: usize,
}

struct LaunchArgs {
    project_id: String,
    prompt: String,
    title: Option<String>,
    agent_id: Option<String>,
    model: Option<String>,
    workspace: WorkspaceMode,
    base_ref: Option<String>,
}

enum ThreadArgs {
    List(ListArgs),
    Read(ReadArgs),
    Launch(LaunchArgs),
    Send { thread_id: String, message: String },
}

fn launch_args(args: &Value) -> Result<ThreadArgs, String> {
    let project_id = match required_text(args, "projectId", MAX_ID_CHARS) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let prompt = match required_text(args, "prompt", MAX_PROMPT_CHARS) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let title = match optional_text(args, "title", MAX_TITLE_CHARS) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let agent_id = match optional_text(args, "agentId", MAX_ID_CHARS) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let model = match optional_text(args, "model", MAX_MODEL_CHARS) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let worktree = match bool_arg(args, "worktree", true) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let base_ref = match optional_text(args, "baseRef", MAX_REF_CHARS) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    if base_ref.is_some() && !worktree {
        return Err("`baseRef` requires a worktree.".to_string());
    }
    Ok(ThreadArgs::Launch(LaunchArgs {
        project_id,
        prompt,
        title,
        agent_id,
        model,
        workspace: if worktree {
            WorkspaceMode::Worktree
        } else {
            WorkspaceMode::Local
        },
        base_ref,
    }))
}

fn parse_args(tool: ThreadTool, args: &Value) -> Result<ThreadArgs, String> {
    match tool {
        ThreadTool::List => Ok(ThreadArgs::List(ListArgs {
            project_id: match required_text(args, "projectId", MAX_ID_CHARS) {
                Ok(value) => value,
                Err(err) => return Err(err),
            },
            include_archived: match bool_arg(args, "includeArchived", false) {
                Ok(value) => value,
                Err(err) => return Err(err),
            },
            limit: match limit_arg(args, DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT) {
                Ok(value) => value,
                Err(err) => return Err(err),
            },
        })),
        ThreadTool::Read => Ok(ThreadArgs::Read(ReadArgs {
            thread_id: match thread_id_arg(args) {
                Ok(value) => value,
                Err(err) => return Err(err),
            },
            before_seq: match before_seq_arg(args) {
                Ok(value) => value,
                Err(err) => return Err(err),
            },
            limit: match limit_arg(args, DEFAULT_READ_LIMIT, 50) {
                Ok(value) => value,
                Err(err) => return Err(err),
            },
        })),
        ThreadTool::Launch => launch_args(args),
        ThreadTool::Send => Ok(ThreadArgs::Send {
            thread_id: match thread_id_arg(args) {
                Ok(value) => value,
                Err(err) => return Err(err),
            },
            message: match required_text(args, "message", MAX_PROMPT_CHARS) {
                Ok(value) => value,
                Err(err) => return Err(err),
            },
        }),
    }
}

impl ThreadArgs {
    fn wire_args(&self) -> Value {
        match self {
            Self::List(args) => json!({
                "projectId": args.project_id, "includeArchived": args.include_archived, "limit": args.limit,
            }),
            Self::Read(args) => {
                json!({"threadId": args.thread_id, "beforeSeq": args.before_seq, "limit": args.limit})
            }
            Self::Launch(args) => json!({
                "projectId": args.project_id, "prompt": args.prompt, "title": args.title,
                "agentId": args.agent_id, "model": args.model,
                "worktree": args.workspace == WorkspaceMode::Worktree, "baseRef": args.base_ref,
            }),
            Self::Send { thread_id, message } => json!({"threadId": thread_id, "message": message}),
        }
    }
}

fn peer_mode(
    access: PeerAccess,
    mode_limit: Option<RuntimeMode>,
) -> Result<RuntimeMode, &'static str> {
    let granted = match access {
        PeerAccess::ReadOnly => return Err("This peer link is read-only."),
        PeerAccess::ApprovalRequired => RuntimeMode::ApprovalRequired,
        PeerAccess::AutoAcceptEdits => RuntimeMode::AutoAcceptEdits,
        PeerAccess::Auto => RuntimeMode::Auto,
        PeerAccess::FullAccess => RuntimeMode::FullAccess,
    };
    match mode_limit {
        Some(limit) if runtime_mode_rank(limit) < runtime_mode_rank(granted) => Ok(limit),
        Some(_) => Ok(granted),
        None => Err(MODE_HEADER_REQUIRED),
    }
}

/// Parses the single runtime cap sent by a calling daemon.
pub(in crate::mcp) fn parse_mode_header(headers: &axum::http::HeaderMap) -> Option<RuntimeMode> {
    let mut values = headers.get_all("T3-Mode-Limit").iter();
    let raw = if let Some(raw) = values.next().and_then(|value| value.to_str().ok()) {
        raw
    } else {
        return None;
    };
    if values.next().is_some() {
        return None;
    }
    [
        RuntimeMode::ApprovalRequired,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
        RuntimeMode::FullAccess,
    ]
    .into_iter()
    .find(|mode| mode_literal(*mode) == raw)
}

async fn project_list(state: &DaemonState, principal: &PeerPrincipal) -> ToolResult {
    match state.store.list_projects().await {
        Ok(projects) => {
            let projects: Vec<_> = projects
                .into_iter()
                .filter(|project| require_peer_project(principal, &project.id).is_ok())
                .map(|project| json!({"projectId": project.id, "name": project.name}))
                .collect();
            ToolResult::Ok(json!({"projects": projects}))
        }
        Err(_) => ToolResult::Err("Could not list projects.".to_string()),
    }
}

fn workspace_allowed(principal: &PeerPrincipal, mode: WorkspaceMode) -> bool {
    mode == WorkspaceMode::Worktree || principal.grant.workspace == PeerWorkspace::LocalAndWorktree
}

fn prompt_message(text: String) -> NewQueuedMessage {
    NewQueuedMessage {
        text,
        attachments: Vec::new(),
        message_id: None,
        model: None,
        config_values: Vec::new(),
        provider_text: None,
        context_json: None,
        provider_agent_id: None,
    }
}

async fn launch_thread(
    state: &Arc<DaemonState>,
    principal: &PeerPrincipal,
    args: LaunchArgs,
    mode: RuntimeMode,
) -> ToolResult {
    if require_peer_project(principal, &args.project_id).is_err() {
        return ToolResult::Err(PROJECT_MISSING.to_string());
    }
    if !workspace_allowed(principal, args.workspace) {
        return ToolResult::Err("This peer link requires a worktree.".to_string());
    }
    let settings = match state.store.get_settings().await {
        Ok(settings) => settings,
        Err(_) => {
            return ToolResult::Err("Could not read the environment's agent settings.".to_string());
        }
    };
    let agent_id = args
        .agent_id
        .as_ref()
        .map_or(settings.default_agent_id.as_str(), String::as_str);
    if !settings
        .acp_agents
        .iter()
        .any(|agent| agent.enabled && agent.id == agent_id)
    {
        return ToolResult::Err("The requested agent is not enabled.".to_string());
    }
    let selection =
        match model_choice::check(state, &settings, agent_id, args.model.as_deref(), &[]).await {
            Ok(selection) => selection,
            Err(error) => return ToolResult::Err(error),
        };
    let create = ThreadCreateParams {
        id: None,
        project_id: args.project_id,
        title: args.title,
        provider: None,
        provider_agent_id: Some(agent_id.to_string()),
        model: selection.model,
        workspace_mode: Some(args.workspace),
        runtime_mode: Some(mode),
        interaction_mode: None,
        branch: None,
        base_ref: args.base_ref,
        worktree_path: None,
        start_from_origin: None,
        initial_message: None,
        worktree_submodules: None,
    };
    let origin = PeerThreadOrigin {
        client_id: principal.client_id.clone(),
        runtime_ceiling: mode,
        worktree_only: principal.grant.workspace == PeerWorkspace::WorktreeOnly,
    };
    let thread = match crate::ws::create_peer_thread_internal(state, create, origin).await {
        Ok(thread) => thread,
        Err(_) => return ToolResult::Err("Could not create the peer thread.".to_string()),
    };
    // Use the queue path so an initial prompt also waits for normal worktree setup.
    match state
        .agent_manager
        .queue_message(&thread.id, prompt_message(args.prompt))
        .await
    {
        Ok(_) => ToolResult::Ok(json!({"threadId": thread.id, "started": true})),
        Err(_) => ToolResult::Err(format!(
            "Created thread {} but could not start its first turn.",
            thread.id
        )),
    }
}

async fn send_thread(
    state: &DaemonState,
    principal: &PeerPrincipal,
    thread_id: &str,
    message: String,
    mode: RuntimeMode,
) -> ToolResult {
    let thread = match require_peer_thread(state, principal, thread_id).await {
        Ok(thread) => thread,
        Err(_) => return ToolResult::Err(THREAD_MISSING.to_string()),
    };
    if thread.archived || !workspace_allowed(principal, thread.workspace_mode) {
        return ToolResult::Err(
            "The peer link cannot send to this archived thread or workspace.".to_string(),
        );
    }
    let origin = match state.store.get_peer_thread_origin(&thread.id).await {
        Ok(Some(origin)) if origin.client_id == principal.client_id => origin,
        _ => return ToolResult::Err("This peer credential did not create the thread.".to_string()),
    };
    if runtime_mode_rank(origin.runtime_ceiling) > runtime_mode_rank(mode)
        || runtime_mode_rank(thread.runtime_mode) > runtime_mode_rank(origin.runtime_ceiling)
    {
        return ToolResult::Err(
            "This thread's approval policy exceeds the caller's mode limit.".to_string(),
        );
    }
    match state
        .agent_manager
        .queue_message(&thread.id, prompt_message(message))
        .await
    {
        Ok(result) => ToolResult::Ok(json!({
            "threadId": thread.id, "delivery": if result.turn.is_some() { "started" } else { "queued" },
        })),
        Err(_) => ToolResult::Err("Could not send the peer message.".to_string()),
    }
}

/// Dispatches a tool within the authenticated peer grant.
pub(in crate::mcp) async fn inbound_call(
    state: &Arc<DaemonState>,
    principal: &PeerPrincipal,
    mode_limit: Option<RuntimeMode>,
    name: &str,
    args: &Value,
) -> Option<ToolResult> {
    if !principal.has(AuthScope::OrchestrationRead) {
        return None;
    }
    if name == "project_list" {
        return Some(project_list(state, principal).await);
    }
    let tool = if let Some(tool) = ThreadTool::resolve(name) {
        tool
    } else {
        return None;
    };
    let mode = if tool.is_write() {
        if !principal.has(AuthScope::OrchestrationOperate) {
            return None;
        }
        match peer_mode(principal.grant.access, mode_limit) {
            Ok(mode) => mode,
            Err(message) => return Some(ToolResult::Err(message.to_string())),
        }
    } else {
        RuntimeMode::ApprovalRequired
    };
    let args = match parse_args(tool, args) {
        Ok(args) => args,
        Err(message) => return Some(ToolResult::Err(message)),
    };
    Some(match args {
        ThreadArgs::List(args) => {
            if require_peer_project(principal, &args.project_id).is_err() {
                return Some(ToolResult::Err(PROJECT_MISSING.to_string()));
            }
            list_project_threads(
                state,
                &args.project_id,
                None,
                args.include_archived,
                args.limit,
            )
            .await
        }
        ThreadArgs::Read(args) => {
            match require_peer_thread(state, principal, &args.thread_id).await {
                Ok(thread) => {
                    let result =
                        read_thread_messages(state, &thread, None, args.before_seq, args.limit)
                            .await;
                    match recheck_peer_thread(state, principal, &thread).await {
                        Ok(()) => result,
                        Err(_) => ToolResult::Err(THREAD_MISSING.to_string()),
                    }
                }
                Err(_) => ToolResult::Err(THREAD_MISSING.to_string()),
            }
        }
        ThreadArgs::Launch(args) => launch_thread(state, principal, args, mode).await,
        ThreadArgs::Send { thread_id, message } => {
            send_thread(state, principal, &thread_id, message, mode).await
        }
    })
}

struct RequestArgs {
    reason: String,
    schema: serde_json::Map<String, Value>,
}

fn request_args(args: &Value) -> Result<RequestArgs, String> {
    let reason = match required_text(args, "reason", MAX_PROMPT_CHARS) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let url = match optional_text(args, "url", 2048) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let environment_id = match optional_text(args, "environmentId", MAX_ID_CHARS) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let hint = match optional_text(args, "hint", MAX_PROMPT_CHARS) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let access = match optional_text(args, "requestedAccess", 32) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let access = match access {
        Some(access) => match PeerAccess::parse(&access) {
            Some(access) => Some(access),
            None => return Err("Invalid requestedAccess.".to_string()),
        },
        None => None,
    };
    let mut schema = serde_json::Map::new();
    for (key, value) in [
        ("url", url.map(Value::String)),
        ("environmentId", environment_id.map(Value::String)),
        ("hint", hint.map(Value::String)),
        ("requestedAccess", access.map(|access| json!(access))),
    ] {
        if let Some(value) = value {
            schema.insert(key.to_string(), value);
        }
    }
    Ok(RequestArgs { reason, schema })
}

async fn request_card(ctx: &ToolContext, args: &Value) -> ToolResult {
    let args = match request_args(args) {
        Ok(args) => args,
        Err(message) => return ToolResult::Err(message),
    };
    let thread = match ctx.state.store.get_thread(&ctx.session.thread_id).await {
        Ok(thread) => thread,
        Err(_) => return ToolResult::Err("This thread no longer exists.".to_string()),
    };
    let turn_id = if thread.latest_turn_status == Some(TurnStatus::Running) {
        thread.latest_turn_id.as_deref()
    } else {
        None
    };
    match request_link(&ctx.state, &thread.id, turn_id, &args.reason, args.schema).await {
        Ok(result) => ToolResult::Ok(result),
        Err(err) => ToolResult::Err(err.tool_message()),
    }
}

pub(super) async fn outbound_call(
    ctx: &ToolContext,
    name: &str,
    args: &Value,
) -> Option<ToolResult> {
    match name {
        "peer_list" => {
            return Some(match discover_peers(&ctx.state).await {
                Ok(result) => ToolResult::Ok(result),
                Err(err) => ToolResult::Err(err.tool_message()),
            });
        }
        "peer_link_request" => return Some(request_card(ctx, args).await),
        _ => {}
    }
    let name = if let Some(name) = name.strip_prefix("peer_") {
        name
    } else {
        return None;
    };
    let tool = if let Some(tool) = ThreadTool::resolve(name) {
        tool
    } else {
        return None;
    };
    let environment_id = match required_text(args, "environmentId", MAX_ID_CHARS) {
        Ok(id) => id,
        Err(message) => return Some(ToolResult::Err(message)),
    };
    let args = match parse_args(tool, args) {
        Ok(args) => args,
        Err(message) => return Some(ToolResult::Err(message)),
    };
    let mode = if tool.is_write() {
        match ctx.state.store.get_thread(&ctx.session.thread_id).await {
            Ok(thread) if thread.interaction_mode != InteractionMode::Plan => {
                Some(thread.runtime_mode)
            }
            Ok(_) => {
                return Some(ToolResult::Err(
                    "Plan-mode threads cannot launch or message peer threads.".to_string(),
                ));
            }
            Err(_) => return Some(ToolResult::Err("This thread no longer exists.".to_string())),
        }
    } else {
        None
    };
    let result =
        match call_peer_mcp(&ctx.state, &environment_id, name, args.wire_args(), mode).await {
            Ok(result) => result,
            Err(err) => return Some(ToolResult::Err(err.tool_message())),
        };
    if matches!(tool, ThreadTool::Launch) {
        let Some(id) = result.get("threadId").and_then(Value::as_str) else {
            return Some(ToolResult::Err(
                "The linked daemon did not return a thread ID.".to_string(),
            ));
        };
        // Use URL-path encoding so an identifier cannot escape the Markdown link structure.
        let escape =
            |id: &str| url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>();
        let thread_link = format!(
            "<t3-thread://v2/{}/{}>",
            escape(&environment_id),
            escape(id)
        );
        return Some(ToolResult::Ok(json!({
            "environmentId": environment_id, "threadId": id, "started": true, "threadLink": thread_link,
        })));
    }
    Some(ToolResult::Ok(result))
}
