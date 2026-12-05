//! OpenCode Go account limits, read from `https://opencode.ai/zen/go/v1/usage` with the user's
//! OpenCode Go (or Zen console) API key.
//!
//! Keys are looked up the way OpenCode stores them: console sign-ins in the `credential` table
//! of `opencode.db`, the `opencode-go` entry of `auth.json`, and `OPENCODE_API_KEY`. Accounts
//! without a Go subscription have no limits to show.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use kingscode_protocol::{
    AgentUsageLimits, AgentUsageLimitsUnavailableReason, AgentUsageWindow, AgentUsageWindowKind,
};
use serde::Deserialize;
use serde_json::Value;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Row};
use tracing::debug;

use crate::UsageDirectories;

const USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
/// Only keys issued by OpenCode's own console are good for the Go usage endpoint.
const CONSOLE_SERVER: &str = "https://opencode.ai/console";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// A database locked by a running OpenCode should fail fast instead of stalling the probe.
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_millis(100);
const SESSION_WINDOW_MINS: u32 = 5 * 60;
const WEEK_WINDOW_MINS: u32 = 7 * 24 * 60;

#[derive(Deserialize)]
struct ApiAuth {
    #[serde(rename = "type")]
    kind: String,
    key: String,
}

#[derive(Deserialize)]
struct StoredCredential {
    #[serde(rename = "type")]
    kind: String,
    key: String,
    metadata: Option<StoredCredentialMetadata>,
}

#[derive(Deserialize)]
struct StoredCredentialMetadata {
    server: Option<Value>,
}

/// Asks OpenCode Go for the account's session, weekly and monthly limits. Reports
/// `Unsupported` when no key is found or the account has no Go subscription, and
/// `ProbeFailed` when the request fails.
pub async fn read_opencode_go_usage_limits(
    env: &BTreeMap<String, String>,
    checked_at_ms: i64,
) -> AgentUsageLimits {
    let keys = opencode_go_api_keys(env).await;
    if keys.is_empty() {
        return unavailable(
            checked_at_ms,
            AgentUsageLimitsUnavailableReason::Unsupported,
        );
    }
    match tokio::time::timeout(REQUEST_TIMEOUT, request_usage(&keys, checked_at_ms)).await {
        Ok(limits) => limits,
        Err(_) => {
            debug!("OpenCode Go usage request timed out");
            unavailable(
                checked_at_ms,
                AgentUsageLimitsUnavailableReason::ProbeFailed,
            )
        }
    }
}

/// Tries each key in turn while the endpoint rejects them as unauthorized.
async fn request_usage(keys: &[String], checked_at_ms: i64) -> AgentUsageLimits {
    let failed = unavailable(
        checked_at_ms,
        AgentUsageLimitsUnavailableReason::ProbeFailed,
    );
    // reqwest is built without a bundled crypto provider; install ring once per process.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let client = match reqwest::Client::builder()
        .user_agent(concat!("KingsCode/", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            debug!(%error, "could not build the HTTP client for OpenCode Go usage");
            return failed;
        }
    };
    let mut last_status = None;
    for key in keys {
        let response = match client.get(USAGE_URL).bearer_auth(key).send().await {
            Ok(response) => response,
            Err(error) => {
                debug!(%error, "OpenCode Go usage request failed");
                return failed;
            }
        };
        let status = response.status();
        last_status = Some(status);
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            continue;
        }
        if !status.is_success() {
            debug!(%status, "OpenCode Go usage request was refused");
            return failed;
        }
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => {
                debug!(%error, "OpenCode Go usage response could not be read");
                return failed;
            }
        };
        return match serde_json::from_slice::<Value>(&bytes) {
            Ok(body) => usage_limits_from_response(&body, checked_at_ms),
            Err(error) => {
                debug!(%error, "OpenCode Go usage response was not JSON");
                failed
            }
        };
    }
    // A valid key without a Go subscription is forbidden: there are no limits to show.
    if last_status == Some(reqwest::StatusCode::FORBIDDEN) {
        return unavailable(
            checked_at_ms,
            AgentUsageLimitsUnavailableReason::Unsupported,
        );
    }
    failed
}

