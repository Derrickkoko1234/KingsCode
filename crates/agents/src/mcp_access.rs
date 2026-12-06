//! Gives every agent session access to KingsCode's own loopback MCP server.
//!
//! The daemon implements [`McpSessionProvider`] (it owns the server and the per-session bearer
//! tokens); the session actors only ask it for a grant when a process starts. A grant lives in an
//! [`McpLease`] stored on the running process, so the token is revoked (and Claude's config file
//! deleted) when the process ends, however it ends.
//!
//! The token never goes on a command line: Claude Code reads it from a `0600` `--mcp-config` file,
//! ACP agents with HTTP MCP get it in the `session/new` request body, and other ACP agents run
//! the [stdio bridge](crate::mcp_stdio_bridge), which reads it from a `0600` file.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{Value, json};
use tracing::warn;

use crate::mcp_stdio_bridge::{StdioBridgeCommand, StdioBridgeConfig};

/// The MCP server name agents see; tool names reach the UI as `mcp__kingscode__<tool>`.
pub const MCP_SERVER_NAME: &str = "kingscode";

/// A fresh endpoint and bearer token for one agent session.
pub struct McpGrant {
    pub url: String,
    pub token: String,
}

/// Boxed future returned by [`McpSessionProvider::grant`].
pub type McpGrantFuture = Pin<Box<dyn Future<Output = Option<McpGrant>> + Send>>;

/// Issues and revokes per-session access to the KingsCode MCP server. Implemented by the daemon
/// so this crate stays independent of the HTTP layer.
pub trait McpSessionProvider: Send + Sync {
    /// Registers a session for `thread_id` run by `provider_agent_id`; `None` when the thread is
    /// unknown or the server is unavailable (the agent then simply runs without the tools).
    fn grant(&self, thread_id: String, provider_agent_id: String) -> McpGrantFuture;

    /// Ends the session: its token stops working immediately.
    fn revoke(&self, token: &str);

    /// Private folder (owner-only) where Claude's `--mcp-config` files and the stdio bridge's
    /// config files are written.
    fn config_dir(&self) -> PathBuf;

    /// How an ACP agent without HTTP MCP starts the stdio bridge; `None` when this app can't
    /// run one, and those agents then go without the server.
    fn stdio_bridge(&self) -> Option<StdioBridgeCommand> {
        None
    }
}

/// A live grant. Dropping it revokes the token and removes the config file, if any.
pub struct McpLease {
    provider: Arc<dyn McpSessionProvider>,
    token: String,
    config_path: Option<PathBuf>,
}

impl McpLease {
    /// The private file written for this grant: Claude Code's `--mcp-config`, or the stdio
    /// bridge's config.
    pub fn config_path(&self) -> Option<&Path> {
        self.config_path.as_deref()
    }
}

impl Drop for McpLease {
    fn drop(&mut self) {
        self.provider.revoke(&self.token);
        if let Some(path) = self.config_path.take()
            && let Err(err) = std::fs::remove_file(&path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            warn!(error = %err, "failed to remove MCP config file");
        }
    }
}

/// Writes `contents` to a new file only the owner can read.
pub fn write_private_file(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(err) => return Err(err),
    };
    file.write_all(contents.as_bytes())
}

/// The `--mcp-config` document for Claude Code: our server only. The user's own servers still
/// load from Claude's regular config because `--strict-mcp-config` is never passed.
pub fn claude_mcp_config(grant: &McpGrant) -> Value {
    json!({
        "mcpServers": {
            MCP_SERVER_NAME: {
                "type": "http",
                "url": grant.url,
                "headers": { "Authorization": format!("Bearer {}", grant.token) },
            }
        }
    })
}

/// The `session/new|load|resume` `mcpServers` entry for an ACP agent that supports HTTP MCP.
pub fn acp_mcp_server(grant: &McpGrant) -> Value {
    json!({
        "type": "http",
        "name": MCP_SERVER_NAME,
        "url": grant.url,
        "headers": [{ "name": "Authorization", "value": format!("Bearer {}", grant.token) }],
    })
}

/// The `session/new|load|resume` `mcpServers` entry that runs the stdio bridge, which reads its
/// URL and token from `config_path`.
pub fn acp_stdio_mcp_server(bridge: &StdioBridgeCommand, config_path: &Path) -> Value {
    let mut args = bridge.args.clone();
    args.push(config_path.to_string_lossy().into_owned());
    json!({
        "name": MCP_SERVER_NAME,
        "command": bridge.program.to_string_lossy(),
        "args": args,
        "env": [],
    })
}

/// Appends `--mcp-config <path>` (the path, never the config itself).
pub fn push_claude_mcp_args(args: &mut Vec<String>, config_path: &Path) {
    args.push("--mcp-config".to_string());
    args.push(config_path.to_string_lossy().into_owned());
}

