//! CLI tool probing and version checks for Git, Claude Code, GitHub CLI, Node, and ACP agents.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use kingscode_protocol::{
    AcpAgentConfig, AnthropicBaseUrlOverride, ClaudeSettingsSource, EnvHealth, ProviderKind,
    ToolProbeStatus,
};
use serde_json::Value;

use crate::shell::{
    resolve_agent_command_in_env, resolve_command_in_env, tokio_command_for_program,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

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

fn is_broken_shim_message(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    const PATTERNS: [&str; 5] = [
        "cannot find the path",
        "cannot find the file",
        "is not recognized",
        "no such file or directory",
        "enoent",
    ];
    PATTERNS.iter().any(|pattern| lower.contains(pattern))
}

async fn probe_tool_with_timeout(
    name: &str,
    command: &str,
    version_args: &[&str],
    env_map: &BTreeMap<String, String>,
    check_git_min: bool,
    timeout: Duration,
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
    let mut cmd = tokio_command_for_program(&resolved_path);
    cmd.args(version_args)
        .env_clear()
        .envs(env_map)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    cmd.process_group(0);

    let output = match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => {
            let error_msg = if err.raw_os_error() == Some(193) {
                format!(
                    "'{command}' at '{path_str}' is not a valid Windows executable — the installation or shim appears broken ({err})"
                )
            } else {
                format!("failed to execute '{command}': {err}")
            };
            return ToolProbeStatus {
                name: name.to_string(),
                command: command.to_string(),
                found: true,
                path: Some(path_str),
                version: None,
                meets_minimum: false,
                error: Some(error_msg),
            };
        }
        Err(_) => {
            return ToolProbeStatus {
                name: name.to_string(),
                command: command.to_string(),
                found: true,
                path: Some(path_str),
                version: None,
                meets_minimum: true,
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
        let broken_line = stdout_text
            .lines()
            .chain(stderr_text.lines())
            .map(str::trim)
            .find(|line| !line.is_empty() && is_broken_shim_message(line))
            .map(str::to_string);
        let error_msg = if let Some(line) = broken_line {
            format!(
                "'{command}' installation appears broken (exited with status {}: {line})",
                output.status
            )
        } else {
            match first_line {
                Some(line) => format!("exited with status {}: {line}", output.status),
                None => format!("exited with status {}", output.status),
            }
        };
        return ToolProbeStatus {
            name: name.to_string(),
            command: command.to_string(),
            found: true,
            path: Some(path_str),
            version: None,
            meets_minimum: false,
            error: Some(error_msg),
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

/// Builds user-facing environment warnings from the Git probe, API key status and any
/// `ANTHROPIC_BASE_URL` override.
pub(crate) fn build_env_warnings(
    git: &ToolProbeStatus,
    anthropic_api_key_set: bool,
    anthropic_base_url: Option<&AnthropicBaseUrlOverride>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if !git.found || (!git.meets_minimum && git.version.is_some()) {
        warnings.push(
            "Git >= 2.26 is required for KingsCode worktree and checkpoint safety.".to_string(),
        );
    } else if git.found
        && git.version.is_none()
        && let Some(err) = git.error.as_deref()
    {
        warnings.push(format!(
            "Could not verify Git version ({err}). Click Refresh in Diagnostics to retry."
        ));
    }
    if anthropic_api_key_set {
        warnings.push(
            "ANTHROPIC_API_KEY is set in your login environment. Claude Code and ACP agents may use API billing instead of subscription billing."
                .to_string(),
        );
    }
    if let Some(base_url) = anthropic_base_url {
        warnings.push(crate::anthropic_base_url::describe(base_url));
    }
    warnings
}

/// Probes all Phase 1/v1 required tools and configured ACP agents using the captured environment.
pub async fn probe_environment(
    login_shell: &str,
    env_map: &BTreeMap<String, String>,
    acp_agents: &[AcpAgentConfig],
    from_cache: bool,
    refreshed_at_ms: Option<i64>,
) -> EnvHealth {
    probe_environment_with_timeout(
        login_shell,
        env_map,
        acp_agents,
        from_cache,
        refreshed_at_ms,
        PROBE_TIMEOUT,
    )
    .await
}

async fn probe_environment_with_timeout(
    login_shell: &str,
    env_map: &BTreeMap<String, String>,
    acp_agents: &[AcpAgentConfig],
    from_cache: bool,
    refreshed_at_ms: Option<i64>,
    timeout: Duration,
) -> EnvHealth {
    let mut probed_slots: Vec<Option<ToolProbeStatus>> = vec![None; acp_agents.len()];
    let mut join_set: tokio::task::JoinSet<(usize, ToolProbeStatus)> = tokio::task::JoinSet::new();

    for (idx, agent) in acp_agents.iter().enumerate() {
        if !agent.enabled {
            if let Some(slot) = probed_slots.get_mut(idx) {
                *slot = Some(ToolProbeStatus {
                    name: agent.display_name.clone(),
                    command: agent.command.clone(),
                    found: false,
                    path: None,
                    version: None,
                    meets_minimum: false,
                    error: Some("Disabled in settings".to_string()),
                });
            }
            continue;
        }
        if agent.provider == ProviderKind::Subq {
            // The daemon calls SubQ's API itself; there is no command to look for.
            if let Some(slot) = probed_slots.get_mut(idx) {
                *slot = Some(ToolProbeStatus {
                    name: agent.display_name.clone(),
                    command: agent.command.clone(),
                    found: true,
                    path: None,
                    version: None,
                    meets_minimum: true,
                    error: None,
                });
            }
            continue;
        }
        let display_name = agent.display_name.clone();
        let command = agent.command.clone();
        let env_cloned = env_map.clone();
        join_set.spawn(async move {
            let effective_command =
                resolve_agent_command_in_env(&command, &env_cloned).into_owned();
            let mut status = probe_tool_with_timeout(
                &display_name,
                &effective_command,
                &["--version"],
                &env_cloned,
                false,
                timeout,
            )
            .await;
            status.command = command;
            (idx, status)
        });
    }

    let (git, mut claude, gh, node) = tokio::join!(
        probe_tool_with_timeout("Git", "git", &["--version"], env_map, true, timeout),
        probe_tool_with_timeout(
            "Claude Code",
            "claude",
            &["--version"],
            env_map,
            false,
            timeout
        ),
        probe_tool_with_timeout("GitHub CLI", "gh", &["--version"], env_map, false, timeout),
        probe_tool_with_timeout("Node.js", "node", &["--version"], env_map, false, timeout),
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

    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok((idx, status)) => {
                if let Some(slot) = probed_slots.get_mut(idx) {
                    *slot = Some(status);
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "ACP agent probe task failed");
            }
        }
    }

    let mut probed_acp = Vec::with_capacity(acp_agents.len());
    for (agent, slot) in acp_agents.iter().zip(probed_slots) {
        match slot {
            Some(status) => probed_acp.push(status),
            None => probed_acp.push(ToolProbeStatus {
                name: agent.display_name.clone(),
                command: agent.command.clone(),
                found: false,
                path: None,
                version: None,
                meets_minimum: false,
                error: Some("Probe task failed unexpectedly".to_string()),
            }),
        }
    }

    let anthropic_api_key_set = env_map
        .get("ANTHROPIC_API_KEY")
        .is_some_and(|val| !val.trim().is_empty());

    let home_dir = default_home_dir();
    let anthropic_base_url =
        crate::anthropic_base_url::detect_anthropic_base_url(env_map, home_dir.as_deref());
    let warnings = build_env_warnings(&git, anthropic_api_key_set, anthropic_base_url.as_ref());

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
        anthropic_base_url,
        warnings,
        claude_settings_sources: inspect_claude_settings_sources(home_dir.as_deref(), None),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::time::Duration;

    use kingscode_protocol::{AcpAgentConfig, ClaudeSettingsSource, ProviderKind};

    use super::{
        MIN_CLAUDE_VERSION, inspect_claude_settings_sources, meets_claude_minimum,
        meets_git_minimum, parse_git_version, probe_environment_with_timeout,
    };
    #[cfg(unix)]
    use super::{probe_environment, probe_tool_with_timeout};

    /// Writes an executable script and waits until it can run. A process that another test
    /// thread forks while the file is still open for writing keeps that handle until it execs,
    /// so running the script right away can fail with "Text file busy" (ETXTBSY).
    #[cfg(unix)]
    fn write_test_script(path: &std::path::Path, contents: &str) {
        use std::os::unix::fs::PermissionsExt;
        use std::process::{Command, Stdio};

        // ETXTBSY is 26 on Linux and macOS.
        const ETXTBSY: i32 = 26;

        if let Err(err) = fs::write(path, contents) {
            panic!("failed to write {}: {err}", path.display());
        }
        if let Err(err) = fs::set_permissions(path, fs::Permissions::from_mode(0o755)) {
            panic!("failed to chmod {}: {err}", path.display());
        }
        for _ in 0..200 {
            let spawned = Command::new(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            match spawned {
                Ok(mut child) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                Err(err) if err.raw_os_error() == Some(ETXTBSY) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("failed to run {}: {err}", path.display()),
            }
        }
        panic!("{} stayed busy", path.display());
    }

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
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path().join("bin");
        if let Err(err) = fs::create_dir_all(&bin_dir) {
            panic!("failed to create bin dir: {err}");
        }
        let fake_claude = bin_dir.join("claude");
        write_test_script(&fake_claude, "#!/bin/sh\necho '1.0.99 (Claude Code)'\n");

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

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_tool_timeout_marks_found_and_meets_minimum() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path().join("bin");
        if let Err(err) = fs::create_dir_all(&bin_dir) {
            panic!("failed to create bin dir: {err}");
        }
        let slow_tool = bin_dir.join("slowtool");
        write_test_script(&slow_tool, "#!/bin/sh\nexec /bin/sleep 5\n");

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());

        let status = probe_tool_with_timeout(
            "Slow Tool",
            "slowtool",
            &["--version"],
            &env_map,
            false,
            Duration::from_millis(50),
        )
        .await;

        assert!(status.found);
        assert_eq!(
            status.path.as_deref(),
            Some(slow_tool.to_string_lossy().as_ref())
        );
        assert_eq!(status.version, None);
        assert!(status.meets_minimum);
        assert_eq!(
            status.error.as_deref(),
            Some("timed out running 'slowtool --version'")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn git_timeout_does_not_emit_outdated_git_warning() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path().join("bin");
        if let Err(err) = fs::create_dir_all(&bin_dir) {
            panic!("failed to create bin dir: {err}");
        }
        let slow_git = bin_dir.join("git");
        write_test_script(&slow_git, "#!/bin/sh\nexec /bin/sleep 5\n");

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());

        let health = probe_environment_with_timeout(
            "/bin/zsh",
            &env_map,
            &[],
            false,
            Some(100),
            Duration::from_millis(50),
        )
        .await;

        assert!(health.git.found);
        assert!(health.git.meets_minimum);
        assert_eq!(health.git.version, None);
        assert_eq!(
            health.git.error.as_deref(),
            Some("timed out running 'git --version'")
        );
        assert!(
            !health
                .warnings
                .iter()
                .any(|w| w.contains("Git >= 2.26 is required")),
            "unexpected outdated Git warning: {:?}",
            health.warnings
        );
        assert!(
            health
                .warnings
                .iter()
                .any(|w| w.contains("Could not verify Git version")),
            "expected verification retry warning: {:?}",
            health.warnings
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn broken_shim_nonzero_exit_reports_broken_installation_and_preserves_acp_order() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path().join("bin");
        if let Err(err) = fs::create_dir_all(&bin_dir) {
            panic!("failed to create bin dir: {err}");
        }
        let broken_shim = bin_dir.join("broken-agent");
        write_test_script(
            &broken_shim,
            "#!/bin/sh\necho 'The system cannot find the path specified.' >&2\nexit 1\n",
        );

        let ok_agent = bin_dir.join("ok-agent");
        write_test_script(&ok_agent, "#!/bin/sh\necho 'ok-agent 1.2.3'\n");

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());

        let agents = vec![
            AcpAgentConfig {
                id: "broken".to_string(),
                display_name: "Broken Agent".to_string(),
                command: "broken-agent".to_string(),
                args: Vec::new(),
                default_model: None,
                enabled: true,
                provider: ProviderKind::Acp,
                env: Vec::new(),
            },
            AcpAgentConfig {
                id: "disabled".to_string(),
                display_name: "Disabled Agent".to_string(),
                command: "disabled-agent".to_string(),
                args: Vec::new(),
                default_model: None,
                enabled: false,
                provider: ProviderKind::Acp,
                env: Vec::new(),
            },
            AcpAgentConfig {
                id: "ok".to_string(),
                display_name: "Ok Agent".to_string(),
                command: "ok-agent".to_string(),
                args: Vec::new(),
                default_model: None,
                enabled: true,
                provider: ProviderKind::Acp,
                env: Vec::new(),
            },
        ];

        let health = probe_environment_with_timeout(
            "/bin/zsh",
            &env_map,
            &agents,
            false,
            Some(100),
            // A ceiling only: the scripts exit at once, but a loaded CI runner can be slow to spawn them.
            Duration::from_secs(30),
        )
        .await;

        assert_eq!(health.acp_agents.len(), 3);
        let Some(first) = health.acp_agents.first() else {
            panic!("expected first agent");
        };
        assert_eq!(first.command, "broken-agent");
        assert!(first.found);
        assert!(!first.meets_minimum);
        assert_eq!(first.version, None);
        assert!(
            first
                .error
                .as_deref()
                .is_some_and(|err| err.contains("installation appears broken")),
            "unexpected broken shim error: {:?}",
            first.error
        );

        let Some(second) = health.acp_agents.get(1) else {
            panic!("expected second agent");
        };
        assert_eq!(second.command, "disabled-agent");
        assert!(!second.found);
        assert_eq!(second.error.as_deref(), Some("Disabled in settings"));

        let Some(third) = health.acp_agents.get(2) else {
            panic!("expected third agent");
        };
        assert_eq!(third.command, "ok-agent");
        assert!(third.found);
        assert!(third.meets_minimum);
        assert_eq!(third.version.as_deref(), Some("ok-agent 1.2.3"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn subq_agents_are_available_without_a_command_on_path() {
        let agents = vec![AcpAgentConfig {
            id: "subq".to_string(),
            display_name: "SubQ".to_string(),
            command: "subq".to_string(),
            args: Vec::new(),
            default_model: None,
            enabled: true,
            provider: ProviderKind::Subq,
            env: Vec::new(),
        }];
        let empty_path: BTreeMap<String, String> =
            [("PATH".to_string(), String::new())].into_iter().collect();
        let health = probe_environment_with_timeout(
            "/bin/zsh",
            &empty_path,
            &agents,
            false,
            None,
            Duration::from_secs(5),
        )
        .await;
        let Some(subq) = health.acp_agents.first() else {
            panic!("expected the SubQ agent");
        };
        assert!(subq.found);
        assert!(subq.meets_minimum);
        assert_eq!(subq.error, None);
    }

    #[tokio::test]
    async fn codex_acp_probe_falls_back_to_codex_cli_on_path() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path();

        #[cfg(windows)]
        let codex_path = {
            let path = bin_dir.join("codex.cmd");
            if let Err(err) = fs::write(&path, "@echo off\r\necho codex-cli 0.174.0\r\n") {
                panic!("failed to write codex.cmd: {err}");
            }
            path
        };

        #[cfg(unix)]
        let codex_path = {
            let path = bin_dir.join("codex");
            write_test_script(&path, "#!/bin/sh\necho 'codex-cli 0.174.0'\n");
            path
        };

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());
        #[cfg(windows)]
        {
            if let Ok(comspec) = std::env::var("COMSPEC") {
                env_map.insert("COMSPEC".to_string(), comspec);
            }
            if let Ok(system_root) = std::env::var("SystemRoot") {
                env_map.insert("SystemRoot".to_string(), system_root);
            }
        }

        let agents = vec![AcpAgentConfig {
            id: "codex-acp".to_string(),
            display_name: "Codex (ACP)".to_string(),
            command: "codex-acp".to_string(),
            args: Vec::new(),
            default_model: None,
            enabled: true,
            provider: ProviderKind::Acp,
            env: Vec::new(),
        }];

        let health = probe_environment_with_timeout(
            "shell",
            &env_map,
            &agents,
            false,
            None,
            Duration::from_secs(5),
        )
        .await;

        let Some(codex) = health.acp_agents.first() else {
            panic!("expected Codex probe status");
        };
        assert_eq!(codex.command, "codex-acp");
        assert!(
            codex.found,
            "expected fallback to find codex: {:?}",
            codex.error
        );
        assert_eq!(
            codex.path.as_deref(),
            Some(codex_path.to_string_lossy().as_ref())
        );
        assert_eq!(codex.version.as_deref(), Some("codex-cli 0.174.0"));
        assert_eq!(codex.error, None);
    }

    #[tokio::test]
    async fn codex_acp_probe_prefers_codex_cli_when_both_are_on_path() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path();

        #[cfg(windows)]
        let codex_path = {
            let codex = bin_dir.join("codex.cmd");
            if let Err(err) = fs::write(&codex, "@echo off\r\necho codex-cli 0.177.1\r\n") {
                panic!("failed to write codex.cmd: {err}");
            }
            let acp = bin_dir.join("codex-acp.cmd");
            if let Err(err) = fs::write(
                &acp,
                "@echo off\r\necho @agentclientprotocol/codex-acp 2.14.0\r\n",
            ) {
                panic!("failed to write codex-acp.cmd: {err}");
            }
            codex
        };

        #[cfg(unix)]
        let codex_path = {
            let codex = bin_dir.join("codex");
            write_test_script(&codex, "#!/bin/sh\necho 'codex-cli 0.177.1'\n");
            let acp = bin_dir.join("codex-acp");
            write_test_script(
                &acp,
                "#!/bin/sh\necho '@agentclientprotocol/codex-acp 2.14.0'\n",
            );
            codex
        };

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());
        #[cfg(windows)]
        {
            if let Ok(comspec) = std::env::var("COMSPEC") {
                env_map.insert("COMSPEC".to_string(), comspec);
            }
            if let Ok(system_root) = std::env::var("SystemRoot") {
                env_map.insert("SystemRoot".to_string(), system_root);
            }
        }

        let agents = vec![AcpAgentConfig {
            id: "codex_personal".to_string(),
            display_name: "ChatGPT - Personal".to_string(),
            command: "codex-acp".to_string(),
            args: Vec::new(),
            default_model: None,
            enabled: true,
            provider: ProviderKind::Acp,
            env: Vec::new(),
        }];

        let health = probe_environment_with_timeout(
            "shell",
            &env_map,
            &agents,
            false,
            None,
            Duration::from_secs(5),
        )
        .await;

        let Some(codex) = health.acp_agents.first() else {
            panic!("expected Codex probe status");
        };
        assert_eq!(codex.command, "codex-acp");
        assert!(
            codex.found,
            "expected native codex CLI to be probed: {:?}",
            codex.error
        );
        assert_eq!(
            codex.path.as_deref(),
            Some(codex_path.to_string_lossy().as_ref())
        );
        assert_eq!(codex.version.as_deref(), Some("codex-cli 0.177.1"));
        assert_eq!(codex.error, None);
    }
}
