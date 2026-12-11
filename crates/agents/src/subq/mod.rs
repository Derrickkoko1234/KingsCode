//! Native SubQ provider. The daemon calls SubQ's OpenAI-compatible Chat Completions API
//! itself and runs the agent loop: it streams the model's reasoning and text, executes the
//! tools it calls (read, search, edit, run commands) in the thread's folder with KingsCode's
//! approvals, and feeds the results back until the model finishes. No CLI or ACP adapter runs.
//!
//! Each thread's conversation is kept in memory by its Session Actor and saved after every turn
//! to `<data dir>/subq-sessions/<session id>.json`, so a thread picks up where it left off
//! after the daemon restarts.

mod api;
mod tools;
mod usage_log;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine;
use kingscode_core::CoreStore;
use kingscode_core::rules::{RuleVerdict, permission_subject, rule_candidate};
use kingscode_protocol::{
    AcpAgentConfig, AgentAuthState, AgentConfigChoice, AgentConfigOption, AgentConfigValue,
    AgentProbe, ApprovalDecision, ApprovalStatus, AttachmentRef, DurableEvent, EphemeralDelta,
    InteractionMode, ProviderRetryStatus, ThreadStatus, TurnStatus,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::warn;
use uuid::Uuid;

use crate::acp::{SessionCommand, TurnEndedHook, TurnOutcome, now_epoch_ms};
use crate::mcp_access::McpSessionProvider;
use crate::native_mcp::KingsCodeTools;
use crate::probe::wait_for_cancel;
use crate::{TurnCheckpointHook, record_post_checkpoint};

/// Model rounds (one request plus the tools it calls) allowed in a single turn.
const MAX_ROUNDS: usize = 400;
/// Output budget per request. Savant's reasoning counts against it.
const MAX_OUTPUT_TOKENS: u32 = 32_000;
/// Attempts per request for rate limits, server errors and dropped connections.
const MAX_ATTEMPTS: u32 = 4;
const MAX_RETRY_DELAY_SECS: u64 = 30;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(4);
const MAX_INLINE_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_RETAINED_INLINE_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const INLINE_IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
/// Project instruction files read into the system prompt, first found wins.
const INSTRUCTION_FILES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
const MAX_INSTRUCTIONS_BYTES: u64 = 64 * 1024;

/// Configuration for a thread's SubQ Session Actor.
#[derive(Debug, Clone)]
pub struct SubqLaunchConfig {
    pub thread_id: String,
    pub provider_agent_id: String,
    /// Session to continue, if the thread already has one.
    pub existing_session_id: Option<String>,
    pub cwd: PathBuf,
    /// Other folders the thread may read without asking (a project's tracked folders).
    pub extra_roots: Vec<PathBuf>,
    /// Environment for commands; also where `SUBQ_API_KEY` and `SUBQ_BASE_URL` are read.
    pub env: BTreeMap<String, String>,
    /// Where conversations are saved between daemon runs.
    pub sessions_dir: PathBuf,
    /// Where the usage ledger the Usage page scans is written.
    pub usage_dir: PathBuf,
}

/// What every part of a session shares.
struct Shared {
    config: SubqLaunchConfig,
    store: CoreStore,
    active_turns: Arc<AtomicUsize>,
    active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    turn_ended_hook: Option<TurnEndedHook>,
    checkpoint_hook: Option<Arc<dyn TurnCheckpointHook>>,
    /// Tool calls waiting on the user, by approval id.
    approvals: Mutex<HashMap<String, oneshot::Sender<ApprovalDecision>>>,
    /// Grants the session KingsCode's own tools (subagent delegation, messaging the user, ...).
    mcp_provider: Option<Arc<dyn McpSessionProvider>>,
    /// KingsCode's MCP tools, connected by the first turn that needs them. Their token is
    /// revoked when the session (and so this) is dropped.
    kingscode_tools: tokio::sync::Mutex<Option<Arc<KingsCodeTools>>>,
}

impl Shared {
    fn thread_id(&self) -> &str {
        &self.config.thread_id
    }

    async fn append_event(&self, turn_id: Option<&str>, event: DurableEvent) {
        if let Err(err) = self
            .store
            .append_durable_event(self.thread_id(), turn_id, event)
            .await
        {
            warn!(thread_id = %self.thread_id(), error = %err, "failed to append durable event");
        }
    }

    fn publish(&self, delta: EphemeralDelta) {
        self.store.publish_ephemeral_delta(self.thread_id(), delta);
    }

    fn change_active_turns(&self, increment: bool) {
        let next = if increment {
            self.active_turns.fetch_add(1, Ordering::SeqCst) + 1
        } else {
            self.active_turns
                .fetch_sub(1, Ordering::SeqCst)
                .saturating_sub(1)
        };
        if let Some(ref hook) = self.active_turns_hook {
            hook(next);
        }
    }

    /// KingsCode's MCP tools, connecting them if the session doesn't have them yet. A failed
    /// attempt is retried by the next turn; the turn runs without them meanwhile.
    async fn kingscode_tools(&self) -> Option<Arc<KingsCodeTools>> {
        let mut connected = self.kingscode_tools.lock().await;
        if connected.is_none()
            && let Some(provider) = self.mcp_provider.as_ref()
        {
            *connected = KingsCodeTools::connect(
                provider,
                &self.config.thread_id,
                &self.config.provider_agent_id,
            )
            .await;
        }
        connected.clone()
    }

    async fn set_thread_status(&self, status: ThreadStatus, message: Option<String>) {
        let _ = self
            .store
            .update_thread_status(self.thread_id(), status, message)
            .await;
    }
}

/// Spawns a SubQ Session Actor for a thread.
pub fn spawn_subq_session_actor(
    config: SubqLaunchConfig,
    store: CoreStore,
    active_turns: Arc<AtomicUsize>,
    active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    turn_ended_hook: Option<TurnEndedHook>,
    checkpoint_hook: Option<Arc<dyn TurnCheckpointHook>>,
    mcp_provider: Option<Arc<dyn McpSessionProvider>>,
) -> mpsc::Sender<SessionCommand> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<SessionCommand>(64);
    let session_id = config.existing_session_id.clone();
    let shared = Arc::new(Shared {
        config,
        store,
        active_turns,
        active_turns_hook,
        turn_ended_hook,
        checkpoint_hook,
        approvals: Mutex::new(HashMap::new()),
        mcp_provider,
        kingscode_tools: tokio::sync::Mutex::new(None),
    });
    tokio::spawn(async move {
        let actor = SubqActor {
            shared,
            client: None,
            session_id,
            history: Vec::new(),
            history_loaded: false,
            running: None,
        };
        actor.run(cmd_rx).await;
    });
    cmd_tx
}

/// A turn whose agent loop is running on its own task.
struct RunningTurn {
    turn_id: String,
    cancel: CancellationToken,
    /// Why the turn is being stopped, recorded in its `TurnInterrupted`.
    stop_reason: Arc<Mutex<Option<String>>>,
    /// Set once the task has recorded how the turn ended.
    finished: Arc<AtomicBool>,
    join: JoinHandle<Vec<Value>>,
}

/// What woke the actor up.
enum Next {
    Joined(Result<Vec<Value>, tokio::task::JoinError>),
    Command(Option<SessionCommand>),
}

struct SubqActor {
    shared: Arc<Shared>,
    client: Option<reqwest::Client>,
    session_id: Option<String>,
    /// The conversation so far as Chat Completions messages, without the system prompt.
    history: Vec<Value>,
    history_loaded: bool,
    running: Option<RunningTurn>,
}

