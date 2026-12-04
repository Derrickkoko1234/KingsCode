//! Daemon-owned anonymous product telemetry pipeline.
//!
//! Enforces strict opt-in consent, environment/CI kill switches, closed-schema
//! allowlisting, SHA-256 install-ID hashing, and non-blocking PostHog-compatible
//! `/batch/` HTTP delivery. Never collects prompts, replies, code, file paths,
//! repository/branch names, terminal output, secrets, or raw error strings.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kingscode_core::{CoreError, CoreStore};
use kingscode_protocol::{
    DurableEvent, InteractionMode, PROTOCOL_VERSION, ProviderKind, RuntimeMode, TelemetryConsent,
    TelemetryDisabledReason, TelemetryStatusResult, TelemetryUiEventKind, TurnFailureClass,
    WorkspaceMode,
};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast::error::RecvError, mpsc, oneshot};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::DaemonState;

const TELEMETRY_SETTING_KEY: &str = "telemetry";
const DEFAULT_POSTHOG_BATCH_ENDPOINT: &str = "https://us.i.posthog.com/batch/";
const EVENT_CHANNEL_CAPACITY: usize = 256;
const MAX_BATCH_SIZE: usize = 20;
const FLUSH_INTERVAL: Duration = Duration::from_secs(30);
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_FLUSH_TIMEOUT: Duration = Duration::from_millis(1_500);
const RETRY_DELAY: Duration = Duration::from_millis(400);
const MAX_MODEL_NAME_LEN: usize = 64;

const BUILTIN_AGENT_IDS: &[&str] = &[
    "claude-code",
    "codex-acp",
    "opencode",
    "antigravity-acp",
    "cursor",
    "grok",
    "kiro",
    "muse",
    "pi",
    "fx",
    "subq",
];

const CI_ENV_VARS: &[&str] = &[
    "CI",
    "GITHUB_ACTIONS",
    "BUILDKITE",
    "CIRCLECI",
    "GITLAB_CI",
    "JENKINS_URL",
    "TF_BUILD",
];

/// Persisted local telemetry identity and user consent in SQLite `settings`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTelemetryState {
    install_id: String,
    consent: TelemetryConsent,
    consent_updated_at_ms: Option<i64>,
}

/// Resolved ingestion endpoint, API key, and environment override snapshot.
#[derive(Debug, Clone)]
pub struct TelemetryConfig {
    pub endpoint: Option<String>,
    pub api_key: Option<String>,
    pub release_channel: String,
    pub env_override: Option<TelemetryDisabledReason>,
}

impl TelemetryConfig {
    /// Resolves configuration from runtime env vars with compile-time `option_env!` fallbacks.
    pub fn from_env() -> Self {
        Self::resolve_with(|key| std::env::var(key).ok())
    }

    fn resolve_with<F>(env_lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let api_key = non_empty_trimmed(env_lookup("KINGSCODE_POSTHOG_API_KEY"))
            .or_else(|| non_empty_str(option_env!("KINGSCODE_POSTHOG_API_KEY")));

        let endpoint = non_empty_trimmed(env_lookup("KINGSCODE_TELEMETRY_ENDPOINT"))
            .or_else(|| non_empty_str(option_env!("KINGSCODE_TELEMETRY_ENDPOINT")))
            .or_else(|| {
                let host = non_empty_trimmed(env_lookup("KINGSCODE_POSTHOG_HOST"))
                    .or_else(|| non_empty_str(option_env!("KINGSCODE_POSTHOG_HOST")));
                host.map(|h| normalize_posthog_batch_endpoint(&h))
            })
            .or_else(|| {
                if api_key.is_some() {
                    Some(DEFAULT_POSTHOG_BATCH_ENDPOINT.to_string())
                } else {
                    None
                }
            });

        let release_channel = match non_empty_trimmed(env_lookup("KINGSCODE_RELEASE_CHANNEL"))
            .or_else(|| non_empty_str(option_env!("KINGSCODE_RELEASE_CHANNEL")))
        {
            Some(channel) => channel,
            None => {
                if cfg!(debug_assertions) {
                    "dev".to_string()
                } else {
                    "stable".to_string()
                }
            }
        };

        let env_override = resolve_env_override(&env_lookup);

        Self {
            endpoint,
            api_key,
            release_channel,
            env_override,
        }
    }

    fn is_endpoint_configured(&self) -> bool {
        self.endpoint.is_some() && self.api_key.is_some()
    }
}

/// Strongly typed, closed-schema telemetry events allowed to leave the daemon.
#[derive(Debug, Clone)]
pub enum TelemetryEvent {
    AppStarted {
        configured_agents_count: usize,
        installed_agents_count: usize,
        project_count: i64,
    },
    AppSessionEnded {
        uptime_secs: u64,
    },
    ProviderTurnCompleted {
        provider_kind: &'static str,
        agent_id: &'static str,
        model: String,
        runtime_mode: &'static str,
        interaction_mode: &'static str,
        workspace_mode: &'static str,
        outcome: &'static str,
        stop_reason: Option<&'static str>,
        failure_class: Option<&'static str>,
        duration_ms: i64,
        input_tokens: Option<i64>,
        output_tokens: Option<i64>,
        context_used_tokens: Option<i64>,
        context_window_tokens: Option<i64>,
        cost_usd: Option<f64>,
        tool_call_count: i64,
    },
    ThreadCreated {
        workspace_mode: &'static str,
        provider_kind: &'static str,
        agent_id: &'static str,
        is_fork: bool,
        is_side_chat: bool,
    },
    FeatureUsed {
        feature: &'static str,
    },
    OnboardingEvent {
        kind: &'static str,
        step: Option<&'static str>,
        mode: Option<&'static str>,
    },
}

