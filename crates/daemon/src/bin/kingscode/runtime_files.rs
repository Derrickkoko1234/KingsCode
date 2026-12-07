//! Runtime discovery file (`runtime.json`), read-only SQLite environment metadata
//! lookup, and the authenticated loopback HTTP client used by `kingscode` subcommands.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HOST};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection as _, Row as _};
use url::{Host, Url};
use uuid::Uuid;

/// Filename storing the running daemon's PID, identity, port, URL, and per-launch token.
pub const RUNTIME_JSON_FILENAME: &str = "runtime.json";

/// Canonical error message shown when no running daemon can be reached.
pub const NOT_RUNNING_MESSAGE: &str =
    "KingsCode isn't running. Start it with `kingscode serve` or `kingscode service install`.";

/// Discovery metadata persisted to `<data_dir>/runtime.json` while `kingscode serve` runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeFile {
    pub pid: u32,
    pub version: String,
    pub environment_id: String,
    pub label: String,
    pub port: u16,
    pub http_url: String,
    pub token: String,
}

/// Persisted `environment_meta` columns read strictly read-only from `kingscode.db`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedEnvironmentMeta {
    pub environment_id: String,
    pub label: String,
    pub machine_kind: String,
    pub exposure_mode: String,
    pub bind_port: u16,
    pub tailscale_serve_enabled: bool,
}

/// Error returned when interacting with the local running daemon over HTTP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonClientError {
    NotRunning(String),
    Http { status: u16, message: String },
    InvalidResponse(String),
}

impl DaemonClientError {
    /// Formats a user-facing error message.
    pub fn message(&self) -> String {
        match self {
            Self::NotRunning(msg) | Self::InvalidResponse(msg) => msg.clone(),
            Self::Http { status, message } => format!("Daemon returned HTTP {status}: {message}"),
        }
    }
}

/// Returns `<data_dir>/runtime.json`.
pub fn runtime_json_path(data_dir: &Path) -> PathBuf {
    data_dir.join(RUNTIME_JSON_FILENAME)
}

/// Atomically writes `<data_dir>/runtime.json`, creating the file with mode `0600` on Unix
/// at creation time (via a unique temp file + rename, never chmod-after).
pub fn write_runtime_file(data_dir: &Path, info: &RuntimeFile) -> Result<(), String> {
    if !data_dir.exists()
        && let Err(err) = fs::create_dir_all(data_dir)
    {
        return Err(format!(
            "Failed to create data directory {}: {err}",
            data_dir.display()
        ));
    }

    let bytes = match serde_json::to_vec_pretty(info) {
        Ok(mut buf) => {
            buf.push(b'\n');
            buf
        }
        Err(err) => {
            return Err(format!(
                "Failed to serialize {RUNTIME_JSON_FILENAME}: {err}"
            ));
        }
    };

    let tmp_path = data_dir.join(format!(
        ".runtime.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = match options.open(&tmp_path) {
        Ok(file) => file,
        Err(err) => {
            return Err(format!("Failed to create {}: {err}", tmp_path.display()));
        }
    };
    if let Err(err) = file.write_all(&bytes) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to write {}: {err}", tmp_path.display()));
    }
    if let Err(err) = file.flush() {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to flush {}: {err}", tmp_path.display()));
    }
    drop(file);

    let final_path = runtime_json_path(data_dir);
    if let Err(err) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to replace {}: {err}", final_path.display()));
    }
    Ok(())
}

/// Removes `<data_dir>/runtime.json`, ignoring a missing file.
pub fn remove_runtime_file(data_dir: &Path) {
    let path = runtime_json_path(data_dir);
    if let Err(err) = fs::remove_file(&path)
        && err.kind() != ErrorKind::NotFound
    {
        eprintln!("kingscode: failed to remove {}: {err}", path.display());
    }
}

/// Reads and validates `<data_dir>/runtime.json`.
pub fn read_runtime_file(data_dir: &Path) -> Result<RuntimeFile, String> {
    let path = runtime_json_path(data_dir);
    let raw = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(err) => return Err(format!("Could not read {}: {err}", path.display())),
    };
    let info: RuntimeFile = match serde_json::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(err) => return Err(format!("Could not parse {}: {err}", path.display())),
    };
    if info.port == 0 {
        return Err(format!("Invalid port 0 in {}", path.display()));
    }
    if info.token.trim().is_empty() {
        return Err(format!("Missing launch token in {}", path.display()));
    }
    Ok(info)
}