impl SubqActor {
    async fn run(mut self, mut cmd_rx: mpsc::Receiver<SessionCommand>) {
        loop {
            let next = match self.running.as_mut() {
                Some(running) => {
                    tokio::select! {
                        joined = &mut running.join => Next::Joined(joined),
                        cmd = cmd_rx.recv() => Next::Command(cmd),
                    }
                }
                None => Next::Command(cmd_rx.recv().await),
            };
            let next = match next {
                Next::Joined(joined) => {
                    self.on_turn_joined(joined).await;
                    continue;
                }
                Next::Command(cmd) => cmd,
            };
            let Some(cmd) = next else {
                self.shutdown_session().await;
                return;
            };
            if let Some(reply) = self.handle_command(cmd).await {
                let _ = reply.send(());
                return;
            }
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
                self.start_turn(TurnRequest {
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
            SessionCommand::MidTurnInput { reply, .. } => {
                // The manager queues the message and interrupts instead.
                let _ = reply.send(false);
                None
            }
            SessionCommand::Interrupt => {
                if let Some(running) = self.running.as_ref() {
                    *running.stop_reason.lock() = Some("cancelled".to_string());
                    running.cancel.cancel();
                }
                None
            }
            SessionCommand::RespondPermission {
                approval_id,
                decision,
            } => {
                let waiting = self.shared.approvals.lock().remove(&approval_id);
                if let Some(tx) = waiting {
                    let _ = tx.send(decision);
                }
                None
            }
            // SubQ turns never ask for form input.
            SessionCommand::RespondUserInput { .. } => None,
            SessionCommand::RespondSecret { reply, .. } => {
                let _ = reply.send(Err(crate::acp::SecretReplyError::NotFound));
                None
            }
            SessionCommand::Shutdown { reply } => {
                self.shutdown_session().await;
                Some(reply)
            }
            SessionCommand::ReportIdleState { reply } => {
                let _ = reply.send(crate::acp::SessionIdleState {
                    busy: self.running.is_some() || !self.shared.approvals.lock().is_empty(),
                    // No subprocess: the conversation lives in this actor.
                    has_process: true,
                    can_resume: true,
                });
                None
            }
        }
    }

    async fn shutdown_session(&mut self) {
        self.stop_running_turn("shutdown").await;
        if let Err(err) = self
            .shared
            .store
            .close_open_tool_calls(self.shared.thread_id(), "interrupted")
            .await
        {
            warn!(
                thread_id = %self.shared.thread_id(),
                error = %err,
                "failed to close open tool calls on SubQ session shutdown"
            );
        }
    }

    /// Stops the running turn (recording it as interrupted) and waits briefly for it to end.
    async fn stop_running_turn(&mut self, reason: &str) {
        let Some(mut running) = self.running.take() else {
            return;
        };
        *running.stop_reason.lock() = Some(reason.to_string());
        running.cancel.cancel();
        match tokio::time::timeout(SHUTDOWN_WAIT, &mut running.join).await {
            Ok(joined) => {
                self.running = Some(running);
                self.on_turn_joined(joined).await;
            }
            Err(_) => {
                warn!(thread_id = %self.shared.thread_id(), "SubQ turn did not stop in time");
                running.join.abort();
            }
        }
    }

    async fn on_turn_joined(&mut self, joined: Result<Vec<Value>, tokio::task::JoinError>) {
        let Some(running) = self.running.take() else {
            return;
        };
        match joined {
            Ok(mut history) => {
                // Keep the most recent turn's inline images in live memory (within budget) for
                // follow-up turns while stripping older turns so memory stays bounded.
                strip_older_inline_images(&mut history, 1, MAX_RETAINED_INLINE_IMAGE_BYTES);
                self.history = history;
                self.save_history().await;
            }
            Err(err) => {
                warn!(thread_id = %self.shared.thread_id(), error = %err, "SubQ turn task ended abnormally");
                if !running.finished.load(Ordering::SeqCst) {
                    let mut recorder = TurnRecorder::new(
                        Arc::clone(&self.shared),
                        running.turn_id,
                        match &self.session_id {
                            Some(id) => id.clone(),
                            None => String::new(),
                        },
                        None,
                        false,
                        running.finished,
                    );
                    recorder
                        .finish(TurnEnd::Failed {
                            message: "The SubQ turn stopped unexpectedly.".to_string(),
                            auth_required: false,
                        })
                        .await;
                }
            }
        }
    }

    fn session_file(&self, session_id: &str) -> PathBuf {
        let safe: String = session_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        self.shared.config.sessions_dir.join(format!("{safe}.json"))
    }

    /// Loads the saved conversation once, the first time a turn needs it.
    async fn ensure_history(&mut self) {
        if self.history_loaded {
            return;
        }
        self.history_loaded = true;
        let Some(session_id) = self.session_id.clone() else {
            return;
        };
        let path = self.session_file(&session_id);
        match tokio::fs::read(&path).await {
            Ok(bytes) => match serde_json::from_slice::<Vec<Value>>(&bytes) {
                Ok(messages) => self.history = messages,
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "ignoring unreadable SubQ session");
                }
            },
            // A session started by another agent (before a hand-off) has no file.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => warn!(path = %path.display(), error = %err, "failed to read SubQ session"),
        }
    }

    async fn ensure_session_id(&mut self) {
        if self.session_id.is_some() {
            return;
        }
        let session_id = format!("subq-{}", Uuid::new_v4());
        if let Err(err) = self
            .shared
            .store
            .update_thread_provider_session_id(self.shared.thread_id(), &session_id)
            .await
        {
            warn!(error = %err, "failed to store SubQ session id");
        }
        self.session_id = Some(session_id);
    }

    async fn save_history(&self) {
        let Some(session_id) = self.session_id.as_deref() else {
            return;
        };
        let path = self.session_file(session_id);
        let bytes = match encode_sanitized_history(&self.history) {
            Ok(bytes) => bytes,
            Err(err) => {
                warn!(error = %err, "failed to encode SubQ session");
                return;
            }
        };
        if let Err(err) = tokio::fs::create_dir_all(&self.shared.config.sessions_dir).await {
            warn!(error = %err, "failed to create the SubQ sessions folder");
            return;
        }
        let partial = path.with_extension("json.partial");
        let written = match tokio::fs::write(&partial, bytes).await {
            Ok(()) => tokio::fs::rename(&partial, &path).await,
            Err(err) => Err(err),
        };
        if let Err(err) = written {
            warn!(path = %path.display(), error = %err, "failed to save SubQ session");
        }
    }

    fn http_client(&mut self) -> Result<reqwest::Client, String> {
        if let Some(client) = self.client.as_ref() {
            return Ok(client.clone());
        }
        match api::http_client() {
            Ok(client) => {
                self.client = Some(client.clone());
                Ok(client)
            }
            Err(err) => Err(err),
        }
    }

    async fn start_turn(&mut self, request: TurnRequest) {
        self.shared.change_active_turns(true);
        let plan_mode = request.interaction_mode == InteractionMode::Plan;
        let finished = Arc::new(AtomicBool::new(false));
        let mut recorder = TurnRecorder::new(
            Arc::clone(&self.shared),
            request.turn_id.clone(),
            match &self.session_id {
                Some(id) => id.clone(),
                None => String::new(),
            },
            request.pre_commit_sha.clone(),
            plan_mode,
            Arc::clone(&finished),
        );
        if self.running.is_some() {
            recorder
                .finish(TurnEnd::Failed {
                    message: "SubQ is still working on the previous message.".to_string(),
                    auth_required: false,
                })
                .await;
            return;
        }
        let endpoint = match api::Endpoint::from_env(&self.shared.config.env) {
            Ok(endpoint) => endpoint,
            Err(message) => {
                recorder
                    .finish(TurnEnd::Failed {
                        message,
                        auth_required: true,
                    })
                    .await;
                return;
            }
        };
        let client = match self.http_client() {
            Ok(client) => client,
            Err(message) => {
                recorder
                    .finish(TurnEnd::Failed {
                        message,
                        auth_required: false,
                    })
                    .await;
                return;
            }
        };
        self.ensure_history().await;
        self.ensure_session_id().await;
        // The recorder keys ledger entries by session, which may only exist after the line above.
        recorder.session_id = match &self.session_id {
            Some(id) => id.clone(),
            None => String::new(),
        };

        let user_message = user_message(&request.text, &request.attachments).await;
        let cancel = CancellationToken::new();
        let stop_reason = Arc::new(Mutex::new(None));
        let config = &self.shared.config;
        let runner = TurnRunner {
            recorder,
            client,
            endpoint,
            tool_ctx: tools::ToolContext {
                cwd: config.cwd.clone(),
                extra_roots: config.extra_roots.clone(),
                env: config.env.clone(),
            },
            kingscode_tools: None,
            model: api::chat_model(request.model.as_deref()),
            effort: api::reasoning_effort(&request.config_values),
            cancel: cancel.clone(),
            stop_reason: Arc::clone(&stop_reason),
        };
        let history = std::mem::take(&mut self.history);
        let join = tokio::spawn(runner.run(history, user_message));
        self.running = Some(RunningTurn {
            turn_id: request.turn_id,
            cancel,
            stop_reason,
            finished,
            join,
        });
    }
}

