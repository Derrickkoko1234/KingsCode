//! Login-shell environment capture, sanitization, and fallback PATH management.

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use kingscode_protocol::AcpAgentConfig;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tracing::debug;

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(3);
const START_SENTINEL: &[u8] = b"__KINGSCODE_ENV_START__";
const END_SENTINEL: &[u8] = b"__KINGSCODE_ENV_END__";

const HAZARDOUS_VARS: [&str; 5] = ["PWD", "OLDPWD", "SHLVL", "_", "CLAUDECODE"];

/// Resolves the user's login shell via OS user records with platform fallback.
pub fn resolve_login_shell() -> String {
    #[cfg(unix)]
    {
        let uid = nix::unistd::Uid::current();
        if let Ok(Some(user)) = nix::unistd::User::from_uid(uid)
            && let Some(shell_str) = user.shell.to_str()
        {
            let trimmed = shell_str.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if cfg!(target_os = "macos") {
            "/bin/zsh".to_string()
        } else if Path::new("/bin/bash").is_file() {
            "/bin/bash".to_string()
        } else {
            "/bin/sh".to_string()
        }
    }
    #[cfg(not(unix))]
    {
        match env::var("COMSPEC") {
            Ok(comspec) if !comspec.trim().is_empty() => comspec,
            _ => "cmd.exe".to_string(),
        }
    }
}

/// Parses NUL-delimited `KEY=VALUE` records from `/usr/bin/env -0`.
pub fn parse_nul_env(bytes: &[u8]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for entry in bytes.split(|byte| *byte == 0) {
        if entry.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(entry);
        if let Some((key, value)) = text.split_once('=')
            && !key.is_empty()
        {
            map.insert(key.to_string(), value.to_string());
        }
    }
    map
}

/// Extracts the NUL-delimited environment block bounded by sentinel markers
/// so interactive shell MOTD or prompt noise does not corrupt parsing.
pub fn extract_sentinel_env(bytes: &[u8]) -> Option<BTreeMap<String, String>> {
    let Some(start_idx) = bytes
        .windows(START_SENTINEL.len())
        .position(|window| window == START_SENTINEL)
    else {
        return None;
    };
    let Some(content_start) = start_idx.checked_add(START_SENTINEL.len()) else {
        return None;
    };
    let Some(tail) = bytes.get(content_start..) else {
        return None;
    };
    let Some(end_rel) = tail
        .windows(END_SENTINEL.len())
        .position(|window| window == END_SENTINEL)
    else {
        return None;
    };
    let Some(slice) = tail.get(..end_rel) else {
        return None;
    };
    Some(parse_nul_env(slice))
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Prevents Windows from opening a visible console window when a GUI-subsystem
/// process spawns a console executable or `.cmd`/`.bat` shim. No-op elsewhere.
pub fn hide_console_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Same as [`hide_console_window`] for [`std::process::Command`].
pub fn hide_std_console_window(
    command: &mut std::process::Command,
) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Strips transient/hazardous variables and ensures standard user tool directories
/// exist on `PATH`, with `managed_bin_dir` (agents KingsCode installed) last so the
/// user's own installs win.
pub fn sanitize_env(
    mut env_map: BTreeMap<String, String>,
    managed_bin_dir: &Path,
) -> BTreeMap<String, String> {
    for key in HAZARDOUS_VARS {
        env_map.remove(key);
    }

    // Windows spells it `Path` and keeps the home directory in `USERPROFILE`. Downstream lookups
    // use the Unix names, so normalize them here.
    #[cfg(windows)]
    normalize_windows_env(&mut env_map);

    let home_dir = match env_map.get("HOME").cloned() {
        Some(home) => Some(home),
        None => {
            #[cfg(windows)]
            {
                env::var("HOME")
                    .ok()
                    .or_else(|| env::var("USERPROFILE").ok())
            }
            #[cfg(not(windows))]
            {
                env::var("HOME").ok()
            }
        }
    };

    let mut path_entries: Vec<PathBuf> = match env_map.get("PATH") {
        Some(existing) => env::split_paths(existing).collect(),
        None => Vec::new(),
    };

    let mut fallback_dirs: Vec<PathBuf> = Vec::new();
    if !cfg!(windows) {
        fallback_dirs.push(PathBuf::from("/opt/homebrew/bin"));
        fallback_dirs.push(PathBuf::from("/usr/local/bin"));
    }
    if let Some(home) = home_dir {
        let home_path = PathBuf::from(home);
        fallback_dirs.push(home_path.join(".local").join("bin"));
        fallback_dirs.push(home_path.join(".cargo").join("bin"));
        fallback_dirs.push(home_path.join(".volta").join("bin"));
        fallback_dirs.push(home_path.join(".opencode").join("bin"));
        let fnm_aliases = home_path
            .join(".local")
            .join("share")
            .join("fnm")
            .join("aliases")
            .join("default")
            .join("bin");
        if fnm_aliases.is_dir() {
            fallback_dirs.push(fnm_aliases);
        }
    }

    fallback_dirs.push(managed_bin_dir.to_path_buf());

    for candidate in fallback_dirs {
        if !path_entries.iter().any(|existing| existing == &candidate) {
            path_entries.push(candidate);
        }
    }

    let joined_os: OsString = match env::join_paths(&path_entries) {
        Ok(joined) => joined,
        Err(_) if cfg!(windows) => OsString::new(),
        Err(_) => OsString::from("/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"),
    };
    env_map.insert("PATH".to_string(), joined_os.to_string_lossy().into_owned());

    if !env_map.contains_key("LANG") {
        env_map.insert("LANG".to_string(), "en_US.UTF-8".to_string());
    }

    env_map
}

/// Renames the `Path` variable to `PATH` and mirrors `USERPROFILE` into `HOME` when unset.
#[cfg(windows)]
fn normalize_windows_env(env_map: &mut BTreeMap<String, String>) {
    let path_key = env_map
        .keys()
        .find(|key| key.as_str() != "PATH" && key.eq_ignore_ascii_case("PATH"))
        .cloned();
    if let Some(key) = path_key
        && let Some(value) = env_map.remove(&key)
    {
        env_map.insert("PATH".to_string(), value);
    }
    if !env_map.contains_key("HOME")
        && let Some(profile) = env_map.get("USERPROFILE").cloned()
    {
        env_map.insert("HOME".to_string(), profile);
    }
}

/// Checks whether a command is executable via absolute path or `PATH` lookup.
pub fn resolve_command_in_env(
    command: &str,
    env_map: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }

    let direct = Path::new(trimmed);
    if trimmed.contains('/') || trimmed.contains('\\') {
        return first_executable_candidate(direct, env_map);
    }

    let Some(path_val) = env_map.get("PATH") else {
        return None;
    };
    for dir in env::split_paths(path_val) {
        if let Some(found) = first_executable_candidate(&dir.join(trimmed), env_map) {
            return Some(found);
        }
    }
    None
}

/// Returns `candidate` when it is an executable file. On Windows it also tries each `PATHEXT`
/// extension (`git` -> `git.exe`, `npm` -> `npm.cmd`).
fn first_executable_candidate(
    candidate: &Path,
    env_map: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    if is_executable_file(candidate) {
        return Some(candidate.to_path_buf());
    }
    #[cfg(windows)]
    {
        let pathext = match env_map.get("PATHEXT") {
            Some(val) if !val.trim().is_empty() => val.as_str(),
            _ => ".COM;.EXE;.BAT;.CMD",
        };
        for ext in pathext.split(';').filter(|ext| !ext.is_empty()) {
            let mut with_ext = candidate.as_os_str().to_os_string();
            with_ext.push(ext);
            let with_ext = PathBuf::from(with_ext);
            if is_executable_file(&with_ext) {
                return Some(with_ext);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = env_map;
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && (metadata.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

async fn run_shell_capture_with_timeout(
    shell: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let mut command = Command::new(shell);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    command.process_group(0);

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => return Err(format!("failed to spawn shell '{shell}': {err}")),
    };

    let pid_opt = child.id();
    let stdout_handle = child.stdout.take().map(|mut stdout| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf).await;
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            buf
        })
    });

    let timed_out = tokio::select! {
        wait_res = child.wait() => {
            match wait_res {
                Ok(status) => {
                    if !status.success() {
                        debug!(shell = %shell, code = ?status.code(), "shell capture exited non-zero");
                    }
                    false
                }
                Err(err) => return Err(format!("failed waiting for shell '{shell}': {err}")),
            }
        }
        _ = tokio::time::sleep(timeout) => true,
    };

    if timed_out {
        #[cfg(unix)]
        if let Some(pid) = pid_opt
            && let Ok(pgid_i32) = i32::try_from(pid)
        {
            let pgid = nix::unistd::Pid::from_raw(pgid_i32);
            let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGTERM);
            tokio::time::sleep(Duration::from_millis(200)).await;
            let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGKILL);
        }
        #[cfg(not(unix))]
        let _ = pid_opt;

        let _ = child.kill().await;
        let _ = child.wait().await;
        return Err(format!(
            "shell environment capture timed out after {}s",
            timeout.as_secs()
        ));
    }

    let stdout_bytes = match stdout_handle {
        Some(handle) => match handle.await {
            Ok(bytes) => bytes,
            Err(_) => Vec::new(),
        },
        None => Vec::new(),
    };
    if let Some(handle) = stderr_handle {
        let _ = handle.await;
    }

    Ok(stdout_bytes)
}

