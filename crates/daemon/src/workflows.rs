//! Workflows: multi-step durable runs defined by files in the workflows folder.
//!
//! A run's whole state (definition, variables, step results, and the cursor) is saved as JSON in
//! `workflow_runs.state_json` after every step, so a run resumes exactly where it stopped after
//! a restart. Agent steps go through the normal thread/turn paths; an `ask` step pauses the run
//! until a person answers it through `workflows.answer`.
//!
//! Definitions are JSON files (`{"name", "version", "steps": [...]}`) in
//! `<data_dir>/workflows`. A file with problems keeps its last good version running.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use kingscode_protocol::{
    WorkflowAnswerInput, WorkflowDefinition, WorkflowDefinitionChangeResult,
    WorkflowDefinitionFile, WorkflowDefinitionFiles, WorkflowDefinitionProblem,
    WorkflowDefinitionState, WorkflowQuestion, WorkflowRun, WorkflowRunCancelInput,
    WorkflowRunDetail, WorkflowRunStatus, WorkflowStepDefinition, WorkflowSummary,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::DaemonState;

/// Longest a workflow may sleep in one step, so a bad file cannot park a run for years.
const MAX_SLEEP_SECONDS: i64 = 7 * 24 * 60 * 60;

/// Longest a run's saved state may grow before it is refused.
const MAX_STATE_BYTES: usize = 1024 * 1024;

/// Longest an agent step may wait for its turn to end (six hours).
const AGENT_STEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// Longest a shell step may run before its command is killed.
const SHELL_STEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// How much of each stream a shell step keeps in its result, so the run state stays small.
const MAX_STEP_OUTPUT_BYTES: usize = 64 * 1024;

/// Sweep unreferenced per-run locks opportunistically once the map reaches this size.
const RUN_LOCKS_PRUNE_THRESHOLD: usize = 64;

/// Minimum capacity before shrinking an over-allocated `run_locks` map after pruning.
const RUN_LOCKS_SHRINK_THRESHOLD: usize = 64;

/// Drops per-run lock entries that no other task holds or awaits (`Arc::strong_count == 1`).
///
/// Safe only while holding the outer `run_locks` mutex, which prevents any concurrent `lock_for`
/// call from cloning an entry while its reference count is inspected.
fn prune_unused_lock_entries(locks: &mut HashMap<String, Arc<Mutex<()>>>) -> usize {
    let before = locks.len();
    locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    if locks.capacity() > RUN_LOCKS_SHRINK_THRESHOLD && locks.len() * 4 < locks.capacity() {
        locks.shrink_to_fit();
    }
    before.saturating_sub(locks.len())
}

/// One step's saved result in a run's state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedStep {
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    said: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
}

/// A run's saved state machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunState {
    definition: WorkflowDefinition,
    /// The index of the next step to run; `steps.len()` when the run finished.
    cursor: usize,
    /// ISO time a `sleep` step wakes at.
    #[serde(default)]
    wake_at: Option<String>,
    /// Template variables: the run's start input and each completed step's result.
    #[serde(default)]
    variables: HashMap<String, Value>,
    #[serde(default)]
    steps: HashMap<String, SavedStep>,
    /// The most recently completed step, since `steps` is a map without an order. Defaulted so
    /// states saved before it existed still load.
    #[serde(default)]
    last_step: Option<String>,
    /// The open question's step name, if any.
    #[serde(default)]
    waiting_on: Option<String>,
    /// The reason a cancelled run stopped.
    #[serde(default)]
    cancel_reason: Option<String>,
}

impl RunState {
    /// Whether a `sleep` step is still sleeping at `now_ms`. Compared as instants, not as ISO
    /// text, which sorts wrongly when one side has fractional seconds.
    fn is_sleeping(&self, now_ms: i64) -> bool {
        match self.wake_at.as_deref() {
            Some(wake_at) => match kingscode_core::automation::ms_from_iso(wake_at) {
                Some(wake_ms) => wake_ms > now_ms,
                None => false,
            },
            None => false,
        }
    }
}

/// Whether a run has ended and can never go on.
fn is_ended(status: WorkflowRunStatus) -> bool {
    matches!(
        status,
        WorkflowRunStatus::Completed
            | WorkflowRunStatus::Stopped
            | WorkflowRunStatus::Skipped
            | WorkflowRunStatus::Cancelled
    )
}

/// What a run does after one pass of the executor.
enum Pass {
    /// Waiting for something (a question, a sleep, an agent turn).
    Wait {
        detail: String,
        resumes_at_ms: Option<i64>,
    },
    /// The run ended.
    End {
        status: WorkflowRunStatus,
        detail: Option<String>,
        result: Option<Value>,
    },
}

/// A loaded definition file with what is wrong with it.
struct LoadedFile {
    name: String,
    source: String,
    definitions: Vec<WorkflowDefinition>,
    problems: Vec<WorkflowDefinitionProblem>,
}

/// The workflow service: definitions from disk, and the executor for runs.
///
/// Clones share everything (the daemon handle, the per-run locks, the revision), so the RPC
/// handlers, the wake loop, and the background passes all serialize on the same locks.
#[derive(Clone)]
pub struct WorkflowService {
    /// Weak, since the daemon owns this service; only calls that need the whole daemon
    /// (launching a thread) upgrade it.
    state: std::sync::Weak<DaemonState>,
    store: kingscode_core::CoreStore,
    agent_manager: Arc<kingscode_agents::AgentManager>,
    data_dir: PathBuf,
    /// Serializes passes over one run, so a resume and a tick never run it twice.
    run_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    /// Goes up whenever the definitions are saved or deleted, so clients re-read them.
    revision: Arc<AtomicI64>,
    /// Why the definitions last failed to load, if they did.
    problem: Arc<Mutex<Option<String>>>,
}

impl WorkflowService {
    pub fn new(
        state: std::sync::Weak<DaemonState>,
        store: kingscode_core::CoreStore,
        agent_manager: Arc<kingscode_agents::AgentManager>,
        data_dir: PathBuf,
    ) -> Self {
        Self {
            state,
            store,
            agent_manager,
            data_dir,
            run_locks: Arc::new(Mutex::new(HashMap::new())),
            revision: Arc::new(AtomicI64::new(0)),
            problem: Arc::new(Mutex::new(None)),
        }
    }

