//! Agent manager routing thread turns, approvals, interrupts, and shutdown
//! across active Session Actors, plus agent probing and sign-in.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use kingscode_core::queue::NewQueuedMessage;
use kingscode_core::{ApprovalResolution, CoreError, CoreStore, UserInputResolution};
use kingscode_env::EnvResolver;
use kingscode_protocol::{
    AcpAgentConfig, AcpAgentEnvVar, AgentConfigValue, AgentInstall, AgentInstallLatest, AgentLogin,
    AgentProbe, AgentRegistryAgent, ApprovalDecision, ApprovalStatus, AttachmentRef, DurableEvent,
    ProviderKind, QueuedMessage, Thread, ThreadStatus, Turn, TurnFollowUpResult, TurnStatus,
    UserInputAction, UserInputStatus,
};
use parking_lot::Mutex;
use tokio::sync::{RwLock, mpsc, oneshot, watch};
use tracing::warn;
use uuid::Uuid;

use crate::acp::{
    AcpLaunchConfig, SessionCommand, SessionIdleState, TurnEndedHook, TurnOutcome,
    spawn_acp_session_actor,
};
use crate::claude::{
    ClaudeLaunchConfig, logout_claude_until_cancelled, probe_claude_until_cancelled,
    run_claude_json_until_cancelled, spawn_claude_session_actor,
};
use crate::install::{InstallEffects, InstallManager};
use crate::login::{LoginLaunch, LoginManager};
use crate::mcp_access::McpSessionProvider;
use crate::network_retry::NetworkRetryPolicy;
use crate::probe::{
    ProbeCache, logout_until_cancelled, probe_until_cancelled, prompt_once_until_cancelled,
};
use crate::subq::{
    SubqLaunchConfig, probe_subq_until_cancelled, prompt_subq_once_until_cancelled,
    spawn_subq_session_actor,
};
use crate::text_generation::{
    CommitMessage, CommitStyle, commit_message_from_json, commit_message_from_text,
    commit_message_schema, prompt_suggestion_from_json, prompt_suggestion_from_text,
    prompt_suggestion_schema, thread_title_from_json, thread_title_from_text, thread_title_schema,
};
use crate::workspace_reservation::{ReservationKind, WorkspaceReservation, WorkspaceReservations};
use crate::{AgentError, TurnCheckpointHook, record_pre_checkpoint};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a force stop waits for the session to record the interruption itself after its
/// processes were killed, before recording it on the session's behalf.
const FORCE_STOP_GRACE: Duration = Duration::from_secs(3);
/// Maximum wait for a running session actor to accept mid-turn steering input before
/// falling back to queueing and interrupting.
const MID_TURN_INPUT_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum wait to enqueue an interrupt command onto a session actor's channel.
const INTERRUPT_SEND_TIMEOUT: Duration = Duration::from_secs(2);
/// An idle session (no turn, approval, question or background task in flight) is stopped this
/// long after its last turn, freeing its agent process, MCP servers and memory. The next turn
/// starts a new process that resumes the provider session, as after a restart.
const IDLE_SESSION_TTL: Duration = Duration::from_secs(15 * 60);
/// Most idle sessions kept alive at once; beyond it the least recently used are stopped first,
/// even before `IDLE_SESSION_TTL`.
const MAX_IDLE_SESSIONS: usize = 4;
/// No session is stopped as idle within this long of its last activity, so one that is just
/// being started or has just finished a turn is left alone. A session whose agent process has
/// exited is stopped once this has passed.
const IDLE_EVICTION_MIN_QUIET: Duration = Duration::from_secs(30);
/// How often sessions are checked for idleness.
const IDLE_SWEEP_INTERVAL: Duration = Duration::from_secs(60);
/// How long a session actor gets to report whether it is idle; one that does not answer in
/// time is busy and kept.
const IDLE_STATE_TIMEOUT: Duration = Duration::from_secs(2);

/// Whether what follows a leading `~` makes it the home folder: nothing, or a separator.
/// Windows also takes `\`, which is an ordinary file-name character on Unix.
fn follows_home_tilde(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with('/') || (cfg!(windows) && rest.starts_with('\\'))
}

/// Puts `vars` over `base`, later entries winning. A value of `~`, or one starting with
/// `~/` (or `~\` on Windows), is expanded against `base`'s `HOME` because no shell does it
/// for these processes.
fn merge_agent_env(
    base: BTreeMap<String, String>,
    vars: &[AcpAgentEnvVar],
) -> BTreeMap<String, String> {
    let home = match base.get("HOME").cloned() {
        Some(home) => Some(home),
        None => base.get("USERPROFILE").cloned(),
    };
    let mut env = base;
    for var in vars {
        let home_relative = var
            .value
            .strip_prefix('~')
            .filter(|rest| follows_home_tilde(rest));
        let value = match (&home, home_relative) {
            (Some(home), Some(rest)) => format!("{home}{rest}"),
            _ => var.value.clone(),
        };
        env.insert(var.name.clone(), value);
    }
    env
}

/// A live Session Actor and what it supports.
#[derive(Clone)]
struct SessionHandle {
    tx: mpsc::Sender<SessionCommand>,
    /// True for native Claude Code, which accepts user input while a turn runs.
    supports_mid_turn_input: bool,
    /// When a turn last started or ended on the session; idle eviction counts from here.
    last_activity: Instant,
}

/// One session as seen by an idle sweep: when it was last active, and what its actor reported
/// (`None` when it did not answer, which counts as busy).
#[derive(Debug, Clone)]
struct SessionActivity {
    thread_id: String,
    last_activity: Instant,
    state: Option<SessionIdleState>,
}

/// The sessions an idle sweep at `now` stops: busy ones and live non-resumable ones never,
/// nor any active within `min_quiet`; past that, every one whose agent process has exited
/// and every one idle for `ttl`; then, while more than `max_idle` idle sessions would remain,
/// the least recently active of the rest.
fn select_idle_evictions(
    sessions: &[SessionActivity],
    now: Instant,
    ttl: Duration,
    max_idle: usize,
    min_quiet: Duration,
) -> Vec<String> {
    let mut evicted = Vec::new();
    let mut kept_idle: Vec<&SessionActivity> = Vec::new();
    for session in sessions {
        let Some(state) = session.state else {
            continue;
        };
        if state.busy || (state.has_process && !state.can_resume) {
            continue;
        }
        let idle_for = now.saturating_duration_since(session.last_activity);
        if idle_for >= min_quiet && (!state.has_process || idle_for >= ttl) {
            evicted.push(session.thread_id.clone());
        } else {
            kept_idle.push(session);
        }
    }
    if kept_idle.len() > max_idle {
        kept_idle.sort_by_key(|session| session.last_activity);
        let mut excess = kept_idle.len() - max_idle;
        for session in kept_idle {
            if excess == 0 {
                break;
            }
            if now.saturating_duration_since(session.last_activity) >= min_quiet {
                evicted.push(session.thread_id.clone());
                excess -= 1;
            }
        }
    }
    evicted
}

/// Coordinates per-thread agent Session Actors, approvals, and bounded shutdown.
pub struct AgentManager {
    store: CoreStore,
    env_resolver: Arc<EnvResolver>,
    sessions: Mutex<HashMap<String, SessionHandle>>,
    agent_overrides: Mutex<HashMap<String, (String, Vec<String>)>>,
    shutting_down: AtomicBool,
    active_turns: Arc<AtomicUsize>,
    active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    probe_cache: Arc<ProbeCache>,
    logins: LoginManager,
    installs: InstallManager,
    /// Tells running probe and sign-out processes to stop.
    cancel_short_sessions: watch::Sender<bool>,
    /// Read-held by each probe or sign-out so shutdown can wait for their processes.
    short_sessions: RwLock<()>,
    /// Actors report finished turns here; one task started in `new` drains the queue for them.
    turn_ended_tx: mpsc::UnboundedSender<(String, TurnOutcome)>,
    /// Per thread, the queued message a steer interrupted the active turn to start.
    pending_steers: Mutex<HashMap<String, String>>,
    /// Snapshots the workspace before and after each turn; set once by the daemon.
    checkpoint_hook: OnceLock<Arc<dyn TurnCheckpointHook>>,
    /// Gives each session a token for KingsCode's own MCP server; set once by the daemon.
    mcp_provider: OnceLock<Arc<dyn McpSessionProvider>>,
    /// Threads with a rollback in progress; no turn may start on them meanwhile.
    rolling_back_threads: Arc<Mutex<HashSet<String>>>,
    /// Keeps checkpoint restores apart from turns starting in the same folder.
    workspace_reservations: Arc<WorkspaceReservations>,
    /// Policy governing automatic in-turn retries on transient network cutouts.
    network_retry_policy: Mutex<NetworkRetryPolicy>,
    /// Serializes concurrent probes for the same agent id so two probes cannot race on
    /// agent-owned state (such as OpenCode's first-run SQLite migration) or spawn duplicates.
    probe_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// Marks a thread as rolling back until dropped; see [`AgentManager::begin_rollback`].
pub struct RollbackGuard {
    rolling_back_threads: Arc<Mutex<HashSet<String>>>,
    thread_id: String,
}

impl Drop for RollbackGuard {
    fn drop(&mut self) {
        self.rolling_back_threads.lock().remove(&self.thread_id);
    }
}

/// Result of offering a steering message to a running turn.
enum SteerAttempt {
    Delivered(Box<TurnFollowUpResult>),
    /// The actor did not take it (the turn just ended, or stdin failed); the message comes
    /// back so it can be started or queued instead of lost.
    Rejected(NewQueuedMessage),
}

/// The first outcome of `turn.queue_start`, sent while the rest of the start continues.
#[derive(Debug)]
pub enum TurnStartSignal {
    /// The turn row exists; the session is still being launched.
    Turn(Turn),
    /// The thread was busy, so the message was queued to start after the interruption.
    Queued(QueuedMessage),
    /// The start failed before any turn row was created.
    Failed(AgentError),
}

/// An empty working directory for a probe or sign-out, removed on drop.
struct ScratchDir(PathBuf);

impl ScratchDir {
    async fn create() -> Result<Self, AgentError> {
        let path = std::env::temp_dir().join(format!("kingscode-probe-{}", Uuid::new_v4()));
        match tokio::fs::create_dir(&path).await {
            Ok(()) => Ok(Self(path)),
            Err(err) => Err(AgentError::InvalidState(format!(
                "failed to create a temporary directory: {err}"
            ))),
        }
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let path = std::mem::take(&mut self.0);
        let remove = move || {
            if let Err(err) = std::fs::remove_dir_all(&path) {
                warn!(error = %err, "failed to remove probe directory");
            }
        };
        // Dropped on async paths: remove it on the blocking pool instead of the runtime.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(remove);
            }
            Err(_) => remove(),
        }
    }
}

impl AgentManager {
    pub fn new(
        store: CoreStore,
        env_resolver: Arc<EnvResolver>,
        active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    ) -> Arc<Self> {
        let (turn_ended_tx, mut turn_ended_rx) = mpsc::unbounded_channel();
        let manager = Arc::new(Self {
            store,
            env_resolver,
            sessions: Mutex::new(HashMap::new()),
            agent_overrides: Mutex::new(HashMap::new()),
            shutting_down: AtomicBool::new(false),
            active_turns: Arc::new(AtomicUsize::new(0)),
            active_turns_hook,
            probe_cache: Arc::new(ProbeCache::default()),
            logins: LoginManager::default(),
            installs: InstallManager::default(),
            cancel_short_sessions: watch::Sender::new(false),
            short_sessions: RwLock::new(()),
            turn_ended_tx,
            pending_steers: Mutex::new(HashMap::new()),
            checkpoint_hook: OnceLock::new(),
            mcp_provider: OnceLock::new(),
            rolling_back_threads: Arc::new(Mutex::new(HashSet::new())),
            workspace_reservations: Arc::new(WorkspaceReservations::default()),
            network_retry_policy: Mutex::new(NetworkRetryPolicy::default()),
            probe_locks: Mutex::new(HashMap::new()),
        });
        // Runs apart from the actors so a finished turn can start the next one without an
        // actor waiting on itself; holds only a weak reference so the manager can drop.
        let weak_manager = Arc::downgrade(&manager);
        tokio::spawn(async move {
            while let Some((thread_id, outcome)) = turn_ended_rx.recv().await {
                let Some(manager) = weak_manager.upgrade() else {
                    break;
                };
                manager.on_turn_ended(thread_id, outcome).await;
            }
        });
        // Stops idle sessions; also weak, so it ends once the manager is dropped.
        let weak_manager = Arc::downgrade(&manager);
        tokio::spawn(async move {
            let mut ticks = tokio::time::interval(IDLE_SWEEP_INTERVAL);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            // The first tick completes immediately.
            ticks.tick().await;
            loop {
                ticks.tick().await;
                let Some(manager) = weak_manager.upgrade() else {
                    break;
                };
                if manager.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                manager.evict_idle_sessions().await;
            }
        });
        manager
    }