/// Opens `<data_dir>/kingscode.db` strictly read-only and returns `environment_meta` if present.
///
/// Never creates or modifies the database file; returns `None` when the DB does not exist yet
/// or cannot be read.
pub async fn read_persisted_environment_meta(data_dir: &Path) -> Option<PersistedEnvironmentMeta> {
    let db_path = data_dir.join(kingscode_core::db::DB_FILENAME);
    if !db_path.is_file() {
        return None;
    }

    let opts = SqliteConnectOptions::new()
        .filename(&db_path)
        .read_only(true)
        .busy_timeout(Duration::from_secs(2));
    let mut conn = match sqlx::SqliteConnection::connect_with(&opts).await {
        Ok(conn) => conn,
        Err(_) => return None,
    };

    let row_result = sqlx::query(
        "SELECT environment_id, label, machine_kind, exposure_mode, bind_port, \
         tailscale_serve_enabled \
         FROM environment_meta WHERE id = 1",
    )
    .fetch_optional(&mut conn)
    .await;
    let _ = conn.close().await;

    let row = match row_result {
        Ok(Some(row)) => row,
        Ok(None) | Err(_) => return None,
    };

    let environment_id = match row.try_get::<String, _>("environment_id") {
        Ok(val) => val,
        Err(_) => return None,
    };
    let label = match row.try_get::<String, _>("label") {
        Ok(val) => val,
        Err(_) => return None,
    };
    let machine_kind = match row.try_get::<String, _>("machine_kind") {
        Ok(val) => val,
        Err(_) => return None,
    };
    let exposure_mode = match row.try_get::<String, _>("exposure_mode") {
        Ok(val) => val,
        Err(_) => return None,
    };
    let bind_port_raw = match row.try_get::<i64, _>("bind_port") {
        Ok(val) => val,
        Err(_) => 0,
    };
    let bind_port = match u16::try_from(bind_port_raw) {
        Ok(port) => port,
        Err(_) => 0,
    };
    let tailscale_raw = match row.try_get::<i64, _>("tailscale_serve_enabled") {
        Ok(val) => val,
        Err(_) => 0,
    };

    Some(PersistedEnvironmentMeta {
        environment_id,
        label,
        machine_kind,
        exposure_mode,
        bind_port,
        tailscale_serve_enabled: tailscale_raw != 0,
    })
}

/// Authenticated loopback HTTP client talking to a local KingsCode daemon via `runtime.json`.
pub struct DaemonHttpClient {
    http: reqwest::Client,
    info: RuntimeFile,
}

impl DaemonHttpClient {
    /// Loads `runtime.json` from `data_dir` and prepares a loopback HTTP client.
    pub fn connect(data_dir: &Path) -> Result<Self, DaemonClientError> {
        let info = match read_runtime_file(data_dir) {
            Ok(info) => info,
            Err(_) => {
                return Err(DaemonClientError::NotRunning(
                    NOT_RUNNING_MESSAGE.to_string(),
                ));
            }
        };
        Self::from_runtime(info)
    }

    /// Prepares a loopback HTTP client directly from a parsed [`RuntimeFile`].
    pub fn from_runtime(info: RuntimeFile) -> Result<Self, DaemonClientError> {
        let http = match build_reqwest_client() {
            Ok(client) => client,
            Err(err) => return Err(DaemonClientError::InvalidResponse(err)),
        };
        Ok(Self { http, info })
    }

    /// Returns the parsed `runtime.json` metadata.
    pub fn info(&self) -> &RuntimeFile {
        &self.info
    }

    /// Sends an authenticated `GET` request (no `Origin`, explicit loopback `Host`) and decodes JSON.
    pub async fn get_json(&self, path: &str) -> Result<Value, DaemonClientError> {
        self.send_json(reqwest::Method::GET, path, None).await
    }

