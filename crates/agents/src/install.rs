//! Installs the built-in ACP agents into KingsCode's data directory, so users never
//! install an adapter by hand. An install downloads what the ACP registry lists for
//! this platform, checks it, and writes a launcher into `<data_dir>/bin`, which the
//! env resolver puts on every agent's `PATH` after the user's own directories (so a
//! copy the user installed themselves still wins).
//!
//! Layout: `<data_dir>/agents/<command>/<version>/` holds the files,
//! `<data_dir>/agents/<command>/install.json` records the finished install, and
//! `<data_dir>/bin/<command>` is the launcher. Node packages (codex-acp) run on the
//! user's Node when it is 22 or newer, otherwise on a pinned Node download kept in
//! `<data_dir>/runtime`.
//!
//! Downloads and unpacking use the system's `curl`, `shasum`, `unzip` and `tar`,
//! which ship with macOS.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kingscode_env::EnvResolver;
use kingscode_env::shell::resolve_command_in_env;
use kingscode_protocol::{AcpAgentConfig, AgentInstall, AgentInstallPhase, AgentRegistryAgent};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::watch;
use tracing::warn;
use uuid::Uuid;

use crate::AgentError;
use crate::probe::ProbeCache;
use crate::process::truncate_to_tail;

const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const REGISTRY_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// First line after the shebang of every launcher, so removal never deletes a user's file.
const LAUNCHER_MARKER: &str = "# Installed by KingsCode.";
const MANIFEST_FILE: &str = "install.json";
const MIN_SYSTEM_NODE_MAJOR: u32 = 22;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const ERROR_TAIL_BYTES: usize = 2 * 1024;
const CANCEL_TIMEOUT: Duration = Duration::from_secs(4);
/// How long a fetched registry is reused (for searches and latest versions) before
/// asking for it again.
const REGISTRY_TTL: Duration = Duration::from_secs(60 * 60);
/// Bounds a registry lookup, which nobody can cancel the way an install can be.
const LATEST_LOOKUP_TIMEOUT: Duration = Duration::from_secs(60);

/// Node used for npm-distributed agents when the user has no Node 22+. Checksums are from
/// <https://nodejs.org/dist/v26.13.1/SHASUMS256.txt>.
const PINNED_NODE_VERSION: &str = "v26.13.1";
/// `(registry platform, Node platform, sha256 of node-<version>-<platform>.tar.gz)`.
const PINNED_NODE_BUILDS: [(&str, &str, &str); 2] = [
    (
        "darwin-aarch64",
        "darwin-arm64",
        "aec2514ea1ceb2ba52455e9ec65986f6749a06dd759e5db2a72e6889668c9735",
    ),
    (
        "darwin-x86_64",
        "darwin-x64",
        "82bb96078a24ca50b9c9a38f2379e6be6d87171fcd400fc14c8934b3bce96e2f",
    ),
];

/// An agent KingsCode can install, keyed by the command its saved config runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstallSpec {
    /// The bare command in the agent's config, which is also the launcher's file name.
    pub(crate) command: String,
    pub(crate) registry_id: String,
    /// Arguments the saved config passes (such as `acp`). When they start with the
    /// registry's own arguments the launcher passes everything through; otherwise it drops
    /// them, because the installed program takes the registry's arguments instead.
    configured_args: Vec<String>,
}

/// A built-in driver's install: the command its default config runs and its registry id.
struct BuiltinInstall {
    command: &'static str,
    registry_id: &'static str,
    configured_args: &'static [&'static str],
}

/// Keep in sync with `AppSettings::default` in `crates/protocol` and `DRIVER_ACP_AGENTS` in
/// `apps/web/src/client/kingsCodeAdapter.ts`.
const BUILTIN_INSTALLS: [BuiltinInstall; 9] = [
    BuiltinInstall {
        command: "claude-agent-acp",
        registry_id: "claude-acp",
        configured_args: &[],
    },
    BuiltinInstall {
        command: "codex-acp",
        registry_id: "codex-acp",
        configured_args: &[],
    },
    BuiltinInstall {
        command: "opencode",
        registry_id: "opencode",
        configured_args: &["acp"],
    },
    BuiltinInstall {
        command: "agy",
        registry_id: "antigravity-acp",
        configured_args: &["acp"],
    },
    BuiltinInstall {
        command: "cursor-agent",
        registry_id: "cursor",
        configured_args: &["acp"],
    },
    BuiltinInstall {
        command: "grok",
        registry_id: "grok-build",
        configured_args: &["agent", "stdio"],
    },
    BuiltinInstall {
        command: "kiro-cli",
        registry_id: "kiro",
        configured_args: &["acp", "--agent-engine=v3", "--auth-method=cli"],
    },
    BuiltinInstall {
        command: "muse",
        registry_id: "muse-code",
        configured_args: &["acp"],
    },
    BuiltinInstall {
        command: "pi-acp",
        registry_id: "pi-acp",
        configured_args: &[],
    },
];

/// Commands of agents added from the ACP registry: `kingscode-acp-<registry id>`. The prefix
/// keeps the launcher from shadowing, or being shadowed by, an unrelated program of the
/// registry id's name on the user's `PATH`.
pub const REGISTRY_COMMAND_PREFIX: &str = "kingscode-acp-";

/// Registry ids are short lowercase names that are safe as file names.
pub(crate) fn is_registry_agent_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && id.chars().all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-')
        })
}

/// The install KingsCode offers for `agent`, if any: a built-in driver's bare command, or a
/// registry agent's `kingscode-acp-<id>` command. A custom path never reaches the launcher.
pub(crate) fn install_spec_for(agent: &AcpAgentConfig) -> Option<InstallSpec> {
    let command = agent.command.trim();
    // Default Codex uses the native `codex` CLI when present; when neither `codex` nor
    // `codex-acp` is installed, KingsCode's managed install fetches the `codex-acp` adapter
    // which `resolve_agent_command_in_env` then falls back to.
    let lookup = if command == "codex" {
        "codex-acp"
    } else {
        command
    };
    if let Some(builtin) = BUILTIN_INSTALLS
        .iter()
        .find(|builtin| builtin.command == lookup)
    {
        return Some(InstallSpec {
            command: builtin.command.to_string(),
            registry_id: builtin.registry_id.to_string(),
            configured_args: builtin
                .configured_args
                .iter()
                .map(|arg| (*arg).to_string())
                .collect(),
        });
    }
    match command.strip_prefix(REGISTRY_COMMAND_PREFIX) {
        Some(registry_id) if is_registry_agent_id(registry_id) => Some(InstallSpec {
            command: command.to_string(),
            registry_id: registry_id.to_string(),
            configured_args: Vec::new(),
        }),
        _ => None,
    }
}

/// The ACP registry's name for this machine's platform.
fn registry_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-aarch64"),
        ("macos", "x86_64") => Some("darwin-x86_64"),
        ("linux", "aarch64") => Some("linux-aarch64"),
        ("linux", "x86_64") => Some("linux-x86_64"),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Distribution {
    Binary {
        archive_url: String,
        /// `None` when the registry publishes no checksum; the https download is then
        /// trusted as the registry lists it.
        sha256: Option<String>,
        /// Path of the program inside the archive, already checked to stay inside it.
        cmd: PathBuf,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
    Npm {
        package: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
    /// A Python package run with the user's `uvx`.
    Uvx {
        package: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
}

impl Distribution {
    /// The registry's name for this kind of distribution.
    fn kind(&self) -> &'static str {
        match self {
            Self::Binary { .. } => "binary",
            Self::Npm { .. } => "npx",
            Self::Uvx { .. } => "uvx",
        }
    }

    /// `sha256` when the download is checked against a published checksum, else `registry`.
    fn integrity(&self) -> &'static str {
        match self {
            Self::Binary { sha256: None, .. } => "registry",
            _ => "sha256",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct RegistryRelease {
    version: String,
    distribution: Distribution,
}

fn string_list(value: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err("arguments are not a list".to_string());
    };
    let mut strings = Vec::with_capacity(items.len());
    for item in items {
        match item.as_str() {
            Some(text) => strings.push(text.to_string()),
            None => return Err("an argument is not text".to_string()),
        }
    }
    Ok(strings)
}

/// Accepts a relative path that stays inside its base directory.
fn safe_relative_path(raw: &str) -> Option<PathBuf> {
    let path = Path::new(raw.trim());
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// A version is used as a directory name, so it is limited to plain characters.
fn is_safe_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 64
        && !version.starts_with('.')
        && version
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '+'))
}

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// An npm package spec such as `@scope/name@1.2.3`; never something npm reads as a flag.
fn is_safe_npm_spec(spec: &str) -> bool {
    !spec.is_empty()
        && spec.len() <= 214
        && !spec.starts_with('-')
        && spec.chars().all(|ch| {
            ch.is_ascii_lowercase()
                || ch.is_ascii_digit()
                || matches!(ch, '@' | '/' | '.' | '-' | '_' | '~' | '^' | '+')
        })
}

/// A Python requirement such as `fast-agent-acp==0.10.66`; never something uvx reads as a flag.
fn is_safe_python_spec(spec: &str) -> bool {
    !spec.is_empty()
        && spec.len() <= 214
        && !spec.starts_with('-')
        && spec.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '.' | '-' | '_' | '=' | '<' | '>' | '~' | '!' | '[' | ']' | ','
                )
        })
}

