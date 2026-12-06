//! Async login-shell environment resolver with non-blocking cached startup.

pub mod anthropic_base_url;
pub mod cache;
pub mod probe;
pub mod shell;
#[cfg(any(windows, test))]
mod windows_env;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use kingscode_protocol::{AcpAgentConfig, EnvHealth, ToolProbeStatus};
use parking_lot::RwLock;
use tracing::warn;

use crate::cache::{ensure_secure_dir, load_cached_env, save_cached_env};
pub use crate::probe::{
    MIN_CLAUDE_VERSION, default_home_dir, inspect_claude_settings_sources, meets_claude_minimum,
};
use crate::probe::{build_env_warnings, probe_environment};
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
        // The baseline for picking up environment changes made after launch.
        #[cfg(windows)]
        windows_env::remember_launch_registry_env();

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
            let anthropic_base_url = anthropic_base_url::detect_anthropic_base_url(
                &env_map,
                default_home_dir().as_deref(),
            );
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
                    anthropic_base_url,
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
        let mut health =
            probe_environment(&login_shell, &env_map, &agents, false, Some(now_ms)).await;

        {
            let mut guard = self.state.write();
            reconcile_timed_out_health(&mut health, &guard.health);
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

fn is_timeout_probe(status: &ToolProbeStatus) -> bool {
    status.found
        && status.version.is_none()
        && status
            .error
            .as_deref()
            .is_some_and(|err| err.starts_with("timed out running"))
}

fn preserve_if_timed_out(fresh: &mut ToolProbeStatus, previous: &ToolProbeStatus) -> bool {
    if is_timeout_probe(fresh)
        && previous.found
        && previous.path.is_some()
        && previous.path == fresh.path
        && previous.version.is_some()
        && previous.error.is_none()
    {
        *fresh = previous.clone();
        return true;
    }
    false
}

/// Preserves previously verified tool versions when a fresh probe transiently times out at
/// the exact same binary path, and recomputes warnings when `git` is preserved.
fn reconcile_timed_out_health(fresh: &mut EnvHealth, previous: &EnvHealth) {
    let git_preserved = preserve_if_timed_out(&mut fresh.git, &previous.git);
    preserve_if_timed_out(&mut fresh.claude, &previous.claude);
    preserve_if_timed_out(&mut fresh.gh, &previous.gh);
    preserve_if_timed_out(&mut fresh.node, &previous.node);

    for acp_fresh in &mut fresh.acp_agents {
        if let Some(acp_prev) = previous
            .acp_agents
            .iter()
            .find(|candidate| candidate.command == acp_fresh.command)
        {
            preserve_if_timed_out(acp_fresh, acp_prev);
        }
    }

    if git_preserved {
        fresh.warnings = build_env_warnings(
            &fresh.git,
            fresh.anthropic_api_key_set,
            fresh.anthropic_base_url.as_ref(),
        );
    }
}

#[cfg(test)]
mod tests {
    use kingscode_protocol::{EnvHealth, ToolProbeStatus};

    use super::reconcile_timed_out_health;

    fn sample_tool(name: &str, command: &str, path: &str, version: &str) -> ToolProbeStatus {
        ToolProbeStatus {
            name: name.to_string(),
            command: command.to_string(),
            found: true,
            path: Some(path.to_string()),
            version: Some(version.to_string()),
            meets_minimum: true,
            error: None,
        }
    }

    fn timed_out_tool(name: &str, command: &str, path: &str) -> ToolProbeStatus {
        ToolProbeStatus {
            name: name.to_string(),
            command: command.to_string(),
            found: true,
            path: Some(path.to_string()),
            version: None,
            meets_minimum: true,
            error: Some(format!("timed out running '{command} --version'")),
        }
    }

    fn sample_health(
        git: ToolProbeStatus,
        claude: ToolProbeStatus,
        acp_agents: Vec<ToolProbeStatus>,
        warnings: Vec<String>,
    ) -> EnvHealth {
        EnvHealth {
            login_shell: "cmd.exe".to_string(),
            from_cache: false,
            refreshed_at_ms: Some(1_000),
            git,
            claude,
            gh: sample_tool("GitHub CLI", "gh", "/usr/bin/gh", "2.60.0"),
            node: sample_tool("Node.js", "node", "/usr/bin/node", "v22.0.0"),
            acp_agents,
            configured_agents: Vec::new(),
            anthropic_api_key_set: false,
            anthropic_base_url: None,
            warnings,
            claude_settings_sources: Vec::new(),
        }
    }

    #[test]
    fn preserves_cached_versions_on_timeout_for_same_path_and_clears_git_warning() {
        let previous = sample_health(
            sample_tool("Git", "git", "C:\\Git\\git.exe", "git version 2.45.0"),
            sample_tool("Claude Code", "claude", "C:\\npm\\claude.cmd", "2.1.0"),
            vec![sample_tool(
                "OpenCode",
                "opencode",
                "C:\\npm\\opencode.cmd",
                "1.0.5",
            )],
            Vec::new(),
        );
        let mut fresh = sample_health(
            timed_out_tool("Git", "git", "C:\\Git\\git.exe"),
            timed_out_tool("Claude Code", "claude", "C:\\other\\claude.cmd"),
            vec![timed_out_tool(
                "OpenCode",
                "opencode",
                "C:\\npm\\opencode.cmd",
            )],
            vec!["Could not verify Git version (timed out running 'git --version'). Click Refresh in Diagnostics to retry.".to_string()],
        );

        reconcile_timed_out_health(&mut fresh, &previous);

        // Git matched path -> preserved, warning cleared.
        assert_eq!(fresh.git.version.as_deref(), Some("git version 2.45.0"));
        assert_eq!(fresh.git.error, None);
        assert!(fresh.warnings.is_empty());

        // Claude path changed -> NOT preserved.
        assert_eq!(fresh.claude.version, None);
        assert_eq!(
            fresh.claude.error.as_deref(),
            Some("timed out running 'claude --version'")
        );

        // ACP agent matched command and path -> preserved.
        let Some(acp) = fresh.acp_agents.first() else {
            panic!("expected acp agent");
        };
        assert_eq!(acp.version.as_deref(), Some("1.0.5"));
        assert_eq!(acp.error, None);
    }
}
