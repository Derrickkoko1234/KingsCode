//! Hand-written command-line argument parser and usage text for the `kingscode` CLI.
//!
//! Parses `std::env::args()` without external parser dependencies and enforces exit
//! code 2 with subcommand-specific usage text on unknown flags or invalid values.

use std::path::PathBuf;

use kingscode_daemon::auth_http::PeerAccess;
use kingscode_daemon::auth_scope::AuthScope;
use kingscode_daemon::exposure::ExposureMode;

/// Default port on which `kingscode serve` listens when `--port` is omitted.
pub const DEFAULT_SERVE_PORT: u16 = 3773;

/// Default loopback IP on which `kingscode serve` listens when `--host` is omitted.
pub const DEFAULT_SERVE_HOST: &str = "127.0.0.1";

/// Maximum pairing TTL accepted by `kingscode pair --ttl` (24 hours in milliseconds).
pub const MAX_PAIRING_TTL_MS: i64 = 24 * 60 * 60 * 1_000;

/// Canonical `readonly` scope preset in [`AuthScope::ALL`] order.
pub const READONLY_SCOPES: [AuthScope; 5] = [
    AuthScope::OrchestrationRead,
    AuthScope::DiagnosticsRead,
    AuthScope::TerminalRead,
    AuthScope::FilesystemRead,
    AuthScope::AccessRead,
];

/// Canonical `operator` scope preset (`readonly` + operate/write scopes) in [`AuthScope::ALL`] order.
pub const OPERATOR_SCOPES: [AuthScope; 10] = [
    AuthScope::OrchestrationRead,
    AuthScope::OrchestrationOperate,
    AuthScope::PreviewOperate,
    AuthScope::DiagnosticsRead,
    AuthScope::TerminalRead,
    AuthScope::TerminalOperate,
    AuthScope::SourceControlWrite,
    AuthScope::FilesystemRead,
    AuthScope::FilesystemWrite,
    AuthScope::AccessRead,
];

const ROOT_USAGE: &str = "\
Usage: kingscode <command> [options]

Commands:
  serve       Run the KingsCode daemon in the foreground
  pair        Create a one-time pairing code and URL/QR for a remote client
  clients     List or revoke paired remote clients
  service     Install, uninstall, inspect, or tail the background user service
  info        Show environment identity, endpoints, and daemon status
  doctor      Check data dir, port, git, agent CLIs, Tailscale, linger, and service

Options:
  -h, --help      Print help information
  -V, --version   Print version information

Environment:
  KINGSCODE_DATA_DIR   Default state directory when --data-dir is omitted (fallback: ~/.kingscode)

Run `kingscode <command> --help` for command-specific options.";

const SERVE_USAGE: &str = "\
Usage: kingscode serve [options]

Options:
  --host <loopback ip>         Loopback bind IP address (default: 127.0.0.1)
  --port <port>                Listen port (default: 3773)
  --data-dir <path>            State directory (default: $KINGSCODE_DATA_DIR or ~/.kingscode)
  --label <name>               Display label persisted on first boot
  --exposure <mode>            local-only | lan | remote-reachable
  --public-host <host>         Allowed public hostname behind a reverse proxy (repeatable)
  --tailscale                  Enable Tailscale Serve HTTPS proxy after startup
  --web-dir <path>             Directory containing built Web/PWA assets
  --no-web                     Disable serving the Web/PWA UI (API/WS only)
  --print-bootstrap-json       Print one ready JSON line with a 5-minute owner pairing code
  -h, --help                   Print this help message";

const PAIR_USAGE: &str = "\
Usage: kingscode pair [options]

Options:
  --label <name>               Label for the pairing link
  --ttl <duration>             Expiry duration, e.g. 90s, 10m, 1h (max 24h; default: 10m)
  --scopes <preset|list>       owner | operator | readonly | comma-separated scope list (default: owner)
  --peer                       Mint a peer-link code for Link Environment on another KingsCode
  --access <level>             Peer access: read-only | approval-required | auto-accept-edits | auto | full-access (default: read-only; requires --peer)
  --project <id>               Limit a peer grant to one registered project (repeatable; default: all projects; requires --peer)
  --allow-local                Peer may use local-and-worktree workspaces (default: worktree-only; requires --peer)
  --allow-client-pairing       Let the peer mint client pairing codes on this machine (requires --peer)
  --url <base-url>             Override advertised base URL for the pairing link (peer mode: A-side loopback origin)
  --qr                         Render a terminal QR code (default when stdout is a TTY)
  --no-qr                      Suppress terminal QR code output
  --json                       Print code, expiry and pairing details as JSON only
  --data-dir <path>            State directory (default: $KINGSCODE_DATA_DIR or ~/.kingscode)
  -h, --help                   Print this help message";

const CLIENTS_USAGE: &str = "\
Usage: kingscode clients <subcommand> [options]

Subcommands:
  list [--json]                List active paired client sessions
  revoke <client-id>           Revoke a single paired client session
  revoke --all                 Revoke every active paired client session

Options:
  --data-dir <path>            State directory (default: $KINGSCODE_DATA_DIR or ~/.kingscode)
  -h, --help                   Print this help message";

const SERVICE_USAGE: &str = "\
Usage: kingscode service <subcommand> [options]

Subcommands:
  install                      Install and start the user background service
  uninstall                    Stop and remove the user background service
  status                       Show background service status
  logs [-f|--follow]           Show background service logs

Install options:
  --port <port>                Listen port (default: 3773)
  --host <loopback ip>         Loopback bind IP address (default: 127.0.0.1)
  --exposure <mode>            local-only | lan | remote-reachable
  --public-host <host>         Allowed public hostname for remote-reachable (repeatable)
  --tailscale                  Enable Tailscale Serve in the service command
  --data-dir <path>            State directory (default: $KINGSCODE_DATA_DIR or ~/.kingscode)
  --label <name>               Display label persisted on first boot
  -h, --help                   Print this help message";

