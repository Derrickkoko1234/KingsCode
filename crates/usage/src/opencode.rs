//! Reads usage from OpenCode's local SQLite database (`~/.local/share/opencode/opencode.db`)
//! and legacy per-message JSON files (`~/.local/share/opencode/storage/message/**/*.json`).

use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use kingscode_protocol::{UsageProviderKind, UsageTokenTotals};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Row, SqliteConnection};

use crate::records::{
    RollupBuilder, Speed, UsageRecord, UsageRollup, parse_timestamp_ms,
    rollup_malformed_timestamps, token_count,
};

/// Short timeout so a database locked by an active OpenCode process fails fast instead of
/// stalling the usage summary.
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_millis(50);

/// Maximum rows fetched per SQLite keyset page so large OpenCode databases never materialize
/// every historical message in RAM at once.
const OPENCODE_QUERY_BATCH_SIZE: i64 = 500;

/// Grace period after `time_created` during which an assistant message without `time.completed`
/// is treated as still streaming (re-read on the next scan rather than permanently finalized).
const OPENCODE_SETTLE_GRACE_MS: i64 = 10 * 60 * 1000;

/// Persisted cursor for incremental keyset reads of `opencode.db`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OpenCodeDbCursor {
    /// Active table (`"session_message"` or `"message"`) the cursor applies to.
    pub(crate) table: String,
    /// Highest `rowid` finalized into the cached rollups.
    #[serde(rename = "lastRowid")]
    pub(crate) last_rowid: i64,
}

/// Result of one bounded incremental scan of `opencode.db`.
pub(crate) struct OpenCodeIncrementalScan {
    /// True when previous cached rollups for `opencode.db` must be replaced (first scan, schema
    /// switch, or database truncation/vacuum).
    pub(crate) reset_cache: bool,
    /// Newly finalized rollups to merge into the persistent cache.
    pub(crate) finalized_rollups: Vec<UsageRollup>,
    /// Newly finalized malformed-record counts per 15-minute UTC slot.
    pub(crate) finalized_malformed: Vec<(i64, u64)>,
    /// In-flight (not yet finalized) rollups for the current query only; re-read on next scan.
    pub(crate) pending_rollups: Vec<UsageRollup>,
    /// In-flight malformed-record counts for the current query only.
    pub(crate) pending_malformed: Vec<(i64, u64)>,
    /// Updated cursor pointing to the last finalized rowid.
    pub(crate) cursor: OpenCodeDbCursor,
}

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

struct ParsedMessageOutcome {
    record: Option<UsageRecord>,
    is_completed: bool,
}