    fn state(&self) -> Option<Arc<DaemonState>> {
        self.state.upgrade()
    }

    /// The daemon state, for the calls that need it whole.
    fn daemon(&self) -> Result<Arc<DaemonState>, String> {
        self.state
            .upgrade()
            .ok_or_else(|| "the daemon is shutting down".to_string())
    }

    /// The definitions revision clients re-read on.
    pub fn revision(&self) -> i64 {
        self.revision.load(Ordering::SeqCst)
    }

    /// Marks the definitions changed, with what is wrong with them now.
    pub fn bump_revision(&self, problem: Option<String>) {
        self.revision.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut held) = self.problem.try_lock() {
            *held = problem;
        }
        if let Some(state) = self.state() {
            state
                .automation_hub
                .publish(crate::automation_hub::HubEvent::WorkflowRunsChanged);
        }
    }

    /// Tells clients the runs changed.
    pub fn publish_run_changed(&self) {
        if let Some(state) = self.state() {
            state
                .automation_hub
                .publish(crate::automation_hub::HubEvent::WorkflowRunsChanged);
        }
    }

    /// The folder definitions are read from.
    pub fn directory(&self) -> PathBuf {
        self.data_dir.join("workflows")
    }

    async fn lock_for(&self, run_id: &str) -> Arc<Mutex<()>> {
        let mut guard = self.run_locks.lock().await;
        if guard.len() >= RUN_LOCKS_PRUNE_THRESHOLD {
            let _ = prune_unused_lock_entries(&mut guard);
        }
        Arc::clone(
            guard
                .entry(run_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// Removes `run_id` from `run_locks` once the caller has dropped its guard and `Arc` handle
    /// and no other task holds a reference to that lock.
    async fn prune_run_lock_if_unused(&self, run_id: &str) {
        let mut guard = self.run_locks.lock().await;
        let is_unused = match guard.get(run_id) {
            Some(lock) => Arc::strong_count(lock) == 1,
            None => false,
        };
        if is_unused {
            guard.remove(run_id);
            if guard.capacity() > RUN_LOCKS_SHRINK_THRESHOLD && guard.len() * 4 < guard.capacity() {
                guard.shrink_to_fit();
            }
        }
    }

    /// Sweeps all unreferenced per-run lock entries.
    async fn prune_unused_run_locks(&self) -> usize {
        let mut guard = self.run_locks.lock().await;
        prune_unused_lock_entries(&mut guard)
    }

    // ---- Definitions -----------------------------------------------------------------------

    fn load_files(&self) -> Vec<LoadedFile> {
        let directory = self.directory();
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => return Vec::new(),
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && matches!(path.extension().and_then(|ext| ext.to_str()), Some("json"))
            })
            .collect();
        files.sort();
        files
            .iter()
            .map(|path| {
                let name = match path.file_name().and_then(|n| n.to_str()) {
                    Some(name) => name.to_string(),
                    None => "workflow.json".to_string(),
                };
                let source = match std::fs::read_to_string(path) {
                    Ok(source) => source,
                    Err(_) => String::new(),
                };
                let (definitions, problems) = parse_definition_file(&name, &source);
                LoadedFile {
                    name,
                    source,
                    definitions,
                    problems,
                }
            })
            .collect()
    }

    /// Every registered workflow, at its newest version.
    pub fn summaries(&self) -> Vec<WorkflowSummary> {
        let mut newest: HashMap<String, WorkflowDefinition> = HashMap::new();
        for file in self.load_files() {
            for definition in file.definitions {
                match newest.get(&definition.name) {
                    Some(current) if current.version >= definition.version => {}
                    _ => {
                        newest.insert(definition.name.clone(), definition);
                    }
                }
            }
        }
        let mut summaries: Vec<WorkflowSummary> = newest
            .into_values()
            .map(|definition| WorkflowSummary {
                triggers: vec!["started by hand".to_string()],
                asks: asks_of(&definition),
                name: definition.name,
                version: definition.version,
            })
            .collect();
        summaries.sort_by(|left, right| left.name.cmp(&right.name));
        summaries
    }

    /// The definition files, as the editor lists them.
    pub fn definition_files(&self) -> WorkflowDefinitionFiles {
        let files = self.load_files();
        let mut problems = Vec::new();
        let mut seen: HashMap<String, String> = HashMap::new();
        for file in &files {
            for definition in &file.definitions {
                if let Some(first) = seen.get(&definition.name) {
                    problems.push(WorkflowDefinitionProblem {
                        message: format!(
                            "workflow '{}' is defined in both {first} and {}",
                            definition.name, file.name
                        ),
                        file: Some(file.name.clone()),
                        line: None,
                    });
                } else {
                    seen.insert(definition.name.clone(), file.name.clone());
                }
            }
        }
        let problem = if problems.is_empty() {
            None
        } else {
            Some(format!(
                "{} workflow problem(s) in the folder",
                problems.len()
            ))
        };
        WorkflowDefinitionFiles {
            directory: self.directory().to_string_lossy().into_owned(),
            single: false,
            files: files
                .iter()
                .map(|file| WorkflowDefinitionFile {
                    name: file.name.clone(),
                    source: file.source.clone(),
                    workflows: file
                        .definitions
                        .iter()
                        .map(|d| format!("{}@{}", d.name, d.version))
                        .collect(),
                    problems: file.problems.clone(),
                })
                .collect(),
            problems,
            revision: self.revision(),
            problem,
        }
    }

    /// Writes one file and reports what is wrong with it now.
    pub fn save_definition(
        &self,
        name: &str,
        source: &str,
    ) -> Result<WorkflowDefinitionChangeResult, String> {
        if name.is_empty() || name.contains('/') || name.contains('\\') || name.starts_with('.') {
            return Err(
                "a definition file name is a plain file name, such as release.json".to_string(),
            );
        }
        let file_name = if name.ends_with(".json") {
            name.to_string()
        } else {
            format!("{name}.json")
        };
        let (_, problems) = parse_definition_file(&file_name, source);
        if let Err(err) = std::fs::create_dir_all(self.directory()) {
            return Err(format!("could not create the workflows folder: {err}"));
        }
        if let Err(err) = std::fs::write(self.directory().join(&file_name), source) {
            return Err(format!("could not write {file_name}: {err}"));
        }
        self.bump_revision(problems.first().map(|p| p.message.clone()));
        Ok(WorkflowDefinitionChangeResult {
            changed: true,
            problems,
        })
    }

    /// Deletes one file. A missing file is not an error, so a repeated delete is harmless.
    pub fn delete_definition(&self, name: &str) -> Result<WorkflowDefinitionChangeResult, String> {
        let file_name = if name.ends_with(".json") {
            name.to_string()
        } else {
            format!("{name}.json")
        };
        if file_name.contains('/') || file_name.contains('\\') {
            return Err("a definition file name is a plain file name".to_string());
        }
        match std::fs::remove_file(self.directory().join(&file_name)) {
            Ok(()) => {
                self.bump_revision(None);
                Ok(WorkflowDefinitionChangeResult {
                    changed: true,
                    problems: Vec::new(),
                })
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Ok(WorkflowDefinitionChangeResult {
                    changed: false,
                    problems: Vec::new(),
                })
            }
            Err(err) => Err(format!("could not delete {file_name}: {err}")),
        }
    }

    /// The newest version of `name`, if a file defines it.
    fn find(&self, name: &str) -> Option<WorkflowDefinition> {
        let mut best: Option<WorkflowDefinition> = None;
        for file in self.load_files() {
            for definition in file.definitions {
                if definition.name != name {
                    continue;
                }
                match &best {
                    Some(current) if current.version >= definition.version => {}
                    _ => best = Some(definition),
                }
            }
        }
        best
    }

    // ---- Runs ------------------------------------------------------------------------------

    /// Starts `workflow` for `input` and runs it until it waits or ends.
    pub async fn start(
        &self,
        workflow: &str,
        input: Value,
        parent: Option<(&str, &str)>,
        title: Option<String>,
    ) -> Result<String, String> {
        let definition = match self.find(workflow) {
            Some(definition) => definition,
            None => return Err(format!("workflow '{workflow}' is not defined")),
        };
        let mut variables = HashMap::new();
        variables.insert("input".to_string(), input);
        let state = RunState {
            definition: definition.clone(),
            cursor: 0,
            wake_at: None,
            variables,
            steps: HashMap::new(),
            last_step: None,
            waiting_on: None,
            cancel_reason: None,
        };
        let state_json = match serde_json::to_string(&state) {
            Ok(state_json) => state_json,
            Err(err) => return Err(format!("could not encode the run: {err}")),
        };
        let title = match title {
            Some(title) => title,
            None => definition.name.clone(),
        };
        let run_id = match self
            .store
            .create_workflow_run(
                &definition.name,
                definition.version,
                &title,
                &state_json,
                parent.map(|(run, _)| run),
                parent.map(|(_, step)| step),
            )
            .await
        {
            Ok(run_id) => run_id,
            Err(err) => return Err(err.to_string()),
        };
        self.advance_in_background(&run_id);
        Ok(run_id)
    }

    /// Runs a pass over `run_id` off the caller, so an RPC never waits on an agent step (which
    /// can take hours). The pass takes the run's lock, so it never overlaps another one.
    fn advance_in_background(&self, run_id: &str) {
        let workflows = self.clone_ref();
        let run_id = run_id.to_string();
        tokio::spawn(async move {
            if let Err(err) = workflows.advance(&run_id).await {
                warn!(run = %run_id, error = %err, "could not advance a workflow run");
            }
        });
    }

    /// Resumes a paused or waiting run. The pass runs in the background; this returns the run
    /// as it stands.
    pub async fn resume(&self, run_id: &str) -> Result<WorkflowRun, String> {
        let run = match self.store.get_workflow_run(run_id).await {
            Ok(run) => run,
            Err(err) => return Err(err.to_string()),
        };
        if !is_ended(run.status) {
            self.advance_in_background(run_id);
        }
        Ok(run)
    }

    /// Cancels a run; its step in flight is not interrupted, but nothing more starts. A run that
    /// already finished is returned unchanged.
    ///
    /// This does not wait for the run's lock, since a pass can hold it for hours on an agent
    /// step. The store refuses to overwrite a cancelled run, and a pass checks for cancellation
    /// before each step, so the in-flight pass stops at the next step boundary.
    pub async fn cancel(&self, input: &WorkflowRunCancelInput) -> Result<WorkflowRun, String> {
        let reason = match &input.reason {
            Some(reason) => reason.clone(),
            None => "cancelled by the user".to_string(),
        };
        if let Err(err) = self.store.cancel_workflow_run(&input.run_id, &reason).await {
            return Err(err.to_string());
        }
        self.publish_run_changed();
        match self.store.get_workflow_run(&input.run_id).await {
            Ok(run) => Ok(run),
            Err(err) => Err(err.to_string()),
        }
    }

    /// Answers a question and lets the run go on.
    pub async fn answer(&self, input: &WorkflowAnswerInput) -> Result<WorkflowRun, String> {
        let answer = json!({
            "choice": input.choice,
            "reason": input.reason,
        });
        let answered = match self
            .store
            .answer_workflow_question(&input.run_id, &input.name, &answer)
            .await
        {
            Ok(answered) => answered,
            Err(err) => return Err(err.to_string()),
        };
        if !answered {
            return Err(format!("question '{}' is not open", input.name));
        }
        let lock = self.lock_for(&input.run_id).await;
        let guard = lock.lock().await;
        let update_res = self.apply_answer_locked(input, &answer).await;
        drop(guard);
        drop(lock);
        self.prune_run_lock_if_unused(&input.run_id).await;
        if let Err(err) = update_res {
            return Err(err);
        }
        self.publish_run_changed();
        self.advance_in_background(&input.run_id);
        match self.store.get_workflow_run(&input.run_id).await {
            Ok(run) => Ok(run),
            Err(err) => Err(err.to_string()),
        }
    }

    async fn apply_answer_locked(
        &self,
        input: &WorkflowAnswerInput,
        answer: &Value,
    ) -> Result<(), String> {
        let mut state = match self.read_state(&input.run_id).await {
            Ok(state) => state,
            Err(err) => return Err(err),
        };
        if state.waiting_on.as_deref() == Some(input.name.as_str()) {
            state.waiting_on = None;
            let step_name = input.name.clone();
            // The ask step's row was left "running" while it waited; it is done now.
            if let Ok(position) = i64::try_from(state.cursor)
                && let Err(err) = self
                    .store
                    .upsert_workflow_step(
                        &input.run_id,
                        position,
                        &step_name,
                        "ask",
                        "completed",
                        None,
                        last_thread_id(&state).as_deref(),
                        Some(answer),
                        None,
                    )
                    .await
            {
                return Err(err.to_string());
            }
            if let Some(saved) = state.steps.get_mut(&step_name) {
                saved.result = Some(answer.clone());
            } else {
                state.steps.insert(
                    step_name.clone(),
                    SavedStep {
                        result: Some(answer.clone()),
                        said: None,
                        thread_id: None,
                    },
                );
            }
            state.last_step = Some(step_name);
            state
                .variables
                .insert(format!("steps.{}", input.name), answer.clone());
            state.cursor = state.cursor.saturating_add(1);
            let state_json = match self.save_state(&input.run_id, &state).await {
                Ok(state_json) => state_json,
                Err(err) => return Err(err),
            };
            if let Err(err) = self
                .store
                .update_workflow_run(
                    &input.run_id,
                    WorkflowRunStatus::Running,
                    None,
                    None,
                    &state_json,
                    self.pauses(&input.run_id).await,
                    None,
                )
                .await
            {
                return Err(err.to_string());
            }
        }
        Ok(())
    }

    /// The runs waiting on a question, a sleep, or a person, as a list for `workflows.about`.
    pub async fn open_questions(&self) -> Result<Vec<WorkflowQuestion>, String> {
        match self.store.open_workflow_questions().await {
            Ok(questions) => Ok(questions),
            Err(err) => Err(err.to_string()),
        }
    }

    /// One run with its steps and references.
    pub async fn detail(&self, run_id: &str) -> Result<WorkflowRunDetail, String> {
        let run = match self.store.get_workflow_run(run_id).await {
            Ok(run) => run,
            Err(err) => return Err(err.to_string()),
        };
        let steps = match self.store.list_workflow_steps(run_id).await {
            Ok(steps) => steps,
            Err(err) => return Err(err.to_string()),
        };
        let references = match self.store.workflow_run_references(run_id).await {
            Ok(references) => references,
            Err(err) => return Err(err.to_string()),
        };
        Ok(WorkflowRunDetail {
            run,
            steps,
            references,
        })
    }

    // ---- Executor --------------------------------------------------------------------------

    /// Runs a run until it waits or ends, holding its lock.
    pub async fn advance(&self, run_id: &str) -> Result<WorkflowRun, String> {
        let lock = self.lock_for(run_id).await;
        let guard = lock.lock().await;
        let result = self.advance_locked(run_id).await;
        drop(guard);
        drop(lock);
        self.prune_run_lock_if_unused(run_id).await;
        result
    }

    /// Every run that can go on now: waiting runs whose sleep or question has arrived.
    ///
    /// Each run advances in its own task, so one slow run (an agent step waits hours) never holds
    /// up the others. A run whose lock is held is skipped, so ticks do not pile up tasks for it.
    pub async fn tick(&self, _now_ms: i64) -> usize {
        let Some(daemon) = self.state() else {
            return 0;
        };
        let run_ids = match daemon.store.active_workflow_run_ids().await {
            Ok(ids) => ids,
            Err(err) => {
                warn!(error = %err, "could not list active workflow runs");
                let _ = self.prune_unused_run_locks().await;
                return 0;
            }
        };
        let mut started = 0;
        let now_ms = crate::now_ms();
        for run_id in run_ids {
            let can_go = match self.read_state(&run_id).await {
                Ok(state) => state.waiting_on.is_none() && !state.is_sleeping(now_ms),
                Err(_) => false,
            };
            if !can_go {
                continue;
            }
            // Skip a run another pass is already on, rather than queueing behind it. The guard
            // moves into the task, so later ticks see the run as locked until it finishes.
            let lock = self.lock_for(&run_id).await;
            let guard = match lock.try_lock_owned() {
                Ok(guard) => guard,
                Err(_) => continue,
            };
            let workflows = self.clone_ref();
            tokio::spawn(async move {
                let result = workflows.advance_locked(&run_id).await;
                drop(guard);
                workflows.prune_run_lock_if_unused(&run_id).await;
                if let Err(err) = result {
                    warn!(run = %run_id, error = %err, "could not advance a workflow run");
                }
            });
            started += 1;
        }
        let _ = self.prune_unused_run_locks().await;
        started
    }

    async fn read_state(&self, run_id: &str) -> Result<RunState, String> {
        let value = match self.store.get_workflow_run_state(run_id).await {
            Ok(value) => value,
            Err(err) => return Err(err.to_string()),
        };
        match serde_json::from_value(value) {
            Ok(state) => Ok(state),
            Err(err) => Err(format!("could not read the run's state: {err}")),
        }
    }

    async fn save_state(&self, _run_id: &str, state: &RunState) -> Result<String, String> {
        let state_json = match serde_json::to_string(state) {
            Ok(state_json) => state_json,
            Err(err) => return Err(format!("could not encode the run's state: {err}")),
        };
        if state_json.len() > MAX_STATE_BYTES {
            return Err("the run's state grew too large".to_string());
        }
        Ok(state_json)
    }

    async fn pauses(&self, run_id: &str) -> i64 {
        match self.store.get_workflow_run(run_id).await {
            Ok(run) => run.pauses,
            Err(_) => 0,
        }
    }

    /// Whether the run was cancelled (possibly while this pass was on a step).
    async fn is_cancelled(&self, run_id: &str) -> bool {
        matches!(
            self.store.get_workflow_run(run_id).await,
            Ok(run) if run.status == WorkflowRunStatus::Cancelled
        )
    }

    async fn advance_locked(&self, run_id: &str) -> Result<WorkflowRun, String> {
        let mut state = match self.read_state(run_id).await {
            Ok(state) => state,
            Err(err) => return Err(err),
        };
        match self.run_pass(run_id, &mut state).await {
            Pass::Wait {
                detail,
                resumes_at_ms,
            } => {
                let state_json = match self.save_state(run_id, &state).await {
                    Ok(state_json) => state_json,
                    Err(err) => return Err(err),
                };
                if let Err(err) = self
                    .store
                    .update_workflow_run(
                        run_id,
                        WorkflowRunStatus::Waiting,
                        Some(&detail),
                        None,
                        &state_json,
                        self.pauses(run_id).await,
                        resumes_at_ms,
                    )
                    .await
                {
                    return Err(err.to_string());
                }
                self.publish_run_changed();
            }
            Pass::End {
                status,
                detail,
                result,
            } => {
                let state_json = match self.save_state(run_id, &state).await {
                    Ok(state_json) => state_json,
                    Err(err) => return Err(err),
                };
                if let Err(err) = self
                    .store
                    .update_workflow_run(
                        run_id,
                        status,
                        detail.as_deref(),
                        result.as_ref(),
                        &state_json,
                        self.pauses(run_id).await,
                        None,
                    )
                    .await
                {
                    return Err(err.to_string());
                }
                self.publish_run_changed();
            }
        }
        match self.store.get_workflow_run(run_id).await {
            Ok(run) => Ok(run),
            Err(err) => Err(err.to_string()),
        }
    }

    /// Runs steps from the cursor until one waits or the run ends.
    async fn run_pass(&self, run_id: &str, state: &mut RunState) -> Pass {
        let steps = state.definition.steps.clone();
        while let Some(step) = steps.get(state.cursor).cloned() {
            // A cancel does not wait for this pass; it is honoured at the next step.
            if self.is_cancelled(run_id).await {
                return Pass::End {
                    status: WorkflowRunStatus::Cancelled,
                    detail: None,
                    result: None,
                };
            }
            let position = match i64::try_from(state.cursor) {
                Ok(position) => position,
                Err(_) => 0,
            };
            if let Some(wake_at) = state.wake_at.clone() {
                if state.is_sleeping(crate::now_ms()) {
                    return Pass::Wait {
                        detail: format!("sleeping until {wake_at}"),
                        resumes_at_ms: kingscode_core::automation::ms_from_iso(&wake_at),
                    };
                }
                state.wake_at = None;
                if let Err(err) = self
                    .store
                    .upsert_workflow_step(
                        run_id,
                        position,
                        &step.name,
                        "sleep",
                        "completed",
                        None,
                        None,
                        None,
                        None,
                    )
                    .await
                {
                    return self
                        .fail_run(run_id, state, &step.name, err.to_string())
                        .await;
                }
                state.cursor += 1;
                continue;
            }
            if let Err(err) = self
                .store
                .upsert_workflow_step(
                    run_id,
                    position,
                    &step.name,
                    step_kind(&step),
                    "running",
                    None,
                    None,
                    None,
                    None,
                )
                .await
            {
                return self
                    .fail_run(run_id, state, &step.name, err.to_string())
                    .await;
            }
            match self.execute_step(run_id, state, &step).await {
                Ok(StepOutcome::Done {
                    result,
                    said,
                    thread_id,
                }) => {
                    state.steps.insert(
                        step.name.clone(),
                        SavedStep {
                            result: result.clone(),
                            said: said.clone(),
                            thread_id: thread_id.clone(),
                        },
                    );
                    if let Some(result) = &result {
                        state
                            .variables
                            .insert(format!("steps.{}", step.name), result.clone());
                    }
                    state.last_step = Some(step.name.clone());
                    if let Err(err) = self
                        .store
                        .upsert_workflow_step(
                            run_id,
                            position,
                            &step.name,
                            step_kind(&step),
                            "completed",
                            None,
                            thread_id.as_deref(),
                            result.as_ref(),
                            said.as_deref(),
                        )
                        .await
                    {
                        return self
                            .fail_run(run_id, state, &step.name, err.to_string())
                            .await;
                    }
                    state.cursor += 1;
                }
                Ok(StepOutcome::Wait {
                    detail,
                    resumes_at_ms,
                }) => {
                    return Pass::Wait {
                        detail,
                        resumes_at_ms,
                    };
                }
                Ok(StepOutcome::Asked { detail }) => {
                    return Pass::Wait {
                        detail,
                        resumes_at_ms: None,
                    };
                }
                Err(reason) => {
                    let pauses = self.pauses(run_id).await.saturating_add(1);
                    if let Err(err) = self
                        .store
                        .update_workflow_run(
                            run_id,
                            WorkflowRunStatus::Paused,
                            Some(&format!("{}: {reason}", step.name)),
                            None,
                            &match self.save_state(run_id, state).await {
                                Ok(json) => json,
                                Err(err) => err,
                            },
                            pauses,
                            None,
                        )
                        .await
                    {
                        return Pass::End {
                            status: WorkflowRunStatus::Paused,
                            detail: Some(err.to_string()),
                            result: None,
                        };
                    }
                    self.publish_run_changed();
                    return Pass::End {
                        status: WorkflowRunStatus::Paused,
                        detail: Some(format!("{}: {reason}", step.name)),
                        result: None,
                    };
                }
            }
        }
        let result = match state.last_step.as_ref() {
            Some(last) => match state.steps.get(last) {
                Some(step) => step.result.clone(),
                None => None,
            },
            None => None,
        };
        Pass::End {
            status: WorkflowRunStatus::Completed,
            detail: None,
            result,
        }
    }

    async fn fail_run(&self, run_id: &str, state: &RunState, step: &str, reason: String) -> Pass {
        let _ = self
            .store
            .update_workflow_run(
                run_id,
                WorkflowRunStatus::Paused,
                Some(&format!("{step}: {reason}")),
                None,
                &match self.save_state(run_id, state).await {
                    Ok(json) => json,
                    Err(err) => err,
                },
                self.pauses(run_id).await.saturating_add(1),
                None,
            )
            .await;
        self.publish_run_changed();
        Pass::End {
            status: WorkflowRunStatus::Paused,
            detail: Some(format!("{step}: {reason}")),
            result: None,
        }
    }

    async fn execute_step(
        &self,
        run_id: &str,
        state: &mut RunState,
        step: &WorkflowStepDefinition,
    ) -> Result<StepOutcome, String> {
        let value = match &step.value {
            Some(value) => value.clone(),
            None => String::new(),
        };
        match step.kind.as_str() {
            "agent" | "prompt" => {
                let prompt = match render(&value, &state.variables) {
                    Ok(prompt) => prompt,
                    Err(err) => return Err(err),
                };
                let project_id = match step.project_id.clone().or_else(|| {
                    state
                        .variables
                        .get("projectId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                }) {
                    Some(id) => id,
                    None => {
                        return Err("the step names no project and the run has none".to_string());
                    }
                };
                let (thread_id, turn_id) =
                    match self.agent_thread(state, step, &project_id, &prompt).await {
                        Ok(ids) => ids,
                        Err(err) => return Err(err),
                    };
                Ok(StepOutcome::Done {
                    result: Some(json!({
                        "threadId": thread_id,
                        "prompt": prompt,
                        "turnId": turn_id,
                    })),
                    said: None,
                    thread_id: Some(thread_id),
                })
            }
            "ask" => {
                let question = match render(&value, &state.variables) {
                    Ok(question) => question,
                    Err(err) => return Err(err),
                };
                let request = json!({
                    "title": question,
                    "choices": step.choices.iter().map(|choice| json!({
                        "value": choice,
                        "description": null,
                        "requireReason": false,
                    })).collect::<Vec<_>>(),
                });
                let thread_id = last_thread_id(state);
                let is_new = match self
                    .store
                    .ask_workflow_question(run_id, &step.name, &request, None, thread_id.as_deref())
                    .await
                {
                    Ok(is_new) => is_new,
                    Err(err) => return Err(err.to_string()),
                };
                if is_new {
                    self.publish_run_changed();
                }
                let answer = match self
                    .store
                    .workflow_question_answer(run_id, &step.name)
                    .await
                {
                    Ok(answer) => answer,
                    Err(err) => return Err(err.to_string()),
                };
                match answer {
                    Some(answer) => {
                        state
                            .variables
                            .insert(format!("steps.{}", step.name), answer.clone());
                        Ok(StepOutcome::Done {
                            result: Some(answer),
                            said: None,
                            thread_id,
                        })
                    }
                    None => {
                        state.waiting_on = Some(step.name.clone());
                        Ok(StepOutcome::Asked {
                            detail: format!("waiting for an answer to '{}'", step.name),
                        })
                    }
                }
            }
            "sleep" => {
                let seconds: i64 = match value.trim().parse() {
                    Ok(seconds) => seconds,
                    Err(_) => 0,
                };
                let seconds = seconds.clamp(0, MAX_SLEEP_SECONDS);
                let wake_at = kingscode_core::automation::iso_from_ms(
                    crate::now_ms().saturating_add(seconds * 1000),
                );
                state.wake_at = Some(wake_at.clone());
                Ok(StepOutcome::Wait {
                    detail: format!("sleeping until {wake_at}"),
                    resumes_at_ms: kingscode_core::automation::ms_from_iso(&wake_at),
                })
            }
            "shell" => self.shell_step(state, step, &value).await,
            "set" => {
                let rendered = match render(&value, &state.variables) {
                    Ok(rendered) => rendered,
                    Err(err) => return Err(err),
                };
                state
                    .variables
                    .insert(step.name.clone(), Value::String(rendered.clone()));
                Ok(StepOutcome::Done {
                    result: Some(Value::String(rendered)),
                    said: None,
                    thread_id: None,
                })
            }
            other => Err(format!("unknown step kind '{other}'")),
        }
    }

    /// Runs a shell step: the command text is literal, and the run's variables reach it only as
    /// environment variables (`{{name}}` becomes `$KC_NAME`), so run input cannot inject shell
    /// syntax. The command runs in the step's (or run's) project folder when there is one, is
    /// killed after [`SHELL_STEP_TIMEOUT`], and keeps at most [`MAX_STEP_OUTPUT_BYTES`] of each
    /// stream in its result.
    async fn shell_step(
        &self,
        state: &RunState,
        step: &WorkflowStepDefinition,
        command: &str,
    ) -> Result<StepOutcome, String> {
        if command.contains("{{") {
            return Err(
                "a shell command is not templated: use $KC_<NAME> environment variables instead of {{...}}"
                    .to_string(),
            );
        }
        let mut process = tokio::process::Command::new("/bin/sh");
        process.arg("-c").arg(command).kill_on_drop(true);
        for (name, value) in &state.variables {
            let env_name = format!("KC_{}", env_name(name));
            let env_value = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            process.env(env_name, env_value);
        }
        let project_id = match &step.project_id {
            Some(id) => Some(id.clone()),
            None => state
                .variables
                .get("projectId")
                .and_then(Value::as_str)
                .map(str::to_string),
        };
        let mut current_dir = self.data_dir.clone();
        if let Some(id) = project_id {
            match self.store.get_project(&id).await {
                Ok(project) => current_dir = PathBuf::from(project.root_path),
                Err(err) => {
                    warn!(project = %id, error = %err, "workflow shell step: unknown project")
                }
            }
        }
        process.current_dir(current_dir);
        let output = match tokio::time::timeout(SHELL_STEP_TIMEOUT, process.output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => return Err(format!("could not run the command: {err}")),
            Err(_) => {
                return Err(format!(
                    "the command did not finish within {} minutes and was killed",
                    SHELL_STEP_TIMEOUT.as_secs() / 60
                ));
            }
        };
        let stdout = tail(
            &String::from_utf8_lossy(&output.stdout),
            MAX_STEP_OUTPUT_BYTES,
        );
        let stderr = tail(
            &String::from_utf8_lossy(&output.stderr),
            MAX_STEP_OUTPUT_BYTES,
        );
        let result = json!({
            "code": output.status.code(),
            "stdout": stdout,
            "stderr": stderr,
        });
        if !output.status.success() {
            return Err(format!("the command exited with {}", output.status));
        }
        Ok(StepOutcome::Done {
            result: Some(result),
            said: None,
            thread_id: None,
        })
    }

    /// Launches (or reuses) the thread for an agent step, sends the prompt, and waits for the
    /// turn to end. Returns the thread and turn ids.
    async fn agent_thread(
        &self,
        state: &mut RunState,
        step: &WorkflowStepDefinition,
        project_id: &str,
        prompt: &str,
    ) -> Result<(String, String), String> {
        let reused = step
            .thread_from
            .as_ref()
            .and_then(|from| state.steps.get(from))
            .and_then(|saved| saved.thread_id.clone());
        let thread_id = match reused {
            Some(thread_id) => thread_id,
            None => {
                let params = kingscode_protocol::ThreadCreateParams {
                    id: None,
                    project_id: project_id.to_string(),
                    title: Some(format!("Workflow: {}", step.name)),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: Some(kingscode_protocol::WorkspaceMode::Local),
                    runtime_mode: None,
                    interaction_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                };
                let daemon = match self.daemon() {
                    Ok(daemon) => daemon,
                    Err(err) => return Err(err),
                };
                match crate::ws::create_thread_internal(&daemon, params, None).await {
                    Ok(thread) => thread.id,
                    Err(err) => return Err(err.message),
                }
            }
        };
        // Subscribe before the turn starts, so its end cannot be missed.
        let ends = crate::turn_wait::subscribe(&self.store);
        let turn = match self
            .agent_manager
            .send_turn(
                &thread_id,
                prompt.to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                None,
            )
            .await
        {
            Ok(turn) => turn,
            Err(err) => return Err(err.to_string()),
        };
        let end =
            crate::turn_wait::wait_for_turn_end(&self.store, ends, &turn.id, AGENT_STEP_TIMEOUT)
                .await;
        if !end.succeeded() {
            return Err(end.describe().to_string());
        }
        Ok((thread_id, turn.id))
    }
}

/// The outcome of one step.
enum StepOutcome {
    Done {
        result: Option<Value>,
        said: Option<String>,
        thread_id: Option<String>,
    },
    Wait {
        detail: String,
        resumes_at_ms: Option<i64>,
    },
    Asked {
        detail: String,
    },
}

fn step_kind(step: &WorkflowStepDefinition) -> &'static str {
    match step.kind.as_str() {
        "ask" => "ask",
        "sleep" => "sleep",
        "agent" | "prompt" => "agent",
        _ => "step",
    }
}

/// The kinds of question a definition declares, for its summary.
fn asks_of(definition: &WorkflowDefinition) -> Option<Vec<kingscode_protocol::WorkflowSummaryAsk>> {
    let asks: Vec<kingscode_protocol::WorkflowSummaryAsk> = definition
        .steps
        .iter()
        .filter(|step| step.kind == "ask")
        .map(|step| kingscode_protocol::WorkflowSummaryAsk {
            kind: step.name.clone(),
            label: match &step.value {
                Some(value) => value.clone(),
                None => step.name.clone(),
            },
        })
        .collect();
    if asks.is_empty() { None } else { Some(asks) }
}

/// The thread of the most recent step that has one, in step-definition order before the cursor.
fn last_thread_id(state: &RunState) -> Option<String> {
    let before = match state
        .definition
        .steps
        .get(..state.cursor.min(state.definition.steps.len()))
    {
        Some(before) => before,
        None => return None,
    };
    for step in before.iter().rev() {
        if let Some(saved) = state.steps.get(&step.name)
            && saved.thread_id.is_some()
        {
            return saved.thread_id.clone();
        }
    }
    None
}

/// An environment variable name for a variable name: uppercased, with anything that is not
/// alphanumeric replaced by `_` (`input.name` becomes `INPUT_NAME`).
fn env_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// The last `max` bytes of `text`, on a character boundary, with a note when it was cut.
fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let rest = match text.get(start..) {
        Some(rest) => rest,
        None => "",
    };
    format!("[... {} bytes cut ...]\n{rest}", start)
}