fn missing_expected_probes(
    env_map: &BTreeMap<String, String>,
    acp_agents: &[AcpAgentConfig],
) -> bool {
    if resolve_command_in_env("git", env_map).is_none()
        || resolve_command_in_env("node", env_map).is_none()
        || resolve_command_in_env("claude", env_map).is_none()
    {
        return true;
    }
    for agent in acp_agents {
        if agent.enabled && resolve_command_in_env(&agent.command, env_map).is_none() {
            return true;
        }
    }
    false
}

/// Captures the user's login-shell environment using Pass 1 (non-interactive)
/// and Pass 2 (interactive sentinel fallback) if expected CLI tools are missing.
pub async fn capture_login_env(
    acp_agents: &[AcpAgentConfig],
    managed_bin_dir: &Path,
) -> (String, BTreeMap<String, String>) {
    let login_shell = resolve_login_shell();
    // Windows has no login shell to ask: the GUI process already carries the user's environment
    // (and `/usr/bin/env` does not exist), so use it directly.
    if cfg!(windows) {
        let current: BTreeMap<String, String> = env::vars().collect();
        return (login_shell, sanitize_env(current, managed_bin_dir));
    }
    let pass1_env = match run_shell_capture_with_timeout(
        &login_shell,
        &["-l", "-c", "/usr/bin/env -0"],
        CAPTURE_TIMEOUT,
    )
    .await
    {
        Ok(bytes) => Some(sanitize_env(parse_nul_env(&bytes), managed_bin_dir)),
        Err(err) => {
            debug!(error = %err, "pass 1 login-shell capture failed");
            None
        }
    };

    if let Some(ref env_map) = pass1_env
        && !missing_expected_probes(env_map, acp_agents)
    {
        return (login_shell, env_map.clone());
    }

    let interactive_script =
        "printf \"__KINGSCODE_ENV_START__\"; /usr/bin/env -0; printf \"__KINGSCODE_ENV_END__\"";
    if let Ok(bytes) = run_shell_capture_with_timeout(
        &login_shell,
        &["-i", "-l", "-c", interactive_script],
        CAPTURE_TIMEOUT,
    )
    .await
        && let Some(parsed) = extract_sentinel_env(&bytes)
        && !parsed.is_empty()
    {
        return (login_shell, sanitize_env(parsed, managed_bin_dir));
    }

    if let Some(env_map) = pass1_env
        && !env_map.is_empty()
    {
        return (login_shell, env_map);
    }

    let current: BTreeMap<String, String> = env::vars().collect();
    (login_shell, sanitize_env(current, managed_bin_dir))
}

