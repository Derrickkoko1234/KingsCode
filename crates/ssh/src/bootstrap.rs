//! Remote daemon inspection, release installation, launch, and pairing.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::time::{sleep, timeout};
use url::Url;

use crate::manager::SshManager;
use crate::process::{COMMAND_TIMEOUT, io_error};
use crate::{RemoteServerKind, SshError, SshTarget};

const RESULT_MARKER: &str = "KINGSCODE_SSH_RESULT\n";
const INSTALL_TIMEOUT: Duration = Duration::from_secs(120);
const INSTALLER: &str = include_str!("../../../scripts/install.sh");
const BOOTSTRAP: &str = include_str!("bootstrap.sh");

struct Remote<'a> {
    manager: &'a SshManager,
    target: &'a SshTarget,
    socket: &'a Path,
}

#[derive(Deserialize)]
struct DaemonInfo {
    running: bool,
    port: Option<u16>,
}

struct Inspection {
    version: String,
    daemon: DaemonInfo,
}

impl DaemonInfo {
    fn running_port(&self) -> Result<Option<u16>, SshError> {
        match (self.running, self.port) {
            (false, _) => Ok(None),
            (true, Some(port)) if port != 0 => Ok(Some(port)),
            _ => Err(SshError::InvalidResponse(
                "read the running KingsCode daemon port",
            )),
        }
    }
}

pub(crate) async fn ensure_daemon(
    manager: &SshManager,
    target: &SshTarget,
    socket: &Path,
) -> Result<(u16, RemoteServerKind), SshError> {
    let remote = Remote {
        manager,
        target,
        socket,
    };
    let inspection = match remote.inspect().await {
        Ok(inspection) => inspection,
        Err(error) => return Err(error),
    };
    match inspection.daemon.running_port() {
        Ok(Some(port)) => return Ok((port, RemoteServerKind::External)),
        Ok(None) => {}
        Err(error) => return Err(error),
    }

    let version = manager.config.app_version.trim_start_matches('v');
    if !version_matches(&inspection.version, version) {
        if !valid_version(version) {
            return Err(SshError::Bootstrap(
                "Invalid KingsCode release version.".into(),
            ));
        }
        if let Err(error) = remote.install(version).await {
            return Err(error);
        }
        match remote.inspect().await.and_then(|inspection| {
            if let Some(port) = match inspection.daemon.running_port() {
                Ok(port) => port,
                Err(error) => return Err(error),
            } {
                return Ok(Some(port));
            }
            if !version_matches(&inspection.version, version) {
                return Err(SshError::Bootstrap(format!(
                    "The remote kingscode executable did not report version {version} after installation."
                )));
            }
            Ok(None)
        }) {
            Ok(Some(port)) => return Ok((port, RemoteServerKind::External)),
            Ok(None) => {}
            Err(error) => return Err(error),
        }
    }

    if let Err(error) = remote
        .action(
            "start",
            "start the remote KingsCode daemon",
            &[],
            COMMAND_TIMEOUT,
        )
        .await
    {
        return Err(error);
    }
    match timeout(Duration::from_secs(15), remote.wait_for_port()).await {
        Ok(result) => result.map(|port| (port, RemoteServerKind::Managed)),
        Err(_) => Err(SshError::Timeout(
            "start the remote KingsCode daemon (see ssh-daemon.log in its data directory)",
        )),
    }
}

pub(crate) async fn pair(
    manager: &SshManager,
    target: &SshTarget,
    socket: &Path,
    port: u16,
) -> Result<String, SshError> {
    const ACTION: &str = "create a remote KingsCode pairing code";
    let remote = Remote {
        manager,
        target,
        socket,
    };
    let label = format!("KingsCode Desktop ({})", manager.config.local_hostname);
    let output = match remote
        .action(
            "pair",
            ACTION,
            &[
                ("KINGSCODE_SSH_PAIR_LABEL", &label),
                ("KINGSCODE_SSH_REMOTE_PORT", &port.to_string()),
            ],
            COMMAND_TIMEOUT,
        )
        .await
    {
        Ok(output) => output,
        Err(error) => return Err(error),
    };
    parse_pairing_code(match result_payload(&output, ACTION) {
        Ok(payload) => payload,
        Err(error) => return Err(error),
    })
}

