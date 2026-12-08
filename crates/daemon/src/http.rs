//! HTTP endpoints for environment discovery, daemon health, system metadata,
//! environment probes, byte-range blob reads, and attachment upload/asset serving.

use std::collections::HashMap;
use std::fmt::Write;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::{StreamExt, stream};
use kingscode_core::{BlobRecord, CoreError};
use kingscode_protocol::{AttachmentRef, EnvHealth, SystemInfo};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use uuid::Uuid;

use crate::DaemonState;

pub const MAX_IMAGE_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_FILE_ATTACHMENT_BYTES: usize = 50 * 1024 * 1024;
pub const CAPABILITY_TOKEN_TTL_MS: i64 = 10 * 60 * 1000;
/// Chunk size for streamed blob/asset downloads so responses keep bounded RAM usage.
const BLOB_STREAM_CHUNK_BYTES: usize = 64 * 1024;
/// Minimum capacity before an over-allocated token map is shrunk after pruning.
const TOKEN_MAP_SHRINK_THRESHOLD: usize = 64;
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

/// Drops every token that expired before `now_ms`, and reclaims excess map capacity once the
/// map is mostly empty.
pub fn prune_expired_tokens<T: CapabilityToken>(map: &mut HashMap<String, T>, now_ms: i64) {
    map.retain(|_, item| item.expires_at_ms() >= now_ms);
    if map.capacity() > TOKEN_MAP_SHRINK_THRESHOLD && map.len() * 4 < map.capacity() {
        map.shrink_to_fit();
    }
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

/// Prunes expired tokens from both capability maps and the remote-auth runtime.
pub fn sweep_capability_tokens(state: &DaemonState, now_ms: i64) {
    prune_expired_tokens(&mut state.upload_tokens.lock(), now_ms);
    prune_expired_tokens(&mut state.asset_tokens.lock(), now_ms);
    state.auth.sweep(now_ms);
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

/// Strict CSP applied when serving `text/html` assets inline for `HtmlRenderFrame`.
/// Keeps the document in an opaque sandboxed origin (`allow-same-origin` omitted) while allowing
/// inline styles, inline scripts (`postMessage` height/theme sync and interactive visuals),
/// interactive form controls, and inline `data:` / `blob:` media.
const INLINE_HTML_CSP: &str = "sandbox allow-scripts allow-forms; default-src 'none'; base-uri 'none'; form-action 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:";

fn mime_base(mime: &str) -> String {
    match mime.split(';').next() {
        Some(part) => part.trim().to_ascii_lowercase(),
        None => String::new(),
    }
}

fn is_html_mime(mime: &str) -> bool {
    mime_base(mime) == "text/html"
}

pub(crate) fn is_safe_inline_mime(mime: &str) -> bool {
    let base = mime_base(mime);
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnvironmentDescriptorQuery {
    peer_challenge: Option<String>,
}

/// Returns the public T3 descriptor, signing an optional peer challenge for the incoming Host.
pub(crate) async fn environment_descriptor_handler(
    State(state): State<Arc<DaemonState>>,
    Query(query): Query<EnvironmentDescriptorQuery>,
    headers: HeaderMap,
) -> Response {
    let proof = if let Some(challenge) = query.peer_challenge {
        let (Some(challenge), Some(host)) = (
            crate::peer_identity::decode_challenge(&challenge),
            headers.get(header::HOST),
        ) else {
            return (StatusCode::BAD_REQUEST, "Invalid peer challenge").into_response();
        };
        if !host
            .to_str()
            .is_ok_and(|value| state.exposure.policy().can_sign_peer_host(value))
        {
            return (StatusCode::FORBIDDEN, "Unadvertised peer authority").into_response();
        }
        Some(
            state
                .peer_identity
                .sign(&state.environment_id, host.as_bytes(), &challenge),
        )
    } else {
        None
    };
    let info = state.system_info();
    let trimmed_version = info.version.trim();
    let server_version = if trimmed_version.is_empty() {
        "0.1.0"
    } else {
        trimmed_version
    };

    let mut descriptor = json!({
        "environmentId": info.environment_id,
        "label": state.environment_label,
        "platform": {
            "os": map_platform_os(&info.os),
            "arch": map_platform_arch(&info.arch),
            "machine": state.machine_kind,
        },
        "serverVersion": server_version,
        "orchestrationProtocolVersion": 2,
        "capabilities": {
            "repositoryIdentity": false,
            "connectionProbe": true,
            "peerLinks": true,
            "peerLinkPairingCodes": true,
            "mcpModeLimitHeader": true,
            "linkFence": true,
            "linkThreadStream": true,
            "linkClientPairing": true,
            "linkPairingForLink": true,
            "kingsCodePeerLinkProtocol": 1,
            "peerPublicKey": state.peer_identity.public_key(),
            "threadStop": true,
        },
    });
    if let (Some(proof), Some(fields)) = (proof, descriptor.as_object_mut()) {
        fields.insert("peerIdentityProof".to_string(), Value::String(proof));
        return ([(header::CACHE_CONTROL, "no-store")], Json(descriptor)).into_response();
    }
    Json(descriptor).into_response()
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

/// Streams up to `remaining` bytes from an open file in fixed-size chunks.
fn file_byte_stream(
    file: tokio::fs::File,
    remaining: u64,
) -> impl futures_util::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static {
    let chunk_cap_u64 = match u64::try_from(BLOB_STREAM_CHUNK_BYTES) {
        Ok(n) => n,
        Err(_) => 64 * 1024,
    };
    stream::try_unfold((file, remaining), move |(mut file, remaining)| async move {
        if remaining == 0 {
            return Ok(None);
        }
        let to_read = match usize::try_from(remaining.min(chunk_cap_u64)) {
            Ok(n) => n,
            Err(_) => BLOB_STREAM_CHUNK_BYTES,
        };
        let mut buf = vec![0u8; to_read];
        let read_bytes = match file.read(&mut buf).await {
            Ok(n) => n,
            Err(err) => return Err(err),
        };
        if read_bytes == 0 {
            return Ok(None);
        }
        buf.truncate(read_bytes);
        let read_u64 = match u64::try_from(read_bytes) {
            Ok(n) => n,
            Err(_) => remaining,
        };
        Ok(Some((
            Bytes::from(buf),
            (file, remaining.saturating_sub(read_u64)),
        )))
    })
}

async fn open_blob_file_for_stream(
    state: &DaemonState,
    blob_id: &str,
) -> Result<(BlobRecord, tokio::fs::File, u64), Box<Response>> {
    let record = match state.store.get_blob(blob_id).await {
        Ok(rec) => rec,
        Err(err) => return Err(Box::new(map_core_http_error(err))),
    };
    let abs_path = match state.store.blob_abs_path(&record) {
        Ok(path) => path,
        Err(err) => return Err(Box::new(map_core_http_error(err))),
    };
    let file = match tokio::fs::File::open(&abs_path).await {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(Box::new(
                (
                    StatusCode::NOT_FOUND,
                    format!("blob file {}", abs_path.display()),
                )
                    .into_response(),
            ));
        }
        Err(err) => {
            return Err(Box::new(
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("open blob {}: {err}", abs_path.display()),
                )
                    .into_response(),
            ));
        }
    };
    let file_len = match file.metadata().await {
        Ok(meta) => meta.len(),
        Err(_) => match u64::try_from(record.size_bytes.max(0)) {
            Ok(n) => n,
            Err(_) => 0,
        },
    };
    Ok((record, file, file_len))
}

/// RAII temporary file written during a streamed upload; automatically unlinked on drop
/// unless marked committed after moving into blob storage.
struct TempUploadFile {
    path: PathBuf,
    size_bytes: usize,
    committed: bool,
}

impl TempUploadFile {
    fn mark_committed(&mut self) {
        self.committed = true;
    }
}

impl Drop for TempUploadFile {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn parse_content_length_header(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|raw| raw.trim().parse::<u64>().ok())
}

fn is_body_limit_error(err: &axum::Error) -> bool {
    if err
        .to_string()
        .to_ascii_lowercase()
        .contains("length limit")
    {
        return true;
    }
    let mut current = std::error::Error::source(err);
    while let Some(source) = current {
        if source
            .to_string()
            .to_ascii_lowercase()
            .contains("length limit")
        {
            return true;
        }
        current = source.source();
    }
    false
}

/// Streams an HTTP request body to a 0600 temporary file under `temp_dir` chunk-by-chunk while
/// strictly enforcing `max_bytes`, rejecting empty or oversized uploads without buffering the
/// body into RAM.
async fn stream_body_to_temp_file(
    temp_dir: &Path,
    body: Body,
    declared_content_length: Option<u64>,
    max_bytes: usize,
    limit_error_message: &'static str,
) -> Result<TempUploadFile, Box<Response>> {
    let max_bytes_u64 = match u64::try_from(max_bytes) {
        Ok(n) => n,
        Err(_) => u64::MAX,
    };
    if let Some(declared) = declared_content_length
        && declared > max_bytes_u64
    {
        return Err(Box::new(
            (StatusCode::PAYLOAD_TOO_LARGE, limit_error_message).into_response(),
        ));
    }

    if let Err(err) = tokio::fs::create_dir_all(temp_dir).await {
        return Err(Box::new(
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("prepare upload dir: {err}"),
            )
                .into_response(),
        ));
    }

    // Use the `.tmp-*` prefix so startup orphan GC sweeps any file left behind by a hard crash.
    let temp_path = temp_dir.join(format!(".tmp-upload-{}", Uuid::new_v4()));
    let mut open_opts = tokio::fs::OpenOptions::new();
    open_opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        open_opts.mode(0o600);
    }
    let mut file = match open_opts.open(&temp_path).await {
        Ok(file) => file,
        Err(err) => {
            return Err(Box::new(
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("create upload temp file: {err}"),
                )
                    .into_response(),
            ));
        }
    };
    let mut temp_guard = TempUploadFile {
        path: temp_path,
        size_bytes: 0,
        committed: false,
    };

    let mut data_stream = body.into_data_stream();
    let mut written: usize = 0;
    while let Some(chunk_res) = data_stream.next().await {
        let chunk = match chunk_res {
            Ok(chunk) => chunk,
            Err(err) => {
                drop(file);
                if is_body_limit_error(&err) {
                    return Err(Box::new(
                        (StatusCode::PAYLOAD_TOO_LARGE, limit_error_message).into_response(),
                    ));
                }
                return Err(Box::new(
                    (
                        StatusCode::BAD_REQUEST,
                        format!("Failed to read attachment body: {err}"),
                    )
                        .into_response(),
                ));
            }
        };
        if chunk.is_empty() {
            continue;
        }
        let next_written = match written.checked_add(chunk.len()) {
            Some(total) if total <= max_bytes => total,
            _ => {
                drop(file);
                return Err(Box::new(
                    (StatusCode::PAYLOAD_TOO_LARGE, limit_error_message).into_response(),
                ));
            }
        };
        if let Err(err) = file.write_all(&chunk).await {
            drop(file);
            return Err(Box::new(
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("write upload temp file: {err}"),
                )
                    .into_response(),
            ));
        }
        written = next_written;
    }

    if written == 0 {
        drop(file);
        return Err(Box::new(
            (StatusCode::BAD_REQUEST, "Attachment body must not be empty").into_response(),
        ));
    }

    if let Err(err) = file.flush().await {
        drop(file);
        return Err(Box::new(
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("flush upload temp file: {err}"),
            )
                .into_response(),
        ));
    }
    if let Err(err) = file.sync_all().await {
        drop(file);
        return Err(Box::new(
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("sync upload temp file: {err}"),
            )
                .into_response(),
        ));
    }
    drop(file);

    temp_guard.size_bytes = written;
    Ok(temp_guard)
}