#[derive(Debug, Clone, Serialize)]
struct PostHogEvent {
    event: String,
    distinct_id: String,
    timestamp: String,
    properties: Map<String, Value>,
}

#[derive(Debug, Serialize)]
struct PostHogBatchPayload {
    api_key: String,
    batch: Vec<PostHogEvent>,
}

enum WorkerCommand {
    Track(PostHogEvent),
    Flush(oneshot::Sender<()>),
    Shutdown(oneshot::Sender<()>),
}

/// Manages telemetry consent, anonymous install ID hashing, and async batched delivery.
pub struct TelemetryService {
    install_id: String,
    install_id_hash: String,
    app_version: String,
    config: TelemetryConfig,
    consent: RwLock<TelemetryConsent>,
    started_at: Instant,
    tx: mpsc::Sender<WorkerCommand>,
}

impl TelemetryService {
    /// Initializes telemetry from SQLite and runtime/compile-time environment settings.
    pub async fn init(store: &CoreStore, app_version: impl Into<String>) -> Self {
        Self::init_with_config(store, app_version.into(), TelemetryConfig::from_env()).await
    }

    /// Initializes telemetry with an explicit [`TelemetryConfig`] (used by tests).
    pub async fn init_with_config(
        store: &CoreStore,
        app_version: String,
        config: TelemetryConfig,
    ) -> Self {
        let persisted = load_or_create_persisted_state(store).await;
        let install_id_hash = sha256_hex(&persisted.install_id);
        let (tx, rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);

        spawn_batch_worker(rx, config.endpoint.clone(), config.api_key.clone());

        Self {
            install_id: persisted.install_id,
            install_id_hash,
            app_version,
            config,
            consent: RwLock::new(persisted.consent),
            started_at: Instant::now(),
            tx,
        }
    }

    /// Returns the current consent state, effective emission status, and hashed install ID.
    pub fn status(&self) -> TelemetryStatusResult {
        let consent = *self.consent.read();
        let endpoint_configured = self.config.is_endpoint_configured();
        let disabled_reason = resolve_disabled_reason_from_override(
            consent,
            endpoint_configured,
            self.config.env_override,
        );
        TelemetryStatusResult {
            consent,
            effective_enabled: disabled_reason.is_none(),
            disabled_reason,
            install_id_hash: self.install_id_hash.clone(),
            endpoint_configured,
        }
    }

    /// True only when consent is opted in, no env/CI override blocks it, and an endpoint is configured.
    pub fn is_effective_enabled(&self) -> bool {
        let consent = *self.consent.read();
        resolve_disabled_reason_from_override(
            consent,
            self.config.is_endpoint_configured(),
            self.config.env_override,
        )
        .is_none()
    }

    /// Persists an explicit user consent decision (`OptedIn` or `OptedOut`) and applies it immediately.
    pub async fn set_consent(
        &self,
        store: &CoreStore,
        consent: TelemetryConsent,
    ) -> Result<TelemetryStatusResult, CoreError> {
        let state = PersistedTelemetryState {
            install_id: self.install_id.clone(),
            consent,
            consent_updated_at_ms: Some(crate::now_ms()),
        };
        let encoded = match serde_json::to_value(&state) {
            Ok(value) => value,
            Err(err) => {
                return Err(CoreError::Serialization(format!(
                    "encode telemetry settings: {err}"
                )));
            }
        };
        if let Err(err) = store
            .set_setting_value(TELEMETRY_SETTING_KEY, Some(&encoded))
            .await
        {
            return Err(err);
        }
        *self.consent.write() = consent;
        Ok(self.status())
    }

    /// Enqueues a sanitized telemetry event if telemetry is currently active. Never blocks callers.
    pub fn track(&self, event: TelemetryEvent) -> bool {
        if !self.is_effective_enabled() {
            return false;
        }
        let encoded = self.encode_event(event);
        self.tx.try_send(WorkerCommand::Track(encoded)).is_ok()
    }

