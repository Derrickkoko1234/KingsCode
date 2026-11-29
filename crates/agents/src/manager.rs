//! Agent manager routing thread turns, approvals, interrupts, and shutdown
//! across active Session Actors, plus agent probing and sign-in.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use kingscode_core::queue::NewQueuedMessage;
use kingscode_core::{ApprovalResolution, CoreError, CoreStore};
use kingscode_env::EnvResolver;
use kingscode_protocol::{
    AcpAgentConfig, AgentConfigValue, AgentInstall, AgentLogin, AgentProbe, ApprovalDecision,
    AttachmentRef, DurableEvent, ProviderKind, Thread, ThreadStatus, Turn, TurnFollowUpResult,
};
use parking_lot::Mutex;
use tokio::sync::{RwLock, mpsc, oneshot, watch};
use tracing::warn;
use uuid::Uuid;

use crate::acp::{
    AcpLaunchConfig, SessionCommand, TurnEndedHook, TurnOutcome, spawn_acp_session_actor,
};
use crate::claude::{
    ClaudeLaunchConfig, logout_claude_until_cancelled, probe_claude_until_cancelled,
    run_claude_json_until_cancelled, spawn_claude_session_actor,
};
use crate::install::{InstallEffects, InstallManager};
use crate::login::{LoginLaunch, LoginManager};
use crate::probe::{
    ProbeCache, logout_until_cancelled, probe_until_cancelled, prompt_once_until_cancelled,
};
use crate::text_generation::{
    CommitMessage, CommitStyle, commit_message_from_json, commit_message_from_text,
    commit_message_schema,
};
use crate::{AgentError, TurnCheckpointHook, record_pre_checkpoint};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// A live Session Actor and what it supports.
#[derive(Clone)]
struct SessionHandle {
    tx: mpsc::Sender<SessionCommand>,
    /// True for native Claude Code, which accepts user input while a turn runs.
    supports_mid_turn_input: bool,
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
    /// Threads with a rollback in progress; no turn may start on them meanwhile.
    rolling_back_threads: Arc<Mutex<HashSet<String>>>,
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

/// An empty working directory for a probe or sign-out, removed on drop.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn create() -> Result<Self, AgentError> {
        let path = std::env::temp_dir().join(format!("kingscode-probe-{}", Uuid::new_v4()));
        match std::fs::create_dir(&path) {
            Ok(()) => Ok(Self(path)),
            Err(err) => Err(AgentError::InvalidState(format!(
                "failed to create a temporary directory: {err}"
            ))),
        }
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_dir_all(&self.0) {
            warn!(error = %err, "failed to remove probe directory");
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
            rolling_back_threads: Arc::new(Mutex::new(HashSet::new())),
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

    /// Registers an explicit command/args override for a `provider_agent_id` (useful for
    /// deterministic integration tests and custom binaries).
    pub fn set_agent_override(&self, agent_id: &str, command: String, args: Vec<String>) {
        let mut guard = self.agent_overrides.lock();
        guard.insert(agent_id.to_string(), (command, args));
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

    fn is_rolling_back(&self, thread_id: &str) -> bool {
        self.rolling_back_threads.lock().contains(thread_id)
    }

    /// Returns the count of currently running turns across all threads.
    pub fn active_turn_count(&self) -> usize {
        self.active_turns.load(Ordering::SeqCst)
    }

    async fn resolve_acp_agent(&self, agent_id: &str) -> Result<AcpAgentConfig, AgentError> {
        let settings = match self.store.get_settings().await {
            Ok(s) => s,
            Err(err) => return Err(AgentError::Core(err)),
        };

        let override_opt = self.agent_overrides.lock().get(agent_id).cloned();
        if let Some((command, args)) = override_opt {
            // An override replaces only the command; the configured adapter still applies.
            let provider = match settings
                .acp_agents
                .iter()
                .find(|agent| agent.id == agent_id)
            {
                Some(agent) => agent.provider,
                None if agent_id == "claude-code" => ProviderKind::ClaudeCode,
                None => ProviderKind::Acp,
            };
            return Ok(AcpAgentConfig {
                id: agent_id.to_string(),
                display_name: agent_id.to_string(),
                command,
                args,
                default_model: None,
                enabled: true,
                provider,
            });
        }

        let found: Option<AcpAgentConfig> = settings
            .acp_agents
            .into_iter()
            .find(|agent| agent.id == agent_id);
        match found {
            Some(agent) => {
                if !agent.enabled {
                    return Err(AgentError::InvalidState(format!(
                        "ACP agent '{agent_id}' is disabled in settings"
                    )));
                }
                Ok(agent)
            }
            None => Err(AgentError::InvalidState(format!(
                "unknown ACP agent '{agent_id}'"
            ))),
        }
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

        let _running = self.short_sessions.read().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(AgentError::ShuttingDown);
        }
        let scratch = match ScratchDir::create() {
            Ok(dir) => dir,
            Err(err) => return Err(err),
        };
        let generation = self.probe_cache.generation(agent_id);
        let env = self.env_resolver.current_env();
        let cancel = self.cancel_short_sessions.subscribe();
        let probe = match agent.provider {
            ProviderKind::ClaudeCode => {
                probe_claude_until_cancelled(&agent, &env, &self.store, &scratch.0, cancel).await
            }
            ProviderKind::Acp => {
                probe_until_cancelled(&agent, &env, &self.store, &scratch.0, cancel).await
            }
        };
        if probe.error.is_none() {
            self.probe_cache.store_if_current(generation, &probe);
        }
        Ok(probe)
    }

    /// Asks `agent_id` (with `model`, when it offers it) for the commit message `prompt` requests
    /// (see [`commit_message_prompt`](crate::text_generation::commit_message_prompt)), the way
    /// T3 Code's text generation does, and cleans the reply up for `style`. The provider runs
    /// in `cwd` without tools, so it can only answer from what the prompt gives it.
    ///
    /// # Errors
    /// Fails for an unknown or disabled agent, during shutdown, or with
    /// [`AgentError::TextGeneration`] when the provider fails or its reply is unusable.
    pub async fn generate_commit_message(
        &self,
        agent_id: &str,
        model: Option<&str>,
        cwd: &std::path::Path,
        prompt: &str,
        style: &CommitStyle,
    ) -> Result<CommitMessage, AgentError> {
        let agent = match self.resolve_acp_agent(agent_id).await {
            Ok(agent) => agent,
            Err(err) => return Err(err),
        };
        let _running = self.short_sessions.read().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(AgentError::ShuttingDown);
        }
        let env = self.env_resolver.current_env();
        let cancel = self.cancel_short_sessions.subscribe();
        let generated = match agent.provider {
            ProviderKind::ClaudeCode => {
                let schema = commit_message_schema();
                match run_claude_json_until_cancelled(
                    &agent, &env, cwd, model, prompt, &schema, cancel,
                )
                .await
                {
                    Ok(reply) => commit_message_from_json(&reply, style),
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
                    prompt,
                    cancel,
                )
                .await
                {
                    Ok(reply) => commit_message_from_text(&reply, style),
                    Err(err) => Err(err),
                }
            }
        };
        match generated {
            Ok(message) => Ok(message),
            Err(detail) => Err(AgentError::TextGeneration(format!(
                "{} couldn't write a commit message: {detail}",
                agent.display_name
            ))),
        }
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
        let launch = LoginLaunch {
            agent_id: agent_id.to_string(),
            method,
            env: self.env_resolver.current_env(),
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
            let scratch = match ScratchDir::create() {
                Ok(dir) => dir,
                Err(err) => return Err(err),
            };
            let env = self.env_resolver.current_env();
            let cancel = self.cancel_short_sessions.subscribe();
            let outcome = match agent.provider {
                ProviderKind::ClaudeCode => {
                    logout_claude_until_cancelled(&agent, &env, &scratch.0, cancel).await
                }
                ProviderKind::Acp => {
                    logout_until_cancelled(&agent, &env, &self.store, &scratch.0, cancel).await
                }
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
        let sharing_ids = settings
            .acp_agents
            .iter()
            .filter(|other| other.command.trim() == agent.command.trim())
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
        if thread.workspace_mode == kingscode_protocol::WorkspaceMode::Local {
            match self
                .store
                .has_other_active_local_thread(&thread.project_id, thread_id)
                .await
            {
                Ok(Some(other_id)) => return Err(AgentError::LocalWorkspaceBusy(other_id)),
                Ok(None) => {}
                Err(err) => return Err(AgentError::Core(err)),
            }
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

        let resolved_attachments = match self.resolve_attachments(thread_id, attachments).await {
            Ok(list) => list,
            Err(err) => return Err(err),
        };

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
        let is_claude = thread.provider == ProviderKind::ClaudeCode
            || agent.provider == ProviderKind::ClaudeCode;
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

        let existing = self.sessions.lock().get(thread_id).cloned();
        let mut cmd_opt = Some(SessionCommand::SendPrompt {
            turn_id: turn.id.clone(),
            text: prompt_text,
            attachments: resolved_attachments,
            model,
            config_values,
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

        let turn_ended_tx = self.turn_ended_tx.clone();
        let turn_ended_hook: TurnEndedHook = Arc::new(move |ended_thread_id, outcome| {
            // Fails only once the manager is gone, when there is no queue to drain.
            let _ = turn_ended_tx.send((ended_thread_id, outcome));
        });
        let checkpoint_hook = self.checkpoint_hook.get().cloned();
        let handle = if is_claude {
            let tx = spawn_claude_session_actor(
                ClaudeLaunchConfig {
                    thread_id: thread_id.to_string(),
                    provider_agent_id: thread.provider_agent_id,
                    existing_session_id: thread.provider_session_id,
                    fork_session,
                    model: thread.model,
                    effort: None,
                    cwd,
                    command: agent.command,
                    extra_args: agent.args,
                    env: self.env_resolver.current_env(),
                    trust_claude_settings: project.trust_claude_settings,
                },
                self.store.clone(),
                Arc::clone(&self.active_turns),
                self.active_turns_hook.clone(),
                Some(turn_ended_hook),
                checkpoint_hook,
            );
            SessionHandle {
                tx,
                supports_mid_turn_input: true,
            }
        } else {
            let tx = spawn_acp_session_actor(
                AcpLaunchConfig {
                    thread_id: thread_id.to_string(),
                    provider_agent_id: thread.provider_agent_id,
                    existing_session_id: thread.provider_session_id,
                    cwd,
                    command: agent.command,
                    args: agent.args,
                    env: self.env_resolver.current_env(),
                },
                self.store.clone(),
                Arc::clone(&self.active_turns),
                self.active_turns_hook.clone(),
                Some(turn_ended_hook),
                checkpoint_hook,
            );
            SessionHandle {
                tx,
                supports_mid_turn_input: false,
            }
        };
        let tx = handle.tx.clone();
        {
            let mut guard = self.sessions.lock();
            guard.insert(thread_id.to_string(), handle);
        }

        let Some(cmd_to_send) = cmd_opt else {
            return Err(AgentError::ActorUnavailable);
        };
        if tx.send(cmd_to_send).await.is_err() {
            return Err(AgentError::ActorUnavailable);
        }

        Ok(turn)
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
        if !is_thread_busy(&thread) {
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
        if thread.status == ThreadStatus::Running
            && let Some(handle) = live.filter(|handle| handle.supports_mid_turn_input)
            && let Some(turn_id) = thread.latest_turn_id.clone()
        {
            match self
                .steer_into_running_turn(thread_id, &turn_id, handle.tx, message)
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
        if tx.send(command).await.is_err() {
            return Ok(SteerAttempt::Rejected(message));
        }
        match reply_rx.await {
            Ok(true) => {}
            Ok(false) | Err(_) => return Ok(SteerAttempt::Rejected(message)),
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
            self.interrupt_to_start(thread_id, &queued.id).await;
            return Ok(TurnFollowUpResult {
                turn: None,
                queued: Some(queued),
            });
        }

        let turn = match self
            .send_turn(
                thread_id,
                queued.text.clone(),
                queued.attachments.clone(),
                queued.model.clone(),
                queued.config_values.clone(),
                queued.message_id.clone(),
                queued.provider_text.clone(),
                queued.context_json.clone(),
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
            .send_turn(
                thread_id,
                message.text,
                message.attachments,
                message.model,
                message.config_values,
                message.message_id,
                message.provider_text,
                message.context_json,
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
        Ok(handle.tx.send(SessionCommand::Interrupt).await.is_ok())
    }

    /// Stops the thread's live session (if any) and waits, bounded, for its process to exit,
    /// so the next turn starts a fresh process (after a rollback, or to fork the session).
    pub async fn evict_session(&self, thread_id: &str) {
        let handle_opt = self.sessions.lock().remove(thread_id);
        let Some(handle) = handle_opt else {
            return;
        };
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

/// The id to store a user message under: the client's own id when it sent a usable one, so the
/// client can match the stored message to the copy it already shows, or a new one otherwise.
fn user_message_id(client_message_id: Option<String>) -> String {
    match client_message_id {
        Some(id) if !id.trim().is_empty() && id.len() <= 128 => id,
        _ => Uuid::new_v4().to_string(),
    }
}
