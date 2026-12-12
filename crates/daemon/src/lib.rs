//! Embedded Axum HTTP + WebSocket daemon coordinating `crates/core`,
//! `crates/env`, and `crates/agents` with strict loopback/token/origin security.

pub mod agent_sessions;
pub mod app_icon;
pub mod auth;
pub mod auth_http;
pub mod auth_scope;
pub mod automation_engine;
pub mod automation_events;
pub mod automation_hub;
pub mod automation_rpc;
pub mod background;
mod bot_home;
mod bot_preamble;
pub mod bot_rpc;
mod bot_runner;
mod bot_templates;
pub mod diagnostics;
pub mod exposure;
pub mod filesystem_rpc;
pub mod git_rpc;
pub mod host_resources;
pub mod http;
pub mod keybindings_file;
pub mod local_servers;
pub mod lock;
pub mod mcp;
pub mod middleware;
pub mod native_child_work;
pub mod notifications;
mod outbound_notifications;
mod peer_access;
mod peer_identity;
mod peer_links;
mod peer_thread_http;
pub mod pr_rpc;
mod preview;
pub mod preview_rpc;
pub mod preview_stream;
pub mod project_folders;
pub mod pty_rpc;
pub mod scheduler;
mod scratch;
pub mod storage_cleanup;
pub mod subagent_completion;
pub mod telemetry;
pub mod turn_wait;
pub mod usage_limit_resume;
pub mod web_ui;
pub mod webhooks;
pub mod workflows;
pub mod ws;

/// The stdio front for the MCP server, run by the app binary for ACP agents without HTTP MCP.
pub use kingscode_agents::mcp_stdio_bridge;
pub use kingscode_core::MachineKind;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware as axum_middleware;
use axum::routing::{any, get, post};
use kingscode_agents::{
    AgentManager, CheckpointFuture, PostCheckpointOutcome, PreCheckpointOutcome, TurnCheckpointHook,
};
use kingscode_browser::BrowserManager;
use kingscode_core::{CoreDb, CoreError, CoreStore, reconcile_on_startup};
use kingscode_env::EnvResolver;
use kingscode_git::{
    CheckpointCaptureResult, CloneJobManager, GitRunner, PrStatusCache, SetupScriptRunner,
    WorkspaceWatcher, capture_checkpoint, compute_checkpoint_files,
};
use kingscode_protocol::{CheckpointFileSummary, DaemonBootstrap, PROTOCOL_VERSION, SystemInfo};
use kingscode_pty::PtyManager;
use kingscode_usage::UsageService;
use parking_lot::Mutex;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::auth::LaunchToken;
use crate::lock::DaemonLock;
use crate::middleware::{default_allowed_origins, host_and_origin_guard};

/// Errors produced by daemon startup, locking, or runtime operations.
#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("another KingsCode instance already holds lock {0}")]
    AlreadyRunning(String),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("core persistence error: {0}")]
    Core(#[from] CoreError),
    #[error("internal error: {0}")]
    Internal(String),
}

/// Configuration for starting the KingsCode daemon.
#[derive(Clone)]
pub struct DaemonConfig {
    pub data_dir: PathBuf,
    pub app_version: String,
    pub extra_allowed_origins: Vec<String>,
    pub ws_auth_timeout_ms: u64,
    pub active_turns_hook: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    /// How ACP agents without HTTP MCP start the MCP stdio bridge. `None` leaves those agents
    /// without KingsCode's tools.
    pub mcp_stdio_bridge: Option<mcp_stdio_bridge::StdioBridgeCommand>,
    /// Machine classification persisted on first boot (`"desktop"` or `"server"`).
    pub machine_kind: MachineKind,
    /// Optional default display label used only when creating `environment_meta` on first boot.
    pub label: Option<String>,
    /// Public reverse-proxy hostnames allowed in `remote-reachable` mode (e.g. CLI `--public-host`).
    pub public_hosts: Vec<String>,
    /// Exposure mode to apply and persist instead of restoring the saved mode at startup.
    pub exposure_override: Option<exposure::ExposureMode>,
    /// LAN port to bind and persist when applying a LAN exposure override.
    pub lan_port_override: Option<u16>,
    /// Built web UI (`apps/web/dist`) served by the daemon itself. `None` keeps the daemon
    /// API-only, which is what the desktop app uses because Tauri serves its own UI.
    pub web_dir: Option<PathBuf>,
}

