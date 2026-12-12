//! Subagent delegation tools for the KingsCode MCP server:
//! `orchestrator_capabilities`, `delegate_task`, `task_status`, and `task_cancel`.
//!
//! Delegated subagents are persisted child threads (`relationship_to_parent = 'subagent'`) in the
//! caller's project. They never receive more runtime permission than their parent thread, and
//! their completion automatically wakes (or queues onto) the parent thread via
//! `crate::subagent_completion`.

use std::sync::Arc;
use std::time::Duration;

use kingscode_protocol::{
    InteractionMode, RuntimeMode, Thread, ThreadCreateParams, ThreadStatus, ThreadSubagentMeta,
    TurnStatus, WorkspaceMode,
};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::{ToolContext, ToolResult, ToolSpec, model_choice, optional_text, required_text};
use crate::DaemonState;
use crate::ws::{self, ConnectionSubscriptions};

const MAX_TASK_CHARS: usize = 20_000;
const MAX_TITLE_CHARS: usize = 120;
const MAX_ID_CHARS: usize = 128;
const MAX_MODEL_CHARS: usize = 200;
const MAX_ROLE_CHARS: usize = 64;
const MAX_REASON_CHARS: usize = 2_000;
const MAX_WAIT_TIMEOUT_MS: u64 = 45_000;
const DEFAULT_WAIT_TIMEOUT_MS: u64 = 30_000;

const RUNNING_TASK_NEXT: &str = "Completion wakes this thread. Do not wait on it or poll it. Continue other work, and end your turn when none is left.";

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "orchestrator_capabilities",
            description: "List the enabled agents and, for each, the models it offers (`models[].id`) and its options such as reasoning effort (`options[].id` and `values`). Pass those ids as `model` and `options` to `delegate_task` or `thread_launch`: a model's display name is not its id, and a value an agent does not offer is refused.",
            input_schema: json!({
                "type": "object",
                "properties": {},
            }),
        },
        ToolSpec {
            name: "delegate_task",
            description: "Delegate a self-contained subtask to a child subagent thread in this project. Defaults to async mode; completion wakes this thread automatically.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "task": {
                        "type": "string",
                        "maxLength": MAX_TASK_CHARS,
                        "description": "Self-contained instructions for the subagent.",
                    },
                    "title": {
                        "type": "string",
                        "maxLength": MAX_TITLE_CHARS,
                        "description": "Short human-readable title for the subagent card and Lineage row.",
                    },
                    "role": {
                        "type": "string",
                        "enum": ["implementation", "research", "review", "design", "test", "general"],
                    },
                    "target": {
                        "description": "Optional agent, model, and options for the child subagent ({ provider?, agentId?, model?, options? }). Take the ids from `orchestrator_capabilities`.",
                        "oneOf": [
                            {
                                "type": "object",
                                "properties": {
                                    "provider": { "type": "string", "maxLength": MAX_ID_CHARS },
                                    "agentId": { "type": "string", "maxLength": MAX_ID_CHARS },
                                    "model": {
                                        "type": "string",
                                        "maxLength": MAX_MODEL_CHARS,
                                        "description": "A `models[].id` the agent offers.",
                                    },
                                    "options": model_choice::options_schema(),
                                },
                            },
                            { "type": "string", "maxLength": 1024 },
                        ],
                    },
                    "isolation": {
                        "type": "string",
                        "enum": ["shared", "worktree", "scratch"],
                        "description": "'shared' (default): parent checkout. 'worktree': isolated git worktree. 'scratch': fresh empty folder in KingsCode, without a copy of the checkout. Use for self-contained work if the checkout is inaccessible.",
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["async", "wait"],
                        "description": "Default 'async'. 'wait' blocks up to timeoutMs (max 45s) for completion or a pending request.",
                    },
                    "timeoutMs": {
                        "type": "number",
                        "minimum": 1000,
                        "maximum": MAX_WAIT_TIMEOUT_MS,
                    },
                    "runtimeMode": {
                        "type": "string",
                        "enum": ["approval-required", "full-access"],
                    },
                    "interactionMode": {
                        "type": "string",
                        "enum": ["default", "plan"],
                    },
                },
                "required": ["task"],
            }),
        },
        ToolSpec {
            name: "task_status",
            description: "Check the current status and latest summary of a delegated subagent task.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "taskId": { "type": "string", "maxLength": MAX_ID_CHARS },
                },
                "required": ["taskId"],
            }),
        },
        ToolSpec {
            name: "task_cancel",
            description: "Interrupt and cancel a running delegated subagent task.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "taskId": { "type": "string", "maxLength": MAX_ID_CHARS },
                    "reason": { "type": "string", "maxLength": MAX_REASON_CHARS },
                },
                "required": ["taskId"],
            }),
        },
    ]
}