const INFO_USAGE: &str = "\
Usage: kingscode info [options]

Options:
  --json                       Print environment information as JSON
  --data-dir <path>            State directory (default: $KINGSCODE_DATA_DIR or ~/.kingscode)
  -h, --help                   Print this help message";

const DOCTOR_USAGE: &str = "\
Usage: kingscode doctor [options]

Options:
  --port <port>                Port to check if no daemon is running (default: 3773)
  --data-dir <path>            State directory (default: $KINGSCODE_DATA_DIR or ~/.kingscode)
  -h, --help                   Print this help message";

/// Subcommand topic used to display targeted help text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpTopic {
    Root,
    Serve,
    Pair,
    Clients,
    Service,
    Info,
    Doctor,
}

/// Returns the usage string for `topic`.
pub fn usage_text(topic: HelpTopic) -> &'static str {
    match topic {
        HelpTopic::Root => ROOT_USAGE,
        HelpTopic::Serve => SERVE_USAGE,
        HelpTopic::Pair => PAIR_USAGE,
        HelpTopic::Clients => CLIENTS_USAGE,
        HelpTopic::Service => SERVICE_USAGE,
        HelpTopic::Info => INFO_USAGE,
        HelpTopic::Doctor => DOCTOR_USAGE,
    }
}

/// Exposure mode argument accepted by `serve` and `service install`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExposureArg {
    LocalOnly,
    Lan,
    RemoteReachable,
}

impl ExposureArg {
    /// Parses `local-only`, `lan`, or `remote-reachable`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "local-only" => Ok(Self::LocalOnly),
            "lan" => Ok(Self::Lan),
            "remote-reachable" => Ok(Self::RemoteReachable),
            other => Err(format!(
                "Invalid --exposure value '{other}'; expected local-only, lan, or remote-reachable."
            )),
        }
    }

    /// Returns the canonical CLI and database string representation.
    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LocalOnly => "local-only",
            Self::Lan => "lan",
            Self::RemoteReachable => "remote-reachable",
        }
    }

    /// Converts to the daemon's [`ExposureMode`].
    pub const fn to_exposure_mode(self) -> ExposureMode {
        match self {
            Self::LocalOnly => ExposureMode::LocalOnly,
            Self::Lan => ExposureMode::Lan,
            Self::RemoteReachable => ExposureMode::RemoteReachable,
        }
    }
}

/// Terminal QR display preference for `kingscode pair`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrMode {
    Auto,
    ForceOn,
    ForceOff,
}

/// Arguments for `kingscode serve`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeArgs {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub label: Option<String>,
    pub exposure: Option<ExposureArg>,
    pub public_hosts: Vec<String>,
    pub tailscale: bool,
    pub web_dir: Option<PathBuf>,
    pub no_web: bool,
    pub print_bootstrap_json: bool,
}

/// Arguments for `kingscode pair`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairArgs {
    pub label: Option<String>,
    pub ttl_ms: Option<i64>,
    pub scopes: Vec<AuthScope>,
    pub peer: bool,
    pub peer_access: Option<PeerAccess>,
    pub projects: Vec<String>,
    pub allow_local: bool,
    pub allow_client_pairing: bool,
    pub url: Option<String>,
    pub qr_mode: QrMode,
    pub json: bool,
    pub data_dir: PathBuf,
}

/// Arguments for `kingscode clients list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientsListArgs {
    pub json: bool,
    pub data_dir: PathBuf,
}

/// Target selection for `kingscode clients revoke`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevokeTarget {
    ClientId(String),
    All,
}

/// Arguments for `kingscode clients revoke`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientsRevokeArgs {
    pub target: RevokeTarget,
    pub data_dir: PathBuf,
}

/// Subcommands under `kingscode clients`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientsCommand {
    List(ClientsListArgs),
    Revoke(ClientsRevokeArgs),
}

/// Arguments for `kingscode service install`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
pub struct ServiceInstallArgs {
    pub port: Option<u16>,
    pub host: Option<String>,
    pub exposure: Option<ExposureArg>,
    pub public_hosts: Vec<String>,
    pub tailscale: bool,
    pub data_dir: PathBuf,
    pub label: Option<String>,
}

/// Arguments for `kingscode service logs`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
pub struct ServiceLogsArgs {
    pub follow: bool,
    pub data_dir: PathBuf,
}

/// Subcommands under `kingscode service`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceCommand {
    Install(ServiceInstallArgs),
    Uninstall,
    Status,
    Logs(ServiceLogsArgs),
}

/// Arguments for `kingscode info`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoArgs {
    pub json: bool,
    pub data_dir: PathBuf,
}

/// Arguments for `kingscode doctor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorArgs {
    pub port: Option<u16>,
    pub data_dir: PathBuf,
}

/// Parsed top-level CLI invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Help(HelpTopic),
    Version,
    Serve(ServeArgs),
    Pair(PairArgs),
    Clients(ClientsCommand),
    Service(ServiceCommand),
    Info(InfoArgs),
    Doctor(DoctorArgs),
}

/// Error produced when CLI arguments are invalid or incomplete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliParseError {
    pub message: String,
    pub topic: HelpTopic,
}

impl CliParseError {
    fn new(topic: HelpTopic, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            topic,
        }
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Err(_) => None,
    }
}

/// Resolves the data directory using precedence `--data-dir` > `KINGSCODE_DATA_DIR` > `~/.kingscode`.
pub fn resolve_data_dir(
    cli_flag: Option<&str>,
    env_data_dir: Option<&str>,
    home_dir: Option<&str>,
    user_profile: Option<&str>,
) -> PathBuf {
    if let Some(raw) = cli_flag.map(str::trim).filter(|val| !val.is_empty()) {
        return expand_tilde_with_home(raw, home_dir, user_profile);
    }
    if let Some(raw) = env_data_dir.map(str::trim).filter(|val| !val.is_empty()) {
        return expand_tilde_with_home(raw, home_dir, user_profile);
    }
    if let Some(home) = home_dir.map(str::trim).filter(|val| !val.is_empty()) {
        return PathBuf::from(home).join(".kingscode");
    }
    if let Some(profile) = user_profile.map(str::trim).filter(|val| !val.is_empty()) {
        return PathBuf::from(profile).join(".kingscode");
    }
    PathBuf::from(".kingscode")
}

