//! Network exposure policy, live LAN listener management, Tailscale Serve CLI
//! integration, and `exposure.*` WebSocket RPC handlers.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use kingscode_core::EnvironmentMeta;
use kingscode_protocol::RpcError;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::DaemonState;
use crate::ws::map_core_error;

/// Default port used by the live LAN HTTP/WS listener when `bind_port` is 0.
pub const DEFAULT_LAN_PORT: u16 = 3773;

/// Default HTTPS port configured with `tailscale serve`.
pub const DEFAULT_TAILSCALE_HTTPS_PORT: u16 = 443;

/// Fallback HTTPS port when port 443 is already served by another target.
pub const FALLBACK_TAILSCALE_HTTPS_PORT: u16 = 8443;

const TAILSCALE_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(target_os = "macos")]
const MACOS_TAILSCALE_APP_BINARY: &str = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";

/// Network reachability mode persisted in `environment_meta.exposure_mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExposureMode {
    LocalOnly,
    Lan,
    RemoteReachable,
}

impl ExposureMode {
    /// Returns the database representation (`"local-only"`, `"lan"`, or `"remote-reachable"`).
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::LocalOnly => "local-only",
            Self::Lan => "lan",
            Self::RemoteReachable => "remote-reachable",
        }
    }

    /// Parses the database representation, falling back to [`Self::LocalOnly`] on unknown values.
    pub fn from_db_str(raw: &str) -> Self {
        match raw.trim() {
            "lan" => Self::Lan,
            "remote-reachable" => Self::RemoteReachable,
            _ => Self::LocalOnly,
        }
    }

    /// Returns the desktop UI contract representation (`"local-only"` or `"network-accessible"`).
    pub const fn as_ui_mode_str(self) -> &'static str {
        match self {
            Self::LocalOnly => "local-only",
            Self::Lan | Self::RemoteReachable => "network-accessible",
        }
    }

    /// Parses the UI contract mode string sent to `exposure.set_mode`.
    pub fn from_ui_mode_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "local-only" => Some(Self::LocalOnly),
            "network-accessible" => Some(Self::Lan),
            _ => None,
        }
    }
}

/// Active network exposure policy evaluated on every incoming HTTP/WS request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposurePolicy {
    pub mode: ExposureMode,
    pub tailscale_serve_enabled: bool,
    pub tailscale_https_port: u16,
    pub tailscale_dns_name: Option<String>,
    pub lan_addresses: Vec<String>,
    pub local_hostname: Option<String>,
    pub public_hosts: Vec<String>,
    pub user_allowed_origins: Vec<String>,
    pub listen_addr: SocketAddr,
    pub lan_port: u16,
}

impl ExposurePolicy {
    /// Checks whether an HTTP `Host` header value is permitted under this policy.
    ///
    /// Matching is ASCII case-insensitive and never allows wildcards. The loopback literals
    /// `127.0.0.1`, `localhost`, and `[::1]` are always permitted with any valid port (or no
    /// port), so an SSH `-L` forward that presents a different local port still authenticates.
    /// This remains safe against DNS rebinding because a rebinding attack always carries the
    /// attacker's domain as `Host`, never a loopback literal. All other names still require
    /// their exact mode-specific rules.
    pub fn is_allowed_host(&self, host: &str) -> bool {
        if host.is_empty() || host.contains('*') || host.chars().any(char::is_whitespace) {
            return false;
        }

        // Loopback literals are accepted on any valid port (or none).
        if is_loopback_host(host)
            || (self.listen_addr.ip().is_loopback() && host == self.listen_addr.to_string())
        {
            return true;
        }

        if self.mode == ExposureMode::Lan && self.lan_port > 0 {
            for lan_ip in &self.lan_addresses {
                let candidate = format!("{lan_ip}:{}", self.lan_port);
                if host.eq_ignore_ascii_case(&candidate) {
                    return true;
                }
            }
            if let Some(hostname) = self
                .local_hostname
                .as_deref()
                .and_then(normalize_local_hostname)
            {
                let mdns_host = format!("{hostname}.local:{}", self.lan_port);
                if host.eq_ignore_ascii_case(&mdns_host) {
                    return true;
                }
            }
        }

        if self.tailscale_serve_enabled
            && let Some(dns_name) = self
                .tailscale_dns_name
                .as_deref()
                .and_then(normalize_dns_name)
        {
            if host.eq_ignore_ascii_case(&dns_name) {
                return true;
            }
            if self.tailscale_https_port > 0 {
                let with_port = format!("{dns_name}:{}", self.tailscale_https_port);
                if host.eq_ignore_ascii_case(&with_port) {
                    return true;
                }
            }
        }

        if self.mode == ExposureMode::RemoteReachable
            && let Some((cand_name, cand_port)) = split_host_and_port(host)
        {
            for raw_public_host in &self.public_hosts {
                let Some(public_host) = normalize_public_host(raw_public_host) else {
                    continue;
                };
                if host.eq_ignore_ascii_case(&public_host) {
                    return true;
                }
                if let Some((cfg_name, cfg_port)) = split_host_and_port(&public_host) {
                    if !cand_name.eq_ignore_ascii_case(cfg_name) {
                        continue;
                    }
                    match cfg_port {
                        // A bare configured host accepts requests with or without an explicit port.
                        None => return true,
                        // An explicit port accepts that exact port or the portless host header.
                        Some(expected_port) => {
                            if cand_port.is_none() || cand_port == Some(expected_port) {
                                return true;
                            }
                        }
                    }
                }
            }
        }

        false
    }

    /// Restricts peer identity proofs to authorities this daemon actually advertises.
    /// Ordinary SSH clients may send a forwarded port in Host, but it cannot identify this peer.
    pub(crate) fn can_sign_peer_host(&self, host: &str) -> bool {
        build_advertised_endpoints(self, "server")
            .iter()
            .any(|endpoint| {
                if endpoint.status != "available" {
                    return false;
                }
                let Ok(url) = reqwest::Url::parse(&endpoint.http_base_url) else {
                    return false;
                };
                let Some(name) = url.host_str() else {
                    return false;
                };
                match url.port() {
                    Some(port) => host.eq_ignore_ascii_case(&format!("{name}:{port}")),
                    None => {
                        host.eq_ignore_ascii_case(name)
                            || url.port_or_known_default().is_some_and(|port| {
                                host.eq_ignore_ascii_case(&format!("{name}:{port}"))
                            })
                    }
                }
            })
    }

