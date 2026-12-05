//! `report_background_task`: the provider-agnostic way into the background-work bar.
//!
//! Claude Code reports its background tasks natively (`background_tasks_changed` frames), but
//! agents without such an event — OpenCode and every other ACP agent — had no way to appear in
//! KingsCode's bar. This tool is that path: the agent registers a task it left running (a shell
//! command, a watch such as `gh run watch`, a subagent), updates it, and finishes it. Every
//! change publishes the thread's full MCP-reported set as [`EphemeralDelta::BackgroundTasksChanged`],
//! the same delta the native path emits, so the bar and `thread.subscribe` snapshots work
//! unchanged. The set lives in [`BackgroundTaskRegistry`], keyed by thread, and is cleared when
//! the thread's MCP session is revoked (its agent process ended) — never on turn end, since
//! background work outlives the turn that started it.

use std::collections::HashMap;

use kingscode_protocol::{AgentBackgroundTask, EphemeralDelta};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::{ToolContext, ToolResult, ToolSpec, optional_text, required_text};

const MAX_ID_CHARS: usize = 128;
const MAX_TASK_TYPE_CHARS: usize = 64;
const MAX_ACTION_CHARS: usize = 32;
const MAX_DESCRIPTION_CHARS: usize = 2_000;
const MAX_COMMAND_CHARS: usize = 4_000;
/// Most tasks one thread may report running at once.
const MAX_TASKS_PER_THREAD: usize = 64;
/// Every argument the tool accepts; anything else is rejected.
const KNOWN_ARGUMENTS: [&str; 7] = [
    "action",
    "taskId",
    "taskType",
    "description",
    "command",
    "parentTaskId",
    "callId",
];

/// Background tasks agents reported through this tool, per thread. Owned by the hub: the tool
/// mutates it, and the session-revoke path clears a thread's set when its agent process ends. A
/// thread's live session belongs to its one running agent process, so keying by thread keeps
/// each set to a single agent's reports.
#[derive(Default)]
pub struct BackgroundTaskRegistry {
    tasks: Mutex<HashMap<String, Vec<AgentBackgroundTask>>>,
}

impl BackgroundTaskRegistry {
    /// The thread's current set, in report order.
    pub fn tasks_for(&self, thread_id: &str) -> Vec<AgentBackgroundTask> {
        match self.tasks.lock().get(thread_id) {
            Some(tasks) => tasks.clone(),
            None => Vec::new(),
        }
    }

    /// Inserts or replaces the task (matched by id) and returns the thread's full set after the
    /// change. A new id is refused once the thread already reports [`MAX_TASKS_PER_THREAD`]
    /// tasks; replacing one of them never is.
    ///
    /// # Errors
    /// The thread is at its task limit and the task id is new.
    pub fn upsert(
        &self,
        thread_id: &str,
        task: AgentBackgroundTask,
    ) -> Result<Vec<AgentBackgroundTask>, String> {
        let mut tasks = self.tasks.lock();
        let entry = tasks.entry(thread_id.to_string()).or_default();
        if let Some(existing) = entry
            .iter_mut()
            .find(|existing| existing.task_id == task.task_id)
        {
            *existing = task;
        } else if entry.len() >= MAX_TASKS_PER_THREAD {
            return Err(format!(
                "This thread already reports {MAX_TASKS_PER_THREAD} background tasks; finish one first"
            ));
        } else {
            entry.push(task);
        }
        Ok(entry.clone())
    }

    /// Removes the task and returns the full set that is left; `None` when no such task was
    /// running, so nothing changed.
    pub fn remove(&self, thread_id: &str, task_id: &str) -> Option<Vec<AgentBackgroundTask>> {
        let mut tasks = self.tasks.lock();
        let Some(entry) = tasks.get_mut(thread_id) else {
            return None;
        };
        let before = entry.len();
        entry.retain(|task| task.task_id != task_id);
        if entry.len() == before {
            return None;
        }
        let after = entry.clone();
        if after.is_empty() {
            tasks.remove(thread_id);
        }
        Some(after)
    }

    /// Drops the thread's tasks (its session ended). `true` when there were any, so the caller
    /// knows to publish the emptied set.
    pub fn clear_thread(&self, thread_id: &str) -> bool {
        match self.tasks.lock().remove(thread_id) {
            Some(tasks) => !tasks.is_empty(),
            None => false,
        }
    }
}

/// What one call wants to set on a task. Fields left `None` keep a running task's value, and
/// stay absent when the call registers a new task.
#[derive(Default)]
struct TaskPatch {
    task_type: Option<String>,
    description: Option<String>,
    command: Option<String>,
    parent_task_id: Option<String>,
    call_id: Option<String>,
}