async fn rpc(state: &Arc<DaemonState>, method: &str, params: Value) -> Result<Value, String> {
    let (out_tx, _out_rx) = mpsc::channel(1);
    let subs = ConnectionSubscriptions::new();
    let reply_tx = out_tx.downgrade();
    match ws::dispatch_rpc(state, method, params, &reply_tx, &subs, 0).await {
        Ok(value) => Ok(value),
        Err(err) => Err(format!("{}: {}", err.code, err.message)),
    }
}

pub(super) async fn orchestrator_capabilities(ctx: &ToolContext) -> ToolResult {
    let settings = match ctx.state.store.get_settings().await {
        Ok(s) => s,
        Err(err) => return ToolResult::Err(format!("Could not read settings: {err}")),
    };
    let current = ctx
        .state
        .store
        .get_thread(&ctx.session.thread_id)
        .await
        .ok();
    let parent_thread_id = current
        .as_ref()
        .and_then(|t| t.subagent.as_deref().map(|s| s.parent_thread_id.clone()));

    let enabled: Vec<_> = settings
        .acp_agents
        .iter()
        .filter(|agent| agent.enabled)
        .collect();
    let probes = futures_util::future::join_all(
        enabled
            .iter()
            .map(|agent| model_choice::probe(&ctx.state, &agent.id)),
    )
    .await;
    let providers: Vec<Value> = enabled
        .iter()
        .zip(probes)
        .map(|(agent, probe)| {
            let mut entry = json!({
                "providerInstanceId": agent.id,
                "agentId": agent.id,
                "displayName": agent.display_name,
                "provider": agent.provider,
                "defaultModel": agent.default_model,
                "isDefault": agent.id == settings.default_agent_id,
            });
            if let Value::Object(map) = &mut entry {
                match probe {
                    Ok(probe) => map.extend(model_choice::describe(&probe)),
                    Err(error) => {
                        map.insert(
                            "modelsError".to_string(),
                            json!(format!("Could not list this agent's models: {error}")),
                        );
                    }
                }
            }
            entry
        })
        .collect();

    ToolResult::Ok(json!({
        "threadId": ctx.session.thread_id,
        "projectId": ctx.session.project_id,
        "parentThreadId": parent_thread_id,
        "defaultAgentId": settings.default_agent_id,
        "providers": providers,
        "features": {
            "appOwnedSubagents": true,
            "worktreeIsolation": true,
            "scratchIsolation": true,
            "nativeSubagentInspection": true,
        },
    }))
}

#[derive(Default)]
struct ParsedTarget {
    agent_id: Option<String>,
    model: Option<String>,
    options: Vec<(String, String)>,
}

