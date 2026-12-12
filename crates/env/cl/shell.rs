//! Login-shell environment capture, sanitization, and fallback PATH management.

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use kingscode_protocol::{AcpAgentConfig, ProviderKind};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tracing::debug;

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(3);
const START_SENTINEL: &[u8] = b"__KINGSCODE_ENV_START__";
const END_SENTINEL: &[u8] = b"__KINGSCODE_ENV_END__";

const HAZARDOUS_VARS: [&str; 5] = ["PWD", "OLDPWD", "SHLVL", "_", "CLAUDECODE"];

/// Variables a Claude Code session sets for the processes it runs, removed when KingsCode
/// itself was started inside one (`CLAUDECODE` is set). They describe that session, not the
/// user's setup: its ids and entry point (which make a child Claude Code act as part of it),
/// its host's sockets, tokens and folders, and the signed-in account. Claude Code settings
/// a user sets on purpose, such as `CLAUDE_CODE_USE_BEDROCK` or `CLAUDE_CODE_GIT_BASH_PATH`,
/// are not on this list.
const CLAUDE_SESSION_VARS: &[&str] = &[
    "CLAUDE_AGENT_SDK_MCP_NO_PREFIX",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_CODE_ACCOUNT_UUID",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_DESKTOP_APP_VERSION",
    "CLAUDE_CODE_ENABLE_ASK_USER_QUESTION_TOOL",
    "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_HOST_SESSION_ID",
    "CLAUDE_CODE_HOST_SHORT_SCRATCHPAD",
    "CLAUDE_CODE_HOST_SHORT_TEMP_DIRS",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_ORGANIZATION_UUID",
    "CLAUDE_CODE_SDK_HAS_HOST_AUTH_REFRESH",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_CODE_STARTUP_FAILURE_RESULTS",
    "CLAUDE_CODE_TERMINAL_MCP_TOOLS",
    "CLAUDE_CODE_USER_EMAIL",
    "CLAUDE_PID",
];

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
pub fn hide_std_console_window(command: &mut std::process::Command) -> &mut std::process::Command {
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
    if env_map.contains_key("CLAUDECODE") {
        for key in CLAUDE_SESSION_VARS {
            env_map.remove(*key);
        }
    }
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

/// Renames Windows-cased environment variables (`Path`, `PathExt`, `ComSpec`) to
/// uppercase canonical keys and mirrors `USERPROFILE` into `HOME` when unset.
#[cfg(any(windows, test))]
fn normalize_windows_var_casing(env_map: &mut BTreeMap<String, String>, canonical: &str) {
    if env_map.contains_key(canonical) {
        return;
    }
    let matching_key = env_map
        .keys()
        .find(|key| key.as_str() != canonical && key.eq_ignore_ascii_case(canonical))
        .cloned();
    if let Some(key) = matching_key
        && let Some(value) = env_map.remove(&key)
    {
        env_map.insert(canonical.to_string(), value);
    }
}

/// Renames Windows environment keys (`Path`, `PathExt`, `ComSpec`) to uppercase and mirrors
/// `USERPROFILE` into `HOME` when unset.
#[cfg(any(windows, test))]
fn normalize_windows_env(env_map: &mut BTreeMap<String, String>) {
    for canonical in ["PATH", "PATHEXT", "COMSPEC"] {
        normalize_windows_var_casing(env_map, canonical);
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
    resolve_command_in_env_for_platform(command, env_map, cfg!(windows))
}

/// Preferred replacement when a bare legacy command should upgrade to the native
/// CLI if it is installed on `PATH` (saved `codex-acp` configs upgrade to the
/// official `codex` CLI; explicit paths containing directory separators never upgrade).
fn preferred_agent_command(command: &str) -> Option<&'static str> {
    match command.trim() {
        "codex-acp" => Some("codex"),
        _ => None,
    }
}

/// Alternate bare command that can satisfy a built-in Codex default when the configured
/// command is not on `PATH` (official `codex` CLI <-> legacy `codex-acp` ACP adapter).
/// Explicit paths containing directory separators never fall back.
pub fn fallback_agent_command(command: &str) -> Option<&'static str> {
    match command.trim() {
        "codex" => Some("codex-acp"),
        "codex-acp" => Some("codex"),
        _ => None,
    }
}

