//! Session-launch tests for the KingsCode MCP server grant: Claude Code gets a private
//! `--mcp-config` file path (never the token on its command line), ACP agents get the HTTP
//! server when they advertise HTTP MCP support and the stdio bridge otherwise, and every grant
//! ends with the agent process.

use std::fmt::Debug;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kingscode_agents::mcp_stdio_bridge::StdioBridgeCommand;
use kingscode_agents::{AgentManager, McpGrant, McpGrantFuture, McpSessionProvider};
use kingscode_core::{CoreDb, CoreStore, ThreadBroadcastItem};
use kingscode_env::EnvResolver;
use kingscode_protocol::{AppSettings, DurableEvent, ProjectAddParams, ThreadCreateParams};
use kingscode_test_fixtures::fake_acp_agent_bin_path;
#[cfg(unix)]
use kingscode_test_fixtures::fake_claude_cli_bin_path;
use parking_lot::Mutex;
use serde_json::Value;

const TOKEN_PREFIX: &str = "test-token-";

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

/// Hands out numbered tokens and remembers which were revoked.
struct StubProvider {
    config_dir: PathBuf,
    granted: Mutex<Vec<(String, String)>>,
    revoked: Mutex<Vec<String>>,
    bridge: Mutex<Option<StdioBridgeCommand>>,
}

impl McpSessionProvider for StubProvider {
    fn grant(&self, thread_id: String, provider_agent_id: String) -> McpGrantFuture {
        let token = format!("{TOKEN_PREFIX}{}", self.granted.lock().len());
        self.granted.lock().push((thread_id, provider_agent_id));
        Box::pin(async move {
            Some(McpGrant {
                url: "http://127.0.0.1:9/mcp".to_string(),
                token,
            })
        })
    }
    fn revoke(&self, token: &str) {
        self.revoked.lock().push(token.to_string());
    }
    fn config_dir(&self) -> PathBuf {
        self.config_dir.clone()
    }
    fn stdio_bridge(&self) -> Option<StdioBridgeCommand> {
        self.bridge.lock().clone()
    }
}

struct Fixture {
    _data_dir: tempfile::TempDir,
    _proj_dir: tempfile::TempDir,
    store: CoreStore,
    manager: Arc<AgentManager>,
    provider: Arc<StubProvider>,
    thread_id: String,
}

async fn setup(agent_id: &str) -> Fixture {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let store = CoreStore::new(ok_or_panic(CoreDb::open(data_dir.path()).await, "open"));
    let env_resolver = EnvResolver::new(
        data_dir.path().to_path_buf(),
        AppSettings::default().acp_agents,
    );
    let manager = AgentManager::new(store.clone(), env_resolver, None);
    let provider = Arc::new(StubProvider {
        config_dir: data_dir.path().join("mcp"),
        granted: Mutex::new(Vec::new()),
        revoked: Mutex::new(Vec::new()),
        bridge: Mutex::new(None),
    });
    manager.set_mcp_provider(provider.clone());
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("Repo".to_string()),
                setup_script: None,
            })
            .await,
        "add_project",
    );
    let thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id,
                    title: None,
                    provider: None,
                    provider_agent_id: Some(agent_id.to_string()),
                    model: None,
                    workspace_mode: None,
                    runtime_mode: None,
                    interaction_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                },
                agent_id,
            )
            .await,
        "create_thread",
    );
    Fixture {
        _data_dir: data_dir,
        _proj_dir: proj_dir,
        store,
        manager,
        provider,
        thread_id: thread.id,
    }
}

impl Fixture {
    /// Runs one turn and returns the agent's reply text.
    async fn ask(&self, text: &str) -> String {
        let mut sub = ok_or_panic(
            self.store.subscribe_thread(&self.thread_id, 0).await,
            "subscribe",
        );
        ok_or_panic(
            self.manager
                .send_turn(
                    &self.thread_id,
                    text.to_string(),
                    Vec::new(),
                    None,
                    Vec::new(),
                    None,
                    None,
                    None,
                )
                .await,
            "send_turn",
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let mut reply = String::new();
        loop {
            match tokio::time::timeout_at(deadline, sub.live_rx.recv()).await {
                Ok(Ok(ThreadBroadcastItem::Durable(rec))) => match rec.event {
                    DurableEvent::MessageCompleted { text, .. } => reply = text,
                    DurableEvent::TurnCompleted { .. } => return reply,
                    DurableEvent::TurnFailed { message, .. } => panic!("turn failed: {message}"),
                    _ => {}
                },
                Ok(Ok(ThreadBroadcastItem::Delta(_))) => {}
                Ok(Err(err)) => panic!("broadcast error: {err}"),
                Err(_) => panic!("timed out waiting for the turn to end"),
            }
        }
    }
}

#[cfg(unix)]
fn install_recording_wrapper(fx: &Fixture, dir: &Path, agent_id: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let fake_bin = ok_or_panic(fake_claude_cli_bin_path(), "build fake-claude-cli");
    let args_file = dir.join("args.txt");
    let script = dir.join("claude-wrapper.sh");
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexec '{}' \"$@\"\n",
        args_file.display(),
        fake_bin.display()
    );
    ok_or_panic(std::fs::write(&script, body), "write wrapper");
    ok_or_panic(
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)),
        "chmod wrapper",
    );
    fx.manager
        .set_agent_override(agent_id, script.to_string_lossy().into_owned(), Vec::new());
    args_file
}