fn parse_target_arg(args: &Value) -> Result<ParsedTarget, String> {
    let Some(raw) = args.get("target") else {
        return Ok(ParsedTarget::default());
    };
    if raw.is_null() {
        return Ok(ParsedTarget::default());
    }
    let decoded_owned;
    let target_obj = match raw {
        Value::Object(map) => map,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(ParsedTarget::default());
            }
            decoded_owned = match serde_json::from_str::<Value>(trimmed) {
                Ok(v) => v,
                Err(_) => {
                    return Err("`target` must be an object or JSON object string".to_string());
                }
            };
            match decoded_owned.as_object() {
                Some(map) => map,
                None => return Err("`target` JSON must decode to an object".to_string()),
            }
        }
        _ => return Err("`target` must be an object".to_string()),
    };

    let mut out = ParsedTarget::default();
    let agent_raw = target_obj
        .get("agentId")
        .or_else(|| target_obj.get("providerInstanceId"))
        .or_else(|| target_obj.get("provider"));
    if let Some(val) = agent_raw
        && !val.is_null()
    {
        match val.as_str() {
            Some(s) => {
                let trimmed = s.trim();
                if trimmed.chars().count() > MAX_ID_CHARS {
                    return Err("`target.agentId` is too long".to_string());
                }
                if !trimmed.is_empty() {
                    out.agent_id = Some(trimmed.to_string());
                }
            }
            None => return Err("`target.agentId` must be a string".to_string()),
        }
    }
    if let Some(val) = target_obj.get("model")
        && !val.is_null()
    {
        match val.as_str() {
            Some(s) => {
                let trimmed = s.trim();
                if trimmed.chars().count() > MAX_MODEL_CHARS {
                    return Err("`target.model` is too long".to_string());
                }
                if !trimmed.is_empty() {
                    out.model = Some(trimmed.to_string());
                }
            }
            None => return Err("`target.model` must be a string".to_string()),
        }
    }
    out.options = match model_choice::parse_options_arg(target_obj.get("options")) {
        Ok(options) => options,
        Err(msg) => return Err(msg.replace("`options", "`target.options")),
    };
    Ok(out)
}

fn default_title_for_task(role: Option<&str>, task: &str) -> String {
    let first_line = match task.lines().find(|line| !line.trim().is_empty()) {
        Some(line) => line.trim(),
        None => "Subagent",
    };
    let clipped = truncate_chars(first_line, 64);
    if !clipped.is_empty() {
        return clipped;
    }
    match role {
        Some(r) if !r.trim().is_empty() => format!("{} subagent", r.trim()),
        _ => "Subagent".to_string(),
    }
}