/// Resolves the effective command for an agent in `env_map`: upgrades bare
/// legacy `codex-acp` to the native `codex` CLI when `codex` is on `PATH`,
/// otherwise keeps `command` when found, falling back to
/// [`fallback_agent_command`] when that resolves.
pub fn resolve_agent_command_in_env<'a>(
    command: &'a str,
    env_map: &BTreeMap<String, String>,
) -> std::borrow::Cow<'a, str> {
    resolve_agent_command_in_env_for_platform(command, env_map, cfg!(windows))
}

fn resolve_agent_command_in_env_for_platform<'a>(
    command: &'a str,
    env_map: &BTreeMap<String, String>,
    is_windows: bool,
) -> std::borrow::Cow<'a, str> {
    if let Some(preferred) = preferred_agent_command(command)
        && resolve_command_in_env_for_platform(preferred, env_map, is_windows).is_some()
    {
        return std::borrow::Cow::Borrowed(preferred);
    }
    if resolve_command_in_env_for_platform(command, env_map, is_windows).is_some() {
        return std::borrow::Cow::Borrowed(command);
    }
    if let Some(fallback) = fallback_agent_command(command)
        && resolve_command_in_env_for_platform(fallback, env_map, is_windows).is_some()
    {
        return std::borrow::Cow::Borrowed(fallback);
    }
    std::borrow::Cow::Borrowed(command)
}

/// Platform-parameterized command resolution so Windows `PATHEXT` rules can be unit-tested
/// on any host OS.
fn resolve_command_in_env_for_platform(
    command: &str,
    env_map: &BTreeMap<String, String>,
    is_windows: bool,
) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }

    let direct = Path::new(trimmed);
    if trimmed.contains('/') || trimmed.contains('\\') {
        return first_executable_candidate_for_platform(direct, env_map, is_windows);
    }

    let Some(path_val) = env_map.get("PATH") else {
        return None;
    };
    for dir in env::split_paths(path_val) {
        if let Some(found) =
            first_executable_candidate_for_platform(&dir.join(trimmed), env_map, is_windows)
        {
            return Some(found);
        }
    }
    None
}

fn is_allowed_windows_extension_no_dot(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("exe")
        || ext.eq_ignore_ascii_case("com")
        || ext.eq_ignore_ascii_case("cmd")
        || ext.eq_ignore_ascii_case("bat")
}

fn is_native_windows_extension(ext: &str) -> bool {
    ext.eq_ignore_ascii_case(".exe") || ext.eq_ignore_ascii_case(".com")
}

fn is_batch_windows_extension(ext: &str) -> bool {
    ext.eq_ignore_ascii_case(".cmd") || ext.eq_ignore_ascii_case(".bat")
}

fn ordered_windows_extensions(env_map: &BTreeMap<String, String>) -> Vec<&str> {
    let pathext_raw = match env_map
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATHEXT"))
        .map(|(_, val)| val.trim())
        .filter(|val| !val.is_empty())
    {
        Some(val) => val,
        None => ".COM;.EXE;.BAT;.CMD",
    };

    let mut native_exts: Vec<&str> = Vec::new();
    let mut batch_exts: Vec<&str> = Vec::new();
    for raw_ext in pathext_raw.split(';') {
        let ext = raw_ext.trim();
        if ext.is_empty() {
            continue;
        }
        if is_native_windows_extension(ext) {
            if !native_exts
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(ext))
            {
                native_exts.push(ext);
            }
        } else if is_batch_windows_extension(ext)
            && !batch_exts
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(ext))
        {
            batch_exts.push(ext);
        }
    }

    let mut ordered = Vec::with_capacity(native_exts.len() + batch_exts.len());
    ordered.extend(native_exts);
    ordered.extend(batch_exts);
    if ordered.is_empty() {
        ordered.extend([".EXE", ".COM", ".CMD", ".BAT"]);
    }
    ordered
}