impl DaemonConfig {
    pub fn new(data_dir: PathBuf, app_version: impl Into<String>) -> Self {
        Self {
            data_dir,
            app_version: app_version.into(),
            extra_allowed_origins: Vec::new(),
            ws_auth_timeout_ms: 5_000,
            active_turns_hook: None,
            mcp_stdio_bridge: None,
            machine_kind: MachineKind::Desktop,
            label: None,
            public_hosts: Vec::new(),
            exposure_override: None,
            lan_port_override: None,
            web_dir: None,
        }
    }
}

/// Shared runtime state held by the daemon and Tauri IPC handlers.
pub struct DaemonState {
    pub port: u16,
    pub listen_addr: std::net::SocketAddr,
    pub expected_host: String,
    pub allowed_origins: HashSet<String>,
    pub token: LaunchToken,
    pub auth: auth::AuthRuntime,
    pub exposure: exposure::ExposureState,
    pub data_dir: PathBuf,
    pub app_version: String,
    /// Built web UI served by the daemon; mirrors `DaemonConfig::web_dir`.
    pub web_dir: Option<PathBuf>,
    pub environment_id: String,
    pub environment_label: String,
    pub machine_kind: String,
    pub ws_auth_timeout_ms: u64,
    pub store: CoreStore,
    pub env_resolver: Arc<EnvResolver>,
    pub agent_manager: Arc<AgentManager>,
    pub git_runner: Arc<GitRunner>,
    pub setup_runner: Arc<SetupScriptRunner>,
    pub clone_manager: Arc<CloneJobManager>,
    pub workspace_watcher: Arc<WorkspaceWatcher>,
    /// Deduplicates `diff::status` computations across subscribers watching the same worktree.
    pub git_status_hub: Arc<git_rpc::GitStatusHub>,
    pub pr_status_cache: Arc<PrStatusCache>,
    pub pty_manager: Arc<PtyManager>,
    /// Usage page totals scanned from local agent transcripts.
    pub usage: UsageService,
    pub upload_tokens: Mutex<HashMap<String, http::PendingUploadToken>>,
    pub asset_tokens: Mutex<HashMap<String, http::AssetAccessToken>>,
    /// Daemon-hosted headless Chromium server browser shared across agents and UI viewers.
    pub browser: Arc<BrowserManager>,
    pub shutting_down: AtomicBool,
    /// Keeps the computer awake while agents work (Settings → Maintenance).
    pub sleep_inhibitor: Arc<background::SleepInhibitor>,
    /// Power state and pause reasons for background work.
    pub background: background::BackgroundState,
    /// KingsCode's own MCP server: per-session tokens and open secret requests.
    pub mcp: mcp::McpHub,
    /// Identity-checked peer transport and local credential-generation coordination.
    pub(crate) peer_links: peer_links::PeerLinks,
    pub(crate) peer_identity: peer_identity::PeerIdentity,
    /// On-demand poller for local dev servers attributed to threads.
    pub local_servers: Arc<local_servers::LocalServerMonitor>,
    /// Anonymous opt-in telemetry service (strictly off until opted in).
    pub telemetry: Arc<telemetry::TelemetryService>,
    /// The feed of scheduled task, automation, and workflow changes.
    pub automation_hub: Arc<automation_hub::AutomationHub>,
    /// Agents (and agent models) a bot run found at their usage limit, and when each limit
    /// resets (epoch ms), so later runs go straight to a backup instead of hitting it again.
    pub bot_agent_limits: Mutex<HashMap<String, i64>>,
    /// Delegated subagent child thread IDs whose parent is currently blocked inside
    /// `delegate_task(mode = "wait")`. While present, `subagent_completion` defers automatic wake
    /// delivery because the blocking tool call returns the child's result directly.
    pub(crate) waited_subagents: Mutex<HashSet<String>>,
    /// Scheduled tasks and workflows, installed just after the state is built, since they hold
    /// it only weakly.
    pub services: ServiceHooks,
}

/// The scheduling/automation services, installed after the state exists.
#[derive(Default)]
pub struct ServiceHooks(Arc<Mutex<Option<Arc<Services>>>>);

/// The long-lived services that act on the daemon.
pub struct Services {
    pub scheduler: scheduler::TaskScheduler,
    pub workflows: workflows::WorkflowService,
}

impl ServiceHooks {
    pub fn install(&self, services: Services) {
        *self.0.lock() = Some(Arc::new(services));
    }

    pub fn get(&self) -> Option<Arc<Services>> {
        self.0.lock().clone()
    }
}

