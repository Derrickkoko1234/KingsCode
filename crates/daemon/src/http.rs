//! HTTP endpoints for environment discovery, daemon health, system metadata,
//! environment probes, byte-range blob reads, and attachment upload/asset serving.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kingscode_core::CoreError;
use kingscode_protocol::{AttachmentRef, EnvHealth, SystemInfo};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::DaemonState;

pub const MAX_IMAGE_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_FILE_ATTACHMENT_BYTES: usize = 50 * 1024 * 1024;
pub const CAPABILITY_TOKEN_TTL_MS: i64 = 10 * 60 * 1000;
/// Most outstanding tokens kept per map (upload, asset). Reaching it evicts the token closest to
/// expiry, so a client that mints URLs in a loop cannot grow the daemon's memory without bound.
pub const MAX_CAPABILITY_TOKENS: usize = 16_384;
/// How often expired capability tokens are swept when nothing touches the maps.
pub const CAPABILITY_TOKEN_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

/// A short-lived capability token entry.
pub trait CapabilityToken {
    fn expires_at_ms(&self) -> i64;
}

impl CapabilityToken for PendingUploadToken {
    fn expires_at_ms(&self) -> i64 {
        self.expires_at_ms
    }
}

impl CapabilityToken for AssetAccessToken {
    fn expires_at_ms(&self) -> i64 {
        self.expires_at_ms
    }
}

/// Drops every token that expired before `now_ms`.
pub fn prune_expired_tokens<T: CapabilityToken>(map: &mut HashMap<String, T>, now_ms: i64) {
    map.retain(|_, item| item.expires_at_ms() >= now_ms);
}

/// Inserts `value` under `token` after pruning expired entries, evicting the tokens closest to
/// expiry while the map is at `MAX_CAPABILITY_TOKENS`.
pub fn insert_capability_token<T: CapabilityToken>(
    map: &mut HashMap<String, T>,
    token: String,
    value: T,
    now_ms: i64,
) {
    prune_expired_tokens(map, now_ms);
    while map.len() >= MAX_CAPABILITY_TOKENS {
        let Some(oldest) = map
            .iter()
            .min_by_key(|(_, item)| item.expires_at_ms())
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        map.remove(&oldest);
    }
    map.insert(token, value);
}

/// Prunes expired tokens from both capability maps.
pub fn sweep_capability_tokens(state: &DaemonState, now_ms: i64) {
    prune_expired_tokens(&mut state.upload_tokens.lock(), now_ms);
    prune_expired_tokens(&mut state.asset_tokens.lock(), now_ms);
}

/// Sweeps expired capability tokens every `CAPABILITY_TOKEN_SWEEP_INTERVAL` until shutdown, so
/// they do not linger while no upload or asset request touches the maps.
pub fn spawn_capability_token_sweeper(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(CAPABILITY_TOKEN_SWEEP_INTERVAL).await;
            if state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            sweep_capability_tokens(&state, now_epoch_ms());
        }
    });
}

#[derive(Debug, Clone)]
pub struct PendingUploadToken {
    pub attachment_id: String,
    pub name: String,
    pub mime_type: String,
    pub max_bytes: usize,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone)]
pub enum AssetTarget {
    Blob { blob_id: String },
    WorkspaceFile { cwd: String, path: String },
}

#[derive(Debug, Clone)]
pub struct AssetAccessToken {
    pub target: AssetTarget,
    pub file_name: String,
    pub mime_type: Option<String>,
    pub disposition: Option<String>,
    pub expires_at_ms: i64,
}

