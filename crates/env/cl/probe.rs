//! CLI tool probing and version checks for Git, Claude Code, GitHub CLI, Node, and ACP agents.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;

use kingscode_protocol::{AcpAgentConfig, EnvHealth, ToolProbeStatus};
use tokio::process::Command;

use crate::shell::resolve_command_in_env;

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Parses a `git --version` string (e.g. `"git version 2.54.0 (Apple Git-157)"`) into `(major, minor, patch)`.
pub fn parse_git_version(raw: &str) -> Option<(u32, u32, u32)> {
    let Some(version_token) = raw
        .split_whitespace()
        .find(|token| token.chars().next().is_some_and(|ch| ch.is_ascii_digit()))
    else {
        return None;
    };
    let mut parts = version_token.split('.');
    let Some(major_str) = parts.next() else {
        return None;
    };
    let Some(minor_str) = parts.next() else {
        return None;
    };
    let patch_raw = match parts.next() {
        Some(part) => part,
        None => "0",
    };
    let patch_digits: String = patch_raw
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    let Ok(major) = major_str.parse::<u32>() else {
        return None;
    };
    let Ok(minor) = minor_str.parse::<u32>() else {
        return None;
    };
    let patch = if patch_digits.is_empty() {
        0
    } else {
        match patch_digits.parse::<u32>() {
            Ok(val) => val,
            Err(_) => return None,
        }
    };
    Some((major, minor, patch))
}

/// Checks whether a parsed Git version meets KingsCode's minimum (`>= 2.26.0` for
/// `--end-of-options` and `--pathspec-from-file`).
pub fn meets_git_minimum(version: (u32, u32, u32)) -> bool {
    version.0 > 2 || (version.0 == 2 && version.1 >= 26)
}

async fn probe_tool(
    name: &str,
    command: &str,
    version_args: &[&str],
    env_map: &BTreeMap<String, String>,
    check_git_min: bool,
) -> ToolProbeStatus {
    let Some(resolved_path) = resolve_command_in_env(command, env_map) else {
        return ToolProbeStatus {
            name: name.to_string(),
            command: command.to_string(),
            found: false,
            path: None,
            version: None,
            meets_minimum: false,
            error: Some(format!("'{command}' was not found on PATH")),
        };
    };

    let path_str = resolved_path.to_string_lossy().into_owned();
    let mut cmd = Command::new(&resolved_path);
    cmd.args(version_args)
        .env_clear()
        .envs(env_map)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    cmd.process_group(0);

    let output = match tokio::time::timeout(PROBE_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => {
            return ToolProbeStatus {
                name: name.to_string(),
                command: command.to_string(),
                found: true,
                path: Some(path_str),
                version: None,
                meets_minimum: false,
                error: Some(format!("failed to execute '{command}': {err}")),
            };
        }
        Err(_) => {
            return ToolProbeStatus {
                name: name.to_string(),
                command: command.to_string(),
                found: true,
                path: Some(path_str),
                version: None,
                meets_minimum: false,
                error: Some(format!("timed out running '{command} --version'")),
            };
        }
    };

    let stdout_text = String::from_utf8_lossy(&output.stdout);
    let stderr_text = String::from_utf8_lossy(&output.stderr);
    let first_line = stdout_text
        .lines()
        .chain(stderr_text.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string);

    if !output.status.success() {
        return ToolProbeStatus {
            name: name.to_string(),
            command: command.to_string(),
            found: true,
            path: Some(path_str),
            version: first_line.clone(),
            meets_minimum: false,
            error: Some(match first_line {
                Some(line) => format!("exited with status {}: {line}", output.status),
                None => format!("exited with status {}", output.status),
            }),
        };
    }

    if check_git_min {
        let parsed = first_line.as_deref().and_then(parse_git_version);
        let ok_min = parsed.is_some_and(meets_git_minimum);
        let error = if ok_min {
            None
        } else {
            Some("Git >= 2.26 is required for safe worktree and checkpoint operations.".to_string())
        };
        return ToolProbeStatus {
            name: name.to_string(),
            command: command.to_string(),
            found: true,
            path: Some(path_str),
            version: first_line,
            meets_minimum: ok_min,
            error,
        };
    }

    ToolProbeStatus {
        name: name.to_string(),
        command: command.to_string(),
        found: true,
        path: Some(path_str),
        version: first_line,
        meets_minimum: true,
        error: None,
    }
}

/// Probes all Phase 1/v1 required tools and configured ACP agents using the captured environment.
pub async fn probe_environment(
    login_shell: &str,
    env_map: &BTreeMap<String, String>,
    acp_agents: &[AcpAgentConfig],
    from_cache: bool,
    refreshed_at_ms: Option<i64>,
) -> EnvHealth {
    let (git, claude, gh, node) = tokio::join!(
        probe_tool("Git", "git", &["--version"], env_map, true),
        probe_tool("Claude Code", "claude", &["--version"], env_map, false),
        probe_tool("GitHub CLI", "gh", &["--version"], env_map, false),
        probe_tool("Node.js", "node", &["--version"], env_map, false),
    );

    let mut probed_acp = Vec::with_capacity(acp_agents.len());
    for agent in acp_agents {
        if !agent.enabled {
            probed_acp.push(ToolProbeStatus {
                name: agent.display_name.clone(),
                command: agent.command.clone(),
                found: false,
                path: None,
                version: None,
                meets_minimum: false,
                error: Some("Disabled in settings".to_string()),
            });
            continue;
        }
        let status = probe_tool(
            &agent.display_name,
            &agent.command,
            &["--version"],
            env_map,
            false,
        )
        .await;
        probed_acp.push(status);
    }

    let anthropic_api_key_set = env_map
        .get("ANTHROPIC_API_KEY")
        .is_some_and(|val| !val.trim().is_empty());

    let mut warnings = Vec::new();
    if !git.found || !git.meets_minimum {
        warnings.push(
            "Git >= 2.26 is required for KingsCode worktree and checkpoint safety.".to_string(),
        );
    }
    if anthropic_api_key_set {
        warnings.push(
            "ANTHROPIC_API_KEY is set in your login environment. Claude Code and ACP agents may use API billing instead of subscription billing."
                .to_string(),
        );
    }

    EnvHealth {
        login_shell: login_shell.to_string(),
        from_cache,
        refreshed_at_ms,
        git,
        claude,
        gh,
        node,
        acp_agents: probed_acp,
        configured_agents: acp_agents.to_vec(),
        anthropic_api_key_set,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::{meets_git_minimum, parse_git_version};

    #[test]
    fn parses_and_validates_git_versions() {
        assert_eq!(
            parse_git_version("git version 2.54.0 (Apple Git-157)"),
            Some((2, 54, 0))
        );
        assert_eq!(parse_git_version("git version 2.25.9"), Some((2, 25, 9)));
        assert_eq!(parse_git_version("git version 2.26.0"), Some((2, 26, 0)));
        assert_eq!(parse_git_version("git version 3.0.1"), Some((3, 0, 1)));

        assert!(!meets_git_minimum((2, 25, 9)));
        assert!(meets_git_minimum((2, 26, 0)));
        assert!(meets_git_minimum((2, 54, 0)));
        assert!(meets_git_minimum((3, 0, 0)));
    }
}
