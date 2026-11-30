//! Reads usage from OpenCode's local SQLite database (`~/.local/share/opencode/opencode.db`)
//! and legacy per-message JSON files (`~/.local/share/opencode/storage/message/**/*.json`).

use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use kingscode_protocol::{UsageProviderKind, UsageTokenTotals};
use serde::Deserialize;
use serde_json::Value;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Row};

use crate::records::{Speed, UsageRecord, parse_timestamp_ms, token_count};

/// Short timeout so a database locked by an active OpenCode process fails fast instead of
/// stalling the usage summary.
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_millis(50);

#[derive(Deserialize)]
struct OpenCodeTime {
    created: Option<Value>,
    completed: Option<Value>,
}

#[derive(Deserialize)]
struct OpenCodeModel {
    id: Option<String>,
    #[serde(rename = "providerID")]
    provider_id: Option<String>,
}

#[derive(Deserialize)]
struct OpenCodeMessageData {
    id: Option<String>,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    role: Option<String>,
    time: Option<OpenCodeTime>,
    model: Option<OpenCodeModel>,
    #[serde(rename = "modelID")]
    model_id: Option<String>,
    #[serde(rename = "providerID")]
    provider_id: Option<String>,
    cost: Option<f64>,
    tokens: Option<serde_json::Map<String, Value>>,
}

/// Normalizes an OpenCode model identifier so `pricing.rs` can match LiteLLM rates.
fn normalize_model_id(raw_model: &str, provider_id: Option<&str>) -> String {
    let trimmed = raw_model.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(stripped) = trimmed.strip_prefix("opencode/") {
        return stripped.trim().to_string();
    }
    if let Some(stripped) = trimmed.strip_prefix("google/") {
        return stripped.trim().to_string();
    }
    // OpenCode already stores bare IDs under `model.id` for first-party providers; preserve
    // explicit slashes such as `anthropic/...` or `openrouter/...`.
    let _ = provider_id;
    trimmed.to_string()
}

fn totals_from(tokens: &serde_json::Map<String, Value>) -> UsageTokenTotals {
    let cache = tokens.get("cache").and_then(Value::as_object);
    let uncached_input_tokens = token_count(tokens.get("input"));
    let cached_input_tokens = token_count(cache.and_then(|map| map.get("read")));
    let cache_creation_tokens = token_count(cache.and_then(|map| map.get("write")));
    let reasoning_tokens = token_count(tokens.get("reasoning"));
    let direct_output_tokens = token_count(tokens.get("output"));
    // OpenCode stores reasoning tokens separately from output tokens, while KingsCode's
    // `UsageTokenTotals` and `pricing.rs` expect `output_tokens` to include `reasoning_tokens`.
    let output_tokens = direct_output_tokens.saturating_add(reasoning_tokens);
    UsageTokenTotals {
        uncached_input_tokens,
        cached_input_tokens,
        cache_creation_tokens,
        output_tokens,
        reasoning_tokens,
    }
}