pub(crate) fn now_epoch_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(dur) => match i64::try_from(dur.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

pub(crate) fn mint_random_token() -> Result<String, String> {
    let mut bytes = [0u8; 24];
    if let Err(err) = getrandom::fill(&mut bytes) {
        return Err(format!("generate random token: {err}"));
    }
    let mut hex = String::with_capacity(48);
    for byte in bytes {
        if let Err(err) = write!(hex, "{byte:02x}") {
            return Err(format!("encode random token: {err}"));
        }
    }
    Ok(hex)
}

pub(crate) fn is_supported_image_mime(mime: &str) -> bool {
    let lower = mime.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

pub(crate) fn is_safe_inline_mime(mime: &str) -> bool {
    let base = match mime.split(';').next() {
        Some(part) => part.trim().to_ascii_lowercase(),
        None => String::new(),
    };
    matches!(
        base.as_str(),
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "application/pdf"
            | "audio/mpeg"
            | "audio/mp4"
            | "audio/ogg"
            | "audio/wav"
            | "audio/webm"
            | "video/mp4"
            | "video/webm"
            | "video/quicktime"
    )
}

pub(crate) fn sanitize_url_filename(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_control()
            || ch.is_whitespace()
            || matches!(ch, '/' | '\\' | '?' | '#' | '"' | '\'' | '<' | '>')
        {
            out.push('_');
        } else {
            out.push(ch);
        }
        if out.len() >= 180 {
            break;
        }
    }
    let trimmed = out.trim_matches('.');
    if trimmed.is_empty() || out.eq_ignore_ascii_case("%2e") || out.eq_ignore_ascii_case("%2e%2e") {
        "attachment.bin".to_string()
    } else {
        out
    }
}

fn sanitize_header_filename(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if !ch.is_control() && !matches!(ch, '"' | '\\' | '/' | '\r' | '\n') {
            out.push(ch);
        }
    }
    if out.trim().is_empty() {
        "attachment.bin".to_string()
    } else {
        out
    }
}

fn content_disposition_header(
    requested_disposition: Option<&str>,
    mime_type: &str,
    filename: &str,
) -> Option<HeaderValue> {
    let safe_name = sanitize_header_filename(filename);
    let allow_inline =
        requested_disposition != Some("attachment") && is_safe_inline_mime(mime_type);
    let value = if allow_inline {
        format!("inline; filename=\"{safe_name}\"")
    } else {
        format!("attachment; filename=\"{safe_name}\"")
    };
    HeaderValue::from_str(&value).ok()
}

fn parse_byte_range(raw: &str, total: u64) -> Option<(u64, u64)> {
    let Some(spec) = raw.trim().strip_prefix("bytes=") else {
        return None;
    };
    if spec.contains(',') {
        return None;
    }
    let Some((start_str, end_str)) = spec.split_once('-') else {
        return None;
    };
    if total == 0 {
        return None;
    }
    if start_str.is_empty() {
        let Ok(suffix) = end_str.trim().parse::<u64>() else {
            return None;
        };
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let Ok(start) = start_str.trim().parse::<u64>() else {
        return None;
    };
    if start >= total {
        return None;
    }
    let end = if end_str.trim().is_empty() {
        total - 1
    } else {
        let Ok(parsed_end) = end_str.trim().parse::<u64>() else {
            return None;
        };
        if parsed_end < start {
            return None;
        }
        parsed_end.min(total - 1)
    };
    Some((start, end))
}

fn map_core_http_error(err: CoreError) -> Response {
    let status = match err {
        CoreError::NotFound(_) => StatusCode::NOT_FOUND,
        CoreError::InvalidInput(_) => StatusCode::BAD_REQUEST,
        CoreError::InvalidState(_) => StatusCode::CONFLICT,
        CoreError::Database(_) | CoreError::Io(_) | CoreError::Serialization(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    };
    (status, err.to_string()).into_response()
}

fn map_platform_os(os: &str) -> &'static str {
    if os.eq_ignore_ascii_case("macos") || os.eq_ignore_ascii_case("darwin") {
        "darwin"
    } else if os.eq_ignore_ascii_case("windows") || os.eq_ignore_ascii_case("win32") {
        "windows"
    } else if os.eq_ignore_ascii_case("linux") {
        "linux"
    } else {
        "unknown"
    }
}

fn map_platform_arch(arch: &str) -> &'static str {
    if arch.eq_ignore_ascii_case("aarch64") || arch.eq_ignore_ascii_case("arm64") {
        "arm64"
    } else if arch.eq_ignore_ascii_case("x86_64")
        || arch.eq_ignore_ascii_case("x64")
        || arch.eq_ignore_ascii_case("amd64")
    {
        "x64"
    } else {
        "other"
    }
}