    /// Checks whether an HTTP `Origin` header value is permitted under this policy.
    ///
    /// Never permits `null` or wildcard (`*`) origins.
    pub fn is_allowed_origin(&self, origin: &str, base_allowed_origins: &HashSet<String>) -> bool {
        if origin.is_empty()
            || origin.eq_ignore_ascii_case("null")
            || origin.contains('*')
            || origin.chars().any(char::is_whitespace)
        {
            return false;
        }

        for allowed in base_allowed_origins {
            if !allowed.eq_ignore_ascii_case("null")
                && !allowed.contains('*')
                && origin.eq_ignore_ascii_case(allowed)
            {
                return true;
            }
        }

        for raw_user_origin in &self.user_allowed_origins {
            if let Some(allowed) = normalize_origin(raw_user_origin)
                && origin.eq_ignore_ascii_case(&allowed)
            {
                return true;
            }
        }

        if self.mode == ExposureMode::Lan && self.lan_port > 0 {
            for lan_ip in &self.lan_addresses {
                let lan_origin = format!("http://{lan_ip}:{}", self.lan_port);
                if origin.eq_ignore_ascii_case(&lan_origin) {
                    return true;
                }
            }
            if let Some(hostname) = self
                .local_hostname
                .as_deref()
                .and_then(normalize_local_hostname)
            {
                let mdns_origin = format!("http://{hostname}.local:{}", self.lan_port);
                if origin.eq_ignore_ascii_case(&mdns_origin) {
                    return true;
                }
            }
        }

        if self.tailscale_serve_enabled
            && let Some(dns_name) = self
                .tailscale_dns_name
                .as_deref()
                .and_then(normalize_dns_name)
        {
            let port = effective_tailscale_port(self.tailscale_https_port);
            let with_port = format!("https://{dns_name}:{port}");
            if origin.eq_ignore_ascii_case(&with_port) {
                return true;
            }
            if port == DEFAULT_TAILSCALE_HTTPS_PORT {
                let bare_https = format!("https://{dns_name}");
                if origin.eq_ignore_ascii_case(&bare_https) {
                    return true;
                }
            }
        }

        if self.mode == ExposureMode::RemoteReachable {
            for raw_public_host in &self.public_hosts {
                let Some(public_host) = normalize_public_host(raw_public_host) else {
                    continue;
                };
                let direct = format!("https://{public_host}");
                if origin.eq_ignore_ascii_case(&direct) {
                    return true;
                }
                if let Some((cfg_name, cfg_port)) = split_host_and_port(&public_host) {
                    match cfg_port {
                        None => {
                            let with_443 = format!("https://{cfg_name}:443");
                            if origin.eq_ignore_ascii_case(&with_443) {
                                return true;
                            }
                        }
                        Some(443) => {
                            let bare = format!("https://{cfg_name}");
                            if origin.eq_ignore_ascii_case(&bare) {
                                return true;
                            }
                        }
                        Some(_) => {}
                    }
                }
            }
        }

        false
    }