fn parse_message_record(
    raw_json: &str,
    row_id: Option<&str>,
    row_session_id: Option<&str>,
    row_type: Option<&str>,
    row_time_created_ms: Option<i64>,
) -> Result<Option<UsageRecord>, Option<i64>> {
    let parsed: OpenCodeMessageData = match serde_json::from_str(raw_json) {
        Ok(data) => data,
        Err(_) => return Err(row_time_created_ms),
    };
    let is_assistant = match row_type {
        Some(message_type) => message_type == "assistant",
        None => parsed.role.as_deref() == Some("assistant"),
    };
    if !is_assistant {
        return Ok(None);
    }

    let timestamp_ms = parsed
        .time
        .as_ref()
        .and_then(|time| parse_timestamp_ms(time.completed.as_ref()))
        .or_else(|| {
            parsed
                .time
                .as_ref()
                .and_then(|time| parse_timestamp_ms(time.created.as_ref()))
        })
        .or(row_time_created_ms);
    let Some(timestamp_ms) = timestamp_ms else {
        return Ok(None);
    };

    let Some(tokens) = parsed.tokens.as_ref() else {
        return Ok(None);
    };
    let totals = totals_from(tokens);
    // OpenCode initializes `cost` to 0 when the provider did not report a USD charge; treat
    // non-positive cost as unreported so LiteLLM pricing applies when rates are known.
    let reported_cost_usd = parsed.cost.filter(|cost| cost.is_finite() && *cost > 0.0);
    let has_usage = totals.uncached_input_tokens > 0
        || totals.cached_input_tokens > 0
        || totals.cache_creation_tokens > 0
        || totals.output_tokens > 0
        || reported_cost_usd.is_some();
    if !has_usage {
        return Ok(None);
    }

    let (raw_model, raw_provider) = match parsed.model.as_ref() {
        Some(model) => (
            model.id.as_deref().or(parsed.model_id.as_deref()),
            model
                .provider_id
                .as_deref()
                .or(parsed.provider_id.as_deref()),
        ),
        None => (parsed.model_id.as_deref(), parsed.provider_id.as_deref()),
    };
    let model = match raw_model {
        Some(raw) => normalize_model_id(raw, raw_provider),
        None => String::new(),
    };
    if model.is_empty() {
        return Ok(None);
    }

    let message_id = match row_id.or(parsed.id.as_deref()) {
        Some(id) => id,
        None => "",
    };
    let session_id = match row_session_id.or(parsed.session_id.as_deref()) {
        Some(id) => id.to_string(),
        None => String::new(),
    };
    let dedupe_key = if message_id.is_empty() {
        None
    } else {
        Some(format!("opencode:{message_id}"))
    };

    Ok(Some(UsageRecord {
        provider: UsageProviderKind::OpenCode,
        timestamp_ms,
        model,
        session_id,
        totals,
        cache_creation_1h_tokens: 0,
        reported_cost_usd,
        speed: Speed::Standard,
        dedupe_key,
    }))
}

/// Parses one legacy OpenCode message JSON file (`storage/message/<session>/<message>.json`).
pub(crate) fn read_message_json(path: &Path) -> Option<(Vec<UsageRecord>, Vec<i64>)> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(_) => return None,
    };
    match parse_message_record(&contents, None, None, None, None) {
        Ok(Some(record)) => Some((vec![record], Vec::new())),
        Ok(None) => Some((Vec::new(), Vec::new())),
        Err(_) => Some((Vec::new(), Vec::new())),
    }
}

fn modified_ms(metadata: &fs::Metadata) -> Option<f64> {
    match metadata.modified() {
        Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
            Ok(elapsed) => Some(elapsed.as_secs_f64() * 1000.0),
            Err(_) => None,
        },
        Err(_) => None,
    }
}

/// Combined size and modification time of `opencode.db` and its `-wal` sidecar so uncheckpointed
/// SQLite writes invalidate the scan cache.
pub(crate) fn sqlite_fingerprint(db_path: &Path) -> Option<(u64, f64)> {
    let metadata = match fs::metadata(db_path) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return None,
    };
    let mut size = metadata.len();
    let mut mtime_ms = match modified_ms(&metadata) {
        Some(ms) => ms,
        None => return None,
    };
    let db_file_name = match db_path.file_name().and_then(|name| name.to_str()) {
        Some(name) => name,
        None => "opencode.db",
    };
    let wal_path = db_path.with_file_name(format!("{db_file_name}-wal"));
    if let Ok(wal_meta) = fs::metadata(&wal_path) {
        size = size.saturating_add(wal_meta.len());
        if let Some(wal_mtime) = modified_ms(&wal_meta)
            && wal_mtime > mtime_ms
        {
            mtime_ms = wal_mtime;
        }
    }
    Some((size, mtime_ms))
}