/// One parsed call: the action, the task it names (empty for `list`), and the field changes.
struct ParsedCall {
    action: &'static str,
    task_id: String,
    patch: TaskPatch,
}

/// Rejects arguments this tool has no meaning for, by name, instead of silently ignoring them.
fn reject_unknown_arguments(args: &Value) -> Result<(), String> {
    let Some(object) = args.as_object() else {
        return Err("Tool arguments must be an object".to_string());
    };
    for key in object.keys() {
        if !KNOWN_ARGUMENTS.contains(&key.as_str()) {
            return Err(format!("`{key}` is not a report_background_task argument"));
        }
    }
    Ok(())
}

fn parse_action(args: &Value) -> Result<&'static str, String> {
    let action = match required_text(args, "action", MAX_ACTION_CHARS) {
        Ok(action) => action,
        Err(message) => return Err(message),
    };
    match action.as_str() {
        "start" => Ok("start"),
        "update" => Ok("update"),
        "finish" => Ok("finish"),
        "list" => Ok("list"),
        other => Err(format!(
            "`action` must be start, update, finish or list, not `{other}`"
        )),
    }
}

/// Parses and validates one call. Every field is length-checked and type-checked here, so the
/// registry only ever sees bounded values.
fn parse(args: &Value) -> Result<ParsedCall, String> {
    match reject_unknown_arguments(args) {
        Ok(()) => (),
        Err(message) => return Err(message),
    }
    let action = match parse_action(args) {
        Ok(action) => action,
        Err(message) => return Err(message),
    };
    if action == "list" {
        return Ok(ParsedCall {
            action,
            task_id: String::new(),
            patch: TaskPatch::default(),
        });
    }
    let task_id = match required_text(args, "taskId", MAX_ID_CHARS) {
        Ok(task_id) => task_id,
        Err(message) => return Err(message),
    };
    let task_type = match optional_text(args, "taskType", MAX_TASK_TYPE_CHARS) {
        Ok(value) => value,
        Err(message) => return Err(message),
    };
    let description = match optional_text(args, "description", MAX_DESCRIPTION_CHARS) {
        Ok(value) => value,
        Err(message) => return Err(message),
    };
    let command = match optional_text(args, "command", MAX_COMMAND_CHARS) {
        Ok(value) => value,
        Err(message) => return Err(message),
    };
    let parent_task_id = match optional_text(args, "parentTaskId", MAX_ID_CHARS) {
        Ok(value) => value,
        Err(message) => return Err(message),
    };
    let call_id = match optional_text(args, "callId", MAX_ID_CHARS) {
        Ok(value) => value,
        Err(message) => return Err(message),
    };
    Ok(ParsedCall {
        action,
        task_id,
        patch: TaskPatch {
            task_type,
            description,
            command,
            parent_task_id,
            call_id,
        },
    })
}

/// The task an action leaves in the registry. `update` keeps a running task's unspecified
/// fields; `start` — and `update` of a task that is not running — registers the call's fields
/// as given, which needs a `taskType`.
fn resolve_task(
    action: &str,
    task_id: &str,
    patch: TaskPatch,
    existing: Option<AgentBackgroundTask>,
) -> Result<AgentBackgroundTask, String> {
    if action == "update"
        && let Some(existing) = existing
    {
        return Ok(AgentBackgroundTask {
            task_id: existing.task_id,
            task_type: match patch.task_type {
                Some(task_type) => task_type,
                None => existing.task_type,
            },
            description: match patch.description {
                Some(description) => description,
                None => existing.description,
            },
            command: match patch.command {
                Some(command) => Some(command),
                None => existing.command,
            },
            parent_task_id: match patch.parent_task_id {
                Some(parent_task_id) => Some(parent_task_id),
                None => existing.parent_task_id,
            },
            call_id: match patch.call_id {
                Some(call_id) => Some(call_id),
                None => existing.call_id,
            },
        });
    }
    let Some(task_type) = patch.task_type else {
        return Err(if action == "start" {
            "`taskType` is required to start a task".to_string()
        } else {
            format!("No task `{task_id}` is running, so `taskType` is required to register it")
        });
    };
    Ok(AgentBackgroundTask {
        task_id: task_id.to_string(),
        task_type,
        description: match patch.description {
            Some(description) => description,
            None => String::new(),
        },
        command: patch.command,
        parent_task_id: patch.parent_task_id,
        call_id: patch.call_id,
    })
}