/// Returns the T3-compatible environment descriptor for `GET /.well-known/t3/environment`.
pub async fn environment_descriptor_handler(State(state): State<Arc<DaemonState>>) -> Json<Value> {
    let info = state.system_info();
    let trimmed_version = info.version.trim();
    let server_version = if trimmed_version.is_empty() {
        "0.1.0"
    } else {
        trimmed_version
    };

    Json(json!({
        "environmentId": info.environment_id,
        "label": "KingsCode Local",
        "platform": {
            "os": map_platform_os(&info.os),
            "arch": map_platform_arch(&info.arch),
            "machine": "desktop",
        },
        "serverVersion": server_version,
        "orchestrationProtocolVersion": 2,
        "capabilities": {
            "repositoryIdentity": false,
            "connectionProbe": true,
            "threadStop": true,
        },
    }))
}

pub async fn health_handler() -> Json<Value> {
    Json(json!({ "ok": true }))
}

pub async fn system_info_handler(State(state): State<Arc<DaemonState>>) -> Json<SystemInfo> {
    Json(state.system_info())
}

pub async fn env_health_handler(State(state): State<Arc<DaemonState>>) -> Json<EnvHealth> {
    Json(state.env_resolver.current_health())
}

#[cfg(feature = "test-bootstrap")]
pub async fn test_bootstrap_handler(
    State(state): State<Arc<DaemonState>>,
) -> Json<kingscode_protocol::DaemonBootstrap> {
    Json(state.bootstrap())
}

pub async fn blob_get_handler(
    State(state): State<Arc<DaemonState>>,
    Path(blob_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let record = match state.store.get_blob(&blob_id).await {
        Ok(rec) => rec,
        Err(err) => return map_core_http_error(err),
    };
    let total = match u64::try_from(record.size_bytes.max(0)) {
        Ok(n) => n,
        Err(_) => 0,
    };

    if let Some(range_header) = headers.get(header::RANGE) {
        let Ok(range_str) = range_header.to_str() else {
            return (StatusCode::RANGE_NOT_SATISFIABLE, "Invalid Range header").into_response();
        };
        let Some((start, end)) = parse_byte_range(range_str, total) else {
            let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total}")) {
                resp.headers_mut().insert(header::CONTENT_RANGE, val);
            }
            return resp;
        };
        let len_u64 = end.saturating_sub(start).saturating_add(1);
        let limit = match usize::try_from(len_u64) {
            Ok(n) => n,
            Err(_) => MAX_FILE_ATTACHMENT_BYTES,
        };
        let (_, bytes) = match state.store.read_blob_range(&blob_id, start, limit).await {
            Ok(res) => res,
            Err(err) => return map_core_http_error(err),
        };
        let bytes_len_u64 = match u64::try_from(bytes.len()) {
            Ok(n) => n,
            Err(_) => 0,
        };
        let actual_end = start.saturating_add(bytes_len_u64.saturating_sub(1));
        let mut resp = (StatusCode::PARTIAL_CONTENT, bytes).into_response();
        let h = resp.headers_mut();
        if let Ok(ct) = HeaderValue::from_str(&record.mime_type) {
            h.insert(header::CONTENT_TYPE, ct);
        }
        h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        if let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{actual_end}/{total}")) {
            h.insert(header::CONTENT_RANGE, cr);
        }
        if let Some(cd) =
            content_disposition_header(Some("inline"), &record.mime_type, &format!("{blob_id}.bin"))
        {
            h.insert(header::CONTENT_DISPOSITION, cd);
        }
        return resp;
    }

    let (_, bytes) = match state.store.read_blob_bytes(&blob_id).await {
        Ok(res) => res,
        Err(err) => return map_core_http_error(err),
    };
    let mut resp = (StatusCode::OK, bytes).into_response();
    let h = resp.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(&record.mime_type) {
        h.insert(header::CONTENT_TYPE, ct);
    }
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Some(cd) =
        content_disposition_header(Some("inline"), &record.mime_type, &format!("{blob_id}.bin"))
    {
        h.insert(header::CONTENT_DISPOSITION, cd);
    }
    resp
}