    /// Tracks an allowlisted UI-originated event from `telemetry.track`.
    pub fn track_ui_event(
        &self,
        kind: TelemetryUiEventKind,
        step: Option<&str>,
        mode: Option<&str>,
    ) -> bool {
        let event = match kind {
            TelemetryUiEventKind::OnboardingStarted => TelemetryEvent::OnboardingEvent {
                kind: "onboarding.started",
                step: sanitize_onboarding_step(step),
                mode: sanitize_onboarding_mode(mode),
            },
            TelemetryUiEventKind::OnboardingStepViewed => TelemetryEvent::OnboardingEvent {
                kind: "onboarding.step_viewed",
                step: sanitize_onboarding_step(step),
                mode: sanitize_onboarding_mode(mode),
            },
            TelemetryUiEventKind::OnboardingCompleted => TelemetryEvent::OnboardingEvent {
                kind: "onboarding.completed",
                step: sanitize_onboarding_step(step),
                mode: sanitize_onboarding_mode(mode),
            },
            TelemetryUiEventKind::OnboardingSkipped => TelemetryEvent::OnboardingEvent {
                kind: "onboarding.skipped",
                step: sanitize_onboarding_step(step),
                mode: sanitize_onboarding_mode(mode),
            },
            TelemetryUiEventKind::PreviewOpened => TelemetryEvent::FeatureUsed {
                feature: "preview_opened",
            },
            TelemetryUiEventKind::TerminalOpened => TelemetryEvent::FeatureUsed {
                feature: "terminal_opened",
            },
        };
        self.track(event)
    }

    /// Flushes any currently buffered events (used by tests).
    pub async fn flush(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self.tx.send(WorkerCommand::Flush(ack_tx)).await.is_ok() {
            let _ = tokio::time::timeout(HTTP_TIMEOUT, ack_rx).await;
        }
    }

    /// Records `app.session_ended` (when enabled) and performs a bounded best-effort flush on exit.
    pub async fn flush_and_shutdown(&self) {
        if self.is_effective_enabled() {
            let uptime_secs = self.started_at.elapsed().as_secs();
            let _ = self.track(TelemetryEvent::AppSessionEnded { uptime_secs });
        }
        let (ack_tx, ack_rx) = oneshot::channel();
        if self.tx.send(WorkerCommand::Shutdown(ack_tx)).await.is_ok() {
            let _ = tokio::time::timeout(SHUTDOWN_FLUSH_TIMEOUT, ack_rx).await;
        }
    }

    fn encode_event(&self, event: TelemetryEvent) -> PostHogEvent {
        let mut properties = Map::new();
        properties.insert("app_version".to_string(), json!(self.app_version));
        properties.insert(
            "release_channel".to_string(),
            json!(self.config.release_channel),
        );
        properties.insert("os".to_string(), json!(std::env::consts::OS));
        properties.insert("arch".to_string(), json!(std::env::consts::ARCH));
        properties.insert("protocol_version".to_string(), json!(PROTOCOL_VERSION));
        properties.insert("$lib".to_string(), json!("kingscode-daemon"));
        properties.insert("$lib_version".to_string(), json!(self.app_version));
        properties.insert("$process_person_profile".to_string(), json!(false));

        let event_name = match event {
            TelemetryEvent::AppStarted {
                configured_agents_count,
                installed_agents_count,
                project_count,
            } => {
                properties.insert(
                    "configured_agents_count".to_string(),
                    json!(configured_agents_count),
                );
                properties.insert(
                    "installed_agents_count".to_string(),
                    json!(installed_agents_count),
                );
                properties.insert("project_count".to_string(), json!(project_count));
                "app.started"
            }
            TelemetryEvent::AppSessionEnded { uptime_secs } => {
                properties.insert("uptime_secs".to_string(), json!(uptime_secs));
                "app.session_ended"
            }
            TelemetryEvent::ProviderTurnCompleted {
                provider_kind,
                agent_id,
                model,
                runtime_mode,
                interaction_mode,
                workspace_mode,
                outcome,
                stop_reason,
                failure_class,
                duration_ms,
                input_tokens,
                output_tokens,
                context_used_tokens,
                context_window_tokens,
                cost_usd,
                tool_call_count,
            } => {
                properties.insert("provider_kind".to_string(), json!(provider_kind));
                properties.insert("agent_id".to_string(), json!(agent_id));
                properties.insert("model".to_string(), json!(model));
                properties.insert("runtime_mode".to_string(), json!(runtime_mode));
                properties.insert("interaction_mode".to_string(), json!(interaction_mode));
                properties.insert("workspace_mode".to_string(), json!(workspace_mode));
                properties.insert("outcome".to_string(), json!(outcome));
                if let Some(reason) = stop_reason {
                    properties.insert("stop_reason".to_string(), json!(reason));
                }
                if let Some(class) = failure_class {
                    properties.insert("failure_class".to_string(), json!(class));
                }
                properties.insert("duration_ms".to_string(), json!(duration_ms));
                if let Some(tokens) = input_tokens {
                    properties.insert("input_tokens".to_string(), json!(tokens));
                }
                if let Some(tokens) = output_tokens {
                    properties.insert("output_tokens".to_string(), json!(tokens));
                }
                if let Some(tokens) = context_used_tokens {
                    properties.insert("context_used_tokens".to_string(), json!(tokens));
                }
                if let Some(tokens) = context_window_tokens {
                    properties.insert("context_window_tokens".to_string(), json!(tokens));
                }
                if let Some(cost) = cost_usd {
                    properties.insert("cost_usd".to_string(), json!(cost));
                }
                properties.insert("tool_call_count".to_string(), json!(tool_call_count));
                "provider.turn.completed"
            }
            TelemetryEvent::ThreadCreated {
                workspace_mode,
                provider_kind,
                agent_id,
                is_fork,
                is_side_chat,
            } => {
                properties.insert("workspace_mode".to_string(), json!(workspace_mode));
                properties.insert("provider_kind".to_string(), json!(provider_kind));
                properties.insert("agent_id".to_string(), json!(agent_id));
                properties.insert("is_fork".to_string(), json!(is_fork));
                properties.insert("is_side_chat".to_string(), json!(is_side_chat));
                "thread.created"
            }
            TelemetryEvent::FeatureUsed { feature } => {
                properties.insert("feature".to_string(), json!(feature));
                "feature.used"
            }
            TelemetryEvent::OnboardingEvent { kind, step, mode } => {
                if let Some(step) = step {
                    properties.insert("step".to_string(), json!(step));
                }
                if let Some(mode) = mode {
                    properties.insert("mode".to_string(), json!(mode));
                }
                kind
            }
        };

        PostHogEvent {
            event: event_name.to_string(),
            distinct_id: self.install_id_hash.clone(),
            timestamp: jiff::Timestamp::now().to_string(),
            properties,
        }
    }
}