struct TurnRequest {
    turn_id: String,
    text: String,
    attachments: Vec<AttachmentRef>,
    model: Option<String>,
    config_values: Vec<AgentConfigValue>,
    interaction_mode: InteractionMode,
    pre_commit_sha: Option<String>,
}

/// How a turn ended.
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
}

/// Records a turn's output (streamed text and reasoning) and how it ended.
struct TurnRecorder {
    shared: Arc<Shared>,
    turn_id: String,
    /// SubQ session the turn's requests belong to; keys its usage ledger entries.
    session_id: String,
    pre_commit_sha: Option<String>,
    plan_mode: bool,
    finished: Arc<AtomicBool>,
    content_index: u32,
    message_id: String,
    message_buf: String,
    message_offset: u64,
    thinking_id: String,
    thinking_buf: String,
    thinking_offset: u64,
    /// The latest non-empty assistant message, the plan when plan mode ends without one.
    last_message: Option<String>,
    proposed_plan: bool,
    context_used: Option<i64>,
    cost_usd: f64,
    /// The retry being waited on or attempted: `(message, attempt)`.
    retry: Option<(String, u32)>,
}

impl TurnRecorder {
    fn new(
        shared: Arc<Shared>,
        turn_id: String,
        session_id: String,
        pre_commit_sha: Option<String>,
        plan_mode: bool,
        finished: Arc<AtomicBool>,
    ) -> Self {
        Self {
            shared,
            turn_id,
            session_id,
            pre_commit_sha,
            plan_mode,
            finished,
            content_index: 0,
            message_id: Uuid::new_v4().to_string(),
            message_buf: String::new(),
            message_offset: 0,
            thinking_id: Uuid::new_v4().to_string(),
            thinking_buf: String::new(),
            thinking_offset: 0,
            last_message: None,
            proposed_plan: false,
            context_used: None,
            cost_usd: 0.0,
            retry: None,
        }
    }

    async fn append(&self, event: DurableEvent) {
        self.shared.append_event(Some(&self.turn_id), event).await;
    }

    async fn push_thinking(&mut self, text: String) {
        self.resolve_retry(ProviderRetryStatus::Completed).await;
        if !self.message_buf.is_empty() {
            self.flush_message().await;
        }
        let offset = self.thinking_offset;
        self.thinking_offset += byte_len(&text);
        self.thinking_buf.push_str(&text);
        self.shared.publish(EphemeralDelta::ThinkingDelta {
            thread_id: self.shared.thread_id().to_string(),
            turn_id: self.turn_id.clone(),
            message_id: self.thinking_id.clone(),
            content_index: self.content_index,
            offset,
            text,
        });
    }

    async fn push_text(&mut self, text: String) {
        self.resolve_retry(ProviderRetryStatus::Completed).await;
        if !self.thinking_buf.is_empty() {
            self.flush_thinking().await;
        }
        let offset = self.message_offset;
        self.message_offset += byte_len(&text);
        self.message_buf.push_str(&text);
        self.shared.publish(EphemeralDelta::TextDelta {
            thread_id: self.shared.thread_id().to_string(),
            turn_id: self.turn_id.clone(),
            message_id: self.message_id.clone(),
            content_index: self.content_index,
            offset,
            text,
        });
    }

    async fn flush_thinking(&mut self) {
        if self.thinking_buf.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.thinking_buf);
        let message_id = std::mem::replace(&mut self.thinking_id, Uuid::new_v4().to_string());
        let content_index = self.content_index;
        self.content_index += 1;
        self.thinking_offset = 0;
        self.append(DurableEvent::ThinkingCompleted {
            thread_id: self.shared.thread_id().to_string(),
            turn_id: self.turn_id.clone(),
            message_id,
            content_index,
            text,
        })
        .await;
    }

    async fn flush_message(&mut self) {
        if self.message_buf.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.message_buf);
        let message_id = std::mem::replace(&mut self.message_id, Uuid::new_v4().to_string());
        let content_index = self.content_index;
        self.content_index += 1;
        self.message_offset = 0;
        if text.trim().is_empty() {
            return;
        }
        self.last_message = Some(text.clone());
        self.append(DurableEvent::MessageCompleted {
            thread_id: self.shared.thread_id().to_string(),
            turn_id: self.turn_id.clone(),
            message_id,
            content_index,
            text,
        })
        .await;
    }

    async fn flush(&mut self) {
        self.flush_thinking().await;
        self.flush_message().await;
    }

    async fn record_usage(&mut self, usage: api::Usage, model: &str, request_id: &str) {
        let used = usage.prompt_tokens + usage.completion_tokens;
        self.context_used = i64::try_from(used).ok();
        self.cost_usd += usage.cost_usd();
        usage_log::append(
            &self.shared.config.usage_dir,
            &self.session_id,
            model,
            request_id,
            usage,
        )
        .await;
        self.append(DurableEvent::ContextUsage {
            thread_id: self.shared.thread_id().to_string(),
            turn_id: self.turn_id.clone(),
            used,
            size: api::CONTEXT_WINDOW_TOKENS,
            cost_usd: Some(self.cost_usd),
            auto_compact_threshold: None,
            breakdown: None,
        })
        .await;
    }

    async fn emit_retry(
        &self,
        status: ProviderRetryStatus,
        message: String,
        attempt: u32,
        retry_delay_ms: Option<u64>,
    ) {
        self.append(DurableEvent::ProviderRetryUpdated {
            thread_id: self.shared.thread_id().to_string(),
            turn_id: self.turn_id.clone(),
            status,
            message,
            attempt,
            max_attempts: Some(MAX_ATTEMPTS - 1),
            retry_delay_ms,
            updated_at_ms: now_epoch_ms(),
        })
        .await;
    }

    async fn resolve_retry(&mut self, status: ProviderRetryStatus) {
        if let Some((message, attempt)) = self.retry.take() {
            self.emit_retry(status, message, attempt, None).await;
        }
    }

    /// Records how the turn ended: final text, post-turn checkpoint, turn row, thread status
    /// and the closing event, then tells the manager.
    async fn finish(&mut self, end: TurnEnd) {
        let retry_status = match end {
            TurnEnd::Completed { .. } => ProviderRetryStatus::Completed,
            TurnEnd::Interrupted { .. } => ProviderRetryStatus::Interrupted,
            TurnEnd::Failed { .. } => ProviderRetryStatus::Failed,
        };
        self.resolve_retry(retry_status).await;
        self.flush().await;
        record_post_checkpoint(
            &self.shared.store,
            self.shared.checkpoint_hook.as_ref(),
            self.shared.thread_id(),
            &self.turn_id,
            self.shared.config.cwd.clone(),
            self.pre_commit_sha.take(),
        )
        .await;
        if matches!(end, TurnEnd::Completed { .. })
            && self.plan_mode
            && !self.proposed_plan
            && let Some(markdown) = self.last_message.take()
        {
            self.append(DurableEvent::ProposedPlan {
                thread_id: self.shared.thread_id().to_string(),
                turn_id: self.turn_id.clone(),
                plan_id: Uuid::new_v4().to_string(),
                markdown,
            })
            .await;
        }
        let (turn_status, thread_status, thread_message, outcome) = match &end {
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
            TurnEnd::Failed { message, .. } => (
                TurnStatus::Failed,
                ThreadStatus::Error,
                Some(message.clone()),
                TurnOutcome::Failed,
            ),
        };
        let cost = if self.cost_usd > 0.0 {
            Some(self.cost_usd)
        } else {
            None
        };
        let _ = self
            .shared
            .store
            .finish_turn(
                &self.turn_id,
                turn_status,
                self.context_used,
                i64::try_from(api::CONTEXT_WINDOW_TOKENS).ok(),
                cost,
            )
            .await;
        self.shared
            .set_thread_status(thread_status, thread_message)
            .await;
        self.shared.change_active_turns(false);
        let thread_id = self.shared.thread_id().to_string();
        let turn_id = self.turn_id.clone();
        let finished_at_ms = now_epoch_ms();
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
        };
        self.append(event).await;
        self.finished.store(true, Ordering::SeqCst);
        if let Some(ref hook) = self.shared.turn_ended_hook {
            hook(self.shared.thread_id().to_string(), outcome);
        }
    }
}