/// Fills `{{name}}` from the variables (`input.x`, `steps.y`, or a set step's name). A missing
/// name stays literal, so the run shows what was not provided.
fn render(template: &str, variables: &HashMap<String, Value>) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}").map(|end| start + end) else {
            break;
        };
        out.push_str(&rest[..start]);
        let name = rest[start + 2..end].trim();
        let value = match variables.get(name) {
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => match name
                .split_once('.')
                .and_then(|(root, child)| variables.get(root).and_then(|value| value.get(child)))
            {
                Some(Value::String(text)) => text.clone(),
                Some(other) => other.to_string(),
                None => format!("{{{{{name}}}}}"),
            },
        };
        out.push_str(&value);
        rest = &rest[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Reads one definition file, keeping every workflow that loads and reporting the rest.
fn parse_definition_file(
    file: &str,
    source: &str,
) -> (Vec<WorkflowDefinition>, Vec<WorkflowDefinitionProblem>) {
    let mut definitions = Vec::new();
    let mut problems = Vec::new();
    let value: Value = match serde_json::from_str(source) {
        Ok(value) => value,
        Err(err) => {
            problems.push(WorkflowDefinitionProblem {
                message: format!("not valid JSON: {err}"),
                file: Some(file.to_string()),
                line: None,
            });
            return (definitions, problems);
        }
    };
    // One object or an array of them; a `workflows` array inside an object works too.
    let entries: Vec<Value> = match value {
        Value::Array(entries) => entries,
        Value::Object(mut object) => match object.remove("workflows") {
            Some(Value::Array(entries)) => entries,
            Some(other) => vec![other],
            None => vec![Value::Object(object)],
        },
        other => vec![other],
    };
    for entry in entries {
        match serde_json::from_value::<WorkflowDefinition>(entry) {
            Ok(definition) => {
                let mut step_problems = Vec::new();
                if definition.name.trim().is_empty() {
                    step_problems.push("a workflow needs a name".to_string());
                }
                if definition.steps.is_empty() {
                    step_problems.push(format!("workflow '{}' has no steps", definition.name));
                }
                let mut names = std::collections::HashSet::new();
                for step in &definition.steps {
                    if !names.insert(step.name.clone()) {
                        step_problems.push(format!(
                            "workflow '{}' has two steps named '{}'",
                            definition.name, step.name
                        ));
                    }
                }
                for problem in step_problems {
                    problems.push(WorkflowDefinitionProblem {
                        message: problem,
                        file: Some(file.to_string()),
                        line: None,
                    });
                }
                definitions.push(definition);
            }
            Err(err) => problems.push(WorkflowDefinitionProblem {
                message: format!("a workflow did not load: {err}"),
                file: Some(file.to_string()),
                line: None,
            }),
        }
    }
    (definitions, problems)
}

/// The definition state a run or list shows.
pub fn definition_state(revision: i64, problem: Option<String>) -> WorkflowDefinitionState {
    WorkflowDefinitionState { revision, problem }
}

/// Spawns the loop that wakes waiting runs: resumes sleeps, and notices definition changes.
pub fn spawn_workflow_loop(state: Arc<DaemonState>) {
    // The loop holds the service directly, since it cannot borrow it from a state that may go.
    let Some(workflows) = state
        .services
        .get()
        .map(|services| services.workflows.clone_ref())
    else {
        return;
    };
    tokio::spawn(async move {
        let mut hub = state.automation_hub.subscribe();
        loop {
            if state
                .shutting_down
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return;
            }
            let settings = crate::background::UiSettingsView::load(&state.store).await;
            if settings.bool("workflowsEnabled", false) {
                let advanced = workflows.tick(crate::now_ms()).await;
                if advanced > 0 {
                    info!(advanced, "workflow runs advanced");
                }
            }
            // Agent steps wait for their turn inside the pass, so thread traffic is not a reason
            // to wake; a run change (start, answer, resume) or the poll interval is.
            let wait = std::time::Duration::from_secs(30);
            let deadline = tokio::time::Instant::now() + wait;
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => {}
                received = hub.recv() => {
                    if matches!(received, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                        return;
                    }
                }
            }
        }
    });
}