    /// Formats the current exposure state to match `DesktopServerExposureState`.
    pub fn to_wire_state(&self) -> ExposureStateResponse {
        let tailscale_port = effective_tailscale_port(self.tailscale_https_port);
        let (endpoint_url, advertised_host) = if self.tailscale_serve_enabled
            && let Some(dns_name) = self
                .tailscale_dns_name
                .as_deref()
                .and_then(normalize_dns_name)
        {
            let url = format_https_url(&dns_name, tailscale_port);
            let host = if tailscale_port == DEFAULT_TAILSCALE_HTTPS_PORT {
                dns_name
            } else {
                format!("{dns_name}:{tailscale_port}")
            };
            (Some(url), Some(host))
        } else if self.mode == ExposureMode::RemoteReachable
            && let Some(public_host) = self
                .public_hosts
                .iter()
                .find_map(|raw| normalize_public_host(raw))
        {
            (Some(format!("https://{public_host}")), Some(public_host))
        } else if self.mode == ExposureMode::Lan && self.lan_port > 0 {
            if let Some(lan_ip) = self.lan_addresses.first() {
                (
                    Some(format!("http://{lan_ip}:{}", self.lan_port)),
                    Some(lan_ip.clone()),
                )
            } else if let Some(hostname) = self
                .local_hostname
                .as_deref()
                .and_then(normalize_local_hostname)
            {
                let mdns = format!("{hostname}.local");
                (Some(format!("http://{mdns}:{}", self.lan_port)), Some(mdns))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        ExposureStateResponse {
            mode: self.mode.as_ui_mode_str(),
            endpoint_url,
            advertised_host,
            tailscale_serve_enabled: self.tailscale_serve_enabled,
            tailscale_serve_port: tailscale_port,
        }
    }
}

struct LanListenerHandle {
    bound_port: u16,
    shutdown_tx: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// Runtime network exposure state held on [`DaemonState`].
pub struct ExposureState {
    policy: RwLock<ExposurePolicy>,
    base_allowed_origins: HashSet<String>,
    lan_listener: Mutex<Option<LanListenerHandle>>,
    /// Serializes LAN reconfiguration with preview connections.
    pub(crate) transition_lock: tokio::sync::Mutex<()>,
}

impl ExposureState {
    /// Initializes runtime exposure state from persisted `environment_meta`, daemon
    /// configuration, and the daemon's primary loopback listen port.
    pub fn from_meta(
        meta: &EnvironmentMeta,
        listen_addr: SocketAddr,
        base_allowed_origins: HashSet<String>,
        configured_public_hosts: &[String],
        local_hostname: Option<String>,
    ) -> Self {
        let public_hosts: Vec<String> = configured_public_hosts
            .iter()
            .filter_map(|raw| normalize_public_host(raw))
            .collect();
        let persisted_mode = ExposureMode::from_db_str(&meta.exposure_mode);
        let mode = if !public_hosts.is_empty() && persisted_mode == ExposureMode::LocalOnly {
            ExposureMode::RemoteReachable
        } else {
            persisted_mode
        };
        let lan_port = if meta.bind_port == 0 {
            DEFAULT_LAN_PORT
        } else {
            meta.bind_port
        };
        let lan_addresses = if mode == ExposureMode::Lan {
            detect_lan_ipv4_addresses()
        } else {
            Vec::new()
        };
        let user_allowed_origins: Vec<String> = meta
            .allowed_origins
            .iter()
            .filter_map(|raw| normalize_origin(raw))
            .collect();

        let policy = ExposurePolicy {
            mode,
            tailscale_serve_enabled: meta.tailscale_serve_enabled,
            tailscale_https_port: DEFAULT_TAILSCALE_HTTPS_PORT,
            tailscale_dns_name: None,
            lan_addresses,
            local_hostname: local_hostname.and_then(|raw| normalize_local_hostname(&raw)),
            public_hosts,
            user_allowed_origins,
            listen_addr,
            lan_port,
        };

        Self {
            policy: RwLock::new(policy),
            base_allowed_origins,
            lan_listener: Mutex::new(None),
            transition_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Returns a snapshot of the active [`ExposurePolicy`].
    pub fn policy(&self) -> ExposurePolicy {
        self.policy.read().clone()
    }

    /// Returns true if `host` is an allowed `Host` header under the current exposure policy.
    pub fn is_allowed_host(&self, host: &str) -> bool {
        self.policy.read().is_allowed_host(host)
    }

    /// Returns true if `origin` is an allowed `Origin` header under the current exposure policy.
    pub fn is_allowed_origin(&self, origin: &str) -> bool {
        self.policy
            .read()
            .is_allowed_origin(origin, &self.base_allowed_origins)
    }

    /// Checks both the advertised port and the bound listener during exposure changes.
    pub(crate) fn uses_lan_port(&self, port: u16) -> bool {
        let policy = self.policy.read();
        (policy.mode == ExposureMode::Lan && policy.lan_port == port)
            || self
                .lan_listener
                .lock()
                .as_ref()
                .is_some_and(|listener| listener.bound_port == port)
    }

    /// Replaces the in-memory exposure policy directly for integration tests without spawning
    /// external `tailscale` commands or binding `0.0.0.0`.
    #[doc(hidden)]
    pub fn set_policy_for_tests(&self, policy: ExposurePolicy) {
        *self.policy.write() = policy;
    }

    /// Gracefully stops the live LAN listener if one is running.
    pub async fn shutdown(&self) {
        let handle = self.lan_listener.lock().take();
        if let Some(listener) = handle {
            let _ = listener.shutdown_tx.send(());
            let _ = tokio::time::timeout(Duration::from_secs(1), listener.task).await;
            info!(port = listener.bound_port, "stopped LAN exposure listener");
        }
    }
}

/// Wire payload matching `DesktopServerExposureState` in `packages/contracts/src/ipc.ts`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExposureStateResponse {
    pub mode: &'static str,
    pub endpoint_url: Option<String>,
    pub advertised_host: Option<String>,
    pub tailscale_serve_enabled: bool,
    pub tailscale_serve_port: u16,
}

/// Wire payload matching `AdvertisedEndpointProvider` in `packages/contracts/src/remoteAccess.ts`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdvertisedEndpointProvider {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: &'static str,
    pub is_addon: bool,
}

/// Wire payload matching `AdvertisedEndpointCompatibility` in `packages/contracts/src/remoteAccess.ts`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdvertisedEndpointCompatibility {
    pub hosted_https_app: &'static str,
    pub desktop_app: &'static str,
}

/// Wire payload matching `AdvertisedEndpoint` in `packages/contracts/src/remoteAccess.ts`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdvertisedEndpoint {
    pub id: String,
    pub label: String,
    pub provider: AdvertisedEndpointProvider,
    pub http_base_url: String,
    pub ws_base_url: String,
    pub reachability: &'static str,
    pub compatibility: AdvertisedEndpointCompatibility,
    pub source: &'static str,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdvertisedEndpointsResponse {
    endpoints: Vec<AdvertisedEndpoint>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetExposureModeParams {
    mode: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetTailscaleServeParams {
    enabled: bool,
    #[serde(default)]
    port: Option<u16>,
}

/// Detects the machine's primary non-loopback IPv4 LAN address without sending network traffic.
pub fn detect_lan_ipv4_addresses() -> Vec<String> {
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(sock) => sock,
        Err(_) => return Vec::new(),
    };
    // UDP connect selects the outbound interface via the kernel routing table without sending packets.
    if socket.connect("8.8.8.8:80").is_err() {
        return Vec::new();
    }
    let local_addr = match socket.local_addr() {
        Ok(addr) => addr,
        Err(_) => return Vec::new(),
    };
    match local_addr.ip() {
        IpAddr::V4(ipv4) if !ipv4.is_loopback() && !ipv4.is_unspecified() => {
            vec![ipv4.to_string()]
        }
        _ => Vec::new(),
    }
}

/// Applies a startup override or restores the saved exposure mode.
///
/// Returns an error if applying the override fails. A saved LAN mode falls back to local-only
/// on bind failure. An explicit local-only override suppresses Tailscale Serve restoration for
/// this launch while preserving its saved preference.
pub(crate) async fn start_exposure(
    state: &Arc<DaemonState>,
    exposure_override: Option<ExposureMode>,
    lan_port_override: Option<u16>,
) -> Result<(), String> {
    let initial = state.exposure.policy();
    if let Some(mode) = exposure_override {
        if mode == ExposureMode::LocalOnly {
            state.exposure.policy.write().tailscale_serve_enabled = false;
        }
        if let Err(err) = apply_exposure_mode(state, mode, lan_port_override).await {
            return Err(err);
        }
    } else if initial.mode == ExposureMode::Lan {
        let target_port = if initial.lan_port == 0 {
            DEFAULT_LAN_PORT
        } else {
            initial.lan_port
        };
        match bind_and_spawn_lan_listener(state, target_port).await {
            Ok(bound_port) => {
                let lan_addresses = detect_lan_ipv4_addresses();
                let mut policy = state.exposure.policy.write();
                policy.mode = ExposureMode::Lan;
                policy.lan_port = bound_port;
                policy.lan_addresses = lan_addresses;
                info!(
                    port = bound_port,
                    "restored persisted LAN exposure listener"
                );
            }
            Err(err) => {
                warn!(
                    error = %err,
                    port = target_port,
                    "failed to start persisted LAN listener; falling back to local-only"
                );
                let mut policy = state.exposure.policy.write();
                policy.mode = ExposureMode::LocalOnly;
                policy.lan_addresses.clear();
            }
        }
    }

    if state.exposure.policy().tailscale_serve_enabled {
        tracing::debug!(name: "tailscale_serve_restore", "restoring persisted Tailscale Serve");
        let state_bg = Arc::clone(state);
        tokio::spawn(async move {
            let _guard = state_bg.exposure.transition_lock.lock().await;
            let requested_port =
                effective_tailscale_port(state_bg.exposure.policy().tailscale_https_port);
            match enable_tailscale_serve_cli(state_bg.listen_addr, Some(requested_port)).await {
                Ok((dns_name, active_port)) => {
                    let mut policy = state_bg.exposure.policy.write();
                    policy.tailscale_serve_enabled = true;
                    policy.tailscale_https_port = active_port;
                    policy.tailscale_dns_name = Some(dns_name.clone());
                    info!(
                        dns_name = %dns_name,
                        https_port = active_port,
                        listen_port = state_bg.port,
                        "reconfigured Tailscale Serve for daemon launch"
                    );
                }
                Err(err) => {
                    warn!(
                        error = %err,
                        "failed to restore Tailscale Serve on daemon startup"
                    );
                }
            }
        });
    }
    Ok(())
}

/// Returns whether `method` is handled by this module (`exposure.*`).
pub fn handles(method: &str) -> bool {
    matches!(
        method,
        "exposure.get_state"
            | "exposure.set_mode"
            | "exposure.set_tailscale_serve"
            | "exposure.advertised_endpoints"
    )
}

/// Dispatches `exposure.*` WebSocket RPC requests.
pub async fn dispatch(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        "exposure.get_state" => serialize_result(state.exposure.policy().to_wire_state()),
        "exposure.set_mode" => handle_set_mode(state, params).await,
        "exposure.set_tailscale_serve" => handle_set_tailscale_serve(state, params).await,
        "exposure.advertised_endpoints" => handle_advertised_endpoints(state).await,
        other => Err(RpcError {
            code: "method_not_found".to_string(),
            message: format!("Unknown exposure RPC method: {other}"),
        }),
    }
}

/// Applies and persists an explicit network exposure mode (and optional LAN bind port) on a
/// running daemon, coordinating listener startup/shutdown under `transition_lock`.
pub async fn apply_exposure_mode(
    state: &Arc<DaemonState>,
    target_mode: ExposureMode,
    lan_port_override: Option<u16>,
) -> Result<ExposureStateResponse, String> {
    let _guard = state.exposure.transition_lock.lock().await;
    let previous = state.exposure.policy();

    match target_mode {
        ExposureMode::Lan => {
            let target_port = match lan_port_override {
                Some(port) => port,
                None if previous.lan_port > 0 => previous.lan_port,
                None => DEFAULT_LAN_PORT,
            };
            let existing_bound = state
                .exposure
                .lan_listener
                .lock()
                .as_ref()
                .map(|handle| handle.bound_port);

            let (bound_port, started_new) = match existing_bound {
                Some(port) if target_port == 0 || port == target_port => (port, false),
                _ => match bind_and_spawn_lan_listener(state, target_port).await {
                    Ok(port) => (port, true),
                    Err(message) => return Err(message),
                },
            };

            if let Err(err) = state
                .store
                .update_environment_exposure_mode(
                    ExposureMode::Lan.as_db_str(),
                    "0.0.0.0",
                    bound_port,
                )
                .await
            {
                if started_new {
                    state.exposure.shutdown().await;
                }
                return Err(format!("Failed to persist LAN exposure mode: {err}"));
            }

            let lan_addresses = detect_lan_ipv4_addresses();
            let wire_state = {
                let mut policy = state.exposure.policy.write();
                policy.mode = ExposureMode::Lan;
                policy.lan_port = bound_port;
                policy.lan_addresses = lan_addresses;
                policy.to_wire_state()
            };
            info!(port = bound_port, "enabled LAN network exposure");
            Ok(wire_state)
        }
        ExposureMode::LocalOnly => {
            let preserved_port = if previous.lan_port == 0 {
                DEFAULT_LAN_PORT
            } else {
                previous.lan_port
            };
            if let Err(err) = state
                .store
                .update_environment_exposure_mode(
                    ExposureMode::LocalOnly.as_db_str(),
                    "127.0.0.1",
                    preserved_port,
                )
                .await
            {
                return Err(format!("Failed to persist local-only exposure mode: {err}"));
            }

            state.exposure.shutdown().await;
            let wire_state = {
                let mut policy = state.exposure.policy.write();
                policy.mode = ExposureMode::LocalOnly;
                policy.lan_addresses.clear();
                policy.to_wire_state()
            };
            info!("switched network exposure back to local-only");
            Ok(wire_state)
        }
        ExposureMode::RemoteReachable => {
            if previous.public_hosts.is_empty() {
                return Err(
                    "remote-reachable exposure mode requires at least one public host.".to_string(),
                );
            }
            let preserved_port = if previous.lan_port == 0 {
                DEFAULT_LAN_PORT
            } else {
                previous.lan_port
            };
            if let Err(err) = state
                .store
                .update_environment_exposure_mode(
                    ExposureMode::RemoteReachable.as_db_str(),
                    "127.0.0.1",
                    preserved_port,
                )
                .await
            {
                return Err(format!(
                    "Failed to persist remote-reachable exposure mode: {err}"
                ));
            }

            state.exposure.shutdown().await;
            let wire_state = {
                let mut policy = state.exposure.policy.write();
                policy.mode = ExposureMode::RemoteReachable;
                policy.lan_addresses.clear();
                policy.to_wire_state()
            };
            info!("switched network exposure to remote-reachable");
            Ok(wire_state)
        }
    }
}

async fn handle_set_mode(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: SetExposureModeParams = match parse_params(params) {
        Ok(val) => val,
        Err(err) => return Err(err),
    };
    let target_mode = match ExposureMode::from_ui_mode_str(&input.mode) {
        Some(mode) => mode,
        None => {
            return Err(RpcError {
                code: "invalid_params".to_string(),
                message: format!(
                    "Invalid exposure mode '{}'; expected 'local-only' or 'network-accessible'.",
                    input.mode
                ),
            });
        }
    };

    let _guard = state.exposure.transition_lock.lock().await;
    let previous = state.exposure.policy();

    match target_mode {
        ExposureMode::Lan => {
            let target_port = if previous.lan_port == 0 {
                DEFAULT_LAN_PORT
            } else {
                previous.lan_port
            };
            let existing_bound = state
                .exposure
                .lan_listener
                .lock()
                .as_ref()
                .map(|handle| handle.bound_port);

            let (bound_port, started_new) = match existing_bound {
                Some(port) => (port, false),
                None => match bind_and_spawn_lan_listener(state, target_port).await {
                    Ok(port) => (port, true),
                    Err(message) => {
                        return Err(RpcError {
                            code: "internal_error".to_string(),
                            message,
                        });
                    }
                },
            };

            if let Err(err) = state
                .store
                .update_environment_exposure_mode(
                    ExposureMode::Lan.as_db_str(),
                    "0.0.0.0",
                    bound_port,
                )
                .await
            {
                if started_new {
                    state.exposure.shutdown().await;
                }
                return Err(map_core_error(err));
            }

            let lan_addresses = detect_lan_ipv4_addresses();
            let wire_state = {
                let mut policy = state.exposure.policy.write();
                policy.mode = ExposureMode::Lan;
                policy.lan_port = bound_port;
                policy.lan_addresses = lan_addresses;
                policy.to_wire_state()
            };
            info!(port = bound_port, "enabled LAN network exposure");
            serialize_result(wire_state)
        }
        ExposureMode::LocalOnly => {
            let preserved_port = if previous.lan_port == 0 {
                DEFAULT_LAN_PORT
            } else {
                previous.lan_port
            };
            if let Err(err) = state
                .store
                .update_environment_exposure_mode(
                    ExposureMode::LocalOnly.as_db_str(),
                    "127.0.0.1",
                    preserved_port,
                )
                .await
            {
                return Err(map_core_error(err));
            }

            state.exposure.shutdown().await;
            let wire_state = {
                let mut policy = state.exposure.policy.write();
                policy.mode = ExposureMode::LocalOnly;
                policy.lan_addresses.clear();
                policy.to_wire_state()
            };
            info!("switched network exposure back to local-only");
            serialize_result(wire_state)
        }
        ExposureMode::RemoteReachable => Err(RpcError {
            code: "invalid_params".to_string(),
            message: "Use 'local-only' or 'network-accessible' for exposure.set_mode.".to_string(),
        }),
    }
}

async fn handle_set_tailscale_serve(
    state: &Arc<DaemonState>,
    params: Value,
) -> Result<Value, RpcError> {
    let input: SetTailscaleServeParams = match parse_params(params) {
        Ok(val) => val,
        Err(err) => return Err(err),
    };
    if input.port == Some(0) {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "Tailscale HTTPS port must be between 1 and 65535.".to_string(),
        });
    }

    let _guard = state.exposure.transition_lock.lock().await;

    if input.enabled {
        let (dns_name, active_port) =
            match enable_tailscale_serve_cli(state.listen_addr, input.port).await {
                Ok(result) => result,
                Err(message) => {
                    return Err(RpcError {
                        code: "tailscale_error".to_string(),
                        message,
                    });
                }
            };

        if let Err(err) = state.store.update_environment_tailscale_serve(true).await {
            return Err(map_core_error(err));
        }

        let wire_state = {
            let mut policy = state.exposure.policy.write();
            policy.tailscale_serve_enabled = true;
            policy.tailscale_https_port = active_port;
            policy.tailscale_dns_name = Some(dns_name.clone());
            policy.to_wire_state()
        };
        info!(
            dns_name = %dns_name,
            https_port = active_port,
            "enabled Tailscale Serve HTTPS exposure"
        );
        serialize_result(wire_state)
    } else {
        let current_port = effective_tailscale_port(state.exposure.policy().tailscale_https_port);
        let disable_port = match input.port {
            Some(port) => port,
            None => current_port,
        };
        if let Err(message) = disable_tailscale_serve_cli(disable_port, state.listen_addr).await {
            return Err(RpcError {
                code: "tailscale_error".to_string(),
                message,
            });
        }

        if let Err(err) = state.store.update_environment_tailscale_serve(false).await {
            return Err(map_core_error(err));
        }

        let wire_state = {
            let mut policy = state.exposure.policy.write();
            policy.tailscale_serve_enabled = false;
            policy.to_wire_state()
        };
        info!(
            https_port = disable_port,
            "disabled Tailscale Serve HTTPS exposure"
        );
        serialize_result(wire_state)
    }
}

