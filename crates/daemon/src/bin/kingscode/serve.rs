//! Foreground `kingscode serve` daemon runner.
//!
//! Validates loopback-only `--host`, checks for an already-running daemon via
//! `runtime.json`, selects the loopback port (using ephemeral port `0` when the
//! effective exposure is `lan` so `exposure.rs`'s `0.0.0.0:<port>` listener does
//! not collide on Linux), starts [`DaemonHandle`], applies `--exposure` and
//! `--tailscale`, writes `<data-dir>/runtime.json` with mode `0600`, optionally
//! emits one `--print-bootstrap-json` stdout line, and cleans up on SIGINT/SIGTERM.

use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kingscode_daemon::auth::AuthContext;
use kingscode_daemon::auth_http::{CreatePairingTokenInput, create_pairing_token};
use kingscode_daemon::auth_scope::AuthScope;
use kingscode_daemon::exposure::{
    ExposureMode, apply_exposure_mode, dispatch as dispatch_exposure,
};
use kingscode_daemon::web_ui::resolve_default_web_dir;
use kingscode_daemon::{DaemonConfig, DaemonHandle, DaemonState, MachineKind};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::args::{ExposureArg, ServeArgs};
use crate::runtime_files::{
    DaemonHttpClient, RuntimeFile, read_persisted_environment_meta, read_runtime_file,
    remove_runtime_file, write_runtime_file,
};

const BOOTSTRAP_PAIRING_TTL_MS: i64 = 5 * 60 * 1_000;

/// Parses `--host` and enforces that the primary daemon listener is always loopback.
pub fn parse_loopback_bind_ip(raw: &str) -> Result<IpAddr, String> {
    let trimmed = raw.trim();
    let ip = if trimmed.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        match trimmed.parse::<IpAddr>() {
            Ok(ip) => ip,
            Err(_) => {
                return Err(format!(
                    "Invalid --host IP address '{raw}'; expected a loopback IP such as 127.0.0.1 or ::1."
                ));
            }
        }
    };
    if !ip.is_loopback() {
        return Err(format!(
            "Invalid --host '{raw}': the main listener must bind a loopback address (such as 127.0.0.1 or ::1). \
             To accept LAN connections, keep a loopback --host and pass `--exposure lan`."
        ));
    }
    Ok(ip)
}

/// Computes the effective exposure mode before binding the loopback listener so LAN mode can
/// bind loopback on port 0 and avoid colliding with `exposure.rs`'s `0.0.0.0:<port>` listener.
pub fn resolve_effective_exposure(
    cli_exposure: Option<ExposureArg>,
    has_public_hosts: bool,
    persisted_mode: Option<&str>,
) -> ExposureMode {
    if let Some(requested) = cli_exposure {
        return requested.to_exposure_mode();
    }
    let persisted = match persisted_mode {
        Some(raw) => ExposureMode::from_db_str(raw),
        None => ExposureMode::LocalOnly,
    };
    if has_public_hosts && persisted == ExposureMode::LocalOnly {
        ExposureMode::RemoteReachable
    } else {
        persisted
    }
}

/// Computes the primary loopback bind socket address.
///
/// In `lan` mode, `exposure.rs` binds `0.0.0.0:<lan_port>`, which collides on Linux with a
/// loopback listener on the same port. Binding loopback on port `0` gives the daemon an
/// ephemeral loopback control port while reserving `--port` for the LAN listener.
pub fn resolve_loopback_bind_addr(
    bind_ip: IpAddr,
    port: u16,
    effective_exposure: ExposureMode,
) -> SocketAddr {
    if effective_exposure == ExposureMode::Lan {
        SocketAddr::new(bind_ip, 0)
    } else {
        SocketAddr::new(bind_ip, port)
    }
}

/// Resolves the static Web UI directory: `--no-web` disables it, `--web-dir` uses that path,
/// otherwise falls back to [`resolve_default_web_dir`].
pub fn resolve_web_dir(no_web: bool, explicit_web_dir: Option<&Path>) -> Option<PathBuf> {
    if no_web {
        return None;
    }
    if let Some(dir) = explicit_web_dir {
        return Some(dir.to_path_buf());
    }
    resolve_default_web_dir()
}

async fn check_already_running(data_dir: &Path) -> Option<u32> {
    let existing = match read_runtime_file(data_dir) {
        Ok(info) => info,
        Err(_) => return None,
    };
    let pid = existing.pid;
    let client = match DaemonHttpClient::from_runtime(existing) {
        Ok(client) => client,
        Err(_) => return None,
    };
    if client.probe_health().await {
        Some(pid)
    } else {
        None
    }
}