#[cfg(unix)]
#[tokio::test]
async fn claude_gets_a_private_mcp_config_file_never_the_token_in_argv() {
    let fx = setup("claude-code").await;
    let wrapper_dir = ok_or_panic(tempfile::tempdir(), "wrapper tempdir");
    let args_file = install_recording_wrapper(&fx, wrapper_dir.path(), "claude-code");

    let report: Value = ok_or_panic(serde_json::from_str(&fx.ask("report_args").await), "report");
    let config_path = PathBuf::from(
        report
            .get("mcp_config")
            .and_then(Value::as_str)
            .map_or("", |path| path),
    );
    assert!(
        config_path.is_absolute(),
        "--mcp-config takes a file path: {report}"
    );
    assert!(config_path.starts_with(&fx.provider.config_dir));

    // The command line names the file; it never holds the token or inline JSON.
    let args = ok_or_panic(std::fs::read_to_string(&args_file), "read args");
    let lines: Vec<&str> = args.lines().collect();
    let flag = lines.iter().position(|line| *line == "--mcp-config");
    assert_eq!(
        flag.and_then(|index| lines.get(index + 1)).copied(),
        config_path.to_str()
    );
    assert!(
        lines
            .iter()
            .all(|line| !line.contains(TOKEN_PREFIX) && !line.contains('{'))
    );
    // The user's own MCP servers must keep loading.
    assert!(!lines.contains(&"--strict-mcp-config"));

    // The file holds the server and bearer token, owner-only, while the session lives.
    let config: Value = ok_or_panic(
        serde_json::from_str(&ok_or_panic(
            std::fs::read_to_string(&config_path),
            "read config",
        )),
        "config json",
    );
    assert_eq!(
        config
            .pointer("/mcpServers/kingscode/type")
            .and_then(Value::as_str),
        Some("http")
    );
    assert_eq!(
        config
            .pointer("/mcpServers/kingscode/headers/Authorization")
            .and_then(Value::as_str),
        Some("Bearer test-token-0")
    );
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = ok_or_panic(std::fs::metadata(&config_path), "metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert_eq!(
        fx.provider
            .granted
            .lock()
            .first()
            .map(|(thread, agent)| (thread.as_str(), agent.as_str())),
        Some((fx.thread_id.as_str(), "claude-code"))
    );
    assert!(fx.provider.revoked.lock().is_empty());

    // The grant ends with the process: token revoked, file gone.
    fx.manager.shutdown_all().await;
    assert!(!config_path.exists(), "the config file must be deleted");
    assert_eq!(
        fx.provider.revoked.lock().as_slice(),
        [format!("{TOKEN_PREFIX}0")]
    );
}

#[tokio::test]
async fn acp_agents_get_http_mcp_or_the_stdio_bridge() {
    let fake_bin = ok_or_panic(fake_acp_agent_bin_path(), "build fake-acp-agent");

    // An agent that advertises `mcpCapabilities.http` is offered the server with a bearer header.
    let fx = setup("opencode").await;
    fx.manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        vec!["--mcp-http".to_string()],
    );
    let servers: Value = ok_or_panic(
        serde_json::from_str(&fx.ask("report_mcp_servers").await),
        "servers",
    );
    let Some(list) = servers.as_array() else {
        panic!("expected a list: {servers}");
    };
    assert_eq!(list.len(), 1, "{servers}");
    assert_eq!(
        servers.pointer("/0/type").and_then(Value::as_str),
        Some("http")
    );
    assert_eq!(
        servers.pointer("/0/name").and_then(Value::as_str),
        Some("kingscode")
    );
    assert_eq!(
        servers.pointer("/0/headers/0/name").and_then(Value::as_str),
        Some("Authorization")
    );
    assert_eq!(
        servers
            .pointer("/0/headers/0/value")
            .and_then(Value::as_str),
        Some("Bearer test-token-0")
    );
    assert!(fx.provider.revoked.lock().is_empty());
    fx.manager.shutdown_all().await;
    assert_eq!(
        fx.provider.revoked.lock().as_slice(),
        [format!("{TOKEN_PREFIX}0")]
    );

    // An agent without HTTP MCP support runs the stdio bridge, which reads the token from a
    // private file named on its command line.
    let fx = setup("opencode").await;
    *fx.provider.bridge.lock() = Some(StdioBridgeCommand {
        program: PathBuf::from("/opt/KingsCode/kingscode"),
        args: vec!["--kingscode-mcp-stdio".to_string()],
    });
    fx.manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );
    let servers: Value = ok_or_panic(
        serde_json::from_str(&fx.ask("report_mcp_servers").await),
        "servers",
    );
    assert_eq!(
        servers.pointer("/0/name").and_then(Value::as_str),
        Some("kingscode"),
        "{servers}"
    );
    assert_eq!(
        servers.pointer("/0/command").and_then(Value::as_str),
        Some("/opt/KingsCode/kingscode")
    );
    assert_eq!(
        servers.pointer("/0/args/0").and_then(Value::as_str),
        Some("--kingscode-mcp-stdio")
    );
    let config_path = PathBuf::from(
        servers
            .pointer("/0/args/1")
            .and_then(Value::as_str)
            .map_or("", |path| path),
    );
    let config = ok_or_panic(std::fs::read_to_string(&config_path), "read bridge config");
    assert!(config.contains("test-token-0"));
    assert!(!servers.to_string().contains("test-token-0"));
    fx.manager.shutdown_all().await;
    assert!(!config_path.exists(), "the config file must be deleted");
    assert_eq!(
        fx.provider.revoked.lock().as_slice(),
        [format!("{TOKEN_PREFIX}0")]
    );

    // Without HTTP MCP or a bridge the list is empty, and no token is issued at all.
    let fx = setup("opencode").await;
    fx.manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );
    let servers: Value = ok_or_panic(
        serde_json::from_str(&fx.ask("report_mcp_servers").await),
        "servers",
    );
    assert_eq!(servers, serde_json::json!([]));
    assert!(fx.provider.granted.lock().is_empty());
    fx.manager.shutdown_all().await;
}