async fn handle_advertised_endpoints(state: &Arc<DaemonState>) -> Result<Value, RpcError> {
    let mut policy = state.exposure.policy();

    if policy.mode == ExposureMode::Lan && policy.lan_addresses.is_empty() {
        let detected = detect_lan_ipv4_addresses();
        if !detected.is_empty() {
            state.exposure.policy.write().lan_addresses = detected.clone();
            policy.lan_addresses = detected;
        }
    }

    // Skip Tailscale probing in local-only mode when Serve is off so macOS never prompts
    // unasked; once network access or Tailscale Serve is on, discover MagicDNS for setup UI.
    if (policy.mode != ExposureMode::LocalOnly || policy.tailscale_serve_enabled)
        && policy.tailscale_dns_name.is_none()
        && let Ok(dns_name) = probe_tailscale_dns_name().await
    {
        state.exposure.policy.write().tailscale_dns_name = Some(dns_name.clone());
        policy.tailscale_dns_name = Some(dns_name);
    }

    let endpoints = build_advertised_endpoints(&policy, &state.machine_kind);
    serialize_result(AdvertisedEndpointsResponse { endpoints })
}

/// Builds the list of advertised endpoints matching `AdvertisedEndpoint` in
/// `packages/contracts/src/remoteAccess.ts`.
pub fn build_advertised_endpoints(
    policy: &ExposurePolicy,
    machine_kind: &str,
) -> Vec<AdvertisedEndpoint> {
    let core_source = if machine_kind == "server" {
        "server"
    } else {
        "desktop-core"
    };
    let tailscale_source = if machine_kind == "server" {
        "server"
    } else {
        "desktop-addon"
    };

    let has_tailscale_available = policy.tailscale_serve_enabled
        && policy
            .tailscale_dns_name
            .as_deref()
            .and_then(normalize_dns_name)
            .is_some();
    let has_public_available = policy.mode == ExposureMode::RemoteReachable
        && policy
            .public_hosts
            .iter()
            .any(|raw| normalize_public_host(raw).is_some());

    let mut endpoints = Vec::new();

    // 1. Always advertise the loopback endpoint for local clients.
    endpoints.push(AdvertisedEndpoint {
        id: format!("desktop-loopback:{}", policy.listen_addr.port()),
        label: "This machine".to_string(),
        provider: AdvertisedEndpointProvider {
            id: "desktop-core",
            label: "Local daemon",
            kind: "core",
            is_addon: false,
        },
        http_base_url: format!("http://{}", policy.listen_addr),
        ws_base_url: format!("ws://{}", policy.listen_addr),
        reachability: "loopback",
        compatibility: AdvertisedEndpointCompatibility {
            hosted_https_app: "mixed-content-blocked",
            desktop_app: "compatible",
        },
        source: core_source,
        status: "available",
        is_default: None,
        description: Some("Reachable only from this machine.".to_string()),
    });

    // 2. Advertise detected LAN IPv4 addresses while in LAN mode.
    if policy.mode == ExposureMode::Lan && policy.lan_port > 0 {
        for (idx, lan_ip) in policy.lan_addresses.iter().enumerate() {
            let http_base_url = format!("http://{lan_ip}:{}", policy.lan_port);
            let ws_base_url = format!("ws://{lan_ip}:{}", policy.lan_port);
            let is_default = if idx == 0 && !has_tailscale_available && !has_public_available {
                Some(true)
            } else {
                None
            };
            endpoints.push(AdvertisedEndpoint {
                id: format!("desktop-lan:{http_base_url}"),
                label: "Local network".to_string(),
                provider: AdvertisedEndpointProvider {
                    id: "desktop-core",
                    label: "Local network",
                    kind: "core",
                    is_addon: false,
                },
                http_base_url,
                ws_base_url,
                reachability: "lan",
                compatibility: AdvertisedEndpointCompatibility {
                    hosted_https_app: "mixed-content-blocked",
                    desktop_app: "compatible",
                },
                source: core_source,
                status: "available",
                is_default,
                description: Some("Reachable from devices on your local network.".to_string()),
            });
        }
    }

    // 3. Advertise Tailscale Serve HTTPS endpoint when enabled (or discovered for setup).
    if let Some(dns_name) = policy
        .tailscale_dns_name
        .as_deref()
        .and_then(normalize_dns_name)
    {
        let port = effective_tailscale_port(policy.tailscale_https_port);
        let http_base_url = format_https_url(&dns_name, port);
        let ws_base_url = format_wss_url(&dns_name, port);
        if policy.tailscale_serve_enabled {
            endpoints.push(AdvertisedEndpoint {
                id: format!("tailscale-magicdns:{http_base_url}"),
                label: "Tailscale HTTPS".to_string(),
                provider: AdvertisedEndpointProvider {
                    id: "tailscale",
                    label: "Tailscale",
                    kind: "private-network",
                    is_addon: true,
                },
                http_base_url,
                ws_base_url,
                reachability: "private-network",
                compatibility: AdvertisedEndpointCompatibility {
                    hosted_https_app: "compatible",
                    desktop_app: "compatible",
                },
                source: tailscale_source,
                status: "available",
                is_default: Some(true),
                description: Some(
                    "Encrypted HTTPS access over your Tailscale tailnet.".to_string(),
                ),
            });
        } else if policy.mode != ExposureMode::LocalOnly {
            endpoints.push(AdvertisedEndpoint {
                id: format!("tailscale-magicdns:{http_base_url}"),
                label: "Tailscale HTTPS".to_string(),
                provider: AdvertisedEndpointProvider {
                    id: "tailscale",
                    label: "Tailscale",
                    kind: "private-network",
                    is_addon: true,
                },
                http_base_url,
                ws_base_url,
                reachability: "private-network",
                compatibility: AdvertisedEndpointCompatibility {
                    hosted_https_app: "requires-configuration",
                    desktop_app: "compatible",
                },
                source: tailscale_source,
                status: "unavailable",
                is_default: None,
                description: Some(
                    "Enable Tailscale Serve to expose this daemon over MagicDNS HTTPS.".to_string(),
                ),
            });
        }
    }

    // 4. Advertise configured reverse-proxy public hosts in RemoteReachable mode.
    if policy.mode == ExposureMode::RemoteReachable {
        let mut emitted_public = false;
        for raw_public_host in &policy.public_hosts {
            let Some(public_host) = normalize_public_host(raw_public_host) else {
                continue;
            };
            let http_base_url = format!("https://{public_host}");
            let ws_base_url = format!("wss://{public_host}");
            let is_default = if !emitted_public && !has_tailscale_available {
                Some(true)
            } else {
                None
            };
            emitted_public = true;
            endpoints.push(AdvertisedEndpoint {
                id: format!("public-host:{http_base_url}"),
                label: "Public URL".to_string(),
                provider: AdvertisedEndpointProvider {
                    id: "manual",
                    label: "Reverse proxy",
                    kind: "manual",
                    is_addon: false,
                },
                http_base_url,
                ws_base_url,
                reachability: "public",
                compatibility: AdvertisedEndpointCompatibility {
                    hosted_https_app: "compatible",
                    desktop_app: "compatible",
                },
                source: "user",
                status: "available",
                is_default,
                description: Some("Reachable through your configured reverse proxy.".to_string()),
            });
        }
    }

    endpoints
}