/// Subscribes to committed terminal turn events and emits sanitized `provider.turn.completed` metrics.
pub fn spawn_turn_telemetry_watcher(state: Arc<DaemonState>) {
    let mut receiver = state.store.subscribe_turn_ends();
    tokio::spawn(async move {
        loop {
            match receiver.recv().await {
                Ok(record) => {
                    if !state.telemetry.is_effective_enabled() {
                        continue;
                    }
                    let (turn_id, outcome, stop_reason, failure_class, finished_at_ms) =
                        match &record.event {
                            DurableEvent::TurnCompleted {
                                turn_id,
                                stop_reason,
                                finished_at_ms,
                                ..
                            } => (
                                turn_id.as_str(),
                                "completed",
                                Some(sanitize_stop_reason(stop_reason)),
                                None,
                                *finished_at_ms,
                            ),
                            DurableEvent::TurnInterrupted {
                                turn_id,
                                reason,
                                finished_at_ms,
                                ..
                            } => (
                                turn_id.as_str(),
                                "interrupted",
                                Some(sanitize_stop_reason(reason)),
                                None,
                                *finished_at_ms,
                            ),
                            DurableEvent::TurnFailed {
                                turn_id,
                                auth_required,
                                failure_class,
                                finished_at_ms,
                                ..
                            } => {
                                let class = match failure_class {
                                    Some(TurnFailureClass::UsageLimit) => "usage_limit",
                                    None if *auth_required => "auth_required",
                                    None => "error",
                                };
                                (
                                    turn_id.as_str(),
                                    "failed",
                                    None,
                                    Some(class),
                                    *finished_at_ms,
                                )
                            }
                            _ => continue,
                        };

                    let thread = match state.store.get_thread(&record.thread_id).await {
                        Ok(thread) => thread,
                        Err(_) => continue,
                    };
                    let turn = match state.store.get_turn(turn_id).await {
                        Ok(Some(turn)) => turn,
                        Ok(None) | Err(_) => continue,
                    };
                    let tool_call_count = match state
                        .store
                        .count_turn_tool_calls(&record.thread_id, turn_id)
                        .await
                    {
                        Ok(count) => count,
                        Err(_) => 0,
                    };
                    let duration_ms = finished_at_ms.saturating_sub(turn.started_at_ms).max(0);

                    state
                        .telemetry
                        .track(TelemetryEvent::ProviderTurnCompleted {
                            provider_kind: provider_kind_str(thread.provider),
                            agent_id: sanitize_agent_id(&thread.provider_agent_id),
                            model: sanitize_model_name(thread.model.as_deref()),
                            runtime_mode: runtime_mode_str(thread.runtime_mode),
                            interaction_mode: interaction_mode_str(thread.interaction_mode),
                            workspace_mode: workspace_mode_str(thread.workspace_mode),
                            outcome,
                            stop_reason,
                            failure_class,
                            duration_ms,
                            input_tokens: turn.input_tokens,
                            output_tokens: turn.output_tokens,
                            context_used_tokens: turn.context_used_tokens,
                            context_window_tokens: turn.context_window_tokens,
                            cost_usd: turn.cost_usd,
                            tool_call_count,
                        });
                }
                Err(RecvError::Lagged(skipped)) => {
                    debug!(skipped, "telemetry turn watcher lagged");
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
}

/// Emits a single `app.started` event in the background with aggregate counts only.
pub fn spawn_app_started_event(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        if !state.telemetry.is_effective_enabled() {
            return;
        }
        let project_count = match state.store.count_projects().await {
            Ok(count) => count,
            Err(_) => 0,
        };
        let env_health = state.env_resolver.current_health();
        let configured_agents_count = env_health.configured_agents.len();
        let installed_agents_count = env_health
            .acp_agents
            .iter()
            .filter(|agent| agent.found)
            .count();
        let _ = state.telemetry.track(TelemetryEvent::AppStarted {
            configured_agents_count,
            installed_agents_count,
            project_count,
        });
    });
}

/// Maps a built-in provider agent ID to a static allowlisted label, collapsing custom IDs to `"custom"`.
pub fn sanitize_agent_id(agent_id: &str) -> &'static str {
    let trimmed = agent_id.trim();
    for builtin in BUILTIN_AGENT_IDS {
        if trimmed.eq_ignore_ascii_case(builtin) {
            return builtin;
        }
    }
    "custom"
}

/// Sanitizes a catalog model slug, rejecting path-like, email-like, or oversized strings.
pub fn sanitize_model_name(model: Option<&str>) -> String {
    let Some(raw) = model else {
        return "default".to_string();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_MODEL_NAME_LEN {
        return "custom".to_string();
    }
    if trimmed.starts_with('/')
        || trimmed.starts_with('~')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('@')
    {
        return "custom".to_string();
    }
    let slash_count = trimmed.chars().filter(|ch| *ch == '/').count();
    if slash_count > 1 {
        return "custom".to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("users/") || lower.contains("home/") {
        return "custom".to_string();
    }
    let valid_chars = trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '/' | '-'));
    if valid_chars {
        trimmed.to_string()
    } else {
        "custom".to_string()
    }
}

/// Maps turn stop/interrupt reasons to a fixed allowlist so raw agent strings never leak.
pub fn sanitize_stop_reason(reason: &str) -> &'static str {
    match reason.trim().to_ascii_lowercase().as_str() {
        "end_turn" | "endturn" | "completed" | "stop" => "end_turn",
        "max_tokens" | "maxtokens" | "length" => "max_tokens",
        "tool_use" | "tooluse" => "tool_use",
        "stop_sequence" | "stopsequence" => "stop_sequence",
        "cancelled" | "canceled" | "user_cancelled" | "interrupted" => "cancelled",
        "refusal" => "refusal",
        _ => "other",
    }
}

/// Maps onboarding step identifiers to a closed allowlist.
pub fn sanitize_onboarding_step(step: Option<&str>) -> Option<&'static str> {
    let raw = match step {
        Some(value) => value.trim(),
        None => return None,
    };
    match raw {
        "welcome" => Some("welcome"),
        "agents" => Some("agents"),
        "project" => Some("project"),
        "telemetry" => Some("telemetry"),
        _ => None,
    }
}