    /// Installs the hook that checkpoints the workspace around every turn. Only the first hook
    /// set is kept; turns started earlier run without checkpoints.
    pub fn with_checkpoint_hook(self: Arc<Self>, hook: Arc<dyn TurnCheckpointHook>) -> Arc<Self> {
        if self.checkpoint_hook.set(hook).is_err() {
            warn!("checkpoint hook already set; keeping the first one");
        }
        self
    }

    /// Installs the provider that gives every Claude Code and ACP session the KingsCode MCP
    /// server. Only the first provider set is kept; sessions started earlier run without it.
    /// The KingsCode MCP grant source handed to a new session of `kind`. Every provider gets it;
    /// the match is exhaustive so a new provider kind can't be added without deciding how its
    /// sessions reach KingsCode's tools (subagent delegation, messaging the user, ...).
    fn session_mcp_provider(&self, kind: ProviderKind) -> Option<Arc<dyn McpSessionProvider>> {
        match kind {
            // Claude Code reads a private `--mcp-config` file.
            ProviderKind::ClaudeCode => {}
            // ACP agents get an `mcpServers` entry when they advertise HTTP MCP.
            ProviderKind::Acp => {}
            // Native providers call the server through `native_mcp::KingsCodeTools`.
            ProviderKind::Subq => {}
        }
        self.mcp_provider.get().cloned()
    }

    pub fn set_mcp_provider(&self, provider: Arc<dyn McpSessionProvider>) {
        if self.mcp_provider.set(provider).is_err() {
            warn!("MCP provider already set; keeping the first one");
        }
    }

    /// Registers an explicit command/args override for a `provider_agent_id` (useful for
    /// deterministic integration tests and custom binaries).
    pub fn set_agent_override(&self, agent_id: &str, command: String, args: Vec<String>) {
        let mut guard = self.agent_overrides.lock();
        guard.insert(agent_id.to_string(), (command, args));
    }

    /// Overrides the in-turn network-retry policy for future session actors (useful in tests).
    pub fn set_network_retry_policy(&self, policy: NetworkRetryPolicy) {
        *self.network_retry_policy.lock() = policy;
    }

    /// Marks `thread_id` as rolling back until the returned guard drops. While it is held,
    /// `send_turn`, `queue_message`, `steer`, `start_queued` and another `begin_rollback` on
    /// the thread fail with [`AgentError::ThreadBusy`].
    ///
    /// # Errors
    /// [`AgentError::ThreadBusy`] when a rollback of the thread is already in progress.
    pub fn begin_rollback(&self, thread_id: &str) -> Result<RollbackGuard, AgentError> {
        if !self
            .rolling_back_threads
            .lock()
            .insert(thread_id.to_string())
        {
            return Err(AgentError::ThreadBusy);
        }
        Ok(RollbackGuard {
            rolling_back_threads: Arc::clone(&self.rolling_back_threads),
            thread_id: thread_id.to_string(),
        })
    }

    /// Reserves `cwd` for a checkpoint file restore. Waits for turns already starting in an
    /// overlapping folder; until the reservation drops, turns starting there wait for it.
    pub async fn reserve_workspace_restore(&self, cwd: &std::path::Path) -> WorkspaceReservation {
        self.workspace_reservations
            .reserve(cwd, ReservationKind::Restore)
            .await
    }

    fn is_rolling_back(&self, thread_id: &str) -> bool {
        self.rolling_back_threads.lock().contains(thread_id)
    }

    /// Returns the count of currently running turns across all threads.
    pub fn active_turn_count(&self) -> usize {
        self.active_turns.load(Ordering::SeqCst)
    }

    /// The skills `agent_id` can use: its user skill folders, plus `cwd`'s project folders.
    ///
    /// # Errors
    /// Fails for an unknown or disabled agent.
    pub async fn list_skills(
        &self,
        agent_id: &str,
        cwd: Option<&std::path::Path>,
    ) -> Result<Vec<kingscode_protocol::AgentSkill>, AgentError> {
        let agent = match self.resolve_acp_agent(agent_id).await {
            Ok(agent) => agent,
            Err(err) => return Err(err),
        };
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let dirs =
            crate::skills::skill_dirs(crate::skills::skill_family(&agent), home.as_deref(), cwd);
        match tokio::task::spawn_blocking(move || crate::skills::scan_skills(&dirs)).await {
            Ok(skills) => Ok(skills),
            Err(_) => Ok(Vec::new()),
        }
    }

    async fn resolve_acp_agent(&self, agent_id: &str) -> Result<AcpAgentConfig, AgentError> {
        let settings = match self.store.get_settings().await {
            Ok(s) => s,
            Err(err) => return Err(AgentError::Core(err)),
        };

        let override_opt = self.agent_overrides.lock().get(agent_id).cloned();
        if let Some((command, args)) = override_opt {
            // An override replaces only the command; the configured adapter and environment
            // still apply.
            let configured = settings
                .acp_agents
                .iter()
                .find(|agent| agent.id == agent_id);
            let provider = match configured {
                Some(agent) => agent.provider,
                None if agent_id == "claude-code" => ProviderKind::ClaudeCode,
                None => ProviderKind::Acp,
            };
            let env = match configured {
                Some(agent) => agent.env.clone(),
                None => Vec::new(),
            };
            return Ok(AcpAgentConfig {
                id: agent_id.to_string(),
                display_name: agent_id.to_string(),
                command,
                args,
                default_model: None,
                enabled: true,
                provider,
                env,
            });
        }

        let found: Option<AcpAgentConfig> = settings
            .acp_agents
            .into_iter()
            .find(|agent| agent.id == agent_id);
        match found {
            Some(mut agent) => {
                if !agent.enabled {
                    return Err(AgentError::InvalidState(format!(
                        "ACP agent '{agent_id}' is disabled in settings"
                    )));
                }
                let env = self.agent_env(&agent);
                let resolved =
                    kingscode_env::shell::resolve_agent_command_in_env(&agent.command, &env);
                if resolved.as_ref() != agent.command {
                    agent.command = resolved.into_owned();
                }
                Ok(agent)
            }
            None => Err(AgentError::InvalidState(format!(
                "unknown ACP agent '{agent_id}'"
            ))),
        }
    }

    /// Each Claude model's launch effort from the agent's cached probe; empty before a probe.
    fn claude_default_efforts(&self, agent_id: &str) -> BTreeMap<String, Option<String>> {
        match self.probe_cache.get(agent_id) {
            Some(probe) => crate::claude::claude_default_efforts(&probe),
            None => BTreeMap::new(),
        }
    }

    /// The environment for `agent`'s processes: the resolved login-shell environment with
    /// the agent's configured variables on top.
    fn agent_env(&self, agent: &AcpAgentConfig) -> BTreeMap<String, String> {
        merge_agent_env(self.env_resolver.current_env(), &agent.env)
    }

    /// The environment for `agent`'s processes inside a project: login-shell environment,
    /// overlaid with project environment variables, overlaid with the agent's own variables.
    fn agent_env_with_project(
        &self,
        agent: &AcpAgentConfig,
        project_env: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let mut base = self.env_resolver.current_env();
        for (key, value) in project_env {
            base.insert(key.clone(), value.clone());
        }
        merge_agent_env(base, &agent.env)
    }