async fn print_ready_summary_to_stderr(state: &Arc<DaemonState>, data_dir: &Path, http_url: &str) {
    eprintln!("KingsCode daemon listening:");
    eprintln!("  Environment ID: {}", state.environment_id);
    eprintln!("  Label:          {}", state.environment_label);
    eprintln!("  Data directory: {}", data_dir.display());
    eprintln!("  Local URL:      {http_url}");

    if let Ok(payload) =
        dispatch_exposure(state, "exposure.advertised_endpoints", Value::Null).await
        && let Some(endpoints) = payload.get("endpoints").and_then(Value::as_array)
    {
        for endpoint in endpoints {
            let reachability = match endpoint.get("reachability").and_then(Value::as_str) {
                Some(value) => value,
                None => "unknown",
            };
            let status = match endpoint.get("status").and_then(Value::as_str) {
                Some(value) => value,
                None => "unknown",
            };
            if reachability == "loopback" || status != "available" {
                continue;
            }
            if let Some(url) = endpoint.get("httpBaseUrl").and_then(Value::as_str) {
                let label = match endpoint.get("label").and_then(Value::as_str) {
                    Some(value) => value,
                    None => reachability,
                };
                eprintln!("  {label}: {url}");
            }
        }
    }

    eprintln!(
        "Next step: run `kingscode pair --data-dir {}` (or `kingscode pair` for default data dir).",
        data_dir.display()
    );
}

async fn wait_for_shutdown_signal() {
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
}