/// Maps onboarding presentation modes to a closed allowlist.
pub fn sanitize_onboarding_mode(mode: Option<&str>) -> Option<&'static str> {
    let raw = match mode {
        Some(value) => value.trim(),
        None => return None,
    };
    match raw {
        "first_run" | "first-run" => Some("first_run"),
        "replay" => Some("replay"),
        _ => None,
    }
}

/// Pure helper evaluating whether telemetry is disabled, respecting env/CI/consent precedence.
pub fn resolve_disabled_reason<F>(
    consent: TelemetryConsent,
    endpoint_configured: bool,
    env_lookup: F,
) -> Option<TelemetryDisabledReason>
where
    F: Fn(&str) -> Option<String>,
{
    let env_override = resolve_env_override(&env_lookup);
    resolve_disabled_reason_from_override(consent, endpoint_configured, env_override)
}

pub(crate) fn provider_kind_str(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Acp => "acp",
        ProviderKind::ClaudeCode => "claude_code",
        ProviderKind::Subq => "subq",
    }
}

pub(crate) fn workspace_mode_str(mode: WorkspaceMode) -> &'static str {
    match mode {
        WorkspaceMode::Local => "local",
        WorkspaceMode::Worktree => "worktree",
    }
}

fn runtime_mode_str(mode: RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::ApprovalRequired => "approval-required",
        RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
    }
}

fn interaction_mode_str(mode: InteractionMode) -> &'static str {
    match mode {
        InteractionMode::Default => "default",
        InteractionMode::Plan => "plan",
    }
}

fn resolve_disabled_reason_from_override(
    consent: TelemetryConsent,
    endpoint_configured: bool,
    env_override: Option<TelemetryDisabledReason>,
) -> Option<TelemetryDisabledReason> {
    if let Some(reason) = env_override {
        return Some(reason);
    }
    match consent {
        TelemetryConsent::Unset => Some(TelemetryDisabledReason::ConsentUnset),
        TelemetryConsent::OptedOut => Some(TelemetryDisabledReason::ConsentOptedOut),
        TelemetryConsent::OptedIn => {
            if endpoint_configured {
                None
            } else {
                Some(TelemetryDisabledReason::NotConfigured)
            }
        }
    }
}

fn resolve_env_override<F>(env_lookup: &F) -> Option<TelemetryDisabledReason>
where
    F: Fn(&str) -> Option<String>,
{
    if is_truthy_env(env_lookup("DO_NOT_TRACK")) {
        return Some(TelemetryDisabledReason::EnvDoNotTrack);
    }
    if is_falsy_env(env_lookup("KINGSCODE_TELEMETRY_ENABLED"))
        || is_truthy_env(env_lookup("KINGSCODE_TELEMETRY_DISABLED"))
    {
        return Some(TelemetryDisabledReason::EnvDisabled);
    }
    for key in CI_ENV_VARS {
        if is_ci_truthy_env(env_lookup(key)) {
            return Some(TelemetryDisabledReason::CiEnvironment);
        }
    }
    None
}