/// Candidate API keys, most specific first and without duplicates: console sign-ins stored in
/// `opencode.db`, then the `opencode-go` entry of `auth.json` or `OPENCODE_API_KEY`.
/// `OPENCODE_AUTH_CONTENT` replaces `auth.json` and, like an in-memory `OPENCODE_DB`, means the
/// database holds no credentials of the user's.
async fn opencode_go_api_keys(env: &BTreeMap<String, String>) -> Vec<String> {
    let data_dir = UsageDirectories::from_env(env).opencode_data;
    let auth_override = env
        .get("OPENCODE_AUTH_CONTENT")
        .filter(|content| !content.is_empty());
    let auth_contents = match auth_override {
        Some(content) => Some(content.clone()),
        None => tokio::fs::read_to_string(data_dir.join("auth.json"))
            .await
            .ok(),
    };
    let auth_key = auth_contents.as_deref().and_then(go_key_from_auth_file);
    let go_key = match auth_key {
        Some(key) => Some(key),
        None => env
            .get("OPENCODE_API_KEY")
            .map(|key| key.trim().to_string()),
    };

    let database_file = match env.get("OPENCODE_DB") {
        Some(file) => file.as_str(),
        None => "opencode.db",
    };
    let mut keys = Vec::new();
    if auth_override.is_none() && database_file != ":memory:" {
        // `join` keeps an absolute `OPENCODE_DB` as is.
        let database_path = data_dir.join(database_file);
        for integration_id in ["opencode", "opencode-go"] {
            if let Some(key) = read_stored_key(&database_path, integration_id).await {
                keys.push(key);
            }
        }
    }
    keys.extend(go_key);
    keys.retain(|key| !key.is_empty());
    let mut unique = Vec::new();
    for key in keys {
        if !unique.contains(&key) {
            unique.push(key);
        }
    }
    unique
}

/// The API key saved under `opencode-go` in OpenCode's `auth.json`.
fn go_key_from_auth_file(contents: &str) -> Option<String> {
    let Ok(auth) = serde_json::from_str::<Value>(contents) else {
        return None;
    };
    let Some(entry) = auth.get("opencode-go") else {
        return None;
    };
    match serde_json::from_value::<ApiAuth>(entry.clone()) {
        Ok(entry) if entry.kind == "api" => Some(entry.key.trim().to_string()),
        _ => None,
    }
}

/// The newest active key OpenCode saved for `integration_id`, skipping keys for other servers.
async fn read_stored_key(database_path: &Path, integration_id: &str) -> Option<String> {
    if !database_path.is_file() {
        return None;
    }
    let options = SqliteConnectOptions::new()
        .filename(database_path)
        .read_only(true)
        .busy_timeout(SQLITE_BUSY_TIMEOUT);
    let mut connection = match options.connect().await {
        Ok(connection) => connection,
        Err(error) => {
            debug!(%error, "could not open the OpenCode database for credentials");
            return None;
        }
    };
    let row = sqlx::query(
        "SELECT value FROM credential WHERE integration_id = ? AND active IS NOT 0 \
         ORDER BY active DESC, time_created DESC, id DESC LIMIT 1",
    )
    .bind(integration_id)
    .fetch_optional(&mut connection)
    .await;
    let value: String = match row {
        Ok(Some(row)) => match row.try_get("value") {
            Ok(value) => value,
            Err(_) => return None,
        },
        Ok(None) => return None,
        Err(error) => {
            debug!(%error, "could not read OpenCode credentials");
            return None;
        }
    };
    console_key_from_credential(&value)
}

/// The key in a stored `credential.value`, unless it was issued by a server other than
/// OpenCode's console.
fn console_key_from_credential(value: &str) -> Option<String> {
    let stored = match serde_json::from_str::<StoredCredential>(value) {
        Ok(stored) if stored.kind == "key" => stored,
        _ => return None,
    };
    let server = stored.metadata.and_then(|metadata| metadata.server);
    if let Some(Value::String(server)) = server {
        let without_query = match server.split(['?', '#']).next() {
            Some(prefix) => prefix,
            None => "",
        };
        if !without_query
            .trim_end_matches('/')
            .eq_ignore_ascii_case(CONSOLE_SERVER)
        {
            return None;
        }
    }
    Some(stored.key.trim().to_string())
}