/// Grants access for a Claude Code process and writes its private config file.
pub async fn lease_for_claude(
    provider: &Arc<dyn McpSessionProvider>,
    thread_id: &str,
    provider_agent_id: &str,
) -> Option<McpLease> {
    let Some(grant) = provider
        .grant(thread_id.to_string(), provider_agent_id.to_string())
        .await
    else {
        return None;
    };
    let document = claude_mcp_config(&grant);
    lease_with_private_file(provider, grant, "claude", &document)
}

/// Writes `document` to a new private file in the provider's config folder and returns the lease
/// that deletes it. On any failure the grant is revoked and no file is left behind.
fn lease_with_private_file(
    provider: &Arc<dyn McpSessionProvider>,
    grant: McpGrant,
    prefix: &str,
    document: &Value,
) -> Option<McpLease> {
    let dir = provider.config_dir();
    let path = dir.join(format!("{prefix}-{}.json", uuid::Uuid::new_v4()));
    let document = match serde_json::to_string(document) {
        Ok(text) => text,
        Err(err) => {
            warn!(error = %err, "failed to encode MCP config");
            provider.revoke(&grant.token);
            return None;
        }
    };
    if let Err(err) = std::fs::create_dir_all(&dir) {
        warn!(error = %err, "failed to create MCP config folder");
        provider.revoke(&grant.token);
        return None;
    }
    if let Err(err) = write_private_file(&path, &document) {
        warn!(error = %err, "failed to write MCP config file");
        // A partial file may exist; never leave a token on disk.
        let _ = std::fs::remove_file(&path);
        provider.revoke(&grant.token);
        return None;
    }
    Some(McpLease {
        provider: Arc::clone(provider),
        token: grant.token,
        config_path: Some(path),
    })
}

/// Grants access for an ACP agent: the lease to keep on the process and the `mcpServers` entry.
/// An agent with HTTP MCP (`supports_http`) connects to the server directly; any other agent gets
/// the stdio bridge, when the provider has one. `None`, with no token issued, when neither works.
pub async fn lease_for_acp(
    provider: &Arc<dyn McpSessionProvider>,
    thread_id: &str,
    provider_agent_id: &str,
    supports_http: bool,
) -> Option<(McpLease, Value)> {
    let bridge = if supports_http {
        None
    } else {
        match provider.stdio_bridge() {
            Some(bridge) => Some(bridge),
            None => return None,
        }
    };
    let Some(grant) = provider
        .grant(thread_id.to_string(), provider_agent_id.to_string())
        .await
    else {
        return None;
    };
    let Some(bridge) = bridge else {
        let server = acp_mcp_server(&grant);
        let lease = McpLease {
            provider: Arc::clone(provider),
            token: grant.token,
            config_path: None,
        };
        return Some((lease, server));
    };
    let config = StdioBridgeConfig {
        url: grant.url.clone(),
        token: grant.token.clone(),
    };
    let document = match serde_json::to_value(&config) {
        Ok(document) => document,
        Err(err) => {
            warn!(error = %err, "failed to encode the MCP bridge config");
            provider.revoke(&grant.token);
            return None;
        }
    };
    let lease = match lease_with_private_file(provider, grant, "acp-stdio", &document) {
        Some(lease) => lease,
        None => return None,
    };
    let server = match lease.config_path() {
        Some(path) => acp_stdio_mcp_server(&bridge, path),
        // `lease_with_private_file` always records its file.
        None => return None,
    };
    Some((lease, server))
}