/// Why streaming a reply stopped early, with whatever arrived before it did.
enum StreamStop {
    Cancelled(Box<api::StreamedReply>),
    Failed(Box<(api::ApiError, api::StreamedReply)>),
}

/// Whether a tool call may run.
enum Approval {
    Approved,
    Denied,
    Cancelled,
}

/// Runs one turn's agent loop on its own task.
struct TurnRunner {
    recorder: TurnRecorder,
    client: reqwest::Client,
    endpoint: api::Endpoint,
    tool_ctx: tools::ToolContext,
    /// Set when the turn starts: connecting runs here, where Stop can cut it short, rather than
    /// on the actor, which must stay free to handle Stop and shutdown.
    kingscode_tools: Option<Arc<KingsCodeTools>>,
    model: String,
    effort: &'static str,
    cancel: CancellationToken,
    stop_reason: Arc<Mutex<Option<String>>>,
}

impl TurnRunner {
    fn interrupted(&self) -> TurnEnd {
        let reason = match self.stop_reason.lock().clone() {
            Some(reason) => reason,
            None => "cancelled".to_string(),
        };
        TurnEnd::Interrupted { reason }
    }

    /// Runs the turn to its end and returns the conversation including it.
    async fn run(mut self, mut history: Vec<Value>, user_message: Value) -> Vec<Value> {
        history.push(user_message);
        let shared = Arc::clone(&self.recorder.shared);
        self.kingscode_tools = tokio::select! {
            biased;
            // The first request below sees the cancellation and ends the turn.
            () = self.cancel.cancelled() => None,
            tools = shared.kingscode_tools() => tools,
        };
        let plan_mode = self.recorder.plan_mode;
        let system = system_prompt(&self.tool_ctx, plan_mode, self.kingscode_tools.is_some()).await;
        let mut tool_definitions = tools::definitions(plan_mode);
        if let (Some(kingscode), Value::Array(list)) =
            (self.kingscode_tools.as_ref(), &mut tool_definitions)
        {
            list.extend(kingscode.openai_functions(plan_mode));
        }
        let system_message = json!({ "role": "system", "content": system });
        let stream_options = json!({ "include_usage": true });
        let model = self.model.clone();
        for _ in 0..MAX_ROUNDS {
            // Serialized straight from the history: no copy of the conversation per round.
            let body = ChatRequest {
                model: &model,
                messages: ChatMessages {
                    system: &system_message,
                    history: &history,
                },
                stream: true,
                stream_options: &stream_options,
                max_tokens: MAX_OUTPUT_TOKENS,
                reasoning_effort: self.effort,
                tools: &tool_definitions,
                tool_choice: "auto",
            };
            let reply = match self.stream_reply(&body).await {
                Ok(reply) => reply,
                Err(StreamStop::Cancelled(partial)) => {
                    push_partial_reply(&mut history, &partial);
                    let end = self.interrupted();
                    self.recorder.finish(end).await;
                    return history;
                }
                Err(StreamStop::Failed(failure)) => {
                    let (err, partial) = *failure;
                    push_partial_reply(&mut history, &partial);
                    self.recorder
                        .finish(TurnEnd::Failed {
                            message: err.message,
                            auth_required: err.auth,
                        })
                        .await;
                    return history;
                }
            };
            self.recorder.flush().await;
            if let Some(usage) = reply.usage {
                let request_id = Uuid::new_v4().simple().to_string();
                self.recorder
                    .record_usage(usage, &self.model, &request_id)
                    .await;
            }
            let calls: Vec<api::ToolCallDraft> = reply
                .tool_calls
                .iter()
                .map(|(_, draft)| {
                    let mut call = draft.clone();
                    if call.id.is_empty() {
                        call.id = format!("call_{}", Uuid::new_v4().simple());
                    }
                    if call.arguments.trim().is_empty() {
                        call.arguments = "{}".to_string();
                    }
                    call
                })
                .collect();
            history.push(assistant_message(&reply.text, &calls));
            if calls.is_empty() {
                let stop_reason = match reply.finish_reason {
                    Some(reason) if reason == "length" => "max_tokens".to_string(),
                    _ => "end_turn".to_string(),
                };
                self.recorder
                    .finish(TurnEnd::Completed { stop_reason })
                    .await;
                return history;
            }
            let mut plan_submitted = false;
            for call in &calls {
                let content = if self.cancel.is_cancelled() {
                    "Cancelled by the user before it ran.".to_string()
                } else {
                    let (output, submitted_plan) = self.run_tool_call(call).await;
                    plan_submitted |= submitted_plan;
                    output
                };
                history.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": content,
                }));
            }
            if self.cancel.is_cancelled() {
                let end = self.interrupted();
                self.recorder.finish(end).await;
                return history;
            }
            if plan_submitted {
                self.recorder
                    .finish(TurnEnd::Completed {
                        stop_reason: "plan_proposed".to_string(),
                    })
                    .await;
                return history;
            }
        }
        self.recorder
            .finish(TurnEnd::Failed {
                message: format!(
                    "SubQ was still calling tools after {MAX_ROUNDS} rounds, so the turn was stopped."
                ),
                auth_required: false,
            })
            .await;
        history
    }

    /// Streams one completion, retrying transient failures that happen before any output.
    async fn stream_reply(
        &mut self,
        body: &ChatRequest<'_>,
    ) -> Result<api::StreamedReply, StreamStop> {
        let mut attempt: u32 = 0;
        loop {
            attempt += 1;
            let sent = tokio::select! {
                biased;
                () = self.cancel.cancelled() => {
                    return Err(StreamStop::Cancelled(Box::default()));
                }
                sent = api::post_chat(&self.client, &self.endpoint, body, true) => sent,
            };
            let mut response = match sent {
                Ok(response) => response,
                Err(err) => {
                    if err.retryable && attempt < MAX_ATTEMPTS {
                        if self.wait_to_retry(&err, attempt).await {
                            continue;
                        }
                        return Err(StreamStop::Cancelled(Box::default()));
                    }
                    return Err(StreamStop::Failed(Box::new((
                        err,
                        api::StreamedReply::default(),
                    ))));
                }
            };
            let mut reply = api::StreamedReply::default();
            let mut parser = api::SseParser::default();
            let mut streamed_reasoning = false;
            let retry_after_drop = loop {
                let chunk = tokio::select! {
                    biased;
                    () = self.cancel.cancelled() => return Err(StreamStop::Cancelled(Box::new(reply))),
                    chunk = response.chunk() => chunk,
                };
                let bytes = match chunk {
                    Ok(Some(bytes)) => bytes,
                    Ok(None) => return Ok(reply),
                    Err(err) => {
                        let err = api::ApiError {
                            message: format!("The connection to SubQ dropped: {err}"),
                            auth: false,
                            retryable: true,
                            retry_after_secs: None,
                        };
                        if !reply.has_output() && !streamed_reasoning && attempt < MAX_ATTEMPTS {
                            break err;
                        }
                        return Err(StreamStop::Failed(Box::new((err, reply))));
                    }
                };
                for item in parser.push(&bytes) {
                    let data = match item {
                        api::SseItem::Done => return Ok(reply),
                        api::SseItem::Data(data) => data,
                    };
                    let Ok(chunk) = serde_json::from_str::<Value>(&data) else {
                        continue;
                    };
                    match reply.apply(&chunk) {
                        Ok(delta) => {
                            if let Some(reasoning) = delta.reasoning {
                                streamed_reasoning = true;
                                self.recorder.push_thinking(reasoning).await;
                            }
                            if let Some(text) = delta.text {
                                self.recorder.push_text(text).await;
                            }
                        }
                        Err(message) => {
                            let err = api::ApiError {
                                message: format!("SubQ stopped with an error: {message}"),
                                auth: false,
                                retryable: false,
                                retry_after_secs: None,
                            };
                            return Err(StreamStop::Failed(Box::new((err, reply))));
                        }
                    }
                }
            };
            if !self.wait_to_retry(&retry_after_drop, attempt).await {
                return Err(StreamStop::Cancelled(Box::default()));
            }
        }
    }

    /// Records the retry and waits before it. False when the turn was cancelled meanwhile.
    async fn wait_to_retry(&mut self, err: &api::ApiError, attempt: u32) -> bool {
        let delay_secs = match err.retry_after_secs {
            Some(secs) => secs.min(MAX_RETRY_DELAY_SECS),
            None => (2_u64 << attempt.min(4)).min(MAX_RETRY_DELAY_SECS),
        };
        let message = format!("{} Retrying in {delay_secs}s.", err.message);
        self.recorder
            .emit_retry(
                ProviderRetryStatus::Running,
                message.clone(),
                attempt,
                Some(delay_secs * 1000),
            )
            .await;
        self.recorder.retry = Some((message, attempt));
        tokio::select! {
            () = self.cancel.cancelled() => false,
            () = tokio::time::sleep(Duration::from_secs(delay_secs)) => true,
        }
    }

    /// Shows, approves and runs one tool call; returns its output for the model and whether it
    /// submitted a plan.
    async fn run_tool_call(&mut self, call: &api::ToolCallDraft) -> (String, bool) {
        let parsed: Result<Value, String> = match serde_json::from_str::<Value>(&call.arguments) {
            Ok(value) if value.is_object() => Ok(value),
            Ok(_) => Err("Tool arguments must be a JSON object.".to_string()),
            Err(err) => Err(format!("Tool arguments are not valid JSON: {err}")),
        };
        let args = match &parsed {
            Ok(value) => value.clone(),
            Err(_) => json!({ "arguments": call.arguments }),
        };
        let kingscode = self
            .kingscode_tools
            .as_ref()
            .filter(|kingscode| kingscode.owns(&call.name))
            .cloned();
        let presentation = match kingscode {
            Some(_) => {
                let shown = KingsCodeTools::present(&call.name);
                tools::Presentation {
                    kind: shown.kind,
                    title: shown.title,
                    paths: Vec::new(),
                    needs_approval: shown.needs_approval,
                }
            }
            None => tools::present(&call.name, &args, &self.tool_ctx),
        };
        let thread_id = self.recorder.shared.thread_id().to_string();
        let turn_id = self.recorder.turn_id.clone();
        self.recorder
            .append(DurableEvent::ToolCallStarted {
                thread_id: thread_id.clone(),
                turn_id: turn_id.clone(),
                call_id: call.id.clone(),
                title: presentation.title.clone(),
                tool_kind: presentation.kind.to_string(),
                raw_input: args.clone(),
                parent_call_id: None,
            })
            .await;

        let mut submitted_plan = false;
        let (outcome, status) = if let Err(message) = parsed {
            (
                tools::ToolOutcome {
                    output: message,
                    failed: true,
                },
                "failed",
            )
        } else if call.name == tools::SUBMIT_PLAN && self.recorder.plan_mode {
            match args.get("plan").and_then(Value::as_str).map(str::trim) {
                Some(plan) if !plan.is_empty() => {
                    self.recorder.proposed_plan = true;
                    submitted_plan = true;
                    self.recorder
                        .append(DurableEvent::ProposedPlan {
                            thread_id: thread_id.clone(),
                            turn_id: turn_id.clone(),
                            plan_id: Uuid::new_v4().to_string(),
                            markdown: plan.to_string(),
                        })
                        .await;
                    (
                        tools::ToolOutcome {
                            output: "The plan was shown to the user for review.".to_string(),
                            failed: false,
                        },
                        "completed",
                    )
                }
                _ => (
                    tools::ToolOutcome {
                        output: "submit_plan needs the plan in Markdown.".to_string(),
                        failed: true,
                    },
                    "failed",
                ),
            }
        } else if self.recorder.plan_mode
            && presentation.kind != "read"
            && presentation.kind != "search"
        {
            (
                tools::ToolOutcome {
                    output: "Plan mode is active: only read-only tools can run. Call submit_plan with your plan.".to_string(),
                    failed: true,
                },
                "failed",
            )
        } else {
            let approval = if presentation.needs_approval {
                self.request_approval(&call.id, &args, &presentation).await
            } else {
                Approval::Approved
            };
            match approval {
                Approval::Approved => {
                    let outcome = match kingscode {
                        Some(kingscode) => {
                            let output =
                                kingscode.call(&call.name, args.clone(), &self.cancel).await;
                            tools::ToolOutcome {
                                output: output.text,
                                failed: output.is_error,
                            }
                        }
                        None => {
                            tools::execute(&call.name, &args, &self.tool_ctx, &self.cancel).await
                        }
                    };
                    let status = if self.cancel.is_cancelled() {
                        "cancelled"
                    } else if outcome.failed {
                        "failed"
                    } else {
                        "completed"
                    };
                    (outcome, status)
                }
                Approval::Denied => (
                    tools::ToolOutcome {
                        output: "The user denied this tool call. Don't retry it; change approach or ask the user.".to_string(),
                        failed: true,
                    },
                    "failed",
                ),
                Approval::Cancelled => (
                    tools::ToolOutcome {
                        output: "Cancelled by the user.".to_string(),
                        failed: true,
                    },
                    "cancelled",
                ),
            }
        };
        self.recorder
            .append(DurableEvent::ToolCallFinished {
                thread_id,
                turn_id,
                call_id: call.id.clone(),
                status: status.to_string(),
                output: Some(outcome.output.clone()),
                raw_output: None,
                images: Vec::new(),
            })
            .await;
        (outcome.output, submitted_plan)
    }

    /// Settles a call through the thread's approval rules, or asks the user and waits.
    async fn request_approval(
        &mut self,
        call_id: &str,
        args: &Value,
        presentation: &tools::Presentation,
    ) -> Approval {
        let shared = Arc::clone(&self.recorder.shared);
        let thread_id = shared.thread_id().to_string();
        let turn_id = self.recorder.turn_id.clone();
        let locations: Vec<Value> = presentation
            .paths
            .iter()
            .map(|path| json!({ "path": path.to_string_lossy() }))
            .collect();
        // Shaped like an ACP `session/request_permission`, which rules and the approval card
        // already understand.
        let params = json!({
            "toolCall": {
                "toolCallId": call_id,
                "title": presentation.title,
                "kind": presentation.kind,
                "rawInput": args,
                "locations": locations,
            }
        });
        let subject = permission_subject(&params, &self.tool_ctx.cwd);
        let verdict = match shared
            .store
            .evaluate_approval_rules(&thread_id, &subject)
            .await
        {
            Ok(verdict) => verdict,
            Err(err) => {
                warn!(error = %err, "failed to evaluate approval rules; asking the user");
                RuleVerdict::Ask
            }
        };
        let approval = match shared
            .store
            .insert_pending_approval(
                &thread_id,
                Some(&turn_id),
                presentation.kind,
                &presentation.title,
                params,
                rule_candidate(&subject),
            )
            .await
        {
            Ok(approval) => approval,
            Err(err) => {
                warn!(error = %err, "failed to persist pending approval; denying");
                return Approval::Denied;
            }
        };
        let approval_id = approval.id.clone();
        let auto_decision = match verdict {
            RuleVerdict::Allow => Some(ApprovalDecision::AllowOnce),
            RuleVerdict::Deny => Some(ApprovalDecision::Deny),
            RuleVerdict::Ask => None,
        };
        let requested = DurableEvent::PermissionRequested {
            thread_id: thread_id.clone(),
            turn_id: Some(turn_id.clone()),
            approval_id: approval.id,
            tool_name: approval.tool_name,
            summary: approval.summary,
            payload: approval.payload,
            rule_candidate: approval.rule_candidate,
            auto_resolved: auto_decision.is_some().then_some(true),
        };
        let resolved = |status, decision| DurableEvent::PermissionResolved {
            thread_id: thread_id.clone(),
            turn_id: Some(turn_id.clone()),
            approval_id: approval_id.clone(),
            status,
            decision,
        };

        if let Some(decision) = auto_decision {
            self.recorder.append(requested).await;
            if let Err(err) = shared
                .store
                .resolve_pending_approval(&approval_id, decision)
                .await
            {
                warn!(error = %err, "failed to record rule-based approval");
            }
            let (status, approval) = decision_status(decision);
            self.recorder.append(resolved(status, Some(decision))).await;
            return approval;
        }

        let (tx, rx) = oneshot::channel();
        shared.approvals.lock().insert(approval_id.clone(), tx);
        shared
            .set_thread_status(ThreadStatus::WaitingApproval, None)
            .await;
        self.recorder.append(requested).await;
        let decision = tokio::select! {
            decision = rx => decision.ok(),
            () = self.cancel.cancelled() => None,
        };
        shared.approvals.lock().remove(&approval_id);
        let Some(decision) = decision else {
            let _ = shared.store.cancel_pending_approval(&approval_id).await;
            self.recorder
                .append(resolved(ApprovalStatus::Cancelled, None))
                .await;
            return Approval::Cancelled;
        };
        shared.set_thread_status(ThreadStatus::Running, None).await;
        let (status, approval) = decision_status(decision);
        self.recorder.append(resolved(status, Some(decision))).await;
        approval
    }
}