/// Reads `{"usage": {"rolling", "weekly", "monthly"}}`, each `{"percent", "resetsAt"}`.
fn usage_limits_from_response(body: &Value, checked_at_ms: i64) -> AgentUsageLimits {
    let usage = body.get("usage");
    let windows = [
        (
            "rolling",
            "go_rolling",
            AgentUsageWindowKind::Session,
            "Session",
            Some(SESSION_WINDOW_MINS),
        ),
        (
            "weekly",
            "go_weekly",
            AgentUsageWindowKind::Weekly,
            "Weekly",
            Some(WEEK_WINDOW_MINS),
        ),
        (
            "monthly",
            "go_monthly",
            AgentUsageWindowKind::Monthly,
            "Monthly",
            None,
        ),
    ]
    .into_iter()
    .map(|(field, id, kind, label, window_duration_mins)| {
        let Some(window) = usage.and_then(|usage| usage.get(field)) else {
            return None;
        };
        let Some(percent) = window.get("percent").and_then(Value::as_f64) else {
            return None;
        };
        Some(AgentUsageWindow {
            id: id.to_string(),
            kind,
            label: format!("Go \u{b7} {label}"),
            used_percent: percent.clamp(0.0, 100.0),
            resets_at: window
                .get("resetsAt")
                .and_then(Value::as_str)
                .and_then(|text| text.parse::<jiff::Timestamp>().ok())
                .map(|timestamp| timestamp.to_string()),
            window_duration_mins,
        })
    })
    .collect::<Option<Vec<_>>>();
    match windows {
        Some(windows) => AgentUsageLimits {
            checked_at_ms,
            windows,
            zero_spend_cap: false,
            unavailable: None,
        },
        None => unavailable(
            checked_at_ms,
            AgentUsageLimitsUnavailableReason::ProbeFailed,
        ),
    }
}