impl DaemonState {
    /// The installed services; every RPC and loop runs after startup installed them.
    pub fn services(&self) -> Arc<Services> {
        match self.services.get() {
            Some(services) => services,
            None => panic!("daemon services are not installed"),
        }
    }
}

impl DaemonState {
    /// Supplies a discovery snapshot for integration tests. No daemon route exposes this.
    #[doc(hidden)]
    pub fn set_preview_servers_for_tests(
        &self,
        servers: Vec<kingscode_protocol::DiscoveredLocalServerInfo>,
    ) {
        self.auth.previews.set_discovered_for_tests(servers);
    }

    pub fn bootstrap(&self) -> DaemonBootstrap {
        DaemonBootstrap {
            ws_url: format!("ws://{}/ws", self.listen_addr),
            http_url: format!("http://{}", self.listen_addr),
            token: self.token.as_str().to_string(),
        }
    }

    pub fn system_info(&self) -> SystemInfo {
        SystemInfo {
            environment_id: self.environment_id.clone(),
            app_name: "KingsCode".to_string(),
            version: self.app_version.clone(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            protocol_version: PROTOCOL_VERSION,
            data_dir: self.data_dir.to_string_lossy().into_owned(),
            new_projects_root: Some(new_projects_root().to_string_lossy().into_owned()),
        }
    }
}

/// Where "New project" creates projects when no folder is given: a visible folder in the
/// user's home, so new projects are easy to find outside KingsCode.
pub(crate) fn new_projects_root() -> std::path::PathBuf {
    kingscode_git::workspace_fs::expand_tilde("~/KingsCode Projects")
}

/// Builds the full Axum router with Host/Origin/auth/scope security middleware.
pub fn build_router(state: Arc<DaemonState>) -> Router {
    let api_read_router = Router::new()
        .route("/health", get(http::health_handler))
        .route("/system/info", get(http::system_info_handler))
        .route("/system/env-health", get(http::env_health_handler))
        .route("/blobs/{blob_id}", get(http::blob_get_handler))
        .route_layer(axum_middleware::from_fn_with_state(
            auth_scope::AuthScope::OrchestrationRead,
            auth::require_scope_middleware,
        ));

    let api_operate_router = Router::new()
        .route(
            "/attachments",
            post(http::attachments_upload_bearer_handler)
                .layer(DefaultBodyLimit::max(http::MAX_FILE_ATTACHMENT_BYTES)),
        )
        .route_layer(axum_middleware::from_fn_with_state(
            auth_scope::AuthScope::OrchestrationOperate,
            auth::require_scope_middleware,
        ));

    let api_access_read_router = Router::new()
        .route("/auth/clients", get(auth_http::list_clients_handler))
        .route(
            "/auth/push-token",
            post(auth_http::register_push_token).delete(auth_http::unregister_push_token),
        )
        .route(
            "/auth/live-activity",
            post(auth_http::register_live_activity).delete(auth_http::unregister_live_activity),
        )
        .route(
            "/exposure/endpoints",
            get(auth_http::exposure_endpoints_handler),
        )
        .route_layer(axum_middleware::from_fn_with_state(
            auth_scope::AuthScope::AccessRead,
            auth::require_scope_middleware,
        ));

    let api_access_write_router = Router::new()
        .route(
            "/auth/pairing-token",
            post(auth_http::create_pairing_token_handler),
        )
        .route(
            "/auth/pairing-links/revoke",
            post(auth_http::revoke_pairing_link_handler),
        )
        .route(
            "/auth/clients/revoke",
            post(auth_http::revoke_client_handler),
        )
        .route(
            "/auth/clients/revoke-others",
            post(auth_http::revoke_other_clients_handler),
        )
        .route_layer(axum_middleware::from_fn_with_state(
            auth_scope::AuthScope::AccessWrite,
            auth::require_scope_middleware,
        ));

    let api_authed_router = Router::new()
        .route(
            "/auth/websocket-ticket",
            post(auth_http::websocket_ticket_handler),
        )
        .route(
            "/auth/websocket-ticket/{use}",
            post(auth_http::websocket_ticket_for_use_handler),
        )
        .merge(api_read_router)
        .merge(api_operate_router)
        .merge(api_access_read_router)
        .merge(api_access_write_router)
        .route_layer(axum_middleware::from_fn_with_state(
            Arc::clone(&state),
            auth::require_auth,
        ));

    let api_public_auth_router = Router::new()
        .route("/auth/session", get(auth_http::session_handler))
        .route(
            "/auth/browser-session",
            post(auth_http::browser_session_handler),
        )
        .route("/auth/logout", post(auth_http::logout_handler));

    let api_router = api_public_auth_router.merge(api_authed_router);

    let root_read_router = Router::new()
        .route("/blobs/{blob_id}", get(http::blob_get_handler))
        .route_layer(axum_middleware::from_fn_with_state(
            auth_scope::AuthScope::OrchestrationRead,
            auth::require_scope_middleware,
        ));

    let root_operate_router = Router::new()
        .route(
            "/attachments",
            post(http::attachments_upload_bearer_handler)
                .layer(DefaultBodyLimit::max(http::MAX_FILE_ATTACHMENT_BYTES)),
        )
        .route_layer(axum_middleware::from_fn_with_state(
            auth_scope::AuthScope::OrchestrationOperate,
            auth::require_scope_middleware,
        ));

    let root_bearer_router = root_read_router.merge(root_operate_router).route_layer(
        axum_middleware::from_fn_with_state(Arc::clone(&state), auth::require_auth),
    );

    #[allow(unused_mut)]
    let mut app = Router::new()
        .route("/ws", get(ws::ws_upgrade_handler))
        .route(
            "/api/preview-tunnel/{token}",
            get(preview::tunnel_handler).layer(axum_middleware::from_fn_with_state(
                Arc::clone(&state),
                auth::require_auth,
            )),
        )
        .route(preview::PROXY_ROOT_PATTERN, any(preview::proxy_handler))
        .route(preview::PROXY_PATH_PATTERN, any(preview::proxy_handler))
        .route("/oauth/token", post(auth_http::oauth_token_handler))
        .route(
            "/.well-known/t3/environment",
            get(http::environment_descriptor_handler),
        )
        .route(
            "/api/attachments/upload/{token}",
            post(http::attachment_upload_with_token_handler)
                .layer(DefaultBodyLimit::max(http::MAX_FILE_ATTACHMENT_BYTES)),
        )
        .route(
            "/api/assets/{token}/{filename}",
            get(http::asset_get_handler),
        )
        .route("/api/preview-stream/ws", get(preview_stream::ws_handler))
        .route(
            "/api/preview-stream/upload",
            post(preview_stream::upload_handler)
                .layer(DefaultBodyLimit::max(http::MAX_FILE_ATTACHMENT_BYTES)),
        )
        .route(
            "/api/preview-stream/download",
            get(preview_stream::download_handler),
        )
        .route("/mcp", mcp::route())
        .route("/api/links/thread/stream", get(peer_thread_http::stream))
        .route("/api/links/thread/history", get(peer_thread_http::history))
        .route("/api/links/thread/item", get(peer_thread_http::item))
        .route(
            "/api/peer-link/client-pairing",
            post(peer_thread_http::client_pairing),
        )
        // Webhook callers are scripts and services, not the app: the URL token authenticates.
        .route(
            "/hooks/scheduled-tasks/{token}",
            post(webhooks::webhook_handler)
                .layer(DefaultBodyLimit::max(webhooks::MAX_WEBHOOK_BODY_BYTES)),
        )
        .merge(root_bearer_router)
        .nest("/api", api_router);

    #[cfg(feature = "test-bootstrap")]
    {
        app = app.route("/__test_bootstrap", get(http::test_bootstrap_handler));
    }

    // Serve the built web UI from the daemon itself when configured. Without `index.html` there
    // is nothing to fall back to, so stay API-only rather than 500 on every unknown path.
    if let Some(web_dir) = state.web_dir.clone() {
        if web_ui::has_index_html(&web_dir) {
            app = app.fallback_service(web_ui::service(web_dir));
        } else {
            warn!(
                dir = %web_dir.display(),
                "web UI directory has no index.html; serving the API only"
            );
        }
    }

    app.layer(axum_middleware::from_fn_with_state(
        Arc::clone(&state),
        host_and_origin_guard,
    ))
    .with_state(state)
}

/// Handle to a running KingsCode daemon supporting deterministic graceful shutdown.
pub struct DaemonHandle {
    state: Arc<DaemonState>,
    lock: Mutex<Option<DaemonLock>>,
    shutdown_tx: Mutex<Option<oneshot::Sender<()>>>,
    server_task: Mutex<Option<JoinHandle<()>>>,
    outbound_notifications_task: Mutex<Option<JoinHandle<()>>>,
}

impl DaemonHandle {
    /// Starts the daemon on a pre-bound loopback `TcpListener`.
    ///
    /// Acquires `daemon.lock` BEFORE opening SQLite or running startup reconciliation.
    pub async fn start(
        listener: TcpListener,
        config: DaemonConfig,
    ) -> Result<Arc<Self>, DaemonError> {
        let local_addr = match listener.local_addr() {
            Ok(addr) => addr,
            Err(err) => return Err(DaemonError::Io(format!("read listener local_addr: {err}"))),
        };
        let port = local_addr.port();

        let lock = match DaemonLock::acquire(&config.data_dir) {
            Ok(lock) => lock,
            Err(err) => return Err(err),
        };

        let db = match CoreDb::open(&config.data_dir).await {
            Ok(db) => db,
            Err(err) => {
                lock.release();
                return Err(DaemonError::Core(err));
            }
        };

        let store = CoreStore::new(db);
        let default_label = match config
            .label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
        {
            Some(label) => label.to_string(),
            None => default_environment_label(),
        };
        let env_meta = match store
            .load_or_create_environment_meta(&default_label, config.machine_kind)
            .await
        {
            Ok(meta) => meta,
            Err(err) => {
                lock.release();
                return Err(DaemonError::Core(err));
            }
        };
        let peer_identity = match peer_identity::PeerIdentity::load_or_create(&store).await {
            Ok(identity) => identity,
            Err(err) => {
                lock.release();
                return Err(err);
            }
        };
        // Read before reconciliation marks crashed turns interrupted.
        let threads_to_continue = background::threads_to_continue(&store).await;
        if let Err(err) = reconcile_on_startup(&store).await {
            warn!(error = %err, "startup crash reconciliation reported an error");
        }
        if let Err(err) = store.recover_interrupted_peer_link_requests().await {
            lock.release();
            return Err(DaemonError::Core(err));
        }
        // Runs a crash left "running" become failed, so they neither block the task nor linger.
        match store.reconcile_scheduled_runs().await {
            Ok(0) => {}
            Ok(stranded) => warn!(stranded, "marked interrupted scheduled runs as failed"),
            Err(err) => warn!(error = %err, "could not reconcile scheduled runs"),
        }
        match store.reconcile_automation_runs().await {
            Ok(0) => {}
            Ok(stranded) => info!(stranded, "marked interrupted automation runs as failed"),
            Err(err) => warn!(error = %err, "could not reconcile automation runs"),
        }
        match store.reconcile_bot_runs().await {
            Ok(0) => {}
            Ok(stranded) => info!(stranded, "marked interrupted bot runs as failed"),
            Err(err) => warn!(error = %err, "could not reconcile bot runs"),
        }

        let settings = match store.get_settings().await {
            Ok(s) => s,
            Err(err) => {
                warn!(error = %err, "failed to load persisted settings; using defaults");
                kingscode_protocol::AppSettings::default()
            }
        };

        let env_resolver = EnvResolver::new(config.data_dir.clone(), settings.acp_agents);
        env_resolver.spawn_background_refresh();

        let git_runner = Arc::new(GitRunner::new());
        let workspace_watcher = Arc::new(WorkspaceWatcher::new());
        let sleep_inhibitor = Arc::new(background::SleepInhibitor::new());
        let inhibitor_hook = Arc::clone(&sleep_inhibitor);
        let desktop_hook = config.active_turns_hook;
        let active_turns_hook: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(move |active| {
            inhibitor_hook.set_active_turns(active);
            if let Some(hook) = desktop_hook.as_ref() {
                hook(active);
            }
        });
        let agent_manager = AgentManager::new(
            store.clone(),
            Arc::clone(&env_resolver),
            Some(active_turns_hook),
        )
        .with_checkpoint_hook(Arc::new(DaemonCheckpointHook {
            git_runner: Arc::clone(&git_runner),
            workspace_watcher: Arc::clone(&workspace_watcher),
        }));

        let token = match LaunchToken::generate() {
            Ok(tok) => tok,
            Err(err) => {
                lock.release();
                return Err(err);
            }
        };

        let pty_manager = PtyManager::new(store.clone(), Arc::clone(&env_resolver));

        let usage = UsageService::new(config.data_dir.clone());
        let browser = BrowserManager::new(config.data_dir.clone());

        let mcp = mcp::McpHub::new(
            port,
            &config.data_dir,
            store.clone(),
            config.mcp_stdio_bridge.clone(),
        );
        agent_manager.set_mcp_provider(mcp.provider());

        let telemetry =
            Arc::new(telemetry::TelemetryService::init(&store, &config.app_version).await);

        // The workflow service keeps its own handles, since the state below owns it.
        let workflow_store = store.clone();
        let workflow_agents = Arc::clone(&agent_manager);
        let workflow_data_dir = config.data_dir.clone();
        let hub = Arc::new(automation_hub::AutomationHub::new());

        let web_ui_enabled = config
            .web_dir
            .as_deref()
            .is_some_and(web_ui::has_index_html);
        let mut allowed_origins = default_allowed_origins(&config.extra_allowed_origins);
        // A page served by the daemon is same-origin: its fetch POSTs and WebSocket handshakes
        // send the daemon's own loopback Origin. Accept those only while the web UI is enabled.
        if web_ui_enabled {
            for origin in [
                format!("http://{local_addr}"),
                format!("http://127.0.0.1:{port}"),
                format!("http://localhost:{port}"),
                format!("http://[::1]:{port}"),
            ] {
                allowed_origins.insert(origin);
            }
        }
        let exposure = exposure::ExposureState::from_meta(
            &env_meta,
            local_addr,
            allowed_origins.clone(),
            &config.public_hosts,
            Some(default_environment_label()),
        );

        let state = Arc::new(DaemonState {
            port,
            listen_addr: local_addr,
            expected_host: local_addr.to_string(),
            allowed_origins,
            token,
            auth: auth::AuthRuntime::new(),
            exposure,
            data_dir: config.data_dir,
            app_version: config.app_version,
            web_dir: config.web_dir.clone(),
            environment_id: env_meta.environment_id,
            environment_label: env_meta.label,
            machine_kind: env_meta.machine_kind,
            ws_auth_timeout_ms: config.ws_auth_timeout_ms,
            store,
            env_resolver,
            agent_manager,
            git_runner,
            setup_runner: Arc::new(SetupScriptRunner::new()),
            clone_manager: Arc::new(CloneJobManager::new()),
            workspace_watcher,
            git_status_hub: Arc::new(git_rpc::GitStatusHub::new()),
            pr_status_cache: Arc::new(PrStatusCache::new()),
            pty_manager,
            usage,
            upload_tokens: Mutex::new(HashMap::new()),
            asset_tokens: Mutex::new(HashMap::new()),
            browser,
            shutting_down: AtomicBool::new(false),
            sleep_inhibitor,
            background: background::BackgroundState::default(),
            mcp,
            peer_links: peer_links::PeerLinks::new(),
            peer_identity,
            local_servers: Arc::new(local_servers::LocalServerMonitor::new()),
            telemetry,
            automation_hub: hub,
            bot_agent_limits: Mutex::new(HashMap::new()),
            waited_subagents: Mutex::new(HashSet::new()),
            services: ServiceHooks::default(),
        });
        // The services act on the daemon through a weak reference, so the daemon can own them.
        let services = Services {
            scheduler: scheduler::TaskScheduler::new(
                Arc::downgrade(&state),
                scheduler::SchedulerTiming::default(),
                now_ms(),
            ),
            workflows: workflows::WorkflowService::new(
                Arc::downgrade(&state),
                workflow_store,
                workflow_agents,
                workflow_data_dir,
            ),
        };
        state.services.install(services);
        if let Err(err) =
            exposure::start_exposure(&state, config.exposure_override, config.lan_port_override)
                .await
        {
            return Err(DaemonError::Internal(err));
        }
        let outbound_notifications_task = outbound_notifications::spawn(&state);
        scheduler::spawn_scheduler_loop(Arc::clone(&state));
        workflows::spawn_workflow_loop(Arc::clone(&state));
        automation_events::spawn_automation_event_loops(Arc::clone(&state));
        local_servers::spawn_local_server_poller(Arc::clone(&state));
        mcp::spawn_turn_end_watcher(Arc::clone(&state));
        subagent_completion::spawn_subagent_completion_watcher(Arc::clone(&state));
        telemetry::spawn_turn_telemetry_watcher(Arc::clone(&state));
        telemetry::spawn_app_started_event(Arc::clone(&state));
        background::apply_ui_settings(&state).await;
        background::spawn_background_loops(Arc::clone(&state));
        background::spawn_idle_compaction_loop(Arc::clone(&state));
        http::spawn_capability_token_sweeper(Arc::clone(&state));
        storage_cleanup::spawn_daily_cleanup(Arc::clone(&state));
        background::spawn_restart_continuation(Arc::clone(&state), threads_to_continue);
        usage_limit_resume::spawn_usage_limit_resume_loop(Arc::clone(&state));
        let router = build_router(Arc::clone(&state));
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let server_task = tokio::spawn(async move {
            let server = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            if let Err(err) = server.await {
                warn!(error = %err, "daemon HTTP/WS server exited with error");
            }
        });

        info!(port, "KingsCode daemon listening on loopback");

        Ok(Arc::new(Self {
            state,
            lock: Mutex::new(Some(lock)),
            shutdown_tx: Mutex::new(Some(shutdown_tx)),
            server_task: Mutex::new(Some(server_task)),
            outbound_notifications_task: Mutex::new(Some(outbound_notifications_task)),
        }))
    }