fn is_safe_env_key(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with(|ch: char| ch.is_ascii_digit())
        && key
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
}

/// Reads a distribution's `env` object, refusing names a shell could misread.
fn env_entries(value: Option<&Value>) -> Result<Vec<(String, String)>, String> {
    let mut env = Vec::new();
    if let Some(entries) = value.and_then(Value::as_object) {
        for (key, value) in entries {
            match value.as_str() {
                Some(value) if is_safe_env_key(key) => env.push((key.clone(), value.to_string())),
                _ => return Err("sets an unsafe environment variable".to_string()),
            }
        }
    }
    Ok(env)
}

/// The registry entry for `registry_id`, if the registry lists it.
fn find_registry_agent<'a>(registry: &'a Value, registry_id: &str) -> Result<&'a Value, String> {
    let Some(agents) = registry.get("agents").and_then(Value::as_array) else {
        return Err("The agent registry has no agent list.".to_string());
    };
    match agents
        .iter()
        .find(|agent| agent.get("id").and_then(Value::as_str) == Some(registry_id))
    {
        Some(agent) => Ok(agent),
        None => Err(format!("The agent registry does not list '{registry_id}'.")),
    }
}

/// Reads one agent's release for `platform` from the registry JSON, checking every field
/// that later reaches a path, URL, or command line.
fn parse_registry_release(
    registry: &Value,
    registry_id: &str,
    platform: &str,
) -> Result<RegistryRelease, String> {
    let agent = match find_registry_agent(registry, registry_id) {
        Ok(agent) => agent,
        Err(message) => return Err(message),
    };
    parse_agent_release(agent, registry_id, platform)
}

/// [`parse_registry_release`] for an entry already found.
fn parse_agent_release(
    agent: &Value,
    registry_id: &str,
    platform: &str,
) -> Result<RegistryRelease, String> {
    let version = match agent.get("version").and_then(Value::as_str) {
        Some(version) if is_safe_version(version) => version.to_string(),
        _ => {
            return Err(format!(
                "The registry lists no usable version of '{registry_id}'."
            ));
        }
    };
    let invalid = |detail: &str| format!("The registry entry for '{registry_id}' {detail}.");

    if let Some(build) = agent.pointer(&format!("/distribution/binary/{platform}")) {
        let archive_url = match build.get("archive").and_then(Value::as_str) {
            Some(url) if url.starts_with("https://") => url.to_string(),
            _ => return Err(invalid("has no https download")),
        };
        let sha256 = match build.get("sha256") {
            None | Some(Value::Null) => None,
            Some(hash) => match hash.as_str() {
                Some(hash) if is_sha256_hex(hash) => Some(hash.to_ascii_lowercase()),
                _ => return Err(invalid("has an unreadable SHA-256 checksum")),
            },
        };
        let cmd = match build
            .get("cmd")
            .and_then(Value::as_str)
            .and_then(safe_relative_path)
        {
            Some(cmd) => cmd,
            None => return Err(invalid("names an unsafe program path")),
        };
        let args = match string_list(build.get("args")) {
            Ok(args) => args,
            Err(detail) => return Err(invalid(&detail)),
        };
        let env = match env_entries(build.get("env")) {
            Ok(env) => env,
            Err(detail) => return Err(invalid(&detail)),
        };
        return Ok(RegistryRelease {
            version,
            distribution: Distribution::Binary {
                archive_url,
                sha256,
                cmd,
                args,
                env,
            },
        });
    }

    if let Some(npx) = agent.pointer("/distribution/npx") {
        let package = match npx.get("package").and_then(Value::as_str) {
            Some(package) if is_safe_npm_spec(package) => package.to_string(),
            _ => return Err(invalid("names an unsafe npm package")),
        };
        let args = match string_list(npx.get("args")) {
            Ok(args) => args,
            Err(detail) => return Err(invalid(&detail)),
        };
        let env = match env_entries(npx.get("env")) {
            Ok(env) => env,
            Err(detail) => return Err(invalid(&detail)),
        };
        return Ok(RegistryRelease {
            version,
            distribution: Distribution::Npm { package, args, env },
        });
    }

    if let Some(uvx) = agent.pointer("/distribution/uvx") {
        let package = match uvx.get("package").and_then(Value::as_str) {
            Some(package) if is_safe_python_spec(package) => package.to_string(),
            _ => return Err(invalid("names an unsafe Python package")),
        };
        let args = match string_list(uvx.get("args")) {
            Ok(args) => args,
            Err(detail) => return Err(invalid(&detail)),
        };
        let env = match env_entries(uvx.get("env")) {
            Ok(env) => env,
            Err(detail) => return Err(invalid(&detail)),
        };
        return Ok(RegistryRelease {
            version,
            distribution: Distribution::Uvx { package, args, env },
        });
    }

    Err(format!(
        "'{registry_id}' has no download for this computer ({platform})."
    ))
}

/// The package name in an npm spec: `@scope/name@1.0` → `@scope/name`.
fn npm_package_name(spec: &str) -> &str {
    // A scoped name starts with `@`, so the version separator is the next `@`.
    let search_from = usize::from(spec.starts_with('@'));
    let version_at = spec
        .get(search_from..)
        .and_then(|rest| rest.find('@'))
        .map(|index| index + search_from);
    match version_at.and_then(|index| spec.get(..index)) {
        Some(name) => name,
        None => spec,
    }
}

/// Parses the major version from `node --version` output such as `v24.1.0`.
fn parse_node_major(output: &str) -> Option<u32> {
    let trimmed = output.trim();
    let digits = match trimmed.strip_prefix('v') {
        Some(rest) => rest,
        None => trimmed,
    };
    match digits.split('.').next() {
        Some(major) => major.parse().ok(),
        None => None,
    }
}

/// Quotes `text` for a POSIX shell.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The launcher script: drops the configured arguments when the registry runs
/// something else, sets the registry's environment, then runs the installed
/// program with `fixed_args` (such as an npm entry script) and the registry's arguments.
fn launcher_script(
    spec: &InstallSpec,
    program: &Path,
    fixed_args: &[String],
    registry_args: &[String],
    env: &[(String, String)],
) -> String {
    let mut script = format!("#!/bin/sh\n{LAUNCHER_MARKER} Reinstall from Settings → Providers.\n");
    // When the saved config already starts with the arguments the registry expects (such
    // as `opencode acp`, or `kiro-cli acp --agent-engine=v3`), pass caller arguments
    // straight through so subcommands like `opencode auth login` and `opencode --version`
    // also work.
    let is_passthrough = spec.configured_args.starts_with(registry_args);
    if !is_passthrough {
        for arg in &spec.configured_args {
            script.push_str(&format!(
                "if [ \"$1\" = {} ]; then shift; fi\n",
                shell_quote(arg)
            ));
        }
    }
    for (key, value) in env {
        script.push_str(&format!("export {key}={}\n", shell_quote(value)));
    }
    script.push_str("exec ");
    script.push_str(&shell_quote(&program.to_string_lossy()));
    let registry_part: &[String] = if is_passthrough { &[] } else { registry_args };
    for arg in fixed_args.iter().chain(registry_part) {
        script.push(' ');
        script.push_str(&shell_quote(arg));
    }
    script.push_str(" \"$@\"\n");
    script
}