/// Reads assistant message usage from OpenCode's SQLite database in strict read-only mode
/// without copying or migrating the database.
pub(crate) async fn read_database(db_path: &Path) -> Result<(Vec<UsageRecord>, Vec<i64>), String> {
    let options = SqliteConnectOptions::new()
        .filename(db_path)
        .read_only(true)
        .busy_timeout(SQLITE_BUSY_TIMEOUT);
    let mut connection = match options.connect().await {
        Ok(connection) => connection,
        Err(error) => return Err(format!("could not open OpenCode database: {error}")),
    };

    let tables_result = sqlx::query(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('session_message', 'message')",
    )
    .fetch_all(&mut connection)
    .await;
    let table_rows = match tables_result {
        Ok(rows) => rows,
        Err(error) => {
            return Err(format!(
                "could not inspect OpenCode database schema: {error}"
            ));
        }
    };

    let mut has_session_message = false;
    let mut has_legacy_message = false;
    for row in table_rows {
        let name: String = match row.try_get("name") {
            Ok(name) => name,
            Err(_) => continue,
        };
        if name == "session_message" {
            has_session_message = true;
        } else if name == "message" {
            has_legacy_message = true;
        }
    }

    let mut records = Vec::new();
    let mut malformed_timestamps = Vec::new();

    if has_session_message {
        let rows = match sqlx::query(
            "SELECT id, session_id, type, time_created, data FROM session_message WHERE type = 'assistant'",
        )
        .fetch_all(&mut connection)
        .await
        {
            Ok(rows) => rows,
            Err(error) => {
                return Err(format!(
                    "could not query OpenCode session_message table: {error}"
                ));
            }
        };
        for row in rows {
            let id: String = match row.try_get("id") {
                Ok(val) => val,
                Err(_) => continue,
            };
            let session_id: String = match row.try_get("session_id") {
                Ok(val) => val,
                Err(_) => String::new(),
            };
            let msg_type: String = match row.try_get("type") {
                Ok(val) => val,
                Err(_) => String::new(),
            };
            let time_created: i64 = match row.try_get("time_created") {
                Ok(val) => val,
                Err(_) => 0,
            };
            let data: String = match row.try_get("data") {
                Ok(val) => val,
                Err(_) => continue,
            };
            let created_opt = if time_created > 0 {
                Some(time_created)
            } else {
                None
            };
            match parse_message_record(
                &data,
                Some(&id),
                Some(&session_id),
                Some(&msg_type),
                created_opt,
            ) {
                Ok(Some(record)) => records.push(record),
                Ok(None) => {}
                Err(Some(ts)) => malformed_timestamps.push(ts),
                Err(None) => {}
            }
        }
    } else if has_legacy_message {
        let rows = match sqlx::query("SELECT id, session_id, time_created, data FROM message")
            .fetch_all(&mut connection)
            .await
        {
            Ok(rows) => rows,
            Err(error) => {
                return Err(format!("could not query OpenCode message table: {error}"));
            }
        };
        for row in rows {
            let id: String = match row.try_get("id") {
                Ok(val) => val,
                Err(_) => continue,
            };
            let session_id: String = match row.try_get("session_id") {
                Ok(val) => val,
                Err(_) => String::new(),
            };
            let time_created: i64 = match row.try_get("time_created") {
                Ok(val) => val,
                Err(_) => 0,
            };
            let data: String = match row.try_get("data") {
                Ok(val) => val,
                Err(_) => continue,
            };
            let created_opt = if time_created > 0 {
                Some(time_created)
            } else {
                None
            };
            match parse_message_record(&data, Some(&id), Some(&session_id), None, created_opt) {
                Ok(Some(record)) => records.push(record),
                Ok(None) => {}
                Err(Some(ts)) => malformed_timestamps.push(ts),
                Err(None) => {}
            }
        }
    }

    Ok((records, malformed_timestamps))
}

#[cfg(test)]
mod tests {
    use super::{read_database, read_message_json};
    use kingscode_protocol::UsageProviderKind;
    use sqlx::ConnectOptions;
    use sqlx::sqlite::SqliteConnectOptions;
    use std::fs;
    use tempfile::tempdir;