fn byte_len(text: &str) -> u64 {
    match u64::try_from(text.len()) {
        Ok(len) => len,
        Err(_) => 0,
    }
}

fn decision_status(decision: ApprovalDecision) -> (ApprovalStatus, Approval) {
    match decision {
        ApprovalDecision::AllowOnce | ApprovalDecision::AllowProject => {
            (ApprovalStatus::Approved, Approval::Approved)
        }
        ApprovalDecision::Deny => (ApprovalStatus::Denied, Approval::Denied),
    }
}

/// The assistant's message for the history: its text and the tool calls it made.
fn assistant_message(text: &str, calls: &[api::ToolCallDraft]) -> Value {
    let content = if text.is_empty() {
        Value::Null
    } else {
        Value::String(text.to_string())
    };
    if calls.is_empty() {
        return json!({ "role": "assistant", "content": content });
    }
    let tool_calls: Vec<Value> = calls
        .iter()
        .map(|call| {
            json!({
                "id": call.id,
                "type": "function",
                "function": { "name": call.name, "arguments": call.arguments },
            })
        })
        .collect();
    json!({ "role": "assistant", "content": content, "tool_calls": tool_calls })
}

/// Keeps text that streamed before a stop; tool calls that never ran are dropped, since every
/// call in the history needs a result.
fn push_partial_reply(history: &mut Vec<Value>, partial: &api::StreamedReply) {
    if !partial.text.trim().is_empty() {
        history.push(assistant_message(&partial.text, &[]));
    }
}