/// Why an install step stopped.
enum StepError {
    Cancelled,
    Failed(String),
}

impl From<String> for StepError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

fn io_failure(action: &str, err: &std::io::Error) -> StepError {
    StepError::Failed(format!("Could not {action}: {err}"))
}

/// Resolves once `cancel` turns true, and never if its sender is gone.
async fn wait_for_cancel(cancel: &mut watch::Receiver<bool>) {
    if cancel.wait_for(|is_cancelled| *is_cancelled).await.is_err() {
        std::future::pending::<()>().await;
    }
}

fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid
        && let Ok(raw) = i32::try_from(pid)
    {
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(raw),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
    #[cfg(windows)]
    if let Some(pid) = pid {
        crate::process::spawn_kill_windows_process_tree(pid);
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;
}

/// Everything an install needs from the daemon.
struct InstallContext {
    data_dir: PathBuf,
    env: BTreeMap<String, String>,
    state: Arc<Mutex<AgentInstall>>,
    cancel: watch::Receiver<bool>,
}

impl InstallContext {
    fn agents_dir(&self) -> PathBuf {
        self.data_dir.join("agents")
    }

    fn set_phase(&self, phase: AgentInstallPhase, message: Option<String>) {
        let mut state = self.state.lock();
        state.phase = phase;
        state.message = message;
        if phase == AgentInstallPhase::Downloading {
            state.downloaded_bytes = 0;
            state.total_bytes = None;
        }
    }

    /// A command for a system tool, found on the login `PATH` or in `/usr/bin`.
    fn tool(&self, name: &str) -> Command {
        let program = match resolve_command_in_env(name, &self.env) {
            Some(path) => path,
            None => PathBuf::from("/usr/bin").join(name),
        };
        let mut command = Command::new(program);
        command.env_clear().envs(&self.env);
        command
    }

    /// Runs `command` to completion, killing its process group on cancel. While it runs,
    /// `progress_file`'s size is reported as the downloaded byte count.
    async fn run(
        &mut self,
        mut command: Command,
        what: &str,
        progress_file: Option<&Path>,
    ) -> Result<std::process::Output, StepError> {
        kingscode_env::shell::hide_console_window(&mut command);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let child = match command.spawn() {
            Ok(child) => child,
            Err(err) => return Err(StepError::Failed(format!("Could not start {what}: {err}"))),
        };
        let pid = child.id();
        let output = child.wait_with_output();
        tokio::pin!(output);
        let mut ticker = tokio::time::interval(PROGRESS_INTERVAL);
        loop {
            tokio::select! {
                result = &mut output => {
                    let output = match result {
                        Ok(output) => output,
                        Err(err) => return Err(StepError::Failed(format!("{what} failed: {err}"))),
                    };
                    if output.status.success() {
                        return Ok(output);
                    }
                    let mut detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    truncate_to_tail(&mut detail, ERROR_TAIL_BYTES);
                    return Err(StepError::Failed(if detail.is_empty() {
                        format!("{what} failed with {}", output.status)
                    } else {
                        format!("{what} failed: {detail}")
                    }));
                }
                () = wait_for_cancel(&mut self.cancel) => {
                    kill_group(pid);
                    return Err(StepError::Cancelled);
                }
                _ = ticker.tick() => {
                    if let Some(file) = progress_file
                        && let Ok(metadata) = tokio::fs::metadata(file).await
                    {
                        self.state.lock().downloaded_bytes = metadata.len();
                    }
                }
            }
        }
    }

    async fn download(&mut self, url: &str, destination: &Path) -> Result<(), StepError> {
        let mut command = self.tool("curl");
        command
            .args([
                "--fail",
                "--location",
                "--silent",
                "--show-error",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--connect-timeout",
                "30",
                "--retry",
                "2",
                "--output",
            ])
            .arg(destination)
            .arg(url);
        match self.run(command, "The download", Some(destination)).await {
            Ok(_) => Ok(()),
            Err(err) => Err(err),
        }
    }

    async fn verify_sha256(&mut self, file: &Path, expected: &str) -> Result<(), StepError> {
        self.set_phase(AgentInstallPhase::Verifying, None);
        let command = if resolve_command_in_env("shasum", &self.env).is_none()
            && resolve_command_in_env("sha256sum", &self.env).is_some()
        {
            let mut cmd = self.tool("sha256sum");
            cmd.arg(file);
            cmd
        } else {
            let mut cmd = self.tool("shasum");
            cmd.args(["-a", "256"]).arg(file);
            cmd
        };
        let output = match self.run(command, "Checking the download", None).await {
            Ok(output) => output,
            Err(err) => return Err(err),
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let is_match = stdout
            .split_whitespace()
            .next()
            .is_some_and(|actual| actual.eq_ignore_ascii_case(expected));
        if is_match {
            Ok(())
        } else {
            Err(StepError::Failed(
                "The download did not match its published checksum, so it was discarded."
                    .to_string(),
            ))
        }
    }

    async fn extract(&mut self, archive: &Path, url: &str, into: &Path) -> Result<(), StepError> {
        self.set_phase(AgentInstallPhase::Extracting, None);
        if let Err(err) = tokio::fs::create_dir_all(into).await {
            return Err(io_failure("create the install folder", &err));
        }
        let lower_url = url.to_ascii_lowercase();
        let path_part = match lower_url.split(['?', '#']).next() {
            Some(path_part) => path_part,
            None => "",
        };
        let command = if path_part.ends_with(".zip") {
            let mut command = self.tool("unzip");
            command.args(["-q", "-o"]).arg(archive).arg("-d").arg(into);
            command
        } else if [".tar.gz", ".tgz", ".tar.xz", ".tar.bz2", ".tar"]
            .iter()
            .any(|suffix| path_part.ends_with(suffix))
        {
            // bsdtar and GNU tar refuse `..` and absolute member paths by default.
            let mut command = self.tool("tar");
            command.arg("-xf").arg(archive).arg("-C").arg(into);
            command
        } else {
            return Err(StepError::Failed(
                "The download is not a zip or tar archive.".to_string(),
            ));
        };
        match self.run(command, "Unpacking the download", None).await {
            Ok(_) => Ok(()),
            Err(err) => Err(err),
        }
    }

    /// Downloads the ACP registry into `staging`, which must exist, and parses it.
    async fn fetch_registry(&mut self, staging: &Path) -> Result<Value, StepError> {
        let registry_file = staging.join("registry.json");
        if let Err(err) = self.download(REGISTRY_URL, &registry_file).await {
            return Err(err);
        }
        let registry = match tokio::fs::metadata(&registry_file).await {
            Ok(metadata) if metadata.len() <= REGISTRY_MAX_BYTES => {
                match tokio::fs::read(&registry_file).await {
                    Ok(bytes) => serde_json::from_slice::<Value>(&bytes).ok(),
                    Err(_) => None,
                }
            }
            _ => None,
        };
        match registry {
            Some(registry) => Ok(registry),
            None => Err(StepError::Failed(
                "The agent registry could not be read.".to_string(),
            )),
        }
    }

    /// Node 22+ from the user's login `PATH`, or else the pinned Node, downloading it once.
    /// Returns the `node` binary and the directory holding its `npm`.
    async fn node_runtime(&mut self) -> Result<(PathBuf, PathBuf), StepError> {
        if let Some(node) = resolve_command_in_env("node", &self.env)
            && let Some(bin_dir) = node.parent().map(Path::to_path_buf)
            && bin_dir.join("npm").is_file()
        {
            let mut command = Command::new(&node);
            command.env_clear().envs(&self.env).arg("--version");
            if let Ok(output) = self.run(command, "Node", None).await
                && parse_node_major(&String::from_utf8_lossy(&output.stdout))
                    .is_some_and(|major| major >= MIN_SYSTEM_NODE_MAJOR)
            {
                return Ok((node, bin_dir));
            }
        }

        let Some(platform) = registry_platform() else {
            return Err(StepError::Failed(
                "KingsCode can't download Node for this computer.".to_string(),
            ));
        };
        let Some((_, node_platform, sha256)) = PINNED_NODE_BUILDS
            .iter()
            .find(|(registry, _, _)| *registry == platform)
        else {
            return Err(StepError::Failed(
                "KingsCode can't download Node for this computer.".to_string(),
            ));
        };
        let runtime_dir = self.data_dir.join("runtime");
        let folder = format!("node-{PINNED_NODE_VERSION}-{node_platform}");
        let bin_dir = runtime_dir.join(&folder).join("bin");
        let node = bin_dir.join("node");
        if node.is_file() {
            return Ok((node, bin_dir));
        }

        let staging = runtime_dir.join(format!(".staging-{}", Uuid::new_v4()));
        let result = async {
            if let Err(err) = tokio::fs::create_dir_all(&staging).await {
                return Err(io_failure("create the Node folder", &err));
            }
            let url = format!("https://nodejs.org/dist/{PINNED_NODE_VERSION}/{folder}.tar.gz");
            let archive = staging.join("node.tar.gz");
            self.set_phase(
                AgentInstallPhase::Downloading,
                Some(format!("Downloading Node {PINNED_NODE_VERSION}.")),
            );
            if let Err(err) = self.download(&url, &archive).await {
                return Err(err);
            }
            if let Err(err) = self.verify_sha256(&archive, sha256).await {
                return Err(err);
            }
            let unpacked = staging.join("unpacked");
            if let Err(err) = self.extract(&archive, &url, &unpacked).await {
                return Err(err);
            }
            let final_dir = runtime_dir.join(&folder);
            let _ = tokio::fs::remove_dir_all(&final_dir).await;
            if let Err(err) = tokio::fs::rename(unpacked.join(&folder), &final_dir).await {
                return Err(io_failure("move Node into place", &err));
            }
            Ok(())
        }
        .await;
        let _ = tokio::fs::remove_dir_all(&staging).await;
        match result {
            Ok(()) if node.is_file() => Ok((node, bin_dir)),
            Ok(()) => Err(StepError::Failed(
                "The Node download did not contain node.".to_string(),
            )),
            Err(err) => Err(err),
        }
    }
}

/// Makes `path` executable by everyone and writable only by its owner.
async fn make_executable(path: &Path) -> Result<(), StepError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) =
            tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).await
        {
            return Err(io_failure("mark the agent as executable", &err));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Checks that `relative` exists as a file inside `base`, following symlinks.
fn file_inside(base: &Path, relative: &Path) -> Result<PathBuf, StepError> {
    let joined = base.join(relative);
    let (Ok(canonical_base), Ok(canonical_file)) = (base.canonicalize(), joined.canonicalize())
    else {
        return Err(StepError::Failed(format!(
            "The install is missing {}.",
            relative.display()
        )));
    };
    if canonical_file.starts_with(&canonical_base) && canonical_file.is_file() {
        Ok(joined)
    } else {
        Err(StepError::Failed(format!(
            "The install's {} is not a file inside it.",
            relative.display()
        )))
    }
}

/// The file a package's `bin` field runs for `command`.
fn npm_bin_entry(package_json: &Value, command: &str) -> Option<PathBuf> {
    let raw = match package_json.get("bin") {
        Some(Value::String(path)) => Some(path.as_str()),
        Some(Value::Object(entries)) => match entries.get(command).and_then(Value::as_str) {
            Some(path) => Some(path),
            None if entries.len() == 1 => entries.values().next().and_then(Value::as_str),
            None => None,
        },
        _ => None,
    };
    match raw {
        Some(raw) => safe_relative_path(raw),
        None => None,
    }
}

/// The program a launcher runs, before the files move to their version folder.
enum LaunchProgram {
    /// A program inside the unpacked files, relative to them.
    InFiles(PathBuf),
    /// `node` running an entry script inside the files (relative to them).
    NodeEntry { node: PathBuf, entry: PathBuf },
    /// The user's `uvx` running a Python package.
    Uvx { uvx: PathBuf, package: String },
}

/// What the launcher runs.
struct Launch {
    program: LaunchProgram,
    registry_args: Vec<String>,
    env: Vec<(String, String)>,
}

impl Launch {
    /// The program and fixed arguments once the files live in `version_dir`.
    fn resolve(&self, version_dir: &Path) -> (PathBuf, Vec<String>) {
        match &self.program {
            LaunchProgram::InFiles(program) => (version_dir.join(program), Vec::new()),
            LaunchProgram::NodeEntry { node, entry } => (
                node.clone(),
                vec![version_dir.join(entry).to_string_lossy().into_owned()],
            ),
            LaunchProgram::Uvx { uvx, package } => (uvx.clone(), vec![package.clone()]),
        }
    }
}

/// True when `url`'s path names a zip or tar archive rather than the program itself.
fn is_archive_url(url: &str) -> bool {
    let lower_url = url.to_ascii_lowercase();
    let path_part = match lower_url.split(['?', '#']).next() {
        Some(path_part) => path_part,
        None => "",
    };
    [".zip", ".tar.gz", ".tgz", ".tar.xz", ".tar.bz2", ".tar"]
        .iter()
        .any(|suffix| path_part.ends_with(suffix))
}

/// Downloads and unpacks one release into `files_dir`, returning its launch with paths
/// relative to `files_dir` resolved later by the caller.
async fn install_release(
    ctx: &mut InstallContext,
    spec: &InstallSpec,
    release: &RegistryRelease,
    staging: &Path,
    files_dir: &Path,
) -> Result<Launch, StepError> {
    match &release.distribution {
        Distribution::Binary {
            archive_url,
            sha256,
            cmd,
            args,
            env,
        } => {
            ctx.set_phase(AgentInstallPhase::Downloading, None);
            let archive = staging.join("download");
            if let Err(err) = ctx.download(archive_url, &archive).await {
                return Err(err);
            }
            if let Some(sha256) = sha256
                && let Err(err) = ctx.verify_sha256(&archive, sha256).await
            {
                return Err(err);
            }
            if is_archive_url(archive_url) {
                if let Err(err) = ctx.extract(&archive, archive_url, files_dir).await {
                    return Err(err);
                }
            } else {
                // Some agents (such as Muse) publish the program itself, not an archive.
                ctx.set_phase(AgentInstallPhase::Extracting, None);
                let destination = files_dir.join(cmd);
                let Some(parent) = destination.parent() else {
                    return Err(StepError::Failed(
                        "The registry names no program file.".to_string(),
                    ));
                };
                if let Err(err) = tokio::fs::create_dir_all(parent).await {
                    return Err(io_failure("create the install folder", &err));
                }
                if let Err(err) = tokio::fs::rename(&archive, &destination).await {
                    return Err(io_failure("move the download into place", &err));
                }
            }
            let program = match file_inside(files_dir, cmd) {
                Ok(program) => program,
                Err(err) => return Err(err),
            };
            if let Err(err) = make_executable(&program).await {
                return Err(err);
            }
            Ok(Launch {
                program: LaunchProgram::InFiles(cmd.clone()),
                registry_args: args.clone(),
                env: env.clone(),
            })
        }
        Distribution::Npm { package, args, env } => {
            let (node, node_bin_dir) = match ctx.node_runtime().await {
                Ok(runtime) => runtime,
                Err(err) => return Err(err),
            };
            ctx.set_phase(
                AgentInstallPhase::Extracting,
                Some(format!("Installing {package}.")),
            );
            if let Err(err) = tokio::fs::create_dir_all(files_dir).await {
                return Err(io_failure("create the install folder", &err));
            }
            // npm's scripts run `node` from PATH, so this Node goes first.
            let path = match ctx.env.get("PATH") {
                Some(existing) => format!("{}:{existing}", node_bin_dir.display()),
                None => node_bin_dir.display().to_string(),
            };
            let mut command = Command::new(node_bin_dir.join("npm"));
            command
                .env_clear()
                .envs(&ctx.env)
                .env("PATH", path)
                .env("npm_config_update_notifier", "false")
                .current_dir(staging)
                .args([
                    "install",
                    "--no-audit",
                    "--no-fund",
                    "--omit=dev",
                    "--loglevel=error",
                    "--prefix",
                ])
                .arg(files_dir)
                .arg(package);
            if let Err(err) = ctx.run(command, "npm install", None).await {
                return Err(err);
            }
            let package_dir = Path::new("node_modules").join(npm_package_name(package));
            let package_json =
                match tokio::fs::read(files_dir.join(&package_dir).join("package.json")).await {
                    Ok(bytes) => serde_json::from_slice::<Value>(&bytes).ok(),
                    Err(_) => None,
                };
            let Some(entry) = package_json
                .as_ref()
                .and_then(|json| npm_bin_entry(json, &spec.command))
            else {
                return Err(StepError::Failed(format!(
                    "{package} does not declare a program to run."
                )));
            };
            let entry = package_dir.join(entry);
            if let Err(err) = file_inside(files_dir, &entry) {
                return Err(err);
            }
            Ok(Launch {
                program: LaunchProgram::NodeEntry { node, entry },
                registry_args: args.clone(),
                env: env.clone(),
            })
        }
        Distribution::Uvx { package, args, env } => {
            // uv downloads and caches the package itself on first run.
            let Some(uvx) = resolve_command_in_env("uvx", &ctx.env) else {
                return Err(StepError::Failed(format!(
                    "{package} runs with uv, which isn't installed. Install uv (https://docs.astral.sh/uv/), then try again."
                )));
            };
            if let Err(err) = tokio::fs::create_dir_all(files_dir).await {
                return Err(io_failure("create the install folder", &err));
            }
            Ok(Launch {
                program: LaunchProgram::Uvx {
                    uvx,
                    package: package.clone(),
                },
                registry_args: args.clone(),
                env: env.clone(),
            })
        }
    }
}

/// Writes `contents` to `path` through a temporary file, so readers never see half of it.
async fn write_atomically(path: &Path, contents: &str, executable: bool) -> Result<(), StepError> {
    let Some(parent) = path.parent() else {
        return Err(StepError::Failed(format!(
            "{} has no parent folder",
            path.display()
        )));
    };
    if let Err(err) = tokio::fs::create_dir_all(parent).await {
        return Err(io_failure("create the launcher folder", &err));
    }
    let temporary = parent.join(format!(".tmp-{}", Uuid::new_v4()));
    if let Err(err) = tokio::fs::write(&temporary, contents).await {
        return Err(io_failure("write the launcher", &err));
    }
    if executable && let Err(err) = make_executable(&temporary).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(err);
    }
    if let Err(err) = tokio::fs::rename(&temporary, path).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(io_failure("move the launcher into place", &err));
    }
    Ok(())
}