    pub fn state(&self) -> &Arc<DaemonState> {
        &self.state
    }

    pub fn bootstrap(&self) -> DaemonBootstrap {
        self.state.bootstrap()
    }

    /// Executes the deterministic bounded teardown sequence:
    /// 1. Reject new RPCs / turn starts.
    /// 2. Shut down all running agent sessions (cancel + stdin EOF + PGID escalation).
    /// 3. Stop HTTP/WS server.
    /// 4. Checkpoint SQLite WAL (`TRUNCATE`) + optimize + close pools.
    /// 5. Release `daemon.lock`.
    pub async fn shutdown(&self) {
        if self.state.shutting_down.swap(true, Ordering::SeqCst) {
            return;
        }
        let outbound_notifications_task = self.outbound_notifications_task.lock().take();
        if let Some(task) = outbound_notifications_task {
            task.abort();
            let _ = task.await;
        }
        self.state.auth.previews.clear();

        background::record_threads_to_continue(&self.state.store).await;
        self.state.pty_manager.shutdown_all().await;
        self.state.agent_manager.shutdown_all().await;
        self.state.browser.shutdown().await;
        self.state.mcp.secrets.purge_files();
        self.state.sleep_inhibitor.set_active_turns(0);
        self.state.setup_runner.shutdown_all().await;
        self.state.clone_manager.shutdown_all().await;
        self.state.git_status_hub.shutdown_all();
        self.state.workspace_watcher.shutdown_all();
        self.state.telemetry.flush_and_shutdown().await;
        self.state.exposure.shutdown().await;

        let tx_opt = self.shutdown_tx.lock().take();
        if let Some(tx) = tx_opt {
            let _ = tx.send(());
        }

        let task_opt = self.server_task.lock().take();
        if let Some(task) = task_opt {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), task).await;
        }