    /// Sends an authenticated `POST` request (no `Origin`, explicit loopback `Host`) and decodes JSON.
    pub async fn post_json(
        &self,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, DaemonClientError> {
        self.send_json(reqwest::Method::POST, path, body).await
    }

    /// Checks whether the daemon answers `GET /api/health` with this runtime's launch token.
    pub async fn probe_health(&self) -> bool {
        self.get_json("/api/health").await.is_ok()
    }

    fn base_url_and_host(&self) -> (String, String) {
        let trimmed = self.info.http_url.trim().trim_end_matches('/');
        if !trimmed.is_empty()
            && let Ok(parsed) = Url::parse(trimmed)
        {
            let expected_host = match parsed.host() {
                Some(Host::Ipv6(_)) => format!("[::1]:{}", self.info.port),
                _ => format!("127.0.0.1:{}", self.info.port),
            };
            return (trimmed.to_string(), expected_host);
        }
        (
            format!("http://127.0.0.1:{}", self.info.port),
            format!("127.0.0.1:{}", self.info.port),
        )
    }

    async fn send_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, DaemonClientError> {
        let (base_url, expected_host) = self.base_url_and_host();
        let url = format!("{base_url}{path}");
        let mut request = self
            .http
            .request(method, &url)
            .header(HOST, expected_host)
            .header(AUTHORIZATION, format!("Bearer {}", self.info.token.trim()));

        if let Some(payload) = body {
            let bytes = match serde_json::to_vec(payload) {
                Ok(bytes) => bytes,
                Err(err) => {
                    return Err(DaemonClientError::InvalidResponse(format!(
                        "Failed to serialize request body: {err}"
                    )));
                }
            };
            request = request.header(CONTENT_TYPE, "application/json").body(bytes);
        }

        let response = match request.send().await {
            Ok(resp) => resp,
            Err(_) => {
                return Err(DaemonClientError::NotRunning(
                    NOT_RUNNING_MESSAGE.to_string(),
                ));
            }
        };

        let status = response.status();
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(err) => {
                return Err(DaemonClientError::InvalidResponse(format!(
                    "Failed to read daemon response: {err}"
                )));
            }
        };

        if !status.is_success() {
            let detail = extract_error_detail(&bytes);
            return Err(DaemonClientError::Http {
                status: status.as_u16(),
                message: detail,
            });
        }

        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) => Ok(value),
            Err(err) => Err(DaemonClientError::InvalidResponse(format!(
                "Invalid JSON response from daemon: {err}"
            ))),
        }
    }
}

fn build_reqwest_client() -> Result<reqwest::Client, String> {
    // Reqwest panics if built without an active rustls CryptoProvider.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    match reqwest::Client::builder()
        .user_agent(concat!("kingscode-cli/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => Ok(client),
        Err(err) => Err(format!("Failed to initialize HTTP client: {err}")),
    }
}

fn extract_error_detail(bytes: &[u8]) -> String {
    if let Ok(json) = serde_json::from_slice::<Value>(bytes) {
        if let Some(reason) = json.get("reason").and_then(Value::as_str) {
            return reason.to_string();
        }
        if let Some(message) = json.get("message").and_then(Value::as_str) {
            return message.to_string();
        }
    }
    let text = String::from_utf8_lossy(bytes).trim().to_string();
    if text.is_empty() {
        "request failed".to_string()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{
        RuntimeFile, read_runtime_file, remove_runtime_file, runtime_json_path, write_runtime_file,
    };

    #[test]
    fn runtime_json_round_trip_with_0600_mode_and_clean_removal() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir failed: {err}"),
        };

        let info = RuntimeFile {
            pid: 4242,
            version: "0.1.0".to_string(),
            environment_id: "env-123".to_string(),
            label: "dev-box".to_string(),
            port: 3773,
            http_url: "http://127.0.0.1:3773".to_string(),
            token: "launch-token-secret".to_string(),
        };
        if let Err(err) = write_runtime_file(dir.path(), &info) {
            panic!("write_runtime_file failed: {err}");
        }

        let path = runtime_json_path(dir.path());
        assert!(path.is_file());
        assert!(!dir.path().join("daemon.json").exists());
        assert!(!dir.path().join("owner-token").exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = match std::fs::metadata(&path) {
                Ok(meta) => meta,
                Err(err) => panic!("metadata failed: {err}"),
            };
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(err) => panic!("read_to_string failed: {err}"),
        };
        let parsed_json: Value = match serde_json::from_str(&raw) {
            Ok(val) => val,
            Err(err) => panic!("parse runtime.json failed: {err}"),
        };
        assert_eq!(parsed_json.get("pid").and_then(Value::as_u64), Some(4242));
        assert_eq!(
            parsed_json.get("version").and_then(Value::as_str),
            Some("0.1.0")
        );
        assert_eq!(
            parsed_json.get("environmentId").and_then(Value::as_str),
            Some("env-123")
        );
        assert_eq!(
            parsed_json.get("label").and_then(Value::as_str),
            Some("dev-box")
        );
        assert_eq!(parsed_json.get("port").and_then(Value::as_u64), Some(3773));
        assert_eq!(
            parsed_json.get("httpUrl").and_then(Value::as_str),
            Some("http://127.0.0.1:3773")
        );
        assert_eq!(
            parsed_json.get("token").and_then(Value::as_str),
            Some("launch-token-secret")
        );

        let loaded = match read_runtime_file(dir.path()) {
            Ok(val) => val,
            Err(err) => panic!("read_runtime_file failed: {err}"),
        };
        assert_eq!(loaded, info);

        remove_runtime_file(dir.path());
        assert!(!path.exists());
    }
}