fn is_truthy_env(value: Option<String>) -> bool {
    match value {
        Some(raw) => matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        ),
        None => false,
    }
}

fn is_falsy_env(value: Option<String>) -> bool {
    match value {
        Some(raw) => matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no"
        ),
        None => false,
    }
}

fn is_ci_truthy_env(value: Option<String>) -> bool {
    match value {
        Some(raw) => {
            let trimmed = raw.trim();
            !trimmed.is_empty()
                && !matches!(trimmed.to_ascii_lowercase().as_str(), "0" | "false" | "no")
        }
        None => false,
    }
}

fn non_empty_trimmed(value: Option<String>) -> Option<String> {
    match value {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        None => None,
    }
}

fn non_empty_str(value: Option<&str>) -> Option<String> {
    match value {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        None => None,
    }
}

fn normalize_posthog_batch_endpoint(host: &str) -> String {
    let trimmed = host.trim().trim_end_matches('/');
    if trimmed.ends_with("/batch") {
        format!("{trimmed}/")
    } else {
        format!("{trimmed}/batch/")
    }
}

/// Computes a lowercase 64-char hex SHA-256 hash matching `packages/shared/src/telemetryId.ts`.
pub fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

async fn load_or_create_persisted_state(store: &CoreStore) -> PersistedTelemetryState {
    if let Ok(Some(value)) = store.get_setting_value(TELEMETRY_SETTING_KEY).await
        && let Ok(parsed) = serde_json::from_value::<PersistedTelemetryState>(value)
        && !parsed.install_id.trim().is_empty()
    {
        return parsed;
    }

    let fresh = PersistedTelemetryState {
        install_id: Uuid::new_v4().to_string(),
        consent: TelemetryConsent::Unset,
        consent_updated_at_ms: None,
    };
    if let Ok(encoded) = serde_json::to_value(&fresh)
        && let Err(err) = store
            .set_setting_value(TELEMETRY_SETTING_KEY, Some(&encoded))
            .await
    {
        warn!(error = %err, "failed to persist initial telemetry state");
    }
    fresh
}

fn build_http_client() -> Option<reqwest::Client> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    match reqwest::Client::builder()
        .user_agent(concat!("KingsCode/", env!("CARGO_PKG_VERSION")))
        .timeout(HTTP_TIMEOUT)
        .build()
    {
        Ok(client) => Some(client),
        Err(err) => {
            warn!(error = %err, "failed to build telemetry HTTP client");
            None
        }
    }
}