/// The user's prompt as a Chat Completions message: images inline (Savant reads them), other
/// attachments listed by path so the model can read them with its tools.
async fn user_message(text: &str, attachments: &[AttachmentRef]) -> Value {
    let mut images: Vec<Value> = Vec::new();
    let mut others: Vec<AttachmentRef> = Vec::new();
    for attachment in attachments {
        match inline_image(attachment).await {
            Some(part) => images.push(part),
            None => others.push(attachment.clone()),
        }
    }
    let text = crate::acp::format_prompt_with_attachments(text, &others);
    if images.is_empty() {
        return json!({ "role": "user", "content": text });
    }
    let mut parts = vec![json!({ "type": "text", "text": text })];
    parts.extend(images);
    json!({ "role": "user", "content": parts })
}

async fn inline_image(attachment: &AttachmentRef) -> Option<Value> {
    let mime = attachment.mime_type.trim().to_ascii_lowercase();
    if !INLINE_IMAGE_TYPES.contains(&mime.as_str())
        || attachment.size_bytes > MAX_INLINE_IMAGE_BYTES
    {
        return None;
    }
    let Some(path) = attachment.path.as_deref() else {
        return None;
    };
    let Ok(bytes) = tokio::fs::read(path).await else {
        return None;
    };
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_INLINE_IMAGE_BYTES) {
        return None;
    }
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(json!({
        "type": "image_url",
        "image_url": { "url": format!("data:{mime};base64,{data}") },
    }))
}

fn is_image_url_part(part: &Value) -> bool {
    part.get("type").and_then(Value::as_str) == Some("image_url")
}

fn has_inline_images(messages: &[Value]) -> bool {
    messages.iter().any(|message| {
        message
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|parts| parts.iter().any(is_image_url_part))
    })
}

/// Keeps inline images in up to `keep_recent_user_turns` most recent image-bearing user
/// messages whose cumulative `"image_url.url"` byte length fits within `max_kept_bytes`, and
/// replaces all older (and any non-user) inline image parts with a note in place.
fn strip_older_inline_images(
    messages: &mut [Value],
    keep_recent_user_turns: usize,
    max_kept_bytes: usize,
) {
    let mut kept_turns: usize = 0;
    let mut kept_bytes: usize = 0;
    for message in messages.iter_mut().rev() {
        let is_user = message.get("role").and_then(Value::as_str) == Some("user");
        let Some(parts) = message.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut image_count: usize = 0;
        let mut message_image_bytes: usize = 0;
        for part in parts.iter() {
            if is_image_url_part(part) {
                image_count += 1;
                let url_len = match part
                    .get("image_url")
                    .and_then(|value| value.get("url"))
                    .and_then(Value::as_str)
                {
                    Some(url) => url.len(),
                    None => 0,
                };
                message_image_bytes = message_image_bytes.saturating_add(url_len);
            }
        }
        if image_count == 0 {
            continue;
        }
        let keep = is_user
            && kept_turns < keep_recent_user_turns
            && kept_bytes.saturating_add(message_image_bytes) <= max_kept_bytes;
        if keep {
            kept_turns += 1;
            kept_bytes = kept_bytes.saturating_add(message_image_bytes);
        } else {
            for part in parts {
                if is_image_url_part(part) {
                    *part = inline_image_note();
                }
            }
        }
    }
}

/// Replaces the inline image data in `messages` with a note, in place. Saved sessions hold the
/// note, not the base64.
fn strip_inline_images(messages: &mut [Value]) {
    for message in messages {
        let Some(parts) = message.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        for part in parts {
            if is_image_url_part(part) {
                *part = inline_image_note();
            }
        }
    }
}

/// Encodes `history` for disk persistence, stripping any inline image blobs without mutating
/// the caller's live in-memory history.
fn encode_sanitized_history(history: &[Value]) -> Result<Vec<u8>, serde_json::Error> {
    if has_inline_images(history) {
        let mut sanitized = history.to_vec();
        strip_inline_images(&mut sanitized);
        serde_json::to_vec(&sanitized)
    } else {
        serde_json::to_vec(history)
    }
}

fn inline_image_note() -> Value {
    json!({ "type": "text", "text": "[An image was attached here.]" })
}

/// A Chat Completions request serialized from borrowed parts, so the conversation is not
/// copied to build it.
#[derive(serde::Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: ChatMessages<'a>,
    stream: bool,
    stream_options: &'a Value,
    max_tokens: u32,
    reasoning_effort: &'a str,
    tools: &'a Value,
    tool_choice: &'a str,
}

/// The system message followed by the conversation, as one JSON array.
struct ChatMessages<'a> {
    system: &'a Value,
    history: &'a [Value],
}

impl serde::Serialize for ChatMessages<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = match serializer.serialize_seq(Some(self.history.len() + 1)) {
            Ok(seq) => seq,
            Err(err) => return Err(err),
        };
        if let Err(err) = seq.serialize_element(self.system) {
            return Err(err);
        }
        for message in self.history {
            if let Err(err) = seq.serialize_element(message) {
                return Err(err);
            }
        }
        seq.end()
    }
}