        // A scheduled run still in flight is interrupted here; the next start's
        // `reconcile_scheduled_runs` marks it failed ("interrupted by restart"), so nothing is
        // lost and nothing double-runs.

        if let Err(err) = self.state.store.db().checkpoint_and_optimize().await {
            warn!(error = %err, "failed to checkpoint SQLite during shutdown");
        }
        self.state.store.db().close().await;

        let lock_opt = self.lock.lock().take();
        if let Some(lock) = lock_opt {
            lock.release();
        }
    }
}

/// Git snapshots around every agent turn, pinned under
/// `refs/kingscode/checkpoints/<thread_id>/<turn_id>/{pre,post}`. Directories outside a Git
/// repository record nothing.
struct DaemonCheckpointHook {
    git_runner: Arc<GitRunner>,
    workspace_watcher: Arc<WorkspaceWatcher>,
}

/// One checkpoint capture as stored on a turn.
struct StageCapture {
    commit_sha: Option<String>,
    ref_name: Option<String>,
    head_sha: Option<String>,
    index_tree_sha: Option<String>,
    status: String,
    warning: Option<String>,
}

impl StageCapture {
    fn without_commit(status: &str, warning: String) -> Self {
        Self {
            commit_sha: None,
            ref_name: None,
            head_sha: None,
            index_tree_sha: None,
            status: status.to_string(),
            warning: Some(warning),
        }
    }
}