    fn probe_lock_for(&self, agent_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.probe_locks.lock();
        Arc::clone(
            locks
                .entry(agent_id.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    /// Returns what a short handshake with the agent reports. Successful probes
    /// are cached until `refresh`, a sign-in, a sign-out, or a settings change.
    /// Handshake failures are returned in `AgentProbe::error` and not cached.
    ///
    /// # Errors
    /// Fails for an unknown or disabled agent, or during shutdown.
    pub async fn probe(&self, agent_id: &str, refresh: bool) -> Result<AgentProbe, AgentError> {
        let agent = match self.resolve_acp_agent(agent_id).await {
            Ok(agent) => agent,
            Err(err) => return Err(err),
        };
        if !refresh && let Some(cached) = self.probe_cache.get(agent_id) {
            return Ok(cached);
        }

        let probe_lock = self.probe_lock_for(agent_id);
        let _probe_guard = probe_lock.lock().await;
        if !refresh && let Some(cached) = self.probe_cache.get(agent_id) {
            return Ok(cached);
        }

        let _running = self.short_sessions.read().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(AgentError::ShuttingDown);
        }
        let scratch = match ScratchDir::create().await {
            Ok(dir) => dir,
            Err(err) => return Err(err),
        };
        let generation = self.probe_cache.generation(agent_id);
        let env = self.agent_env(&agent);
        let cancel = self.cancel_short_sessions.subscribe();
        let probe = match agent.provider {
            ProviderKind::ClaudeCode => {
                probe_claude_until_cancelled(&agent, &env, &self.store, &scratch.0, cancel).await
            }
            ProviderKind::Acp if crate::codex::is_codex_cli_command(&agent.command) => {
                crate::codex::probe_codex_until_cancelled(
                    &agent,
                    &env,
                    &self.store,
                    &scratch.0,
                    cancel,
                )
                .await
            }
            ProviderKind::Acp => {
                probe_until_cancelled(&agent, &env, &self.store, &scratch.0, cancel).await
            }
            ProviderKind::Subq => probe_subq_until_cancelled(&agent, &env, cancel).await,
        };
        if probe.error.is_none() {
            self.probe_cache.store_if_current(generation, &probe);
        }
        Ok(probe)
    }

    /// Asks `agent_id` (with `model`, when it offers it) for the commit message `prompt` requests
    /// (see [`commit_message_prompt`](crate::text_generation::commit_message_prompt)), and cleans
    /// the reply up for `style`. The provider runs
    /// in `cwd` without tools, so it can only answer from what the prompt gives it.
    ///
    /// # Errors
    /// Fails for an unknown or disabled agent, during shutdown, or with
    /// [`AgentError::TextGeneration`] when the provider fails or its reply is unusable.
    pub async fn generate_commit_message(
        &self,
        agent_id: &str,
        model: Option<&str>,
        config_values: &[AgentConfigValue],
        cwd: &std::path::Path,
        prompt: &str,
        style: &CommitStyle,
    ) -> Result<CommitMessage, AgentError> {
        let schema = commit_message_schema();
        let (display_name, reply) = match self
            .run_text_generation(agent_id, model, config_values, cwd, prompt, &schema)
            .await
        {
            Ok(outcome) => outcome,
            Err(err) => return Err(err),
        };
        let generated = match reply {
            Ok(TextGenerationReply::Json(value)) => commit_message_from_json(&value, style),
            Ok(TextGenerationReply::Text(text)) => commit_message_from_text(&text, style),
            Err(detail) => Err(detail),
        };
        match generated {
            Ok(message) => Ok(message),
            Err(detail) => Err(AgentError::TextGeneration(format!(
                "{display_name} couldn't write a commit message: {detail}"
            ))),
        }
    }

    /// Asks `agent_id` (with `model`, when it offers it) for the thread title `prompt` requests
    /// (see [`thread_title_prompt`](crate::text_generation::thread_title_prompt)). The provider
    /// runs in `cwd` without tools, so it can only answer from what the prompt gives it.
    ///
    /// # Errors
    /// Fails for an unknown or disabled agent, during shutdown, or with
    /// [`AgentError::TextGeneration`] when the provider fails or its reply is unusable.
    pub async fn generate_thread_title(
        &self,
        agent_id: &str,
        model: Option<&str>,
        config_values: &[AgentConfigValue],
        cwd: &std::path::Path,
        prompt: &str,
    ) -> Result<String, AgentError> {
        let schema = thread_title_schema();
        let (display_name, reply) = match self
            .run_text_generation(agent_id, model, config_values, cwd, prompt, &schema)
            .await
        {
            Ok(outcome) => outcome,
            Err(err) => return Err(err),
        };
        let generated = match reply {
            Ok(TextGenerationReply::Json(value)) => thread_title_from_json(&value),
            Ok(TextGenerationReply::Text(text)) => thread_title_from_text(&text),
            Err(detail) => Err(detail),
        };
        match generated {
            Ok(title) => Ok(title),
            Err(detail) => Err(AgentError::TextGeneration(format!(
                "{display_name} couldn't generate a thread title: {detail}"
            ))),
        }
    }

    /// Asks `agent_id` for a concise next-prompt suggestion from the thread's latest exchange.
    ///
    /// # Errors
    /// Fails like [`Self::generate_thread_title`].
    pub async fn generate_prompt_suggestion(
        &self,
        agent_id: &str,
        model: Option<&str>,
        config_values: &[AgentConfigValue],
        cwd: &std::path::Path,
        prompt: &str,
    ) -> Result<Option<String>, AgentError> {
        let schema = prompt_suggestion_schema();
        let (display_name, reply) = match self
            .run_text_generation(agent_id, model, config_values, cwd, prompt, &schema)
            .await
        {
            Ok(outcome) => outcome,
            Err(err) => return Err(err),
        };
        let generated = match reply {
            Ok(TextGenerationReply::Json(value)) => prompt_suggestion_from_json(&value),
            Ok(TextGenerationReply::Text(text)) => prompt_suggestion_from_text(&text),
            Err(detail) => Err(detail),
        };
        match generated {
            Ok(suggestion) => Ok(suggestion),
            Err(detail) => Err(AgentError::TextGeneration(format!(
                "{display_name} couldn't suggest a follow-up prompt: {detail}"
            ))),
        }
    }

    /// Asks `agent_id` for a worktree branch name (see
    /// [`branch_name_prompt`](crate::text_generation::branch_name_prompt)), formatted for `mode`
    /// with the static `prefix`.
    ///
    /// # Errors
    /// Fails like [`Self::generate_thread_title`].
    #[allow(clippy::too_many_arguments)]
    pub async fn generate_branch_name(
        &self,
        agent_id: &str,
        model: Option<&str>,
        config_values: &[AgentConfigValue],
        cwd: &std::path::Path,
        prompt: &str,
        mode: crate::text_generation::BranchNamingMode,
        prefix: &str,
    ) -> Result<String, AgentError> {
        let schema = crate::text_generation::branch_name_schema();
        let (display_name, reply) = match self
            .run_text_generation(agent_id, model, config_values, cwd, prompt, &schema)
            .await
        {
            Ok(outcome) => outcome,
            Err(err) => return Err(err),
        };
        let generated = match reply {
            Ok(TextGenerationReply::Json(value)) => {
                crate::text_generation::branch_name_from_json(&value, mode, prefix)
            }
            Ok(TextGenerationReply::Text(text)) => {
                crate::text_generation::branch_name_from_text(&text, mode, prefix)
            }
            Err(detail) => Err(detail),
        };
        match generated {
            Ok(branch) => Ok(branch),
            Err(detail) => Err(AgentError::TextGeneration(format!(
                "{display_name} couldn't name the branch: {detail}"
            ))),
        }
    }

    /// `config_values` are the text generation model's options (effort and other traits): launch
    /// flags for Claude Code, `session/set_config_option` for ACP agents. Values the agent does
    /// not offer are skipped.
    async fn run_text_generation(
        &self,
        agent_id: &str,
        model: Option<&str>,
        config_values: &[AgentConfigValue],
        cwd: &std::path::Path,
        prompt: &str,
        schema: &serde_json::Value,
    ) -> Result<(String, Result<TextGenerationReply, String>), AgentError> {
        let agent = match self.resolve_acp_agent(agent_id).await {
            Ok(agent) => agent,
            Err(err) => return Err(err),
        };
        let _running = self.short_sessions.read().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(AgentError::ShuttingDown);
        }
        let env = self.agent_env(&agent);
        let cancel = self.cancel_short_sessions.subscribe();
        let reply = match agent.provider {
            ProviderKind::ClaudeCode => {
                let picked = config_values
                    .iter()
                    .find(|value| crate::probe::is_effort_config_id(&value.config_id))
                    .map(|value| value.value.as_str());
                let effort = crate::claude::launch_effort(
                    model,
                    picked,
                    &self.claude_default_efforts(&agent.id),
                );
                match run_claude_json_until_cancelled(
                    &agent,
                    &env,
                    cwd,
                    model,
                    effort.as_deref(),
                    prompt,
                    schema,
                    cancel,
                )
                .await
                {
                    Ok(value) => Ok(TextGenerationReply::Json(value)),
                    Err(err) => Err(err),
                }
            }
            ProviderKind::Acp if crate::codex::is_codex_cli_command(&agent.command) => {
                match crate::codex::run_codex_json_until_cancelled(
                    &agent,
                    &env,
                    &self.store,
                    cwd,
                    model,
                    config_values,
                    prompt,
                    schema,
                    cancel,
                )
                .await
                {
                    Ok(value) => Ok(TextGenerationReply::Json(value)),
                    Err(err) => Err(err),
                }
            }
            ProviderKind::Acp => {
                match prompt_once_until_cancelled(
                    &agent,
                    &env,
                    &self.store,
                    cwd,
                    model,
                    config_values,
                    prompt,
                    cancel,
                )
                .await
                {
                    Ok(text) => Ok(TextGenerationReply::Text(text)),
                    Err(err) => Err(err),
                }
            }
            ProviderKind::Subq => {
                match prompt_subq_once_until_cancelled(&env, model, config_values, prompt, cancel)
                    .await
                {
                    Ok(text) => Ok(TextGenerationReply::Text(text)),
                    Err(err) => Err(err),
                }
            }
        };
        Ok((agent.display_name, reply))
    }

    /// Whether `agent_id` runs Claude (native Claude Code or the Claude ACP adapter), whose
    /// repositories keep instructions in `CLAUDE.md`. False for unknown or disabled agents.
    pub async fn is_claude_agent(&self, agent_id: &str) -> bool {
        match self.resolve_acp_agent(agent_id).await {
            Ok(agent) => {
                agent.provider == ProviderKind::ClaudeCode || {
                    let program = agent.command.trim();
                    let base_name = match program.rsplit(['/', '\\']).next() {
                        Some(name) => name,
                        None => program,
                    };
                    base_name.starts_with("claude")
                }
            }
            Err(_) => false,
        }
    }

    /// Drops cached probes for agents added, removed, or edited in settings.
    pub fn invalidate_changed_agents(&self, previous: &[AcpAgentConfig], next: &[AcpAgentConfig]) {
        for agent in previous {
            if !next.contains(agent) {
                self.probe_cache.invalidate(&agent.id);
            }
        }
        for agent in next {
            if !previous.contains(agent) {
                self.probe_cache.invalidate(&agent.id);
            }
        }
    }

    /// Runs one of the agent's advertised sign-in commands (the first when
    /// `method_id` is `None`), cancelling any sign-in already running for it.
    ///
    /// # Errors
    /// Fails if the agent cannot be probed, lacks the method, or the command cannot start.
    pub async fn login_start(
        &self,
        agent_id: &str,
        method_id: Option<String>,
    ) -> Result<AgentLogin, AgentError> {
        let probe = match self.probe(agent_id, false).await {
            Ok(probe) => probe,
            Err(err) => return Err(err),
        };
        let method = match &method_id {
            Some(wanted) => probe
                .auth_methods
                .into_iter()
                .find(|method| &method.id == wanted),
            None => probe.auth_methods.into_iter().next(),
        };
        let Some(method) = method else {
            return Err(AgentError::SignIn(match (probe.error, method_id) {
                (Some(error), _) => error,
                (None, Some(wanted)) => format!("This agent has no sign-in method '{wanted}'"),
                (None, None) => "This agent does not offer a sign-in command".to_string(),
            }));
        };
        let agent = match self.resolve_acp_agent(agent_id).await {
            Ok(agent) => agent,
            Err(err) => return Err(err),
        };
        let launch = LoginLaunch {
            agent_id: agent_id.to_string(),
            method,
            env: self.agent_env(&agent),
        };
        self.logins
            .start(launch, &self.store, Arc::clone(&self.probe_cache))
            .await
    }

    /// Returns the current phase and output of a sign-in.
    pub fn login_status(&self, login_id: &str) -> Result<AgentLogin, AgentError> {
        self.logins.status(login_id)
    }

    /// Writes `data` to a running sign-in command's stdin.
    pub fn login_input(&self, login_id: &str, data: String) -> Result<AgentLogin, AgentError> {
        self.logins.input(login_id, data)
    }

    /// Kills a running sign-in command; finished sign-ins are returned unchanged.
    pub async fn login_cancel(&self, login_id: &str) -> Result<AgentLogin, AgentError> {
        self.logins.cancel(login_id).await
    }

    /// Signs the agent out and returns a fresh probe.
    ///
    /// # Errors
    /// Fails if the agent does not advertise logout or the request fails.
    pub async fn logout(&self, agent_id: &str) -> Result<AgentProbe, AgentError> {
        let agent = match self.resolve_acp_agent(agent_id).await {
            Ok(agent) => agent,
            Err(err) => return Err(err),
        };
        let current = match self.probe(agent_id, false).await {
            Ok(probe) => probe,
            Err(err) => return Err(err),
        };
        if !current.can_logout {
            return Err(AgentError::SignIn(match current.error {
                Some(error) => error,
                None => "This agent does not support signing out from KingsCode".to_string(),
            }));
        }

        {
            let _running = self.short_sessions.read().await;
            if self.shutting_down.load(Ordering::SeqCst) {
                return Err(AgentError::ShuttingDown);
            }
            let scratch = match ScratchDir::create().await {
                Ok(dir) => dir,
                Err(err) => return Err(err),
            };
            let env = self.agent_env(&agent);
            let cancel = self.cancel_short_sessions.subscribe();
            let outcome = match agent.provider {
                ProviderKind::ClaudeCode => {
                    logout_claude_until_cancelled(&agent, &env, &scratch.0, cancel).await
                }
                ProviderKind::Acp if crate::codex::is_codex_cli_command(&agent.command) => {
                    crate::codex::logout_codex(&agent, &env, &scratch.0).await
                }
                ProviderKind::Acp => {
                    logout_until_cancelled(&agent, &env, &self.store, &scratch.0, cancel).await
                }
                // Never reached: SubQ probes report `can_logout: false`.
                ProviderKind::Subq => Err(
                    "SubQ uses an API key; remove it in Settings → Providers to sign out"
                        .to_string(),
                ),
            };
            // Even a failed sign-out may have changed the account.
            self.probe_cache.invalidate(agent_id);
            if let Err(err) = outcome {
                return Err(AgentError::SignIn(err));
            }
        }

        self.probe(agent_id, true).await
    }

    /// The saved config of `agent_id`, enabled or not, with every configured agent id that
    /// runs the same command (they share one managed install).
    async fn configured_agent(
        &self,
        agent_id: &str,
    ) -> Result<(AcpAgentConfig, Vec<String>), AgentError> {
        let settings = match self.store.get_settings().await {
            Ok(settings) => settings,
            Err(err) => return Err(AgentError::Core(err)),
        };
        let Some(agent) = settings
            .acp_agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .cloned()
        else {
            return Err(AgentError::InvalidState(format!(
                "unknown ACP agent '{agent_id}'"
            )));
        };
        let install_key =
            |candidate: &AcpAgentConfig| match crate::install::install_spec_for(candidate) {
                Some(spec) => spec.command,
                None => candidate.command.trim().to_string(),
            };
        let target_key = install_key(&agent);
        let sharing_ids = settings
            .acp_agents
            .iter()
            .filter(|other| install_key(other) == target_key)
            .map(|other| other.id.clone())
            .collect();
        Ok((agent, sharing_ids))
    }

    fn install_effects(&self, agent_ids: Vec<String>) -> InstallEffects {
        InstallEffects {
            env_resolver: Arc::clone(&self.env_resolver),
            probe_cache: Arc::clone(&self.probe_cache),
            agent_ids,
        }
    }

    /// Returns the managed install state of `agent_id`'s command.
    pub async fn install_status(&self, agent_id: &str) -> Result<AgentInstall, AgentError> {
        match self.configured_agent(agent_id).await {
            Ok((agent, _)) => Ok(self.installs.status(&agent, self.env_resolver.data_dir())),
            Err(err) => Err(err),
        }
    }

    /// Starts installing `agent_id`'s command into the data directory, or returns the
    /// install already running for it.
    ///
    /// # Errors
    /// Fails if KingsCode has no managed install for the agent's command.
    pub async fn install_start(&self, agent_id: &str) -> Result<AgentInstall, AgentError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(AgentError::ShuttingDown);
        }
        let (agent, sharing_ids) = match self.configured_agent(agent_id).await {
            Ok(found) => found,
            Err(err) => return Err(err),
        };
        self.installs
            .start(
                &agent,
                self.env_resolver.current_env(),
                self.install_effects(sharing_ids),
            )
            .await
    }

    /// Looks up the newest release of `agent_id`'s managed install. `latest_version` is
    /// `None`, without any network use, when KingsCode can't install the agent's command.
    /// Registry answers are reused for an hour.
    ///
    /// # Errors
    /// Fails for an unknown agent, during shutdown, or when the registry can't be fetched.
    pub async fn install_latest(&self, agent_id: &str) -> Result<AgentInstallLatest, AgentError> {
        let (agent, _) = match self.configured_agent(agent_id).await {
            Ok(found) => found,
            Err(err) => return Err(err),
        };
        // Held like a probe's, so shutdown stops the download and waits for it.
        let _running = self.short_sessions.read().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(AgentError::ShuttingDown);
        }
        let latest = self
            .installs
            .latest_version(
                &agent,
                self.env_resolver.data_dir(),
                self.env_resolver.current_env(),
                self.cancel_short_sessions.subscribe(),
            )
            .await;
        match latest {
            Ok(latest_version) => Ok(AgentInstallLatest {
                agent_id: agent.id,
                latest_version,
            }),
            Err(err) => Err(err),
        }
    }

    /// Lists ACP registry agents KingsCode can install on this computer that match `query`
    /// (at most `limit`). The registry is fetched at most once an hour.
    ///
    /// # Errors
    /// Fails during shutdown or when the registry can't be fetched.
    pub async fn registry_search(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<AgentRegistryAgent>, AgentError> {
        // Held like a probe's, so shutdown stops the download and waits for it.
        let _running = self.short_sessions.read().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(AgentError::ShuttingDown);
        }
        self.installs
            .search(
                query,
                limit,
                self.env_resolver.data_dir(),
                self.env_resolver.current_env(),
                self.cancel_short_sessions.subscribe(),
            )
            .await
    }

    /// Stops a running install of `agent_id`'s command.
    pub async fn install_cancel(&self, agent_id: &str) -> Result<AgentInstall, AgentError> {
        match self.configured_agent(agent_id).await {
            Ok((agent, _)) => Ok(self
                .installs
                .cancel(&agent, self.env_resolver.data_dir())
                .await),
            Err(err) => Err(err),
        }
    }

    /// Deletes the managed install of `agent_id`'s command.
    ///
    /// # Errors
    /// Fails while an install runs, or when the files cannot be removed.
    pub async fn install_remove(&self, agent_id: &str) -> Result<AgentInstall, AgentError> {
        let (agent, sharing_ids) = match self.configured_agent(agent_id).await {
            Ok(found) => found,
            Err(err) => return Err(err),
        };
        self.installs
            .remove(&agent, self.install_effects(sharing_ids))
            .await
    }

    /// Starts a new prompt turn on `thread_id`.
    ///
    /// `text` is what the user sees; `provider_text` (when given) is what the agent receives
    /// instead, for example with inline diff comments expanded. A pending rollback note is
    /// prepended to the agent prompt only, and a pending session fork restarts a Claude Code
    /// session with `--resume <id> --fork-session`.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_turn(
        &self,
        thread_id: &str,
        text: String,
        attachments: Vec<AttachmentRef>,
        model: Option<String>,
        config_values: Vec<AgentConfigValue>,
        message_id: Option<String>,
        provider_text: Option<String>,
        context_json: Option<serde_json::Value>,
    ) -> Result<Turn, AgentError> {
        self.send_turn_on_agent(
            thread_id,
            text,
            attachments,
            model,
            config_values,
            message_id,
            provider_text,
            context_json,
            None,
        )
        .await
    }

    /// [`Self::send_turn`] on `provider_agent_id` when given. When it differs from the thread's
    /// agent, the thread is handed to it first: the old agent's session stops, the new agent
    /// gets the conversation so far with this prompt, and the turn opens with an
    /// `AgentHandedOff` event.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_turn_on_agent(
        &self,
        thread_id: &str,
        text: String,
        attachments: Vec<AttachmentRef>,
        model: Option<String>,
        config_values: Vec<AgentConfigValue>,
        message_id: Option<String>,
        provider_text: Option<String>,
        context_json: Option<serde_json::Value>,
        provider_agent_id: Option<String>,
    ) -> Result<Turn, AgentError> {
        self.send_turn_on_agent_signaled(
            thread_id,
            text,
            attachments,
            model,
            config_values,
            message_id,
            provider_text,
            context_json,
            provider_agent_id,
            None,
            None,
        )
        .await
    }

    /// [`Self::send_turn_on_agent`], reporting the turn through `start_signal` as soon as its
    /// row and opening events exist. The caller can then reply while the session launches.
    /// `on_created` records caller permissions before an agent can discover session tools.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_turn_on_agent_signaled(
        &self,
        thread_id: &str,
        text: String,
        attachments: Vec<AttachmentRef>,
        model: Option<String>,
        config_values: Vec<AgentConfigValue>,
        message_id: Option<String>,
        provider_text: Option<String>,
        context_json: Option<serde_json::Value>,
        provider_agent_id: Option<String>,
        start_signal: Option<mpsc::Sender<TurnStartSignal>>,
        on_created: Option<&(dyn Fn(&Turn) + Sync)>,
    ) -> Result<Turn, AgentError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(AgentError::ShuttingDown);
        }
        if self.is_rolling_back(thread_id) {
            return Err(AgentError::ThreadBusy);
        }

        let thread = match self.store.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(AgentError::Core(err)),
        };
        if is_thread_busy(&thread) {
            return Err(AgentError::ThreadBusy);
        }

        let mut thread = thread;
        let mut handed_off_from: Option<(String, Option<String>)> = None;
        if let Some(target) = other_agent_id(&thread, provider_agent_id.as_deref()) {
            // Resolve first, so an unknown agent leaves the thread where it was.
            if let Err(err) = self.resolve_acp_agent(&target).await {
                return Err(err);
            }
            let from = (thread.provider_agent_id.clone(), thread.model.clone());
            thread = match self
                .store
                .update_thread_model_selection(thread_id, model.as_deref(), Some(&target))
                .await
            {
                Ok(t) => t,
                Err(err) => return Err(AgentError::Core(err)),
            };
            if let Err(err) = self.hand_off_conversation(thread_id).await {
                return Err(err);
            }
            handed_off_from = Some(from);
        }

        let project = match self.store.get_project(&thread.project_id).await {
            Ok(p) => p,
            Err(err) => return Err(AgentError::Core(err)),
        };

        let agent = match self.resolve_acp_agent(&thread.provider_agent_id).await {
            Ok(agent) => agent,
            Err(err) => return Err(err),
        };

        let cwd = match thread.worktree_path {
            Some(ref path) => PathBuf::from(path),
            None => PathBuf::from(&project.root_path),
        };
        if thread.workspace_mode == kingscode_protocol::WorkspaceMode::Worktree && !cwd.exists() {
            return Err(AgentError::InvalidState(format!(
                "Worktree directory is missing: {}",
                cwd.display()
            )));
        }
        // Other threads may work in this folder at the same time. Held until the turn is
        // running and its session launched, so a checkpoint restore into the folder neither
        // overlaps this start nor misses it when checking for running threads.
        let _turn_start = self
            .workspace_reservations
            .reserve(&cwd, ReservationKind::TurnStart)
            .await;

        let resolved_attachments = match self.resolve_attachments(thread_id, attachments).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };

        // Saved so clients show the options a thread runs with (a delegated child's effort never
        // passed through a composer). Options picked for another model or agent no longer
        // apply, so a switch without new ones clears them. Written before the status update
        // below, which broadcasts the thread.
        let model_changed = model
            .as_deref()
            .is_some_and(|model_id| thread.model.as_deref() != Some(model_id));
        if (!config_values.is_empty() || model_changed || handed_off_from.is_some())
            && let Err(err) = self
                .store
                .update_thread_config_values(thread_id, &config_values)
                .await
        {
            warn!(error = %err, "failed to store thread config values");
        }

        if let Some(ref model_id) = model {
            let _ = self
                .store
                .update_thread_model(thread_id, Some(model_id))
                .await;
        }

        let turn = match self.store.create_turn(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(AgentError::Core(err)),
        };

        if let Some(record) = on_created {
            record(&turn);
        }

        if let Err(err) = self
            .store
            .update_thread_status(thread_id, ThreadStatus::Running, None)
            .await
        {
            return Err(AgentError::Core(err));
        }

        if let Err(err) = self
            .store
            .append_durable_event(
                thread_id,
                Some(&turn.id),
                DurableEvent::TurnStarted {
                    thread_id: thread_id.to_string(),
                    turn_id: turn.id.clone(),
                    turn_index: turn.turn_index,
                    started_at_ms: turn.started_at_ms,
                },
            )
            .await
        {
            return Err(AgentError::Core(err));
        }

        if let Some((from_agent_id, from_model)) = handed_off_from
            && let Err(err) = self
                .store
                .append_durable_event(
                    thread_id,
                    Some(&turn.id),
                    DurableEvent::AgentHandedOff {
                        thread_id: thread_id.to_string(),
                        turn_id: turn.id.clone(),
                        from_agent_id,
                        from_model,
                        to_agent_id: thread.provider_agent_id.clone(),
                        to_model: thread.model.clone(),
                    },
                )
                .await
        {
            return Err(AgentError::Core(err));
        }

        if let Err(err) = self
            .store
            .append_durable_event(
                thread_id,
                Some(&turn.id),
                DurableEvent::UserMessage {
                    thread_id: thread_id.to_string(),
                    turn_id: turn.id.clone(),
                    message_id: user_message_id(message_id),
                    text: text.clone(),
                    attachments: resolved_attachments.clone(),
                    context_json,
                },
            )
            .await
        {
            return Err(AgentError::Core(err));
        }

        // The turn row and its opening events exist now. A caller that only needs to know the
        // turn started can reply here instead of waiting for the agent process to launch.
        if let Some(signal) = start_signal.as_ref() {
            let _ = signal.send(TurnStartSignal::Turn(turn.clone())).await;
        }

        let (rollback_note, fork_session) =
            match self.store.take_thread_rollback_state(thread_id).await {
                Ok(state) => state,
                Err(err) => {
                    warn!(error = %err, "failed to read pending rollback state");
                    (None, false)
                }
            };
        let mut prompt_text = match provider_text {
            Some(provider_text) if !provider_text.trim().is_empty() => provider_text,
            _ => text,
        };
        if let Some(note) = rollback_note {
            prompt_text = format!("[System note: {note}]\n\n{prompt_text}");
        }
        // A bot chat's hidden preamble goes to the agent only; the chat still shows `text`.
        match self.store.take_thread_pending_preamble(thread_id).await {
            Ok(Some(preamble)) => {
                prompt_text = format!("{preamble}\n\n---\n\n{prompt_text}");
            }
            Ok(None) => {}
            Err(err) => warn!(error = %err, "failed to take pending preamble"),
        }
        // The agent decides the driver. The thread's stored provider is where it started, and
        // after a handoff from Claude Code it would launch another agent with Claude's flags.
        let is_claude = agent.provider == ProviderKind::ClaudeCode;
        let fork_session = fork_session && is_claude;
        if fork_session {
            // The fork only applies when the CLI is (re)started with `--resume`.
            self.evict_session(thread_id).await;
        }

        let pre_commit_sha = record_pre_checkpoint(
            &self.store,
            self.checkpoint_hook.get(),
            thread_id,
            &turn.id,
            cwd.clone(),
        )
        .await;

        // Marked active in the same lock an idle sweep removes it under, so a sweep that already
        // looked at the session leaves it running (see `evict_idle_session`).
        let existing = match self.sessions.lock().get_mut(thread_id) {
            Some(handle) => {
                handle.last_activity = Instant::now();
                Some(handle.clone())
            }
            None => None,
        };
        let mut cmd_opt = Some(SessionCommand::SendPrompt {
            turn_id: turn.id.clone(),
            text: prompt_text,
            attachments: resolved_attachments,
            model,
            config_values,
            interaction_mode: thread.interaction_mode,
            pre_commit_sha,
        });

        if let Some(handle) = existing
            && let Some(cmd) = cmd_opt.take()
        {
            match handle.tx.send(cmd).await {
                Ok(()) => return Ok(turn),
                Err(send_err) => {
                    cmd_opt = Some(send_err.0);
                }
            }
        }

        // Starting a fresh session means any tool calls left open by an earlier session can
        // never finish.
        self.close_open_tool_calls(thread_id).await;

        let turn_ended_tx = self.turn_ended_tx.clone();
        let turn_ended_hook: TurnEndedHook = Arc::new(move |ended_thread_id, outcome| {
            // Fails only once the manager is gone, when there is no queue to drain.
            let _ = turn_ended_tx.send((ended_thread_id, outcome));
        });
        let checkpoint_hook = self.checkpoint_hook.get().cloned();
        let env = self.agent_env_with_project(&agent, &project.env_vars);
        let retry_policy = *self.network_retry_policy.lock();
        // Read at launch: a session started while idle compaction is "off" never asks to
        // compact when it resumes, like the UI's own suggestion.
        let resume_return_dialog = if is_claude {
            let settings = match self.store.get_ui_settings().await {
                Ok(Some(settings)) => settings,
                Ok(None) => serde_json::Value::Null,
                Err(err) => {
                    warn!(error = %err, "could not read UI settings; using defaults");
                    serde_json::Value::Null
                }
            };
            let instance_id = match crate::idle_compaction::claude_instance_id(
                agent.provider,
                &thread.provider_agent_id,
            ) {
                Some(instance_id) => instance_id,
                None => "claudeAgent",
            };
            crate::idle_compaction::idle_compaction_mode(&settings, instance_id) != "off"
        } else {
            false
        };
        let is_subq = agent.provider == ProviderKind::Subq;
        let handle =
            if is_subq {
                let tx = spawn_subq_session_actor(
                    SubqLaunchConfig {
                        thread_id: thread_id.to_string(),
                        provider_agent_id: thread.provider_agent_id,
                        existing_session_id: thread.provider_session_id,
                        cwd,
                        // A project's tracked folders are readable like its own folder.
                        extra_roots: project
                            .tracked_folders
                            .iter()
                            .map(|folder| PathBuf::from(&folder.path))
                            .collect(),
                        env,
                        sessions_dir: self.env_resolver.data_dir().join("subq-sessions"),
                        usage_dir: self.env_resolver.data_dir().join("subq-usage"),
                    },
                    self.store.clone(),
                    Arc::clone(&self.active_turns),
                    self.active_turns_hook.clone(),
                    Some(turn_ended_hook),
                    checkpoint_hook,
                    self.session_mcp_provider(ProviderKind::Subq),
                );
                SessionHandle {
                    tx,
                    supports_mid_turn_input: false,
                    last_activity: Instant::now(),
                }
            } else if is_claude {
                let tx =
                    spawn_claude_session_actor(
                        ClaudeLaunchConfig {
                            thread_id: thread_id.to_string(),
                            provider_agent_id: thread.provider_agent_id,
                            existing_session_id: thread.provider_session_id,
                            fork_session,
                            default_efforts: self.claude_default_efforts(&agent.id),
                            model: thread.model,
                            effort: None,
                            cwd,
                            command: agent.command,
                            // A project's tracked folders (Settings → Projects → Repositories) are
                            // readable and writable for the session, like its own folder.
                            extra_args: agent
                                .args
                                .into_iter()
                                .chain(project.tracked_folders.iter().flat_map(|folder| {
                                    ["--add-dir".to_string(), folder.path.clone()]
                                }))
                                .collect(),
                            env,
                            trust_claude_settings: project.trust_claude_settings,
                            retry_policy,
                            resume_return_dialog,
                        },
                        self.store.clone(),
                        Arc::clone(&self.active_turns),
                        self.active_turns_hook.clone(),
                        Some(turn_ended_hook),
                        checkpoint_hook,
                        self.session_mcp_provider(ProviderKind::ClaudeCode),
                    );
                SessionHandle {
                    tx,
                    supports_mid_turn_input: true,
                    last_activity: Instant::now(),
                }
            } else if crate::codex::is_codex_cli_command(&agent.command) {
                let tx = crate::codex::spawn_codex_session_actor(
                    crate::codex::CodexLaunchConfig {
                        thread_id: thread_id.to_string(),
                        provider_agent_id: thread.provider_agent_id,
                        existing_session_id: thread.provider_session_id,
                        model: thread.model,
                        cwd,
                        command: agent.command,
                        args: agent.args,
                        env,
                        // A project's tracked folders are writable like its own folder.
                        extra_roots: project
                            .tracked_folders
                            .iter()
                            .map(|folder| PathBuf::from(&folder.path))
                            .collect(),
                    },
                    self.store.clone(),
                    Arc::clone(&self.active_turns),
                    self.active_turns_hook.clone(),
                    Some(turn_ended_hook),
                    checkpoint_hook,
                    self.session_mcp_provider(ProviderKind::Acp),
                );
                SessionHandle {
                    tx,
                    supports_mid_turn_input: true,
                    last_activity: Instant::now(),
                }
            } else {
                let tx = spawn_acp_session_actor(
                    AcpLaunchConfig {
                        thread_id: thread_id.to_string(),
                        provider_agent_id: thread.provider_agent_id,
                        existing_session_id: thread.provider_session_id,
                        model: thread.model,
                        cwd,
                        command: agent.command,
                        args: agent.args,
                        env,
                        retry_policy,
                    },
                    self.store.clone(),
                    Arc::clone(&self.active_turns),
                    self.active_turns_hook.clone(),
                    Some(turn_ended_hook),
                    checkpoint_hook,
                    self.session_mcp_provider(ProviderKind::Acp),
                );
                SessionHandle {
                    tx,
                    supports_mid_turn_input: false,
                    last_activity: Instant::now(),
                }
            };
        let tx = handle.tx.clone();
        {
            let mut guard = self.sessions.lock();
            guard.insert(thread_id.to_string(), handle);
        }

        let Some(cmd_to_send) = cmd_opt else {
            self.fail_started_turn(thread_id, &turn, "agent session actor is unavailable")
                .await;
            return Err(AgentError::ActorUnavailable);
        };
        if tx.send(cmd_to_send).await.is_err() {
            self.fail_started_turn(thread_id, &turn, "agent session actor is unavailable")
                .await;
            return Err(AgentError::ActorUnavailable);
        }

        Ok(turn)
    }

    /// A turn whose row exists but whose session never took the prompt: finish it so the client
    /// sees a failure instead of a turn that runs forever.
    async fn fail_started_turn(&self, thread_id: &str, turn: &Turn, message: &str) {
        if let Err(err) = self
            .store
            .finish_turn(&turn.id, TurnStatus::Failed, None, None, None)
            .await
        {
            warn!(error = %err, "failed to mark an unstarted turn as failed");
        }
        if let Err(err) = self
            .store
            .update_thread_status(thread_id, ThreadStatus::Error, Some(message.to_string()))
            .await
        {
            warn!(error = %err, "failed to record an unstarted turn's thread status");
        }
        if let Err(err) = self
            .store
            .append_durable_event(
                thread_id,
                Some(&turn.id),
                DurableEvent::TurnFailed {
                    thread_id: thread_id.to_string(),
                    turn_id: turn.id.clone(),
                    message: message.to_string(),
                    auth_required: false,
                    failure_class: None,
                    usage_limit_reset_at_ms: None,
                    finished_at_ms: crate::acp::now_epoch_ms(),
                },
            )
            .await
        {
            warn!(error = %err, "failed to record an unstarted turn");
        }
    }

    /// Binds uploaded attachments to the thread and fills in their stored type, size and path.
    async fn resolve_attachments(
        &self,
        thread_id: &str,
        attachments: Vec<AttachmentRef>,
    ) -> Result<Vec<AttachmentRef>, AgentError> {
        let mut resolved_attachments = Vec::with_capacity(attachments.len());
        for mut att in attachments {
            if !att.id.trim().is_empty() {
                match self.store.bind_blob_to_thread(&att.id, thread_id).await {
                    Ok(rec) => {
                        att.mime_type = rec.mime_type.clone();
                        att.size_bytes = match u64::try_from(rec.size_bytes.max(0)) {
                            Ok(n) => n,
                            Err(_) => 0,
                        };
                        if let Ok(abs_path) = self.store.blob_abs_path(&rec) {
                            att.path = Some(abs_path.to_string_lossy().into_owned());
                        }
                    }
                    Err(CoreError::NotFound(_)) => {}
                    Err(err) => return Err(AgentError::Core(err)),
                }
            }
            resolved_attachments.push(att);
        }
        Ok(resolved_attachments)
    }

    /// Queues a follow-up behind the active turn. When the thread is idle and nothing is queued
    /// (the turn ended before the message arrived), it starts right away instead.
    pub async fn queue_message(
        &self,
        thread_id: &str,
        message: NewQueuedMessage,
    ) -> Result<TurnFollowUpResult, AgentError> {
        if self.is_rolling_back(thread_id) {
            return Err(AgentError::ThreadBusy);
        }
        let thread = match self.store.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(AgentError::Core(err)),
        };
        // While a worktree setup script or submodule init is still running, keep the message
        // queued so it starts cleanly as soon as setup finishes rather than racing with it.
        if !is_thread_busy(&thread) && thread.status != ThreadStatus::SetupRunning {
            let queue_is_empty = match self.store.list_queued_messages(thread_id).await {
                Ok(list) => list.is_empty(),
                Err(err) => return Err(AgentError::Core(err)),
            };
            if queue_is_empty {
                return self.start_message_now(thread_id, message).await;
            }
        }
        self.enqueue(thread_id, message, false).await
    }

    /// Redirects the active turn. Native Claude Code takes the message straight into the running
    /// turn. ACP agents can't take input mid-turn (nor can a turn waiting on an approval), so
    /// the message goes to the front of the queue, the active turn is interrupted, and the
    /// message starts as soon as the interruption lands. With no active turn, the message
    /// simply starts. If the running turn ends before Claude Code takes the message, it falls
    /// back to those paths, so the message is never dropped.
    pub async fn steer(
        &self,
        thread_id: &str,
        mut message: NewQueuedMessage,
    ) -> Result<TurnFollowUpResult, AgentError> {
        if self.is_rolling_back(thread_id) {
            return Err(AgentError::ThreadBusy);
        }
        let thread = match self.store.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(AgentError::Core(err)),
        };
        if !is_thread_busy(&thread) {
            return self.start_message_now(thread_id, message).await;
        }
        let live = self.sessions.lock().get(thread_id).cloned();
        // A message for another agent can't go into this agent's turn: it interrupts the turn
        // and starts on the new agent once the interruption lands.
        let switches_agent =
            other_agent_id(&thread, message.provider_agent_id.as_deref()).is_some();
        if thread.status == ThreadStatus::Running
            && !switches_agent
            && let Some(handle) = live.filter(|handle| handle.supports_mid_turn_input)
            && let Some(turn_id) = thread.latest_turn_id.clone()
        {
            match self
                .steer_into_running_turn(
                    thread_id,
                    &turn_id,
                    handle.tx,
                    message,
                    MID_TURN_INPUT_TIMEOUT,
                )
                .await
            {
                Ok(SteerAttempt::Delivered(result)) => return Ok(*result),
                Ok(SteerAttempt::Rejected(returned)) => message = returned,
                Err(err) => return Err(err),
            }
            let thread = match self.store.get_thread(thread_id).await {
                Ok(t) => t,
                Err(err) => return Err(AgentError::Core(err)),
            };
            if !is_thread_busy(&thread) {
                return self.start_message_now(thread_id, message).await;
            }
        }
        let result = match self.enqueue(thread_id, message, true).await {
            Ok(result) => result,
            Err(err) => return Err(err),
        };
        if let Some(ref queued) = result.queued {
            self.interrupt_to_start(thread_id, &queued.id).await;
        }
        Ok(result)
    }

    /// Offers the steering message to the actor as mid-turn input. The actor records it as a
    /// user message of the running turn only once Claude Code has received it; otherwise the
    /// message comes back as [`SteerAttempt::Rejected`].
    async fn steer_into_running_turn(
        &self,
        thread_id: &str,
        turn_id: &str,
        tx: mpsc::Sender<SessionCommand>,
        mut message: NewQueuedMessage,
        timeout: Duration,
    ) -> Result<SteerAttempt, AgentError> {
        message.attachments = match self
            .resolve_attachments(thread_id, message.attachments)
            .await
        {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        let text = match message.provider_text {
            Some(ref provider_text) if !provider_text.trim().is_empty() => provider_text.clone(),
            _ => message.text.clone(),
        };
        let user_message = DurableEvent::UserMessage {
            thread_id: thread_id.to_string(),
            turn_id: turn_id.to_string(),
            message_id: user_message_id(message.message_id.clone()),
            text: message.text.clone(),
            attachments: message.attachments.clone(),
            context_json: message.context_json.clone(),
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        let command = SessionCommand::MidTurnInput {
            text,
            attachments: message.attachments.clone(),
            user_message: Box::new(user_message),
            reply: reply_tx,
        };
        match tokio::time::timeout(timeout, tx.send(command)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Ok(SteerAttempt::Rejected(message)),
            Err(_) => {
                warn!(
                    thread_id = %thread_id,
                    "timed out queuing mid-turn steering input; falling back to interrupt"
                );
                return Ok(SteerAttempt::Rejected(message));
            }
        }
        match tokio::time::timeout(timeout, reply_rx).await {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) | Ok(Err(_)) => return Ok(SteerAttempt::Rejected(message)),
            Err(_) => {
                warn!(
                    thread_id = %thread_id,
                    "timed out waiting for mid-turn steering acknowledgement; falling back to interrupt"
                );
                return Ok(SteerAttempt::Rejected(message));
            }
        }
        match self.store.get_turn(turn_id).await {
            Ok(turn) => Ok(SteerAttempt::Delivered(Box::new(TurnFollowUpResult {
                turn,
                queued: None,
            }))),
            Err(err) => Err(AgentError::Core(err)),
        }
    }

    /// Sends a queued message now: the first one when `queued_message_id` is `None`. On an idle
    /// thread it starts a turn (this is how a paused queue resumes); during a turn it steers.
    pub async fn start_queued(
        &self,
        thread_id: &str,
        queued_message_id: Option<&str>,
    ) -> Result<TurnFollowUpResult, AgentError> {
        self.start_queued_signaled(thread_id, queued_message_id, None)
            .await
    }

    /// [`Self::start_queued`], sending the first outcome through `start_signal` so the RPC can
    /// reply once the turn row exists while the session launch continues in the background.
    pub async fn start_queued_signaled(
        &self,
        thread_id: &str,
        queued_message_id: Option<&str>,
        start_signal: Option<mpsc::Sender<TurnStartSignal>>,
    ) -> Result<TurnFollowUpResult, AgentError> {
        if self.is_rolling_back(thread_id) {
            return Err(AgentError::ThreadBusy);
        }
        let queued = match self
            .store
            .get_queued_message(thread_id, queued_message_id)
            .await
        {
            Ok(Some(item)) => item,
            Ok(None) => {
                return Err(AgentError::Core(CoreError::NotFound(
                    match queued_message_id {
                        Some(id) => format!("queued message '{id}'"),
                        None => "queued message".to_string(),
                    },
                )));
            }
            Err(err) => return Err(AgentError::Core(err)),
        };
        let thread = match self.store.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(AgentError::Core(err)),
        };

        if is_thread_busy(&thread) {
            let first_id = match self.store.get_queued_message(thread_id, None).await {
                Ok(first) => first.map(|item| item.id),
                Err(err) => return Err(AgentError::Core(err)),
            };
            if let Some(first_id) = first_id.filter(|first_id| *first_id != queued.id)
                && let Err(err) = self
                    .store
                    .move_queued_message(thread_id, &queued.id, Some(&first_id))
                    .await
            {
                return Err(AgentError::Core(err));
            }
            // The queue change is durable; report it before waiting on the interrupt.
            if let Some(signal) = start_signal.as_ref() {
                let _ = signal.send(TurnStartSignal::Queued(queued.clone())).await;
            }
            self.interrupt_to_start(thread_id, &queued.id).await;
            return Ok(TurnFollowUpResult {
                turn: None,
                queued: Some(queued),
            });
        }

        let turn = match self
            .send_turn_on_agent_signaled(
                thread_id,
                queued.text.clone(),
                queued.attachments.clone(),
                queued.model.clone(),
                queued.config_values.clone(),
                queued.message_id.clone(),
                queued.provider_text.clone(),
                queued.context_json.clone(),
                queued.provider_agent_id.clone(),
                start_signal,
                None,
            )
            .await
        {
            Ok(turn) => turn,
            Err(err) => return Err(err),
        };
        // The turn already started, so a failure here only leaves a stale row; don't fail it.
        if let Err(err) = self
            .store
            .remove_queued_message(thread_id, &queued.id)
            .await
        {
            warn!(error = %err, "failed to remove a started queued message");
        }
        Ok(TurnFollowUpResult {
            turn: Some(turn),
            queued: None,
        })
    }

    /// Replaces a queued message's text, its attachments when given (binding new uploads), and
    /// its agent-facing text and client context.
    pub async fn edit_queued(
        &self,
        thread_id: &str,
        queued_message_id: &str,
        text: &str,
        attachments: Option<Vec<AttachmentRef>>,
        provider_text: Option<&str>,
        context_json: Option<&serde_json::Value>,
    ) -> Result<Vec<kingscode_protocol::QueuedMessage>, AgentError> {
        let attachments = match attachments {
            Some(list) => match self.resolve_attachments(thread_id, list).await {
                Ok(resolved) => Some(resolved),
                Err(err) => return Err(err),
            },
            None => None,
        };
        match self
            .store
            .edit_queued_message(
                thread_id,
                queued_message_id,
                text,
                attachments.as_deref(),
                provider_text,
                context_json,
            )
            .await
        {
            Ok(queue) => Ok(queue),
            Err(err) => Err(AgentError::Core(err)),
        }
    }

    /// Queue policy after a turn ends: a completed turn starts the next queued message; an
    /// interrupted one starts only the message a steer interrupted it for; a failed turn pauses
    /// the queue so stale follow-ups don't pile onto a broken session.
    async fn on_turn_ended(&self, thread_id: String, outcome: TurnOutcome) {
        // Idle eviction counts from the end of the last turn.
        if let Some(handle) = self.sessions.lock().get_mut(&thread_id) {
            handle.last_activity = Instant::now();
        }
        let steered_id = self.pending_steers.lock().remove(&thread_id);
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let next_id = match outcome {
            TurnOutcome::Completed => None,
            TurnOutcome::Interrupted => match steered_id {
                Some(id) => Some(id),
                None => return,
            },
            TurnOutcome::Failed => return,
        };
        match self
            .store
            .get_queued_message(&thread_id, next_id.as_deref())
            .await
        {
            Ok(Some(_)) => {}
            // Nothing queued, or the steered message was cancelled meanwhile.
            Ok(None) => return,
            Err(err) => {
                warn!(error = %err, "failed to read the message queue");
                return;
            }
        }
        if let Err(err) = self.start_queued(&thread_id, next_id.as_deref()).await {
            warn!(thread_id = %thread_id, error = %err, "failed to start the next queued message");
        }
    }

    async fn start_message_now(
        &self,
        thread_id: &str,
        message: NewQueuedMessage,
    ) -> Result<TurnFollowUpResult, AgentError> {
        match self
            .send_turn_on_agent(
                thread_id,
                message.text,
                message.attachments,
                message.model,
                message.config_values,
                message.message_id,
                message.provider_text,
                message.context_json,
                message.provider_agent_id,
            )
            .await
        {
            Ok(turn) => Ok(TurnFollowUpResult {
                turn: Some(turn),
                queued: None,
            }),
            Err(err) => Err(err),
        }
    }

    async fn enqueue(
        &self,
        thread_id: &str,
        mut message: NewQueuedMessage,
        at_front: bool,
    ) -> Result<TurnFollowUpResult, AgentError> {
        // Bind uploads now so blob cleanup never treats a waiting attachment as abandoned.
        message.attachments = match self
            .resolve_attachments(thread_id, message.attachments)
            .await
        {
            Ok(list) => list,
            Err(err) => return Err(err),
        };
        match self
            .store
            .enqueue_message(thread_id, message, at_front)
            .await
        {
            Ok(queued) => Ok(TurnFollowUpResult {
                turn: None,
                queued: Some(queued),
            }),
            Err(err) => Err(AgentError::Core(err)),
        }
    }

    /// Interrupts the active turn and remembers which queued message to start once it ends.
    async fn interrupt_to_start(&self, thread_id: &str, queued_message_id: &str) {
        self.pending_steers
            .lock()
            .insert(thread_id.to_string(), queued_message_id.to_string());
        match self.interrupt_turn(thread_id).await {
            Ok(true) => {}
            // No live session to interrupt: the message stays queued for the user to resume.
            Ok(false) | Err(_) => {
                self.pending_steers.lock().remove(thread_id);
            }
        }
    }

    /// Requests interruption of the active turn on `thread_id`.
    pub async fn interrupt_turn(&self, thread_id: &str) -> Result<bool, AgentError> {
        let handle_opt = self.sessions.lock().get(thread_id).cloned();
        let Some(handle) = handle_opt else {
            return Ok(false);
        };
        match tokio::time::timeout(
            INTERRUPT_SEND_TIMEOUT,
            handle.tx.send(SessionCommand::Interrupt),
        )
        .await
        {
            Ok(Ok(())) => Ok(true),
            Ok(Err(_)) => Ok(false),
            Err(_) => {
                warn!(
                    thread_id = %thread_id,
                    "timed out sending interrupt command to stalled session actor"
                );
                Ok(false)
            }
        }
    }

    /// Force-stops `thread_id` for an agent that ignores Stop: removes its live session, kills
    /// every tracked agent process group of the thread with `SIGKILL`, and makes sure the
    /// running turn ends as interrupted with its approvals and questions cancelled. The next
    /// message starts a fresh agent process. Returns whether any process was killed.
    ///
    /// `expected_turn_id` is the turn the user saw ignore Stop; nothing is stopped when a newer
    /// turn has started since.
    ///
    /// # Errors
    /// `Core` for an unknown thread; `InvalidState` when a newer turn has started.
    pub async fn force_stop_thread(
        &self,
        thread_id: &str,
        expected_turn_id: Option<&str>,
    ) -> Result<bool, AgentError> {
        let thread = match self.store.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(AgentError::Core(err)),
        };
        if let Some(expected) = expected_turn_id
            && thread.latest_turn_id.as_deref() != Some(expected)
        {
            return Err(AgentError::InvalidState(
                "A new turn started, so nothing was force stopped.".to_string(),
            ));
        }
        let handle_opt = self.sessions.lock().remove(thread_id);
        // Queue the shutdown before killing so the actor reads it as an interruption rather
        // than an agent crash when its process disappears.
        let reply_rx = match handle_opt {
            Some(handle) => {
                let (reply_tx, reply_rx) = oneshot::channel();
                match handle
                    .tx
                    .try_send(SessionCommand::Shutdown { reply: reply_tx })
                {
                    Ok(()) => Some(reply_rx),
                    Err(_) => None,
                }
            }
            None => None,
        };
        let killed = kill_thread_agent_processes(&self.store, thread_id).await;
        if let Some(reply_rx) = reply_rx
            && tokio::time::timeout(FORCE_STOP_GRACE, reply_rx)
                .await
                .is_err()
        {
            warn!(thread_id = %thread_id, "force-stopped session did not acknowledge shutdown");
        }
        self.end_force_stopped_turn(thread_id).await;
        Ok(killed > 0)
    }

    /// Records the interruption of `thread_id`'s still-running turn when its session could not
    /// (a wedged actor), cancelling pending approvals and questions so no dead card remains.
    async fn end_force_stopped_turn(&self, thread_id: &str) {
        let thread = match self.store.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => {
                warn!(thread_id = %thread_id, error = %err, "force stop: thread vanished");
                return;
            }
        };
        let approvals = match self.store.list_pending_approvals(Some(thread_id)).await {
            Ok(list) => list,
            Err(_) => Vec::new(),
        };
        for approval in approvals {
            if let Ok(true) = self.store.cancel_pending_approval(&approval.id).await
                && let Err(err) = self
                    .store
                    .append_durable_event(
                        thread_id,
                        approval.turn_id.as_deref(),
                        DurableEvent::PermissionResolved {
                            thread_id: thread_id.to_string(),
                            turn_id: approval.turn_id.clone(),
                            approval_id: approval.id.clone(),
                            status: ApprovalStatus::Cancelled,
                            decision: None,
                        },
                    )
                    .await
            {
                warn!(thread_id = %thread_id, error = %err, "failed to append durable event");
            }
        }
        let questions = match self.store.list_pending_user_inputs(Some(thread_id)).await {
            Ok(list) => list,
            Err(_) => Vec::new(),
        };
        for question in questions {
            if let Ok(true) = self.store.cancel_pending_user_input(&question.id).await
                && let Err(err) = self
                    .store
                    .append_durable_event(
                        thread_id,
                        question.turn_id.as_deref(),
                        DurableEvent::UserInputResolved {
                            thread_id: thread_id.to_string(),
                            turn_id: question.turn_id.clone(),
                            request_id: question.id.clone(),
                            status: UserInputStatus::Cancelled,
                            content: None,
                        },
                    )
                    .await
            {
                warn!(thread_id = %thread_id, error = %err, "failed to append durable event");
            }
        }
        let (Some(turn_id), Some(TurnStatus::Running)) =
            (thread.latest_turn_id.clone(), thread.latest_turn_status)
        else {
            return;
        };
        let _ = self
            .store
            .finish_turn(&turn_id, TurnStatus::Interrupted, None, None, None)
            .await;
        let _ = self
            .store
            .update_thread_status(thread_id, ThreadStatus::Idle, None)
            .await;
        if let Err(err) = self
            .store
            .append_durable_event(
                thread_id,
                Some(&turn_id),
                DurableEvent::TurnInterrupted {
                    thread_id: thread_id.to_string(),
                    turn_id: turn_id.clone(),
                    reason: "force_stopped".to_string(),
                    finished_at_ms: crate::acp::now_epoch_ms(),
                },
            )
            .await
        {
            warn!(thread_id = %thread_id, error = %err, "failed to append durable event");
        }
        // Queued follow-ups pause after an interruption, as they do for a normal Stop.
        let _ = self
            .turn_ended_tx
            .send((thread_id.to_string(), TurnOutcome::Interrupted));
    }

    /// Stops the thread's live session (if any) and waits, bounded, for its process to exit,
    /// so the next turn starts a fresh process (after a rollback, or to fork the session).
    /// Gives the thread's agent the conversation so far after the thread moved to it from
    /// another agent: the old agent's session stops, and the next prompt carries the transcript.
    pub async fn hand_off_conversation(&self, thread_id: &str) -> Result<(), AgentError> {
        self.evict_session(thread_id).await;
        let transcript = match self.store.conversation_transcript(thread_id).await {
            Ok(text) => text,
            Err(err) => return Err(AgentError::Core(err)),
        };
        if transcript.is_empty() {
            return Ok(());
        }
        let note = format!(
            "This conversation was moved to you from another coding agent. The conversation so far was:\n\n{transcript}\n\nContinue from there."
        );
        match self
            .store
            .set_thread_rollback_state(thread_id, Some(&note), false)
            .await
        {
            Ok(()) => Ok(()),
            Err(err) => Err(AgentError::Core(err)),
        }
    }

    async fn close_open_tool_calls(&self, thread_id: &str) {
        if let Err(err) = self
            .store
            .close_open_tool_calls(thread_id, "interrupted")
            .await
        {
            warn!(
                thread_id = %thread_id,
                error = %err,
                "failed to close open tool calls after stopping session"
            );
        }
    }

    pub async fn evict_session(&self, thread_id: &str) {
        let handle_opt = self.sessions.lock().remove(thread_id);
        if let Some(handle) = handle_opt {
            Self::stop_session(thread_id, handle).await;
        }
        // Settle any open tool calls even when no live handle remained (e.g. an earlier
        // session exited on its own or Shutdown timed out before handoff).
        self.close_open_tool_calls(thread_id).await;
    }

    /// Asks a removed session's actor to shut down (its agent process, process-group watchdog,
    /// MCP lease and the MCP servers it started) and waits, bounded, for it to finish.
    async fn stop_session(thread_id: &str, handle: SessionHandle) {
        let (reply_tx, reply_rx) = oneshot::channel();
        if handle
            .tx
            .send(SessionCommand::Shutdown { reply: reply_tx })
            .await
            .is_err()
        {
            return;
        }
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, reply_rx)
            .await
            .is_err()
        {
            warn!(thread_id = %thread_id, "timed out waiting for an evicted session to stop");
        }
    }

    /// Stops sessions that are idle: those whose agent process exited, those idle for
    /// [`IDLE_SESSION_TTL`], and the least recently used beyond [`MAX_IDLE_SESSIONS`]. Busy
    /// sessions (a turn, approval, question or background task in flight) and live sessions
    /// that cannot resume are kept. A stopped session resumes on its next turn through the
    /// provider session id the thread stores.
    async fn evict_idle_sessions(&self) {
        let snapshot: Vec<(String, SessionHandle)> = {
            let mut guard = self.sessions.lock();
            // An actor that ended on its own can never take another command.
            guard.retain(|_, handle| !handle.tx.is_closed());
            guard
                .iter()
                .map(|(thread_id, handle)| (thread_id.clone(), handle.clone()))
                .collect()
        };
        if snapshot.is_empty() {
            return;
        }
        let mut activity = Vec::with_capacity(snapshot.len());
        for (thread_id, handle) in snapshot {
            let state = query_idle_state(&handle.tx).await;
            activity.push(SessionActivity {
                thread_id,
                last_activity: handle.last_activity,
                state,
            });
        }
        let selected = select_idle_evictions(
            &activity,
            Instant::now(),
            IDLE_SESSION_TTL,
            MAX_IDLE_SESSIONS,
            IDLE_EVICTION_MIN_QUIET,
        );
        for thread_id in selected {
            let Some(seen) = activity
                .iter()
                .find(|session| session.thread_id == thread_id)
                .map(|session| session.last_activity)
            else {
                continue;
            };
            if self.shutting_down.load(Ordering::SeqCst) || self.is_rolling_back(&thread_id) {
                continue;
            }
            match self.store.get_thread(&thread_id).await {
                Ok(thread) if is_thread_busy(&thread) => continue,
                Ok(_) | Err(CoreError::NotFound(_)) => {}
                Err(err) => {
                    warn!(thread_id = %thread_id, error = %err, "idle sweep: cannot read thread");
                    continue;
                }
            }
            self.evict_idle_session(&thread_id, seen).await;
        }
    }

    /// Stops `thread_id`'s session unless a turn started on it since the sweep saw it last
    /// active at `seen` (removal and that check share the lock `send_turn` marks it under).
    async fn evict_idle_session(&self, thread_id: &str, seen: Instant) {
        let handle_opt = {
            let mut guard = self.sessions.lock();
            match guard.get(thread_id) {
                Some(handle) if handle.last_activity == seen => guard.remove(thread_id),
                _ => None,
            }
        };
        let Some(handle) = handle_opt else {
            return;
        };
        tracing::debug!(thread_id = %thread_id, "stopping idle agent session");
        Self::stop_session(thread_id, handle).await;
        self.close_open_tool_calls(thread_id).await;
    }

    /// Stops all live agent sessions belonging to `project_id` so subsequent turns
    /// pick up updated project settings (such as `trust_claude_settings`).
    pub async fn evict_project_sessions(&self, project_id: &str) {
        let threads = match self.store.list_threads(Some(project_id), true).await {
            Ok(list) => list,
            Err(err) => {
                warn!(
                    project_id = %project_id,
                    error = %err,
                    "failed to list project threads for session eviction"
                );
                return;
            }
        };
        let active_ids: Vec<String> = {
            let guard = self.sessions.lock();
            threads
                .into_iter()
                .filter(|thread| guard.contains_key(&thread.id))
                .map(|thread| thread.id)
                .collect()
        };
        for thread_id in active_ids {
            self.evict_session(&thread_id).await;
        }
    }

    /// Idempotently resolves a pending approval in SQLite and unblocks the owning actor.
    pub async fn respond_approval(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<ApprovalResolution, AgentError> {
        let resolution = match self
            .store
            .resolve_pending_approval(approval_id, decision)
            .await
        {
            Ok(res) => res,
            Err(err) => return Err(AgentError::Core(err)),
        };

        if resolution.already_resolved {
            return Ok(resolution);
        }

        let handle_opt = self
            .sessions
            .lock()
            .get(&resolution.approval.thread_id)
            .cloned();
        if let Some(handle) = handle_opt {
            let _ = handle
                .tx
                .send(SessionCommand::RespondPermission {
                    approval_id: approval_id.to_string(),
                    decision,
                })
                .await;
        }

        Ok(resolution)
    }

    /// Idempotently resolves a pending user-input prompt in SQLite and unblocks the owning actor.
    pub async fn respond_user_input(
        &self,
        thread_id: &str,
        request_id: &str,
        action: UserInputAction,
        content: Option<serde_json::Value>,
    ) -> Result<UserInputResolution, AgentError> {
        let resolution = match self
            .store
            .resolve_pending_user_input(thread_id, request_id, action, content)
            .await
        {
            Ok(res) => res,
            Err(err) => return Err(AgentError::Core(err)),
        };

        if resolution.already_resolved {
            return Ok(resolution);
        }

        let handle_opt = self.sessions.lock().get(thread_id).cloned();
        if let Some(handle) = handle_opt {
            let _ = handle
                .tx
                .send(SessionCommand::RespondUserInput {
                    request_id: request_id.to_string(),
                    action,
                    content: resolution.user_input.content.clone(),
                })
                .await;
        }

        Ok(resolution)
    }

    /// The user's answer to a secret card a live agent session asked for (Codex's secret
    /// questions). The values go straight to the session; nothing is stored. `None` declines.
    ///
    /// # Errors
    /// [`SecretReplyError::NotFound`] when no session of `thread_id` has that card open,
    /// `AgentStopped` when it went away, `Invalid` when the values do not fit the card.
    pub async fn respond_secret(
        &self,
        thread_id: &str,
        request_id: &str,
        values: Option<HashMap<String, String>>,
    ) -> Result<(), crate::acp::SecretReplyError> {
        let handle_opt = self.sessions.lock().get(thread_id).cloned();
        let Some(handle) = handle_opt else {
            return Err(crate::acp::SecretReplyError::NotFound);
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        let command = SessionCommand::RespondSecret {
            request_id: request_id.to_string(),
            values,
            reply: reply_tx,
        };
        if handle.tx.send(command).await.is_err() {
            return Err(crate::acp::SecretReplyError::AgentStopped);
        }
        match reply_rx.await {
            Ok(result) => result,
            Err(_) => Err(crate::acp::SecretReplyError::AgentStopped),
        }
    }

    /// Shuts down all agent Session Actors, sign-in commands, and probes cleanly
    /// within a bounded ~5s budget.
    pub async fn shutdown_all(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.cancel_short_sessions.send_replace(true);
        let short_sessions_stopped = async {
            if tokio::time::timeout(SHUTDOWN_TIMEOUT, self.short_sessions.write())
                .await
                .is_err()
            {
                warn!("timed out waiting for agent probes to stop");
            }
        };
        tokio::join!(
            self.shutdown_sessions(),
            self.logins.shutdown(),
            self.installs.shutdown(),
            short_sessions_stopped
        );
    }

    async fn shutdown_sessions(&self) {
        let senders: Vec<mpsc::Sender<SessionCommand>> = {
            let mut guard = self.sessions.lock();
            guard.drain().map(|(_, handle)| handle.tx).collect()
        };

        if senders.is_empty() {
            return;
        }

        let mut waiters = Vec::with_capacity(senders.len());
        for tx in senders {
            let (reply_tx, reply_rx) = oneshot::channel();
            if tx
                .send(SessionCommand::Shutdown { reply: reply_tx })
                .await
                .is_ok()
            {
                waiters.push(reply_rx);
            }
        }

        let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, async move {
            for rx in waiters {
                let _ = rx.await;
            }
        })
        .await;
    }
}