/// The system prompt: where the agent works, how to use its tools, and the project's own
/// instructions file when it has one.
async fn system_prompt(
    ctx: &tools::ToolContext,
    plan_mode: bool,
    has_kingscode_tools: bool,
) -> String {
    let today = jiff::Zoned::now().date();
    let os = std::env::consts::OS;
    let shell = if cfg!(windows) { "cmd" } else { "/bin/sh" };
    let mut prompt = format!(
        "You are a coding agent working in the user's project through KingsCode.\n\
         Working directory: {cwd}\nPlatform: {os}\nToday's date: {today}\n\n\
         Use the tools to look at and change the project; don't guess at file contents.\n\
         - Find code with search and list_directory, and read files before editing them.\n\
         - Change existing files with edit_file, using text copied exactly from read_file output (without the line-number prefix). Use write_file for new files.\n\
         - run_command runs non-interactively through {shell} in the working directory, with a timeout. Use it for builds, tests, git and other CLI tools.\n\
         - Some tool calls need the user's approval. If the user denies one, don't repeat it: adjust your approach or ask.\n\
         - Keep changes focused on what the user asked. Don't commit or push unless asked.\n\
         - Reply concisely in Markdown. Refer to code as path:line.",
        cwd = ctx.cwd.display(),
    );
    if has_kingscode_tools && !plan_mode {
        prompt.push_str(
            "\n\nKingsCode's own tools are the mcp__kingscode__* functions. To hand a self-contained subtask to a subagent, call mcp__kingscode__delegate_task: the child runs in its own thread and its completion wakes this thread, so don't poll it; continue other work or end your turn. Use mcp__kingscode__send_to_user to message the user and mcp__kingscode__request_secret to ask for a credential instead of asking in chat.",
        );
    }
    if plan_mode {
        prompt.push_str(
            "\n\nPlan mode is active. Investigate with the read-only tools, then call submit_plan once with a complete, step-by-step plan in Markdown. Don't try to change files or run commands.",
        );
    }
    if let Some((name, instructions)) = project_instructions(&ctx.cwd).await {
        prompt.push_str(&format!(
            "\n\nThe project's {name} says:\n<project-instructions>\n{instructions}\n</project-instructions>"
        ));
    }
    prompt
}

async fn project_instructions(cwd: &Path) -> Option<(&'static str, String)> {
    for name in INSTRUCTION_FILES {
        let path = cwd.join(name);
        let Ok(meta) = tokio::fs::metadata(&path).await else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_INSTRUCTIONS_BYTES {
            continue;
        }
        if let Ok(text) = tokio::fs::read_to_string(&path).await
            && !text.trim().is_empty()
        {
            return Some((name, text.trim().to_string()));
        }
    }
    None
}

/// Checks the SubQ key and reports Savant's models and effort levels. Never spawns anything.
pub(crate) async fn probe_subq_until_cancelled(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    cancel: watch::Receiver<bool>,
) -> AgentProbe {
    let mut probe = AgentProbe {
        agent_id: agent.id.clone(),
        probed_at_ms: now_epoch_ms(),
        agent_name: Some("SubQ".to_string()),
        agent_version: None,
        config_options: config_options(&[]),
        model_config_options: BTreeMap::new(),
        slash_commands: Vec::new(),
        auth_state: AgentAuthState::Unknown,
        account: None,
        auth_methods: Vec::new(),
        can_logout: false,
        error: None,
        usage_limits: None,
    };
    let endpoint = match api::Endpoint::from_env(env) {
        Ok(endpoint) => endpoint,
        Err(message) => {
            probe.auth_state = AgentAuthState::Unauthenticated;
            probe.error = Some(message);
            return probe;
        }
    };
    let client = match api::http_client() {
        Ok(client) => client,
        Err(message) => {
            probe.error = Some(message);
            return probe;
        }
    };
    let listed = tokio::select! {
        listed = api::list_models(&client, &endpoint) => listed,
        () = wait_for_cancel(cancel) => {
            probe.error = Some("KingsCode is shutting down".to_string());
            return probe;
        }
    };
    match listed {
        Ok(ids) => {
            probe.auth_state = AgentAuthState::Authenticated;
            probe.config_options = config_options(&ids);
        }
        Err(err) if err.auth => {
            probe.auth_state = AgentAuthState::Unauthenticated;
            probe.error = Some(err.message);
        }
        // Without a model list the key may still work; the first turn will tell.
        Err(err) if !err.retryable => {}
        Err(err) => probe.error = Some(err.message),
    }
    probe
}

/// The model picker (Savant models, plus newer Savant ids the API lists) and effort levels.
fn config_options(listed_ids: &[String]) -> Vec<AgentConfigOption> {
    let mut models: Vec<AgentConfigChoice> = api::CHAT_MODELS
        .iter()
        .map(|(id, name, description)| AgentConfigChoice {
            value: (*id).to_string(),
            name: (*name).to_string(),
            description: Some((*description).to_string()),
        })
        .collect();
    for id in listed_ids {
        if id.starts_with("subq-savant") && !models.iter().any(|model| &model.value == id) {
            models.push(AgentConfigChoice {
                value: id.clone(),
                name: id.clone(),
                description: None,
            });
        }
    }
    let efforts = api::EFFORT_LEVELS
        .iter()
        .map(|level| AgentConfigChoice {
            value: (*level).to_string(),
            name: match *level {
                "low" => "Low",
                "max" => "Max",
                _ => "High",
            }
            .to_string(),
            description: None,
        })
        .collect();
    vec![
        AgentConfigOption {
            id: "model".to_string(),
            name: "Model".to_string(),
            description: None,
            category: Some("model".to_string()),
            current_value: Some(api::DEFAULT_MODEL.to_string()),
            choices: models,
        },
        AgentConfigOption {
            id: "effort".to_string(),
            name: "Effort".to_string(),
            description: Some("How hard Savant thinks before answering.".to_string()),
            category: Some("thought_level".to_string()),
            current_value: Some(api::DEFAULT_EFFORT.to_string()),
            choices: efforts,
        },
    ]
}

