//! CLI tool probing and version checks for Git, Claude Code, GitHub CLI, Node, and ACP agents.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use kingscode_protocol::{AcpAgentConfig, ClaudeSettingsSource, EnvHealth, ToolProbeStatus};
use serde_json::Value;
use tokio::process::Command;

use crate::shell::resolve_command_in_env;

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Minimum supported Claude Code CLI version (`2.0.0`).
pub const MIN_CLAUDE_VERSION: (u64, u64, u64) = (2, 0, 0);

/// Parses the first semver-like `major.minor[.patch]` token from CLI `--version` output.
fn parse_semver_triplet(raw: &str) -> Option<(u64, u64, u64)> {
    let Some(version_token) = raw.split_whitespace().find(|token| {
        let candidate = match token.strip_prefix('v') {
            Some(rest) => rest,
            None => token,
        };
        candidate
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_digit())
    }) else {
        return None;
    };
    let clean_token = match version_token.strip_prefix('v') {
        Some(rest) => rest,
        None => version_token,
    };
    let mut parts = clean_token.split('.');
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
    let Ok(major) = major_str.parse::<u64>() else {
        return None;
    };
    let Ok(minor) = minor_str.parse::<u64>() else {
        return None;
    };
    let patch = if patch_digits.is_empty() {
        0
    } else {
        match patch_digits.parse::<u64>() {
            Ok(val) => val,
            Err(_) => return None,
        }
    };
    Some((major, minor, patch))
}

/// Parses a `git --version` string (e.g. `"git version 2.54.0 (Apple Git-157)"`) into `(major, minor, patch)`.
pub fn parse_git_version(raw: &str) -> Option<(u32, u32, u32)> {
    let Some((major, minor, patch)) = parse_semver_triplet(raw) else {
        return None;
    };
    let Ok(major_u32) = u32::try_from(major) else {
        return None;
    };
    let Ok(minor_u32) = u32::try_from(minor) else {
        return None;
    };
    let Ok(patch_u32) = u32::try_from(patch) else {
        return None;
    };
    Some((major_u32, minor_u32, patch_u32))
}

/// Checks whether a parsed Git version meets KingsCode's minimum (`>= 2.26.0` for
/// `--end-of-options` and `--pathspec-from-file`).
pub fn meets_git_minimum(version: (u32, u32, u32)) -> bool {
    version.0 > 2 || (version.0 == 2 && version.1 >= 26)
}

/// Checks whether a `claude --version` output string meets [`MIN_CLAUDE_VERSION`].
pub fn meets_claude_minimum(version_output: &str) -> bool {
    parse_semver_triplet(version_output).is_some_and(|version| version >= MIN_CLAUDE_VERSION)
}

/// Returns the current user's home directory from `HOME` or `USERPROFILE`.
pub fn default_home_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return Some(PathBuf::from(home));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE")
        && !profile.is_empty()
    {
        return Some(PathBuf::from(profile));
    }
    None
}

fn extract_string_array(obj: &serde_json::Map<String, Value>, key: &str) -> Vec<String> {
    let Some(arr) = obj.get(key).and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

fn inspect_claude_settings_file(scope: &str, path: &Path) -> ClaudeSettingsSource {
    let path_str = path.to_string_lossy().into_owned();
    let Ok(raw) = fs::read_to_string(path) else {
        return ClaudeSettingsSource {
            scope: scope.to_string(),
            path: path_str,
            exists: false,
            allow_rules: Vec::new(),
            deny_rules: Vec::new(),
            ask_rules: Vec::new(),
            hook_events: Vec::new(),
        };
    };

    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return ClaudeSettingsSource {
            scope: scope.to_string(),
            path: path_str,
            exists: true,
            allow_rules: Vec::new(),
            deny_rules: Vec::new(),
            ask_rules: Vec::new(),
            hook_events: Vec::new(),
        };
    };

    let (allow_rules, deny_rules, ask_rules) =
        match value.get("permissions").and_then(Value::as_object) {
            Some(perms) => (
                extract_string_array(perms, "allow"),
                extract_string_array(perms, "deny"),
                extract_string_array(perms, "ask"),
            ),
            None => (Vec::new(), Vec::new(), Vec::new()),
        };

    let mut hook_events: Vec<String> = match value.get("hooks").and_then(Value::as_object) {
        Some(hooks) => hooks.keys().cloned().collect(),
        None => Vec::new(),
    };
    hook_events.sort();

    ClaudeSettingsSource {
        scope: scope.to_string(),
        path: path_str,
        exists: true,
        allow_rules,
        deny_rules,
        ask_rules,
        hook_events,
    }
}