/// Resolves the default KingsCode state directory (`$KINGSCODE_DATA_DIR` or `~/.kingscode`).
pub fn default_data_dir() -> PathBuf {
    let env_data_dir = non_empty_env("KINGSCODE_DATA_DIR");
    let home = non_empty_env("HOME");
    let user_profile = non_empty_env("USERPROFILE");
    resolve_data_dir(
        None,
        env_data_dir.as_deref(),
        home.as_deref(),
        user_profile.as_deref(),
    )
}

fn expand_tilde_with_home(
    raw: &str,
    home_dir: Option<&str>,
    user_profile: Option<&str>,
) -> PathBuf {
    let resolved_home = home_dir
        .map(str::trim)
        .filter(|val| !val.is_empty())
        .or_else(|| user_profile.map(str::trim).filter(|val| !val.is_empty()));
    if raw == "~"
        && let Some(home) = resolved_home
    {
        return PathBuf::from(home);
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = resolved_home
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(raw)
}

/// Expands a leading `~` or `~/` using `HOME` (or `USERPROFILE`).
pub fn expand_tilde_path(raw: &str) -> PathBuf {
    let home = non_empty_env("HOME");
    let user_profile = non_empty_env("USERPROFILE");
    expand_tilde_with_home(raw, home.as_deref(), user_profile.as_deref())
}

/// Parses a duration string such as `90s`, `10m`, `1h`, or `1d` into milliseconds (max 24h).
pub fn parse_ttl_ms(raw: &str) -> Result<i64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("TTL duration cannot be empty.".to_string());
    }
    let last_char = match trimmed.chars().last() {
        Some(ch) => ch,
        None => return Err("TTL duration cannot be empty.".to_string()),
    };
    let unit_ms: i64 = match last_char {
        's' | 'S' => 1_000,
        'm' | 'M' => 60 * 1_000,
        'h' | 'H' => 60 * 60 * 1_000,
        'd' | 'D' => 24 * 60 * 60 * 1_000,
        _ => {
            return Err(format!(
                "Invalid --ttl '{raw}'; expected a number followed by s, m, h, or d (for example 90s, 10m, or 1h)."
            ));
        }
    };
    let prefix_len = trimmed.len().saturating_sub(last_char.len_utf8());
    let number_str = match trimmed.get(..prefix_len) {
        Some(part) if !part.is_empty() => part,
        _ => {
            return Err(format!(
                "Invalid --ttl '{raw}'; expected a number followed by s, m, h, or d."
            ));
        }
    };
    let amount: i64 = match number_str.parse() {
        Ok(value) if value > 0 => value,
        _ => {
            return Err(format!(
                "Invalid --ttl '{raw}'; duration count must be a positive integer."
            ));
        }
    };
    let total_ms = match amount.checked_mul(unit_ms) {
        Some(ms) => ms,
        None => return Err(format!("--ttl '{raw}' exceeds the maximum of 24h.")),
    };
    if total_ms > MAX_PAIRING_TTL_MS {
        return Err(format!("--ttl '{raw}' exceeds the maximum of 24h."));
    }
    Ok(total_ms)
}

/// Expands `--scopes` preset names (`owner`, `operator`, `readonly`) or a comma-separated
/// list of canonical [`AuthScope`] strings validated with [`AuthScope::parse`].
pub fn parse_scopes_arg(raw: &str) -> Result<Vec<AuthScope>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("--scopes cannot be empty.".to_string());
    }
    match trimmed {
        "owner" => Ok(AuthScope::ALL.to_vec()),
        "operator" => Ok(OPERATOR_SCOPES.to_vec()),
        "readonly" => Ok(READONLY_SCOPES.to_vec()),
        _ => {
            let mut parsed = Vec::new();
            for item in trimmed.split(',') {
                let candidate = item.trim();
                if candidate.is_empty() {
                    return Err(format!("Invalid empty entry in --scopes '{raw}'."));
                }
                let scope = match AuthScope::parse(candidate) {
                    Some(scope) => scope,
                    None => {
                        return Err(format!(
                            "Unknown scope '{candidate}' in --scopes. Expected owner, operator, readonly, or valid scope names."
                        ));
                    }
                };
                if !parsed.contains(&scope) {
                    parsed.push(scope);
                }
            }
            if parsed.is_empty() {
                return Err("--scopes must contain at least one scope.".to_string());
            }
            parsed.sort_unstable();
            Ok(parsed)
        }
    }
}

struct TokenStream {
    tokens: Vec<String>,
    index: usize,
}

impl TokenStream {
    fn new(tokens: Vec<String>) -> Self {
        Self { tokens, index: 0 }
    }

    fn next(&mut self) -> Option<String> {
        let item = self.tokens.get(self.index).cloned();
        if item.is_some() {
            self.index = self.index.saturating_add(1);
        }
        item
    }
}

enum FlagToken {
    Long {
        name: String,
        inline: Option<String>,
    },
    Short(char),
    Positional(String),
}

fn classify_arg(arg: String) -> FlagToken {
    if let Some(long) = arg.strip_prefix("--") {
        match long.split_once('=') {
            Some((name, value)) => FlagToken::Long {
                name: name.to_string(),
                inline: Some(value.to_string()),
            },
            None => FlagToken::Long {
                name: long.to_string(),
                inline: None,
            },
        }
    } else if arg.starts_with('-') && arg.len() == 2 {
        match arg.chars().nth(1) {
            Some(ch) => FlagToken::Short(ch),
            None => FlagToken::Positional(arg),
        }
    } else {
        FlagToken::Positional(arg)
    }
}

