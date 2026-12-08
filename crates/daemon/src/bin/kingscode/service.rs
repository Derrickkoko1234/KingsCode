//! Background service management (`kingscode service install|uninstall|status|logs`)
//! for Linux (`systemd --user`) and macOS (`launchd`).

use std::fmt::Write as _;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::fs;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::process::Command;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::Duration;

use crate::args::{ExposureArg, ServiceCommand, ServiceInstallArgs};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::runtime_files::DaemonHttpClient;
use crate::serve::parse_loopback_bind_ip;

#[cfg(target_os = "linux")]
const SYSTEMD_UNIT_NAME: &str = "kingscode.service";

#[cfg(target_os = "macos")]
const LAUNCHD_LABEL: &str = "com.kingscode.daemon";

#[cfg(target_os = "macos")]
const LAUNCHD_PLIST_NAME: &str = "com.kingscode.daemon.plist";

#[cfg(any(target_os = "linux", target_os = "macos"))]
const HEALTH_WAIT_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(any(target_os = "linux", target_os = "macos"))]
const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Returns the installed user service definition path if a service file exists on this platform.
pub fn installed_service_path() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        match linux_unit_path() {
            Ok(path) if path.is_file() => Some(path),
            _ => None,
        }
    }
    #[cfg(target_os = "macos")]
    {
        match macos_plist_path() {
            Ok(path) if path.is_file() => Some(path),
            _ => None,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// Builds the `serve ...` argument vector passed to the daemon executable by the service unit.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
pub fn build_serve_args(args: &ServiceInstallArgs, resolved_data_dir: &Path) -> Vec<String> {
    let mut out = vec!["serve".to_string()];
    if let Some(ref host) = args.host {
        out.push("--host".to_string());
        out.push(host.clone());
    }
    if let Some(port) = args.port {
        out.push("--port".to_string());
        out.push(port.to_string());
    }
    out.push("--data-dir".to_string());
    out.push(resolved_data_dir.display().to_string());
    if let Some(ref label) = args.label {
        out.push("--label".to_string());
        out.push(label.clone());
    }
    if let Some(exposure) = args.exposure {
        out.push("--exposure".to_string());
        out.push(exposure.as_str().to_string());
    }
    for host in &args.public_hosts {
        out.push("--public-host".to_string());
        out.push(host.clone());
    }
    if args.tailscale {
        out.push("--tailscale".to_string());
    }
    out
}

/// Quotes and escapes a single argument for systemd `ExecStart=` / `Environment=` lines.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn escape_systemd_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '"' | '\'' | '\\' | '$' | ';'));
    let mut out = String::with_capacity(arg.len() + 4);
    if needs_quotes {
        out.push('"');
    }
    for ch in arg.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            _ => out.push(ch),
        }
    }
    if needs_quotes {
        out.push('"');
    }
    out
}

/// Renders the Linux `systemd --user` unit file contents for `kingscode.service`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn render_systemd_unit(
    exe_path: &Path,
    serve_args: &[String],
    path_env: Option<&str>,
) -> String {
    let mut exec_parts = Vec::with_capacity(serve_args.len() + 1);
    exec_parts.push(escape_systemd_arg(&exe_path.display().to_string()));
    for arg in serve_args {
        exec_parts.push(escape_systemd_arg(arg));
    }
    let exec_start = exec_parts.join(" ");

    let mut unit = String::new();
    let _ = writeln!(unit, "[Unit]");
    let _ = writeln!(unit, "Description=KingsCode Daemon");
    let _ = writeln!(unit, "After=network-online.target");
    let _ = writeln!(unit);
    let _ = writeln!(unit, "[Service]");
    let _ = writeln!(unit, "Type=simple");
    let _ = writeln!(unit, "ExecStart={exec_start}");
    let _ = writeln!(unit, "Restart=on-failure");
    let _ = writeln!(unit, "RestartSec=3");
    if let Some(path_value) = path_env
        && !path_value.trim().is_empty()
    {
        let env_assignment = escape_systemd_arg(&format!("PATH={path_value}"));
        let _ = writeln!(unit, "Environment={env_assignment}");
    }
    let _ = writeln!(unit);
    let _ = writeln!(unit, "[Install]");
    let _ = writeln!(unit, "WantedBy=default.target");
    unit
}

