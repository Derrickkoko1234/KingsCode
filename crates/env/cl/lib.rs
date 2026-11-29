//! Async login-shell environment resolver with non-blocking cached startup.

pub mod cache;
pub mod probe;
pub mod shell;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use kingscode_protocol::{AcpAgentConfig, EnvHealth, ToolProbeStatus};
use parking_lot::RwLock;
use tracing::warn;

use crate::cache::{ensure_secure_dir, load_cached_env, save_cached_env};
use crate::probe::probe_environment;
pub use crate::probe::{
    MIN_CLAUDE_VERSION, default_home_dir, inspect_claude_settings_sources, meets_claude_minimum,
};
use crate::shell::{capture_login_env, resolve_login_shell, sanitize_env};

#[derive(Debug, Clone)]
struct EnvState {
    env_map: BTreeMap<String, String>,
    health: EnvHealth,
}

/// Manages cached and live-refreshed login-shell environment variables and CLI probes.
pub struct EnvResolver {
    data_dir: PathBuf,
    acp_agents: RwLock<Vec<AcpAgentConfig>>,
    state: RwLock<EnvState>,
}

fn empty_probe(name: &str, command: &str) -> ToolProbeStatus {
    ToolProbeStatus {
        name: name.to_string(),
        command: command.to_string(),
        found: false,
        path: None,
        version: None,
        meets_minimum: false,
        error: Some("Pending environment probe".to_string()),
    }
}

/// Where KingsCode puts launchers for the agents it installs.
fn managed_bin_dir_in(data_dir: &Path) -> PathBuf {
    data_dir.join("bin")
}

fn now_epoch_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(dur) => match i64::try_from(dur.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

impl EnvResolver {
    /// Creates a resolver, loading any non-secret cached environment synchronously
    /// so cold startup remains non-blocking.
    pub fn new(data_dir: PathBuf, acp_agents: Vec<AcpAgentConfig>) -> Arc<Self> {
        if let Err(err) = ensure_secure_dir(&data_dir) {
            warn!(error = %err, "failed to prepare data dir permissions");
        }

        let initial_state = if let Some(cached) = load_cached_env(&data_dir) {
            EnvState {
                env_map: sanitize_env(cached.env, &managed_bin_dir_in(&data_dir)),
                health: cached.health,
            }
        } else {
            let login_shell = resolve_login_shell();
            let raw_env: BTreeMap<String, String> = std::env::vars().collect();
            let env_map = sanitize_env(raw_env, &managed_bin_dir_in(&data_dir));
            let anthropic_api_key_set = env_map
                .get("ANTHROPIC_API_KEY")
                .is_some_and(|val| !val.trim().is_empty());
            let mut acp_probes = Vec::with_capacity(acp_agents.len());
            for agent in &acp_agents {
                acp_probes.push(empty_probe(&agent.display_name, &agent.command));
            }
            EnvState {
                env_map,
                health: EnvHealth {
                    login_shell,
                    from_cache: false,
                    refreshed_at_ms: None,
                    git: empty_probe("Git", "git"),
                    claude: empty_probe("Claude Code", "claude"),
                    gh: empty_probe("GitHub CLI", "gh"),
                    node: empty_probe("Node.js", "node"),
                    acp_agents: acp_probes,
                    configured_agents: acp_agents.clone(),
                    anthropic_api_key_set,
                    warnings: Vec::new(),
                    claude_settings_sources: inspect_claude_settings_sources(
                        default_home_dir().as_deref(),
                        None,
                    ),
                },
            }
        };

        Arc::new(Self {
            data_dir,
            acp_agents: RwLock::new(acp_agents),
            state: RwLock::new(initial_state),
        })
    }

    /// Launches a background Tokio task to refresh the login-shell environment and CLI probes.
    pub fn spawn_background_refresh(self: &Arc<Self>) {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let _ = this.refresh_now().await;
        });
    }

    /// Runs a full login-shell environment capture and CLI probe now, updating the on-disk cache.
    pub async fn refresh_now(&self) -> EnvHealth {
        let agents = self.acp_agents.read().clone();
        let (login_shell, env_map) = capture_login_env(&agents, &self.managed_bin_dir()).await;
        let now_ms = now_epoch_ms();
        let health = probe_environment(&login_shell, &env_map, &agents, false, Some(now_ms)).await;

        {
            let mut guard = self.state.write();
            guard.env_map = env_map.clone();
            guard.health = health.clone();
        }

        if let Err(err) = save_cached_env(&self.data_dir, &login_shell, &env_map, &health) {
            warn!(error = %err, "failed to persist sanitized env cache");
        }

        health
    }

    /// Updates configured ACP agents and re-probes them immediately if refreshed later.
    pub fn set_acp_agents(&self, agents: Vec<AcpAgentConfig>) {
        let mut guard = self.acp_agents.write();
        *guard = agents;
    }

    /// Returns a snapshot of the sanitized environment map for spawning child processes.
    pub fn current_env(&self) -> BTreeMap<String, String> {
        self.state.read().env_map.clone()
    }

    /// The daemon's data directory.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The directory of launchers for KingsCode-installed agents. It is on the `PATH`
    /// of every environment this resolver returns, after the user's own directories.
    pub fn managed_bin_dir(&self) -> PathBuf {
        managed_bin_dir_in(&self.data_dir)
    }

    /// Returns the latest `EnvHealth` snapshot.
    pub fn current_health(&self) -> EnvHealth {
        self.state.read().health.clone()
    }
}
