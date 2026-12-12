//! Standalone test daemon binary gated behind `--features test-bootstrap` for
//! Playwright end-to-end tests. Binds a loopback listener, optionally seeds the
//! `claude-agent-acp` config to point at `KINGSCODE_FAKE_ACP_AGENT_BIN` and a
//! test repository, prints one JSON ready line to stdout, and shuts down
//! cleanly on SIGINT or SIGTERM.

use std::io::{self, Write};
use std::path::PathBuf;

use kingscode_daemon::{DaemonConfig, DaemonHandle};
use kingscode_protocol::{AcpAgentConfig, AppSettings, ProjectAddParams};
use serde_json::json;
use tokio::net::TcpListener;

fn env_trimmed(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(val) => {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Err(_) => None,
    }
}

#[tokio::main]
async fn main() {
    let data_dir = match env_trimmed("KINGSCODE_TEST_DATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::temp_dir().join(format!("kingscode-e2e-{}", std::process::id())),
    };

    let extra_origins: Vec<String> = match env_trimmed("KINGSCODE_TEST_ORIGINS") {
        Some(raw) => raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    };

    let listener = match TcpListener::bind("127.0.0.1:0").await {
        Ok(l) => l,
        Err(err) => {
            eprintln!("kingscode-daemon-test: bind 127.0.0.1:0 failed: {err}");
            std::process::exit(1);
        }
    };

    let mut config = DaemonConfig::new(data_dir.clone(), "0.1.0-test");
    config.extra_allowed_origins = extra_origins;

    let daemon = match DaemonHandle::start(listener, config).await {
        Ok(d) => d,
        Err(err) => {
            eprintln!("kingscode-daemon-test: failed to start daemon: {err}");
            std::process::exit(1);
        }
    };

    let state = daemon.state();

    if let Some(fake_bin) = env_trimmed("KINGSCODE_FAKE_ACP_AGENT_BIN") {
        let mut acp_agents = vec![AcpAgentConfig {
            id: "claude-agent-acp".to_string(),
            display_name: "Claude Code (ACP)".to_string(),
            command: fake_bin,
            args: Vec::new(),
            default_model: Some("opus".to_string()),
            enabled: true,
            provider: kingscode_protocol::ProviderKind::Acp,
            env: Vec::new(),
        }];
        // The UI runs Claude threads on the built-in `claude-code` agent, which the daemon always
        // adds with the `claude` command; without this a machine with Claude Code installed would
        // run the real CLI.
        if let Some(fake_claude) = env_trimmed("KINGSCODE_FAKE_CLAUDE_CLI_BIN") {
            acp_agents.push(AcpAgentConfig {
                id: "claude-code".to_string(),
                display_name: "Claude Code".to_string(),
                command: fake_claude,
                args: Vec::new(),
                default_model: Some("default".to_string()),
                enabled: true,
                provider: kingscode_protocol::ProviderKind::ClaudeCode,
                env: Vec::new(),
            });
        }
        let mut settings = AppSettings {
            default_agent_id: "claude-agent-acp".to_string(),
            worktrees_dir: None,
            acp_agents,
            outbound_notifications: Default::default(),
        };
        if let Err(err) = state.store.set_settings(&settings).await {
            eprintln!("kingscode-daemon-test: set_settings failed: {err}");
            std::process::exit(1);
        }
        state
            .env_resolver
            .set_acp_agents(std::mem::take(&mut settings.acp_agents));
        let _ = state.env_resolver.refresh_now().await;
    }

    let seeded_project_id = if let Some(proj_root) = env_trimmed("KINGSCODE_TEST_SEED_PROJECT") {
        match state
            .store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_root,
                name: Some("SmokeRepo".to_string()),
                setup_script: None,
            })
            .await
        {
            Ok(proj) => Some(proj.id),
            Err(err) => {
                eprintln!("kingscode-daemon-test: seed project failed: {err}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    // UI settings to start with (JSON), e.g. a default runtime mode a scenario depends on.
    if let Some(raw_settings) = env_trimmed("KINGSCODE_TEST_UI_SETTINGS") {
        let settings: serde_json::Value = match serde_json::from_str(&raw_settings) {
            Ok(value) => value,
            Err(err) => {
                eprintln!("kingscode-daemon-test: KINGSCODE_TEST_UI_SETTINGS is not JSON: {err}");
                std::process::exit(1);
            }
        };
        if let Err(err) = state.store.set_ui_settings(&settings).await {
            eprintln!("kingscode-daemon-test: seed UI settings failed: {err}");
            std::process::exit(1);
        }
    }

    let bootstrap = daemon.bootstrap();
    let ready_json = json!({
        "bootstrapUrl": format!("{}/__test_bootstrap", bootstrap.http_url),
        "httpUrl": bootstrap.http_url,
        "wsUrl": bootstrap.ws_url,
        "token": bootstrap.token,
        "dataDir": data_dir.to_string_lossy().into_owned(),
        "projectId": seeded_project_id,
    });
    println!("{ready_json}");
    let _ = io::stdout().flush();

    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = sigterm.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }

    daemon.shutdown().await;
}