pub async fn attachments_upload_bearer_handler(
    State(state): State<Arc<DaemonState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.is_empty() {
        return (StatusCode::BAD_REQUEST, "Attachment body must not be empty").into_response();
    }
    let mime_type = match headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        Some(raw) if !raw.trim().is_empty() => raw.trim().to_string(),
        _ => "application/octet-stream".to_string(),
    };
    let max_bytes = if mime_type.to_ascii_lowercase().starts_with("image/") {
        MAX_IMAGE_ATTACHMENT_BYTES
    } else {
        MAX_FILE_ATTACHMENT_BYTES
    };
    if body.len() > max_bytes {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "Attachment exceeds size limit",
        )
            .into_response();
    }

    let name = match headers
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => "attachment.bin".to_string(),
    };
    let thread_id = headers
        .get("x-thread-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let id = Uuid::new_v4().to_string();
    let record = match state
        .store
        .store_blob_with_id(&id, thread_id.as_deref(), "attachment", &mime_type, &body)
        .await
    {
        Ok(rec) => rec,
        Err(err) => return map_core_http_error(err),
    };
    let path = state
        .store
        .blob_abs_path(&record)
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let size_bytes = match u64::try_from(record.size_bytes.max(0)) {
        Ok(n) => n,
        Err(_) => 0,
    };

    (
        StatusCode::CREATED,
        Json(AttachmentRef {
            id: record.id,
            name,
            mime_type: record.mime_type,
            size_bytes,
            path,
        }),
    )
        .into_response()
}

pub async fn attachment_upload_with_token_handler(
    State(state): State<Arc<DaemonState>>,
    Path(token): Path<String>,
    body: Bytes,
) -> Response {
    let now_ms = now_epoch_ms();
    let entry_opt = {
        let mut guard = state.upload_tokens.lock();
        prune_expired_tokens(&mut guard, now_ms);
        guard.remove(&token)
    };
    let Some(entry) = entry_opt else {
        return (StatusCode::NOT_FOUND, "Upload token missing or expired").into_response();
    };
    if body.is_empty() {
        return (StatusCode::BAD_REQUEST, "Attachment body must not be empty").into_response();
    }
    if body.len() > entry.max_bytes {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "Attachment exceeds declared upload limit",
        )
            .into_response();
    }

    let record = match state
        .store
        .store_blob_with_id(
            &entry.attachment_id,
            None,
            "attachment",
            &entry.mime_type,
            &body,
        )
        .await
    {
        Ok(rec) => rec,
        Err(err) => return map_core_http_error(err),
    };

    (
        StatusCode::OK,
        Json(json!({
            "attachmentId": record.id,
            "name": entry.name,
            "sizeBytes": record.size_bytes,
        })),
    )
        .into_response()
}

