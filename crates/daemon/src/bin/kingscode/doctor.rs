//! Implementation of `kingscode doctor`: verifies hard prerequisites (writable
//! data directory, port available or held by our daemon, `git` present) and prints
//! informational checks (agent CLIs, Tailscale, Linux linger, service installed).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

use kingscode_daemon::exposure::find_tailscale_binary;
use serde_json::Value;
use url::Url;

use crate::args::{DEFAULT_SERVE_PORT, DoctorArgs};
use crate::runtime_files::DaemonHttpClient;
use crate::service::installed_service_path;

const AGENT_CLIS: [&str; 4] = ["claude", "codex", "gemini", "opencode"];

fn find_executable_on_path(binary_name: &str) -> Option<PathBuf> {
    let Some(path_var) = std::env::var_os("PATH") else {
        return None;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary_name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe_candidate = dir.join(format!("{binary_name}.exe"));
            if is_executable_file(&exe_candidate) {
                return Some(exe_candidate);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn check_git() -> bool {
    match Command::new("git").arg("--version").output() {
        Ok(output) if output.status.success() => {
            let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
            println!("✓ git: {version}");
            true
        }
        Ok(output) => {
            println!("✗ git: exited with status {}", output.status);
            false
        }
        Err(err) => {
            println!("✗ git: not found ({err})");
            false
        }
    }
}

fn check_agent_clis() {
    for cli in AGENT_CLIS {
        match find_executable_on_path(cli) {
            Some(path) => println!("✓ agent CLI `{cli}`: {}", path.display()),
            None => println!("✗ agent CLI `{cli}`: not found on PATH (optional)"),
        }
    }
}

fn check_tailscale() {
    let Some(binary) = find_tailscale_binary() else {
        println!("✗ tailscale: not installed (optional)");
        return;
    };

    match Command::new(&binary).args(["status", "--json"]).output() {
        Ok(output) if output.status.success() => {
            let parsed: Result<Value, _> = serde_json::from_slice(&output.stdout);
            match parsed {
                Ok(json) => {
                    let backend_state = match json.get("BackendState").and_then(Value::as_str) {
                        Some(state) => state,
                        None => "Unknown",
                    };
                    let dns_name = json
                        .get("Self")
                        .and_then(|node| node.get("DNSName"))
                        .and_then(Value::as_str)
                        .map(|raw| raw.trim_end_matches('.'))
                        .filter(|raw| !raw.is_empty());

                    if backend_state == "Running" {
                        match dns_name {
                            Some(dns) => println!("✓ tailscale: logged in ({dns})"),
                            None => println!(
                                "✓ tailscale: logged in (MagicDNS disabled or unavailable)"
                            ),
                        }
                    } else {
                        println!(
                            "✗ tailscale: installed, state={backend_state} (not logged in / stopped)"
                        );
                    }
                }
                Err(_) => {
                    println!("✓ tailscale: installed ({})", binary.display());
                }
            }
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if stderr.is_empty() {
                println!(
                    "✗ tailscale: `tailscale status` exited with {}",
                    output.status
                );
            } else {
                println!("✗ tailscale: {stderr}");
            }
        }
        Err(err) => {
            println!("✗ tailscale: failed to run `tailscale status` ({err})");
        }
    }
}

fn endpoint_uses_port(endpoints: &[Value], port: u16) -> bool {
    endpoints.iter().any(|endpoint| {
        if endpoint.get("status").and_then(Value::as_str) != Some("available") {
            return false;
        }
        let reachability = endpoint.get("reachability").and_then(Value::as_str);
        if !matches!(reachability, Some("loopback" | "lan")) {
            return false;
        }
        let Some(raw_url) = endpoint.get("httpBaseUrl").and_then(Value::as_str) else {
            return false;
        };
        match Url::parse(raw_url) {
            Ok(parsed) => parsed.port_or_known_default() == Some(port),
            Err(_) => false,
        }
    })
}

async fn check_port(data_dir: &Path, explicit_port: Option<u16>) -> bool {
    let mut configured_port = match explicit_port {
        Some(port) => port,
        None => DEFAULT_SERVE_PORT,
    };

    if let Ok(client) = DaemonHttpClient::connect(data_dir)
        && client.probe_health().await
    {
        let daemon_port = client.info().port;
        if explicit_port.is_none() {
            configured_port = daemon_port;
        }
        if daemon_port == configured_port {
            println!(
                "✓ port {configured_port}: held by running KingsCode daemon (pid {})",
                client.info().pid
            );
            return true;
        }
        if let Ok(payload) = client.get_json("/api/exposure/endpoints").await
            && let Some(endpoints) = payload.get("endpoints").and_then(Value::as_array)
            && endpoint_uses_port(endpoints, configured_port)
        {
            println!(
                "✓ port {configured_port}: held by running KingsCode daemon (pid {})",
                client.info().pid
            );
            return true;
        }
    }

    match TcpListener::bind(("127.0.0.1", configured_port)) {
        Ok(listener) => {
            drop(listener);
            println!("✓ port {configured_port}: available");
            true
        }
        Err(err) => {
            println!("✗ port {configured_port}: in use by another process ({err})");
            false
        }
    }
}

fn check_data_dir_writable(data_dir: &Path) -> bool {
    if !data_dir.exists()
        && let Err(err) = fs::create_dir_all(data_dir)
    {
        println!("✗ data dir {}: cannot create ({err})", data_dir.display());
        return false;
    }

    let probe_path = data_dir.join(format!(".kingscode-doctor-probe-{}", std::process::id()));
    let write_res = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&probe_path)
        .and_then(|mut file| file.write_all(b"ok"));

    match write_res {
        Ok(()) => {
            let _ = fs::remove_file(&probe_path);
            println!("✓ data dir {}: writable", data_dir.display());
            true
        }
        Err(err) => {
            let _ = fs::remove_file(&probe_path);
            println!("✗ data dir {}: not writable ({err})", data_dir.display());
            false
        }
    }
}

fn check_service_installed() {
    match installed_service_path() {
        Some(path) => println!("✓ service: installed ({})", path.display()),
        None => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            println!("✗ service: not installed (run `kingscode service install`) (optional)");
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            println!("✗ service: not supported on this platform (optional)");
        }
    }
}

#[cfg(target_os = "linux")]
fn check_linux_linger() {
    let user = match std::env::var("USER") {
        Ok(val) if !val.trim().is_empty() => val,
        _ => match Command::new("whoami").output() {
            Ok(out) if out.status.success() => {
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            }
            _ => String::new(),
        },
    };
    if user.is_empty() {
        println!("✗ systemd linger: could not determine current user (optional)");
        return;
    }
    match Command::new("loginctl")
        .args(["show-user", &user, "-p", "Linger"])
        .output()
    {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            if text.trim().eq_ignore_ascii_case("Linger=yes") {
                println!("✓ systemd linger: enabled for {user}");
            } else {
                println!(
                    "✗ systemd linger: disabled for {user} (run: sudo loginctl enable-linger {user}) (optional)"
                );
            }
        }
        Ok(output) => {
            println!(
                "✗ systemd linger: loginctl exited with {} (optional)",
                output.status
            );
        }
        Err(err) => {
            println!("✗ systemd linger: could not run loginctl ({err}) (optional)");
        }
    }
}

/// Runs `kingscode doctor`, returning 0 when all hard checks pass (`data_dir`, port, `git`).
pub async fn run(args: DoctorArgs) -> i32 {
    let data_dir_ok = check_data_dir_writable(&args.data_dir);
    let port_ok = check_port(&args.data_dir, args.port).await;
    let git_ok = check_git();

    check_agent_clis();
    check_tailscale();
    #[cfg(target_os = "linux")]
    check_linux_linger();
    check_service_installed();

    if data_dir_ok && port_ok && git_ok {
        0
    } else {
        1
    }
}