/// Runs a whole install and returns the installed version.
async fn run_install(ctx: &mut InstallContext, spec: &InstallSpec) -> Result<String, StepError> {
    let Some(platform) = registry_platform() else {
        return Err(StepError::Failed(
            "KingsCode can't install agents on this computer yet.".to_string(),
        ));
    };
    let agent_dir = ctx.agents_dir().join(&spec.command);
    let staging = ctx
        .agents_dir()
        .join(format!(".staging-{}-{}", spec.command, Uuid::new_v4()));
    if let Err(err) = tokio::fs::create_dir_all(&staging).await {
        return Err(io_failure("create the install folder", &err));
    }

    let result = async {
        ctx.set_phase(
            AgentInstallPhase::Downloading,
            Some("Looking up the latest release.".to_string()),
        );
        let registry = match ctx.fetch_registry(&staging).await {
            Ok(registry) => registry,
            Err(err) => return Err(err),
        };
        let release = match parse_registry_release(&registry, &spec.registry_id, platform) {
            Ok(release) => release,
            Err(message) => return Err(StepError::Failed(message)),
        };
        ctx.state.lock().version = Some(release.version.clone());

        let files_dir = staging.join("files");
        let launch = match install_release(ctx, spec, &release, &staging, &files_dir).await {
            Ok(launch) => launch,
            Err(err) => return Err(err),
        };

        let version_dir = agent_dir.join(&release.version);
        let _ = tokio::fs::remove_dir_all(&version_dir).await;
        if let Err(err) = tokio::fs::create_dir_all(&agent_dir).await {
            return Err(io_failure("create the agent folder", &err));
        }
        if let Err(err) = tokio::fs::rename(&files_dir, &version_dir).await {
            return Err(io_failure("move the agent into place", &err));
        }
        let (program, fixed_args) = launch.resolve(&version_dir);
        let script = launcher_script(
            spec,
            &program,
            &fixed_args,
            &launch.registry_args,
            &launch.env,
        );
        let launcher = ctx.data_dir.join("bin").join(&spec.command);
        if let Err(err) = write_atomically(&launcher, &script, true).await {
            return Err(err);
        }
        let manifest = json!({
            "registryId": spec.registry_id,
            "version": release.version,
        });
        if let Err(err) =
            write_atomically(&agent_dir.join(MANIFEST_FILE), &manifest.to_string(), false).await
        {
            return Err(err);
        }
        remove_other_versions(&agent_dir, &release.version).await;
        Ok(release.version)
    }
    .await;

    let _ = tokio::fs::remove_dir_all(&staging).await;
    result
}