fn task_value(task: &AgentBackgroundTask) -> Value {
    json!({
        "taskId": task.task_id,
        "taskType": task.task_type,
        "description": task.description,
        "command": task.command,
        "parentTaskId": task.parent_task_id,
        "callId": task.call_id,
    })
}

fn tasks_value(tasks: &[AgentBackgroundTask]) -> Value {
    Value::Array(tasks.iter().map(task_value).collect())
}

/// Makes `tasks` the thread's live set in the bar: the same delta the native path emits, and
/// what `thread.subscribe` snapshots hand to reconnecting clients.
fn publish_changed(ctx: &ToolContext, thread_id: &str, tasks: Vec<AgentBackgroundTask>) {
    ctx.state.store.publish_ephemeral_delta(
        thread_id,
        EphemeralDelta::BackgroundTasksChanged {
            thread_id: thread_id.to_string(),
            tasks,
        },
    );
}

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "report_background_task",
        description: "Report a task you left running in the background so the user sees it in KingsCode's background-work bar: a shell command (taskType \"local_bash\"), a watch such as `gh run watch` (taskType \"monitor\") or a subagent (taskType \"local_agent\"). start registers or replaces the task, update changes it, finish removes it, list shows what you have running. The bar forgets your tasks when your process exits.",
        input_schema: json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["start", "update", "finish", "list"],
                    "description": "start registers or replaces the task; update changes a running one (and registers an unknown id when taskType is given); finish removes it; list returns the current set.",
                },
                "taskId": {
                    "type": "string",
                    "maxLength": MAX_ID_CHARS,
                    "description": "Your own id for the task. Required unless action is list.",
                },
                "taskType": {
                    "type": "string",
                    "maxLength": MAX_TASK_TYPE_CHARS,
                    "description": "The kind of work, for the bar's label. Required to register a task.",
                },
                "description": {
                    "type": "string",
                    "maxLength": MAX_DESCRIPTION_CHARS,
                    "description": "One line about the work, shown in the bar.",
                },
                "command": {
                    "type": "string",
                    "maxLength": MAX_COMMAND_CHARS,
                    "description": "The command the task runs, shown in the bar's details.",
                },
                "parentTaskId": {
                    "type": "string",
                    "maxLength": MAX_ID_CHARS,
                    "description": "The background task that started this one, for nested work.",
                },
                "callId": {
                    "type": "string",
                    "maxLength": MAX_ID_CHARS,
                    "description": "Your tool call that started the task, if you want the bar to link to it.",
                },
            },
            "required": ["action"],
        }),
    }]
}