impl WorkflowService {
    /// A handle to the same service (shared locks, revision, and daemon handle).
    pub fn clone_ref(&self) -> Self {
        self.clone()
    }
}

/// The project a workflow run may use: the first project, for runs started without one.
pub async fn first_project_id(state: &DaemonState) -> Option<String> {
    match state.store.list_projects().await {
        Ok(projects) => projects.first().map(|project| project.id.clone()),
        Err(_) => None,
    }
}

/// Whether `path` is inside the workflows folder (for the editor's file checks).
pub fn is_workflow_file(directory: &Path, path: &Path) -> bool {
    path.starts_with(directory)
}

/// The workflow title for a run, from its definition and the first variable.
pub fn run_title(definition: &WorkflowDefinition, input: &Value) -> String {
    if let Some(title) = input.get("title").and_then(Value::as_str) {
        return title.to_string();
    }
    definition.name.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_good_file_loads() {
        let source = r#"{
          "name": "release",
          "version": 1,
          "steps": [
            {"name": "check", "kind": "shell", "value": "git status"},
            {"name": "ship", "kind": "ask", "value": "Ship it?", "choices": ["yes", "no"]}
          ]
        }"#;
        let (definitions, problems) = parse_definition_file("release.json", source);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(definitions.len(), 1);
        assert_eq!(definitions.first().map(|d| d.steps.len()), Some(2));
    }

    #[test]
    fn a_bad_file_is_reported_and_nothing_runs() {
        let (definitions, problems) = parse_definition_file("bad.json", "{not json");
        assert!(definitions.is_empty());
        assert_eq!(problems.len(), 1);
        assert!(
            problems
                .first()
                .is_some_and(|p| p.message.contains("not valid JSON"))
        );
    }

    #[test]
    fn duplicate_step_names_are_reported() {
        let source = r#"{"name": "dup", "version": 1, "steps": [
          {"name": "same", "kind": "set", "value": "1"},
          {"name": "same", "kind": "set", "value": "2"}
        ]}"#;
        let (definitions, problems) = parse_definition_file("dup.json", source);
        assert_eq!(definitions.len(), 1);
        assert!(
            problems
                .iter()
                .any(|p| p.message.contains("two steps named"))
        );
    }

    #[test]
    fn an_array_file_defines_many() {
        let source = r#"[
          {"name": "a", "version": 1, "steps": [{"name": "s", "kind": "set", "value": "x"}]},
          {"name": "b", "version": 2, "steps": [{"name": "s", "kind": "set", "value": "y"}]}
        ]"#;
        let (definitions, problems) = parse_definition_file("many.json", source);
        assert!(problems.is_empty());
        assert_eq!(definitions.len(), 2);
    }

    #[test]
    fn sleeping_compares_instants_not_text() {
        let state = |wake_at: &str| RunState {
            definition: WorkflowDefinition {
                name: "w".to_string(),
                version: 1,
                description: None,
                steps: Vec::new(),
            },
            cursor: 0,
            wake_at: Some(wake_at.to_string()),
            variables: HashMap::new(),
            steps: HashMap::new(),
            last_step: None,
            waiting_on: None,
            cancel_reason: None,
        };
        let Some(at) = kingscode_core::automation::ms_from_iso("2024-01-01T00:00:00Z") else {
            panic!("a valid time");
        };
        // Same second, half a second later: as text ".5Z" sorts before "Z", as instants it is later.
        assert!(state("2024-01-01T00:00:00.5Z").is_sleeping(at));
        assert!(!state("2024-01-01T00:00:00Z").is_sleeping(at + 500));
    }

    #[test]
    fn prune_unused_run_locks_drops_finished_and_keeps_held_entries() {
        let mut locks: HashMap<String, Arc<Mutex<()>>> = HashMap::new();
        let active_lock = Arc::new(Mutex::new(()));
        locks.insert("run-active".to_string(), Arc::clone(&active_lock));
        for idx in 0..80 {
            locks.insert(format!("run-done-{idx}"), Arc::new(Mutex::new(())));
        }

        let removed = prune_unused_lock_entries(&mut locks);
        assert_eq!(removed, 80);
        assert_eq!(locks.len(), 1);
        assert!(locks.contains_key("run-active"));

        drop(active_lock);
        let removed_after_drop = prune_unused_lock_entries(&mut locks);
        assert_eq!(removed_after_drop, 1);
        assert!(locks.is_empty());
    }

    #[test]
    fn templates_fill_from_variables() {
        let mut variables = HashMap::new();
        variables.insert("input".to_string(), json!({"name": "Kings"}));
        variables.insert("who".to_string(), Value::String("code".to_string()));
        let rendered = match render(
            "hello {{input.name}} and {{who}} and {{missing}}",
            &variables,
        ) {
            Ok(rendered) => rendered,
            Err(err) => err,
        };
        assert_eq!(rendered, "hello Kings and code and {{missing}}");
    }
}