/// Returns `candidate` when it is an executable file for the target platform.
///
/// On Windows, only directly spawnable extensions (`.EXE`, `.COM`, `.CMD`, `.BAT`) are
/// accepted, prioritizing native binaries (`.EXE`, `.COM`) ahead of batch shims (`.CMD`,
/// `.BAT`) and never falling back to extensionless Unix shell shims.
fn first_executable_candidate_for_platform(
    candidate: &Path,
    env_map: &BTreeMap<String, String>,
    is_windows: bool,
) -> Option<PathBuf> {
    if !is_windows {
        return is_executable_file(candidate).then(|| candidate.to_path_buf());
    }

    if candidate
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_allowed_windows_extension_no_dot)
    {
        return is_regular_file(candidate).then(|| candidate.to_path_buf());
    }

    for ext in ordered_windows_extensions(env_map) {
        let lower_ext = ext.to_ascii_lowercase();
        let mut with_lower = candidate.as_os_str().to_os_string();
        with_lower.push(&lower_ext);
        let with_lower_path = PathBuf::from(with_lower);
        if is_regular_file(&with_lower_path) {
            return Some(with_lower_path);
        }
        #[cfg(not(windows))]
        {
            if lower_ext != ext {
                let mut with_ext = candidate.as_os_str().to_os_string();
                with_ext.push(ext);
                let with_ext_path = PathBuf::from(with_ext);
                if is_regular_file(&with_ext_path) {
                    return Some(with_ext_path);
                }
            }
            let upper_ext = ext.to_ascii_uppercase();
            if upper_ext != ext && upper_ext != lower_ext {
                let mut with_upper = candidate.as_os_str().to_os_string();
                with_upper.push(&upper_ext);
                let with_upper_path = PathBuf::from(with_upper);
                if is_regular_file(&with_upper_path) {
                    return Some(with_upper_path);
                }
            }
        }
    }
    None
}

fn is_regular_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    metadata.is_file()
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

/// Builds a `tokio::process::Command` for an already-resolved executable path,
/// setting `CREATE_NO_WINDOW` on Windows to avoid spawning visible console windows.
pub fn tokio_command_for_program(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    hide_console_window(&mut cmd);
    cmd
}