impl Remote<'_> {
    async fn action(
        &self,
        name: &'static str,
        action: &'static str,
        overrides: &[(&str, &str)],
        duration: Duration,
    ) -> Result<String, SshError> {
        let mut script = String::new();
        for (name, value) in &self.manager.config.remote_env {
            if !valid_variable_name(name) || value.contains('\0') {
                return Err(SshError::Bootstrap(
                    "Invalid remote environment variable.".into(),
                ));
            }
            export_variable(&mut script, name, value);
        }
        for (name, value) in overrides {
            export_variable(&mut script, name, value);
        }
        if name == "install" {
            script.push_str(
                "install_kingscode() (\n\
                 if command -v curl >/dev/null 2>&1; then\n\
                     curl() { command curl --max-time 40 \"$@\"; }\n\
                 fi\n\
                 if command -v wget >/dev/null 2>&1; then\n\
                     wget() { command wget -T 30 -t 1 \"$@\"; }\n\
                 fi\n",
            );
            script.push_str(INSTALLER);
            script.push_str("\n)\n");
        }
        script.push_str(BOOTSTRAP);
        let command = format!("sh -s -- {name}");
        self.execute(action, &command, Some(script.as_bytes()), duration)
            .await
    }

    async fn execute(
        &self,
        action: &'static str,
        command: &str,
        input: Option<&[u8]>,
        duration: Duration,
    ) -> Result<String, SshError> {
        match self
            .manager
            .remote(self.target, self.socket, action, command, input, duration)
            .await
        {
            Ok(output) => {
                String::from_utf8(output.stdout).map_err(|_| SshError::InvalidResponse(action))
            }
            Err(error) => Err(error),
        }
    }

    async fn inspect(&self) -> Result<Inspection, SshError> {
        const ACTION: &str = "inspect the remote KingsCode daemon";
        let output = match self.action("inspect", ACTION, &[], COMMAND_TIMEOUT).await {
            Ok(output) => output,
            Err(error) => return Err(error),
        };
        let payload = match result_payload(&output, ACTION) {
            Ok(payload) => payload,
            Err(error) => return Err(error),
        };
        let Some((version, daemon_json)) = payload.split_once('\n') else {
            return Err(SshError::InvalidResponse(ACTION));
        };
        serde_json::from_str(daemon_json)
            .map(|daemon| Inspection {
                version: version.to_string(),
                daemon,
            })
            .map_err(|_| SshError::InvalidResponse(ACTION))
    }

    async fn wait_for_port(&self) -> Result<u16, SshError> {
        loop {
            let inspection = match self.inspect().await {
                Ok(inspection) => inspection,
                Err(error) => return Err(error),
            };
            match inspection.daemon.running_port() {
                Ok(Some(port)) => return Ok(port),
                Ok(None) => sleep(Duration::from_millis(300)).await,
                Err(error) => return Err(error),
            }
        }
    }

    async fn install(&self, version: &str) -> Result<(), SshError> {
        const ACTION: &str = "install KingsCode on the remote host";
        let base = match release_base(&self.manager.config.asset_base_url, version) {
            Ok(base) => base,
            Err(error) => return Err(error),
        };

        let online_error = if base.scheme() == "https" {
            match self
                .action(
                    "install",
                    ACTION,
                    &[
                        ("KINGSCODE_VERSION", version),
                        ("KINGSCODE_DOWNLOAD_BASE", base.as_str()),
                    ],
                    INSTALL_TIMEOUT,
                )
                .await
            {
                Ok(_) => return Ok(()),
                Err(error) => Some(error),
            }
        } else {
            None
        };

        let label = match self.platform().await {
            Ok(label) => label,
            Err(error) => return Err(error),
        };
        let filename = format!("kingscode-daemon-{version}-{label}.tar.gz");
        let assets = match load_assets(&base, &filename).await {
            Ok(assets) => assets,
            Err(AssetError::Missing) => {
                return Err(SshError::MissingAsset {
                    version: version.to_string(),
                    label: label.to_string(),
                });
            }
            Err(AssetError::Failed(error)) => {
                return Err(match online_error {
                    Some(online_error) => SshError::Bootstrap(format!(
                        "{error} Remote installation also failed: {online_error}"
                    )),
                    None => error,
                });
            }
        };
        self.install_from_upload(version, &filename, assets).await
    }

    async fn platform(&self) -> Result<String, SshError> {
        const ACTION: &str = "detect the remote operating system and architecture";
        let output = match self.action("platform", ACTION, &[], COMMAND_TIMEOUT).await {
            Ok(output) => output,
            Err(error) => return Err(error),
        };
        let payload = match result_payload(&output, ACTION) {
            Ok(payload) => payload,
            Err(error) => return Err(error),
        };
        match payload.trim() {
            label @ ("linux-x64" | "linux-arm64" | "macos-x64" | "macos-arm64") => {
                Ok(label.to_string())
            }
            _ => Err(SshError::InvalidResponse(ACTION)),
        }
    }

    async fn install_from_upload(
        &self,
        version: &str,
        filename: &str,
        assets: Assets,
    ) -> Result<(), SshError> {
        const ACTION: &str = "create a remote KingsCode staging directory";
        let output = match self.execute(
            ACTION,
            "dir=$(mktemp -d /tmp/kingscode-ssh.XXXXXXXXXX) && printf 'KINGSCODE_SSH_RESULT\\n%s\\n' \"$dir\"",
            None,
            COMMAND_TIMEOUT,
        ).await {
            Ok(output) => output,
            Err(error) => return Err(error),
        };
        let directory = match result_payload(&output, ACTION) {
            Ok(directory) => directory.trim_end_matches('\n'),
            Err(error) => return Err(error),
        };
        if !directory
            .strip_prefix("/tmp/kingscode-ssh.")
            .is_some_and(|suffix| {
                suffix.len() == 10 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
        {
            return Err(SshError::InvalidResponse(ACTION));
        }
        let result = self
            .upload_and_install(version, filename, directory, assets)
            .await;
        let cleanup = format!("rm -rf -- {}", shell_quote(directory));
        let _ = self
            .execute(
                "remove the remote KingsCode staging directory",
                &cleanup,
                None,
                COMMAND_TIMEOUT,
            )
            .await;
        result
    }

    async fn upload_and_install(
        &self,
        version: &str,
        filename: &str,
        directory: &str,
        assets: Assets,
    ) -> Result<(), SshError> {
        for (filename, bytes) in [
            (filename, assets.tarball),
            ("SHA256SUMS.txt", assets.checksums),
        ] {
            let path = shell_quote(&format!("{directory}/{filename}"));
            let command = format!("umask 077; cat > {path}");
            if let Err(error) = self
                .execute(
                    "upload the KingsCode server package",
                    &command,
                    Some(&bytes),
                    INSTALL_TIMEOUT,
                )
                .await
            {
                return Err(error);
            }
        }
        let base = format!("file://{directory}");
        self.action(
            "install",
            "install the uploaded KingsCode server package",
            &[
                ("KINGSCODE_VERSION", version),
                ("KINGSCODE_DOWNLOAD_BASE", &base),
            ],
            INSTALL_TIMEOUT,
        )
        .await
        .map(|_| ())
    }
}

fn result_payload<'a>(output: &'a str, action: &'static str) -> Result<&'a str, SshError> {
    if let Some(payload) = output.strip_prefix(RESULT_MARKER) {
        return Ok(payload);
    }
    match output.split_once("\nKINGSCODE_SSH_RESULT\n") {
        Some((_, payload)) => Ok(payload),
        None => Err(SshError::InvalidResponse(action)),
    }
}

fn parse_pairing_code(json: &str) -> Result<String, SshError> {
    #[derive(Deserialize)]
    struct PairResponse {
        code: String,
    }
    match serde_json::from_str::<PairResponse>(json) {
        Ok(response) if !response.code.trim().is_empty() => Ok(response.code),
        _ => Err(SshError::InvalidResponse(
            "read the remote KingsCode pairing code",
        )),
    }
}

fn version_matches(reported: &str, version: &str) -> bool {
    let reported = reported.trim();
    let reported = match reported.strip_prefix("kingscode ") {
        Some(reported) => reported,
        None => reported,
    };
    reported.trim_start_matches('v') == version.trim_start_matches('v')
}

fn valid_version(version: &str) -> bool {
    version.starts_with(|character: char| character.is_ascii_digit())
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
}

fn valid_variable_name(name: &str) -> bool {
    name.starts_with(|character: char| character.is_ascii_alphabetic() || character == '_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn export_variable(script: &mut String, name: &str, value: &str) {
    use std::fmt::Write as _;
    let _ = writeln!(script, "export {name}={}", shell_quote(value));
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn release_base(override_url: &Option<String>, version: &str) -> Result<Url, SshError> {
    let default_url =
        format!("https://github.com/Derrickkoko1234/KingsCode/releases/download/v{version}/");
    let base = match override_url {
        Some(base) => base.as_str(),
        None => default_url.as_str(),
    };
    let parsed = Url::parse(&format!("{}/", base.trim_end_matches('/')));
    match parsed {
        Ok(base)
            if matches!(base.scheme(), "https" | "file")
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none() =>
        {
            Ok(base)
        }
        _ => Err(SshError::Bootstrap(
            "The KingsCode server package base must be a file or HTTPS URL.".into(),
        )),
    }
}

struct Assets {
    tarball: Vec<u8>,
    checksums: Vec<u8>,
}

enum AssetError {
    Missing,
    Failed(SshError),
}

async fn load_assets(base: &Url, filename: &str) -> Result<Assets, AssetError> {
    let client = if base.scheme() == "https" {
        let _ = rustls::crypto::ring::default_provider().install_default();
        match reqwest::Client::builder()
            .https_only(true)
            .timeout(INSTALL_TIMEOUT)
            .build()
        {
            Ok(client) => Some(client),
            Err(error) => return Err(asset_error("prepare the KingsCode release download", error)),
        }
    } else {
        None
    };
    let checksums = match load_asset(base, client.as_ref(), "SHA256SUMS.txt").await {
        Ok(checksums) => checksums,
        Err(error) => return Err(error),
    };
    let sums = match std::str::from_utf8(&checksums) {
        Ok(sums) => sums,
        Err(error) => return Err(asset_error("read KingsCode release checksums", error)),
    };
    let expected = sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let checksum = parts.next();
        if parts.next() == Some(filename) {
            checksum
        } else {
            None
        }
    });
    let Some(expected) = expected else {
        return Err(AssetError::Missing);
    };
    let tarball = match load_asset(base, client.as_ref(), filename).await {
        Ok(tarball) => tarball,
        Err(error) => return Err(error),
    };
    if format!("{:x}", Sha256::digest(&tarball)) != expected {
        return Err(AssetError::Failed(SshError::Bootstrap(format!(
            "SHA-256 verification failed for {filename}."
        ))));
    }
    Ok(Assets { tarball, checksums })
}

async fn load_asset(
    base: &Url,
    client: Option<&reqwest::Client>,
    name: &str,
) -> Result<Vec<u8>, AssetError> {
    let url = match base.join(name) {
        Ok(url) => url,
        Err(error) => return Err(asset_error("form the KingsCode release URL", error)),
    };
    if let Some(client) = client {
        let response = match client
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
        {
            Ok(response) => response,
            Err(error)
                if matches!(
                    error.status(),
                    Some(reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::GONE)
                ) =>
            {
                return Err(AssetError::Missing);
            }
            Err(error) => {
                return Err(asset_error(
                    "download the KingsCode release",
                    error.without_url(),
                ));
            }
        };
        return response
            .bytes()
            .await
            .map(|bytes| bytes.to_vec())
            .map_err(|error| {
                asset_error("read the KingsCode release download", error.without_url())
            });
    }
    let Ok(path) = url.to_file_path() else {
        return Err(AssetError::Failed(SshError::Bootstrap(
            "Invalid local KingsCode release directory.".into(),
        )));
    };
    match timeout(INSTALL_TIMEOUT, tokio::fs::read(path)).await {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Err(AssetError::Missing),
        Ok(Err(error)) => Err(AssetError::Failed(io_error(
            "read the local KingsCode release",
            error,
        ))),
        Err(_) => Err(AssetError::Failed(SshError::Timeout(
            "read the local KingsCode release",
        ))),
    }
}

fn asset_error(action: &'static str, detail: impl std::fmt::Display) -> AssetError {
    AssetError::Failed(SshError::Command {
        action,
        detail: detail.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn maps_platforms_like_the_installer() {
        use tokio::process::Command;
        for (system, machine, translated, label) in [
            ("Linux", "amd64", "0", "linux-x64"),
            ("Linux", "aarch64", "0", "linux-arm64"),
            ("Darwin", "arm64", "0", "macos-arm64"),
            ("Darwin", "x86_64", "1", "macos-arm64"),
            ("Darwin", "x86_64", "0", "macos-x64"),
        ] {
            let script = format!(
                "uname() {{ case \"$1\" in -s) echo {system};; -m) echo {machine};; esac; }}\n\
                 sysctl() {{ echo {translated}; }}\n{BOOTSTRAP}"
            );
            let mut command = Command::new("sh");
            command.args(["-s", "--", "platform"]);
            let Ok(output) = crate::process::run(
                command,
                "map release label",
                COMMAND_TIMEOUT,
                Some(script.as_bytes()),
            )
            .await
            else {
                panic!("could not run the platform fixture");
            };
            assert!(output.status.success());
            assert_eq!(
                output.stdout,
                format!("{RESULT_MARKER}{label}\n").into_bytes()
            );
        }
    }

    #[test]
    fn compares_exact_release_versions() {
        assert!(version_matches("kingscode 0.1.0\n", "v0.1.0"));
        assert!(version_matches("kingscode v0.1.0-rc.1", "0.1.0-rc.1"));
        assert!(!version_matches("kingscode 0.1.0-rc.1", "0.1.0"));
        assert!(!version_matches("kingscode 0.1.01", "0.1.0"));
    }

    #[test]
    fn parses_the_cli_pairing_code_without_exposing_bad_output() {
        assert!(
            matches!(parse_pairing_code(r#"{"code":"test-code","url":"unused"}"#), Ok(code) if code == "test-code")
        );
        assert!(matches!(
            parse_pairing_code(r#"{"credential":"test-code"}"#),
            Err(SshError::InvalidResponse(_))
        ));
        assert!(parse_pairing_code(r#"{"code":" "}"#).is_err());
    }
}