fn take_value(
    flag_name: &str,
    inline: Option<String>,
    stream: &mut TokenStream,
    topic: HelpTopic,
) -> Result<String, CliParseError> {
    if let Some(value) = inline {
        return Ok(value);
    }
    match stream.next() {
        Some(value) => Ok(value),
        None => Err(CliParseError::new(
            topic,
            format!("Flag --{flag_name} requires a value."),
        )),
    }
}

fn reject_inline(
    flag_name: &str,
    inline: Option<String>,
    topic: HelpTopic,
) -> Result<(), CliParseError> {
    if inline.is_some() {
        return Err(CliParseError::new(
            topic,
            format!("Flag --{flag_name} does not take a value."),
        ));
    }
    Ok(())
}

fn parse_port(raw: &str, topic: HelpTopic) -> Result<u16, CliParseError> {
    match raw.trim().parse::<u16>() {
        Ok(port) => Ok(port),
        Err(_) => Err(CliParseError::new(
            topic,
            format!("Invalid port '{raw}'; expected 0..=65535."),
        )),
    }
}

/// Parses an argument sequence (excluding `argv[0]`) into a [`CliAction`].
pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<CliAction, CliParseError> {
    let mut stream = TokenStream::new(args.into_iter().collect());
    let Some(first) = stream.next() else {
        return Err(CliParseError::new(
            HelpTopic::Root,
            "No subcommand provided.",
        ));
    };

    match first.as_str() {
        "-h" | "--help" | "help" => Ok(CliAction::Help(HelpTopic::Root)),
        "-V" | "--version" | "version" => Ok(CliAction::Version),
        "serve" => parse_serve(&mut stream),
        "pair" => parse_pair(&mut stream),
        "clients" => parse_clients(&mut stream),
        "service" => parse_service(&mut stream),
        "info" => parse_info(&mut stream),
        "doctor" => parse_doctor(&mut stream),
        other if other.starts_with('-') => Err(CliParseError::new(
            HelpTopic::Root,
            format!("Unknown option '{other}'."),
        )),
        other => Err(CliParseError::new(
            HelpTopic::Root,
            format!("Unknown command '{other}'."),
        )),
    }
}

fn parse_serve(stream: &mut TokenStream) -> Result<CliAction, CliParseError> {
    let topic = HelpTopic::Serve;
    let mut parsed = ServeArgs {
        host: DEFAULT_SERVE_HOST.to_string(),
        port: DEFAULT_SERVE_PORT,
        data_dir: default_data_dir(),
        label: None,
        exposure: None,
        public_hosts: Vec::new(),
        tailscale: false,
        web_dir: None,
        no_web: false,
        print_bootstrap_json: false,
    };

    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "host" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--host cannot be empty."));
                }
                parsed.host = trimmed.to_string();
            }
            FlagToken::Long { name, inline } if name == "port" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                parsed.port = match parse_port(&value, topic) {
                    Ok(port) => port,
                    Err(err) => return Err(err),
                };
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                parsed.data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, inline } if name == "label" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                parsed.label = Some(value);
            }
            FlagToken::Long { name, inline } if name == "exposure" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let exposure = match ExposureArg::parse(&value) {
                    Ok(mode) => mode,
                    Err(msg) => return Err(CliParseError::new(topic, msg)),
                };
                parsed.exposure = Some(exposure);
            }
            FlagToken::Long { name, inline } if name == "public-host" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--public-host cannot be empty."));
                }
                parsed.public_hosts.push(trimmed.to_string());
            }
            FlagToken::Long { name, inline } if name == "tailscale" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.tailscale = true;
            }
            FlagToken::Long { name, inline } if name == "web-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                parsed.web_dir = Some(expand_tilde_path(value.trim()));
            }
            FlagToken::Long { name, inline } if name == "no-web" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.no_web = true;
            }
            FlagToken::Long { name, inline } if name == "print-bootstrap-json" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.print_bootstrap_json = true;
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                return Err(CliParseError::new(
                    topic,
                    format!("Unexpected argument '{arg}'."),
                ));
            }
        }
    }

    if parsed.exposure == Some(ExposureArg::RemoteReachable) && parsed.public_hosts.is_empty() {
        return Err(CliParseError::new(
            topic,
            "--exposure remote-reachable requires at least one --public-host <host>.",
        ));
    }

    Ok(CliAction::Serve(parsed))
}

fn parse_pair(stream: &mut TokenStream) -> Result<CliAction, CliParseError> {
    let topic = HelpTopic::Pair;
    let mut parsed = PairArgs {
        label: None,
        ttl_ms: None,
        scopes: AuthScope::ALL.to_vec(),
        peer: false,
        peer_access: None,
        projects: Vec::new(),
        allow_local: false,
        allow_client_pairing: false,
        url: None,
        qr_mode: QrMode::Auto,
        json: false,
        data_dir: default_data_dir(),
    };

    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "label" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                parsed.label = Some(value);
            }
            FlagToken::Long { name, inline } if name == "ttl" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let ttl_ms = match parse_ttl_ms(&value) {
                    Ok(ms) => ms,
                    Err(msg) => return Err(CliParseError::new(topic, msg)),
                };
                parsed.ttl_ms = Some(ttl_ms);
            }
            FlagToken::Long { name, inline } if name == "scopes" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let scopes = match parse_scopes_arg(&value) {
                    Ok(list) => list,
                    Err(msg) => return Err(CliParseError::new(topic, msg)),
                };
                parsed.scopes = scopes;
            }
            FlagToken::Long { name, inline } if name == "peer" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.peer = true;
            }
            FlagToken::Long { name, inline } if name == "access" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let level = match PeerAccess::parse(value.trim()) {
                    Some(level) => level,
                    None => {
                        return Err(CliParseError::new(
                            topic,
                            "--access requires read-only, approval-required, auto-accept-edits, auto, or full-access.",
                        ));
                    }
                };
                parsed.peer_access = Some(level);
            }
            FlagToken::Long { name, inline } if name == "project" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--project cannot be empty."));
                }
                if !parsed.projects.iter().any(|existing| existing == trimmed) {
                    parsed.projects.push(trimmed.to_string());
                }
            }
            FlagToken::Long { name, inline } if name == "allow-local" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.allow_local = true;
            }
            FlagToken::Long { name, inline } if name == "allow-client-pairing" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.allow_client_pairing = true;
            }
            FlagToken::Long { name, inline } if name == "url" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                parsed.url = Some(value);
            }
            FlagToken::Long { name, inline } if name == "qr" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.qr_mode = QrMode::ForceOn;
            }
            FlagToken::Long { name, inline } if name == "no-qr" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.qr_mode = QrMode::ForceOff;
            }
            FlagToken::Long { name, inline } if name == "json" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.json = true;
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                parsed.data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                return Err(CliParseError::new(
                    topic,
                    format!("Unexpected argument '{arg}'."),
                ));
            }
        }
    }

    let peer_only_flag_set = parsed.peer_access.is_some()
        || !parsed.projects.is_empty()
        || parsed.allow_local
        || parsed.allow_client_pairing;
    if !parsed.peer && peer_only_flag_set {
        return Err(CliParseError::new(
            topic,
            "--access, --project, --allow-local, and --allow-client-pairing require --peer.",
        ));
    }

    Ok(CliAction::Pair(parsed))
}