/// Orders runtime modes from least to most permissive.
pub(super) fn runtime_mode_rank(mode: RuntimeMode) -> u8 {
    match mode {
        RuntimeMode::ApprovalRequired => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}

fn cap_runtime_mode(parent: RuntimeMode, requested: Option<&str>) -> Result<RuntimeMode, String> {
    let Some(raw) = requested else {
        return Ok(parent);
    };
    let parsed = match raw {
        "approval-required" => RuntimeMode::ApprovalRequired,
        "full-access" => RuntimeMode::FullAccess,
        other => return Err(format!("Unsupported `runtimeMode` '{other}'")),
    };
    if runtime_mode_rank(parsed) > runtime_mode_rank(parent) {
        return Err(
            "A delegated subagent cannot request more permissions than its parent thread"
                .to_string(),
        );
    }
    Ok(parsed)
}

/// A child may narrow its parent to plan mode, but a plan-mode parent cannot delegate
/// work that edits files.
fn parse_interaction_mode(
    parent: InteractionMode,
    requested: Option<&str>,
) -> Result<InteractionMode, String> {
    let parsed = match requested {
        None => return Ok(parent),
        Some("default") => InteractionMode::Default,
        Some("plan") => InteractionMode::Plan,
        Some(other) => return Err(format!("Unsupported `interactionMode` '{other}'")),
    };
    if parent == InteractionMode::Plan && parsed != InteractionMode::Plan {
        return Err(
            "A delegated subagent of a plan-mode thread must also run in plan mode".to_string(),
        );
    }
    Ok(parsed)
}

fn resolve_agent_id(
    requested: Option<&str>,
    parent: &Thread,
    settings: &kingscode_protocol::AppSettings,
) -> Result<String, String> {
    let Some(raw) = requested else {
        return Ok(parent.provider_agent_id.clone());
    };
    if let Some(exact) = settings
        .acp_agents
        .iter()
        .find(|agent| agent.enabled && agent.id == raw)
    {
        return Ok(exact.id.clone());
    }
    // Accept common T3 driver aliases (claudeAgent, codex, antigravity, opencode).
    let normalized = raw.to_ascii_lowercase();
    let alias_id = match normalized.as_str() {
        "claudeagent" | "claude" | "claude-code" => "claude-code",
        "codex" | "codex-acp" => "codex-acp",
        "antigravity" | "antigravity-acp" | "agy" => "antigravity-acp",
        "opencode" => "opencode",
        _ => raw,
    };
    if let Some(matched) = settings
        .acp_agents
        .iter()
        .find(|agent| agent.enabled && agent.id == alias_id)
    {
        return Ok(matched.id.clone());
    }
    Err(format!("`{raw}` is not an enabled agent"))
}

pub(super) async fn delegate_task(ctx: &ToolContext, args: &Value) -> ToolResult {
    let task = match required_text(args, "task", MAX_TASK_CHARS) {
        Ok(t) => t,
        Err(msg) => return ToolResult::Err(msg),
    };
    let title_opt = match optional_text(args, "title", MAX_TITLE_CHARS) {
        Ok(t) => t,
        Err(msg) => return ToolResult::Err(msg),
    };
    let role = match optional_text(args, "role", MAX_ROLE_CHARS) {
        Ok(r) => r,
        Err(msg) => return ToolResult::Err(msg),
    };
    let target = match parse_target_arg(args) {
        Ok(t) => t,
        Err(msg) => return ToolResult::Err(msg),
    };
    let isolation = match optional_text(args, "isolation", 32) {
        Ok(Some(v)) if matches!(v.as_str(), "shared" | "worktree" | "scratch") => v,
        Ok(Some(other)) => {
            return ToolResult::Err(format!(
                "`isolation` must be 'shared', 'worktree' or 'scratch', got '{other}'"
            ));
        }
        Ok(None) => "shared".to_string(),
        Err(msg) => return ToolResult::Err(msg),
    };
    let mode = match optional_text(args, "mode", 16) {
        Ok(Some(v)) if v == "async" || v == "wait" => v,
        Ok(Some(other)) => {
            return ToolResult::Err(format!("`mode` must be 'async' or 'wait', got '{other}'"));
        }
        Ok(None) => "async".to_string(),
        Err(msg) => return ToolResult::Err(msg),
    };
    let timeout_ms = match args.get("timeoutMs") {
        None | Some(Value::Null) => DEFAULT_WAIT_TIMEOUT_MS,
        Some(v) => match v.as_u64() {
            Some(ms) if ms >= 1_000 => ms.min(MAX_WAIT_TIMEOUT_MS),
            _ => return ToolResult::Err("`timeoutMs` must be a number >= 1000".to_string()),
        },
    };
    let requested_runtime = match optional_text(args, "runtimeMode", 32) {
        Ok(v) => v,
        Err(msg) => return ToolResult::Err(msg),
    };
    let requested_interaction = match optional_text(args, "interactionMode", 32) {
        Ok(v) => v,
        Err(msg) => return ToolResult::Err(msg),
    };

    let state = &ctx.state;
    let parent = match state.store.get_thread(&ctx.session.thread_id).await {
        Ok(t) => t,
        Err(_) => return ToolResult::Err("This thread no longer exists".to_string()),
    };
    let settings = match state.store.get_settings().await {
        Ok(s) => s,
        Err(err) => return ToolResult::Err(format!("Could not read settings: {err}")),
    };
    let agent_id = match resolve_agent_id(target.agent_id.as_deref(), &parent, &settings) {
        Ok(id) => id,
        Err(msg) => return ToolResult::Err(msg),
    };
    let runtime_mode = match cap_runtime_mode(parent.runtime_mode, requested_runtime.as_deref()) {
        Ok(m) => m,
        Err(msg) => return ToolResult::Err(msg),
    };
    let interaction_mode =
        match parse_interaction_mode(parent.interaction_mode, requested_interaction.as_deref()) {
            Ok(m) => m,
            Err(msg) => return ToolResult::Err(msg),
        };
    // Claude exits before reading the prompt if it cannot enumerate its cwd. Check the
    // actual inherited folder (including a parent's worktree) before creating a child.
    if isolation == "shared" && state.agent_manager.is_claude_agent(&agent_id).await {
        let folder = match parent.worktree_path.as_deref() {
            Some(path) => path.to_owned(),
            None => match state.store.get_project(&parent.project_id).await {
                Ok(project) => project.root_path,
                Err(err) => return ToolResult::Err(format!("Could not read project: {err}")),
            },
        };
        let access = match tokio::fs::read_dir(&folder).await {
            Ok(mut entries) => entries.next_entry().await.map(|_| ()),
            Err(err) => Err(err),
        };
        if let Err(err) = access {
            return ToolResult::Err(format!(
                "Claude Code cannot read the working directory {folder} ({err}). {}",
                crate::subagent_completion::CLAUDE_DIRECTORY_RECOVERY
            ));
        }
    }
    // A child on the parent's agent inherits its model unless given one.
    let requested_model = match target.model.clone() {
        Some(m) => Some(m),
        None if agent_id == parent.provider_agent_id => parent.model.clone(),
        None => None,
    };
    let selection = if target.model.is_some() || !target.options.is_empty() {
        match model_choice::check(
            state,
            &settings,
            &agent_id,
            requested_model.as_deref(),
            &target.options,
        )
        .await
        {
            Ok(selection) => selection,
            Err(msg) => return ToolResult::Err(msg),
        }
    } else {
        model_choice::Selection {
            model: requested_model,
            config_values: Vec::new(),
        }
    };
    let model = selection.model;

    let title = match title_opt {
        Some(t) => t,
        None => default_title_for_task(role.as_deref(), &task),
    };
    let task_id = format!("task-{}", Uuid::new_v4());
    let meta = ThreadSubagentMeta {
        parent_thread_id: parent.id.clone(),
        task_id: task_id.clone(),
        parent_turn_id: parent.latest_turn_id.clone(),
        prompt: task.clone(),
        role,
        result_summary: None,
    };

    let use_worktree = isolation == "worktree";
    let mut create_params = ThreadCreateParams {
        id: None,
        project_id: parent.project_id.clone(),
        title: Some(title),
        provider: None,
        provider_agent_id: Some(agent_id),
        model,
        workspace_mode: Some(if use_worktree {
            WorkspaceMode::Worktree
        } else {
            WorkspaceMode::Local
        }),
        runtime_mode: Some(runtime_mode),
        interaction_mode: Some(interaction_mode),
        branch: if isolation != "shared" {
            None
        } else {
            parent.branch.clone()
        },
        base_ref: if use_worktree {
            parent.branch.clone().or(parent.base_ref.clone())
        } else {
            parent.base_ref.clone()
        },
        worktree_path: if isolation != "shared" {
            None
        } else {
            parent.worktree_path.clone()
        },
        start_from_origin: None,
        initial_message: None,
        worktree_submodules: None,
    };

    let prompt = if isolation == "scratch" {
        create_params.base_ref = None;
        if let Err(err) = crate::scratch::prepare_delegated_folder(state, &mut create_params).await
        {
            return ToolResult::Err(err.message);
        }
        format!(
            "[KingsCode] You are in a fresh scratch folder. It contains no project checkout. Changes here do not update the parent checkout.\n\n{task}"
        )
    } else {
        task
    };
    let child = match ws::create_thread_internal(state, create_params, Some(meta)).await {
        Ok(thread) => thread,
        Err(err) => {
            return ToolResult::Err(format!(
                "Could not create subagent thread ({}: {})",
                err.code, err.message
            ));
        }
    };

    let wait_guard = if mode == "wait" {
        Some(WaitedSubagentGuard::enter(state, &child.id))
    } else {
        None
    };

    if let Err(msg) = rpc(
        state,
        "turn.send",
        json!({
            "threadId": child.id,
            "text": prompt,
            "configValues": selection.config_values,
        }),
    )
    .await
    {
        return ToolResult::Err(format!(
            "Created subagent thread {} but could not start it ({msg})",
            child.id
        ));
    }

    let mut wait_timed_out = false;
    if mode == "wait" {
        wait_timed_out = wait_for_child_turn(state, &child.id, ctx.ended.clone(), timeout_ms).await;
    }

    let mut latest_child = match state.store.get_thread(&child.id).await {
        Ok(t) => t,
        Err(_) => child,
    };
    if let Some(guard) = wait_guard {
        let settled_terminal =
            matches!(latest_child.status, ThreadStatus::Idle | ThreadStatus::Error)
                && matches!(
                    latest_child.latest_turn_status,
                    Some(TurnStatus::Completed | TurnStatus::Failed | TurnStatus::Interrupted)
                );
        if settled_terminal {
            // Returning the child's result inline fulfills delivery; claim it before releasing the
            // guard so `subagent_completion` never enqueues a duplicate wake onto the parent.
            let summary = match state
                .store
                .latest_assistant_message_text(&latest_child.id)
                .await
            {
                Ok(Some(text)) => Some(truncate_chars(&text, MAX_SUMMARY_CHARS)),
                _ => None,
            };
            if let Ok(Some(claimed)) = state
                .store
                .claim_delegated_completion(&latest_child.id, summary.as_deref())
                .await
            {
                latest_child = claimed;
            }
            drop(guard);
        } else {
            drop(guard);
            // If the child settled right before the guard dropped, deliver asynchronously now.
            crate::subagent_completion::maybe_deliver_subagent_completion(state, &latest_child.id)
                .await;
        }
    }
    let mut payload = build_task_status_payload(state, &latest_child, wait_timed_out).await;
    if let Value::Object(map) = &mut payload {
        if isolation == "scratch" {
            map.insert("scratchPath".to_string(), json!(latest_child.worktree_path));
        }
        if !selection.config_values.is_empty() {
            map.insert(
                "options".to_string(),
                model_choice::options_json(&selection.config_values),
            );
        }
    }
    ToolResult::Ok(payload)
}

/// Marks a child thread as actively waited on by `delegate_task(mode = "wait")` until dropped.
struct WaitedSubagentGuard {
    state: Arc<DaemonState>,
    child_thread_id: String,
}

impl WaitedSubagentGuard {
    fn enter(state: &Arc<DaemonState>, child_thread_id: &str) -> Self {
        state
            .waited_subagents
            .lock()
            .insert(child_thread_id.to_string());
        Self {
            state: Arc::clone(state),
            child_thread_id: child_thread_id.to_string(),
        }
    }
}

impl Drop for WaitedSubagentGuard {
    fn drop(&mut self) {
        self.state.waited_subagents.lock().remove(&self.child_thread_id);
    }
}

async fn wait_for_child_turn(
    state: &Arc<DaemonState>,
    child_thread_id: &str,
    mut ended: tokio::sync::watch::Receiver<bool>,
    timeout_ms: u64,
) -> bool {
    let mut rx = state.store.subscribe_global_threads();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);

    // Check immediately in case the child already settled before subscribing.
    if let Ok(thread) = state.store.get_thread(child_thread_id).await
        && is_wait_stop_state(&thread)
    {
        return false;
    }

    loop {
        if *ended.borrow() {
            return false;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return true;
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::select! {
            _ = tokio::time::sleep(remaining) => return true,
            _ = ended.changed() => {
                if *ended.borrow() {
                    return false;
                }
            }
            recv = rx.recv() => {
                match recv {
                    Ok(item) => {
                        let relevant = match &item.event {
                            kingscode_protocol::DurableEvent::ThreadUpdated { thread } => thread.id == child_thread_id,
                            kingscode_protocol::DurableEvent::ThreadStatusChanged { thread_id, .. } => thread_id == child_thread_id,
                            _ => false,
                        };
                        if relevant
                            && let Ok(thread) = state.store.get_thread(child_thread_id).await
                            && is_wait_stop_state(&thread)
                        {
                            return false;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        if let Ok(thread) = state.store.get_thread(child_thread_id).await
                            && is_wait_stop_state(&thread)
                        {
                            return false;
                        }
                    }
                    Err(RecvError::Closed) => return false,
                }
            }
        }
    }
}

fn is_wait_stop_state(thread: &Thread) -> bool {
    if matches!(thread.status, ThreadStatus::WaitingApproval) {
        return true;
    }
    matches!(thread.status, ThreadStatus::Idle | ThreadStatus::Error)
        && matches!(
            thread.latest_turn_status,
            Some(TurnStatus::Completed | TurnStatus::Failed | TurnStatus::Interrupted)
        )
}

pub(super) async fn task_status(ctx: &ToolContext, args: &Value) -> ToolResult {
    let task_id = match required_text(args, "taskId", MAX_ID_CHARS) {
        Ok(id) => id,
        Err(msg) => return ToolResult::Err(msg),
    };
    let child = match find_delegated_child(ctx, &task_id).await {
        Ok(t) => t,
        Err(msg) => return ToolResult::Err(msg),
    };
    ToolResult::Ok(build_task_status_payload(&ctx.state, &child, false).await)
}

pub(super) async fn task_cancel(ctx: &ToolContext, args: &Value) -> ToolResult {
    let task_id = match required_text(args, "taskId", MAX_ID_CHARS) {
        Ok(id) => id,
        Err(msg) => return ToolResult::Err(msg),
    };
    let _reason = match optional_text(args, "reason", MAX_REASON_CHARS) {
        Ok(r) => r,
        Err(msg) => return ToolResult::Err(msg),
    };
    let child = match find_delegated_child(ctx, &task_id).await {
        Ok(t) => t,
        Err(msg) => return ToolResult::Err(msg),
    };
    let status = map_delegated_status(&child);
    if matches!(status, "completed" | "failed" | "cancelled" | "interrupted") {
        return ToolResult::Ok(json!({
            "taskId": task_id,
            "status": status,
        }));
    }
    match rpc(
        &ctx.state,
        "turn.interrupt",
        json!({ "threadId": child.id }),
    )
    .await
    {
        Ok(_) => ToolResult::Ok(json!({
            "taskId": task_id,
            "status": "cancel_requested",
        })),
        Err(msg) => ToolResult::Err(format!("Could not cancel subagent task ({msg})")),
    }
}

async fn find_delegated_child(ctx: &ToolContext, task_id: &str) -> Result<Thread, String> {
    let child = match ctx
        .state
        .store
        .get_thread_by_delegated_task_id(task_id)
        .await
    {
        Ok(Some(t)) => t,
        Ok(None) => {
            return Err(format!(
                "No delegated task with id `{task_id}` exists in this project"
            ));
        }
        Err(err) => return Err(format!("Could not look up delegated task: {err}")),
    };
    if child.project_id != ctx.session.project_id {
        return Err(format!(
            "No delegated task with id `{task_id}` exists in this project"
        ));
    }
    Ok(child)
}

fn map_delegated_status(thread: &Thread) -> &'static str {
    match thread.status {
        ThreadStatus::SetupRunning => "starting",
        ThreadStatus::Running => "running",
        ThreadStatus::WaitingApproval => "waiting",
        ThreadStatus::SetupFailed | ThreadStatus::WorktreeMissing | ThreadStatus::Error => "failed",
        ThreadStatus::Idle => match thread.latest_turn_status {
            Some(TurnStatus::Running) => "running",
            Some(TurnStatus::Completed) => "completed",
            Some(TurnStatus::Failed) => "failed",
            Some(TurnStatus::Interrupted) | Some(TurnStatus::Superseded) => "interrupted",
            None => "starting",
        },
    }
}

async fn build_task_status_payload(
    state: &Arc<DaemonState>,
    child: &Thread,
    wait_timed_out: bool,
) -> Value {
    let task_id = match child.subagent.as_deref() {
        Some(meta) => meta.task_id.clone(),
        None => child.id.clone(),
    };
    let status = map_delegated_status(child);
    let is_terminal = matches!(status, "completed" | "failed" | "cancelled" | "interrupted");
    let summary = match child
        .subagent
        .as_deref()
        .and_then(|meta| meta.result_summary.clone())
    {
        Some(s) if !s.trim().is_empty() && status != "failed" => Some(s),
        _ => crate::subagent_completion::child_summary(state, child).await,
    };

    let has_pending_question = match state.store.list_pending_user_inputs(Some(&child.id)).await {
        Ok(list) => !list.is_empty(),
        Err(_) => false,
    };
    let pending_approval = match state.store.list_pending_approvals(Some(&child.id)).await {
        Ok(list) => list.first().map(|pa| {
            json!({
                "requestId": pa.id,
                "kind": pa.tool_name,
                "runId": pa.turn_id,
            })
        }),
        Err(_) => None,
    };

    let work_state = if is_terminal {
        "result_available"
    } else {
        "working"
    };

    let mut payload = json!({
        "taskId": task_id,
        "childThreadId": child.id,
        "childRunId": child.latest_turn_id,
        "childNodeId": task_id,
        "status": status,
        "workState": work_state,
        "hasPendingChildRuns": false,
        "latestTerminalRunId": if is_terminal { child.latest_turn_id.clone() } else { None },
        "latestTerminalStatus": if is_terminal { Some(status) } else { None },
        "latestTerminalSummary": if is_terminal { summary.clone() } else { None },
        "latestTerminalResultContextTransferId": Value::Null,
        "providerInstanceId": child.provider_agent_id,
        "model": child.model,
        "summary": summary,
        "resultContextTransferId": Value::Null,
        "hasPendingQuestion": has_pending_question,
        "pendingApproval": pending_approval,
        "waitTimedOut": wait_timed_out,
    });
    if !is_terminal
        && !has_pending_question
        && pending_approval.is_none()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert(
            "next".to_string(),
            Value::String(RUNNING_TASK_NEXT.to_string()),
        );
    }
    payload
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::{cap_runtime_mode, parse_interaction_mode};
    use kingscode_protocol::{InteractionMode, RuntimeMode};

    #[test]
    fn runtime_mode_defaults_to_parent() {
        for parent in [
            RuntimeMode::ApprovalRequired,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
            RuntimeMode::FullAccess,
        ] {
            assert_eq!(cap_runtime_mode(parent, None), Ok(parent));
        }
    }

    #[test]
    fn full_access_child_requires_full_access_parent() {
        for parent in [
            RuntimeMode::ApprovalRequired,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
        ] {
            assert!(cap_runtime_mode(parent, Some("full-access")).is_err());
        }
        assert_eq!(
            cap_runtime_mode(RuntimeMode::FullAccess, Some("full-access")),
            Ok(RuntimeMode::FullAccess)
        );
    }

    #[test]
    fn any_parent_may_narrow_to_approval_required() {
        for parent in [
            RuntimeMode::ApprovalRequired,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
            RuntimeMode::FullAccess,
        ] {
            assert_eq!(
                cap_runtime_mode(parent, Some("approval-required")),
                Ok(RuntimeMode::ApprovalRequired)
            );
        }
        assert!(cap_runtime_mode(RuntimeMode::FullAccess, Some("root")).is_err());
    }

    #[test]
    fn plan_mode_parent_cannot_delegate_editing_work() {
        assert!(parse_interaction_mode(InteractionMode::Plan, Some("default")).is_err());
        assert_eq!(
            parse_interaction_mode(InteractionMode::Plan, Some("plan")),
            Ok(InteractionMode::Plan)
        );
        assert_eq!(
            parse_interaction_mode(InteractionMode::Plan, None),
            Ok(InteractionMode::Plan)
        );
        assert_eq!(
            parse_interaction_mode(InteractionMode::Default, Some("plan")),
            Ok(InteractionMode::Plan)
        );
        assert_eq!(
            parse_interaction_mode(InteractionMode::Default, Some("default")),
            Ok(InteractionMode::Default)
        );
    }
}