/// Escapes XML special characters for LaunchAgent `.plist` string elements.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn escape_xml(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// Returns `<data_dir>/logs/daemon.log`, where macOS `launchd` writes daemon stdout/stderr.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn macos_log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("daemon.log")
}

/// Renders the macOS LaunchAgent `.plist` contents for `com.kingscode.daemon`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn render_launchd_plist(
    exe_path: &Path,
    serve_args: &[String],
    data_dir: &Path,
    path_env: Option<&str>,
) -> String {
    let log_path = macos_log_path(data_dir);
    let log_escaped = escape_xml(&log_path.display().to_string());

    let mut plist = String::new();
    let _ = writeln!(plist, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        plist,
        r#"<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">"#
    );
    let _ = writeln!(plist, r#"<plist version="1.0">"#);
    let _ = writeln!(plist, "<dict>");
    let _ = writeln!(plist, "  <key>Label</key>");
    let _ = writeln!(plist, "  <string>com.kingscode.daemon</string>");
    let _ = writeln!(plist, "  <key>ProgramArguments</key>");
    let _ = writeln!(plist, "  <array>");
    let _ = writeln!(
        plist,
        "    <string>{}</string>",
        escape_xml(&exe_path.display().to_string())
    );
    for arg in serve_args {
        let _ = writeln!(plist, "    <string>{}</string>", escape_xml(arg));
    }
    let _ = writeln!(plist, "  </array>");
    let _ = writeln!(plist, "  <key>RunAtLoad</key>");
    let _ = writeln!(plist, "  <true/>");
    let _ = writeln!(plist, "  <key>KeepAlive</key>");
    let _ = writeln!(plist, "  <true/>");
    let _ = writeln!(plist, "  <key>StandardOutPath</key>");
    let _ = writeln!(plist, "  <string>{log_escaped}</string>");
    let _ = writeln!(plist, "  <key>StandardErrorPath</key>");
    let _ = writeln!(plist, "  <string>{log_escaped}</string>");
    if let Some(path_value) = path_env
        && !path_value.trim().is_empty()
    {
        let _ = writeln!(plist, "  <key>EnvironmentVariables</key>");
        let _ = writeln!(plist, "  <dict>");
        let _ = writeln!(plist, "    <key>PATH</key>");
        let _ = writeln!(plist, "    <string>{}</string>", escape_xml(path_value));
        let _ = writeln!(plist, "  </dict>");
    }
    let _ = writeln!(plist, "</dict>");
    let _ = writeln!(plist, "</plist>");
    plist
}

/// Validates `service install` flags before writing unit/plist files.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
pub fn validate_install_args(args: &ServiceInstallArgs) -> Result<(), String> {
    if let Some(ref host) = args.host
        && let Err(msg) = parse_loopback_bind_ip(host)
    {
        return Err(msg);
    }
    if args.exposure == Some(ExposureArg::RemoteReachable) && args.public_hosts.is_empty() {
        return Err(
            "--exposure remote-reachable requires at least one --public-host <host>.".to_string(),
        );
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn absolutize_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(path),
        Err(_) => path.to_path_buf(),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn current_exe_absolute() -> Result<PathBuf, String> {
    let exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => {
            return Err(format!(
                "Failed to determine current executable path: {err}"
            ));
        }
    };
    match fs::canonicalize(&exe) {
        Ok(canon) => Ok(canon),
        Err(_) => Ok(absolutize_path(&exe)),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn current_path_env() -> Option<String> {
    std::env::var_os("PATH").map(|val| val.to_string_lossy().into_owned())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_command_checked(program: &str, args: &[&str]) -> Result<(), String> {
    let output = match Command::new(program).args(args).output() {
        Ok(out) => out,
        Err(err) => return Err(format!("Failed to execute `{program}`: {err}")),
    };
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exited with status {}", output.status)
    };
    Err(format!("`{program} {}` failed: {detail}", args.join(" ")))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn wait_for_healthy_daemon(data_dir: &Path) -> bool {
    let deadline = tokio::time::Instant::now() + HEALTH_WAIT_TIMEOUT;
    loop {
        if let Ok(client) = DaemonHttpClient::connect(data_dir)
            && client.probe_health().await
        {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(remaining.min(HEALTH_POLL_INTERVAL)).await;
    }
}

#[cfg(target_os = "linux")]
fn linux_unit_path() -> Result<PathBuf, String> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg)
            .join("systemd")
            .join("user")
            .join(SYSTEMD_UNIT_NAME));
    }
    let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) else {
        return Err("Cannot locate ~/.config/systemd/user: HOME is not set.".to_string());
    };
    Ok(PathBuf::from(home)
        .join(".config")
        .join("systemd")
        .join("user")
        .join(SYSTEMD_UNIT_NAME))
}

#[cfg(target_os = "linux")]
async fn run_linux(command: ServiceCommand) -> i32 {
    match command {
        ServiceCommand::Install(args) => {
            if let Err(msg) = validate_install_args(&args) {
                eprintln!("Error: {msg}");
                return 2;
            }
            let exe = match current_exe_absolute() {
                Ok(path) => path,
                Err(msg) => {
                    eprintln!("Error: {msg}");
                    return 1;
                }
            };
            let data_dir = absolutize_path(&args.data_dir);
            if let Err(err) = fs::create_dir_all(&data_dir) {
                eprintln!(
                    "Error: Failed to create data directory {}: {err}",
                    data_dir.display()
                );
                return 1;
            }
            let unit_path = match linux_unit_path() {
                Ok(path) => path,
                Err(msg) => {
                    eprintln!("Error: {msg}");
                    return 1;
                }
            };
            if let Some(parent) = unit_path.parent()
                && let Err(err) = fs::create_dir_all(parent)
            {
                eprintln!("Error: Failed to create {}: {err}", parent.display());
                return 1;
            }

            let serve_args = build_serve_args(&args, &data_dir);
            let unit_contents =
                render_systemd_unit(&exe, &serve_args, current_path_env().as_deref());
            if let Err(err) = fs::write(&unit_path, unit_contents) {
                eprintln!("Error: Failed to write {}: {err}", unit_path.display());
                return 1;
            }
            if let Err(msg) = run_command_checked("systemctl", &["--user", "daemon-reload"]) {
                eprintln!("Error: {msg}");
                return 1;
            }
            if let Err(msg) =
                run_command_checked("systemctl", &["--user", "enable", SYSTEMD_UNIT_NAME])
            {
                eprintln!("Error: {msg}");
                return 1;
            }

            // Reinstalling can change exposure or the executable while the old unit is active.
            if let Err(msg) =
                run_command_checked("systemctl", &["--user", "restart", SYSTEMD_UNIT_NAME])
            {
                eprintln!("Error: {msg}");
                return 1;
            }

            let user = match std::env::var("USER") {
                Ok(val) if !val.trim().is_empty() => val,
                _ => "$USER".to_string(),
            };
            if let Ok(output) = Command::new("loginctl")
                .args(["show-user", &user, "-p", "Linger"])
                .output()
            {
                let text = String::from_utf8_lossy(&output.stdout);
                if !text.trim().eq_ignore_ascii_case("Linger=yes") {
                    eprintln!(
                        "Note: user lingering is disabled. Run `sudo loginctl enable-linger {user}` so KingsCode keeps running after you log out."
                    );
                }
            }

            if wait_for_healthy_daemon(&data_dir).await {
                println!("Running. Next: kingscode pair");
                0
            } else {
                eprintln!(
                    "Error: Installed {}, but the daemon did not become healthy within 10s. Run `kingscode service logs` to inspect errors.",
                    unit_path.display()
                );
                1
            }
        }
        ServiceCommand::Uninstall => {
            let unit_path = match linux_unit_path() {
                Ok(path) => path,
                Err(msg) => {
                    eprintln!("Error: {msg}");
                    return 1;
                }
            };
            let _ = Command::new("systemctl")
                .args(["--user", "disable", "--now", SYSTEMD_UNIT_NAME])
                .status();
            if let Err(err) = fs::remove_file(&unit_path)
                && err.kind() != ErrorKind::NotFound
            {
                eprintln!("Error: Failed to remove {}: {err}", unit_path.display());
                return 1;
            }
            if let Err(msg) = run_command_checked("systemctl", &["--user", "daemon-reload"]) {
                eprintln!("Error: {msg}");
                return 1;
            }
            println!("Uninstalled {}.", unit_path.display());
            0
        }
        ServiceCommand::Status => {
            match Command::new("systemctl")
                .args(["--user", "status", SYSTEMD_UNIT_NAME, "--no-pager"])
                .status()
            {
                Ok(status) => match status.code() {
                    Some(code) => code,
                    None => 1,
                },
                Err(err) => {
                    eprintln!("Error: Failed to run systemctl: {err}");
                    1
                }
            }
        }
        ServiceCommand::Logs(args) => {
            let mut cmd_args = vec!["--user", "-u", SYSTEMD_UNIT_NAME, "-n", "200", "--no-pager"];
            if args.follow {
                cmd_args.push("-f");
            }
            match Command::new("journalctl").args(cmd_args).status() {
                Ok(status) => match status.code() {
                    Some(code) => code,
                    None => 1,
                },
                Err(err) => {
                    eprintln!("Error: Failed to run journalctl: {err}");
                    1
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn macos_plist_path() -> Result<PathBuf, String> {
    let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) else {
        return Err("Cannot locate ~/Library/LaunchAgents: HOME is not set.".to_string());
    };
    Ok(PathBuf::from(home)
        .join("Library")
        .join("LaunchAgents")
        .join(LAUNCHD_PLIST_NAME))
}

#[cfg(target_os = "macos")]
fn macos_gui_domain() -> Result<String, String> {
    let output = match Command::new("id").arg("-u").output() {
        Ok(out) if out.status.success() => out,
        Ok(out) => {
            return Err(format!("`id -u` exited with status {}", out.status));
        }
        Err(err) => return Err(format!("Failed to execute `id -u`: {err}")),
    };
    let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if uid.is_empty() {
        return Err("`id -u` returned an empty UID.".to_string());
    }
    Ok(format!("gui/{uid}"))
}

#[cfg(target_os = "macos")]
async fn run_macos(command: ServiceCommand) -> i32 {
    match command {
        ServiceCommand::Install(args) => {
            if let Err(msg) = validate_install_args(&args) {
                eprintln!("Error: {msg}");
                return 2;
            }
            let exe = match current_exe_absolute() {
                Ok(path) => path,
                Err(msg) => {
                    eprintln!("Error: {msg}");
                    return 1;
                }
            };
            let data_dir = absolutize_path(&args.data_dir);
            let logs_dir = data_dir.join("logs");
            if let Err(err) = fs::create_dir_all(&logs_dir) {
                eprintln!(
                    "Error: Failed to create logs directory {}: {err}",
                    logs_dir.display()
                );
                return 1;
            }
            let plist_path = match macos_plist_path() {
                Ok(path) => path,
                Err(msg) => {
                    eprintln!("Error: {msg}");
                    return 1;
                }
            };
            if let Some(parent) = plist_path.parent()
                && let Err(err) = fs::create_dir_all(parent)
            {
                eprintln!("Error: Failed to create {}: {err}", parent.display());
                return 1;
            }
            let domain = match macos_gui_domain() {
                Ok(d) => d,
                Err(msg) => {
                    eprintln!("Error: {msg}");
                    return 1;
                }
            };

            let serve_args = build_serve_args(&args, &data_dir);
            let plist_contents =
                render_launchd_plist(&exe, &serve_args, &data_dir, current_path_env().as_deref());
            if let Err(err) = fs::write(&plist_path, plist_contents) {
                eprintln!("Error: Failed to write {}: {err}", plist_path.display());
                return 1;
            }

            let plist_str = plist_path.display().to_string();
            // Bootout first in case an older service definition is already loaded.
            let _ = Command::new("launchctl")
                .args(["bootout", &domain, &plist_str])
                .output();
            if let Err(msg) = run_command_checked("launchctl", &["bootstrap", &domain, &plist_str])
            {
                eprintln!("Error: {msg}");
                return 1;
            }

            if wait_for_healthy_daemon(&data_dir).await {
                println!("Running. Next: kingscode pair");
                0
            } else {
                eprintln!(
                    "Error: Installed {}, but the daemon did not become healthy within 10s. Run `kingscode service logs` to inspect errors.",
                    plist_path.display()
                );
                1
            }
        }
        ServiceCommand::Uninstall => {
            let plist_path = match macos_plist_path() {
                Ok(path) => path,
                Err(msg) => {
                    eprintln!("Error: {msg}");
                    return 1;
                }
            };
            if let Ok(domain) = macos_gui_domain() {
                let plist_str = plist_path.display().to_string();
                let _ = Command::new("launchctl")
                    .args(["bootout", &domain, &plist_str])
                    .output();
            }
            if let Err(err) = fs::remove_file(&plist_path)
                && err.kind() != ErrorKind::NotFound
            {
                eprintln!("Error: Failed to remove {}: {err}", plist_path.display());
                return 1;
            }
            println!("Uninstalled {}.", plist_path.display());
            0
        }
        ServiceCommand::Status => {
            let domain = match macos_gui_domain() {
                Ok(d) => d,
                Err(msg) => {
                    eprintln!("Error: {msg}");
                    return 1;
                }
            };
            let target = format!("{domain}/{LAUNCHD_LABEL}");
            match Command::new("launchctl").args(["print", &target]).output() {
                Ok(output) if output.status.success() => {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    println!("Service: {target} (loaded)");
                    for line in stdout.lines() {
                        let trimmed = line.trim();
                        if trimmed.starts_with("state =")
                            || trimmed.starts_with("pid =")
                            || trimmed.starts_with("last exit code =")
                            || trimmed.starts_with("path =")
                        {
                            println!("  {trimmed}");
                        }
                    }
                    0
                }
                Ok(output) => {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    if stderr.is_empty() {
                        eprintln!("Service {target} is not loaded.");
                    } else {
                        eprintln!("Service {target} is not loaded: {stderr}");
                    }
                    1
                }
                Err(err) => {
                    eprintln!("Error: Failed to run launchctl: {err}");
                    1
                }
            }
        }
        ServiceCommand::Logs(args) => {
            let data_dir = absolutize_path(&args.data_dir);
            let log_path = macos_log_path(&data_dir);
            if !log_path.exists() {
                eprintln!("No log file found at {}.", log_path.display());
                return 1;
            }
            let log_str = log_path.display().to_string();
            let mut cmd_args = vec!["-n", "200"];
            if args.follow {
                cmd_args.push("-f");
            }
            cmd_args.push(&log_str);
            match Command::new("tail").args(cmd_args).status() {
                Ok(status) => match status.code() {
                    Some(code) => code,
                    None => 1,
                },
                Err(err) => {
                    eprintln!("Error: Failed to run tail: {err}");
                    1
                }
            }
        }
    }
}

/// Runs `kingscode service`, returning the process exit code.
pub async fn run(command: ServiceCommand) -> i32 {
    #[cfg(target_os = "linux")]
    {
        run_linux(command).await
    }
    #[cfg(target_os = "macos")]
    {
        run_macos(command).await
    }
    #[cfg(target_os = "windows")]
    {
        let _ = command;
        eprintln!("Error: `kingscode service` is not supported on Windows yet.");
        1
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = command;
        eprintln!(
            "Error: `kingscode service` is not supported on this operating system ({}).",
            std::env::consts::OS
        );
        1
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::args::{ExposureArg, ServiceInstallArgs};

    use super::{build_serve_args, escape_systemd_arg, render_systemd_unit, validate_install_args};

    #[test]
    fn systemd_unit_escapes_args_and_sets_restart_path_and_wanted_by() {
        let exe = PathBuf::from("/opt/Kings Code/bin/kingscode");
        let data_dir = PathBuf::from("/home/alice/My Data/.kingscode");
        let args = ServiceInstallArgs {
            port: Some(3773),
            host: Some("127.0.0.1".to_string()),
            exposure: Some(ExposureArg::Lan),
            public_hosts: Vec::new(),
            tailscale: true,
            data_dir: data_dir.clone(),
            label: Some("My \"Server\" $HOME 100%".to_string()),
        };
        let serve_args = build_serve_args(&args, &data_dir);
        let unit = render_systemd_unit(&exe, &serve_args, Some("/usr/local/bin:/opt/My Tools/bin"));

        assert!(unit.contains(
            "ExecStart=\"/opt/Kings Code/bin/kingscode\" serve --host 127.0.0.1 --port 3773 --data-dir \"/home/alice/My Data/.kingscode\" --label \"My \\\"Server\\\" $$HOME 100%%\" --exposure lan --tailscale"
        ));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("RestartSec=3"));
        assert!(unit.contains("Environment=\"PATH=/usr/local/bin:/opt/My Tools/bin\""));
        assert!(unit.contains("WantedBy=default.target"));
        assert_eq!(escape_systemd_arg("100%"), "100%%");
        assert_eq!(escape_systemd_arg("a$b"), "\"a$$b\"");
    }

    #[test]
    // LaunchAgents only exist on macOS; on Windows `Path::join` would insert `\` separators.
    #[cfg(unix)]
    fn launchd_plist_xml_escapes_values_and_sets_logs_subdir_path() {
        use super::{escape_xml, render_launchd_plist};

        let exe = PathBuf::from("/Applications/Kings&Code/kingscode");
        let data_dir = PathBuf::from("/Users/alice/Kings<Code>");
        let args = ServiceInstallArgs {
            port: Some(3773),
            host: None,
            exposure: Some(ExposureArg::LocalOnly),
            public_hosts: Vec::new(),
            tailscale: false,
            data_dir: data_dir.clone(),
            label: Some("A&B \"Box\" '1'".to_string()),
        };
        let serve_args = build_serve_args(&args, &data_dir);
        let plist = render_launchd_plist(&exe, &serve_args, &data_dir, Some("/usr/bin:/opt/a&b"));

        assert!(plist.contains("<string>com.kingscode.daemon</string>"));
        assert!(plist.contains("<string>/Applications/Kings&amp;Code/kingscode</string>"));
        assert!(plist.contains("<string>A&amp;B &quot;Box&quot; &apos;1&apos;</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
        assert!(plist.contains("<key>KeepAlive</key>\n  <true/>"));
        assert!(plist.contains("<string>/Users/alice/Kings&lt;Code&gt;/logs/daemon.log</string>"));
        assert!(plist.contains("<string>/usr/bin:/opt/a&amp;b</string>"));
        assert_eq!(
            escape_xml("a&b<c>\"d\"'e'"),
            "a&amp;b&lt;c&gt;&quot;d&quot;&apos;e&apos;"
        );
    }

    #[test]
    fn validate_install_args_enforces_loopback_host_and_public_hosts() {
        let ok = ServiceInstallArgs {
            port: Some(3773),
            host: Some("127.0.0.1".to_string()),
            exposure: Some(ExposureArg::Lan),
            public_hosts: Vec::new(),
            tailscale: false,
            data_dir: PathBuf::from("/tmp/kc"),
            label: None,
        };
        assert!(validate_install_args(&ok).is_ok());

        let bad_host = ServiceInstallArgs {
            host: Some("0.0.0.0".to_string()),
            ..ok.clone()
        };
        let err = match validate_install_args(&bad_host) {
            Ok(()) => panic!("expected non-loopback host error"),
            Err(msg) => msg,
        };
        assert!(err.contains("--exposure lan"));

        let missing_public = ServiceInstallArgs {
            exposure: Some(ExposureArg::RemoteReachable),
            public_hosts: Vec::new(),
            ..ok
        };
        assert!(validate_install_args(&missing_public).is_err());
    }
}