/// Inspects Claude Code user and project settings files in read-only mode,
/// extracting only permission rule lists and hook event names (never `env` or secrets).
pub fn inspect_claude_settings_sources(
    home_dir: Option<&Path>,
    workspace_root: Option<&Path>,
) -> Vec<ClaudeSettingsSource> {
    let mut sources = Vec::new();
    if let Some(home) = home_dir {
        let claude_dir = home.join(".claude");
        sources.push(inspect_claude_settings_file(
            "user",
            &claude_dir.join("settings.json"),
        ));
        sources.push(inspect_claude_settings_file(
            "user_local",
            &claude_dir.join("settings.local.json"),
        ));
    }
    if let Some(ws) = workspace_root {
        let claude_dir = ws.join(".claude");
        sources.push(inspect_claude_settings_file(
            "project",
            &claude_dir.join("settings.json"),
        ));
        sources.push(inspect_claude_settings_file(
            "project_local",
            &claude_dir.join("settings.local.json"),
        ));
    }
    sources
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
    let mut acp_join_set = tokio::task::JoinSet::new();
    let mut probed_acp_indexed: Vec<(usize, ToolProbeStatus)> = Vec::with_capacity(acp_agents.len());
    for (idx, agent) in acp_agents.iter().enumerate() {
        if !agent.enabled {
            probed_acp_indexed.push((
                idx,
                ToolProbeStatus {
                    name: agent.display_name.clone(),
                    command: agent.command.clone(),
                    found: false,
                    path: None,
                    version: None,
                    meets_minimum: false,
                    error: Some("Disabled in settings".to_string()),
                },
            ));
            continue;
        }
        let display_name = agent.display_name.clone();
        let command = agent.command.clone();
        let env_clone = env_map.clone();
        acp_join_set.spawn(async move {
            let status =
                probe_tool(&display_name, &command, &["--version"], &env_clone, false).await;
            (idx, status)
        });
    }

    let (git, mut claude, gh, node, acp_results) = tokio::join!(
        probe_tool("Git", "git", &["--version"], env_map, true),
        probe_tool("Claude Code", "claude", &["--version"], env_map, false),
        probe_tool("GitHub CLI", "gh", &["--version"], env_map, false),
        probe_tool("Node.js", "node", &["--version"], env_map, false),
        async move {
            let mut results = Vec::new();
            while let Some(joined) = acp_join_set.join_next().await {
                if let Ok(item) = joined {
                    results.push(item);
                }
            }
            results
        },
    );

    if claude.found && claude.error.is_none() {
        let version_str = match claude.version.as_deref() {
            Some(ver) => ver,
            None => "",
        };
        if !meets_claude_minimum(version_str) {
            let found_label = if version_str.is_empty() {
                "unknown"
            } else {
                version_str
            };
            claude.meets_minimum = false;
            claude.error = Some(format!(
                "Claude Code >= {}.{}.{} is required (found {})",
                MIN_CLAUDE_VERSION.0, MIN_CLAUDE_VERSION.1, MIN_CLAUDE_VERSION.2, found_label
            ));
        }
    }

    probed_acp_indexed.extend(acp_results);
    probed_acp_indexed.sort_by_key(|(idx, _)| *idx);
    let probed_acp: Vec<ToolProbeStatus> = probed_acp_indexed
        .into_iter()
        .map(|(_, status)| status)
        .collect();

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
        claude_settings_sources: inspect_claude_settings_sources(
            default_home_dir().as_deref(),
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::collections::BTreeMap;
    use std::fs;

    use kingscode_protocol::ClaudeSettingsSource;

    #[cfg(unix)]
    use super::probe_environment;
    use super::{
        MIN_CLAUDE_VERSION, inspect_claude_settings_sources, meets_claude_minimum,
        meets_git_minimum, parse_git_version,
    };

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

    #[test]
    fn validates_claude_minimum_versions() {
        assert_eq!(MIN_CLAUDE_VERSION, (2, 0, 0));
        assert!(meets_claude_minimum("2.1.332 (Claude Code)"));
        assert!(meets_claude_minimum("2.0.0"));
        assert!(meets_claude_minimum("v2.0.1"));
        assert!(meets_claude_minimum("3.0.0 (Claude Code)"));

        assert!(!meets_claude_minimum("1.0.99"));
        assert!(!meets_claude_minimum("1.99.99 (Claude Code)"));
        assert!(!meets_claude_minimum("malformed"));
        assert!(!meets_claude_minimum(""));
        assert!(!meets_claude_minimum("2"));
    }

    #[test]
    fn inspects_claude_settings_sources_safely() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let home_dir = temp.path().join("home");
        let workspace_dir = temp.path().join("workspace");

        let user_claude_dir = home_dir.join(".claude");
        if let Err(err) = fs::create_dir_all(&user_claude_dir) {
            panic!("failed to create user .claude dir: {err}");
        }
        let ws_claude_dir = workspace_dir.join(".claude");
        if let Err(err) = fs::create_dir_all(&ws_claude_dir) {
            panic!("failed to create workspace .claude dir: {err}");
        }

        let user_settings_path = user_claude_dir.join("settings.json");
        let user_settings_json = r#"{
            "env": {
                "ANTHROPIC_API_KEY": "sk-ant-super-secret",
                "GITHUB_TOKEN": "ghp_secret"
            },
            "permissions": {
                "allow": ["Read", "Bash(git status:*)"],
                "deny": ["Read(.env)"],
                "ask": ["Bash(rm:*)"]
            },
            "hooks": {
                "PreToolUse": [{"matcher": "Bash"}],
                "PostToolUse": [{"matcher": "Edit"}]
            }
        }"#;
        if let Err(err) = fs::write(&user_settings_path, user_settings_json) {
            panic!("failed to write user settings.json: {err}");
        }

        // Write invalid JSON in project settings.json to verify resilience.
        let project_settings_path = ws_claude_dir.join("settings.json");
        if let Err(err) = fs::write(&project_settings_path, "{ not valid json") {
            panic!("failed to write invalid project settings.json: {err}");
        }

        let sources = inspect_claude_settings_sources(Some(&home_dir), Some(&workspace_dir));
        assert_eq!(sources.len(), 4);

        assert_eq!(
            sources.first(),
            Some(&ClaudeSettingsSource {
                scope: "user".to_string(),
                path: user_settings_path.to_string_lossy().into_owned(),
                exists: true,
                allow_rules: vec!["Read".to_string(), "Bash(git status:*)".to_string()],
                deny_rules: vec!["Read(.env)".to_string()],
                ask_rules: vec!["Bash(rm:*)".to_string()],
                hook_events: vec!["PostToolUse".to_string(), "PreToolUse".to_string()],
            })
        );

        let user_local = sources.get(1);
        assert!(user_local.is_some_and(|src| {
            src.scope == "user_local"
                && !src.exists
                && src.allow_rules.is_empty()
                && src.deny_rules.is_empty()
                && src.ask_rules.is_empty()
                && src.hook_events.is_empty()
        }));

        let project = sources.get(2);
        assert!(project.is_some_and(|src| {
            src.scope == "project"
                && src.exists
                && src.allow_rules.is_empty()
                && src.deny_rules.is_empty()
                && src.ask_rules.is_empty()
                && src.hook_events.is_empty()
        }));

        let project_local = sources.get(3);
        assert!(project_local.is_some_and(|src| src.scope == "project_local" && !src.exists));

        let serialized_debug = format!("{sources:?}");
        assert!(!serialized_debug.contains("sk-ant-super-secret"));
        assert!(!serialized_debug.contains("ghp_secret"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_environment_rejects_claude_below_minimum_version() {
        use std::os::unix::fs::PermissionsExt;

        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path().join("bin");
        if let Err(err) = fs::create_dir_all(&bin_dir) {
            panic!("failed to create bin dir: {err}");
        }
        let fake_claude = bin_dir.join("claude");
        if let Err(err) = fs::write(&fake_claude, "#!/bin/sh\necho '1.0.99 (Claude Code)'\n") {
            panic!("failed to write fake claude script: {err}");
        }
        if let Err(err) = fs::set_permissions(&fake_claude, fs::Permissions::from_mode(0o755)) {
            panic!("failed to chmod fake claude script: {err}");
        }

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());

        let health = probe_environment("/bin/zsh", &env_map, &[], false, Some(100)).await;
        assert!(health.claude.found);
        assert!(!health.claude.meets_minimum);
        assert_eq!(
            health.claude.version.as_deref(),
            Some("1.0.99 (Claude Code)")
        );
        assert_eq!(
            health.claude.error.as_deref(),
            Some("Claude Code >= 2.0.0 is required (found 1.0.99 (Claude Code))")
        );
    }
}