/// Captures one checkpoint; `None` outside a Git repository.
async fn capture_stage(
    git_runner: &GitRunner,
    workspace_watcher: &WorkspaceWatcher,
    cwd: &Path,
    thread_id: &str,
    ref_suffix: &str,
) -> Option<StageCapture> {
    match capture_checkpoint(
        git_runner,
        Some(workspace_watcher),
        cwd,
        thread_id,
        ref_suffix,
    )
    .await
    {
        Ok(CheckpointCaptureResult::Captured {
            head_sha,
            index_tree_sha,
            commit_sha,
            ref_name,
            warning,
        }) => Some(StageCapture {
            commit_sha: Some(commit_sha),
            ref_name: Some(ref_name),
            head_sha,
            index_tree_sha,
            status: "captured".to_string(),
            warning,
        }),
        Ok(CheckpointCaptureResult::Aborted { reason, .. }) => {
            Some(StageCapture::without_commit("aborted", reason))
        }
        Ok(CheckpointCaptureResult::Skipped { .. }) => None,
        Err(err) => {
            warn!(thread_id = %thread_id, error = %err, "checkpoint capture failed");
            Some(StageCapture::without_commit(
                "failed",
                format!("Checkpoint failed: {err}"),
            ))
        }
    }
}

impl TurnCheckpointHook for DaemonCheckpointHook {
    fn before_turn(
        &self,
        thread_id: String,
        turn_id: String,
        cwd: PathBuf,
    ) -> CheckpointFuture<PreCheckpointOutcome> {
        let git_runner = Arc::clone(&self.git_runner);
        let workspace_watcher = Arc::clone(&self.workspace_watcher);
        Box::pin(async move {
            let suffix = format!("{turn_id}/pre");
            let Some(capture) =
                capture_stage(&git_runner, &workspace_watcher, &cwd, &thread_id, &suffix).await
            else {
                return None;
            };
            Some(PreCheckpointOutcome {
                head_sha: capture.head_sha,
                pre_commit_sha: capture.commit_sha,
                pre_index_sha: capture.index_tree_sha,
                pre_ref: capture.ref_name,
                status: capture.status,
                warning: capture.warning,
            })
        })
    }