fn parse_clients(stream: &mut TokenStream) -> Result<CliAction, CliParseError> {
    let topic = HelpTopic::Clients;
    let mut data_dir = default_data_dir();
    let mut subcommand: Option<String> = None;

    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                subcommand = Some(arg);
                break;
            }
        }
    }

    let Some(sub) = subcommand else {
        return Err(CliParseError::new(
            topic,
            "Missing clients subcommand (expected `list` or `revoke`).",
        ));
    };

    match sub.as_str() {
        "list" => parse_clients_list(stream, data_dir, topic),
        "revoke" => parse_clients_revoke(stream, data_dir, topic),
        other => Err(CliParseError::new(
            topic,
            format!("Unknown clients subcommand '{other}' (expected `list` or `revoke`)."),
        )),
    }
}

fn parse_clients_list(
    stream: &mut TokenStream,
    mut data_dir: PathBuf,
    topic: HelpTopic,
) -> Result<CliAction, CliParseError> {
    let mut json = false;
    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "json" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                json = true;
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                return Err(CliParseError::new(
                    topic,
                    format!("Unexpected argument '{arg}'."),
                ));
            }
        }
    }
    Ok(CliAction::Clients(ClientsCommand::List(ClientsListArgs {
        json,
        data_dir,
    })))
}

fn parse_clients_revoke(
    stream: &mut TokenStream,
    mut data_dir: PathBuf,
    topic: HelpTopic,
) -> Result<CliAction, CliParseError> {
    let mut revoke_all = false;
    let mut client_id: Option<String> = None;
    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "all" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                revoke_all = true;
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                if client_id.is_some() {
                    return Err(CliParseError::new(
                        topic,
                        format!("Unexpected argument '{arg}'."),
                    ));
                }
                client_id = Some(arg);
            }
        }
    }
    let target = match (revoke_all, client_id) {
        (true, Some(_)) => {
            return Err(CliParseError::new(
                topic,
                "Cannot pass both <client-id> and --all.",
            ));
        }
        (true, None) => RevokeTarget::All,
        (false, Some(id)) => {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                return Err(CliParseError::new(topic, "<client-id> cannot be empty."));
            }
            RevokeTarget::ClientId(trimmed.to_string())
        }
        (false, None) => {
            return Err(CliParseError::new(
                topic,
                "Provide <client-id> or --all to revoke.",
            ));
        }
    };
    Ok(CliAction::Clients(ClientsCommand::Revoke(
        ClientsRevokeArgs { target, data_dir },
    )))
}

fn parse_service(stream: &mut TokenStream) -> Result<CliAction, CliParseError> {
    let topic = HelpTopic::Service;
    let mut data_dir = default_data_dir();
    let mut subcommand: Option<String> = None;

    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                subcommand = Some(arg);
                break;
            }
        }
    }

    let Some(sub) = subcommand else {
        return Err(CliParseError::new(
            topic,
            "Missing service subcommand (expected install, uninstall, status, or logs).",
        ));
    };

    match sub.as_str() {
        "install" => parse_service_install(stream, data_dir, topic),
        "uninstall" => parse_service_no_args(stream, ServiceCommand::Uninstall, topic),
        "status" => parse_service_no_args(stream, ServiceCommand::Status, topic),
        "logs" => parse_service_logs(stream, data_dir, topic),
        other => Err(CliParseError::new(
            topic,
            format!(
                "Unknown service subcommand '{other}' (expected install, uninstall, status, or logs)."
            ),
        )),
    }
}

fn parse_service_install(
    stream: &mut TokenStream,
    data_dir: PathBuf,
    topic: HelpTopic,
) -> Result<CliAction, CliParseError> {
    let mut parsed = ServiceInstallArgs {
        port: None,
        host: None,
        exposure: None,
        public_hosts: Vec::new(),
        tailscale: false,
        data_dir,
        label: None,
    };
    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "port" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let port = match parse_port(&value, topic) {
                    Ok(port) => port,
                    Err(err) => return Err(err),
                };
                parsed.port = Some(port);
            }
            FlagToken::Long { name, inline } if name == "host" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--host cannot be empty."));
                }
                parsed.host = Some(trimmed.to_string());
            }
            FlagToken::Long { name, inline } if name == "exposure" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let exposure = match ExposureArg::parse(&value) {
                    Ok(mode) => mode,
                    Err(msg) => return Err(CliParseError::new(topic, msg)),
                };
                parsed.exposure = Some(exposure);
            }
            FlagToken::Long { name, inline } if name == "public-host" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--public-host cannot be empty."));
                }
                parsed.public_hosts.push(trimmed.to_string());
            }
            FlagToken::Long { name, inline } if name == "tailscale" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.tailscale = true;
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                parsed.data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, inline } if name == "label" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                parsed.label = Some(value);
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                return Err(CliParseError::new(
                    topic,
                    format!("Unexpected argument '{arg}'."),
                ));
            }
        }
    }
    if parsed.exposure == Some(ExposureArg::RemoteReachable) && parsed.public_hosts.is_empty() {
        return Err(CliParseError::new(
            topic,
            "--exposure remote-reachable requires at least one --public-host <host>.",
        ));
    }
    Ok(CliAction::Service(ServiceCommand::Install(parsed)))
}