#[cfg(test)]
mod tests {
    use super::{extract_sentinel_env, parse_nul_env, sanitize_env};

    #[test]
    fn parses_nul_delimited_env_with_equals_in_value() {
        let raw = b"FOO=bar\0EMPTY=\0TOKEN=abc=def==\0PATH=/usr/bin\0";
        let parsed = parse_nul_env(raw);
        assert_eq!(parsed.get("FOO").map(String::as_str), Some("bar"));
        assert_eq!(parsed.get("EMPTY").map(String::as_str), Some(""));
        assert_eq!(parsed.get("TOKEN").map(String::as_str), Some("abc=def=="));
        assert_eq!(parsed.get("PATH").map(String::as_str), Some("/usr/bin"));
    }

    #[test]
    fn extracts_env_between_sentinels_ignoring_interactive_noise() {
        let raw = b"Welcome to zsh!\n__KINGSCODE_ENV_START__HOME=/Users/alice\0PATH=/opt/homebrew/bin\0__KINGSCODE_ENV_END__\nbye\n";
        let Some(parsed) = extract_sentinel_env(raw) else {
            panic!("expected sentinel env to parse");
        };
        assert_eq!(parsed.get("HOME").map(String::as_str), Some("/Users/alice"));
        assert_eq!(
            parsed.get("PATH").map(String::as_str),
            Some("/opt/homebrew/bin")
        );
    }

    #[test]
    fn strips_hazardous_vars_and_appends_fallback_paths() {
        let mut input = std::collections::BTreeMap::new();
        input.insert("HOME".to_string(), "/Users/test".to_string());
        input.insert("PWD".to_string(), "/tmp".to_string());
        input.insert("OLDPWD".to_string(), "/".to_string());
        input.insert("SHLVL".to_string(), "3".to_string());
        input.insert("_".to_string(), "/usr/bin/env".to_string());
        input.insert("CLAUDECODE".to_string(), "1".to_string());
        input.insert("PATH".to_string(), "/usr/bin".to_string());

        let sanitized = sanitize_env(input, std::path::Path::new("/Users/test/.kingscode/bin"));
        assert!(!sanitized.contains_key("PWD"));
        assert!(!sanitized.contains_key("OLDPWD"));
        assert!(!sanitized.contains_key("SHLVL"));
        assert!(!sanitized.contains_key("_"));
        assert!(!sanitized.contains_key("CLAUDECODE"));
        let Some(path) = sanitized.get("PATH") else {
            panic!("expected PATH");
        };
        let entries: Vec<std::path::PathBuf> = std::env::split_paths(path).collect();
        if !cfg!(windows) {
            assert!(entries.contains(&std::path::PathBuf::from("/opt/homebrew/bin")));
        }
        assert!(
            entries.contains(
                &std::path::PathBuf::from("/Users/test")
                    .join(".local")
                    .join("bin")
            )
        );
        assert_eq!(
            entries.last(),
            Some(&std::path::PathBuf::from("/Users/test/.kingscode/bin"))
        );
        assert_eq!(
            sanitized.get("LANG").map(String::as_str),
            Some("en_US.UTF-8")
        );
    }
}