async fn bind_and_spawn_lan_listener(
    state: &Arc<DaemonState>,
    target_port: u16,
) -> Result<u16, String> {
    let bind_addr = format!("0.0.0.0:{target_port}");
    let listener = match TcpListener::bind(&bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            return Err(format!("Could not bind LAN listener on {bind_addr}: {err}"));
        }
    };
    tracing::debug!(name: "lan_listener_bound", address = %bind_addr, "bound LAN exposure listener");
    let bound_port = match listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(_) => target_port,
    };

    let router = crate::build_router(Arc::clone(state));
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let server = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        });
        if let Err(err) = server.await {
            warn!(error = %err, "LAN exposure HTTP/WS listener exited with error");
        }
    });

    let previous = state
        .exposure
        .lan_listener
        .lock()
        .replace(LanListenerHandle {
            bound_port,
            shutdown_tx,
            task,
        });
    if let Some(old) = previous {
        let _ = old.shutdown_tx.send(());
        let _ = tokio::time::timeout(Duration::from_secs(1), old.task).await;
    }

    Ok(bound_port)
}

/// Locates the `tailscale` CLI on `PATH`, falling back to the macOS app bundle CLI.
pub fn find_tailscale_binary() -> Option<PathBuf> {
    let binary_name = if cfg!(windows) {
        "tailscale.exe"
    } else {
        "tailscale"
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(binary_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let app_binary = PathBuf::from(MACOS_TAILSCALE_APP_BINARY);
        if app_binary.is_file() {
            return Some(app_binary);
        }
    }
    None
}

async fn run_tailscale_command(binary: &Path, args: &[String]) -> Result<String, String> {
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = match tokio::time::timeout(TAILSCALE_COMMAND_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) if err.kind() == ErrorKind::NotFound => {
            return Err(
                "Tailscale CLI was not found. Install Tailscale and ensure the tailscale command is available."
                    .to_string(),
            );
        }
        Ok(Err(err)) => return Err(format!("Failed to run Tailscale CLI: {err}")),
        Err(_) => {
            return Err(
                "Tailscale command timed out after 10 seconds. Check that Tailscale is responsive."
                    .to_string(),
            );
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if !output.status.success() {
        let detail = if !stderr.is_empty() {
            stderr
        } else {
            let trimmed_out = stdout.trim();
            if !trimmed_out.is_empty() {
                trimmed_out.to_string()
            } else {
                format!("exited with status {}", output.status)
            }
        };
        let lower = detail.to_ascii_lowercase();
        if lower.contains("not logged in") || lower.contains("logged out") {
            return Err(
                "Tailscale is logged out. Sign in to Tailscale before configuring Tailscale Serve."
                    .to_string(),
            );
        }
        return Err(format!("Tailscale command failed: {detail}"));
    }

    Ok(stdout)
}

async fn probe_tailscale_dns_name() -> Result<String, String> {
    let binary = match find_tailscale_binary() {
        Some(path) => path,
        None => {
            return Err(
                "Tailscale CLI was not found. Install Tailscale and ensure the tailscale command is available."
                    .to_string(),
            );
        }
    };
    let args = vec!["status".to_string(), "--json".to_string()];
    let stdout = match run_tailscale_command(&binary, &args).await {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    parse_tailscale_status_json(&stdout)
}

async fn enable_tailscale_serve_cli(
    listen_addr: SocketAddr,
    requested_port: Option<u16>,
) -> Result<(String, u16), String> {
    let binary = match find_tailscale_binary() {
        Some(path) => path,
        None => {
            return Err(
                "Tailscale CLI was not found. Install Tailscale and ensure the tailscale command is available."
                    .to_string(),
            );
        }
    };

    let status_args = vec!["status".to_string(), "--json".to_string()];
    let status_stdout = match run_tailscale_command(&binary, &status_args).await {
        Ok(out) => out,
        Err(err) => return Err(err),
    };
    let dns_name = match parse_tailscale_status_json(&status_stdout) {
        Ok(name) => name,
        Err(err) => return Err(err),
    };

    let desired_port = match requested_port {
        Some(port) if port > 0 => port,
        _ => DEFAULT_TAILSCALE_HTTPS_PORT,
    };
    let status = match read_serve_config(&binary).await {
        Ok(status) => status,
        Err(err) => return Err(err),
    };
    let chosen_port = if desired_port == DEFAULT_TAILSCALE_HTTPS_PORT
        && serve_port_used_by_other(&status, desired_port, listen_addr)
    {
        FALLBACK_TAILSCALE_HTTPS_PORT
    } else {
        desired_port
    };
    if serve_port_used_by_other(&status, chosen_port, listen_addr) {
        return Err(format!(
            "Tailscale Serve port {chosen_port} already has another target."
        ));
    }

    let enable_args = vec![
        "serve".to_string(),
        "--bg".to_string(),
        format!("--https={chosen_port}"),
        format!("http://{listen_addr}"),
    ];
    if let Err(err) = run_tailscale_command(&binary, &enable_args).await {
        return Err(err);
    }

    Ok((dns_name, chosen_port))
}

async fn disable_tailscale_serve_cli(
    https_port: u16,
    listen_addr: SocketAddr,
) -> Result<(), String> {
    let binary = match find_tailscale_binary() {
        Some(path) => path,
        None => {
            return Err(
                "Tailscale CLI was not found. Install Tailscale and ensure the tailscale command is available."
                    .to_string(),
            );
        }
    };
    let port = effective_tailscale_port(https_port);
    let status = match read_serve_config(&binary).await {
        Ok(status) => status,
        Err(err) => return Err(err),
    };
    if serve_port_used_by_other(&status, port, listen_addr) {
        return Err(format!(
            "Tailscale Serve port {port} belongs to another target."
        ));
    }
    let disable_args = vec![
        "serve".to_string(),
        format!("--https={port}"),
        "off".to_string(),
    ];
    match run_tailscale_command(&binary, &disable_args).await {
        Ok(_) => Ok(()),
        Err(err) => Err(err),
    }
}

#[derive(Deserialize)]
struct TailscaleStatusJson {
    #[serde(rename = "BackendState")]
    backend_state: Option<String>,
    #[serde(rename = "Self")]
    self_node: Option<TailscaleSelfNodeJson>,
}

#[derive(Deserialize)]
struct TailscaleSelfNodeJson {
    #[serde(rename = "DNSName")]
    dns_name: Option<String>,
}

fn parse_tailscale_status_json(raw_json: &str) -> Result<String, String> {
    let parsed: TailscaleStatusJson = match serde_json::from_str(raw_json) {
        Ok(val) => val,
        Err(err) => return Err(format!("Could not parse `tailscale status --json`: {err}")),
    };
    match parsed.backend_state.as_deref() {
        Some("Running") => {}
        Some("NeedsLogin" | "NoState") => {
            return Err(
                "Tailscale is logged out. Sign in to Tailscale before enabling Tailscale Serve."
                    .to_string(),
            );
        }
        Some("Stopped") => {
            return Err(
                "Tailscale is stopped. Start Tailscale before enabling Tailscale Serve."
                    .to_string(),
            );
        }
        Some(other) => {
            return Err(format!(
                "Tailscale is not running (state: {other}). Start and sign in to Tailscale first."
            ));
        }
        None => {
            return Err(
                "Could not determine Tailscale backend state. Make sure Tailscale is running and signed in."
                    .to_string(),
            );
        }
    }

    let raw_dns = parsed
        .self_node
        .and_then(|node| node.dns_name)
        .and_then(|name| normalize_dns_name(&name));
    match raw_dns {
        Some(dns_name) => Ok(dns_name),
        None => Err(
            "Tailscale MagicDNS is not enabled for this machine. Enable MagicDNS in your Tailscale admin console."
                .to_string(),
        ),
    }
}

async fn read_serve_config(binary: &Path) -> Result<Value, String> {
    let args = vec![
        "serve".to_string(),
        "status".to_string(),
        "--json".to_string(),
    ];
    let output = match run_tailscale_command(binary, &args).await {
        Ok(output) => output,
        Err(err) => return Err(err),
    };
    match serde_json::from_str::<Value>(&output) {
        // The CLI serializes an unconfigured node as a nil ServeConfig.
        Ok(value) if value.is_object() || value.is_null() => Ok(value),
        _ => Err("Could not read Tailscale Serve port assignments.".to_string()),
    }
}

/// Protect other applications' listeners, including the fallback and custom HTTPS ports.
fn serve_port_used_by_other(parsed: &Value, port: u16, our_listen_addr: SocketAddr) -> bool {
    let suffix = format!(":{port}");
    if parsed
        .get("AllowFunnel")
        .and_then(Value::as_object)
        .is_some_and(|entries| {
            entries.iter().any(|(host_port, enabled)| {
                host_port.ends_with(&suffix) && enabled.as_bool() == Some(true)
            })
        })
    {
        return true;
    }
    let mut found_own_handler = false;
    let our_target = format!("http://{our_listen_addr}");
    let our_target_slash = format!("http://{our_listen_addr}/");

    if let Some(web_map) = parsed.get("Web").and_then(Value::as_object) {
        for (host_port, web_entry) in web_map {
            if !host_port.ends_with(&suffix) {
                continue;
            }
            if let Some(handlers) = web_entry.get("Handlers").and_then(Value::as_object) {
                for handler in handlers.values() {
                    let proxy = handler.get("Proxy").and_then(Value::as_str);
                    match proxy {
                        Some(target)
                            if target.eq_ignore_ascii_case(&our_target)
                                || target.eq_ignore_ascii_case(&our_target_slash) =>
                        {
                            found_own_handler = true;
                        }
                        _ => return true,
                    }
                }
            } else {
                return true;
            }
        }
    }

    if let Some(tcp_port) = parsed
        .get("TCP")
        .and_then(Value::as_object)
        .and_then(|tcp| tcp.get(&port.to_string()))
        .and_then(Value::as_object)
    {
        let is_https = match tcp_port.get("HTTPS").and_then(Value::as_bool) {
            Some(flag) => flag,
            None => false,
        };
        if !is_https || !found_own_handler {
            return true;
        }
    }

    false
}

fn effective_tailscale_port(port: u16) -> u16 {
    if port == 0 {
        DEFAULT_TAILSCALE_HTTPS_PORT
    } else {
        port
    }
}

fn format_https_url(host: &str, port: u16) -> String {
    if port == DEFAULT_TAILSCALE_HTTPS_PORT {
        format!("https://{host}")
    } else {
        format!("https://{host}:{port}")
    }
}

fn format_wss_url(host: &str, port: u16) -> String {
    if port == DEFAULT_TAILSCALE_HTTPS_PORT {
        format!("wss://{host}")
    } else {
        format!("wss://{host}:{port}")
    }
}

fn normalize_dns_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('.');
    if trimmed.is_empty()
        || trimmed.contains('*')
        || trimmed.chars().any(char::is_whitespace)
        || trimmed.contains('/')
    {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn normalize_local_hostname(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('.');
    let without_local = match trimmed.len().checked_sub(".local".len()) {
        Some(prefix_len)
            if trimmed
                .get(prefix_len..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".local")) =>
        {
            match trimmed.get(..prefix_len) {
                Some(prefix) => prefix,
                None => trimmed,
            }
        }
        _ => trimmed,
    };
    if without_local.is_empty()
        || without_local.contains('*')
        || without_local.contains(':')
        || without_local.contains('/')
        || without_local.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(without_local.to_string())
}

fn normalize_public_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_scheme = if trimmed
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
    {
        match trimmed.get(8..) {
            Some(rest) => rest,
            None => return None,
        }
    } else if trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
    {
        match trimmed.get(7..) {
            Some(rest) => rest,
            None => return None,
        }
    } else {
        trimmed
    };
    let host_only = match without_scheme.split('/').next() {
        Some(part) => part.trim(),
        None => return None,
    };
    if host_only.is_empty() || host_only.contains('*') || host_only.chars().any(char::is_whitespace)
    {
        return None;
    }
    // Validate syntax so malformed entries never match anything.
    if split_host_and_port(host_only).is_none() {
        return None;
    }
    Some(host_only.to_ascii_lowercase())
}

fn normalize_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.contains('*')
        || trimmed.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Returns true when `host` is a loopback literal (`127.0.0.1`, `localhost`, or `[::1]`) with no
/// port or a valid port in `1..=65535`.
///
/// The rejected forms are deliberate: `127.0.0.1.evil.com`, `localhost.`, and `127.0.0.2` are
/// distinct names, `[::1]` must be bracketed, and port `0` is not a valid TCP port.
fn is_loopback_host(host: &str) -> bool {
    const LOOPBACK_LITERALS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];
    let Some((name, port)) = split_host_and_port(host) else {
        return false;
    };
    if port == Some(0) {
        return false;
    }
    LOOPBACK_LITERALS
        .iter()
        .any(|literal| name.eq_ignore_ascii_case(literal))
}

fn split_host_and_port(host: &str) -> Option<(&str, Option<u16>)> {
    if host.is_empty() || host.contains('*') || host.chars().any(char::is_whitespace) {
        return None;
    }
    if host.starts_with('[') {
        let Some(end_bracket) = host.find(']') else {
            return None;
        };
        let Some(host_part) = host.get(..=end_bracket) else {
            return None;
        };
        let Some(rest) = host.get(end_bracket + 1..) else {
            return None;
        };
        if rest.is_empty() {
            return Some((host_part, None));
        }
        let Some(port_str) = rest.strip_prefix(':') else {
            return None;
        };
        return match port_str.parse::<u16>() {
            Ok(port) => Some((host_part, Some(port))),
            Err(_) => None,
        };
    }
    if let Some((name, port_str)) = host.rsplit_once(':') {
        if name.is_empty() || name.contains(':') {
            return None;
        }
        return match port_str.parse::<u16>() {
            Ok(port) => Some((name, Some(port))),
            Err(_) => None,
        };
    }
    Some((host, None))
}

fn parse_params<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    match serde_json::from_value(params) {
        Ok(val) => Ok(val),
        Err(err) => Err(RpcError {
            code: "invalid_params".to_string(),
            message: format!("Invalid RPC params: {err}"),
        }),
    }
}