pub(super) async fn report_background_task(ctx: &ToolContext, args: &Value) -> ToolResult {
    let call = match parse(args) {
        Ok(call) => call,
        Err(message) => return ToolResult::Err(message),
    };
    let thread_id = ctx.session.thread_id.as_str();
    // A deleted thread has no bar to show; everything else the tool needs is per session.
    match ctx.state.store.get_thread(thread_id).await {
        Ok(_) => (),
        Err(_) => return ToolResult::Err("This thread no longer exists".to_string()),
    }
    let registry = &ctx.state.mcp.background_tasks;

    if call.action == "list" {
        return ToolResult::Ok(json!({
            "action": call.action,
            "runningTasks": tasks_value(&registry.tasks_for(thread_id)),
        }));
    }

    if call.action == "finish" {
        let after = registry.remove(thread_id, &call.task_id);
        let removed = after.is_some();
        let tasks = match after {
            Some(tasks) => tasks,
            None => registry.tasks_for(thread_id),
        };
        if removed {
            publish_changed(ctx, thread_id, tasks.clone());
        }
        return ToolResult::Ok(json!({
            "action": call.action,
            "taskId": call.task_id,
            "finished": removed,
            "runningTasks": tasks_value(&tasks),
        }));
    }

    // start/update: upsert and publish the full set, so the bar never misses a task.
    let existing = registry
        .tasks_for(thread_id)
        .iter()
        .find(|task| task.task_id == call.task_id)
        .cloned();
    let task = match resolve_task(call.action, &call.task_id, call.patch, existing) {
        Ok(task) => task,
        Err(message) => return ToolResult::Err(message),
    };
    let tasks = match registry.upsert(thread_id, task) {
        Ok(tasks) => tasks,
        Err(message) => return ToolResult::Err(message),
    };
    publish_changed(ctx, thread_id, tasks.clone());
    ToolResult::Ok(json!({
        "action": call.action,
        "taskId": call.task_id,
        "runningTasks": tasks_value(&tasks),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(task_id: &str, description: &str) -> AgentBackgroundTask {
        AgentBackgroundTask {
            task_id: task_id.to_string(),
            task_type: "monitor".to_string(),
            description: description.to_string(),
            command: None,
            parent_task_id: None,
            call_id: None,
        }
    }

    #[test]
    fn registry_upserts_replaces_and_removes_per_thread() {
        let registry = BackgroundTaskRegistry::default();
        assert!(registry.tasks_for("t1").is_empty());

        let set = match registry.upsert("t1", task("a", "Watch CI")) {
            Ok(set) => set,
            Err(message) => panic!("upsert: {message}"),
        };
        assert_eq!(set, vec![task("a", "Watch CI")]);

        let set = match registry.upsert("t1", task("b", "Sleep")) {
            Ok(set) => set,
            Err(message) => panic!("upsert: {message}"),
        };
        assert_eq!(set, vec![task("a", "Watch CI"), task("b", "Sleep")]);

        // Replacing an id keeps its position and does not count as growth.
        let set = match registry.upsert("t1", task("a", "Watch CI again")) {
            Ok(set) => set,
            Err(message) => panic!("upsert: {message}"),
        };
        assert_eq!(set, vec![task("a", "Watch CI again"), task("b", "Sleep")]);

        // Another thread's reports never leak into this one.
        match registry.upsert("t2", task("c", "Other thread")) {
            Ok(_) => (),
            Err(message) => panic!("upsert: {message}"),
        }
        assert_eq!(
            registry.tasks_for("t1"),
            vec![task("a", "Watch CI again"), task("b", "Sleep")]
        );
        assert_eq!(registry.tasks_for("t2"), vec![task("c", "Other thread")]);

        // Removing returns the full set that is left, and is idempotent.
        assert_eq!(
            registry.remove("t1", "a"),
            Some(vec![task("b", "Sleep")]),
            "removing returns the set that is left"
        );
        assert_eq!(registry.remove("t1", "a"), None, "finish is idempotent");
        assert_eq!(
            registry.remove("t9", "a"),
            None,
            "an unknown thread has none"
        );

        assert!(registry.clear_thread("t1"));
        assert!(registry.tasks_for("t1").is_empty());
        assert!(
            !registry.clear_thread("t1"),
            "clearing twice changes nothing"
        );
        assert_eq!(registry.tasks_for("t2"), vec![task("c", "Other thread")]);
    }

    #[test]
    fn registry_caps_a_thread_but_replacing_still_works() {
        let registry = BackgroundTaskRegistry::default();
        for index in 0..MAX_TASKS_PER_THREAD {
            let task_id = format!("task-{index}");
            match registry.upsert("t1", task(&task_id, "work")) {
                Ok(_) => (),
                Err(message) => panic!("upsert {task_id}: {message}"),
            }
        }
        let message = match registry.upsert("t1", task("one-more", "work")) {
            Ok(_) => panic!("expected the cap to refuse a new task"),
            Err(message) => message,
        };
        assert!(message.contains("finish one first"), "{message}");

        let set = match registry.upsert("t1", task("task-0", "replaced")) {
            Ok(set) => set,
            Err(message) => panic!("replace at the cap: {message}"),
        };
        assert_eq!(set.len(), MAX_TASKS_PER_THREAD);
        assert_eq!(
            set.first().map(|task| task.description.as_str()),
            Some("replaced")
        );

        // The cap is per thread.
        match registry.upsert("t2", task("fresh", "work")) {
            Ok(_) => (),
            Err(message) => panic!("upsert: {message}"),
        }
    }

    #[test]
    fn parse_validates_every_argument() {
        let start = json!({
            "action": "start", "taskId": "watch-1", "taskType": "monitor",
            "description": "Watch CI", "command": "gh run watch 1234",
            "parentTaskId": "run-1", "callId": "call_1",
        });
        match parse(&start) {
            Ok(call) => {
                assert_eq!(call.action, "start");
                assert_eq!(call.task_id, "watch-1");
                assert_eq!(call.patch.task_type.as_deref(), Some("monitor"));
                assert_eq!(call.patch.description.as_deref(), Some("Watch CI"));
                assert_eq!(call.patch.command.as_deref(), Some("gh run watch 1234"));
                assert_eq!(call.patch.parent_task_id.as_deref(), Some("run-1"));
                assert_eq!(call.patch.call_id.as_deref(), Some("call_1"));
            }
            Err(message) => panic!("parse: {message}"),
        }

        for (bad, what) in [
            (json!({}), "no action"),
            (json!({ "action": 5 }), "non-string action"),
            (
                json!({ "action": "restart", "taskId": "x", "taskType": "monitor" }),
                "unknown action",
            ),
            (json!({ "action": "start" }), "no taskId"),
            (json!({ "action": "start", "taskId": "  " }), "blank taskId"),
            (
                json!({ "action": "start", "taskId": 5, "taskType": "monitor" }),
                "non-string taskId",
            ),
            (
                json!({ "action": "start", "taskId": "x", "taskType": "monitor", "status": "up" }),
                "unknown argument",
            ),
            (
                json!({ "action": "start", "taskId": "x", "taskType": "monitor", "command": 9 }),
                "non-string command",
            ),
            (
                json!({ "action": "start", "taskId": "x", "taskType": "m".repeat(65) }),
                "long taskType",
            ),
            (
                json!({ "action": "start", "taskId": "x", "taskType": "monitor",
                        "description": "d".repeat(2_001) }),
                "long description",
            ),
            (
                json!({ "action": "start", "taskId": "x", "taskType": "monitor",
                        "command": "c".repeat(4_001) }),
                "long command",
            ),
        ] {
            match parse(&bad) {
                Ok(_) => panic!("should reject {what}: {bad}"),
                Err(message) => assert!(!message.is_empty(), "{what} gave no error"),
            }
        }

        // `list` needs no task id.
        match parse(&json!({ "action": "list" })) {
            Ok(call) => {
                assert_eq!(call.action, "list");
                assert!(call.task_id.is_empty());
            }
            Err(message) => panic!("parse list: {message}"),
        }
    }

    fn patch(
        task_type: Option<&str>,
        description: Option<&str>,
        command: Option<&str>,
    ) -> TaskPatch {
        TaskPatch {
            task_type: task_type.map(str::to_string),
            description: description.map(str::to_string),
            command: command.map(str::to_string),
            parent_task_id: None,
            call_id: None,
        }
    }

    #[test]
    fn resolve_task_starts_updates_and_registers_on_update() {
        // Starting takes the call's fields as given and needs a type.
        assert_eq!(
            resolve_task("start", "watch-1", patch(Some("monitor"), None, None), None),
            Ok(AgentBackgroundTask {
                task_id: "watch-1".to_string(),
                task_type: "monitor".to_string(),
                description: String::new(),
                command: None,
                parent_task_id: None,
                call_id: None,
            })
        );
        match resolve_task("start", "watch-1", patch(None, None, None), None) {
            Ok(_) => panic!("start without a taskType must fail"),
            Err(message) => assert!(message.contains("taskType"), "{message}"),
        }

        // Updating a running task keeps whatever the call leaves out.
        assert_eq!(
            resolve_task(
                "update",
                "watch-1",
                patch(None, Some("Watching deploy"), Some("gh run watch 9")),
                Some(task("watch-1", "Watch CI")),
            ),
            Ok(AgentBackgroundTask {
                task_id: "watch-1".to_string(),
                task_type: "monitor".to_string(),
                description: "Watching deploy".to_string(),
                command: Some("gh run watch 9".to_string()),
                parent_task_id: None,
                call_id: None,
            })
        );
        // Naming every field replaces wholesale.
        assert_eq!(
            resolve_task(
                "update",
                "watch-1",
                patch(
                    Some("local_bash"),
                    Some("Run the dev server"),
                    Some("pnpm dev")
                ),
                Some(task("watch-1", "Watch CI")),
            ),
            Ok(AgentBackgroundTask {
                task_id: "watch-1".to_string(),
                task_type: "local_bash".to_string(),
                description: "Run the dev server".to_string(),
                command: Some("pnpm dev".to_string()),
                parent_task_id: None,
                call_id: None,
            })
        );

        // Updating an unknown id registers it, but only with a type.
        match resolve_task("update", "new-1", patch(None, None, None), None) {
            Ok(_) => panic!("update of an unknown task without a type must fail"),
            Err(message) => {
                assert!(message.contains("taskType"), "{message}");
                assert!(message.contains("new-1"), "{message}");
            }
        }
        assert_eq!(
            resolve_task(
                "update",
                "new-1",
                patch(Some("local_agent"), Some("Find it"), None),
                None,
            ),
            Ok(AgentBackgroundTask {
                task_id: "new-1".to_string(),
                task_type: "local_agent".to_string(),
                description: "Find it".to_string(),
                command: None,
                parent_task_id: None,
                call_id: None,
            })
        );
    }
}
