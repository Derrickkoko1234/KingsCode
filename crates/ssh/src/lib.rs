//! OpenSSH host discovery and remote KingsCode daemon provisioning.

use std::future::Future;
#[cfg(not(unix))]
use std::path::Path;
use std::path::PathBuf;
use std::pin::Pin;
#[cfg(not(unix))]
use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[cfg(unix)]
mod askpass;
#[cfg(unix)]
mod bootstrap;
#[cfg(unix)]
mod discovery;
#[cfg(unix)]
mod manager;
#[cfg(unix)]
mod process;

#[cfg(unix)]
pub use discovery::{discover_hosts, resolve_host};
#[cfg(unix)]
pub use manager::SshManager;

/// The OpenSSH file from which a suggested host was discovered.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostSource {
    SshConfig,
    KnownHosts,
}

/// An SSH alias and its resolved connection parameters.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTarget {
    pub alias: String,
    pub hostname: String,
    pub username: Option<String>,
    pub port: Option<u16>,
}

/// An SSH target suggested by local OpenSSH configuration.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DiscoveredHost {
    #[serde(flatten)]
    pub target: SshTarget,
    pub source: HostSource,
}

/// Whether this bootstrap launched a daemon or attached to a running one.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteServerKind {
    External,
    Managed,
}

/// Local loopback endpoints and optional one-time credential for a remote daemon.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshBootstrap {
    pub target: SshTarget,
    pub http_base_url: String,
    pub ws_base_url: String,
    pub pairing_token: Option<String>,
    pub remote_port: u16,
    pub remote_server_kind: RemoteServerKind,
}

impl std::fmt::Debug for SshBootstrap {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SshBootstrap")
            .field("target", &self.target)
            .field("http_base_url", &self.http_base_url)
            .field("ws_base_url", &self.ws_base_url)
            .field("remote_port", &self.remote_port)
            .field("remote_server_kind", &self.remote_server_kind)
            .finish_non_exhaustive()
    }
}

/// Indicates whether the caller needs a fresh pairing code.
#[derive(Clone, Copy, Debug, Default)]
pub struct EnsureOptions {
    pub issue_pairing_token: bool,
}

/// The result of establishing a tunnel, including user cancellation during authentication.
#[derive(Debug)]
pub enum EnsureOutcome {
    Ready(SshBootstrap),
    PromptCancelled { message: String },
}

/// An OpenSSH authentication prompt, with an RFC 3339 expiration time.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PasswordPromptRequest {
    pub request_id: String,
    pub destination: String,
    pub username: Option<String>,
    pub prompt: String,
    pub expires_at: String,
}

/// Connects OpenSSH's interactive prompts to the caller's UI.
pub trait PasswordPrompter: Send + Sync + 'static {
    /// Show the prompt and resolve with a secret, or None on cancellation or expiry.
    fn prompt(
        &self,
        request: PasswordPromptRequest,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send>>;

    /// Informs the UI that a request finished or was abandoned.
    fn settled(&self, request_id: &str);
}

/// Local OpenSSH settings and remote provisioning overrides.
#[derive(Clone)]
pub struct SshManagerConfig {
    pub ssh_program: PathBuf,
    /// Use a short absolute path, such as /tmp/kingscode-ssh-1000. macOS
    /// Unix sockets have a 104-byte path limit including the terminating NUL.
    /// OpenSSH also temporarily appends 17 bytes while creating each socket.
    pub control_dir: PathBuf,
    pub app_version: String,
    /// Defaults to the GitHub release for app_version. Accepts HTTPS and file URLs.
    pub asset_base_url: Option<String>,
    pub local_hostname: String,
    /// An alternate OpenSSH user configuration, passed with -F.
    pub ssh_config_file: Option<PathBuf>,
    /// Environment variables to export for remote KingsCode commands and the installer.
    pub remote_env: Vec<(String, String)>,
}