fn unavailable(checked_at_ms: i64, reason: AgentUsageLimitsUnavailableReason) -> AgentUsageLimits {
    AgentUsageLimits {
        checked_at_ms,
        windows: Vec::new(),
        zero_spend_cap: false,
        unavailable: Some(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn reads_the_three_go_windows() {
        let body = json!({ "usage": {
            "rolling": { "percent": 12.5, "resetsAt": "2026-12-05T15:00:00Z" },
            "weekly": { "percent": 140, "resetsAt": "2026-12-08T00:00:00Z" },
            "monthly": { "percent": 3, "resetsAt": "not a date" },
        }});
        let limits = usage_limits_from_response(&body, 7);
        assert_eq!(limits.unavailable, None);
        assert_eq!(limits.checked_at_ms, 7);
        let [rolling, weekly, monthly] = limits.windows.as_slice() else {
            panic!("expected three windows, got {:?}", limits.windows);
        };
        assert_eq!(
            [rolling.id.as_str(), weekly.id.as_str(), monthly.id.as_str()],
            ["go_rolling", "go_weekly", "go_monthly"]
        );
        assert_eq!(rolling.label, "Go \u{b7} Session");
        assert_eq!(rolling.used_percent, 12.5);
        assert_eq!(rolling.resets_at.as_deref(), Some("2026-12-05T15:00:00Z"));
        assert_eq!(rolling.window_duration_mins, Some(300));
        assert_eq!(weekly.used_percent, 100.0);
        assert_eq!(monthly.kind, AgentUsageWindowKind::Monthly);
        assert_eq!(monthly.resets_at, None);
    }

    #[test]
    fn a_malformed_response_is_a_failed_probe() {
        let limits = usage_limits_from_response(&json!({ "usage": { "rolling": {} } }), 1);
        assert!(limits.windows.is_empty());
        assert_eq!(
            limits.unavailable,
            Some(AgentUsageLimitsUnavailableReason::ProbeFailed)
        );
    }

    #[test]
    fn reads_only_api_keys_from_auth_file() {
        assert_eq!(
            go_key_from_auth_file(r#"{"opencode-go":{"type":"api","key":" sk-go "}}"#).as_deref(),
            Some("sk-go")
        );
        assert_eq!(
            go_key_from_auth_file(r#"{"opencode-go":{"type":"oauth","key":"x"}}"#),
            None
        );
        assert_eq!(go_key_from_auth_file(r#"{"anthropic":{}}"#), None);
        assert_eq!(go_key_from_auth_file("not json"), None);
    }

    #[test]
    fn keeps_only_console_keys_from_the_database() {
        let console =
            r#"{"type":"key","key":"a","metadata":{"server":"https://opencode.ai/console/"}}"#;
        let other =
            r#"{"type":"key","key":"b","metadata":{"server":"https://example.com/console"}}"#;
        let no_server = r#"{"type":"key","key":"c"}"#;
        assert_eq!(console_key_from_credential(console).as_deref(), Some("a"));
        assert_eq!(console_key_from_credential(other), None);
        assert_eq!(console_key_from_credential(no_server).as_deref(), Some("c"));
        assert_eq!(
            console_key_from_credential(r#"{"type":"oauth","key":"d"}"#),
            None
        );
    }

    #[tokio::test]
    async fn collects_database_keys_before_the_auth_file_key() {
        let dir = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let data_dir = dir.path().join("opencode");
        if let Err(error) = std::fs::create_dir_all(&data_dir) {
            panic!("create data dir failed: {error}");
        }
        if let Err(error) = std::fs::write(
            data_dir.join("auth.json"),
            r#"{"opencode-go":{"type":"api","key":"auth-key"}}"#,
        ) {
            panic!("write auth.json failed: {error}");
        }
        let options = SqliteConnectOptions::new()
            .filename(data_dir.join("opencode.db"))
            .create_if_missing(true);
        let mut connection = match options.connect().await {
            Ok(connection) => connection,
            Err(error) => panic!("create database failed: {error}"),
        };
        if let Err(error) = sqlx::query(
            "CREATE TABLE credential (id TEXT, integration_id TEXT, value TEXT, active INTEGER, time_created INTEGER)",
        )
        .execute(&mut connection)
        .await
        {
            panic!("create table failed: {error}");
        }
        for (id, integration, key, active, created) in [
            ("1", "opencode", "old-console", 1, 1),
            ("2", "opencode", "new-console", 1, 2),
            ("3", "opencode-go", "auth-key", 1, 1),
            ("4", "opencode-go", "inactive", 0, 9),
        ] {
            if let Err(error) = sqlx::query("INSERT INTO credential VALUES (?, ?, ?, ?, ?)")
                .bind(id)
                .bind(integration)
                .bind(format!(r#"{{"type":"key","key":"{key}"}}"#))
                .bind(active)
                .bind(created)
                .execute(&mut connection)
                .await
            {
                panic!("insert credential failed: {error}");
            }
        }
        drop(connection);

        let env = BTreeMap::from([(
            "XDG_DATA_HOME".to_string(),
            dir.path().display().to_string(),
        )]);
        assert_eq!(
            opencode_go_api_keys(&env).await,
            ["new-console", "auth-key"]
        );

        let overridden = BTreeMap::from([
            (
                "XDG_DATA_HOME".to_string(),
                dir.path().display().to_string(),
            ),
            ("OPENCODE_AUTH_CONTENT".to_string(), "{}".to_string()),
            ("OPENCODE_API_KEY".to_string(), "env-key".to_string()),
        ]);
        assert_eq!(opencode_go_api_keys(&overridden).await, ["env-key"]);
    }

    #[tokio::test]
    async fn no_key_means_unsupported() {
        let dir = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let env = BTreeMap::from([
            ("HOME".to_string(), dir.path().display().to_string()),
            (
                "XDG_DATA_HOME".to_string(),
                dir.path().display().to_string(),
            ),
        ]);
        let limits = read_opencode_go_usage_limits(&env, 3).await;
        assert_eq!(
            limits.unavailable,
            Some(AgentUsageLimitsUnavailableReason::Unsupported)
        );
    }
}
