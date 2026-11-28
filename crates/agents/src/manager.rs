//! Agent manager routing thread turns, approvals, interrupts, and shutdown
//! across active Session Actors, plus agent probing and sign-in.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use kingscode_core::{ApprovalResolution, CoreError, CoreStore};
use kingscode_env::EnvResolver;
use kingscode_protocol::{
    AcpAgentConfig, AgentConfigValue, AgentInstall, AgentLogin, AgentProbe, ApprovalDecision,
    AttachmentRef, DurableEvent, ThreadStatus, Turn,
};
use parking_lot::Mutex;
use tokio::sync::{RwLock, mpsc, oneshot, watch};
use tracing::warn;
use uuid::Uuid;

use crate::AgentError;
use crate::acp::{AcpLaunchConfig, SessionCommand, spawn_acp_session_actor};
use crate::install::{InstallEffects, InstallManager};
use crate::login::{LoginLaunch, LoginManager};
use crate::probe::{ProbeCache, logout_until_cancelled, probe_until_cancelled};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Coordinates per-thread agent Session Actors, approvals, and bounded shutdown.
pub struct AgentManager {
    store: CoreStore,
    env_resolver: Arc<EnvResolver>,
    sessions: Mutex<HashMap<String, mpsc::Sender<SessionCommand>>>,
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
        Arc::new(Self {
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
        })
    }

    /// Registers an explicit command/args override for a `provider_agent_id` (useful for
    /// deterministic integration tests and custom binaries).
    pub fn set_agent_override(&self, agent_id: &str, command: String, args: Vec<String>) {
        let mut guard = self.agent_overrides.lock();
        guard.insert(agent_id.to_string(), (command, args));
    }

    /// Returns the count of currently running turns across all threads.
    pub fn active_turn_count(&self) -> usize {
        self.active_turns.load(Ordering::SeqCst)
    }

    async fn resolve_acp_agent(&self, agent_id: &str) -> Result<AcpAgentConfig, AgentError> {
        if let Some((command, args)) = self.agent_overrides.lock().get(agent_id).cloned() {
            return Ok(AcpAgentConfig {
                id: agent_id.to_string(),
                display_name: agent_id.to_string(),
                command,
                args,
                default_model: None,
                enabled: true,
            });
        }

        let settings = match self.store.get_settings().await {
            Ok(s) => s,
            Err(err) => return Err(AgentError::Core(err)),
        };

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
        let probe = probe_until_cancelled(
            &agent,
            &self.env_resolver.current_env(),
            &self.store,
            &scratch.0,
            self.cancel_short_sessions.subscribe(),
        )
        .await;
        if probe.error.is_none() {
            self.probe_cache.store_if_current(generation, &probe);
        }
        Ok(probe)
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
            let outcome = logout_until_cancelled(
                &agent,
                &self.env_resolver.current_env(),
                &self.store,
                &scratch.0,
                self.cancel_short_sessions.subscribe(),
            )
            .await;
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
    pub async fn send_turn(
        &self,
        thread_id: &str,
        text: String,
        attachments: Vec<AttachmentRef>,
        model: Option<String>,
        config_values: Vec<AgentConfigValue>,
        message_id: Option<String>,
    ) -> Result<Turn, AgentError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(AgentError::ShuttingDown);
        }

        let thread = match self.store.get_thread(thread_id).await {
            Ok(t) => t,
            Err(err) => return Err(AgentError::Core(err)),
        };
        if thread.status == ThreadStatus::Running || thread.status == ThreadStatus::WaitingApproval
        {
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
                },
            )
            .await
        {
            return Err(AgentError::Core(err));
        }

        let existing_tx = self.sessions.lock().get(thread_id).cloned();
        let mut cmd_opt = Some(SessionCommand::SendPrompt {
            turn_id: turn.id.clone(),
            text,
            attachments: resolved_attachments,
            model,
            config_values,
        });

        if let Some(tx) = existing_tx
            && let Some(cmd) = cmd_opt.take()
        {
            match tx.send(cmd).await {
                Ok(()) => return Ok(turn),
                Err(send_err) => {
                    cmd_opt = Some(send_err.0);
                }
            }
        }

        let launch_cfg = AcpLaunchConfig {
            thread_id: thread_id.to_string(),
            provider_agent_id: thread.provider_agent_id,
            existing_session_id: thread.provider_session_id,
            cwd,
            command: agent.command,
            args: agent.args,
            env: self.env_resolver.current_env(),
        };

        let tx = spawn_acp_session_actor(
            launch_cfg,
            self.store.clone(),
            Arc::clone(&self.active_turns),
            self.active_turns_hook.clone(),
        );
        {
            let mut guard = self.sessions.lock();
            guard.insert(thread_id.to_string(), tx.clone());
        }

        let Some(cmd_to_send) = cmd_opt else {
            return Err(AgentError::ActorUnavailable);
        };
        if tx.send(cmd_to_send).await.is_err() {
            return Err(AgentError::ActorUnavailable);
        }

        Ok(turn)
    }

    /// Requests interruption of the active turn on `thread_id`.
    pub async fn interrupt_turn(&self, thread_id: &str) -> Result<bool, AgentError> {
        let tx_opt = self.sessions.lock().get(thread_id).cloned();
        let Some(tx) = tx_opt else {
            return Ok(false);
        };
        Ok(tx.send(SessionCommand::Interrupt).await.is_ok())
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

        let tx_opt = self
            .sessions
            .lock()
            .get(&resolution.approval.thread_id)
            .cloned();
        if let Some(tx) = tx_opt {
            let _ = tx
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
            guard.drain().map(|(_, tx)| tx).collect()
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

/// The id to store a user message under: the client's own id when it sent a usable one, so the
/// client can match the stored message to the copy it already shows, or a new one otherwise.
fn user_message_id(client_message_id: Option<String>) -> String {
    match client_message_id {
        Some(id) if !id.trim().is_empty() && id.len() <= 128 => id,
        _ => Uuid::new_v4().to_string(),
    }
}