fn serialize_result<T: Serialize>(value: T) -> Result<Value, RpcError> {
    match serde_json::to_value(value) {
        Ok(val) => Ok(val),
        Err(err) => Err(RpcError {
            code: "internal_error".to_string(),
            message: format!("Failed to serialize RPC result: {err}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{
        DEFAULT_LAN_PORT, DEFAULT_TAILSCALE_HTTPS_PORT, ExposureMode, ExposurePolicy,
        build_advertised_endpoints, parse_tailscale_status_json, serve_port_used_by_other,
    };

    fn base_origins() -> HashSet<String> {
        let mut set = HashSet::new();
        set.insert("tauri://localhost".to_string());
        set.insert("http://tauri.localhost".to_string());
        set.insert("https://tauri.localhost".to_string());
        set
    }

    fn base_policy() -> ExposurePolicy {
        ExposurePolicy {
            mode: ExposureMode::LocalOnly,
            tailscale_serve_enabled: false,
            tailscale_https_port: DEFAULT_TAILSCALE_HTTPS_PORT,
            tailscale_dns_name: None,
            lan_addresses: Vec::new(),
            local_hostname: Some("My-Mac".to_string()),
            public_hosts: Vec::new(),
            user_allowed_origins: Vec::new(),
            listen_addr: ([127, 0, 0, 1], 51234).into(),
            lan_port: DEFAULT_LAN_PORT,
        }
    }

    #[test]
    fn signs_only_available_peer_authorities_with_matching_ports() {
        let mut policy = base_policy();
        assert!(policy.can_sign_peer_host("127.0.0.1:51234"));
        assert!(!policy.can_sign_peer_host("127.0.0.1:3773"));
        assert!(!policy.can_sign_peer_host("[::1]:51234"));
        policy.mode = ExposureMode::RemoteReachable;
        policy.public_hosts = vec!["remote.example".to_string()];
        assert!(policy.can_sign_peer_host("REMOTE.EXAMPLE:443"));
        assert!(!policy.can_sign_peer_host("remote.example:8443"));
        policy.tailscale_dns_name = Some("test.example.ts.net".to_string());
        assert!(!policy.can_sign_peer_host("test.example.ts.net"));
        policy.tailscale_serve_enabled = true;
        assert!(policy.can_sign_peer_host("test.example.ts.net"));
    }

    #[test]
    fn local_only_allows_only_loopback_hosts_and_base_origins() {
        let policy = base_policy();
        let origins = base_origins();

        assert!(policy.is_allowed_host("127.0.0.1:51234"));
        assert!(policy.is_allowed_host("localhost:51234"));
        assert!(policy.is_allowed_host("LOCALHOST:51234"));
        assert!(policy.is_allowed_host("[::1]:51234"));
        // Loopback literals are accepted on any port, e.g. an SSH `-L` forwarded port.
        assert!(policy.is_allowed_host("127.0.0.1:3773"));

        assert!(!policy.is_allowed_host("192.168.1.20:3773"));
        assert!(!policy.is_allowed_host("my-mac.local:3773"));
        assert!(!policy.is_allowed_host("evil.example"));
        assert!(!policy.is_allowed_host("*"));

        assert!(policy.is_allowed_origin("tauri://localhost", &origins));
        assert!(!policy.is_allowed_origin("null", &origins));
        assert!(!policy.is_allowed_origin("NULL", &origins));
        assert!(!policy.is_allowed_origin("*", &origins));
        assert!(!policy.is_allowed_origin("http://192.168.1.20:3773", &origins));
        assert!(!policy.is_allowed_origin("https://evil.example", &origins));
    }

    #[test]
    fn loopback_literals_are_allowed_on_any_port_or_none() {
        let policy = base_policy();

        for host in [
            "[::1]:8080",
            "127.0.0.1",
            "localhost",
            "[::1]",
            "LOCALHOST",
            "127.0.0.1:1",
            "127.0.0.1:65535",
            "localhost:443",
            "[::1]:65535",
        ] {
            assert!(policy.is_allowed_host(host), "expected host {host} allowed");
        }

        for host in [
            "localhost:0",
            "127.0.0.1:0",
            "127.0.0.1:99999",
            "127.0.0.1.evil.com:80",
            "localhost.:80",
            "127.0.0.2:80",
            "::1:80",
            "::1",
            "[::2]:80",
            "[::1]evil:80",
            "127.0.0.1:",
            "localhost:-1",
            "127.0.0.1:*",
            " 127.0.0.1:80",
        ] {
            assert!(
                !policy.is_allowed_host(host),
                "expected host {host} rejected"
            );
        }
    }

    #[test]
    fn lan_mode_allows_lan_ips_and_mdns_hostname_on_lan_port() {
        let mut policy = base_policy();
        policy.mode = ExposureMode::Lan;
        policy.lan_addresses = vec!["192.168.1.42".to_string()];
        policy.lan_port = 3773;
        let origins = base_origins();

        assert!(policy.is_allowed_host("127.0.0.1:51234"));
        assert!(policy.is_allowed_host("192.168.1.42:3773"));
        assert!(policy.is_allowed_host("my-mac.local:3773"));
        assert!(policy.is_allowed_host("MY-MAC.LOCAL:3773"));
        assert!(!policy.is_allowed_host("192.168.1.42:9999"));
        assert!(!policy.is_allowed_host("192.168.1.99:3773"));

        assert!(policy.is_allowed_origin("http://192.168.1.42:3773", &origins));
        assert!(policy.is_allowed_origin("http://my-mac.local:3773", &origins));
        assert!(!policy.is_allowed_origin("https://192.168.1.42:3773", &origins));
        assert!(!policy.is_allowed_origin("null", &origins));
    }

    #[test]
    fn tailscale_serve_allows_dns_name_and_https_origin() {
        let mut policy = base_policy();
        policy.tailscale_serve_enabled = true;
        policy.tailscale_https_port = 443;
        policy.tailscale_dns_name = Some("workstation.tail1234.ts.net.".to_string());
        let origins = base_origins();

        assert!(policy.is_allowed_host("workstation.tail1234.ts.net"));
        assert!(policy.is_allowed_host("WORKSTATION.TAIL1234.TS.NET:443"));
        assert!(!policy.is_allowed_host("workstation.tail1234.ts.net:8443"));
        assert!(!policy.is_allowed_host("other.tail1234.ts.net"));

        assert!(policy.is_allowed_origin("https://workstation.tail1234.ts.net", &origins));
        assert!(policy.is_allowed_origin("https://workstation.tail1234.ts.net:443", &origins));
        assert!(!policy.is_allowed_origin("http://workstation.tail1234.ts.net", &origins));
        assert!(!policy.is_allowed_origin("null", &origins));

        // Non-443 Tailscale port (8443) requires explicit port in Origin.
        policy.tailscale_https_port = 8443;
        assert!(policy.is_allowed_host("workstation.tail1234.ts.net:8443"));
        assert!(policy.is_allowed_origin("https://workstation.tail1234.ts.net:8443", &origins));
        assert!(!policy.is_allowed_origin("https://workstation.tail1234.ts.net", &origins));
    }

    #[test]
    fn remote_reachable_allows_public_hosts_and_user_origins_without_wildcards() {
        let mut policy = base_policy();
        policy.mode = ExposureMode::RemoteReachable;
        policy.public_hosts = vec![
            "code.example.com".to_string(),
            "*.bad.example.com".to_string(),
        ];
        policy.user_allowed_origins = vec![
            "https://console.example.com".to_string(),
            "null".to_string(),
            "*".to_string(),
        ];
        let origins = base_origins();

        assert!(policy.is_allowed_host("code.example.com"));
        assert!(policy.is_allowed_host("CODE.EXAMPLE.COM:443"));
        assert!(policy.is_allowed_host("code.example.com:8443"));
        assert!(!policy.is_allowed_host("evil.code.example.com"));
        assert!(!policy.is_allowed_host("sub.bad.example.com"));

        assert!(policy.is_allowed_origin("https://code.example.com", &origins));
        assert!(policy.is_allowed_origin("https://console.example.com", &origins));
        assert!(!policy.is_allowed_origin("null", &origins));
        assert!(!policy.is_allowed_origin("*", &origins));
        assert!(!policy.is_allowed_origin("https://evil.example", &origins));
    }

    #[test]
    fn tailscale_status_and_serve_conflict_parsing_handles_common_cases() {
        let ok = parse_tailscale_status_json(
            r#"{"BackendState":"Running","Self":{"DNSName":"box.tailnet.ts.net."}}"#,
        );
        assert_eq!(ok, Ok("box.tailnet.ts.net".to_string()));

        let logged_out = parse_tailscale_status_json(r#"{"BackendState":"NeedsLogin"}"#);
        assert!(logged_out.is_err());

        let ours = serde_json::json!({"TCP":{"443":{"HTTPS":true}, "8443":{"TCPForward":"127.0.0.1:80"}},"Web":{"box.tailnet.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:51234"}}}}});
        let addr = ([127, 0, 0, 1], 51234).into();
        assert!(!serve_port_used_by_other(&ours, 443, addr));
        assert!(serve_port_used_by_other(
            &ours,
            443,
            ([127, 0, 0, 1], 59999).into()
        ));
        assert!(serve_port_used_by_other(&ours, 8443, addr));
        assert!(!serve_port_used_by_other(&ours, 10000, addr));
        assert!(!serve_port_used_by_other(
            &serde_json::Value::Null,
            443,
            addr
        ));
        let public = serde_json::json!({"AllowFunnel": {"box.tailnet.ts.net:443":true}});
        assert!(serve_port_used_by_other(&public, 443, addr));
    }

    #[test]
    fn advertised_endpoints_match_mode_and_tailscale_state() {
        let mut policy = base_policy();
        policy.mode = ExposureMode::Lan;
        policy.listen_addr = ([127, 0, 0, 2], 51234).into();
        assert!(policy.is_allowed_host("127.0.0.2:51234"));
        policy.lan_addresses = vec!["192.168.1.42".to_string()];
        policy.tailscale_serve_enabled = true;
        policy.tailscale_dns_name = Some("box.tailnet.ts.net".to_string());

        let endpoints = build_advertised_endpoints(&policy, "desktop");
        assert_eq!(endpoints.len(), 3);
        assert_eq!(
            endpoints
                .first()
                .map(|endpoint| endpoint.http_base_url.as_str()),
            Some("http://127.0.0.2:51234")
        );
        assert_eq!(endpoints.first().map(|e| e.reachability), Some("loopback"));
        assert_eq!(endpoints.get(1).map(|e| e.reachability), Some("lan"));
        assert_eq!(
            endpoints.get(1).map(|e| e.compatibility.hosted_https_app),
            Some("mixed-content-blocked")
        );
        assert_eq!(
            endpoints.get(2).map(|e| e.reachability),
            Some("private-network")
        );
        assert_eq!(
            endpoints.get(2).map(|e| e.compatibility.hosted_https_app),
            Some("compatible")
        );
        assert_eq!(endpoints.get(2).map(|e| e.is_default), Some(Some(true)));
    }
}