fn spawn_batch_worker(
    mut rx: mpsc::Receiver<WorkerCommand>,
    endpoint: Option<String>,
    api_key: Option<String>,
) {
    tokio::spawn(async move {
        let mut client: Option<reqwest::Client> = None;
        let mut buffer: Vec<PostHogEvent> = Vec::with_capacity(MAX_BATCH_SIZE);
        let mut interval = tokio::time::interval(FLUSH_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume the immediate initial tick.
        interval.tick().await;

        loop {
            tokio::select! {
                maybe_cmd = rx.recv() => {
                    match maybe_cmd {
                        Some(WorkerCommand::Track(event)) => {
                            buffer.push(event);
                            if buffer.len() >= MAX_BATCH_SIZE {
                                flush_buffer(&mut client, endpoint.as_deref(), api_key.as_deref(), &mut buffer).await;
                            }
                        }
                        Some(WorkerCommand::Flush(ack)) => {
                            flush_buffer(&mut client, endpoint.as_deref(), api_key.as_deref(), &mut buffer).await;
                            let _ = ack.send(());
                        }
                        Some(WorkerCommand::Shutdown(ack)) => {
                            while let Ok(cmd) = rx.try_recv() {
                                if let WorkerCommand::Track(event) = cmd {
                                    buffer.push(event);
                                }
                            }
                            flush_buffer(&mut client, endpoint.as_deref(), api_key.as_deref(), &mut buffer).await;
                            let _ = ack.send(());
                            break;
                        }
                        None => {
                            flush_buffer(&mut client, endpoint.as_deref(), api_key.as_deref(), &mut buffer).await;
                            break;
                        }
                    }
                }
                _ = interval.tick() => {
                    if !buffer.is_empty() {
                        flush_buffer(&mut client, endpoint.as_deref(), api_key.as_deref(), &mut buffer).await;
                    }
                }
            }
        }
    });
}

async fn flush_buffer(
    client_slot: &mut Option<reqwest::Client>,
    endpoint: Option<&str>,
    api_key: Option<&str>,
    buffer: &mut Vec<PostHogEvent>,
) {
    if buffer.is_empty() {
        return;
    }
    let batch = std::mem::take(buffer);
    let (Some(endpoint), Some(api_key)) = (endpoint, api_key) else {
        return;
    };
    if client_slot.is_none() {
        *client_slot = build_http_client();
    }
    let Some(client) = client_slot.as_ref() else {
        return;
    };

    let payload = PostHogBatchPayload {
        api_key: api_key.to_string(),
        batch,
    };
    let body = match serde_json::to_string(&payload) {
        Ok(encoded) => encoded,
        Err(err) => {
            debug!(error = %err, "failed to serialize telemetry batch");
            return;
        }
    };

    for attempt in 0..2 {
        match client
            .post(endpoint)
            .header("content-type", "application/json")
            .body(body.clone())
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => return,
            Ok(response) if response.status().is_server_error() && attempt == 0 => {
                debug!(status = %response.status(), "telemetry ingest server error; retrying once");
                tokio::time::sleep(RETRY_DELAY).await;
            }
            Ok(response) => {
                debug!(status = %response.status(), "telemetry ingest rejected batch; dropping");
                return;
            }
            Err(err) if attempt == 0 => {
                debug!(error = %err, "telemetry HTTP request failed; retrying once");
                tokio::time::sleep(RETRY_DELAY).await;
            }
            Err(err) => {
                debug!(error = %err, "telemetry HTTP retry failed; dropping batch");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use axum::Router;
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::routing::post;
    use kingscode_core::{CoreDb, CoreStore};
    use parking_lot::Mutex;
    use serde_json::Value;
    use tokio::net::TcpListener;

    use super::*;

    fn map_lookup(entries: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = entries
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |key: &str| map.get(key).cloned()
    }

    #[test]
    fn disabled_reason_follows_strict_override_precedence() {
        assert_eq!(
            resolve_disabled_reason(
                TelemetryConsent::OptedIn,
                true,
                map_lookup(&[("DO_NOT_TRACK", "1"), ("CI", "true")]),
            ),
            Some(TelemetryDisabledReason::EnvDoNotTrack)
        );
        assert_eq!(
            resolve_disabled_reason(
                TelemetryConsent::OptedIn,
                true,
                map_lookup(&[("KINGSCODE_TELEMETRY_ENABLED", "false")]),
            ),
            Some(TelemetryDisabledReason::EnvDisabled)
        );
        assert_eq!(
            resolve_disabled_reason(
                TelemetryConsent::OptedIn,
                true,
                map_lookup(&[("KINGSCODE_TELEMETRY_DISABLED", "1")]),
            ),
            Some(TelemetryDisabledReason::EnvDisabled)
        );
        assert_eq!(
            resolve_disabled_reason(
                TelemetryConsent::OptedIn,
                true,
                map_lookup(&[("GITHUB_ACTIONS", "true")]),
            ),
            Some(TelemetryDisabledReason::CiEnvironment)
        );
        assert_eq!(
            resolve_disabled_reason(TelemetryConsent::Unset, true, map_lookup(&[])),
            Some(TelemetryDisabledReason::ConsentUnset)
        );
        assert_eq!(
            resolve_disabled_reason(TelemetryConsent::OptedOut, true, map_lookup(&[])),
            Some(TelemetryDisabledReason::ConsentOptedOut)
        );
        assert_eq!(
            resolve_disabled_reason(TelemetryConsent::OptedIn, false, map_lookup(&[])),
            Some(TelemetryDisabledReason::NotConfigured)
        );
        assert_eq!(
            resolve_disabled_reason(TelemetryConsent::OptedIn, true, map_lookup(&[])),
            None
        );
    }

    #[test]
    fn sanitizers_strip_custom_agents_paths_and_unknown_values() {
        assert_eq!(sanitize_agent_id("claude-code"), "claude-code");
        assert_eq!(sanitize_agent_id("CODEX-ACP"), "codex-acp");
        assert_eq!(
            sanitize_agent_id("/usr/local/bin/my-secret-agent"),
            "custom"
        );

        assert_eq!(sanitize_model_name(None), "default");
        assert_eq!(
            sanitize_model_name(Some("claude-sonnet-4-5")),
            "claude-sonnet-4-5"
        );
        assert_eq!(
            sanitize_model_name(Some("openai/gpt-5.4")),
            "openai/gpt-5.4"
        );
        assert_eq!(
            sanitize_model_name(Some("/Users/alice/models/private.gguf")),
            "custom"
        );
        assert_eq!(sanitize_model_name(Some("~/private-model")), "custom");
        assert_eq!(sanitize_model_name(Some("user@example.com")), "custom");
        assert_eq!(sanitize_model_name(Some("model with spaces")), "custom");

        assert_eq!(sanitize_stop_reason("end_turn"), "end_turn");
        assert_eq!(sanitize_stop_reason("MAX_TOKENS"), "max_tokens");
        assert_eq!(sanitize_stop_reason("ENOENT: /Users/alice/repo"), "other");

        assert_eq!(
            sanitize_onboarding_step(Some("telemetry")),
            Some("telemetry")
        );
        assert_eq!(sanitize_onboarding_step(Some("/secret/path")), None);
        assert_eq!(
            sanitize_onboarding_mode(Some("first_run")),
            Some("first_run")
        );
        assert_eq!(sanitize_onboarding_mode(Some("replay")), Some("replay"));
        assert_eq!(sanitize_onboarding_mode(Some("other")), None);
    }

    #[test]
    fn sha256_hex_produces_lowercase_64_char_digest() {
        let digest = sha256_hex("kingscode-test");
        assert_eq!(digest.len(), 64);
        assert!(digest.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        assert_eq!(digest, sha256_hex("kingscode-test"));
    }

    async fn open_temp_store() -> (tempfile::TempDir, CoreStore) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("create tempdir: {err}"),
        };
        let db = match CoreDb::open(dir.path()).await {
            Ok(db) => db,
            Err(err) => panic!("open core db: {err}"),
        };
        (dir, CoreStore::new(db))
    }

    #[tokio::test]
    async fn install_id_persists_stably_and_defaults_to_strict_opt_in() {
        let (_dir, store) = open_temp_store().await;
        let cfg = TelemetryConfig {
            endpoint: Some("http://127.0.0.1:9/batch/".to_string()),
            api_key: Some("phc_test_key".to_string()),
            release_channel: "test".to_string(),
            env_override: None,
        };

        let first =
            TelemetryService::init_with_config(&store, "0.1.0".to_string(), cfg.clone()).await;
        let status = first.status();
        assert_eq!(status.consent, TelemetryConsent::Unset);
        assert!(!status.effective_enabled);
        assert_eq!(
            status.disabled_reason,
            Some(TelemetryDisabledReason::ConsentUnset)
        );
        assert_eq!(status.install_id_hash.len(), 64);

        let updated = match first.set_consent(&store, TelemetryConsent::OptedIn).await {
            Ok(s) => s,
            Err(err) => panic!("set_consent failed: {err}"),
        };
        assert_eq!(updated.consent, TelemetryConsent::OptedIn);
        assert!(updated.effective_enabled);
        assert_eq!(updated.disabled_reason, None);

        let reloaded = TelemetryService::init_with_config(&store, "0.1.0".to_string(), cfg).await;
        let reloaded_status = reloaded.status();
        assert_eq!(reloaded_status.install_id_hash, status.install_id_hash);
        assert_eq!(reloaded_status.consent, TelemetryConsent::OptedIn);
        assert!(reloaded_status.effective_enabled);
    }

    #[tokio::test]
    async fn batch_delivery_sends_nothing_before_opt_in_and_posts_posthog_batch_after_opt_in() {
        let (_dir, store) = open_temp_store().await;
        let received: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));

        let app = Router::new()
            .route(
                "/batch/",
                post(
                    |State(captured): State<Arc<Mutex<Vec<Value>>>>, body: String| async move {
                        if let Ok(json) = serde_json::from_str::<Value>(&body) {
                            captured.lock().push(json);
                        }
                        StatusCode::OK
                    },
                ),
            )
            .with_state(Arc::clone(&received));

        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => l,
            Err(err) => panic!("bind mock telemetry listener: {err}"),
        };
        let addr = match listener.local_addr() {
            Ok(a) => a,
            Err(err) => panic!("read mock listener addr: {err}"),
        };
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let cfg = TelemetryConfig {
            endpoint: Some(format!("http://127.0.0.1:{}/batch/", addr.port())),
            api_key: Some("phc_test_key".to_string()),
            release_channel: "test".to_string(),
            env_override: None,
        };
        let service = TelemetryService::init_with_config(&store, "0.1.0".to_string(), cfg).await;

        // Strict opt-in: events before opt-in are dropped and never hit the wire.
        assert!(!service.track(TelemetryEvent::FeatureUsed {
            feature: "checkpoint_rollback"
        }));
        service.flush().await;
        assert!(received.lock().is_empty());

        // Opting out also sends nothing.
        if let Err(err) = service
            .set_consent(&store, TelemetryConsent::OptedOut)
            .await
        {
            panic!("set_consent opted_out failed: {err}");
        }
        assert!(!service.track(TelemetryEvent::FeatureUsed {
            feature: "git_commit"
        }));
        service.flush().await;
        assert!(received.lock().is_empty());

        // Opting in enables PostHog-compatible /batch/ delivery.
        let status = match service.set_consent(&store, TelemetryConsent::OptedIn).await {
            Ok(s) => s,
            Err(err) => panic!("set_consent opted_in failed: {err}"),
        };
        assert!(service.track(TelemetryEvent::FeatureUsed {
            feature: "checkpoint_rollback"
        }));
        service.flush().await;

        let payloads = received.lock().clone();
        assert_eq!(payloads.len(), 1);
        let Some(first_payload) = payloads.first() else {
            panic!("expected one batch payload");
        };
        assert_eq!(
            first_payload.get("api_key").and_then(Value::as_str),
            Some("phc_test_key")
        );
        let Some(batch) = first_payload.get("batch").and_then(Value::as_array) else {
            panic!("expected batch array in payload");
        };
        assert_eq!(batch.len(), 1);
        let Some(event) = batch.first() else {
            panic!("expected one event in batch");
        };
        assert_eq!(
            event.get("event").and_then(Value::as_str),
            Some("feature.used")
        );
        assert_eq!(
            event.get("distinct_id").and_then(Value::as_str),
            Some(status.install_id_hash.as_str())
        );
        assert_eq!(
            event
                .get("properties")
                .and_then(|props| props.get("$process_person_profile"))
                .and_then(Value::as_bool),
            Some(false)
        );
        assert_eq!(
            event
                .get("properties")
                .and_then(|props| props.get("feature"))
                .and_then(Value::as_str),
            Some("checkpoint_rollback")
        );

        service.flush_and_shutdown().await;
        server_task.abort();
    }
}