fn parse_message_record_with_status(
    raw_json: &str,
    row_id: Option<&str>,
    row_session_id: Option<&str>,
    row_type: Option<&str>,
    row_time_created_ms: Option<i64>,
) -> Result<ParsedMessageOutcome, Option<i64>> {
    let parsed: OpenCodeMessageData = match serde_json::from_str(raw_json) {
        Ok(data) => data,
        Err(_) => return Err(row_time_created_ms),
    };
    let completed_ms = parsed
        .time
        .as_ref()
        .and_then(|time| parse_timestamp_ms(time.completed.as_ref()));
    let is_completed = completed_ms.is_some();
    let is_assistant = match row_type {
        Some(message_type) => message_type == "assistant",
        None => parsed.role.as_deref() == Some("assistant"),
    };
    if !is_assistant {
        return Ok(ParsedMessageOutcome {
            record: None,
            is_completed: true,
        });
    }

    let timestamp_ms = completed_ms
        .or_else(|| {
            parsed
                .time
                .as_ref()
                .and_then(|time| parse_timestamp_ms(time.created.as_ref()))
        })
        .or(row_time_created_ms);
    let Some(timestamp_ms) = timestamp_ms else {
        return Ok(ParsedMessageOutcome {
            record: None,
            is_completed,
        });
    };

    let Some(tokens) = parsed.tokens.as_ref() else {
        return Ok(ParsedMessageOutcome {
            record: None,
            is_completed,
        });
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
        return Ok(ParsedMessageOutcome {
            record: None,
            is_completed,
        });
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
        return Ok(ParsedMessageOutcome {
            record: None,
            is_completed,
        });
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

    Ok(ParsedMessageOutcome {
        record: Some(UsageRecord {
            provider: UsageProviderKind::OpenCode,
            timestamp_ms,
            model,
            session_id,
            totals,
            cache_creation_1h_tokens: 0,
            reported_cost_usd,
            speed: Speed::Standard,
            dedupe_key,
        }),
        is_completed,
    })
}

fn parse_message_record(
    raw_json: &str,
    row_id: Option<&str>,
    row_session_id: Option<&str>,
    row_type: Option<&str>,
    row_time_created_ms: Option<i64>,
) -> Result<Option<UsageRecord>, Option<i64>> {
    match parse_message_record_with_status(
        raw_json,
        row_id,
        row_session_id,
        row_type,
        row_time_created_ms,
    ) {
        Ok(outcome) => Ok(outcome.record),
        Err(ts) => Err(ts),
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenCodeTable {
    SessionMessage,
    LegacyMessage,
}

impl OpenCodeTable {
    fn name(self) -> &'static str {
        match self {
            Self::SessionMessage => "session_message",
            Self::LegacyMessage => "message",
        }
    }
}

async fn detect_opencode_table(
    connection: &mut SqliteConnection,
) -> Result<Option<OpenCodeTable>, String> {
    let table_rows = match sqlx::query(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('session_message', 'message')",
    )
    .fetch_all(&mut *connection)
    .await
    {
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
    if has_session_message {
        Ok(Some(OpenCodeTable::SessionMessage))
    } else if has_legacy_message {
        Ok(Some(OpenCodeTable::LegacyMessage))
    } else {
        Ok(None)
    }
}

async fn query_max_rowid(
    connection: &mut SqliteConnection,
    table: OpenCodeTable,
) -> Result<i64, String> {
    let sql = match table {
        OpenCodeTable::SessionMessage => {
            "SELECT COALESCE(MAX(rowid), 0) AS max_rowid FROM session_message"
        }
        OpenCodeTable::LegacyMessage => "SELECT COALESCE(MAX(rowid), 0) AS max_rowid FROM message",
    };
    let row = match sqlx::query(sql).fetch_one(&mut *connection).await {
        Ok(row) => row,
        Err(error) => {
            return Err(format!(
                "could not inspect OpenCode {} rowid cursor: {error}",
                table.name()
            ));
        }
    };
    match row.try_get::<i64, _>("max_rowid") {
        Ok(max_rowid) => Ok(max_rowid),
        Err(error) => Err(format!("could not read OpenCode max_rowid: {error}")),
    }
}

struct OpenCodeRawRow {
    rowid: i64,
    id: String,
    session_id: String,
    msg_type: Option<String>,
    time_created: i64,
    data: String,
}

/// Fetches one bounded keyset page (`rowid > after_rowid`, at most `OPENCODE_QUERY_BATCH_SIZE`
/// rows) from the active OpenCode message table.
async fn fetch_opencode_page(
    connection: &mut SqliteConnection,
    table: OpenCodeTable,
    after_rowid: i64,
) -> Result<Vec<OpenCodeRawRow>, String> {
    let rows = match table {
        OpenCodeTable::SessionMessage => {
            match sqlx::query(
                "SELECT rowid, id, session_id, type, time_created, data \
                 FROM session_message \
                 WHERE type = 'assistant' AND rowid > ? \
                 ORDER BY rowid ASC \
                 LIMIT ?",
            )
            .bind(after_rowid)
            .bind(OPENCODE_QUERY_BATCH_SIZE)
            .fetch_all(&mut *connection)
            .await
            {
                Ok(rows) => rows,
                Err(error) => {
                    return Err(format!(
                        "could not query OpenCode session_message table: {error}"
                    ));
                }
            }
        }
        OpenCodeTable::LegacyMessage => {
            match sqlx::query(
                "SELECT rowid, id, session_id, time_created, data \
                 FROM message \
                 WHERE rowid > ? \
                 ORDER BY rowid ASC \
                 LIMIT ?",
            )
            .bind(after_rowid)
            .bind(OPENCODE_QUERY_BATCH_SIZE)
            .fetch_all(&mut *connection)
            .await
            {
                Ok(rows) => rows,
                Err(error) => {
                    return Err(format!("could not query OpenCode message table: {error}"));
                }
            }
        }
    };

    let mut page = Vec::with_capacity(rows.len());
    for row in rows {
        let rowid: i64 = match row.try_get("rowid") {
            Ok(val) => val,
            Err(_) => continue,
        };
        let id: String = match row.try_get("id") {
            Ok(val) => val,
            Err(_) => continue,
        };
        let session_id: String = match row.try_get("session_id") {
            Ok(val) => val,
            Err(_) => String::new(),
        };
        let msg_type = match table {
            OpenCodeTable::SessionMessage => match row.try_get::<String, _>("type") {
                Ok(val) => Some(val),
                Err(_) => Some(String::new()),
            },
            OpenCodeTable::LegacyMessage => None,
        };
        let time_created: i64 = match row.try_get("time_created") {
            Ok(val) => val,
            Err(_) => 0,
        };
        let data: String = match row.try_get("data") {
            Ok(val) => val,
            Err(_) => continue,
        };
        page.push(OpenCodeRawRow {
            rowid,
            id,
            session_id,
            msg_type,
            time_created,
            data,
        });
    }
    Ok(page)
}

/// Reads assistant message usage incrementally from OpenCode's SQLite database in bounded pages
/// (`LIMIT 500`, `WHERE rowid > last_rowid`), folding each page directly into compact rollups so
/// historical rows are never materialized all at once in RAM.
///
/// Messages that have not yet written `time.completed` and are newer than
/// [`OPENCODE_SETTLE_GRACE_MS`] are returned as `pending_rollups` without advancing the persisted
/// cursor past them, so streaming updates are re-read cleanly on the next scan without double
/// counting.
pub(crate) async fn read_database_incremental(
    db_path: &Path,
    existing_cursor: Option<&OpenCodeDbCursor>,
    now_ms: i64,
) -> Result<OpenCodeIncrementalScan, String> {
    let options = SqliteConnectOptions::new()
        .filename(db_path)
        .read_only(true)
        .busy_timeout(SQLITE_BUSY_TIMEOUT);
    let mut connection = match options.connect().await {
        Ok(connection) => connection,
        Err(error) => return Err(format!("could not open OpenCode database: {error}")),
    };

    let Some(table) = (match detect_opencode_table(&mut connection).await {
        Ok(table) => table,
        Err(error) => return Err(error),
    }) else {
        return Ok(OpenCodeIncrementalScan {
            reset_cache: existing_cursor.is_some(),
            finalized_rollups: Vec::new(),
            finalized_malformed: Vec::new(),
            pending_rollups: Vec::new(),
            pending_malformed: Vec::new(),
            cursor: OpenCodeDbCursor::default(),
        });
    };

    let max_rowid = match query_max_rowid(&mut connection, table).await {
        Ok(max_rowid) => max_rowid,
        Err(error) => return Err(error),
    };

    let can_resume = match existing_cursor {
        Some(cursor) => {
            cursor.table == table.name() && cursor.last_rowid >= 0 && max_rowid >= cursor.last_rowid
        }
        None => false,
    };
    let reset_cache = !can_resume;
    let mut batch_after_rowid = match existing_cursor {
        Some(cursor) if can_resume => cursor.last_rowid,
        _ => 0,
    };
    let mut finalized_last_rowid = batch_after_rowid;
    let mut saw_unfinalized = false;

    let mut finalized_builder = RollupBuilder::default();
    let mut finalized_malformed_ts = Vec::new();
    let mut pending_builder = RollupBuilder::default();
    let mut pending_malformed_ts = Vec::new();

    let batch_limit_usize = match usize::try_from(OPENCODE_QUERY_BATCH_SIZE) {
        Ok(limit) => limit,
        Err(_) => 500,
    };

    loop {
        let page = match fetch_opencode_page(&mut connection, table, batch_after_rowid).await {
            Ok(page) => page,
            Err(error) => return Err(error),
        };
        if page.is_empty() {
            break;
        }
        let page_len = page.len();
        for row in page {
            batch_after_rowid = row.rowid;
            let created_opt = if row.time_created > 0 {
                Some(row.time_created)
            } else {
                None
            };
            let settled_by_age = row.time_created > 0
                && now_ms.saturating_sub(row.time_created) >= OPENCODE_SETTLE_GRACE_MS;

            match parse_message_record_with_status(
                &row.data,
                Some(&row.id),
                Some(&row.session_id),
                row.msg_type.as_deref(),
                created_opt,
            ) {
                Ok(outcome) => {
                    let row_finalized = outcome.is_completed || settled_by_age;
                    if !row_finalized {
                        saw_unfinalized = true;
                    }
                    if !saw_unfinalized {
                        if let Some(record) = outcome.record {
                            finalized_builder.add_record(record);
                        }
                        finalized_last_rowid = row.rowid;
                    } else if let Some(record) = outcome.record {
                        pending_builder.add_record(record);
                    }
                }
                Err(ts_opt) => {
                    if !settled_by_age {
                        saw_unfinalized = true;
                    }
                    if !saw_unfinalized {
                        if let Some(ts) = ts_opt {
                            finalized_malformed_ts.push(ts);
                        }
                        finalized_last_rowid = row.rowid;
                    } else if let Some(ts) = ts_opt {
                        pending_malformed_ts.push(ts);
                    }
                }
            }
        }
        if page_len < batch_limit_usize {
            break;
        }
    }

    Ok(OpenCodeIncrementalScan {
        reset_cache,
        finalized_rollups: finalized_builder.finish(),
        finalized_malformed: rollup_malformed_timestamps(&finalized_malformed_ts),
        pending_rollups: pending_builder.finish(),
        pending_malformed: rollup_malformed_timestamps(&pending_malformed_ts),
        cursor: OpenCodeDbCursor {
            table: table.name().to_string(),
            last_rowid: finalized_last_rowid,
        },
    })
}

async fn stream_opencode_rows<F>(db_path: &Path, mut on_row: F) -> Result<(), String>
where
    F: FnMut(OpenCodeRawRow),
{
    let options = SqliteConnectOptions::new()
        .filename(db_path)
        .read_only(true)
        .busy_timeout(SQLITE_BUSY_TIMEOUT);
    let mut connection = match options.connect().await {
        Ok(connection) => connection,
        Err(error) => return Err(format!("could not open OpenCode database: {error}")),
    };

    let Some(table) = (match detect_opencode_table(&mut connection).await {
        Ok(table) => table,
        Err(error) => return Err(error),
    }) else {
        return Ok(());
    };

    let mut after_rowid = 0i64;
    let batch_limit_usize = match usize::try_from(OPENCODE_QUERY_BATCH_SIZE) {
        Ok(limit) => limit,
        Err(_) => 500,
    };

    loop {
        let page = match fetch_opencode_page(&mut connection, table, after_rowid).await {
            Ok(page) => page,
            Err(error) => return Err(error),
        };
        if page.is_empty() {
            break;
        }
        let page_len = page.len();
        for row in page {
            after_rowid = row.rowid;
            on_row(row);
        }
        if page_len < batch_limit_usize {
            break;
        }
    }

    Ok(())
}

/// Streams assistant messages from `opencode.db` in bounded keyset batches and keeps only parsed
/// records and malformed timestamps inside `[since_ms, until_ms)` for unaligned hourly windows.
pub(crate) async fn read_database_records_in_window(
    db_path: &Path,
    since_ms: i64,
    until_ms: i64,
) -> Result<(Vec<UsageRecord>, u64), String> {
    let mut records = Vec::new();
    let mut malformed = 0u64;
    if let Err(error) = stream_opencode_rows(db_path, |row| {
        let created_opt = if row.time_created > 0 {
            Some(row.time_created)
        } else {
            None
        };
        match parse_message_record(
            &row.data,
            Some(&row.id),
            Some(&row.session_id),
            row.msg_type.as_deref(),
            created_opt,
        ) {
            Ok(Some(record)) => {
                if record.timestamp_ms >= since_ms && record.timestamp_ms < until_ms {
                    records.push(record);
                }
            }
            Ok(None) => {}
            Err(Some(ts)) => {
                if ts >= since_ms && ts < until_ms {
                    malformed = malformed.saturating_add(1);
                }
            }
            Err(None) => {}
        }
    })
    .await
    {
        return Err(error);
    }
    Ok((records, malformed))
}

/// Reads assistant message usage from OpenCode's SQLite database in strict read-only mode using
/// bounded keyset pagination without copying or migrating the database.
#[cfg(test)]
pub(crate) async fn read_database(db_path: &Path) -> Result<(Vec<UsageRecord>, Vec<i64>), String> {
    let mut records = Vec::new();
    let mut malformed_timestamps = Vec::new();
    if let Err(error) = stream_opencode_rows(db_path, |row| {
        let created_opt = if row.time_created > 0 {
            Some(row.time_created)
        } else {
            None
        };
        match parse_message_record(
            &row.data,
            Some(&row.id),
            Some(&row.session_id),
            row.msg_type.as_deref(),
            created_opt,
        ) {
            Ok(Some(record)) => records.push(record),
            Ok(None) => {}
            Err(Some(ts)) => malformed_timestamps.push(ts),
            Err(None) => {}
        }
    })
    .await
    {
        return Err(error);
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

    #[tokio::test]
    async fn incremental_cursor_reads_only_new_rows_handles_inflight_and_resets_on_truncation() {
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

        let now_ms = 1_795_952_000_000_i64;
        // Row 1: completed assistant message -> finalized immediately.
        let msg1 = r#"{"model":{"id":"claude-opus-4-5"},"tokens":{"input":100,"output":20,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795951900000,"completed":1795951905000}}"#;
        // Row 2: in-flight streaming message (no `completed`, created 5s ago) -> pending!
        let msg2_inflight = r#"{"model":{"id":"claude-opus-4-5"},"tokens":{"input":50,"output":10,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795951995000}}"#;
        for (id, seq, tc, data) in [
            ("m1", 1, 1_795_951_900_000_i64, msg1),
            ("m2", 2, 1_795_951_995_000_i64, msg2_inflight),
        ] {
            if let Err(error) = sqlx::query(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES (?, 'ses_1', 'assistant', ?, ?, ?, ?)",
            )
            .bind(id)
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

        // First scan: m1 finalized (cursor stops at rowid 1), m2 returned as pending.
        let scan1 = match super::read_database_incremental(&db_path, None, now_ms).await {
            Ok(scan) => scan,
            Err(error) => panic!("scan1 failed: {error}"),
        };
        assert!(scan1.reset_cache);
        assert_eq!(scan1.cursor.table, "session_message");
        assert_eq!(scan1.cursor.last_rowid, 1);
        assert_eq!(scan1.finalized_rollups.len(), 1);
        assert_eq!(
            scan1
                .finalized_rollups
                .first()
                .map(|r| r.totals.uncached_input_tokens),
            Some(100)
        );
        assert_eq!(scan1.pending_rollups.len(), 1);
        assert_eq!(
            scan1
                .pending_rollups
                .first()
                .map(|r| r.totals.uncached_input_tokens),
            Some(50)
        );

        // Now m2 finishes streaming (updated in place with final tokens + completed) and m3 arrives.
        let msg2_done = r#"{"model":{"id":"claude-opus-4-5"},"tokens":{"input":200,"output":40,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795951995000,"completed":1795952002000}}"#;
        let msg3_done = r#"{"model":{"id":"gemini-2.5-pro"},"tokens":{"input":300,"output":60,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795952003000,"completed":1795952005000}}"#;
        if let Err(error) = sqlx::query("UPDATE session_message SET data = ? WHERE id = 'm2'")
            .bind(msg2_done)
            .execute(&mut conn)
            .await
        {
            panic!("update m2 failed: {error}");
        }
        if let Err(error) = sqlx::query(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('m3', 'ses_1', 'assistant', 3, 1795952003000, 1795952005000, ?)",
        )
        .bind(msg3_done)
        .execute(&mut conn)
        .await
        {
            panic!("insert m3 failed: {error}");
        }

        // Second scan resumes from rowid > 1: reads ONLY m2 (finalized) + m3, never re-reading m1!
        let scan2 =
            match super::read_database_incremental(&db_path, Some(&scan1.cursor), now_ms + 10_000)
                .await
            {
                Ok(scan) => scan,
                Err(error) => panic!("scan2 failed: {error}"),
            };
        assert!(!scan2.reset_cache);
        assert_eq!(scan2.cursor.last_rowid, 3);
        assert!(scan2.pending_rollups.is_empty());
        let total_delta_input: u64 = scan2
            .finalized_rollups
            .iter()
            .map(|r| r.totals.uncached_input_tokens)
            .sum();
        assert_eq!(total_delta_input, 500); // 200 (m2 final) + 300 (m3), NOT m1's 100!

        // Third scan with no new rows returns empty delta and keeps cursor at 3.
        let scan3 =
            match super::read_database_incremental(&db_path, Some(&scan2.cursor), now_ms + 20_000)
                .await
            {
                Ok(scan) => scan,
                Err(error) => panic!("scan3 failed: {error}"),
            };
        assert!(!scan3.reset_cache);
        assert_eq!(scan3.cursor.last_rowid, 3);
        assert!(scan3.finalized_rollups.is_empty());
        assert!(scan3.pending_rollups.is_empty());

        // Truncating the table drops MAX(rowid) below cursor -> triggers safe full rebuild.
        if let Err(error) = sqlx::query("DELETE FROM session_message")
            .execute(&mut conn)
            .await
        {
            panic!("delete failed: {error}");
        }
        let scan4 =
            match super::read_database_incremental(&db_path, Some(&scan3.cursor), now_ms + 30_000)
                .await
            {
                Ok(scan) => scan,
                Err(error) => panic!("scan4 failed: {error}"),
            };
        assert!(scan4.reset_cache);
        assert_eq!(scan4.cursor.last_rowid, 0);
        assert!(scan4.finalized_rollups.is_empty());
    }
}