/// Resolves `command` via `resolve_command_in_env` (falling back to the raw `command`
/// if not found so spawn error reporting stays accurate) and configures Windows
/// `CREATE_NO_WINDOW`.
pub fn resolved_tokio_command(command: &str, env_map: &BTreeMap<String, String>) -> Command {
    let program = match resolve_command_in_env(command, env_map) {
        Some(path) => path,
        None => PathBuf::from(command),
    };
    tokio_command_for_program(&program)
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
        if agent.enabled && agent.provider != ProviderKind::Subq {
            let effective = resolve_agent_command_in_env(&agent.command, env_map);
            if resolve_command_in_env(&effective, env_map).is_none() {
                return true;
            }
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
    // (and `/usr/bin/env` does not exist), so use it, with what changed in the registry since
    // launch (an agent installed or a variable removed while KingsCode runs).
    if cfg!(windows) {
        let current: BTreeMap<String, String> = env::vars().collect();
        #[cfg(windows)]
        let current = {
            let mut current = current;
            crate::windows_env::apply_registry_changes(&mut current);
            current
        };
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
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use super::{
        extract_sentinel_env, normalize_windows_env, parse_nul_env,
        resolve_agent_command_in_env_for_platform, resolve_command_in_env_for_platform,
        sanitize_env,
    };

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
    fn strips_a_parent_claude_code_sessions_vars_but_keeps_user_settings() {
        let mut input = std::collections::BTreeMap::new();
        input.insert("CLAUDECODE".to_string(), "1".to_string());
        for key in super::CLAUDE_SESSION_VARS {
            input.insert((*key).to_string(), "from-the-session".to_string());
        }
        input.insert("CLAUDE_CODE_USE_BEDROCK".to_string(), "1".to_string());
        input.insert(
            "CLAUDE_CODE_GIT_BASH_PATH".to_string(),
            "C:\\Git\\bin\\bash.exe".to_string(),
        );

        let sanitized = sanitize_env(input, std::path::Path::new("/Users/test/.kingscode/bin"));
        let leaked: Vec<&String> = sanitized
            .keys()
            .filter(|key| key.starts_with("CLAUDE"))
            .collect();
        assert_eq!(
            leaked,
            ["CLAUDE_CODE_GIT_BASH_PATH", "CLAUDE_CODE_USE_BEDROCK"]
        );
    }

    #[test]
    fn keeps_claude_vars_when_not_started_inside_claude_code() {
        let mut input = std::collections::BTreeMap::new();
        input.insert("CLAUDE_CODE_ENTRYPOINT".to_string(), "cli".to_string());

        let sanitized = sanitize_env(input, std::path::Path::new("/Users/test/.kingscode/bin"));
        assert_eq!(
            sanitized.get("CLAUDE_CODE_ENTRYPOINT").map(String::as_str),
            Some("cli")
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

    #[test]
    fn normalizes_windows_path_pathext_comspec_and_home() {
        let mut env_map = BTreeMap::new();
        env_map.insert("Path".to_string(), "C:\\Windows\\System32".to_string());
        env_map.insert("PathExt".to_string(), ".COM;.EXE;.BAT;.CMD".to_string());
        env_map.insert(
            "ComSpec".to_string(),
            "C:\\Windows\\System32\\cmd.exe".to_string(),
        );
        env_map.insert("USERPROFILE".to_string(), "C:\\Users\\alice".to_string());

        normalize_windows_env(&mut env_map);

        assert!(!env_map.contains_key("Path"));
        assert!(!env_map.contains_key("PathExt"));
        assert!(!env_map.contains_key("ComSpec"));
        assert_eq!(
            env_map.get("PATH").map(String::as_str),
            Some("C:\\Windows\\System32")
        );
        assert_eq!(
            env_map.get("PATHEXT").map(String::as_str),
            Some(".COM;.EXE;.BAT;.CMD")
        );
        assert_eq!(
            env_map.get("COMSPEC").map(String::as_str),
            Some("C:\\Windows\\System32\\cmd.exe")
        );
        assert_eq!(
            env_map.get("HOME").map(String::as_str),
            Some("C:\\Users\\alice")
        );
    }

    #[test]
    fn windows_resolution_ignores_extensionless_shim_and_prefers_cmd() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path();
        if let Err(err) = fs::write(bin_dir.join("opencode"), "#!/bin/sh\n") {
            panic!("failed to write extensionless shim: {err}");
        }
        if let Err(err) = fs::write(bin_dir.join("opencode.cmd"), "@echo off\r\n") {
            panic!("failed to write .cmd shim: {err}");
        }

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());

        let resolved = resolve_command_in_env_for_platform("opencode", &env_map, true);
        assert_eq!(resolved, Some(bin_dir.join("opencode.cmd")));
    }

    #[test]
    fn windows_resolution_prefers_native_exe_before_cmd_even_if_cmd_first_in_pathext() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path();
        if let Err(err) = fs::write(bin_dir.join("tool"), "#!/bin/sh\n") {
            panic!("failed to write extensionless shim: {err}");
        }
        if let Err(err) = fs::write(bin_dir.join("tool.cmd"), "@echo off\r\n") {
            panic!("failed to write .cmd shim: {err}");
        }
        if let Err(err) = fs::write(bin_dir.join("tool.exe"), "MZ") {
            panic!("failed to write .exe binary: {err}");
        }

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());
        env_map.insert("PathExt".to_string(), ".cmd;.exe".to_string());

        let resolved = resolve_command_in_env_for_platform("tool", &env_map, true);
        assert_eq!(resolved, Some(bin_dir.join("tool.exe")));
    }

    #[test]
    fn windows_resolution_ignores_script_extensions_and_falls_back_when_none_spawnable() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path();
        if let Err(err) = fs::write(bin_dir.join("onlyscript.ps1"), "Write-Host hi\n") {
            panic!("failed to write .ps1: {err}");
        }
        if let Err(err) = fs::write(bin_dir.join("onlyscript.vbs"), "WScript.Echo 1\n") {
            panic!("failed to write .vbs: {err}");
        }
        if let Err(err) = fs::write(bin_dir.join("onlyextensionless"), "#!/bin/sh\n") {
            panic!("failed to write extensionless file: {err}");
        }
        if let Err(err) = fs::write(bin_dir.join("fallback.bat"), "@echo off\r\n") {
            panic!("failed to write .bat: {err}");
        }

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());
        env_map.insert("PATHEXT".to_string(), ".VBS;.JS;.PS1".to_string());

        assert_eq!(
            resolve_command_in_env_for_platform("onlyscript", &env_map, true),
            None
        );
        assert_eq!(
            resolve_command_in_env_for_platform("onlyextensionless", &env_map, true),
            None
        );
        assert_eq!(
            resolve_command_in_env_for_platform("fallback", &env_map, true),
            Some(bin_dir.join("fallback.bat"))
        );
    }

    #[test]
    fn windows_resolution_supports_explicit_extension_and_direct_paths() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let bin_dir = temp.path();
        let direct_exe = bin_dir.join("claude.exe");
        let direct_extensionless = bin_dir.join("claude");
        if let Err(err) = fs::write(&direct_exe, "MZ") {
            panic!("failed to write claude.exe: {err}");
        }
        if let Err(err) = fs::write(&direct_extensionless, "#!/bin/sh\n") {
            panic!("failed to write extensionless claude: {err}");
        }

        let mut env_map = BTreeMap::new();
        env_map.insert("PATH".to_string(), bin_dir.to_string_lossy().into_owned());

        // Direct path with explicit extension resolves.
        let direct_exe_str = direct_exe.to_string_lossy().into_owned();
        assert_eq!(
            resolve_command_in_env_for_platform(&direct_exe_str, &env_map, true),
            Some(direct_exe.clone())
        );
        // Direct path without extension resolves to .exe, never the extensionless file.
        let direct_no_ext_str = direct_extensionless.to_string_lossy().into_owned();
        assert_eq!(
            resolve_command_in_env_for_platform(&direct_no_ext_str, &env_map, true),
            Some(direct_exe)
        );
        // Command with explicit .ps1 is rejected on Windows.
        if let Err(err) = fs::write(bin_dir.join("helper.ps1"), "echo hi\n") {
            panic!("failed to write helper.ps1: {err}");
        }
        assert_eq!(
            resolve_command_in_env_for_platform("helper.ps1", &env_map, true),
            None
        );
    }

    #[test]
    fn codex_default_commands_fall_back_between_codex_and_codex_acp() {
        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let only_codex_dir = temp.path().join("only-codex");
        let only_acp_dir = temp.path().join("only-acp");
        let both_dir = temp.path().join("both");
        for dir in [&only_codex_dir, &only_acp_dir, &both_dir] {
            if let Err(err) = fs::create_dir_all(dir) {
                panic!("failed to create dir: {err}");
            }
        }
        for file in [
            only_codex_dir.join("codex.exe"),
            only_acp_dir.join("codex-acp.cmd"),
            both_dir.join("codex.exe"),
            both_dir.join("codex-acp.cmd"),
        ] {
            if let Err(err) = fs::write(&file, "stub") {
                panic!("failed to write stub {}: {err}", file.display());
            }
        }

        let env_for = |dir: &Path| {
            let mut map = BTreeMap::new();
            map.insert("PATH".to_string(), dir.to_string_lossy().into_owned());
            map
        };

        // Saved legacy `codex-acp` config falls back to `codex` when only `codex` is installed.
        let only_codex_env = env_for(&only_codex_dir);
        assert_eq!(
            resolve_agent_command_in_env_for_platform("codex-acp", &only_codex_env, true),
            "codex"
        );
        assert_eq!(
            resolve_agent_command_in_env_for_platform("codex", &only_codex_env, true),
            "codex"
        );

        // Default `codex` config falls back to `codex-acp` when only `codex-acp` is installed.
        let only_acp_env = env_for(&only_acp_dir);
        assert_eq!(
            resolve_agent_command_in_env_for_platform("codex", &only_acp_env, true),
            "codex-acp"
        );
        assert_eq!(
            resolve_agent_command_in_env_for_platform("codex-acp", &only_acp_env, true),
            "codex-acp"
        );

        // When both exist, bare legacy `codex-acp` upgrades to the native `codex` CLI so
        // saved/managed accounts do not stay pinned to an older embedded Codex version.
        let both_env = env_for(&both_dir);
        assert_eq!(
            resolve_agent_command_in_env_for_platform("codex", &both_env, true),
            "codex"
        );
        assert_eq!(
            resolve_agent_command_in_env_for_platform("codex-acp", &both_env, true),
            "codex"
        );

        // Explicit paths never upgrade or fall back to another binary.
        let explicit_acp = both_dir.join("codex-acp.cmd");
        let explicit_acp_str = explicit_acp.to_string_lossy();
        assert_eq!(
            resolve_agent_command_in_env_for_platform(&explicit_acp_str, &both_env, true),
            explicit_acp_str.as_ref()
        );
        assert_eq!(
            resolve_agent_command_in_env_for_platform(
                "C:\\custom\\codex-acp.exe",
                &only_codex_env,
                true
            ),
            "C:\\custom\\codex-acp.exe"
        );
        assert_eq!(
            resolve_agent_command_in_env_for_platform("/custom/bin/codex", &only_acp_env, true),
            "/custom/bin/codex"
        );
    }
}