fn parse_service_no_args(
    stream: &mut TokenStream,
    command: ServiceCommand,
    topic: HelpTopic,
) -> Result<CliAction, CliParseError> {
    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                if let Err(err) = take_value(&name, inline, stream, topic) {
                    return Err(err);
                }
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                return Err(CliParseError::new(
                    topic,
                    format!("Unexpected argument '{arg}'."),
                ));
            }
        }
    }
    Ok(CliAction::Service(command))
}

fn parse_service_logs(
    stream: &mut TokenStream,
    data_dir: PathBuf,
    topic: HelpTopic,
) -> Result<CliAction, CliParseError> {
    let mut parsed = ServiceLogsArgs {
        follow: false,
        data_dir,
    };
    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Short('f') => parsed.follow = true,
            FlagToken::Long { name, inline } if name == "follow" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.follow = true;
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                parsed.data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                return Err(CliParseError::new(
                    topic,
                    format!("Unexpected argument '{arg}'."),
                ));
            }
        }
    }
    Ok(CliAction::Service(ServiceCommand::Logs(parsed)))
}

fn parse_info(stream: &mut TokenStream) -> Result<CliAction, CliParseError> {
    let topic = HelpTopic::Info;
    let mut parsed = InfoArgs {
        json: false,
        data_dir: default_data_dir(),
    };

    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "json" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                parsed.json = true;
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                parsed.data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                return Err(CliParseError::new(
                    topic,
                    format!("Unexpected argument '{arg}'."),
                ));
            }
        }
    }

    Ok(CliAction::Info(parsed))
}

