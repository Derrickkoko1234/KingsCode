//! Live server-browser streaming relay (`/api/preview-stream/ws`, `/upload`, `/download`).
//!
//! Speaks the exact wire protocol consumed by
//! `packages/client-runtime/src/preview/serverBrowserStream.ts` and
//! `apps/web/src/browser/ServerBrowserSurface.tsx`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use kingscode_browser::{BrowserTab, PreviewViewportSetting, TabControlOwner, TabStreamPacket};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::broadcast;
use tracing::debug;
use uuid::Uuid;

use crate::DaemonState;
use crate::auth_scope::AuthScope;
use crate::http::now_epoch_ms;

const CLOSE_CODE_UNAUTHORIZED: u16 = 4401;
const CLOSE_CODE_GONE: u16 = 4404;
const MAX_UPLOAD_FILES: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamWsQuery {
    pub thread_id: String,
    pub tab_id: String,
    #[serde(default)]
    pub max_width: Option<u32>,
    #[serde(default)]
    pub max_height: Option<u32>,
    #[serde(default)]
    pub interactive: Option<String>,
    #[serde(default)]
    pub ws_ticket: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadQuery {
    pub thread_id: String,
    pub tab_id: String,
    pub chooser: String,
    #[serde(default)]
    pub ws_ticket: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadQuery {
    pub thread_id: String,
    pub tab_id: String,
    pub id: String,
    #[serde(default)]
    pub ws_ticket: Option<String>,
}

/// WebSocket endpoint for live JPEG screencast frames and viewer input forwarding.
pub async fn ws_handler(
    State(state): State<Arc<DaemonState>>,
    Query(query): Query<StreamWsQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let authorized = match query.ws_ticket.as_deref() {
        Some(ticket) => media_ticket_allows_preview(&state, ticket),
        None => false,
    };
    if !authorized {
        return ws.on_upgrade(|mut socket| async move {
            let _ = socket
                .send(Message::Close(Some(CloseFrame {
                    code: CLOSE_CODE_UNAUTHORIZED,
                    reason: "unauthorized".into(),
                })))
                .await;
        });
    }

    let Some(tab) = state.browser.get_tab(&query.thread_id, &query.tab_id) else {
        return ws.on_upgrade(|mut socket| async move {
            let _ = socket
                .send(Message::Close(Some(CloseFrame {
                    code: CLOSE_CODE_GONE,
                    reason: "tab closed".into(),
                })))
                .await;
        });
    };

    let max_width = match query.max_width {
        Some(w) if w > 0 => w,
        _ => 1280,
    };
    let max_height = match query.max_height {
        Some(h) if h > 0 => h,
        _ => 800,
    };
    let interactive = query.interactive.as_deref() != Some("false");

    ws.on_upgrade(move |socket| run_stream_session(tab, socket, max_width, max_height, interactive))
}

fn control_payload(tab: &BrowserTab, viewer_id: &str, can_operate: bool) -> Value {
    let (owner, human_viewer_id, _, generation, dialog) = tab.control_state();
    let controller = match owner {
        TabControlOwner::Agent => "agent",
        TabControlOwner::Unclaimed => "unclaimed",
        TabControlOwner::Human => {
            if human_viewer_id.as_deref() == Some(viewer_id) {
                "you"
            } else {
                "another-viewer"
            }
        }
    };
    json!({
        "type": "control",
        "canOperate": can_operate,
        "controller": controller,
        "generation": generation,
        "dialog": dialog,
    })
}

async fn run_stream_session(
    tab: Arc<BrowserTab>,
    socket: WebSocket,
    max_width: u32,
    max_height: u32,
    interactive: bool,
) {
    let viewer_id = Uuid::new_v4().to_string();
    let (mut ws_sink, mut ws_source) = socket.split();

    // Auto-claim an unclaimed tab for an interactive viewer so user-opened tabs are immediately usable.
    if interactive {
        let (owner, _, _, _, _) = tab.control_state();
        if owner == TabControlOwner::Unclaimed {
            tab.take_human_control(&viewer_id);
        }
    }

    let mut stream_rx = tab.subscribe_stream();
    tab.attach_viewer(max_width, max_height).await;

    // Send initial viewport, control state, active file chooser, and an immediate JPEG still frame.
    let vp = tab.rendered_viewport();
    let _ = ws_sink
        .send(Message::Text(
            json!({ "type": "viewport", "width": vp.width, "height": vp.height })
                .to_string()
                .into(),
        ))
        .await;
    let _ = ws_sink
        .send(Message::Text(
            control_payload(&tab, &viewer_id, interactive)
                .to_string()
                .into(),
        ))
        .await;
    if let Some(chooser) = tab.active_file_chooser() {
        let _ = ws_sink
            .send(Message::Text(
                json!({
                    "type": "fileChooser",
                    "id": chooser.id,
                    "multiple": chooser.multiple,
                    "accept": chooser.accept,
                })
                .to_string()
                .into(),
            ))
            .await;
    }
    if let Ok(still) = tab.capture_jpeg_still().await {
        let _ = ws_sink.send(Message::Binary(Bytes::from(still))).await;
    }

    let mut pending_acks: VecDeque<i64> = VecDeque::new();

    loop {
        tokio::select! {
            packet = stream_rx.recv() => {
                match packet {
                    Ok(TabStreamPacket::Frame { jpeg, session_id_ack, .. }) => {
                        if session_id_ack > 0 {
                            if pending_acks.len() >= 4
                                && let Some(old_id) = pending_acks.pop_front()
                            {
                                let _ = tab.ack_screencast_frame(old_id).await;
                            }
                            pending_acks.push_back(session_id_ack);
                        }
                        if ws_sink.send(Message::Binary(Bytes::from(jpeg))).await.is_err() {
                            break;
                        }
                    }
                    Ok(TabStreamPacket::Viewport { width, height }) => {
                        let msg = json!({ "type": "viewport", "width": width, "height": height });
                        if ws_sink.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(TabStreamPacket::Control { .. }) => {
                        let msg = control_payload(&tab, &viewer_id, interactive);
                        if ws_sink.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(TabStreamPacket::Pointer { phase, x, y, sequence }) => {
                        let msg = json!({
                            "type": "pointer",
                            "phase": phase,
                            "x": x,
                            "y": y,
                            "sequence": sequence,
                        });
                        if ws_sink.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(TabStreamPacket::FileChooserOpened(chooser)) => {
                        let msg = json!({
                            "type": "fileChooser",
                            "id": chooser.id,
                            "multiple": chooser.multiple,
                            "accept": chooser.accept,
                        });
                        if ws_sink.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(TabStreamPacket::FileChooserClosed { id }) => {
                        let msg = json!({ "type": "fileChooserClosed", "id": id });
                        if ws_sink.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(TabStreamPacket::Download(dl)) => {
                        let msg = json!({
                            "type": "download",
                            "id": dl.id,
                            "fileName": dl.file_name,
                            "sizeBytes": dl.size_bytes,
                        });
                        if ws_sink.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(TabStreamPacket::Popup { tab_id }) => {
                        let msg = json!({ "type": "popup", "tabId": tab_id });
                        if ws_sink.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(TabStreamPacket::Clipboard { text }) => {
                        let msg = json!({ "type": "clipboard", "text": text });
                        if ws_sink.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        let _ = ws_sink
                            .send(Message::Close(Some(CloseFrame {
                                code: CLOSE_CODE_GONE,
                                reason: "tab closed".into(),
                            })))
                            .await;
                        break;
                    }
                }
            }
            incoming = ws_source.next() => {
                let Some(frame) = incoming else {
                    break;
                };
                match frame {
                    Ok(Message::Text(text)) => {
                        if let Some(reply) = handle_viewer_message(
                            &tab,
                            &viewer_id,
                            interactive,
                            text.as_str(),
                            &mut pending_acks,
                        )
                        .await
                            && ws_sink
                                .send(Message::Text(reply.to_string().into()))
                                .await
                                .is_err()
                        {
                            break;
                        }
                    }
                    Ok(Message::Close(_)) => break,
                    Ok(Message::Ping(payload)) => {
                        if ws_sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Ok(Message::Pong(_) | Message::Binary(_)) => {}
                    Err(err) => {
                        debug!(error = %err, "preview stream viewer socket error");
                        break;
                    }
                }
            }
        }
    }

    for ack_id in pending_acks {
        let _ = tab.ack_screencast_frame(ack_id).await;
    }
    tab.detach_viewer(&viewer_id).await;
}

async fn handle_viewer_message(
    tab: &BrowserTab,
    viewer_id: &str,
    interactive: bool,
    raw: &str,
    pending_acks: &mut VecDeque<i64>,
) -> Option<Value> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return None,
    };
    let Some(msg_type) = parsed.get("type").and_then(Value::as_str) else {
        return None;
    };

    if msg_type == "ack" {
        if let Some(ack_id) = pending_acks.pop_front() {
            let _ = tab.ack_screencast_frame(ack_id).await;
        }
        return None;
    }

    if !interactive {
        return None;
    }

    if msg_type == "takeControl" {
        tab.take_human_control(viewer_id);
        return None;
    }

    // All other mutating viewer actions require this viewer to own human control.
    let (owner, human_id, _, _, _) = tab.control_state();
    if owner != TabControlOwner::Human || human_id.as_deref() != Some(viewer_id) {
        return None;
    }

    match msg_type {
        "releaseControl" => {
            tab.release_human_control(viewer_id);
        }
        "dialog" => {
            let accept = match parsed.get("accept").and_then(Value::as_bool) {
                Some(b) => b,
                None => false,
            };
            let prompt_text = parsed.get("promptText").and_then(Value::as_str);
            let _ = tab.handle_dialog(accept, prompt_text).await;
        }
        "viewport" => {
            if let Some(setting_val) = parsed.get("setting")
                && let Ok(setting) =
                    serde_json::from_value::<PreviewViewportSetting>(setting_val.clone())
            {
                let _ = tab.set_viewport(setting).await;
            }
        }
        "resize" => {
            if let (Some(w), Some(h)) = (
                parsed.get("width").and_then(Value::as_u64),
                parsed.get("height").and_then(Value::as_u64),
            ) {
                let width = match u32::try_from(w) {
                    Ok(n) => n,
                    Err(_) => 1280,
                };
                let height = match u32::try_from(h) {
                    Ok(n) => n,
                    Err(_) => 800,
                };
                tab.resize_fill_viewport(width, height).await;
            }
        }
        "navigate" => {
            if let Some(url) = parsed.get("url").and_then(Value::as_str) {
                let _ = tab.navigate(url, "none", None).await;
            }
        }
        "history" => {
            if let Some(delta) = parsed.get("delta").and_then(Value::as_i64) {
                let d = if delta < 0 { -1 } else { 1 };
                let _ = tab.history_delta(d).await;
            }
        }
        "reload" => {
            let ignore_cache = match parsed.get("ignoreCache").and_then(Value::as_bool) {
                Some(b) => b,
                None => false,
            };
            let _ = tab.reload(ignore_cache).await;
        }
        "stopLoading" => {
            let _ = tab.stop_loading().await;
        }
        "mouse" => {
            let action = match parsed.get("action").and_then(Value::as_str) {
                Some(a) => a,
                None => return None,
            };
            let x = match parsed.get("x").and_then(Value::as_f64) {
                Some(v) => v,
                None => return None,
            };
            let y = match parsed.get("y").and_then(Value::as_f64) {
                Some(v) => v,
                None => return None,
            };
            let button = match parsed.get("button").and_then(Value::as_str) {
                Some(b) => b,
                None => "none",
            };
            let buttons = match parsed.get("buttons").and_then(Value::as_i64) {
                Some(n) => n as i32,
                None => 0,
            };
            let click_count = match parsed.get("clickCount").and_then(Value::as_i64) {
                Some(n) => n as i32,
                None => 0,
            };
            let modifiers = match parsed.get("modifiers").and_then(Value::as_i64) {
                Some(n) => n as i32,
                None => 0,
            };
            let _ = tab
                .dispatch_mouse(action, x, y, button, buttons, click_count, modifiers)
                .await;
        }
        "wheel" => {
            let x = match parsed.get("x").and_then(Value::as_f64) {
                Some(v) => v,
                None => return None,
            };
            let y = match parsed.get("y").and_then(Value::as_f64) {
                Some(v) => v,
                None => return None,
            };
            let dx = match parsed.get("deltaX").and_then(Value::as_f64) {
                Some(v) => v,
                None => 0.0,
            };
            let dy = match parsed.get("deltaY").and_then(Value::as_f64) {
                Some(v) => v,
                None => 0.0,
            };
            let modifiers = match parsed.get("modifiers").and_then(Value::as_i64) {
                Some(n) => n as i32,
                None => 0,
            };
            let _ = tab.dispatch_wheel(x, y, dx, dy, modifiers).await;
        }
        "key" => {
            let action = match parsed.get("action").and_then(Value::as_str) {
                Some(a) => a,
                None => return None,
            };
            let key = match parsed.get("key").and_then(Value::as_str) {
                Some(k) => k,
                None => return None,
            };
            let code = match parsed.get("code").and_then(Value::as_str) {
                Some(c) => c,
                None => "",
            };
            let key_code = parsed
                .get("keyCode")
                .and_then(Value::as_i64)
                .map(|n| n as i32);
            let text = parsed.get("text").and_then(Value::as_str);
            let modifiers = match parsed.get("modifiers").and_then(Value::as_i64) {
                Some(n) => n as i32,
                None => 0,
            };
            let _ = tab
                .dispatch_key(action, key, code, key_code, text, modifiers)
                .await;
        }
        "text" => {
            if let Some(text) = parsed.get("text").and_then(Value::as_str) {
                let _ = tab.insert_text(text).await;
            }
        }
        "probe" => {
            if let (Some(x), Some(y)) = (
                parsed.get("x").and_then(Value::as_f64),
                parsed.get("y").and_then(Value::as_f64),
            ) {
                let editable = tab.probe_editable(x, y).await;
                return Some(json!({
                    "type": "probe",
                    "x": x,
                    "y": y,
                    "editable": editable,
                }));
            }
        }
        _ => {}
    }

    None
}

/// Handles multipart file uploads for an active browser `<input type="file">` chooser.
pub async fn upload_handler(
    State(state): State<Arc<DaemonState>>,
    Query(query): Query<UploadQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let authorized = match query.ws_ticket.as_deref() {
        Some(ticket) => media_ticket_allows_preview(&state, ticket),
        None => false,
    };
    if !authorized {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }
    let Some(tab) = state.browser.get_tab(&query.thread_id, &query.tab_id) else {
        return (StatusCode::NOT_FOUND, "Preview tab not found").into_response();
    };

    let boundary = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(extract_multipart_boundary);

    let files = match boundary {
        Some(b) => parse_multipart_files(&body, &b),
        None => Vec::new(),
    };

    let mut saved_paths = Vec::new();
    if !files.is_empty() {
        let upload_dir = state
            .data_dir
            .join("browser")
            .join("uploads")
            .join(sanitize_segment(&query.chooser));
        if let Err(err) = tokio::fs::create_dir_all(&upload_dir).await {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to prepare upload directory: {err}"),
            )
                .into_response();
        }
        for (idx, (raw_name, bytes)) in files.into_iter().take(MAX_UPLOAD_FILES).enumerate() {
            let safe_name = sanitize_filename(&raw_name, idx);
            let path = upload_dir.join(&safe_name);
            let mut f = match tokio::fs::File::create(&path).await {
                Ok(file) => file,
                Err(err) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Failed to save uploaded file: {err}"),
                    )
                        .into_response();
                }
            };
            if let Err(err) = f.write_all(&bytes).await {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to write uploaded file: {err}"),
                )
                    .into_response();
            }
            saved_paths.push(path.to_string_lossy().into_owned());
        }
    }

    match tab.fulfill_file_chooser(&query.chooser, &saved_paths).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => (StatusCode::BAD_REQUEST, err.to_string()).into_response(),
    }
}

/// Streams a completed browser download back to the viewer client.
pub async fn download_handler(
    State(state): State<Arc<DaemonState>>,
    Query(query): Query<DownloadQuery>,
) -> Response {
    let authorized = match query.ws_ticket.as_deref() {
        Some(ticket) => media_ticket_allows_preview(&state, ticket),
        None => false,
    };
    if !authorized {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }
    let Some(tab) = state.browser.get_tab(&query.thread_id, &query.tab_id) else {
        return (StatusCode::NOT_FOUND, "Preview tab not found").into_response();
    };
    let downloads = tab.downloads();
    let Some(record) = downloads.into_iter().find(|d| d.id == query.id) else {
        return (StatusCode::NOT_FOUND, "Download not found").into_response();
    };
    let path = PathBuf::from(&record.path);
    let data = match tokio::fs::read(&path).await {
        Ok(b) => b,
        Err(_) => return (StatusCode::NOT_FOUND, "Download file missing").into_response(),
    };
    let safe_name = sanitize_filename(&record.file_name, 0);
    let mut response = Response::new(Body::from(data));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{safe_name}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    response
}

fn extract_multipart_boundary(content_type: &str) -> Option<String> {
    for part in content_type.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix("boundary=") {
            let unquoted = rest.trim().trim_matches('"');
            if !unquoted.is_empty() {
                return Some(unquoted.to_string());
            }
        }
    }
    None
}

fn parse_multipart_files(body: &[u8], boundary: &str) -> Vec<(String, Vec<u8>)> {
    let delimiter = format!("--{boundary}");
    let delim_bytes = delimiter.as_bytes();
    let mut results = Vec::new();
    let mut pos = 0usize;

    while let Some(rel) = find_subsequence(
        match body.get(pos..) {
            Some(slice) => slice,
            None => &[],
        },
        delim_bytes,
    ) {
        let part_start = pos + rel + delim_bytes.len();
        if body.get(part_start..part_start + 2) == Some(b"--") {
            break;
        }
        let header_start = if body.get(part_start..part_start + 2) == Some(b"\r\n") {
            part_start + 2
        } else {
            part_start
        };
        let Some(next_rel) = find_subsequence(
            match body.get(header_start..) {
                Some(slice) => slice,
                None => &[],
            },
            delim_bytes,
        ) else {
            break;
        };
        let part_end = header_start + next_rel;
        let part = match body.get(header_start..part_end) {
            Some(p) => p,
            None => break,
        };
        if let Some(hdr_end) = find_subsequence(part, b"\r\n\r\n") {
            let hdr_bytes = match part.get(..hdr_end) {
                Some(h) => h,
                None => break,
            };
            let content_raw = match part.get(hdr_end + 4..) {
                Some(c) => c,
                None => break,
            };
            let content = match content_raw.strip_suffix(b"\r\n") {
                Some(trimmed) => trimmed,
                None => content_raw,
            };
            if let Ok(hdr_str) = std::str::from_utf8(hdr_bytes)
                && let Some(filename) = extract_filename_from_headers(hdr_str)
            {
                results.push((filename, content.to_vec()));
            }
        }
        pos = part_end;
    }
    results
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn extract_filename_from_headers(headers: &str) -> Option<String> {
    for line in headers.lines() {
        if line
            .to_ascii_lowercase()
            .starts_with("content-disposition:")
            && let Some(pos) = line.find("filename=\"")
        {
            let start = pos + "filename=\"".len();
            if let Some(rest) = line.get(start..)
                && let Some(end) = rest.find('"')
                && let Some(name) = rest.get(..end)
            {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn sanitize_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "upload".to_string()
    } else {
        cleaned
    }
}

fn sanitize_filename(raw: &str, idx: usize) -> String {
    let base = match raw.rsplit(['/', '\\']).next() {
        Some(name) => name,
        None => "",
    };
    let cleaned: String = base
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '.' || *ch == '-' || *ch == '_')
        .take(96)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        format!("file-{idx}")
    } else {
        cleaned
    }
}

/// Accepts a live `media` ticket whose caller may operate previews.
fn media_ticket_allows_preview(state: &DaemonState, ticket: &str) -> bool {
    state
        .auth
        .peek_media_ticket(ticket, now_epoch_ms())
        .is_some_and(|ctx| ctx.has(AuthScope::PreviewOperate))
}