/// Grants access for a native provider, whose agent loop the daemon runs and which calls the
/// server itself: the lease to keep for the session and the grant to connect with.
pub async fn lease_for_native(
    provider: &Arc<dyn McpSessionProvider>,
    thread_id: &str,
    provider_agent_id: &str,
) -> Option<(McpLease, McpGrant)> {
    let Some(grant) = provider
        .grant(thread_id.to_string(), provider_agent_id.to_string())
        .await
    else {
        return None;
    };
    let lease = McpLease {
        provider: Arc::clone(provider),
        token: grant.token.clone(),
        config_path: None,
    };
    Some((lease, grant))
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    struct FakeProvider {
        dir: PathBuf,
        revoked: Mutex<Vec<String>>,
        bridge: Option<StdioBridgeCommand>,
    }

    impl McpSessionProvider for FakeProvider {
        fn grant(&self, _thread_id: String, _provider_agent_id: String) -> McpGrantFuture {
            Box::pin(async {
                Some(McpGrant {
                    url: "http://127.0.0.1:1/mcp".to_string(),
                    token: "tok-secret".to_string(),
                })
            })
        }
        fn revoke(&self, token: &str) {
            self.revoked.lock().push(token.to_string());
        }
        fn config_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn stdio_bridge(&self) -> Option<StdioBridgeCommand> {
            self.bridge.clone()
        }
    }

    fn provider(dir: &Path) -> Arc<FakeProvider> {
        Arc::new(FakeProvider {
            dir: dir.to_path_buf(),
            revoked: Mutex::new(Vec::new()),
            bridge: None,
        })
    }

    #[tokio::test]
    async fn claude_lease_writes_private_config_and_cleans_up() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let fake = provider(temp.path());
        let as_dyn: Arc<dyn McpSessionProvider> = fake.clone();
        let Some(lease) = lease_for_claude(&as_dyn, "thread-1", "claude").await else {
            panic!("expected a lease");
        };
        let Some(path) = lease.config_path().map(Path::to_path_buf) else {
            panic!("expected a config path");
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) => panic!("read config: {err}"),
        };
        assert!(text.contains("Bearer tok-secret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = match std::fs::metadata(&path) {
                Ok(meta) => meta.permissions().mode() & 0o777,
                Err(err) => panic!("metadata: {err}"),
            };
            assert_eq!(mode, 0o600);
        }

        // The args carry the path, never the token.
        let mut args = vec!["-p".to_string()];
        push_claude_mcp_args(&mut args, &path);
        assert_eq!(args.first().map(String::as_str), Some("-p"));
        assert_eq!(args.get(1).map(String::as_str), Some("--mcp-config"));
        assert!(args.iter().all(|arg| !arg.contains("tok-secret")));

        drop(lease);
        assert!(!path.exists(), "config file must be deleted with the lease");
        assert_eq!(fake.revoked.lock().as_slice(), ["tok-secret".to_string()]);
    }

    #[tokio::test]
    async fn acp_lease_builds_http_server_with_bearer_header() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let fake = provider(temp.path());
        let as_dyn: Arc<dyn McpSessionProvider> = fake.clone();
        let Some((lease, server)) = lease_for_acp(&as_dyn, "thread-1", "codex", true).await else {
            panic!("expected a lease");
        };
        assert_eq!(server.get("type").and_then(Value::as_str), Some("http"));
        assert_eq!(
            server.get("name").and_then(Value::as_str),
            Some(MCP_SERVER_NAME)
        );
        assert_eq!(
            server.pointer("/headers/0/value").and_then(Value::as_str),
            Some("Bearer tok-secret")
        );
        assert!(lease.config_path().is_none());
        drop(lease);
        assert_eq!(fake.revoked.lock().len(), 1);
    }

    #[tokio::test]
    async fn acp_lease_without_http_runs_the_stdio_bridge() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let fake = Arc::new(FakeProvider {
            dir: temp.path().to_path_buf(),
            revoked: Mutex::new(Vec::new()),
            bridge: Some(StdioBridgeCommand {
                program: PathBuf::from("/Applications/KingsCode.app/Contents/MacOS/KingsCode"),
                args: vec!["--kingscode-mcp-stdio".to_string()],
            }),
        });
        let as_dyn: Arc<dyn McpSessionProvider> = fake.clone();
        let Some((lease, server)) = lease_for_acp(&as_dyn, "thread-1", "agy", false).await else {
            panic!("expected a lease");
        };
        assert_eq!(
            server.get("name").and_then(Value::as_str),
            Some(MCP_SERVER_NAME)
        );
        assert_eq!(
            server.get("command").and_then(Value::as_str),
            Some("/Applications/KingsCode.app/Contents/MacOS/KingsCode")
        );
        assert!(server.get("type").is_none(), "stdio entries carry no type");
        // The args name the private file; the token is only inside it.
        assert!(!server.to_string().contains("tok-secret"));
        let Some(path) = lease.config_path().map(Path::to_path_buf) else {
            panic!("expected a config path");
        };
        assert_eq!(
            server.pointer("/args/1").and_then(Value::as_str),
            Some(path.to_string_lossy().as_ref())
        );
        let config: StdioBridgeConfig = match std::fs::read_to_string(&path)
            .map_err(|err| err.to_string())
            .and_then(|text| serde_json::from_str(&text).map_err(|err| err.to_string()))
        {
            Ok(config) => config,
            Err(err) => panic!("read bridge config: {err}"),
        };
        assert_eq!(config.token, "tok-secret");
        assert_eq!(config.url, "http://127.0.0.1:1/mcp");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = match std::fs::metadata(&path) {
                Ok(meta) => meta.permissions().mode() & 0o777,
                Err(err) => panic!("metadata: {err}"),
            };
            assert_eq!(mode, 0o600);
        }
        drop(lease);
        assert!(!path.exists(), "config file must be deleted with the lease");
        assert_eq!(fake.revoked.lock().as_slice(), ["tok-secret".to_string()]);
    }

    #[tokio::test]
    async fn acp_lease_without_http_or_bridge_issues_no_token() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let fake = provider(temp.path());
        let as_dyn: Arc<dyn McpSessionProvider> = fake.clone();
        assert!(
            lease_for_acp(&as_dyn, "thread-1", "agy", false)
                .await
                .is_none()
        );
        assert!(fake.revoked.lock().is_empty());
    }
}