    fn after_turn(
        &self,
        thread_id: String,
        turn_id: String,
        cwd: PathBuf,
        pre_commit_sha: Option<String>,
    ) -> CheckpointFuture<PostCheckpointOutcome> {
        let git_runner = Arc::clone(&self.git_runner);
        let workspace_watcher = Arc::clone(&self.workspace_watcher);
        Box::pin(async move {
            let suffix = format!("{turn_id}/post");
            let Some(capture) =
                capture_stage(&git_runner, &workspace_watcher, &cwd, &thread_id, &suffix).await
            else {
                return None;
            };
            let mut warning = capture.warning;
            let mut files = Vec::new();
            if let (Some(pre), Some(post)) =
                (pre_commit_sha.as_deref(), capture.commit_sha.as_deref())
            {
                match compute_checkpoint_files(&git_runner, &cwd, pre, post).await {
                    Ok(changed) => {
                        files = changed
                            .into_iter()
                            .map(|file| CheckpointFileSummary {
                                path: file.path,
                                kind: file.kind,
                                additions: file.additions,
                                deletions: file.deletions,
                            })
                            .collect();
                    }
                    Err(err) => {
                        if warning.is_none() {
                            warning = Some(format!("Could not list changed files: {err}"));
                        }
                    }
                }
            }
            Some(PostCheckpointOutcome {
                post_commit_sha: capture.commit_sha,
                post_ref: capture.ref_name,
                files,
                status: capture.status,
                warning,
            })
        })
    }
}

/// Milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> i64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(dur) => match i64::try_from(dur.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

/// Normalizes a candidate hostname into a display label, stripping macOS's `.local` suffix.
fn normalize_hostname(raw: &str, strip_macos_local_suffix: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cleaned = if strip_macos_local_suffix {
        match trimmed.strip_suffix(".local") {
            Some(prefix) if !prefix.is_empty() => prefix,
            _ => trimmed,
        }
    } else {
        trimmed
    };
    Some(cleaned.to_string())
}

/// Resolves the default environment label from the OS hostname, falling back to
/// `HOSTNAME`/`COMPUTERNAME` and finally `"KingsCode"`.
fn default_environment_label() -> String {
    let strip_local = cfg!(target_os = "macos");
    if let Some(host) =
        sysinfo::System::host_name().and_then(|raw| normalize_hostname(&raw, strip_local))
    {
        return host;
    }
    for key in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(val) = std::env::var(key)
            && let Some(host) = normalize_hostname(&val, strip_local)
        {
            return host;
        }
    }
    "KingsCode".to_string()
}

#[cfg(test)]
mod environment_label_tests {
    use super::normalize_hostname;

    #[test]
    fn normalize_hostname_trims_and_strips_macos_local_suffix() {
        assert_eq!(
            normalize_hostname("MacBook-Pro.local\n", true),
            Some("MacBook-Pro".to_string())
        );
        assert_eq!(
            normalize_hostname("MacBook-Pro.local", false),
            Some("MacBook-Pro.local".to_string())
        );
        assert_eq!(
            normalize_hostname(".local", true),
            Some(".local".to_string())
        );
        assert_eq!(normalize_hostname("   ", true), None);
    }
}