pub async fn asset_get_handler(
    State(state): State<Arc<DaemonState>>,
    Path((token, filename)): Path<(String, String)>,
) -> Response {
    let now_ms = now_epoch_ms();
    let entry_opt = {
        let mut guard = state.asset_tokens.lock();
        prune_expired_tokens(&mut guard, now_ms);
        guard.get(&token).cloned()
    };
    let Some(entry) = entry_opt else {
        return (StatusCode::NOT_FOUND, "Asset token missing or expired").into_response();
    };

    match entry.target {
        AssetTarget::Blob { blob_id } => {
            let (record, bytes) = match state.store.read_blob_bytes(&blob_id).await {
                Ok(res) => res,
                Err(err) => return map_core_http_error(err),
            };
            let mime = match entry.mime_type {
                Some(ref m) if !m.trim().is_empty() => m.as_str(),
                _ => record.mime_type.as_str(),
            };
            let display_name = if entry.file_name.trim().is_empty() {
                filename.as_str()
            } else {
                entry.file_name.as_str()
            };
            build_asset_response(bytes, mime, entry.disposition.as_deref(), display_name)
        }
        AssetTarget::WorkspaceFile { cwd, path } => {
            let read_res = tokio::task::spawn_blocking(move || {
                kingscode_git::workspace_fs::read_asset_file_bytes(&cwd, &path)
            })
            .await;
            let (_abs_path, bytes, guessed_mime) = match read_res {
                Ok(Ok(res)) => res,
                Ok(Err(kingscode_git::GitError::OutsideRoot(msg))) => {
                    return (StatusCode::FORBIDDEN, msg).into_response();
                }
                Ok(Err(kingscode_git::GitError::NotFound(msg))) => {
                    return (StatusCode::NOT_FOUND, msg).into_response();
                }
                Ok(Err(err)) => {
                    return (StatusCode::BAD_REQUEST, err.to_string()).into_response();
                }
                Err(err) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("asset task failed: {err}"),
                    )
                        .into_response();
                }
            };
            let mime = match entry.mime_type {
                Some(ref m) if !m.trim().is_empty() => m.as_str(),
                _ => guessed_mime.as_str(),
            };
            let display_name = if entry.file_name.trim().is_empty() {
                filename.as_str()
            } else {
                entry.file_name.as_str()
            };
            build_asset_response(bytes, mime, entry.disposition.as_deref(), display_name)
        }
    }
}

fn build_asset_response(
    bytes: Vec<u8>,
    mime: &str,
    requested_disposition: Option<&str>,
    display_name: &str,
) -> Response {
    let mut resp = (StatusCode::OK, bytes).into_response();
    let h = resp.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(mime) {
        h.insert(header::CONTENT_TYPE, ct);
    }
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    if let Some(cd) = content_disposition_header(requested_disposition, mime, display_name) {
        h.insert(header::CONTENT_DISPOSITION, cd);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upload(expires_at_ms: i64) -> PendingUploadToken {
        PendingUploadToken {
            attachment_id: "a".to_string(),
            name: "n".to_string(),
            mime_type: "text/plain".to_string(),
            max_bytes: 1,
            expires_at_ms,
        }
    }

    #[test]
    fn prune_drops_only_expired_tokens() {
        let mut map = HashMap::new();
        map.insert("expired".to_string(), upload(99));
        map.insert("boundary".to_string(), upload(100));
        map.insert("live".to_string(), upload(200));
        prune_expired_tokens(&mut map, 100);
        let mut keys: Vec<_> = map.keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["boundary", "live"]);
    }

    #[test]
    fn insert_prunes_expired_tokens() {
        let mut map = HashMap::new();
        map.insert("expired".to_string(), upload(10));
        insert_capability_token(&mut map, "new".to_string(), upload(500), 100);
        assert!(!map.contains_key("expired"));
        assert!(map.contains_key("new"));
    }

    #[test]
    fn insert_evicts_token_closest_to_expiry_at_capacity() {
        let mut map = HashMap::new();
        for (i, expires_at_ms) in (1_000_i64..).take(MAX_CAPABILITY_TOKENS).enumerate() {
            map.insert(format!("t{i}"), upload(expires_at_ms));
        }
        insert_capability_token(&mut map, "new".to_string(), upload(1_000_000), 0);
        assert_eq!(map.len(), MAX_CAPABILITY_TOKENS);
        assert!(!map.contains_key("t0"));
        assert!(map.contains_key("t1"));
        assert!(map.contains_key("new"));
    }
}