impl From<CoreError> for AgentError {
    fn from(value: CoreError) -> Self {
        Self::Core(value)
    }
}

/// True while a turn is running or waiting on an approval.
fn is_thread_busy(thread: &Thread) -> bool {
    thread.status == ThreadStatus::Running || thread.status == ThreadStatus::WaitingApproval
}

/// The agent a message asks for, when it is set and differs from the thread's own.
fn other_agent_id(thread: &Thread, requested: Option<&str>) -> Option<String> {
    match requested.map(str::trim) {
        Some(id) if !id.is_empty() && id != thread.provider_agent_id => Some(id.to_string()),
        _ => None,
    }
}

enum TextGenerationReply {
    Json(serde_json::Value),
    Text(String),
}

/// The id to store a user message under: the client's own id when it sent a usable one, so the
/// client can match the stored message to the copy it already shows, or a new one otherwise.
fn user_message_id(client_message_id: Option<String>) -> String {
    match client_message_id {
        Some(id) if !id.trim().is_empty() && id.len() <= 128 => id,
        _ => Uuid::new_v4().to_string(),
    }
}

/// Asks a session actor whether it is idle; `None` when it does not answer in time.
async fn query_idle_state(tx: &mpsc::Sender<SessionCommand>) -> Option<SessionIdleState> {
    let (reply_tx, reply_rx) = oneshot::channel();
    // Never waits on a full queue: an actor with commands piling up is not idle.
    if tx
        .try_send(SessionCommand::ReportIdleState { reply: reply_tx })
        .is_err()
    {
        return None;
    }
    match tokio::time::timeout(IDLE_STATE_TIMEOUT, reply_rx).await {
        Ok(Ok(state)) => Some(state),
        Ok(Err(_)) | Err(_) => None,
    }
}