/// Runs `kingscode serve`, returning the process exit code.
pub async fn run(args: ServeArgs) -> i32 {
    let bind_ip = match parse_loopback_bind_ip(&args.host) {
        Ok(ip) => ip,
        Err(msg) => {
            eprintln!("Error: {msg}");
            return 2;
        }
    };

    if args.exposure == Some(ExposureArg::RemoteReachable) && args.public_hosts.is_empty() {
        eprintln!("Error: --exposure remote-reachable requires at least one --public-host <host>.");
        return 2;
    }

    if let Some(existing_pid) = check_already_running(&args.data_dir).await {
        eprintln!("Error: KingsCode is already running, pid {existing_pid}.");
        return 1;
    }

    let persisted_meta = read_persisted_environment_meta(&args.data_dir).await;
    let effective_exposure = resolve_effective_exposure(
        args.exposure,
        !args.public_hosts.is_empty(),
        persisted_meta
            .as_ref()
            .map(|meta| meta.exposure_mode.as_str()),
    );

    let bind_addr = resolve_loopback_bind_addr(bind_ip, args.port, effective_exposure);
    let listener = match TcpListener::bind(bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("Error: Failed to bind {bind_addr}: {err}");
            return 1;
        }
    };
    let actual_local_ip = match listener.local_addr() {
        Ok(addr) => addr.ip(),
        Err(_) => bind_ip,
    };

    let mut config = DaemonConfig::new(args.data_dir.clone(), env!("CARGO_PKG_VERSION"));
    config.machine_kind = MachineKind::Server;
    config.label = args.label.clone();
    config.public_hosts = args.public_hosts.clone();
    config.web_dir = resolve_web_dir(args.no_web, args.web_dir.as_deref());

    let daemon = match DaemonHandle::start(listener, config).await {
        Ok(handle) => handle,
        Err(err) => {
            eprintln!("Error: Failed to start KingsCode daemon: {err}");
            return 1;
        }
    };
    let state = daemon.state();

    if effective_exposure == ExposureMode::Lan {
        if let Err(err) = apply_exposure_mode(state, ExposureMode::Lan, Some(args.port)).await {
            eprintln!("Error: {err}");
            daemon.shutdown().await;
            return 1;
        }
    } else if let Some(requested) = args.exposure
        && let Err(err) = apply_exposure_mode(state, requested.to_exposure_mode(), None).await
    {
        eprintln!("Error: {err}");
        daemon.shutdown().await;
        return 1;
    }

    if args.tailscale
        && let Err(err) = dispatch_exposure(
            state,
            "exposure.set_tailscale_serve",
            json!({ "enabled": true }),
        )
        .await
    {
        eprintln!("Error: Failed to enable Tailscale Serve: {}", err.message);
        daemon.shutdown().await;
        return 1;
    }

    let bootstrap = daemon.bootstrap();
    let http_url = match actual_local_ip {
        IpAddr::V6(v6) => format!("http://[{v6}]:{}", state.port),
        IpAddr::V4(_) => bootstrap.http_url.clone(),
    };
    let runtime_file = RuntimeFile {
        pid: std::process::id(),
        version: state.app_version.clone(),
        environment_id: state.environment_id.clone(),
        label: state.environment_label.clone(),
        port: state.port,
        http_url: http_url.clone(),
        token: bootstrap.token,
    };
    if let Err(err) = write_runtime_file(&args.data_dir, &runtime_file) {
        eprintln!("Error: {err}");
        remove_runtime_file(&args.data_dir);
        daemon.shutdown().await;
        return 1;
    }

    if args.print_bootstrap_json {
        let owner_scopes: Vec<String> = AuthScope::ALL
            .into_iter()
            .map(|scope| scope.as_str().to_string())
            .collect();
        let created = match create_pairing_token(
            state,
            &AuthContext::owner(),
            CreatePairingTokenInput {
                label: Some("Bootstrap".to_string()),
                scopes: Some(owner_scopes),
                access: None,
                purpose: None,
                ttl_ms: Some(BOOTSTRAP_PAIRING_TTL_MS),
            },
        )
        .await
        {
            Ok(token) => token,
            Err(err) => {
                eprintln!("Error: Failed to mint bootstrap pairing token: {err:?}");
                remove_runtime_file(&args.data_dir);
                daemon.shutdown().await;
                return 1;
            }
        };

        let line = json!({
            "ready": true,
            "version": state.app_version,
            "environmentId": state.environment_id,
            "label": state.environment_label,
            "port": state.port,
            "httpUrl": http_url,
            "pairingCode": created.credential,
            "pairingExpiresAt": created.expires_at,
        });
        println!("{line}");
        let _ = io::stdout().flush();
    }

    print_ready_summary_to_stderr(state, &args.data_dir, &http_url).await;

    wait_for_shutdown_signal().await;

    remove_runtime_file(&args.data_dir);
    daemon.shutdown().await;
    0
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::path::PathBuf;

    use kingscode_daemon::exposure::ExposureMode;

    use crate::args::ExposureArg;

    use super::{
        parse_loopback_bind_ip, resolve_effective_exposure, resolve_loopback_bind_addr,
        resolve_web_dir,
    };

    #[test]
    fn host_parsing_accepts_loopback_and_rejects_non_loopback_with_lan_hint() {
        assert_eq!(
            parse_loopback_bind_ip("127.0.0.1"),
            Ok(IpAddr::V4(Ipv4Addr::LOCALHOST))
        );
        assert_eq!(
            parse_loopback_bind_ip("localhost"),
            Ok(IpAddr::V4(Ipv4Addr::LOCALHOST))
        );
        assert_eq!(
            parse_loopback_bind_ip("::1"),
            Ok(IpAddr::V6(Ipv6Addr::LOCALHOST))
        );
        assert_eq!(
            parse_loopback_bind_ip("127.0.0.2"),
            Ok(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)))
        );

        let err_zero = match parse_loopback_bind_ip("0.0.0.0") {
            Ok(_) => panic!("expected 0.0.0.0 to be rejected"),
            Err(msg) => msg,
        };
        assert!(err_zero.contains("--exposure lan"));

        let err_lan = match parse_loopback_bind_ip("192.168.1.50") {
            Ok(_) => panic!("expected LAN IP to be rejected"),
            Err(msg) => msg,
        };
        assert!(err_lan.contains("--exposure lan"));

        assert!(parse_loopback_bind_ip("::").is_err());
        assert!(parse_loopback_bind_ip("not-an-ip").is_err());
    }

    #[test]
    fn effective_exposure_and_loopback_port_avoid_lan_port_clash() {
        assert_eq!(
            resolve_effective_exposure(None, false, None),
            ExposureMode::LocalOnly
        );
        assert_eq!(
            resolve_effective_exposure(None, false, Some("lan")),
            ExposureMode::Lan
        );
        assert_eq!(
            resolve_effective_exposure(Some(ExposureArg::LocalOnly), false, Some("lan")),
            ExposureMode::LocalOnly
        );
        assert_eq!(
            resolve_effective_exposure(None, true, Some("local-only")),
            ExposureMode::RemoteReachable
        );

        let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert_eq!(
            resolve_loopback_bind_addr(loopback, 3773, ExposureMode::Lan),
            SocketAddr::new(loopback, 0)
        );
        assert_eq!(
            resolve_loopback_bind_addr(loopback, 3773, ExposureMode::LocalOnly),
            SocketAddr::new(loopback, 3773)
        );
        assert_eq!(
            resolve_loopback_bind_addr(loopback, 3773, ExposureMode::RemoteReachable),
            SocketAddr::new(loopback, 3773)
        );
    }

    #[test]
    fn resolve_web_dir_respects_no_web_and_explicit_dir() {
        assert_eq!(
            resolve_web_dir(true, Some(&PathBuf::from("/tmp/web"))),
            None
        );
        assert_eq!(
            resolve_web_dir(false, Some(&PathBuf::from("/tmp/web"))),
            Some(PathBuf::from("/tmp/web"))
        );
    }
}