/// Asks SubQ for one short reply (thread titles, commit messages, branch names), with low
/// effort unless `config_values` picks another.
pub(crate) async fn prompt_subq_once_until_cancelled(
    env: &BTreeMap<String, String>,
    model: Option<&str>,
    config_values: &[AgentConfigValue],
    prompt: &str,
    cancel: watch::Receiver<bool>,
) -> Result<String, String> {
    let endpoint = match api::Endpoint::from_env(env) {
        Ok(endpoint) => endpoint,
        Err(message) => return Err(message),
    };
    let client = match api::http_client() {
        Ok(client) => client,
        Err(message) => return Err(message),
    };
    let effort = if config_values
        .iter()
        .any(|value| value.config_id == "effort")
    {
        api::reasoning_effort(config_values)
    } else {
        "low"
    };
    let model = api::chat_model(model);
    tokio::select! {
        reply = api::complete_once(&client, &endpoint, &model, effort, prompt) => match reply {
            Ok(text) => Ok(text),
            Err(err) => Err(err.message),
        },
        () = wait_for_cancel(cancel) => Err("KingsCode is shutting down".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assistant_messages_carry_tool_calls_and_null_content() {
        let calls = vec![api::ToolCallDraft {
            id: "call_1".to_string(),
            name: "read_file".to_string(),
            arguments: "{\"file_path\":\"a\"}".to_string(),
        }];
        let message = assistant_message("", &calls);
        assert_eq!(message.get("content"), Some(&Value::Null));
        assert_eq!(
            message.pointer("/tool_calls/0/function/name"),
            Some(&json!("read_file"))
        );
        let plain = assistant_message("Done.", &[]);
        assert_eq!(plain, json!({"role": "assistant", "content": "Done."}));
    }

    #[test]
    fn partial_replies_keep_text_but_never_unanswered_tool_calls() {
        let mut history = Vec::new();
        let mut partial = api::StreamedReply {
            text: "Half an answer".to_string(),
            ..Default::default()
        };
        partial.tool_calls.push((0, api::ToolCallDraft::default()));
        push_partial_reply(&mut history, &partial);
        assert_eq!(
            history,
            vec![json!({"role": "assistant", "content": "Half an answer"})]
        );
        push_partial_reply(&mut history, &api::StreamedReply::default());
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn saved_sessions_drop_inline_image_data() {
        let message = json!({"role": "user", "content": [
            {"type": "text", "text": "look"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
        ]});
        let mut saved = message;
        strip_inline_images(std::slice::from_mut(&mut saved));
        assert_eq!(
            saved.pointer("/content/1/text"),
            Some(&json!("[An image was attached here.]"))
        );
        assert_eq!(saved.pointer("/content/0/text"), Some(&json!("look")));
    }

    #[test]
    fn finished_turn_history_keeps_a_note_instead_of_image_data() {
        let image = json!({"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{}", "A".repeat(4096))}});
        let mut history = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "see"}, image.clone()]}),
            json!({"role": "assistant", "content": "ok"}),
            json!({"role": "tool", "tool_call_id": "c1", "content": "done"}),
            json!({"role": "user", "content": [image]}),
        ];
        strip_inline_images(&mut history);
        let encoded = match serde_json::to_string(&history) {
            Ok(text) => text,
            Err(err) => panic!("history should encode: {err}"),
        };
        assert!(!encoded.contains("base64"), "no image data may remain");
        assert_eq!(
            history.first().and_then(|m| m.pointer("/content/1")),
            Some(&json!({"type": "text", "text": "[An image was attached here.]"}))
        );
        assert_eq!(
            history.get(1),
            Some(&json!({"role": "assistant", "content": "ok"}))
        );
        // A later request built from the stripped history is still a valid conversation.
        let system = json!({"role": "system", "content": "sys"});
        let request = ChatRequest {
            model: "m",
            messages: ChatMessages {
                system: &system,
                history: &history,
            },
            stream: true,
            stream_options: &json!({"include_usage": true}),
            max_tokens: MAX_OUTPUT_TOKENS,
            reasoning_effort: "high",
            tools: &json!([]),
            tool_choice: "auto",
        };
        let body = match serde_json::to_value(&request) {
            Ok(body) => body,
            Err(err) => panic!("request should encode: {err}"),
        };
        assert_eq!(body.pointer("/messages/0"), Some(&system));
        assert_eq!(
            body.pointer("/messages/4/content/0/text"),
            Some(&json!("[An image was attached here.]"))
        );
    }

    #[test]
    fn recent_turn_inline_image_is_retained_in_memory_within_budget() {
        let url_one = format!("data:image/png;base64,{}", "A".repeat(128));
        let image_one = json!({"type": "image_url", "image_url": {"url": url_one.clone()}});
        let mut history = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "see"}, image_one]}),
            json!({"role": "assistant", "content": "looks good"}),
        ];

        strip_older_inline_images(&mut history, 1, MAX_RETAINED_INLINE_IMAGE_BYTES);
        assert!(has_inline_images(&history));
        assert_eq!(
            history
                .first()
                .and_then(|m| m.pointer("/content/1/image_url/url")),
            Some(&json!(url_one))
        );

        // Over budget: even the latest turn's image is stripped when it exceeds max_kept_bytes.
        let mut over_budget = history.clone();
        strip_older_inline_images(&mut over_budget, 1, url_one.len().saturating_sub(1));
        assert!(!has_inline_images(&over_budget));
        assert_eq!(
            over_budget
                .first()
                .and_then(|m| m.pointer("/content/1/text")),
            Some(&json!("[An image was attached here.]"))
        );
    }

    #[test]
    fn older_turn_inline_image_is_stripped_once_a_newer_image_arrives() {
        let url_one = "data:image/png;base64,AAAA";
        let url_two = "data:image/png;base64,BBBB";
        let mut history = vec![
            json!({"role": "user", "content": [
                {"type": "text", "text": "first"},
                {"type": "image_url", "image_url": {"url": url_one}},
            ]}),
            json!({"role": "assistant", "content": "ok"}),
            json!({"role": "user", "content": [
                {"type": "text", "text": "second"},
                {"type": "image_url", "image_url": {"url": url_two}},
            ]}),
            json!({"role": "assistant", "content": "done"}),
        ];

        strip_older_inline_images(&mut history, 1, MAX_RETAINED_INLINE_IMAGE_BYTES);
        assert_eq!(
            history.first().and_then(|m| m.pointer("/content/1/text")),
            Some(&json!("[An image was attached here.]"))
        );
        assert_eq!(
            history
                .get(2)
                .and_then(|m| m.pointer("/content/1/image_url/url")),
            Some(&json!(url_two))
        );
    }

    #[test]
    fn sanitized_save_strips_retained_images_without_mutating_live_history() {
        let url = "data:image/png;base64,CCCC";
        let mut history = vec![
            json!({"role": "user", "content": [
                {"type": "text", "text": "inspect"},
                {"type": "image_url", "image_url": {"url": url}},
            ]}),
            json!({"role": "assistant", "content": "working on it"}),
        ];

        strip_older_inline_images(&mut history, 1, MAX_RETAINED_INLINE_IMAGE_BYTES);
        let saved_bytes = match encode_sanitized_history(&history) {
            Ok(bytes) => bytes,
            Err(err) => panic!("sanitized history should encode: {err}"),
        };
        let saved_json: Value = match serde_json::from_slice(&saved_bytes) {
            Ok(value) => value,
            Err(err) => panic!("saved history should decode: {err}"),
        };
        assert_eq!(
            saved_json.pointer("/0/content/1/text"),
            Some(&json!("[An image was attached here.]"))
        );
        // Live history still keeps the image for follow-up Turn 2.
        assert!(has_inline_images(&history));
        assert_eq!(
            history
                .first()
                .and_then(|m| m.pointer("/content/1/image_url/url")),
            Some(&json!(url))
        );
    }

    #[test]
    fn borrowed_chat_requests_encode_like_the_json_body() {
        let history = vec![
            json!({"role": "user", "content": "hi"}),
            json!({"role": "assistant", "content": null, "tool_calls": []}),
        ];
        let system = json!({"role": "system", "content": "sys"});
        let stream_options = json!({"include_usage": true});
        let tools = json!([{"type": "function"}]);
        let request = ChatRequest {
            model: "savant",
            messages: ChatMessages {
                system: &system,
                history: &history,
            },
            stream: true,
            stream_options: &stream_options,
            max_tokens: MAX_OUTPUT_TOKENS,
            reasoning_effort: "medium",
            tools: &tools,
            tool_choice: "auto",
        };
        let mut messages = vec![system.clone()];
        messages.extend(history.iter().cloned());
        let expected = json!({
            "model": "savant",
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true },
            "max_tokens": MAX_OUTPUT_TOKENS,
            "reasoning_effort": "medium",
            "tools": tools,
            "tool_choice": "auto",
        });
        match serde_json::to_value(&request) {
            Ok(body) => assert_eq!(body, expected),
            Err(err) => panic!("request should encode: {err}"),
        }
    }

    #[tokio::test]
    async fn user_messages_list_non_image_attachments() {
        let message = user_message(
            "Fix it",
            &[AttachmentRef {
                id: "1".to_string(),
                name: "log.txt".to_string(),
                mime_type: "text/plain".to_string(),
                size_bytes: 10,
                path: Some("/tmp/log.txt".to_string()),
            }],
        )
        .await;
        let Some(content) = message.get("content").and_then(Value::as_str) else {
            panic!("expected text content");
        };
        assert!(content.starts_with("Fix it"));
        assert!(content.contains("log.txt (/tmp/log.txt)"));
    }

    #[test]
    fn config_options_list_savant_models_and_effort() {
        let options = config_options(&[
            "subq-savant-1.5".to_string(),
            "subq-snap-1.2".to_string(),
            api::DEFAULT_MODEL.to_string(),
        ]);
        let Some(models) = options.iter().find(|option| option.id == "model") else {
            panic!("missing model option");
        };
        let values: Vec<&str> = models.choices.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(
            values,
            vec!["subq-savant-latest", "subq-savant-1.4", "subq-savant-1.5"]
        );
        let Some(effort) = options.iter().find(|option| option.id == "effort") else {
            panic!("missing effort option");
        };
        assert_eq!(effort.current_value.as_deref(), Some("high"));
        assert_eq!(effort.choices.len(), 3);
    }
}