fn parse_doctor(stream: &mut TokenStream) -> Result<CliAction, CliParseError> {
    let topic = HelpTopic::Doctor;
    let mut parsed = DoctorArgs {
        port: None,
        data_dir: default_data_dir(),
    };

    while let Some(raw) = stream.next() {
        match classify_arg(raw) {
            FlagToken::Short('h') => return Ok(CliAction::Help(topic)),
            FlagToken::Long { name, inline } if name == "help" => {
                if let Err(err) = reject_inline(&name, inline, topic) {
                    return Err(err);
                }
                return Ok(CliAction::Help(topic));
            }
            FlagToken::Long { name, inline } if name == "port" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let port = match parse_port(&value, topic) {
                    Ok(port) => port,
                    Err(err) => return Err(err),
                };
                parsed.port = Some(port);
            }
            FlagToken::Long { name, inline } if name == "data-dir" => {
                let value = match take_value(&name, inline, stream, topic) {
                    Ok(val) => val,
                    Err(err) => return Err(err),
                };
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(CliParseError::new(topic, "--data-dir cannot be empty."));
                }
                parsed.data_dir = expand_tilde_path(trimmed);
            }
            FlagToken::Long { name, .. } => {
                return Err(CliParseError::new(topic, format!("Unknown flag --{name}.")));
            }
            FlagToken::Short(ch) => {
                return Err(CliParseError::new(topic, format!("Unknown flag -{ch}.")));
            }
            FlagToken::Positional(arg) => {
                return Err(CliParseError::new(
                    topic,
                    format!("Unexpected argument '{arg}'."),
                ));
            }
        }
    }

    Ok(CliAction::Doctor(parsed))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kingscode_daemon::auth_scope::AuthScope;

    use super::{
        CliAction, ClientsCommand, ExposureArg, HelpTopic, OPERATOR_SCOPES, PeerAccess, QrMode,
        READONLY_SCOPES, RevokeTarget, ServiceCommand, parse_args, parse_scopes_arg, parse_ttl_ms,
        resolve_data_dir,
    };

    fn vec_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn parses_root_and_subcommand_help_version_and_bad_args() {
        assert_eq!(
            parse_args(vec_args(&["--help"])),
            Ok(CliAction::Help(HelpTopic::Root))
        );
        assert_eq!(
            parse_args(vec_args(&["-h"])),
            Ok(CliAction::Help(HelpTopic::Root))
        );
        assert_eq!(parse_args(vec_args(&["--version"])), Ok(CliAction::Version));
        assert_eq!(parse_args(vec_args(&["-V"])), Ok(CliAction::Version));
        assert_eq!(
            parse_args(vec_args(&["serve", "--help"])),
            Ok(CliAction::Help(HelpTopic::Serve))
        );
        assert_eq!(
            parse_args(vec_args(&["pair", "--help"])),
            Ok(CliAction::Help(HelpTopic::Pair))
        );
        assert_eq!(
            parse_args(vec_args(&["clients", "--help"])),
            Ok(CliAction::Help(HelpTopic::Clients))
        );
        assert_eq!(
            parse_args(vec_args(&["clients", "list", "--help"])),
            Ok(CliAction::Help(HelpTopic::Clients))
        );
        assert_eq!(
            parse_args(vec_args(&["clients", "revoke", "--help"])),
            Ok(CliAction::Help(HelpTopic::Clients))
        );
        assert_eq!(
            parse_args(vec_args(&["service", "--help"])),
            Ok(CliAction::Help(HelpTopic::Service))
        );
        assert_eq!(
            parse_args(vec_args(&["service", "install", "--help"])),
            Ok(CliAction::Help(HelpTopic::Service))
        );
        assert_eq!(
            parse_args(vec_args(&["service", "status", "--help"])),
            Ok(CliAction::Help(HelpTopic::Service))
        );
        assert_eq!(
            parse_args(vec_args(&["info", "--help"])),
            Ok(CliAction::Help(HelpTopic::Info))
        );
        assert_eq!(
            parse_args(vec_args(&["doctor", "--help"])),
            Ok(CliAction::Help(HelpTopic::Doctor))
        );

        assert!(parse_args(vec_args(&[])).is_err());
        assert!(parse_args(vec_args(&["--bogus"])).is_err());
        assert!(parse_args(vec_args(&["unknown"])).is_err());
        assert!(parse_args(vec_args(&["serve", "--bogus"])).is_err());
        assert!(parse_args(vec_args(&["serve", "--port"])).is_err());
        assert!(parse_args(vec_args(&["serve", "--port", "99999"])).is_err());
        assert!(parse_args(vec_args(&["serve", "--tailscale=true"])).is_err());
    }

    #[test]
    fn resolves_data_dir_precedence() {
        assert_eq!(
            resolve_data_dir(
                Some("/cli/dir"),
                Some("/env/dir"),
                Some("/home/alice"),
                None
            ),
            PathBuf::from("/cli/dir")
        );
        assert_eq!(
            resolve_data_dir(None, Some("/env/dir"), Some("/home/alice"), None),
            PathBuf::from("/env/dir")
        );
        assert_eq!(
            resolve_data_dir(None, Some("~/custom"), Some("/home/alice"), None),
            PathBuf::from("/home/alice/custom")
        );
        assert_eq!(
            resolve_data_dir(None, None, Some("/home/alice"), None),
            PathBuf::from("/home/alice/.kingscode")
        );
        assert_eq!(
            resolve_data_dir(None, Some("   "), None, Some("C:/Users/alice")),
            PathBuf::from("C:/Users/alice/.kingscode")
        );
    }

    #[test]
    fn parses_serve_flags_and_enforces_remote_reachable_public_host() {
        assert!(parse_args(vec_args(&["serve", "--exposure", "remote-reachable"])).is_err());

        let action = match parse_args(vec_args(&[
            "serve",
            "--host",
            "127.0.0.1",
            "--port=4444",
            "--data-dir",
            "/var/lib/kingscode",
            "--label",
            "Prod Box",
            "--exposure",
            "remote-reachable",
            "--public-host",
            "a.example.com",
            "--public-host=b.example.com",
            "--tailscale",
            "--web-dir",
            "/srv/web",
            "--no-web",
            "--print-bootstrap-json",
        ])) {
            Ok(action) => action,
            Err(err) => panic!("unexpected parse failure: {}", err.message),
        };

        let CliAction::Serve(args) = action else {
            panic!("expected Serve action");
        };
        assert_eq!(args.host, "127.0.0.1");
        assert_eq!(args.port, 4444);
        assert_eq!(args.data_dir, PathBuf::from("/var/lib/kingscode"));
        assert_eq!(args.label.as_deref(), Some("Prod Box"));
        assert_eq!(args.exposure, Some(ExposureArg::RemoteReachable));
        assert_eq!(
            args.public_hosts,
            vec!["a.example.com".to_string(), "b.example.com".to_string()]
        );
        assert!(args.tailscale);
        assert_eq!(args.web_dir, Some(PathBuf::from("/srv/web")));
        assert!(args.no_web);
        assert!(args.print_bootstrap_json);
    }

    #[test]
    fn parses_scope_presets_and_comma_lists() {
        let owner = match parse_scopes_arg("owner") {
            Ok(scopes) => scopes,
            Err(err) => panic!("owner preset failed: {err}"),
        };
        assert_eq!(owner, AuthScope::ALL.to_vec());

        let readonly = match parse_scopes_arg("readonly") {
            Ok(scopes) => scopes,
            Err(err) => panic!("readonly preset failed: {err}"),
        };
        assert_eq!(readonly, READONLY_SCOPES.to_vec());
        assert!(readonly.contains(&AuthScope::OrchestrationRead));
        assert!(readonly.contains(&AuthScope::TerminalRead));
        assert!(readonly.contains(&AuthScope::FilesystemRead));
        assert!(readonly.contains(&AuthScope::DiagnosticsRead));
        assert!(readonly.contains(&AuthScope::AccessRead));

        let operator = match parse_scopes_arg("operator") {
            Ok(scopes) => scopes,
            Err(err) => panic!("operator preset failed: {err}"),
        };
        assert_eq!(operator, OPERATOR_SCOPES.to_vec());
        for scope in READONLY_SCOPES {
            assert!(operator.contains(&scope));
        }
        assert!(operator.contains(&AuthScope::OrchestrationOperate));
        assert!(operator.contains(&AuthScope::TerminalOperate));
        assert!(operator.contains(&AuthScope::FilesystemWrite));
        assert!(operator.contains(&AuthScope::SourceControlWrite));
        assert!(operator.contains(&AuthScope::PreviewOperate));
        assert!(!operator.contains(&AuthScope::AccessWrite));
        assert!(!operator.contains(&AuthScope::ProvidersManage));
        assert!(!operator.contains(&AuthScope::EnvironmentMaintain));
        assert!(!operator.contains(&AuthScope::SettingsWrite));

        let custom = match parse_scopes_arg("filesystem:read, orchestration:read, filesystem:read")
        {
            Ok(scopes) => scopes,
            Err(err) => panic!("custom scopes failed: {err}"),
        };
        assert_eq!(
            custom,
            vec![AuthScope::OrchestrationRead, AuthScope::FilesystemRead]
        );
        assert!(parse_scopes_arg("unknown:scope").is_err());
        assert!(parse_scopes_arg("orchestration:read,").is_err());
        assert!(parse_scopes_arg("   ").is_err());
    }

    #[test]
    fn parses_ttl_durations_and_enforces_24h_max() {
        assert_eq!(parse_ttl_ms("90s"), Ok(90_000));
        assert_eq!(parse_ttl_ms("10m"), Ok(600_000));
        assert_eq!(parse_ttl_ms("1h"), Ok(3_600_000));
        assert_eq!(parse_ttl_ms("24h"), Ok(86_400_000));
        assert_eq!(parse_ttl_ms("1d"), Ok(86_400_000));
        assert!(parse_ttl_ms("25h").is_err());
        assert!(parse_ttl_ms("2d").is_err());
        assert!(parse_ttl_ms("0s").is_err());
        assert!(parse_ttl_ms("0m").is_err());
        assert!(parse_ttl_ms("-5m").is_err());
        assert!(parse_ttl_ms("10x").is_err());
        assert!(parse_ttl_ms("").is_err());
        assert!(parse_ttl_ms("m").is_err());
    }

    #[test]
    fn parses_peer_pair_flags_and_rejects_them_without_peer() {
        let peer = match parse_args(vec_args(&[
            "pair",
            "--peer",
            "--access",
            "auto",
            "--project",
            "alpha",
            "--project",
            " beta ",
            "--project",
            "alpha",
            "--allow-local",
            "--allow-client-pairing",
            "--url",
            "http://127.0.0.1:4773",
        ])) {
            Ok(CliAction::Pair(args)) => args,
            other => panic!("unexpected peer pair parse: {other:?}"),
        };
        assert!(peer.peer);
        assert_eq!(peer.peer_access, Some(PeerAccess::Auto));
        assert_eq!(peer.projects, vec!["alpha".to_string(), "beta".to_string()]);
        assert!(peer.allow_local);
        assert!(peer.allow_client_pairing);

        let defaults = match parse_args(vec_args(&["pair", "--peer"])) {
            Ok(CliAction::Pair(args)) => args,
            other => panic!("unexpected peer default parse: {other:?}"),
        };
        assert_eq!(defaults.peer_access, None);
        assert!(defaults.projects.is_empty());
        assert!(!defaults.allow_local);
        assert!(!defaults.allow_client_pairing);

        assert!(parse_args(vec_args(&["pair", "--peer", "--access", "owner"])).is_err());
        assert!(parse_args(vec_args(&["pair", "--peer", "--project", "  "])).is_err());
        assert!(parse_args(vec_args(&["pair", "--access", "read-only"])).is_err());
        assert!(parse_args(vec_args(&["pair", "--project", "alpha"])).is_err());
        assert!(parse_args(vec_args(&["pair", "--allow-local"])).is_err());
        assert!(parse_args(vec_args(&["pair", "--allow-client-pairing"])).is_err());
    }

    #[test]
    fn parses_pair_clients_service_info_and_doctor_subcommands() {
        let pair = match parse_args(vec_args(&[
            "pair",
            "--label",
            "Phone",
            "--ttl",
            "1h",
            "--scopes",
            "readonly",
            "--peer",
            "--url",
            "https://box.tailnet.ts.net",
            "--no-qr",
            "--json",
            "--data-dir",
            "/tmp/kc",
        ])) {
            Ok(CliAction::Pair(args)) => args,
            Ok(other) => panic!("expected Pair, got {other:?}"),
            Err(err) => panic!("pair parse failed: {}", err.message),
        };
        assert_eq!(pair.label.as_deref(), Some("Phone"));
        assert_eq!(pair.ttl_ms, Some(3_600_000));
        assert_eq!(pair.scopes, READONLY_SCOPES.to_vec());
        assert!(pair.peer);
        assert_eq!(pair.url.as_deref(), Some("https://box.tailnet.ts.net"));
        assert_eq!(pair.qr_mode, QrMode::ForceOff);
        assert!(pair.json);
        assert_eq!(pair.data_dir, PathBuf::from("/tmp/kc"));

        assert!(matches!(
            parse_args(vec_args(&["clients", "list", "--json"])),
            Ok(CliAction::Clients(ClientsCommand::List(_)))
        ));
        let revoke = match parse_args(vec_args(&[
            "clients",
            "revoke",
            "--all",
            "--data-dir",
            "/d",
        ])) {
            Ok(CliAction::Clients(ClientsCommand::Revoke(args))) => args,
            other => panic!("unexpected clients revoke parse: {other:?}"),
        };
        assert_eq!(revoke.target, RevokeTarget::All);
        assert_eq!(revoke.data_dir, PathBuf::from("/d"));
        assert!(parse_args(vec_args(&["clients", "revoke"])).is_err());
        assert!(parse_args(vec_args(&["clients", "revoke", "abc", "--all"])).is_err());

        let install = match parse_args(vec_args(&[
            "service",
            "install",
            "--port",
            "3774",
            "--exposure",
            "lan",
            "--tailscale",
            "--data-dir",
            "/srv/kc",
            "--label",
            "Home Server",
        ])) {
            Ok(CliAction::Service(ServiceCommand::Install(args))) => args,
            other => panic!("unexpected service install parse: {other:?}"),
        };
        assert_eq!(install.port, Some(3774));
        assert_eq!(install.exposure, Some(ExposureArg::Lan));
        assert!(install.tailscale);

        assert!(
            parse_args(vec_args(&[
                "service",
                "install",
                "--exposure",
                "remote-reachable"
            ]))
            .is_err()
        );

        let logs = match parse_args(vec_args(&["service", "logs", "-f"])) {
            Ok(CliAction::Service(ServiceCommand::Logs(args))) => args,
            other => panic!("unexpected service logs parse: {other:?}"),
        };
        assert!(logs.follow);

        assert!(matches!(
            parse_args(vec_args(&["info", "--json", "--data-dir", "/tmp/i"])),
            Ok(CliAction::Info(_))
        ));
        assert!(matches!(
            parse_args(vec_args(&[
                "doctor",
                "--port",
                "3773",
                "--data-dir",
                "/tmp/d"
            ])),
            Ok(CliAction::Doctor(_))
        ));
    }
}