    #[tokio::test]
    async fn reads_v2_session_message_sqlite_database() {
        let dir = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let db_path = dir.path().join("opencode.db");
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let mut conn = match options.connect().await {
            Ok(conn) => conn,
            Err(error) => panic!("sqlite create failed: {error}"),
        };
        if let Err(error) = sqlx::query(
            "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL)",
        )
        .execute(&mut conn)
        .await
        {
            panic!("create table failed: {error}");
        }
        let assistant_data = r#"{"agent":"build","model":{"id":"claude-opus-4-5","providerID":"anthropic"},"cost":0.125,"tokens":{"input":1000,"output":200,"reasoning":50,"cache":{"read":400,"write":100}},"time":{"created":1795951064398,"completed":1795951068227}}"#;
        let zero_cost_data = r#"{"agent":"build","model":{"id":"google/gemini-2.5-pro","providerID":"google"},"cost":0,"tokens":{"input":500,"output":25,"reasoning":0,"cache":{"read":100,"write":0}},"time":{"created":1795952000000}}"#;
        let user_data = r#"{"text":"hello","time":{"created":1795951064000}}"#;

        for (id, msg_type, seq, tc, data) in [
            (
                "msg_1",
                "assistant",
                1,
                1_795_951_064_398_i64,
                assistant_data,
            ),
            (
                "msg_2",
                "assistant",
                2,
                1_795_952_000_000_i64,
                zero_cost_data,
            ),
            ("msg_3", "user", 3, 1_795_951_064_000_i64, user_data),
        ] {
            if let Err(error) = sqlx::query(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES (?, 'ses_1', ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(msg_type)
            .bind(seq)
            .bind(tc)
            .bind(tc)
            .bind(data)
            .execute(&mut conn)
            .await
            {
                panic!("insert failed: {error}");
            }
        }
        drop(conn);

        let (records, malformed) = match read_database(&db_path).await {
            Ok(res) => res,
            Err(error) => panic!("read_database failed: {error}"),
        };
        assert!(malformed.is_empty());
        assert_eq!(records.len(), 2);

        let Some(first) = records.first() else {
            panic!("expected first record");
        };
        assert_eq!(first.provider, UsageProviderKind::OpenCode);
        assert_eq!(first.model, "claude-opus-4-5");
        assert_eq!(first.session_id, "ses_1");
        assert_eq!(first.timestamp_ms, 1_795_951_068_227);
        assert_eq!(first.totals.uncached_input_tokens, 1000);
        assert_eq!(first.totals.cached_input_tokens, 400);
        assert_eq!(first.totals.cache_creation_tokens, 100);
        assert_eq!(first.totals.output_tokens, 250);
        assert_eq!(first.totals.reasoning_tokens, 50);
        assert_eq!(first.reported_cost_usd, Some(0.125));
        assert_eq!(first.dedupe_key.as_deref(), Some("opencode:msg_1"));

        let Some(second) = records.get(1) else {
            panic!("expected second record");
        };
        assert_eq!(second.model, "gemini-2.5-pro");
        assert_eq!(second.reported_cost_usd, None);
    }

    #[test]
    fn reads_legacy_storage_message_json() {
        let dir = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let path = dir.path().join("msg_legacy.json");
        let payload = r#"{
            "id": "msg_legacy",
            "sessionID": "ses_legacy",
            "role": "assistant",
            "time": { "created": 1793527200000 },
            "modelID": "gpt-5",
            "providerID": "openai",
            "cost": 0.04,
            "tokens": { "input": 300, "output": 40, "reasoning": 10, "cache": { "read": 50, "write": 0 } }
        }"#;
        if let Err(error) = fs::write(&path, payload) {
            panic!("write failed: {error}");
        }
        let Some((records, malformed)) = read_message_json(&path) else {
            panic!("expected parsed result");
        };
        assert!(malformed.is_empty());
        assert_eq!(records.len(), 1);
        let Some(record) = records.first() else {
            panic!("expected record");
        };
        assert_eq!(record.model, "gpt-5");
        assert_eq!(record.session_id, "ses_legacy");
        assert_eq!(record.totals.uncached_input_tokens, 300);
        assert_eq!(record.totals.cached_input_tokens, 50);
        assert_eq!(record.totals.output_tokens, 50);
        assert_eq!(record.totals.reasoning_tokens, 10);
        assert_eq!(record.reported_cost_usd, Some(0.04));
        assert_eq!(record.dedupe_key.as_deref(), Some("opencode:msg_legacy"));
    }

    #[tokio::test]
    async fn returns_err_when_database_is_missing_or_locked() {
        let dir = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let missing = dir.path().join("missing.db");
        assert!(read_database(&missing).await.is_err());

        let locked_path = dir.path().join("locked.db");
        let options = SqliteConnectOptions::new()
            .filename(&locked_path)
            .create_if_missing(true);
        let mut writer = match options.connect().await {
            Ok(conn) => conn,
            Err(error) => panic!("sqlite create failed: {error}"),
        };
        if let Err(error) = sqlx::query("CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL)")
            .execute(&mut writer)
            .await
        {
            panic!("create table failed: {error}");
        }
        if let Err(error) = sqlx::query("BEGIN EXCLUSIVE").execute(&mut writer).await {
            panic!("begin exclusive failed: {error}");
        }
        if let Err(error) = sqlx::query(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('m1', 's1', 'assistant', 1, 1000, 1000, '{}')",
        )
        .execute(&mut writer)
        .await
        {
            panic!("insert failed: {error}");
        }

        let result = read_database(&locked_path).await;
        assert!(result.is_err());

        let _ = sqlx::query("ROLLBACK").execute(&mut writer).await;
    }
}