/// For each `(pid, start time)`, whether that process is still running (same start time, so a
/// reused PID does not count). Reads the process table on the blocking pool, and only for
/// these PIDs.
async fn leaders_still_running(leaders: Vec<Option<(u32, u64)>>) -> Vec<bool> {
    let count = leaders.len();
    let checked = tokio::task::spawn_blocking(move || {
        let pids: Vec<sysinfo::Pid> = leaders
            .iter()
            .flatten()
            .map(|(pid, _)| sysinfo::Pid::from_u32(*pid))
            .collect();
        let mut system = sysinfo::System::new();
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&pids), true);
        leaders
            .iter()
            .map(|leader| match leader {
                Some((pid, start_time)) => system
                    .process(sysinfo::Pid::from_u32(*pid))
                    .is_some_and(|process| process.start_time() == *start_time),
                None => false,
            })
            .collect::<Vec<bool>>()
    })
    .await;
    match checked {
        Ok(alive) => alive,
        Err(_) => vec![false; count],
    }
}

/// Sends `SIGKILL` to every tracked agent process group of `thread_id` whose leader is still the
/// recorded process (same start time), so a reused PID is never signalled, and forgets the
/// rows. Returns how many groups were signalled.
async fn kill_thread_agent_processes(store: &CoreStore, thread_id: &str) -> usize {
    let tracked = match store.list_processes().await {
        Ok(rows) => rows,
        Err(err) => {
            warn!(thread_id = %thread_id, error = %err, "force stop: cannot list processes");
            return 0;
        }
    };
    let rows: Vec<_> = tracked
        .into_iter()
        .filter(|row| row.kind == "agent" && row.thread_id.as_deref() == Some(thread_id))
        .collect();
    if rows.is_empty() {
        return 0;
    }
    let leaders: Vec<Option<(u32, u64)>> = rows
        .iter()
        .map(|row| {
            match (
                u32::try_from(row.leader_pid),
                u64::try_from(row.leader_start_time),
            ) {
                (Ok(pid), Ok(start_time)) => Some((pid, start_time)),
                _ => None,
            }
        })
        .collect();
    let alive = leaders_still_running(leaders.clone()).await;
    let mut killed = 0;
    for ((row, leader), is_same_process) in rows.into_iter().zip(leaders).zip(alive) {
        let Some((pid, _)) = leader else {
            continue;
        };
        #[cfg(not(windows))]
        let _ = pid;
        #[cfg(unix)]
        if is_same_process && let Ok(pgid) = i32::try_from(row.pgid) {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(pgid),
                nix::sys::signal::Signal::SIGKILL,
            );
            killed += 1;
        }
        #[cfg(windows)]
        if is_same_process {
            crate::process::kill_windows_process_tree(pid).await;
            killed += 1;
        }
        #[cfg(not(any(unix, windows)))]
        let _ = is_same_process;
        let _ = store.unregister_process(&row.id).await;
    }
    killed
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use kingscode_core::queue::NewQueuedMessage;
    use kingscode_core::{CoreDb, CoreStore};
    use kingscode_env::EnvResolver;
    use kingscode_protocol::AcpAgentEnvVar;
    use tokio::sync::mpsc;

    use std::time::Instant;

    use super::{
        AgentManager, SessionActivity, SessionCommand, SessionIdleState, SteerAttempt,
        merge_agent_env, select_idle_evictions,
    };

    const TTL: Duration = Duration::from_secs(15 * 60);
    const MIN_QUIET: Duration = Duration::from_secs(30);

    fn session_with_state(
        thread_id: &str,
        idle_for: Duration,
        now: Instant,
        state: Option<SessionIdleState>,
    ) -> SessionActivity {
        let last_activity = match now.checked_sub(idle_for) {
            Some(at) => at,
            None => panic!("clock too early for the test"),
        };
        SessionActivity {
            thread_id: thread_id.to_string(),
            last_activity,
            state,
        }
    }

    fn session(
        thread_id: &str,
        idle_for: Duration,
        now: Instant,
        state: Option<(bool, bool)>,
    ) -> SessionActivity {
        session_with_state(
            thread_id,
            idle_for,
            now,
            state.map(|(busy, has_process)| SessionIdleState {
                busy,
                has_process,
                can_resume: true,
            }),
        )
    }

    fn mins(n: u64) -> Duration {
        Duration::from_secs(n * 60)
    }

    #[test]
    fn idle_sessions_past_the_ttl_are_evicted_but_busy_ones_never() {
        // An injected clock: everything is relative to `now`.
        let now = Instant::now() + mins(60);
        let sessions = vec![
            session("idle-old", mins(16), now, Some((false, true))),
            session("idle-recent", mins(5), now, Some((false, true))),
            session("busy-old", mins(45), now, Some((true, true))),
            session("silent-old", mins(45), now, None),
        ];
        assert_eq!(
            select_idle_evictions(&sessions, now, TTL, 4, MIN_QUIET),
            vec!["idle-old".to_string()]
        );
    }

    #[test]
    fn sessions_whose_process_exited_are_evicted_after_the_quiet_period() {
        let now = Instant::now() + mins(60);
        let sessions = vec![
            session("exited", Duration::from_secs(31), now, Some((false, false))),
            session(
                "just-started",
                Duration::from_secs(5),
                now,
                Some((false, false)),
            ),
            session("exited-busy", mins(10), now, Some((true, false))),
        ];
        assert_eq!(
            select_idle_evictions(&sessions, now, TTL, 4, MIN_QUIET),
            vec!["exited".to_string()]
        );
    }

    #[test]
    fn idle_sessions_beyond_the_cap_go_least_recently_used_first() {
        let now = Instant::now() + mins(60);
        let sessions = vec![
            session("a", mins(3), now, Some((false, true))),
            session("b", mins(9), now, Some((false, true))),
            session("busy", mins(14), now, Some((true, true))),
            session("c", mins(1), now, Some((false, true))),
            session("d", mins(7), now, Some((false, true))),
            session("fresh", Duration::from_secs(1), now, Some((false, true))),
        ];
        // Five idle sessions, cap two: the three least recently used go, oldest first; the
        // fresh one stays even though it counts toward the cap.
        assert_eq!(
            select_idle_evictions(&sessions, now, TTL, 2, MIN_QUIET),
            vec!["b".to_string(), "d".to_string(), "a".to_string()]
        );
        assert!(select_idle_evictions(&sessions, now, TTL, 5, MIN_QUIET).is_empty());
    }

    #[test]
    fn non_resumable_live_sessions_are_not_idle_evicted_unless_exited() {
        let now = Instant::now() + mins(60);
        let sessions = vec![
            session_with_state(
                "live-non-resumable-old",
                mins(30),
                now,
                Some(SessionIdleState {
                    busy: false,
                    has_process: true,
                    can_resume: false,
                }),
            ),
            session_with_state(
                "exited-non-resumable",
                Duration::from_secs(31),
                now,
                Some(SessionIdleState {
                    busy: false,
                    has_process: false,
                    can_resume: false,
                }),
            ),
            session("resumable-a", mins(5), now, Some((false, true))),
            session("resumable-b", mins(3), now, Some((false, true))),
        ];
        // The live non-resumable session stays past TTL and cap, while the exited one and the
        // oldest resumable session beyond cap=1 are evicted.
        assert_eq!(
            select_idle_evictions(&sessions, now, TTL, 1, MIN_QUIET),
            vec![
                "exited-non-resumable".to_string(),
                "resumable-a".to_string(),
            ]
        );

        let only_non_resumable = vec![session_with_state(
            "live-non-resumable",
            mins(30),
            now,
            Some(SessionIdleState {
                busy: false,
                has_process: true,
                can_resume: false,
            }),
        )];
        assert!(select_idle_evictions(&only_non_resumable, now, TTL, 0, MIN_QUIET).is_empty());
    }

    fn env_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect()
    }

    fn vars(pairs: &[(&str, &str)]) -> Vec<AcpAgentEnvVar> {
        pairs
            .iter()
            .map(|(name, value)| AcpAgentEnvVar {
                name: (*name).to_string(),
                value: (*value).to_string(),
            })
            .collect()
    }

    #[test]
    fn agent_env_overrides_the_base_and_expands_leading_tildes() {
        let merged = merge_agent_env(
            env_map(&[("HOME", "/Users/me"), ("PATH", "/usr/bin"), ("KEEP", "1")]),
            &vars(&[
                ("PATH", "/custom/bin"),
                ("CONFIG_DIR", "~/.config/agent"),
                ("JUST_HOME", "~"),
                ("OTHER_USER", "~someone/dir"),
                ("MIDDLE", "/a/~/b"),
                ("HOME", "~/work"),
                ("AFTER_HOME", "~/x"),
            ]),
        );
        assert_eq!(
            merged,
            env_map(&[
                ("KEEP", "1"),
                ("PATH", "/custom/bin"),
                ("CONFIG_DIR", "/Users/me/.config/agent"),
                ("JUST_HOME", "/Users/me"),
                ("OTHER_USER", "~someone/dir"),
                ("MIDDLE", "/a/~/b"),
                ("HOME", "/Users/me/work"),
                // Expansion uses the resolved HOME, not one the agent sets.
                ("AFTER_HOME", "/Users/me/x"),
            ])
        );
    }

    #[test]
    fn agent_env_expands_backslash_tildes_on_windows_only() {
        let merged = merge_agent_env(
            env_map(&[("USERPROFILE", r"C:\Users\me")]),
            &vars(&[
                ("BACKSLASH", r"~\.config\agent"),
                ("SLASH", "~/.config/agent"),
                ("JUST_HOME", "~"),
                ("OTHER_USER", r"~someone\dir"),
            ]),
        );
        let backslash = if cfg!(windows) {
            r"C:\Users\me\.config\agent"
        } else {
            r"~\.config\agent"
        };
        assert_eq!(
            merged,
            env_map(&[
                ("USERPROFILE", r"C:\Users\me"),
                ("BACKSLASH", backslash),
                ("SLASH", r"C:\Users\me/.config/agent"),
                ("JUST_HOME", r"C:\Users\me"),
                ("OTHER_USER", r"~someone\dir"),
            ])
        );
    }

    #[test]
    fn agent_env_leaves_tildes_alone_without_home() {
        let merged = merge_agent_env(BTreeMap::new(), &vars(&[("DIR", "~/data")]));
        assert_eq!(merged, env_map(&[("DIR", "~/data")]));
    }

    #[tokio::test]
    async fn steer_into_running_turn_times_out_and_closes_reply_when_actor_stalls() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir failed: {err}"),
        };
        let db = match CoreDb::open(dir.path()).await {
            Ok(db) => db,
            Err(err) => panic!("CoreDb::open failed: {err}"),
        };
        let store = CoreStore::new(db);
        let env_resolver = EnvResolver::new(dir.path().to_path_buf(), Vec::new());
        let manager = AgentManager::new(store, env_resolver, None);

        let (tx, mut rx) = mpsc::channel::<SessionCommand>(4);
        let message = NewQueuedMessage {
            text: "steered follow-up".to_string(),
            attachments: Vec::new(),
            message_id: None,
            model: None,
            config_values: Vec::new(),
            provider_text: None,
            context_json: None,
            provider_agent_id: None,
        };

        let result = manager
            .steer_into_running_turn("thread-1", "turn-1", tx, message, Duration::from_millis(50))
            .await;
        match result {
            Ok(SteerAttempt::Rejected(returned)) => {
                assert_eq!(returned.text, "steered follow-up");
            }
            Ok(SteerAttempt::Delivered(_)) => panic!("expected stalled actor steer to reject"),
            Err(err) => panic!("unexpected error from steer_into_running_turn: {err}"),
        }

        match rx.try_recv() {
            Ok(SessionCommand::MidTurnInput { reply, .. }) => {
                assert!(
                    reply.is_closed(),
                    "timed-out steer must close reply channel so a slow actor discards it"
                );
            }
            Ok(_) => panic!("expected MidTurnInput command in actor queue"),
            Err(err) => panic!("expected queued MidTurnInput command: {err}"),
        }
    }
}