/// An SSH lifecycle failure suitable for display to the desktop user.
#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("{0}")]
    Unsupported(&'static str),
    #[error("Invalid SSH destination. Use a bare host alias and a valid SSH username.")]
    InvalidAlias,
    #[error(
        "SSH host key is not in known_hosts. Add the server's verified host key, then reconnect."
    )]
    HostKeyNotKnown,
    /// The requested preview port is zero.
    #[error("The SSH preview port must be between 1 and 65535.")]
    InvalidPreviewPort,
    /// The preview host does not identify either remote loopback address.
    #[error("The SSH preview host must be 127.0.0.1 or ::1.")]
    InvalidPreviewHost,
    /// The target has no live control master.
    #[error("Connect to the SSH environment before opening a preview forward.")]
    PreviewMasterUnavailable,
    #[error("Cannot {action}: {source}")]
    Io {
        action: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("Timed out while trying to {0}.")]
    Timeout(&'static str),
    #[error("Could not {action}: {detail}")]
    Command {
        action: &'static str,
        detail: String,
    },
    #[error("Invalid response while trying to {0}.")]
    InvalidResponse(&'static str),
    #[error("SSH control socket directory must be a short, private absolute path: {0}")]
    ControlDirectory(PathBuf),
    #[error(
        "KingsCode {version} has no server package for {label}; install it on the server with install.sh"
    )]
    MissingAsset { version: String, label: String },
    #[error("{0}")]
    Bootstrap(String),
}

/// Returns the stable connection key used to serialize operations on a target.
pub fn target_key(target: &SshTarget) -> String {
    serde_json::json!([target.alias, target.hostname, target.username, target.port]).to_string()
}

#[cfg(not(unix))]
const UNSUPPORTED: &str = "SSH environments need macOS or Linux for now";

/// SSH manager placeholder on unsupported platforms.
#[cfg(not(unix))]
pub struct SshManager;

#[cfg(not(unix))]
impl SshManager {
    /// Creates the platform placeholder.
    pub fn new(_config: SshManagerConfig, _prompter: Arc<dyn PasswordPrompter>) -> Self {
        Self
    }

    /// Reports that SSH tunnels are unsupported on this platform.
    pub async fn ensure(
        &self,
        _target: &SshTarget,
        _options: EnsureOptions,
    ) -> Result<EnsureOutcome, SshError> {
        Err(SshError::Unsupported(UNSUPPORTED))
    }

    /// Reports that SSH tunnels are unsupported on this platform.
    pub async fn disconnect(&self, _target: &SshTarget) -> Result<(), SshError> {
        Err(SshError::Unsupported(UNSUPPORTED))
    }

    /// Reports that SSH preview forwards are unsupported on this platform.
    pub async fn open_preview_forward(
        &self,
        _target: &SshTarget,
        _remote_port: u16,
    ) -> Result<u16, SshError> {
        Err(SshError::Unsupported(UNSUPPORTED))
    }

    /// Reports that SSH preview forwards are unsupported on this platform.
    pub async fn open_preview_forward_at(
        &self,
        _target: &SshTarget,
        _remote_port: u16,
        _remote_host: Option<&str>,
    ) -> Result<u16, SshError> {
        Err(SshError::Unsupported(UNSUPPORTED))
    }

    /// Reports that SSH preview forwards are unsupported on this platform.
    pub async fn close_preview_forward(
        &self,
        _target: &SshTarget,
        _local_port: u16,
    ) -> Result<(), SshError> {
        Err(SshError::Unsupported(UNSUPPORTED))
    }

    /// Completes immediately because there are no SSH connections.
    pub async fn shutdown(&self) {}
}

/// Returns an empty list on platforms without SSH environment support.
#[cfg(not(unix))]
pub fn discover_hosts(_home: &Path) -> Vec<DiscoveredHost> {
    Vec::new()
}

/// Reports that SSH resolution is unsupported on this platform.
#[cfg(not(unix))]
pub async fn resolve_host(_ssh_program: &Path, _alias: &str) -> Result<SshTarget, SshError> {
    Err(SshError::Unsupported(UNSUPPORTED))
}