pub async fn blob_get_handler(
    State(state): State<Arc<DaemonState>>,
    AxumPath(blob_id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let (record, mut file, total) = match open_blob_file_for_stream(&state, &blob_id).await {
        Ok(opened) => opened,
        Err(resp) => return *resp,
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
        if start > 0
            && let Err(err) = file.seek(SeekFrom::Start(start)).await
        {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("seek blob {blob_id}: {err}"),
            )
                .into_response();
        }
        let len_u64 = end
            .saturating_sub(start)
            .saturating_add(1)
            .min(total.saturating_sub(start));
        let actual_end = start.saturating_add(len_u64.saturating_sub(1));
        let body = Body::from_stream(file_byte_stream(file, len_u64));
        let mut resp = (StatusCode::PARTIAL_CONTENT, body).into_response();
        let h = resp.headers_mut();
        if let Ok(ct) = HeaderValue::from_str(&record.mime_type) {
            h.insert(header::CONTENT_TYPE, ct);
        }
        if let Ok(cl) = HeaderValue::from_str(&len_u64.to_string()) {
            h.insert(header::CONTENT_LENGTH, cl);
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

    let body = Body::from_stream(file_byte_stream(file, total));
    let mut resp = (StatusCode::OK, body).into_response();
    let h = resp.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(&record.mime_type) {
        h.insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(cl) = HeaderValue::from_str(&total.to_string()) {
        h.insert(header::CONTENT_LENGTH, cl);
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
    body: Body,
) -> Response {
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
    let declared_length = parse_content_length_header(&headers);
    let mut temp_upload = match stream_body_to_temp_file(
        state.store.db().blobs_dir(),
        body,
        declared_length,
        max_bytes,
        "Attachment exceeds size limit",
    )
    .await
    {
        Ok(file) => file,
        Err(resp) => return *resp,
    };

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
        .store_blob_from_file(
            &id,
            thread_id.as_deref(),
            "attachment",
            &mime_type,
            &temp_upload.path,
            temp_upload.size_bytes,
        )
        .await
    {
        Ok(rec) => {
            temp_upload.mark_committed();
            rec
        }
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
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let now_ms = now_epoch_ms();
    // Validate and consume the token before reading any bytes from the request body.
    let entry_opt = {
        let mut guard = state.upload_tokens.lock();
        prune_expired_tokens(&mut guard, now_ms);
        guard.remove(&token)
    };
    let Some(entry) = entry_opt else {
        return (StatusCode::NOT_FOUND, "Upload token missing or expired").into_response();
    };

    let declared_length = parse_content_length_header(&headers);
    let mut temp_upload = match stream_body_to_temp_file(
        state.store.db().blobs_dir(),
        body,
        declared_length,
        entry.max_bytes,
        "Attachment exceeds declared upload limit",
    )
    .await
    {
        Ok(file) => file,
        Err(resp) => return *resp,
    };

    let record = match state
        .store
        .store_blob_from_file(
            &entry.attachment_id,
            None,
            "attachment",
            &entry.mime_type,
            &temp_upload.path,
            temp_upload.size_bytes,
        )
        .await
    {
        Ok(rec) => {
            temp_upload.mark_committed();
            rec
        }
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
    AxumPath((token, filename)): AxumPath<(String, String)>,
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
            let (record, file, file_len) = match open_blob_file_for_stream(&state, &blob_id).await {
                Ok(opened) => opened,
                Err(resp) => return *resp,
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
            let body = Body::from_stream(file_byte_stream(file, file_len));
            build_asset_response(
                body,
                Some(file_len),
                mime,
                entry.disposition.as_deref(),
                display_name,
            )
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
            let bytes_len = u64::try_from(bytes.len()).ok();
            build_asset_response(
                Body::from(bytes),
                bytes_len,
                mime,
                entry.disposition.as_deref(),
                display_name,
            )
        }
    }
}

fn build_asset_response(
    body: Body,
    content_length: Option<u64>,
    mime: &str,
    requested_disposition: Option<&str>,
    display_name: &str,
) -> Response {
    let inline_html = requested_disposition == Some("inline") && is_html_mime(mime);
    let content_type = if inline_html && !mime.contains(';') {
        "text/html; charset=utf-8"
    } else {
        mime
    };
    let mut resp = (StatusCode::OK, body).into_response();
    let h = resp.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(content_type) {
        h.insert(header::CONTENT_TYPE, ct);
    }
    if let Some(len) = content_length
        && let Ok(cl) = HeaderValue::from_str(&len.to_string())
    {
        h.insert(header::CONTENT_LENGTH, cl);
    }
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    if inline_html {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(INLINE_HTML_CSP),
        );
        let safe_name = sanitize_header_filename(display_name);
        if let Ok(cd) = HeaderValue::from_str(&format!("inline; filename=\"{safe_name}\"")) {
            h.insert(header::CONTENT_DISPOSITION, cd);
        }
    } else if let Some(cd) = content_disposition_header(requested_disposition, mime, display_name) {
        h.insert(header::CONTENT_DISPOSITION, cd);
    }
    resp
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axum::body::{Body, Bytes};
    use axum::http::{StatusCode, header};
    use futures_util::{StreamExt, stream};
    use tempfile::tempdir;

    use super::{
        INLINE_HTML_CSP, MAX_CAPABILITY_TOKENS, PendingUploadToken, build_asset_response,
        file_byte_stream, insert_capability_token, is_safe_inline_mime, prune_expired_tokens,
        stream_body_to_temp_file,
    };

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

    #[tokio::test]
    async fn streamed_upload_writes_chunks_enforces_limit_and_cleans_temp_files() {
        let dir = match tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir failed: {err}"),
        };

        // 1. Multi-chunk upload within limit succeeds and cleans up temp file on drop.
        let chunks: Vec<Result<Bytes, std::io::Error>> = vec![
            Ok(Bytes::from_static(b"hello ")),
            Ok(Bytes::from_static(b"streamed ")),
            Ok(Bytes::from_static(b"world")),
        ];
        let body = Body::from_stream(stream::iter(chunks));
        let uploaded = match stream_body_to_temp_file(
            dir.path(),
            body,
            Some(20),
            32,
            "Attachment exceeds size limit",
        )
        .await
        {
            Ok(file) => file,
            Err(resp) => panic!("expected upload to succeed, got {}", resp.status()),
        };
        assert_eq!(uploaded.size_bytes, 20);
        let temp_path = uploaded.path.clone();
        let disk_bytes = match std::fs::read(&temp_path) {
            Ok(bytes) => bytes,
            Err(err) => panic!("read temp file failed: {err}"),
        };
        assert_eq!(disk_bytes, b"hello streamed world");
        drop(uploaded);
        assert!(
            !temp_path.exists(),
            "temp upload file must be deleted on drop"
        );

        // 2. Oversized multi-chunk stream is rejected with 413 and leaves no temp file.
        let over_chunks: Vec<Result<Bytes, std::io::Error>> = vec![
            Ok(Bytes::from(vec![b'a'; 6])),
            Ok(Bytes::from(vec![b'b'; 6])),
        ];
        let over_body = Body::from_stream(stream::iter(over_chunks));
        let err_resp = match stream_body_to_temp_file(
            dir.path(),
            over_body,
            None,
            10,
            "Attachment exceeds size limit",
        )
        .await
        {
            Ok(_) => panic!("expected 413 for oversized stream"),
            Err(resp) => resp,
        };
        assert_eq!(err_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);

        // 3. Declared Content-Length over limit fast-rejects with 413.
        let fast_reject = match stream_body_to_temp_file(
            dir.path(),
            Body::from("small"),
            Some(999),
            10,
            "Attachment exceeds size limit",
        )
        .await
        {
            Ok(_) => panic!("expected 413 for oversized content-length"),
            Err(resp) => resp,
        };
        assert_eq!(fast_reject.status(), StatusCode::PAYLOAD_TOO_LARGE);

        // 4. Empty body rejects with 400.
        let empty_reject = match stream_body_to_temp_file(
            dir.path(),
            Body::empty(),
            Some(0),
            10,
            "Attachment exceeds size limit",
        )
        .await
        {
            Ok(_) => panic!("expected 400 for empty body"),
            Err(resp) => resp,
        };
        assert_eq!(empty_reject.status(), StatusCode::BAD_REQUEST);

        // Verify no lingering `.tmp-upload-*` files remain.
        let remaining = match std::fs::read_dir(dir.path()) {
            Ok(entries) => entries.count(),
            Err(err) => panic!("read_dir failed: {err}"),
        };
        assert_eq!(remaining, 0);
    }

    #[tokio::test]
    async fn file_byte_stream_respects_remaining_byte_limit() {
        let dir = match tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir failed: {err}"),
        };
        let path = dir.path().join("blob.bin");
        let payload = vec![42u8; 150_000];
        if let Err(err) = std::fs::write(&path, &payload) {
            panic!("write failed: {err}");
        }
        let file = match tokio::fs::File::open(&path).await {
            Ok(file) => file,
            Err(err) => panic!("open failed: {err}"),
        };
        let mut byte_stream = Box::pin(file_byte_stream(file, 100_000));
        let mut collected = Vec::new();
        let mut chunk_count = 0usize;
        while let Some(item) = byte_stream.next().await {
            let chunk = match item {
                Ok(chunk) => chunk,
                Err(err) => panic!("stream error: {err}"),
            };
            chunk_count += 1;
            collected.extend_from_slice(&chunk);
        }
        assert!(chunk_count >= 2, "expected multiple streamed chunks");
        assert_eq!(collected.len(), 100_000);
        assert!(collected.iter().all(|byte| *byte == 42));
    }

    #[test]
    fn build_asset_response_serves_inline_html_render_with_sandbox_csp() {
        assert!(!is_safe_inline_mime("text/html"));
        assert!(!is_safe_inline_mime("text/html; charset=utf-8"));

        let inline_resp = build_asset_response(
            Body::from("<h1>Hi</h1>"),
            Some(11),
            "text/html",
            Some("inline"),
            "Diagram.html",
        );
        assert_eq!(inline_resp.status(), StatusCode::OK);
        assert_eq!(
            inline_resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(
            inline_resp
                .headers()
                .get(header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok()),
            Some("inline; filename=\"Diagram.html\"")
        );
        assert_eq!(
            inline_resp
                .headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok()),
            Some(INLINE_HTML_CSP)
        );
        assert!(INLINE_HTML_CSP.contains("sandbox allow-scripts"));
        assert!(!INLINE_HTML_CSP.contains("allow-same-origin"));
        assert_eq!(
            inline_resp
                .headers()
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );

        // Attachment or omitted disposition keeps `text/html` as an attachment download.
        for disposition in [Some("attachment"), None] {
            let resp = build_asset_response(
                Body::from("<h1>Hi</h1>"),
                Some(11),
                "text/html; charset=utf-8",
                disposition,
                "Diagram.html",
            );
            assert_eq!(
                resp.headers()
                    .get(header::CONTENT_DISPOSITION)
                    .and_then(|v| v.to_str().ok()),
                Some("attachment; filename=\"Diagram.html\"")
            );
            assert!(
                resp.headers()
                    .get(header::CONTENT_SECURITY_POLICY)
                    .is_none()
            );
        }

        // Unsafe non-HTML types (like SVG) remain attachments even when inline is requested.
        let svg_resp = build_asset_response(
            Body::from("<svg/>"),
            Some(6),
            "image/svg+xml",
            Some("inline"),
            "icon.svg",
        );
        assert_eq!(
            svg_resp
                .headers()
                .get(header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok()),
            Some("attachment; filename=\"icon.svg\"")
        );
        assert!(
            svg_resp
                .headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .is_none()
        );
    }
}