/// Deletes older version folders once a new one is in place.
async fn remove_other_versions(agent_dir: &Path, keep_version: &str) {
    let Ok(mut entries) = tokio::fs::read_dir(agent_dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        if name == keep_version || name == MANIFEST_FILE {
            continue;
        }
        if entry.file_type().await.is_ok_and(|kind| kind.is_dir())
            && let Err(err) = tokio::fs::remove_dir_all(entry.path()).await
        {
            warn!(error = %err, "failed to remove an old agent version");
        }
    }
}

/// The version of the finished install recorded for `spec`, if any.
fn installed_version(data_dir: &Path, spec: &InstallSpec) -> Option<String> {
    let manifest_path = data_dir
        .join("agents")
        .join(&spec.command)
        .join(MANIFEST_FILE);
    // A manifest without its launcher is a broken install, which needs reinstalling.
    if !data_dir.join("bin").join(&spec.command).is_file() {
        return None;
    }
    let manifest = match std::fs::read(manifest_path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).ok(),
        Err(_) => None,
    };
    manifest
        .as_ref()
        .and_then(|manifest| manifest.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Downloads and parses the registry, using a throwaway folder under the agents folder.
async fn download_registry(ctx: &mut InstallContext) -> Result<Value, StepError> {
    let staging = ctx
        .agents_dir()
        .join(format!(".staging-registry-{}", Uuid::new_v4()));
    if let Err(err) = tokio::fs::create_dir_all(&staging).await {
        return Err(io_failure("create the install folder", &err));
    }
    let registry = ctx.fetch_registry(&staging).await;
    let _ = tokio::fs::remove_dir_all(&staging).await;
    registry
}

fn optional_text(agent: &Value, key: &str) -> Option<String> {
    agent
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Registry agents KingsCode can install for `platform` whose id, name or description
/// contains `query` (ignoring case), in registry order, at most `limit` of them.
fn search_registry(
    registry: &Value,
    query: &str,
    limit: usize,
    platform: &str,
) -> Vec<AgentRegistryAgent> {
    let Some(agents) = registry.get("agents").and_then(Value::as_array) else {
        return Vec::new();
    };
    let needle = query.trim().to_lowercase();
    let mut found = Vec::new();
    for agent in agents {
        if found.len() >= limit {
            break;
        }
        let Some(id) = agent.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !is_registry_agent_id(id) {
            continue;
        }
        let Ok(release) = parse_agent_release(agent, id, platform) else {
            continue;
        };
        let name = match optional_text(agent, "name") {
            Some(name) => name,
            None => id.to_string(),
        };
        let description = match optional_text(agent, "description") {
            Some(description) => description,
            None => String::new(),
        };
        let is_match = needle.is_empty()
            || id.to_lowercase().contains(&needle)
            || name.to_lowercase().contains(&needle)
            || description.to_lowercase().contains(&needle);
        if !is_match {
            continue;
        }
        let authors = match agent.get("authors").and_then(Value::as_array) {
            Some(items) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            None => Vec::new(),
        };
        let https_only =
            |key: &str| optional_text(agent, key).filter(|url| url.starts_with("https://"));
        found.push(AgentRegistryAgent {
            id: id.to_string(),
            name,
            version: release.version.clone(),
            description,
            authors,
            license: optional_text(agent, "license"),
            website: https_only("website"),
            repository: https_only("repository"),
            icon: https_only("icon"),
            distribution: release.distribution.kind().to_string(),
            integrity: release.distribution.integrity().to_string(),
            command: format!("{REGISTRY_COMMAND_PREFIX}{id}"),
        });
    }
    found
}

fn idle_install(agent_id: &str, data_dir: &Path, spec: Option<&InstallSpec>) -> AgentInstall {
    let installed = spec.and_then(|spec| installed_version(data_dir, spec));
    AgentInstall {
        agent_id: agent_id.to_string(),
        install_id: None,
        phase: AgentInstallPhase::Idle,
        can_install: spec.is_some() && registry_platform().is_some(),
        downloaded_bytes: 0,
        total_bytes: None,
        version: installed.clone(),
        installed_version: installed,
        message: None,
    }
}

#[derive(Clone)]
struct InstallHandle {
    state: Arc<Mutex<AgentInstall>>,
    cancel_tx: Arc<watch::Sender<bool>>,
    finished_rx: watch::Receiver<bool>,
}

impl InstallHandle {
    fn is_running(&self) -> bool {
        matches!(
            self.state.lock().phase,
            AgentInstallPhase::Downloading
                | AgentInstallPhase::Verifying
                | AgentInstallPhase::Extracting
        )
    }

    /// The handle's state as seen by `agent_id`, since agents sharing a command share it.
    fn snapshot_for(&self, agent_id: &str) -> AgentInstall {
        let mut snapshot = self.state.lock().clone();
        snapshot.agent_id = agent_id.to_string();
        snapshot
    }

    async fn cancel(&self) {
        let _ = self.cancel_tx.send(true);
        let mut finished_rx = self.finished_rx.clone();
        if tokio::time::timeout(
            CANCEL_TIMEOUT,
            finished_rx.wait_for(|is_finished| *is_finished),
        )
        .await
        .is_err()
        {
            warn!("timed out waiting for a cancelled agent install to stop");
        }
    }
}

/// What a finished install refreshes so the agent shows up as installed.
pub(crate) struct InstallEffects {
    pub(crate) env_resolver: Arc<EnvResolver>,
    pub(crate) probe_cache: Arc<ProbeCache>,
    /// Every configured agent that runs the installed command.
    pub(crate) agent_ids: Vec<String>,
}

impl InstallEffects {
    async fn apply(&self) {
        let _ = self.env_resolver.refresh_now().await;
        for agent_id in &self.agent_ids {
            self.probe_cache.invalidate(agent_id);
        }
    }
}

/// Owns managed installs, allowing one running install per command.
#[derive(Default)]
pub(crate) struct InstallManager {
    installs: Mutex<HashMap<String, InstallHandle>>,
    /// Serializes starts and shutdown, and stays true once shutdown begins.
    is_closed: tokio::sync::Mutex<bool>,
    /// The registry as last fetched, reused for [`REGISTRY_TTL`] by searches and
    /// latest-version lookups.
    registry: Mutex<Option<(Instant, Arc<Value>)>>,
    /// Serializes registry downloads so concurrent lookups share one.
    registry_fetch: tokio::sync::Mutex<()>,
}

impl InstallManager {
    pub(crate) fn status(&self, agent: &AcpAgentConfig, data_dir: &Path) -> AgentInstall {
        let spec = install_spec_for(agent);
        if let Some(spec) = &spec
            && let Some(handle) = self.installs.lock().get(&spec.command)
        {
            let mut snapshot = handle.snapshot_for(&agent.id);
            if !handle.is_running() {
                snapshot.installed_version = installed_version(data_dir, spec);
            }
            return snapshot;
        }
        idle_install(&agent.id, data_dir, spec.as_ref())
    }

    /// The ACP registry, fetched at most once per [`REGISTRY_TTL`]. Failures are not cached.
    ///
    /// # Errors
    /// [`AgentError::Install`] when the registry can't be fetched or read, and
    /// [`AgentError::ShuttingDown`] when `cancel` turns true.
    async fn cached_registry(
        &self,
        data_dir: &Path,
        env: BTreeMap<String, String>,
        cancel: watch::Receiver<bool>,
    ) -> Result<Arc<Value>, AgentError> {
        let _fetching = self.registry_fetch.lock().await;
        if let Some((fetched_at, registry)) = self.registry.lock().as_ref()
            && fetched_at.elapsed() < REGISTRY_TTL
        {
            return Ok(Arc::clone(registry));
        }
        let mut ctx = InstallContext {
            data_dir: data_dir.to_path_buf(),
            env,
            // Download progress has no one to show it to.
            state: Arc::new(Mutex::new(idle_install("", data_dir, None))),
            cancel,
        };
        // Timing out drops the download, which kills `curl`.
        match tokio::time::timeout(LATEST_LOOKUP_TIMEOUT, download_registry(&mut ctx)).await {
            Ok(Ok(registry)) => {
                let registry = Arc::new(registry);
                *self.registry.lock() = Some((Instant::now(), Arc::clone(&registry)));
                Ok(registry)
            }
            Ok(Err(StepError::Failed(message))) => Err(AgentError::Install(message)),
            Ok(Err(StepError::Cancelled)) => Err(AgentError::ShuttingDown),
            Err(_) => Err(AgentError::Install(
                "Timed out fetching the agent registry.".to_string(),
            )),
        }
    }

    /// Registry agents installable on this computer that match `query`, at most `limit`.
    ///
    /// # Errors
    /// As [`Self::cached_registry`], and [`AgentError::Install`] on an unsupported platform.
    pub(crate) async fn search(
        &self,
        query: &str,
        limit: usize,
        data_dir: &Path,
        env: BTreeMap<String, String>,
        cancel: watch::Receiver<bool>,
    ) -> Result<Vec<AgentRegistryAgent>, AgentError> {
        let Some(platform) = registry_platform() else {
            return Err(AgentError::Install(
                "KingsCode can't install agents on this computer yet.".to_string(),
            ));
        };
        match self.cached_registry(data_dir, env, cancel).await {
            Ok(registry) => Ok(search_registry(&registry, query, limit, platform)),
            Err(err) => Err(err),
        }
    }

    /// The newest released version of `agent`'s managed install, or `None` when KingsCode
    /// has none for it, from the registry cached for [`REGISTRY_TTL`].
    ///
    /// # Errors
    /// [`AgentError::Install`] when the registry can't be fetched or lists no usable
    /// release, and [`AgentError::ShuttingDown`] when `cancel` turns true.
    pub(crate) async fn latest_version(
        &self,
        agent: &AcpAgentConfig,
        data_dir: &Path,
        env: BTreeMap<String, String>,
        cancel: watch::Receiver<bool>,
    ) -> Result<Option<String>, AgentError> {
        let Some(spec) = install_spec_for(agent) else {
            return Ok(None);
        };
        let Some(platform) = registry_platform() else {
            return Err(AgentError::Install(
                "KingsCode can't install agents on this computer yet.".to_string(),
            ));
        };
        match self.cached_registry(data_dir, env, cancel).await {
            Ok(registry) => match parse_registry_release(&registry, &spec.registry_id, platform) {
                Ok(release) => Ok(Some(release.version)),
                Err(message) => Err(AgentError::Install(message)),
            },
            Err(err) => Err(err),
        }
    }

    /// Starts installing `agent`'s command, or returns the install already running.
    pub(crate) async fn start(
        &self,
        agent: &AcpAgentConfig,
        env: BTreeMap<String, String>,
        effects: InstallEffects,
    ) -> Result<AgentInstall, AgentError> {
        let Some(spec) = install_spec_for(agent) else {
            return Err(AgentError::Install(format!(
                "KingsCode can't install '{}'. Install it yourself, then refresh.",
                agent.command
            )));
        };
        if registry_platform().is_none() {
            return Err(AgentError::Install(
                "KingsCode can't install agents on this computer yet.".to_string(),
            ));
        }
        let is_closed = self.is_closed.lock().await;
        if *is_closed {
            return Err(AgentError::ShuttingDown);
        }
        if let Some(handle) = self.installs.lock().get(&spec.command)
            && handle.is_running()
        {
            return Ok(handle.snapshot_for(&agent.id));
        }

        let data_dir = effects.env_resolver.data_dir().to_path_buf();
        let state = Arc::new(Mutex::new(AgentInstall {
            install_id: Some(Uuid::new_v4().to_string()),
            phase: AgentInstallPhase::Downloading,
            message: Some("Starting the install.".to_string()),
            ..idle_install(&agent.id, &data_dir, Some(&spec))
        }));
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (finished_tx, finished_rx) = watch::channel(false);
        let handle = InstallHandle {
            state: Arc::clone(&state),
            cancel_tx: Arc::new(cancel_tx),
            finished_rx,
        };
        let snapshot = handle.snapshot_for(&agent.id);
        self.installs.lock().insert(spec.command.clone(), handle);

        let mut ctx = InstallContext {
            data_dir,
            env,
            state,
            cancel: cancel_rx,
        };
        tokio::spawn(async move {
            let outcome = run_install(&mut ctx, &spec).await;
            if outcome.is_ok() {
                ctx.set_phase(
                    AgentInstallPhase::Extracting,
                    Some("Checking the installed agent.".to_string()),
                );
                // Refreshed before success is published, so a client that sees it re-probes.
                effects.apply().await;
            }
            {
                let mut state = ctx.state.lock();
                match outcome {
                    Ok(version) => {
                        state.phase = AgentInstallPhase::Succeeded;
                        state.installed_version = Some(version.clone());
                        state.version = Some(version);
                        state.message = None;
                    }
                    Err(StepError::Cancelled) => {
                        state.phase = AgentInstallPhase::Cancelled;
                        state.message = Some("Install cancelled.".to_string());
                    }
                    Err(StepError::Failed(message)) => {
                        state.phase = AgentInstallPhase::Failed;
                        state.message = Some(message);
                    }
                }
            }
            let _ = finished_tx.send(true);
        });

        drop(is_closed);
        Ok(snapshot)
    }

    /// Stops a running install; finished ones are returned unchanged.
    pub(crate) async fn cancel(&self, agent: &AcpAgentConfig, data_dir: &Path) -> AgentInstall {
        let handle = install_spec_for(agent)
            .and_then(|spec| self.installs.lock().get(&spec.command).cloned());
        if let Some(handle) = handle
            && handle.is_running()
        {
            handle.cancel().await;
        }
        self.status(agent, data_dir)
    }

    /// Deletes the managed install of `agent`'s command and its launcher.
    pub(crate) async fn remove(
        &self,
        agent: &AcpAgentConfig,
        effects: InstallEffects,
    ) -> Result<AgentInstall, AgentError> {
        let Some(spec) = install_spec_for(agent) else {
            return Err(AgentError::Install(format!(
                "KingsCode did not install '{}'.",
                agent.command
            )));
        };
        let data_dir = effects.env_resolver.data_dir().to_path_buf();
        {
            let mut installs = self.installs.lock();
            if installs
                .get(&spec.command)
                .is_some_and(InstallHandle::is_running)
            {
                return Err(AgentError::Install(
                    "Wait for the install to finish, or cancel it, before removing it.".to_string(),
                ));
            }
            installs.remove(&spec.command);
        }
        let launcher = data_dir.join("bin").join(&spec.command);
        let is_ours = tokio::fs::read_to_string(&launcher)
            .await
            .is_ok_and(|text| text.contains(LAUNCHER_MARKER));
        if is_ours && let Err(err) = tokio::fs::remove_file(&launcher).await {
            return Err(AgentError::Install(format!(
                "Could not remove the launcher: {err}"
            )));
        }
        let agent_dir = data_dir.join("agents").join(&spec.command);
        if let Err(err) = tokio::fs::remove_dir_all(&agent_dir).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(AgentError::Install(format!(
                "Could not remove the installed files: {err}"
            )));
        }
        effects.apply().await;
        Ok(idle_install(&agent.id, &data_dir, Some(&spec)))
    }

    /// Cancels every running install and refuses new ones.
    pub(crate) async fn shutdown(&self) {
        let mut is_closed = self.is_closed.lock().await;
        *is_closed = true;
        let handles: Vec<InstallHandle> = self.installs.lock().values().cloned().collect();
        futures_util::future::join_all(
            handles
                .iter()
                .filter(|handle| handle.is_running())
                .map(InstallHandle::cancel),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Distribution, InstallSpec, RegistryRelease, install_spec_for, is_archive_url,
        launcher_script, npm_bin_entry, npm_package_name, parse_node_major, parse_registry_release,
        safe_relative_path, search_registry,
    };
    use kingscode_protocol::{AcpAgentConfig, ProviderKind};
    use serde_json::json;
    use std::path::{Path, PathBuf};

    fn registry() -> serde_json::Value {
        json!({ "agents": [
            { "id": "opencode", "name": "OpenCode", "version": "2.4.2", "distribution": { "binary": {
                "darwin-aarch64": {
                    "archive": "https://example.com/opencode.zip",
                    "cmd": "./opencode",
                    "args": ["acp"],
                    "sha256": "D5A8C9FB4B121EBD531D9369D7BA6CE8AF91C9D4D51D6685DBB4E0C7224FA5F3"
                }
            } } },
            { "id": "codex-acp", "name": "Codex", "version": "2.12.1",
              "description": "ACP adapter for OpenAI's coding agent",
              "distribution": { "npx": {
                "package": "@agentclientprotocol/codex-acp@2.12.1",
                "env": { "SOME_FLAG": "1" }
            } } },
            { "id": "cursor", "name": "Cursor", "version": "2026.11.22",
              "website": "https://cursor.com/docs/cli/acp", "icon": "javascript:alert(1)",
              "distribution": { "binary": {
                "darwin-aarch64": {
                    "archive": "https://example.com/agent-cli-package.tar.gz",
                    "cmd": "./dist-package/cursor-agent",
                    "args": ["acp"]
                }
            } } },
            { "id": "muse-code", "name": "Muse Code", "version": "1.4.24", "distribution": { "binary": {
                "darwin-aarch64": {
                    "archive": "https://example.com/download/?file=muse-aarch64-macos",
                    "sha256": "51224e835fccf2ba8c1abe9c2957b187252050a0b7315e0b1ee4cdcd2f090494",
                    "cmd": "./muse",
                    "args": ["acp"],
                    "env": { "MUSE_EXPERIMENTAL_ACP": "on" }
                }
            } } },
            { "id": "fast-agent", "name": "fast-agent", "version": "0.10.66", "distribution": { "uvx": {
                "package": "fast-agent-acp==0.10.66",
                "args": ["-x"]
            } } },
            { "id": "evil", "version": "1.0.0", "distribution": { "binary": {
                "darwin-aarch64": {
                    "archive": "https://example.com/evil.zip",
                    "cmd": "../../bin/sh",
                    "sha256": "d5a8c9fb4b121ebd531d9369d7ba6ce8af91c9d4d51d6685dbb4e0c7224fa5f3"
                }
            } } },
            { "id": "plain-http", "version": "1.0.0", "distribution": { "binary": {
                "darwin-aarch64": {
                    "archive": "http://example.com/a.zip",
                    "cmd": "a",
                    "sha256": "d5a8c9fb4b121ebd531d9369d7ba6ce8af91c9d4d51d6685dbb4e0c7224fa5f3"
                }
            } } },
            { "id": "bad-hash", "version": "1.0.0", "distribution": { "binary": {
                "darwin-aarch64": { "archive": "https://example.com/a.zip", "cmd": "a", "sha256": "nope" }
            } } },
            { "id": "bad-uvx", "version": "1.0.0", "distribution": { "uvx": { "package": "--index-url=x" } } },
            { "id": "bad-version", "version": "../1", "distribution": {} }
        ] })
    }

    fn agent(command: &str) -> AcpAgentConfig {
        AcpAgentConfig {
            id: "a".to_string(),
            display_name: "A".to_string(),
            command: command.to_string(),
            args: Vec::new(),
            default_model: None,
            enabled: true,
            provider: ProviderKind::Acp,
            env: Vec::new(),
        }
    }

    fn spec(command: &str) -> InstallSpec {
        match install_spec_for(&agent(command)) {
            Some(spec) => spec,
            None => panic!("no install spec for {command}"),
        }
    }

    #[test]
    fn reads_binary_npm_and_uvx_releases_from_the_registry() {
        let binary = parse_registry_release(&registry(), "opencode", "darwin-aarch64");
        assert_eq!(
            binary,
            Ok(RegistryRelease {
                version: "2.4.2".to_string(),
                distribution: Distribution::Binary {
                    archive_url: "https://example.com/opencode.zip".to_string(),
                    sha256: Some(
                        "d5a8c9fb4b121ebd531d9369d7ba6ce8af91c9d4d51d6685dbb4e0c7224fa5f3"
                            .to_string()
                    ),
                    cmd: PathBuf::from("opencode"),
                    args: vec!["acp".to_string()],
                    env: Vec::new(),
                },
            })
        );
        let npm = parse_registry_release(&registry(), "codex-acp", "darwin-aarch64");
        assert_eq!(
            npm,
            Ok(RegistryRelease {
                version: "2.12.1".to_string(),
                distribution: Distribution::Npm {
                    package: "@agentclientprotocol/codex-acp@2.12.1".to_string(),
                    args: Vec::new(),
                    env: vec![("SOME_FLAG".to_string(), "1".to_string())],
                },
            })
        );
        let Ok(muse) = parse_registry_release(&registry(), "muse-code", "darwin-aarch64") else {
            panic!("muse-code should parse");
        };
        let Distribution::Binary { env, .. } = &muse.distribution else {
            panic!("muse-code is a binary");
        };
        assert_eq!(
            env,
            &vec![("MUSE_EXPERIMENTAL_ACP".to_string(), "on".to_string())]
        );
        let Ok(cursor) = parse_registry_release(&registry(), "cursor", "darwin-aarch64") else {
            panic!("cursor should parse without a checksum");
        };
        assert_eq!(cursor.distribution.integrity(), "registry");
        assert_eq!(
            parse_registry_release(&registry(), "fast-agent", "linux-x86_64"),
            Ok(RegistryRelease {
                version: "0.10.66".to_string(),
                distribution: Distribution::Uvx {
                    package: "fast-agent-acp==0.10.66".to_string(),
                    args: vec!["-x".to_string()],
                    env: Vec::new(),
                },
            })
        );
    }

    #[test]
    fn rejects_unsafe_or_missing_registry_entries() {
        for (id, platform) in [
            ("evil", "darwin-aarch64"),
            ("plain-http", "darwin-aarch64"),
            ("bad-hash", "darwin-aarch64"),
            ("bad-uvx", "darwin-aarch64"),
            ("bad-version", "darwin-aarch64"),
            ("opencode", "linux-x86_64"),
            ("missing", "darwin-aarch64"),
        ] {
            assert!(
                parse_registry_release(&registry(), id, platform).is_err(),
                "{id} on {platform} should be rejected"
            );
        }
    }

    #[test]
    fn searches_installable_registry_agents() {
        let ids = |query: &str, limit: usize, platform: &str| -> Vec<String> {
            search_registry(&registry(), query, limit, platform)
                .into_iter()
                .map(|agent| agent.id)
                .collect()
        };
        assert_eq!(
            ids("", 100, "darwin-aarch64"),
            vec!["opencode", "codex-acp", "cursor", "muse-code", "fast-agent"]
        );
        // Matches the description, ignoring case.
        assert_eq!(ids("OPENAI", 100, "darwin-aarch64"), vec!["codex-acp"]);
        assert_eq!(ids("", 2, "darwin-aarch64"), vec!["opencode", "codex-acp"]);
        // Binaries for another platform are left out.
        assert_eq!(
            ids("", 100, "linux-x86_64"),
            vec!["codex-acp", "fast-agent"]
        );

        let found = search_registry(&registry(), "cursor", 10, "darwin-aarch64");
        let Some(cursor) = found.first() else {
            panic!("cursor should be found");
        };
        assert_eq!(cursor.distribution, "binary");
        assert_eq!(cursor.integrity, "registry");
        assert_eq!(cursor.command, "kingscode-acp-cursor");
        assert_eq!(
            cursor.website.as_deref(),
            Some("https://cursor.com/docs/cli/acp")
        );
        // Only https links reach the UI.
        assert_eq!(cursor.icon, None);
    }

    #[test]
    fn offers_installs_for_built_in_and_registry_commands() {
        assert_eq!(spec("codex").command, "codex-acp");
        assert_eq!(spec("codex").registry_id, "codex-acp");
        assert_eq!(spec("codex-acp").registry_id, "codex-acp");
        assert_eq!(spec("kiro-cli").registry_id, "kiro");
        assert_eq!(spec("cursor-agent").registry_id, "cursor");
        assert_eq!(spec(" grok ").registry_id, "grok-build");
        assert_eq!(spec("muse").registry_id, "muse-code");
        assert_eq!(spec("pi-acp").registry_id, "pi-acp");
        assert_eq!(spec("kingscode-acp-fast-agent").registry_id, "fast-agent");
        for command in [
            "fx",
            "/usr/local/bin/agy",
            "kingscode-acp-",
            "kingscode-acp-../x",
            "kingscode-acp-Upper",
        ] {
            assert!(
                install_spec_for(&agent(command)).is_none(),
                "{command} should have no managed install"
            );
        }
    }

    #[test]
    fn keeps_paths_inside_their_base() {
        assert_eq!(
            safe_relative_path("./bin/tool"),
            Some(PathBuf::from("bin/tool"))
        );
        assert_eq!(safe_relative_path("../tool"), None);
        assert_eq!(safe_relative_path("/bin/sh"), None);
        assert_eq!(safe_relative_path("./"), None);
    }

    #[test]
    fn recognizes_archives_by_their_url_path() {
        assert!(is_archive_url("https://example.com/a.tar.gz?x=1"));
        assert!(is_archive_url("https://example.com/A.ZIP"));
        assert!(!is_archive_url(
            "https://example.com/download/?file=muse-aarch64-macos"
        ));
    }

    #[test]
    fn launcher_drops_configured_args_and_quotes_everything() {
        let script = launcher_script(
            &spec("agy"),
            Path::new("/data/agents/agy/1.5.2/it's.par"),
            &[],
            &["--flag".to_string()],
            &[("KEY".to_string(), "a b".to_string())],
        );
        assert!(script.starts_with("#!/bin/sh\n# Installed by KingsCode."));
        assert!(script.contains("if [ \"$1\" = 'acp' ]; then shift; fi\n"));
        assert!(script.contains("export KEY='a b'\n"));
        assert!(script.ends_with("exec '/data/agents/agy/1.5.2/it'\\''s.par' '--flag' \"$@\"\n"));

        let passthrough = launcher_script(
            &spec("opencode"),
            Path::new("/data/agents/opencode/2.4.2/opencode"),
            &[],
            &["acp".to_string()],
            &[],
        );
        assert!(!passthrough.contains("shift"));
        assert!(passthrough.ends_with("exec '/data/agents/opencode/2.4.2/opencode' \"$@\"\n"));

        // Kiro's saved config adds V3 flags after the registry's `acp`, so they pass through.
        let kiro = launcher_script(
            &spec("kiro-cli"),
            Path::new("/k/kiro-cli"),
            &[],
            &["acp".to_string()],
            &[],
        );
        assert!(kiro.ends_with("exec '/k/kiro-cli' \"$@\"\n"));

        // npm entry scripts always follow `node`; a registry agent's own args follow them.
        let registry_agent = launcher_script(
            &spec("kingscode-acp-fast-agent"),
            Path::new("/usr/bin/uvx"),
            &["fast-agent-acp==0.10.66".to_string()],
            &["-x".to_string()],
            &[],
        );
        assert!(
            registry_agent.ends_with("exec '/usr/bin/uvx' 'fast-agent-acp==0.10.66' '-x' \"$@\"\n")
        );
    }

    #[test]
    fn finds_npm_package_names_bins_and_node_versions() {
        assert_eq!(
            npm_package_name("@agentclientprotocol/codex-acp@2.12.1"),
            "@agentclientprotocol/codex-acp"
        );
        assert_eq!(npm_package_name("left-pad@1.0.0"), "left-pad");
        assert_eq!(npm_package_name("left-pad"), "left-pad");
        assert_eq!(
            npm_bin_entry(
                &json!({ "bin": { "codex-acp": "dist/index.js" } }),
                "codex-acp"
            ),
            Some(PathBuf::from("dist/index.js"))
        );
        assert_eq!(
            npm_bin_entry(&json!({ "bin": "./cli.js" }), "anything"),
            Some(PathBuf::from("cli.js"))
        );
        assert_eq!(npm_bin_entry(&json!({ "bin": "../escape.js" }), "x"), None);
        assert_eq!(parse_node_major("v24.11.0\n"), Some(24));
        assert_eq!(parse_node_major("garbage"), None);
    }
}
