//! Native Tauri v2 child-webview host for KingsCode's in-app browser preview.
//!
//! Each preview tab owns a child `Webview` inside the `"main"` window labeled
//! `preview-<sanitized>-<hash>`. Preview webviews are isolated from Tauri IPC
//! (no capabilities match `preview-*`, and `invoke_handler` rejects non-`main`
//! callers) and may navigate only to `http:`, `https:`, and `about:blank`.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{
    Emitter, EventTarget, LogicalPosition, LogicalSize, Manager, Rect, Webview, WebviewUrl,
};
use tokio::sync::oneshot;
use tracing::{debug, warn};
use url::Url;

use crate::navigation;

pub const MAIN_WEBVIEW_LABEL: &str = "main";
const PREVIEW_STATE_EVENT: &str = "kingscode://preview-state";
const PREVIEW_NEW_WINDOW_EVENT: &str = "kingscode://preview-new-window";

const MIN_ZOOM_FACTOR: f64 = 0.25;
const MAX_ZOOM_FACTOR: f64 = 5.0;
const MAX_FAVICON_DATA_URL_BYTES: usize = 8_192;
const DEFAULT_PROFILE_ID: &str = "default";
const INCOGNITO_PROFILE_ID: &str = "incognito";
const MAX_PICK_SENTINEL_FRAGMENT_BYTES: usize = 32_768;
const MAX_PICK_JSON_BYTES: usize = 24_576;
const MAX_PICK_HTML_BYTES: usize = 4_000;
const MAX_PICK_STYLES_BYTES: usize = 2_048;
const MAX_PICK_SELECTOR_BYTES: usize = 1_024;
const MAX_PICK_URL_BYTES: usize = 4_096;
const MAX_PICK_TITLE_BYTES: usize = 512;
const MAX_PICK_TAG_BYTES: usize = 64;
const MAX_PICK_STYLE_VALUE_BYTES: usize = 256;
const ALLOWED_PICK_STYLE_PROPERTIES: [&str; 13] = [
    "display",
    "position",
    "color",
    "background-color",
    "font-size",
    "font-family",
    "font-weight",
    "line-height",
    "padding",
    "margin",
    "width",
    "height",
    "border-radius",
];
/// A hidden preview tab's webview is destroyed after it has been hidden this long; the tab
/// keeps its URL, title and settings and gets a new webview the next time it is shown.
const PREVIEW_IDLE_TTL: Duration = Duration::from_secs(5 * 60);
/// Most preview webviews kept alive at once. Beyond it, hidden tabs lose their webviews,
/// least recently shown first. Visible tabs always keep theirs.
const MAX_LIVE_PREVIEW_WEBVIEWS: usize = 3;

/// Logical pixel rectangle relative to the main window content area.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl PreviewBounds {
    fn sanitized(self) -> Self {
        let x = if self.x.is_finite() { self.x } else { 0.0 };
        let y = if self.y.is_finite() { self.y } else { 0.0 };
        let width = if self.width.is_finite() {
            self.width.max(1.0)
        } else {
            1.0
        };
        let height = if self.height.is_finite() {
            self.height.max(1.0)
        } else {
            1.0
        };
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn to_tauri_rect(self) -> Rect {
        let clean = self.sanitized();
        Rect {
            position: LogicalPosition::new(clean.x, clean.y).into(),
            size: LogicalSize::new(clean.width, clean.height).into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewCreateTabInput {
    pub tab_id: String,
    pub url: Option<String>,
    pub profile_id: Option<String>,
    pub zoom_factor: Option<f64>,
    pub color_scheme: Option<String>,
    pub bounds: Option<PreviewBounds>,
    pub visible: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSetBoundsInput {
    pub tab_id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewClearDataInput {
    pub profile_id: Option<String>,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewTabStatePayload {
    pub tab_id: String,
    pub status: &'static str,
    pub url: String,
    pub title: String,
    pub error_code: Option<i32>,
    pub error_description: Option<String>,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub zoom_factor: f64,
    pub color_scheme: String,
    pub favicon_data_url: Option<String>,
    pub favicon_page_url: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewNewWindowPayload {
    tab_id: String,
    url: String,
    background: bool,
}

/// Bounding box of a picked element in viewport CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewPickedElementRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Sanitized element metadata returned by `preview_pick_element`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewPickedElementPayload {
    pub page_url: String,
    pub page_title: Option<String>,
    pub tag_name: String,
    pub selector: Option<String>,
    pub html_preview: String,
    pub styles: String,
    pub rect: PreviewPickedElementRect,
    pub picked_at_ms: i64,
}

struct PendingElementPick {
    nonce: String,
    expected_label: String,
    sender: oneshot::Sender<Option<PreviewPickedElementPayload>>,
}

struct PreviewTabRecord {
    label: String,
    profile_id: String,
    url: String,
    pending_url: Option<String>,
    title: String,
    loading: bool,
    committed_current_load: bool,
    load_failed: Option<(i32, String)>,
    can_go_back: bool,
    can_go_forward: bool,
    zoom_factor: f64,
    color_scheme: String,
    visible: bool,
    bounds: PreviewBounds,
    favicon_data_url: Option<String>,
    favicon_page_url: Option<String>,
    /// The tab has a child webview. False once an idle hidden tab's webview was destroyed to
    /// save memory; it is rebuilt from this record when the tab is shown or used again.
    live: bool,
    /// When the tab was last visible (or was created hidden); idle eviction counts from here.
    hidden_since: Instant,
    /// The inspector was asked for, so rebuilt webviews keep it enabled.
    devtools: bool,
    /// How many times the webview was rebuilt; part of its label, so a new webview never
    /// takes the label of one still closing.
    generation: u32,
    /// Whether the active environment allows direct annotation submission.
    annotation_send_enabled: bool,
    /// At most one in-flight element picker session per tab.
    pending_pick: Option<PendingElementPick>,
    #[cfg(target_os = "macos")]
    kvo_observer: Option<macos::SendableKvoObserver>,
}

impl PreviewTabRecord {
    fn to_payload(&self, tab_id: &str) -> PreviewTabStatePayload {
        let (status, error_code, error_description) = match &self.load_failed {
            Some((code, desc)) => ("loadFailed", Some(*code), Some(desc.clone())),
            None if self.loading => ("loading", None, None),
            None if self.url.is_empty() || self.url == "about:blank" => ("idle", None, None),
            None => ("success", None, None),
        };
        let reported_url = if status == "loading" || status == "loadFailed" {
            match &self.pending_url {
                Some(pending) if !pending.is_empty() => pending.clone(),
                _ => self.url.clone(),
            }
        } else {
            self.url.clone()
        };
        PreviewTabStatePayload {
            tab_id: tab_id.to_string(),
            status,
            url: reported_url,
            title: self.title.clone(),
            error_code,
            error_description,
            can_go_back: self.can_go_back,
            can_go_forward: self.can_go_forward,
            zoom_factor: self.zoom_factor,
            color_scheme: self.color_scheme.clone(),
            favicon_data_url: self.favicon_data_url.clone(),
            favicon_page_url: self.favicon_page_url.clone(),
            updated_at_ms: now_ms(),
        }
    }
}

#[derive(Default)]
struct SweeperWakeState {
    wake_seq: u64,
    shutdown: bool,
}

/// Managed Tauri state tracking all open preview child webviews.
#[derive(Default)]
pub struct PreviewManager {
    /// Strictly outer to `tabs`: serializes webview rebuilds and `app.get_webview` lookups so
    /// concurrent IPC calls never observe a newly rebuilt label before `spawn_child_webview`
    /// finishes mounting it. Never acquire while holding `tabs` or inside webview callbacks.
    rebuild_lock: Mutex<()>,
    tabs: Mutex<HashMap<String, PreviewTabRecord>>,
    /// The idle sweep thread was started (on the first tab).
    sweeper_started: AtomicBool,
    sweeper_wake: std::sync::Arc<(std::sync::Mutex<SweeperWakeState>, std::sync::Condvar)>,
}

fn notify_sweeper(manager: &PreviewManager) {
    let (lock, cvar) = &*manager.sweeper_wake;
    if let Ok(mut state) = lock.lock() {
        state.wake_seq = state.wake_seq.wrapping_add(1);
        cvar.notify_all();
    }
}

fn shutdown_sweeper(manager: &PreviewManager) {
    let (lock, cvar) = &*manager.sweeper_wake;
    if let Ok(mut state) = lock.lock() {
        state.shutdown = true;
        state.wake_seq = state.wake_seq.wrapping_add(1);
        cvar.notify_all();
    }
}

/// What a webview is built from: a new tab's settings, or a tab record being rebuilt.
struct WebviewSpec {
    label: String,
    url: Url,
    profile_id: String,
    bounds: PreviewBounds,
    visible: bool,
    zoom_factor: f64,
    /// Applied through WebKit's appearance API, which only exists on macOS.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    color_scheme: String,
    devtools: bool,
}

/// One tab as seen by idle eviction.
#[derive(Debug, Clone, Copy)]
struct PreviewLiveness<'a> {
    tab_id: &'a str,
    live: bool,
    visible: bool,
    hidden_since: Instant,
}

/// The hidden tabs whose webviews to destroy at `now`: every live one hidden for `idle_ttl`,
/// then, while more than `max_live` webviews would stay alive, the least recently shown of the
/// remaining hidden ones. Visible tabs are never chosen.
fn select_preview_evictions(
    tabs: &[PreviewLiveness<'_>],
    now: Instant,
    idle_ttl: Duration,
    max_live: usize,
) -> Vec<String> {
    let mut evicted = Vec::new();
    let mut live_count = 0usize;
    let mut kept_hidden: Vec<&PreviewLiveness<'_>> = Vec::new();
    for tab in tabs.iter().filter(|tab| tab.live) {
        if tab.visible {
            live_count += 1;
        } else if now.saturating_duration_since(tab.hidden_since) >= idle_ttl {
            evicted.push(tab.tab_id.to_string());
        } else {
            live_count += 1;
            kept_hidden.push(tab);
        }
    }
    kept_hidden.sort_by_key(|tab| tab.hidden_since);
    for tab in kept_hidden {
        if live_count <= max_live {
            break;
        }
        evicted.push(tab.tab_id.to_string());
        live_count -= 1;
    }
    evicted
}

/// Shortest remaining time until any live hidden tab reaches `idle_ttl`, or `None` when zero
/// live hidden tabs exist so the idle sweeper can park with zero wakeups.
fn next_preview_eviction_delay(
    tabs: &[PreviewLiveness<'_>],
    now: Instant,
    idle_ttl: Duration,
) -> Option<Duration> {
    tabs.iter()
        .filter(|tab| tab.live && !tab.visible)
        .map(|tab| idle_ttl.saturating_sub(now.saturating_duration_since(tab.hidden_since)))
        .min()
}

/// Returns whether an asynchronous webview callback still belongs to the tab's currently
/// live webview generation.
fn should_apply_tab_update(record_live: bool, record_label: &str, expected_label: &str) -> bool {
    record_live && record_label == expected_label
}

/// Whether preview webviews get the inspector: always in debug builds, otherwise once the
/// user asks for it with "Open DevTools".
fn devtools_enabled(requested: bool) -> bool {
    cfg!(debug_assertions) || requested
}

fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(dur) => match i64::try_from(dur.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

fn fnv1a64(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Builds a valid, collision-resistant Tauri webview label `preview-<sanitized>-<hash>`.
pub fn webview_label_for_tab(tab_id: &str) -> String {
    let hash = fnv1a64(tab_id);
    let mut sanitized = String::with_capacity(24);
    let mut prev_underscore = false;
    for ch in tab_id.chars() {
        if sanitized.len() >= 24 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            sanitized.push(ch);
            prev_underscore = false;
        } else if !sanitized.is_empty() && !prev_underscore {
            sanitized.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = sanitized.trim_matches(['_', '-']);
    if trimmed.is_empty() {
        format!("preview-{hash:016x}")
    } else {
        format!("preview-{trimmed}-{hash:016x}")
    }
}

/// Derives a deterministic 16-byte `WKWebsiteDataStore` UUID for a non-incognito profile so
/// preview tabs never share storage with the main app webview.
pub fn data_store_id_for_profile(profile_id: &str) -> Option<[u8; 16]> {
    let trimmed = profile_id.trim();
    if trimmed == INCOGNITO_PROFILE_ID {
        return None;
    }
    let effective = if trimmed.is_empty() {
        DEFAULT_PROFILE_ID
    } else {
        trimmed
    };
    let [a0, a1, a2, a3, a4, a5, a6, a7] =
        fnv1a64(&format!("kingscode-preview-profile-a:v1:{effective}")).to_be_bytes();
    let [b0, b1, b2, b3, b4, b5, b6, b7] =
        fnv1a64(&format!("kingscode-preview-profile-b:v1:{effective}")).to_be_bytes();
    // Mark as RFC 4122 version 4 / variant 1 UUID for NSUUID.
    Some([
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        (a6 & 0x0f) | 0x40,
        a7,
        (b0 & 0x3f) | 0x80,
        b1,
        b2,
        b3,
        b4,
        b5,
        b6,
        b7,
    ])
}

pub fn clamp_zoom_factor(zoom: f64) -> f64 {
    if !zoom.is_finite() {
        return 1.0;
    }
    zoom.clamp(MIN_ZOOM_FACTOR, MAX_ZOOM_FACTOR)
}

pub fn normalize_color_scheme(raw: Option<&str>) -> &'static str {
    match raw {
        Some("light") => "light",
        Some("dark") => "dark",
        _ => "system",
    }
}

pub fn sanitize_favicon_data_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_FAVICON_DATA_URL_BYTES {
        return None;
    }
    if trimmed.starts_with("data:image/") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn emit_to_main<T: Serialize + Clone>(app: &tauri::AppHandle, event: &str, payload: T) {
    if let Err(err) = app.emit_to(EventTarget::webview(MAIN_WEBVIEW_LABEL), event, payload) {
        debug!(event, error = %err, "failed to emit preview event to main webview");
    }
}

fn emit_tab_state(app: &tauri::AppHandle, tab_id: &str, payload: PreviewTabStatePayload) {
    debug!(
        tab_id,
        status = payload.status,
        url = %payload.url,
        can_go_back = payload.can_go_back,
        can_go_forward = payload.can_go_forward,
        "emitting preview tab state"
    );
    emit_to_main(app, PREVIEW_STATE_EVENT, payload);
}

/// The tab's webview, rebuilt first if idle eviction destroyed it.
fn lookup_webview(
    app: &tauri::AppHandle,
    manager: &PreviewManager,
    tab_id: &str,
) -> Result<(String, Webview), String> {
    let _rebuild_guard = manager.rebuild_lock.lock();
    let rebuild = {
        let mut guard = manager.tabs.lock();
        let Some(record) = guard.get_mut(tab_id) else {
            return Err(format!("Unknown preview tab: {tab_id}"));
        };
        if record.live {
            None
        } else {
            match prepare_rebuild(tab_id, record) {
                Ok(plan) => Some(plan),
                Err(err) => return Err(err),
            }
        }
    };
    let Some((spec, payload)) = rebuild else {
        let label = {
            let guard = manager.tabs.lock();
            match guard.get(tab_id) {
                Some(record) => record.label.clone(),
                None => return Err(format!("Unknown preview tab: {tab_id}")),
            }
        };
        return match app.get_webview(&label) {
            Some(webview) => Ok((label, webview)),
            None => Err(format!("Preview webview '{label}' is not mounted")),
        };
    };
    let label = spec.label.clone();
    match spawn_child_webview(app, tab_id, spec) {
        Ok(webview) => {
            debug!(tab_id, label = %label, "rebuilt evicted preview webview");
            emit_tab_state(app, tab_id, payload);
            Ok((label, webview))
        }
        Err(err) => {
            if let Some(record) = manager.tabs.lock().get_mut(tab_id)
                && record.label == label
            {
                record.live = false;
            }
            Err(err)
        }
    }
}

/// Marks an evicted tab live under a new label and returns what to build its webview from,
/// with the state to report: it reloads the page it was on (its back/forward history is gone).
fn prepare_rebuild(
    tab_id: &str,
    record: &mut PreviewTabRecord,
) -> Result<(WebviewSpec, PreviewTabStatePayload), String> {
    let target = match record.pending_url.as_deref().filter(|url| !url.is_empty()) {
        Some(pending) => Some(pending.to_string()),
        None if record.url.is_empty() => None,
        None => Some(record.url.clone()),
    };
    let (url, is_loading) = match parse_initial_preview_url(target.as_deref()) {
        Ok(parsed) => parsed,
        Err(_) => match parse_initial_preview_url(None) {
            Ok(blank) => blank,
            Err(err) => return Err(err),
        },
    };
    record.generation = record.generation.wrapping_add(1);
    record.label = format!("{}-r{}", webview_label_for_tab(tab_id), record.generation);
    record.live = true;
    // Being used again counts as being shown, so the sweep does not evict it right away.
    record.hidden_since = Instant::now();
    record.committed_current_load = false;
    record.load_failed = None;
    record.can_go_back = false;
    record.can_go_forward = false;
    record.loading = is_loading;
    if is_loading {
        record.url = url.as_str().to_string();
        record.pending_url = Some(url.as_str().to_string());
    }
    let spec = WebviewSpec {
        label: record.label.clone(),
        url,
        profile_id: record.profile_id.clone(),
        bounds: record.bounds,
        visible: record.visible,
        zoom_factor: record.zoom_factor,
        color_scheme: record.color_scheme.clone(),
        devtools: devtools_enabled(record.devtools),
    };
    Ok((spec, record.to_payload(tab_id)))
}

fn parse_initial_preview_url(raw: Option<&str>) -> Result<(Url, bool), String> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(url_str) => match navigation::validate_preview_url(url_str) {
            Ok(parsed) => {
                let is_blank = parsed.as_str() == "about:blank";
                Ok((parsed, !is_blank))
            }
            Err(err) => Err(err),
        },
        None => match Url::parse("about:blank") {
            Ok(blank) => Ok((blank, false)),
            Err(err) => Err(format!("Failed to parse about:blank: {err}")),
        },
    }
}

fn request_favicon_capture(app: &tauri::AppHandle, webview: &Webview, tab_id: String) {
    const FAVICON_SCRIPT: &str = r#"(() => {
      try {
        const link = document.querySelector('link[rel~="icon"], link[rel="shortcut icon"]');
        const href = link && typeof link.href === "string" ? link.href : "";
        return href.startsWith("data:image/") ? href : "";
      } catch (_) {
        return "";
      }
    })()"#;

    let app_handle = app.clone();
    let expected_label = webview.label().to_string();
    let _ = webview.eval_with_callback(FAVICON_SCRIPT, move |raw_json| {
        let decoded = match serde_json::from_str::<String>(&raw_json) {
            Ok(value) => value,
            Err(_) => raw_json,
        };
        let Some(data_url) = sanitize_favicon_data_url(&decoded) else {
            return;
        };
        let Some(manager) = app_handle.try_state::<PreviewManager>() else {
            return;
        };
        let payload_opt = {
            let mut guard = manager.tabs.lock();
            match guard.get_mut(&tab_id) {
                Some(record) => {
                    if !should_apply_tab_update(record.live, &record.label, &expected_label) {
                        None
                    } else {
                        let unchanged = record.url.is_empty()
                            || record.url == "about:blank"
                            || (record.favicon_data_url.as_deref() == Some(data_url.as_str())
                                && record.favicon_page_url.as_deref() == Some(record.url.as_str()));
                        if unchanged {
                            None
                        } else {
                            record.favicon_data_url = Some(data_url);
                            record.favicon_page_url = Some(record.url.clone());
                            Some(record.to_payload(&tab_id))
                        }
                    }
                }
                None => None,
            }
        };
        if let Some(payload) = payload_opt {
            emit_tab_state(&app_handle, &tab_id, payload);
        }
    });
}

fn sync_native_nav_state(app: &tauri::AppHandle, webview: &Webview, tab_id: String) {
    #[cfg(target_os = "macos")]
    {
        let app_handle = app.clone();
        let expected_label = webview.label().to_string();
        let _ = webview.with_webview(move |platform| {
            let snapshot = macos::read_nav_snapshot(platform.inner());
            apply_native_nav_snapshot(&app_handle, &tab_id, &expected_label, snapshot);
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, webview, tab_id);
    }
}

#[cfg(target_os = "macos")]
fn apply_native_nav_snapshot(
    app: &tauri::AppHandle,
    tab_id: &str,
    expected_label: &str,
    snapshot: macos::NativeNavSnapshot,
) {
    let Some(manager) = app.try_state::<PreviewManager>() else {
        return;
    };
    let payload_opt = {
        let mut guard = manager.tabs.lock();
        let Some(record) = guard.get_mut(tab_id) else {
            return;
        };
        if !should_apply_tab_update(record.live, &record.label, expected_label) {
            return;
        }
        let mut changed = false;

        if record.can_go_back != snapshot.can_go_back {
            record.can_go_back = snapshot.can_go_back;
            changed = true;
        }
        if record.can_go_forward != snapshot.can_go_forward {
            record.can_go_forward = snapshot.can_go_forward;
            changed = true;
        }
        if let Some(ref url) = snapshot.url
            && !url.is_empty()
            && url != "about:blank"
            && !is_sentinel_url_str(url)
            && record.url != *url
        {
            record.url = url.clone();
            if record.pending_url.as_deref() == Some(url.as_str()) {
                record.pending_url = None;
            }
            if record.favicon_page_url.as_deref() != Some(url.as_str()) {
                record.favicon_data_url = None;
                record.favicon_page_url = None;
            }
            changed = true;
        }
        if let Some(ref title) = snapshot.title
            && record.title != *title
        {
            record.title = title.clone();
            changed = true;
        }

        // Detect provisional load failure (e.g. connection refused on a stopped localhost port):
        // WKWebView flips `loading` from true back to false without committing the navigation.
        if !snapshot.loading && record.loading {
            record.loading = false;
            if !record.committed_current_load
                && let Some(ref failed_url) = record.pending_url
                && failed_url != "about:blank"
            {
                record.load_failed = Some((
                    -1004,
                    "Could not load this page. Make sure the server is running and reachable."
                        .to_string(),
                ));
            }
            changed = true;
        } else if snapshot.loading && !record.loading {
            record.loading = true;
            record.load_failed = None;
            changed = true;
        }

        if changed {
            Some(record.to_payload(tab_id))
        } else {
            None
        }
    };
    if let Some(payload) = payload_opt {
        emit_tab_state(app, tab_id, payload);
    }
}

/// Builds the tab's child webview inside `"main"` from `spec`.
fn spawn_child_webview(
    app: &tauri::AppHandle,
    tab_id: &str,
    spec: WebviewSpec,
) -> Result<Webview, String> {
    let app_for_nav = app.clone();
    let tab_id_for_nav = tab_id.to_string();
    let label_for_nav = spec.label.clone();
    let app_for_new_window = app.clone();
    let tab_id_for_new_window = tab_id.to_string();
    let app_for_title = app.clone();
    let tab_id_for_title = tab_id.to_string();
    let app_for_page_load = app.clone();
    let tab_id_for_page_load = tab_id.to_string();

    let mut builder = WebviewBuilder::new(&spec.label, WebviewUrl::External(spec.url))
        .devtools(spec.devtools)
        .focused(false)
        .on_navigation(move |url| {
            if navigation::is_preview_pick_sentinel_url(url) {
                handle_pick_sentinel_navigation(&app_for_nav, &tab_id_for_nav, &label_for_nav, url);
                return false;
            }
            navigation::is_allowed_preview_navigation_url(url)
        })
        .on_new_window(move |url, _features| {
            if navigation::is_allowed_preview_navigation_url(&url) && url.as_str() != "about:blank"
            {
                emit_to_main(
                    &app_for_new_window,
                    PREVIEW_NEW_WINDOW_EVENT,
                    PreviewNewWindowPayload {
                        tab_id: tab_id_for_new_window.clone(),
                        url: url.as_str().to_string(),
                        background: false,
                    },
                );
            }
            NewWindowResponse::Deny
        })
        .on_document_title_changed(move |webview, title| {
            let Some(state) = app_for_title.try_state::<PreviewManager>() else {
                return;
            };
            let payload_opt = {
                let mut guard = state.tabs.lock();
                match guard.get_mut(&tab_id_for_title) {
                    // Ignores a replaced or evicted webview that is still closing.
                    Some(record)
                        if should_apply_tab_update(record.live, &record.label, webview.label()) =>
                    {
                        if record.title != title {
                            record.title = title;
                            Some(record.to_payload(&tab_id_for_title))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            };
            if let Some(payload) = payload_opt {
                emit_tab_state(&app_for_title, &tab_id_for_title, payload);
            }
            sync_native_nav_state(&app_for_title, &webview, tab_id_for_title.clone());
        })
        .on_page_load(move |webview, payload| {
            let Some(state) = app_for_page_load.try_state::<PreviewManager>() else {
                return;
            };
            let loaded_url = payload.url().as_str().to_string();
            let event_kind = payload.event();
            let state_payload = {
                let mut guard = state.tabs.lock();
                match guard.get_mut(&tab_id_for_page_load) {
                    Some(record)
                        if should_apply_tab_update(record.live, &record.label, webview.label()) =>
                    {
                        match event_kind {
                            PageLoadEvent::Started => {
                                cancel_pending_pick(record);
                                record.committed_current_load = true;
                                record.load_failed = None;
                                if loaded_url != "about:blank" {
                                    record.loading = true;
                                    record.url = loaded_url.clone();
                                    record.pending_url = Some(loaded_url);
                                }
                            }
                            PageLoadEvent::Finished => {
                                record.loading = false;
                                record.load_failed = None;
                                if loaded_url == "about:blank" {
                                    if record.pending_url.is_none() {
                                        record.url.clear();
                                    }
                                } else {
                                    record.committed_current_load = true;
                                    record.url = loaded_url;
                                    record.pending_url = None;
                                }
                            }
                        }
                        Some(record.to_payload(&tab_id_for_page_load))
                    }
                    _ => None,
                }
            };
            if let Some(next_payload) = state_payload {
                emit_tab_state(&app_for_page_load, &tab_id_for_page_load, next_payload);
            }
            sync_native_nav_state(&app_for_page_load, &webview, tab_id_for_page_load.clone());
            if matches!(event_kind, PageLoadEvent::Finished) {
                request_favicon_capture(&app_for_page_load, &webview, tab_id_for_page_load.clone());
            }
        });

    if let Some(store_id) = data_store_id_for_profile(&spec.profile_id) {
        builder = builder.data_store_identifier(store_id);
    } else {
        builder = builder.incognito(true);
    }

    let Some(main_window) = app.get_window(MAIN_WEBVIEW_LABEL) else {
        return Err("Main window is not available".to_string());
    };
    let bounds = spec.bounds;
    let child_webview = match main_window.add_child(
        builder,
        LogicalPosition::new(bounds.x, bounds.y),
        LogicalSize::new(bounds.width, bounds.height),
    ) {
        Ok(webview) => webview,
        Err(err) => return Err(format!("Failed to create preview webview: {err}")),
    };

    if !spec.visible {
        let _ = child_webview.hide();
    }
    if (spec.zoom_factor - 1.0).abs() > f64::EPSILON {
        let _ = child_webview.set_zoom(spec.zoom_factor);
    }

    #[cfg(target_os = "macos")]
    {
        let app_for_kvo = app.clone();
        let tab_id_for_kvo = tab_id.to_string();
        let scheme_for_mac = spec.color_scheme.clone();
        let label_for_kvo = spec.label.clone();
        let _ = child_webview.with_webview(move |platform| {
            macos::set_appearance(platform.inner(), &scheme_for_mac);
            let observer = macos::attach_kvo_observer(
                platform.inner(),
                app_for_kvo.clone(),
                tab_id_for_kvo.clone(),
                label_for_kvo.clone(),
            );
            if let Some(observer) = observer
                && let Some(state) = app_for_kvo.try_state::<PreviewManager>()
            {
                let mut guard = state.tabs.lock();
                match guard.get_mut(&tab_id_for_kvo) {
                    Some(record) if record.label == label_for_kvo => {
                        if let Some(previous) = record.kvo_observer.replace(observer) {
                            previous.detach_on_main_thread();
                        }
                    }
                    _ => observer.detach_on_main_thread(),
                }
            }
        });
    }

    Ok(child_webview)
}

/// Creates (or updates if already present) a native child preview webview inside `"main"`.
#[tauri::command]
pub fn preview_create_tab(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    input: PreviewCreateTabInput,
) -> Result<PreviewTabStatePayload, String> {
    let tab_id = input.tab_id.trim().to_string();
    if tab_id.is_empty() {
        return Err("Preview tabId cannot be empty".to_string());
    }

    let zoom_factor = match input.zoom_factor {
        Some(zoom) => clamp_zoom_factor(zoom),
        None => 1.0,
    };
    let color_scheme = normalize_color_scheme(input.color_scheme.as_deref()).to_string();
    let profile_id = match input
        .profile_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => value.to_string(),
        None => DEFAULT_PROFILE_ID.to_string(),
    };
    let bounds = match input.bounds {
        Some(rect) => rect.sanitized(),
        None => PreviewBounds {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
    };
    let want_visible = input.visible == Some(true) && input.bounds.is_some();

    // Idempotent fast-path if the tab already exists.
    let rebuild_guard = manager.rebuild_lock.lock();
    let existing = {
        let mut guard = manager.tabs.lock();
        if let Some(record) = guard.get_mut(&tab_id) {
            record.zoom_factor = zoom_factor;
            record.color_scheme = color_scheme.clone();
            if input.bounds.is_some() {
                record.bounds = bounds;
            }
            if record.visible && !want_visible {
                record.hidden_since = Instant::now();
            }
            record.visible = want_visible;
            Some((
                record.label.clone(),
                record.live,
                record.to_payload(&tab_id),
            ))
        } else {
            None
        }
    };
    if let Some((label, live, payload)) = existing {
        if !live && want_visible {
            drop(rebuild_guard);
            // Idle eviction destroyed its webview: rebuild it, shown, from the record.
            if let Err(err) = lookup_webview(&app, &manager, &tab_id) {
                return Err(err);
            }
            let _ = enforce_preview_limits(&app, &manager);
            notify_sweeper(&manager);
            let rebuilt = manager
                .tabs
                .lock()
                .get(&tab_id)
                .map(|record| record.to_payload(&tab_id));
            return match rebuilt {
                Some(payload) => Ok(payload),
                None => Ok(payload),
            };
        }
        if let Some(webview) = app.get_webview(&label) {
            let _ = webview.set_zoom(zoom_factor);
            if input.bounds.is_some() {
                let _ = webview.set_bounds(bounds.to_tauri_rect());
            }
            if want_visible {
                let _ = webview.show();
            } else {
                let _ = webview.hide();
            }
            #[cfg(target_os = "macos")]
            {
                let scheme = color_scheme.clone();
                let _ = webview.with_webview(move |platform| {
                    macos::set_appearance(platform.inner(), &scheme);
                });
            }
        }
        drop(rebuild_guard);
        if !want_visible {
            let _ = enforce_preview_limits(&app, &manager);
            notify_sweeper(&manager);
        }
        emit_tab_state(&app, &tab_id, payload.clone());
        return Ok(payload);
    }
    drop(rebuild_guard);

    let (initial_url, is_loading_initial) = match parse_initial_preview_url(input.url.as_deref()) {
        Ok(parsed) => parsed,
        Err(err) => return Err(err),
    };
    let label = webview_label_for_tab(&tab_id);
    if app.get_window(MAIN_WEBVIEW_LABEL).is_none() {
        return Err("Main window is not available".to_string());
    }

    let initial_url_string = initial_url.as_str().to_string();
    let initial_record = PreviewTabRecord {
        label: label.clone(),
        profile_id: profile_id.clone(),
        url: if is_loading_initial {
            initial_url_string.clone()
        } else {
            String::new()
        },
        pending_url: if is_loading_initial {
            Some(initial_url_string.clone())
        } else {
            None
        },
        title: String::new(),
        loading: is_loading_initial,
        committed_current_load: false,
        load_failed: None,
        can_go_back: false,
        can_go_forward: false,
        zoom_factor,
        color_scheme: color_scheme.clone(),
        visible: want_visible,
        bounds,
        favicon_data_url: None,
        favicon_page_url: None,
        live: true,
        hidden_since: Instant::now(),
        devtools: false,
        generation: 0,
        annotation_send_enabled: false,
        pending_pick: None,
        #[cfg(target_os = "macos")]
        kvo_observer: None,
    };
    let initial_payload = initial_record.to_payload(&tab_id);
    manager.tabs.lock().insert(tab_id.clone(), initial_record);

    let spec = WebviewSpec {
        label,
        url: initial_url,
        profile_id,
        bounds,
        visible: want_visible,
        zoom_factor,
        color_scheme,
        devtools: devtools_enabled(false),
    };
    if let Err(err) = spawn_child_webview(&app, &tab_id, spec) {
        manager.tabs.lock().remove(&tab_id);
        return Err(err);
    }
    start_idle_sweeper(&app, &manager);
    let _ = enforce_preview_limits(&app, &manager);
    if !want_visible {
        notify_sweeper(&manager);
    }

    emit_tab_state(&app, &tab_id, initial_payload.clone());
    Ok(initial_payload)
}

/// Closes a preview child webview and removes any attached native observers.
#[tauri::command]
pub fn preview_close_tab(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<(), String> {
    let removed = manager.tabs.lock().remove(&tab_id);
    let Some(record) = removed else {
        return Ok(());
    };
    close_preview_record(&app, record);
    notify_sweeper(&manager);
    Ok(())
}

fn close_preview_record(app: &tauri::AppHandle, mut record: PreviewTabRecord) {
    detach_webview(&mut record).close(app);
}

/// A tab's webview taken off its record, to close once the tabs lock is released (closing
/// can run webview callbacks that take that lock).
struct DetachedWebview {
    label: String,
    #[cfg(target_os = "macos")]
    observer: Option<macos::SendableKvoObserver>,
}

impl DetachedWebview {
    /// Detaches the native observers and closes the webview, if it still exists.
    fn close(self, app: &tauri::AppHandle) {
        #[cfg(target_os = "macos")]
        {
            if let Some(observer) = self.observer {
                let _ = app.run_on_main_thread(move || {
                    observer.detach_on_main_thread();
                });
            }
        }
        if let Some(webview) = app.get_webview(&self.label)
            && let Err(err) = webview.close()
        {
            warn!(label = %self.label, error = %err, "failed to close preview webview");
        }
    }
}

/// Marks the tab as having no webview and returns the one it had, to close.
fn detach_webview(record: &mut PreviewTabRecord) -> DetachedWebview {
    cancel_pending_pick(record);
    record.live = false;
    DetachedWebview {
        label: record.label.clone(),
        #[cfg(target_os = "macos")]
        observer: record.kvo_observer.take(),
    }
}

/// Destroys the webviews of hidden tabs idle past [`PREVIEW_IDLE_TTL`] and of the least
/// recently shown hidden tabs beyond [`MAX_LIVE_PREVIEW_WEBVIEWS`]. Their records stay, so
/// the next show (or any command on the tab) rebuilds the webview at the same page.
///
/// Returns the shortest remaining TTL across any remaining live hidden tabs, or `None` if
/// none are hidden and live.
fn enforce_preview_limits(app: &tauri::AppHandle, manager: &PreviewManager) -> Option<Duration> {
    let now = Instant::now();
    let mut released = Vec::new();
    let next_delay = {
        let mut guard = manager.tabs.lock();
        let selected = {
            let tabs: Vec<PreviewLiveness<'_>> = guard
                .iter()
                .map(|(tab_id, record)| PreviewLiveness {
                    tab_id: tab_id.as_str(),
                    live: record.live,
                    visible: record.visible,
                    hidden_since: record.hidden_since,
                })
                .collect();
            select_preview_evictions(&tabs, now, PREVIEW_IDLE_TTL, MAX_LIVE_PREVIEW_WEBVIEWS)
        };
        for tab_id in selected {
            if let Some(record) = guard.get_mut(&tab_id) {
                debug!(tab_id = %tab_id, label = %record.label, "evicting idle hidden preview webview");
                released.push(detach_webview(record));
            }
        }
        let remaining_tabs: Vec<PreviewLiveness<'_>> = guard
            .iter()
            .map(|(tab_id, record)| PreviewLiveness {
                tab_id: tab_id.as_str(),
                live: record.live,
                visible: record.visible,
                hidden_since: record.hidden_since,
            })
            .collect();
        next_preview_eviction_delay(&remaining_tabs, now, PREVIEW_IDLE_TTL)
    };
    let evicted_any = !released.is_empty();
    for webview in released {
        webview.close(app);
    }
    if evicted_any {
        notify_sweeper(manager);
    }
    next_delay
}

/// Starts the thread that applies [`enforce_preview_limits`] when hidden live tabs approach
/// [`PREVIEW_IDLE_TTL`], parking on a [`std::sync::Condvar`] with zero wakeups when none exist.
fn start_idle_sweeper(app: &tauri::AppHandle, manager: &PreviewManager) {
    if manager.sweeper_started.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let wake = std::sync::Arc::clone(&manager.sweeper_wake);
    let spawned = std::thread::Builder::new()
        .name("preview-idle-sweep".to_string())
        .spawn(move || {
            let (lock, cvar) = &*wake;
            loop {
                let seq = {
                    let guard = match lock.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    if guard.shutdown {
                        break;
                    }
                    guard.wake_seq
                };

                let delay = match app.try_state::<PreviewManager>() {
                    Some(manager) => enforce_preview_limits(&app, &manager),
                    None => break,
                };

                let mut guard = match lock.lock() {
                    Ok(g) => g,
                    Err(_) => break,
                };
                while !guard.shutdown && guard.wake_seq == seq {
                    match delay {
                        None => {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        Some(d) => {
                            let wait_dur = d.max(Duration::from_millis(50));
                            let (next_guard, result) = match cvar.wait_timeout(guard, wait_dur) {
                                Ok(pair) => pair,
                                Err(_) => return,
                            };
                            guard = next_guard;
                            if result.timed_out() {
                                break;
                            }
                        }
                    }
                }
            }
        });
    if let Err(err) = spawned {
        warn!(error = %err, "failed to start the preview idle sweep");
        manager.sweeper_started.store(false, Ordering::SeqCst);
    }
}

/// Closes all open preview child webviews (used during graceful app shutdown).
pub fn close_all_preview_tabs(app: &tauri::AppHandle) {
    let Some(manager) = app.try_state::<PreviewManager>() else {
        return;
    };
    shutdown_sweeper(&manager);
    let records: Vec<PreviewTabRecord> = {
        let mut guard = manager.tabs.lock();
        guard.drain().map(|(_, record)| record).collect()
    };
    for record in records {
        close_preview_record(app, record);
    }
}

/// Updates the preview child webview's logical pixel bounds relative to the main window content.
#[tauri::command]
pub fn preview_set_bounds(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    input: PreviewSetBoundsInput,
) -> Result<(), String> {
    let next = PreviewBounds {
        x: input.x,
        y: input.y,
        width: input.width,
        height: input.height,
    }
    .sanitized();

    let _rebuild_guard = manager.rebuild_lock.lock();
    let label = {
        let mut guard = manager.tabs.lock();
        let Some(record) = guard.get_mut(&input.tab_id) else {
            return Ok(());
        };
        if record.bounds == next {
            return Ok(());
        }
        record.bounds = next;
        record.label.clone()
    };

    if let Some(webview) = app.get_webview(&label)
        && let Err(err) = webview.set_bounds(next.to_tauri_rect())
    {
        return Err(format!("Failed to set preview bounds: {err}"));
    }
    Ok(())
}

/// Shows or hides a preview child webview.
#[tauri::command]
pub fn preview_set_visible(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
    visible: bool,
) -> Result<(), String> {
    let rebuild_guard = manager.rebuild_lock.lock();
    let (label, bounds, live) = {
        let mut guard = manager.tabs.lock();
        let Some(record) = guard.get_mut(&tab_id) else {
            return Ok(());
        };
        if record.visible == visible {
            return Ok(());
        }
        record.visible = visible;
        if !visible {
            record.hidden_since = Instant::now();
        }
        (record.label.clone(), record.bounds, record.live)
    };

    if !visible {
        let hidden = match app.get_webview(&label) {
            Some(webview) => webview.hide(),
            None => Ok(()),
        };
        drop(rebuild_guard);
        let _ = enforce_preview_limits(&app, &manager);
        notify_sweeper(&manager);
        return match hidden {
            Ok(()) => Ok(()),
            Err(err) => Err(format!("Failed to hide preview webview: {err}")),
        };
    }
    if !live {
        drop(rebuild_guard);
        // Idle eviction destroyed its webview: rebuild it (shown, at its bounds).
        let rebuilt = lookup_webview(&app, &manager, &tab_id);
        let _ = enforce_preview_limits(&app, &manager);
        notify_sweeper(&manager);
        return match rebuilt {
            Ok(_) => Ok(()),
            Err(err) => Err(err),
        };
    }

    if let Some(webview) = app.get_webview(&label) {
        if visible {
            let _ = webview.set_bounds(bounds.to_tauri_rect());
            if let Err(err) = webview.show() {
                return Err(format!("Failed to show preview webview: {err}"));
            }
        } else if let Err(err) = webview.hide() {
            return Err(format!("Failed to hide preview webview: {err}"));
        }
    }
    drop(rebuild_guard);
    notify_sweeper(&manager);
    Ok(())
}

/// Navigates a preview child webview to a validated `http:`, `https:`, or `about:blank` URL.
#[tauri::command]
pub fn preview_navigate(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
    url: String,
) -> Result<(), String> {
    let parsed = match navigation::validate_preview_url(&url) {
        Ok(valid) => valid,
        Err(err) => return Err(err),
    };
    let (_, webview) = match lookup_webview(&app, &manager, &tab_id) {
        Ok(found) => found,
        Err(err) => return Err(err),
    };

    let url_str = parsed.as_str().to_string();
    let payload_opt = {
        let mut guard = manager.tabs.lock();
        guard.get_mut(&tab_id).map(|record| {
            cancel_pending_pick(record);
            record.committed_current_load = false;
            record.load_failed = None;
            if url_str == "about:blank" {
                record.loading = false;
                record.url.clear();
                record.pending_url = None;
            } else {
                record.loading = true;
                record.url = url_str.clone();
                record.pending_url = Some(url_str.clone());
            }
            record.to_payload(&tab_id)
        })
    };
    if let Some(payload) = payload_opt {
        emit_tab_state(&app, &tab_id, payload);
    }

    match webview.navigate(parsed) {
        Ok(()) => Ok(()),
        Err(err) => Err(format!("Failed to navigate preview webview: {err}")),
    }
}

/// Navigates back in the preview child webview's history.
#[tauri::command]
pub fn preview_go_back(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<(), String> {
    let (_, webview) = match lookup_webview(&app, &manager, &tab_id) {
        Ok(found) => found,
        Err(err) => return Err(err),
    };
    if let Some(record) = manager.tabs.lock().get_mut(&tab_id) {
        cancel_pending_pick(record);
    }
    #[cfg(target_os = "macos")]
    {
        if let Err(err) = webview.with_webview(|platform| {
            macos::go_back(platform.inner());
        }) {
            return Err(format!("Failed to go back: {err}"));
        }
        sync_native_nav_state(&app, &webview, tab_id);
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        match webview.eval("window.history.back()") {
            Ok(()) => Ok(()),
            Err(err) => Err(format!("Failed to go back: {err}")),
        }
    }
}

/// Navigates forward in the preview child webview's history.
#[tauri::command]
pub fn preview_go_forward(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<(), String> {
    let (_, webview) = match lookup_webview(&app, &manager, &tab_id) {
        Ok(found) => found,
        Err(err) => return Err(err),
    };
    if let Some(record) = manager.tabs.lock().get_mut(&tab_id) {
        cancel_pending_pick(record);
    }
    #[cfg(target_os = "macos")]
    {
        if let Err(err) = webview.with_webview(|platform| {
            macos::go_forward(platform.inner());
        }) {
            return Err(format!("Failed to go forward: {err}"));
        }
        sync_native_nav_state(&app, &webview, tab_id);
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        match webview.eval("window.history.forward()") {
            Ok(()) => Ok(()),
            Err(err) => Err(format!("Failed to go forward: {err}")),
        }
    }
}

/// Reloads the preview child webview (or retries a failed URL).
#[tauri::command]
pub fn preview_reload(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<(), String> {
    reload_impl(&app, &manager, &tab_id, false)
}

/// Hard-reloads the preview child webview bypassing cache (`reloadFromOrigin` on macOS).
#[tauri::command]
pub fn preview_hard_reload(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<(), String> {
    reload_impl(&app, &manager, &tab_id, true)
}

fn reload_impl(
    app: &tauri::AppHandle,
    manager: &PreviewManager,
    tab_id: &str,
    bypass_cache: bool,
) -> Result<(), String> {
    let (_, webview) = match lookup_webview(app, manager, tab_id) {
        Ok(found) => found,
        Err(err) => return Err(err),
    };
    let (retry_url, payload_opt) = {
        let mut guard = manager.tabs.lock();
        match guard.get_mut(tab_id) {
            Some(record) => {
                cancel_pending_pick(record);
                let retry = if record.load_failed.is_some() {
                    record
                        .pending_url
                        .clone()
                        .filter(|value| !value.is_empty())
                        .or_else(|| {
                            if record.url.is_empty() {
                                None
                            } else {
                                Some(record.url.clone())
                            }
                        })
                } else {
                    None
                };
                record.committed_current_load = false;
                record.load_failed = None;
                record.loading = true;
                (retry, Some(record.to_payload(tab_id)))
            }
            None => (None, None),
        }
    };
    if let Some(payload) = payload_opt {
        emit_tab_state(app, tab_id, payload);
    }

    if let Some(url_str) = retry_url {
        let parsed = match navigation::validate_preview_url(&url_str) {
            Ok(valid) => valid,
            Err(err) => return Err(err),
        };
        return match webview.navigate(parsed) {
            Ok(()) => Ok(()),
            Err(err) => Err(format!("Failed to reload preview webview: {err}")),
        };
    }

    if bypass_cache {
        #[cfg(target_os = "macos")]
        {
            return match webview.with_webview(|platform| {
                macos::reload_from_origin(platform.inner());
            }) {
                Ok(()) => Ok(()),
                Err(err) => Err(format!("Failed to hard-reload preview webview: {err}")),
            };
        }
    }

    match webview.reload() {
        Ok(()) => Ok(()),
        Err(err) => Err(format!("Failed to reload preview webview: {err}")),
    }
}

/// Stops an in-progress page load in the preview child webview.
#[tauri::command]
pub fn preview_stop_loading(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<(), String> {
    let (_, webview) = match lookup_webview(&app, &manager, &tab_id) {
        Ok(found) => found,
        Err(err) => return Err(err),
    };
    #[cfg(target_os = "macos")]
    {
        if let Err(err) = webview.with_webview(|platform| {
            macos::stop_loading(platform.inner());
        }) {
            return Err(format!("Failed to stop loading: {err}"));
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Err(err) = webview.eval("window.stop()") {
            return Err(format!("Failed to stop loading: {err}"));
        }
    }

    let payload_opt = {
        let mut guard = manager.tabs.lock();
        guard.get_mut(&tab_id).map(|record| {
            record.loading = false;
            record.pending_url = None;
            record.to_payload(&tab_id)
        })
    };
    if let Some(payload) = payload_opt {
        emit_tab_state(&app, &tab_id, payload);
    }
    Ok(())
}

/// Sets the preview child webview's page zoom factor (clamped to `[0.25, 5.0]`).
#[tauri::command]
pub fn preview_set_zoom(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
    zoom_factor: f64,
) -> Result<(), String> {
    let clamped = clamp_zoom_factor(zoom_factor);
    let (_, webview) = match lookup_webview(&app, &manager, &tab_id) {
        Ok(found) => found,
        Err(err) => return Err(err),
    };
    if let Err(err) = webview.set_zoom(clamped) {
        return Err(format!("Failed to set preview zoom: {err}"));
    }
    let payload_opt = {
        let mut guard = manager.tabs.lock();
        guard.get_mut(&tab_id).map(|record| {
            record.zoom_factor = clamped;
            record.to_payload(&tab_id)
        })
    };
    if let Some(payload) = payload_opt {
        emit_tab_state(&app, &tab_id, payload);
    }
    Ok(())
}

/// Sets the preview child webview's preferred color scheme (`"system"`, `"light"`, or `"dark"`).
#[tauri::command]
pub fn preview_set_color_scheme(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
    color_scheme: String,
) -> Result<(), String> {
    let normalized = normalize_color_scheme(Some(&color_scheme)).to_string();
    let (_, webview) = match lookup_webview(&app, &manager, &tab_id) {
        Ok(found) => found,
        Err(err) => return Err(err),
    };
    #[cfg(target_os = "macos")]
    {
        let scheme = normalized.clone();
        if let Err(err) = webview.with_webview(move |platform| {
            macos::set_appearance(platform.inner(), &scheme);
        }) {
            return Err(format!("Failed to set preview color scheme: {err}"));
        }
    }
    // Only macOS applies the scheme natively; elsewhere the lookup just validates the tab.
    #[cfg(not(target_os = "macos"))]
    let _ = webview;
    let payload_opt = {
        let mut guard = manager.tabs.lock();
        guard.get_mut(&tab_id).map(|record| {
            record.color_scheme = normalized;
            record.to_payload(&tab_id)
        })
    };
    if let Some(payload) = payload_opt {
        emit_tab_state(&app, &tab_id, payload);
    }
    Ok(())
}

/// Opens the Web Inspector (DevTools) for the preview child webview.
#[tauri::command]
pub fn preview_open_devtools(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        {
            let mut guard = manager.tabs.lock();
            let Some(record) = guard.get_mut(&tab_id) else {
                return Err(format!("Unknown preview tab: {tab_id}"));
            };
            record.devtools = true;
        }
        let (_, webview) = match lookup_webview(&app, &manager, &tab_id) {
            Ok(found) => found,
            Err(err) => return Err(err),
        };
        let _ = webview.with_webview(|platform| {
            macos::enable_devtools(platform.inner());
        });
        let webview_for_open = webview.clone();
        let _ = app.run_on_main_thread(move || {
            webview_for_open.open_devtools();
        });
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    {
        // Release builds create preview webviews without the inspector; the first request
        // rebuilds the tab's webview with it (reloading its page), and later ones reuse it.
        let detached = {
            let mut guard = manager.tabs.lock();
            let Some(record) = guard.get_mut(&tab_id) else {
                return Err(format!("Unknown preview tab: {tab_id}"));
            };
            let needs_rebuild = record.live && !devtools_enabled(record.devtools);
            record.devtools = true;
            if needs_rebuild {
                Some(detach_webview(record))
            } else {
                None
            }
        };
        let needs_rebuild = detached.is_some();
        if let Some(webview) = detached {
            webview.close(&app);
        }
        let (_, webview) = match lookup_webview(&app, &manager, &tab_id) {
            Ok(found) => found,
            Err(err) => return Err(err),
        };
        if needs_rebuild {
            debug!(tab_id = %tab_id, "rebuilt preview webview with the inspector enabled");
        }
        webview.open_devtools();
        Ok(())
    }
}

/// Focuses the preview child webview.
#[tauri::command]
pub fn preview_focus(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<(), String> {
    let (_, webview) = match lookup_webview(&app, &manager, &tab_id) {
        Ok(found) => found,
        Err(err) => return Err(err),
    };
    match webview.set_focus() {
        Ok(()) => Ok(()),
        Err(err) => Err(format!("Failed to focus preview webview: {err}")),
    }
}

/// Clears preview cookies, cache, or all browsing data for a profile without touching main app storage.
#[tauri::command]
pub fn preview_clear_browsing_data(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    input: PreviewClearDataInput,
) -> Result<(), String> {
    let kind = match input.kind.as_str() {
        "cookies" => "cookies",
        "cache" => "cache",
        "all" => "all",
        other => return Err(format!("Unsupported clear browsing data kind: {other}")),
    };

    let target_profiles: Vec<String> = match input
        .profile_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(profile) => vec![profile.to_string()],
        None => {
            let mut profiles = vec![DEFAULT_PROFILE_ID.to_string()];
            let guard = manager.tabs.lock();
            for record in guard.values() {
                if !profiles.contains(&record.profile_id) {
                    profiles.push(record.profile_id.clone());
                }
            }
            profiles
        }
    };

    #[cfg(target_os = "macos")]
    {
        let open_incognito_labels: Vec<String> = {
            let guard = manager.tabs.lock();
            guard
                .values()
                .filter(|record| {
                    record.profile_id == INCOGNITO_PROFILE_ID
                        && target_profiles.iter().any(|p| p == INCOGNITO_PROFILE_ID)
                })
                .map(|record| record.label.clone())
                .collect()
        };
        for label in open_incognito_labels {
            if let Some(webview) = app.get_webview(&label) {
                let kind_owned = kind.to_string();
                let _ = webview.with_webview(move |platform| {
                    macos::clear_webview_data(platform.inner(), &kind_owned, true);
                });
            }
        }

        let store_ids: Vec<[u8; 16]> = target_profiles
            .iter()
            .filter_map(|profile| data_store_id_for_profile(profile))
            .collect();
        let kind_owned = kind.to_string();
        if let Err(err) = app.run_on_main_thread(move || {
            macos::clear_profile_stores(&store_ids, &kind_owned);
        }) {
            return Err(format!("Failed to schedule browsing data clear: {err}"));
        }
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = kind;
        let labels: Vec<String> = {
            let guard = manager.tabs.lock();
            guard
                .values()
                .filter(|record| target_profiles.contains(&record.profile_id))
                .map(|record| record.label.clone())
                .collect()
        };
        for label in labels {
            if let Some(webview) = app.get_webview(&label) {
                let _ = webview.clear_all_browsing_data();
            }
        }
        Ok(())
    }
}

const PICKER_CLEANUP_SCRIPT: &str = r#"(() => {
  if (typeof window.__kingscodeElementPickerCleanup === "function") {
    try {
      window.__kingscodeElementPickerCleanup();
    } catch (_) {}
  }
})();"#;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPickedRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPickedElement {
    page_url: Option<String>,
    page_title: Option<String>,
    tag_name: String,
    selector: Option<String>,
    #[serde(default)]
    html_preview: String,
    #[serde(default)]
    styles: HashMap<String, String>,
    rect: Option<RawPickedRect>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPickSentinelMessage {
    nonce: String,
    action: String,
    element: Option<RawPickedElement>,
}

#[derive(Debug, PartialEq)]
enum PickSentinelOutcome {
    Picked(PreviewPickedElementPayload),
    Cancelled,
}

#[derive(Debug, PartialEq)]
enum PickSentinelError {
    Ignored(String),
    MalformedAuthorizedPayload(String),
}

/// Used by the macOS native navigation-state sync, which can observe the denied sentinel URL.
#[cfg(target_os = "macos")]
fn is_sentinel_url_str(raw: &str) -> bool {
    match Url::parse(raw) {
        Ok(parsed) => navigation::is_preview_pick_sentinel_url(&parsed),
        Err(_) => false,
    }
}

fn cancel_pending_pick(record: &mut PreviewTabRecord) {
    if let Some(pending) = record.pending_pick.take() {
        let _ = pending.sender.send(None);
    }
}

fn generate_pick_nonce() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    if let Err(err) = getrandom::fill(&mut bytes) {
        return Err(format!("Failed to generate element picker nonce: {err}"));
    }
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

fn constant_time_eq(lhs: &str, rhs: &str) -> bool {
    let lhs_bytes = lhs.as_bytes();
    let rhs_bytes = rhs.as_bytes();
    if lhs_bytes.len() != rhs_bytes.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (left, right) in lhs_bytes.iter().zip(rhs_bytes.iter()) {
        diff |= left ^ right;
    }
    diff == 0
}

fn decode_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_percent_encoded_utf8(input: &str, max_decoded_bytes: usize) -> Result<String, String> {
    let mut decoded = Vec::with_capacity(input.len().min(max_decoded_bytes));
    let mut iter = input.as_bytes().iter().copied();
    while let Some(byte) = iter.next() {
        let next_byte = if byte == b'%' {
            let Some(high_raw) = iter.next() else {
                return Err("Truncated percent-encoding in picker payload".to_string());
            };
            let Some(low_raw) = iter.next() else {
                return Err("Truncated percent-encoding in picker payload".to_string());
            };
            let (Some(high), Some(low)) = (decode_hex_nibble(high_raw), decode_hex_nibble(low_raw))
            else {
                return Err("Invalid hex escape in picker payload".to_string());
            };
            (high << 4) | low
        } else {
            byte
        };
        if decoded.len() >= max_decoded_bytes {
            return Err("Picker payload exceeds decoded size limit".to_string());
        }
        decoded.push(next_byte);
    }
    match String::from_utf8(decoded) {
        Ok(text) => Ok(text),
        Err(_) => Err("Picker payload is not valid UTF-8".to_string()),
    }
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize, append_ellipsis: bool) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    const ELLIPSIS: &str = "…";
    let budget = if append_ellipsis {
        max_bytes.saturating_sub(ELLIPSIS.len())
    } else {
        max_bytes
    };
    let mut end = 0usize;
    for (idx, ch) in input.char_indices() {
        let next_end = idx.saturating_add(ch.len_utf8());
        if next_end > budget {
            break;
        }
        end = next_end;
    }
    let prefix = match input.get(..end) {
        Some(slice) => slice,
        None => "",
    };
    if append_ellipsis && max_bytes >= ELLIPSIS.len() {
        let mut out = String::with_capacity(prefix.len() + ELLIPSIS.len());
        out.push_str(prefix);
        out.push_str(ELLIPSIS);
        out
    } else {
        prefix.to_string()
    }
}

fn sanitize_single_line_text(input: &str, max_bytes: usize) -> String {
    let cleaned: String = input.chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = cleaned.trim();
    truncate_utf8_bytes(trimmed, max_bytes, false)
}

fn sanitize_tag_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > MAX_PICK_TAG_BYTES {
        return None;
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return None;
    };
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == ':') {
        return None;
    }
    Some(trimmed)
}

fn format_allowlisted_styles(raw: &HashMap<String, String>) -> String {
    let mut out = String::new();
    for prop in ALLOWED_PICK_STYLE_PROPERTIES {
        let Some(value) = raw.get(prop) else {
            continue;
        };
        let clean = sanitize_single_line_text(value, MAX_PICK_STYLE_VALUE_BYTES);
        if clean.is_empty() {
            continue;
        }
        let line_len = prop.len() + 2 + clean.len() + 1;
        let sep_len = usize::from(!out.is_empty());
        if out.len() + sep_len + line_len > MAX_PICK_STYLES_BYTES {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(prop);
        out.push_str(": ");
        out.push_str(&clean);
        out.push(';');
    }
    out
}

fn sanitize_picked_rect(raw: Option<RawPickedRect>) -> PreviewPickedElementRect {
    let Some(rect) = raw else {
        return PreviewPickedElementRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
    };
    PreviewPickedElementRect {
        x: if rect.x.is_finite() { rect.x } else { 0.0 },
        y: if rect.y.is_finite() { rect.y } else { 0.0 },
        width: if rect.width.is_finite() {
            rect.width.max(0.0)
        } else {
            0.0
        },
        height: if rect.height.is_finite() {
            rect.height.max(0.0)
        } else {
            0.0
        },
    }
}

fn resolve_picked_page_url(raw: Option<&str>, fallback_page_url: &str) -> Option<String> {
    if let Some(candidate) = raw
        && candidate.len() <= MAX_PICK_URL_BYTES
        && let Ok(parsed) = navigation::validate_preview_url(candidate)
        && parsed.as_str() != "about:blank"
    {
        return Some(parsed.as_str().to_string());
    }
    if fallback_page_url.len() <= MAX_PICK_URL_BYTES
        && let Ok(parsed) = navigation::validate_preview_url(fallback_page_url)
        && parsed.as_str() != "about:blank"
    {
        return Some(parsed.as_str().to_string());
    }
    None
}

fn parse_pick_sentinel_url(
    url: &Url,
    expected_nonce: &str,
    fallback_page_url: &str,
    picked_at_ms: i64,
) -> Result<PickSentinelOutcome, PickSentinelError> {
    if !navigation::is_preview_pick_sentinel_url(url) {
        return Err(PickSentinelError::Ignored(
            "URL is not the element picker sentinel".to_string(),
        ));
    }
    if expected_nonce.is_empty() {
        return Err(PickSentinelError::Ignored(
            "No active nonce for element picker".to_string(),
        ));
    }
    let Some(fragment) = url.fragment() else {
        return Err(PickSentinelError::Ignored(
            "Missing fragment on element picker sentinel URL".to_string(),
        ));
    };
    if fragment.is_empty() || fragment.len() > MAX_PICK_SENTINEL_FRAGMENT_BYTES {
        return Err(PickSentinelError::Ignored(
            "Element picker sentinel fragment is empty or exceeds size cap".to_string(),
        ));
    }
    let json_text = match decode_percent_encoded_utf8(fragment, MAX_PICK_JSON_BYTES) {
        Ok(decoded) => decoded,
        Err(err) => return Err(PickSentinelError::Ignored(err)),
    };
    let parsed: RawPickSentinelMessage = match serde_json::from_str(&json_text) {
        Ok(value) => value,
        Err(err) => {
            return Err(PickSentinelError::Ignored(format!(
                "Invalid JSON in element picker sentinel: {err}"
            )));
        }
    };
    if !constant_time_eq(&parsed.nonce, expected_nonce) {
        return Err(PickSentinelError::Ignored(
            "Element picker nonce mismatch".to_string(),
        ));
    }

    match parsed.action.as_str() {
        "cancel" => Ok(PickSentinelOutcome::Cancelled),
        "pick" => {
            let Some(raw_el) = parsed.element else {
                return Err(PickSentinelError::MalformedAuthorizedPayload(
                    "Missing element payload for pick action".to_string(),
                ));
            };
            let Some(tag_name) = sanitize_tag_name(&raw_el.tag_name) else {
                return Err(PickSentinelError::MalformedAuthorizedPayload(
                    "Invalid tagName in picked element".to_string(),
                ));
            };
            let Some(page_url) =
                resolve_picked_page_url(raw_el.page_url.as_deref(), fallback_page_url)
            else {
                return Err(PickSentinelError::MalformedAuthorizedPayload(
                    "Picked element has no valid http/https page URL".to_string(),
                ));
            };
            let page_title = raw_el
                .page_title
                .as_deref()
                .map(|title| sanitize_single_line_text(title, MAX_PICK_TITLE_BYTES))
                .filter(|title| !title.is_empty());
            let selector = raw_el
                .selector
                .as_deref()
                .map(|sel| sanitize_single_line_text(sel, MAX_PICK_SELECTOR_BYTES))
                .filter(|sel| !sel.is_empty());
            let normalized_html = raw_el
                .html_preview
                .replace("\r\n", "\n")
                .trim_matches('\n')
                .to_string();
            let html_preview = truncate_utf8_bytes(&normalized_html, MAX_PICK_HTML_BYTES, true);
            let styles = format_allowlisted_styles(&raw_el.styles);
            let rect = sanitize_picked_rect(raw_el.rect);
            Ok(PickSentinelOutcome::Picked(PreviewPickedElementPayload {
                page_url,
                page_title,
                tag_name,
                selector,
                html_preview,
                styles,
                rect,
                picked_at_ms,
            }))
        }
        other => Err(PickSentinelError::MalformedAuthorizedPayload(format!(
            "Unsupported element picker action: {other}"
        ))),
    }
}

fn handle_pick_sentinel_navigation(
    app: &tauri::AppHandle,
    tab_id: &str,
    expected_label: &str,
    url: &Url,
) {
    let Some(manager) = app.try_state::<PreviewManager>() else {
        return;
    };
    let resolution = {
        let mut guard = manager.tabs.lock();
        let Some(record) = guard.get_mut(tab_id) else {
            return;
        };
        if !should_apply_tab_update(record.live, &record.label, expected_label) {
            return;
        }
        let outcome = {
            let Some(pending) = record.pending_pick.as_ref() else {
                return;
            };
            if pending.expected_label != expected_label {
                return;
            }
            parse_pick_sentinel_url(url, &pending.nonce, &record.url, now_ms())
        };
        match outcome {
            Ok(PickSentinelOutcome::Picked(payload)) => record
                .pending_pick
                .take()
                .map(|pending| (pending.sender, Some(payload))),
            Ok(PickSentinelOutcome::Cancelled) => record
                .pending_pick
                .take()
                .map(|pending| (pending.sender, None)),
            Err(PickSentinelError::MalformedAuthorizedPayload(reason)) => {
                warn!(tab_id, reason = %reason, "malformed authorized element picker payload; cancelling pick");
                record
                    .pending_pick
                    .take()
                    .map(|pending| (pending.sender, None))
            }
            Err(PickSentinelError::Ignored(reason)) => {
                debug!(tab_id, reason = %reason, "ignored invalid element picker sentinel navigation");
                None
            }
        }
    };
    if let Some((sender, result)) = resolution {
        let _ = sender.send(result);
    }
}

fn build_element_picker_script(nonce: &str) -> Result<String, String> {
    let nonce_json = match serde_json::to_string(nonce) {
        Ok(encoded) => encoded,
        Err(err) => return Err(format!("Failed to encode picker nonce: {err}")),
    };
    let sentinel_prefix = format!("https://{}/#", navigation::PREVIEW_PICK_SENTINEL_HOST);
    let sentinel_prefix_json = match serde_json::to_string(&sentinel_prefix) {
        Ok(encoded) => encoded,
        Err(err) => return Err(format!("Failed to encode picker sentinel URL: {err}")),
    };
    Ok(format!(
        r##"(() => {{
  const NONCE = {nonce_json};
  const SENTINEL_PREFIX = {sentinel_prefix_json};
  const STYLE_PROPS = [
    "display",
    "position",
    "color",
    "background-color",
    "font-size",
    "font-family",
    "font-weight",
    "line-height",
    "padding",
    "margin",
    "width",
    "height",
    "border-radius"
  ];
  const MAX_HTML_CHARS = 4000;
  const MAX_ENCODED_FRAGMENT_BYTES = 28000;

  if (typeof window.__kingscodeElementPickerCleanup === "function") {{
    try {{
      window.__kingscodeElementPickerCleanup();
    }} catch (_) {{}}
  }}

  const rootDocEl = document.documentElement;
  if (!rootDocEl) {{
    return;
  }}

  const host = document.createElement("div");
  host.setAttribute("data-kingscode-picker-host", "1");
  host.style.cssText =
    "all:initial!important;position:fixed!important;inset:0!important;width:100vw!important;height:100vh!important;z-index:2147483647!important;pointer-events:none!important;";

  const shadow = host.attachShadow({{ mode: "closed" }});
  const box = document.createElement("div");
  box.style.cssText =
    "position:fixed;box-sizing:border-box;display:none;pointer-events:none;border:2px solid #2563eb;background:rgba(37,99,235,0.14);border-radius:3px;box-shadow:0 0 0 1px rgba(255,255,255,0.75);";

  const label = document.createElement("div");
  label.style.cssText =
    "position:fixed;display:none;pointer-events:none;max-width:360px;padding:3px 7px;border-radius:4px;background:rgba(15,23,42,0.94);color:#f8fafc;font:500 11px/1.35 ui-monospace,SFMono-Regular,Menlo,Monaco,Consolas,monospace;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;box-shadow:0 2px 8px rgba(0,0,0,0.28);";

  shadow.appendChild(box);
  shadow.appendChild(label);
  rootDocEl.appendChild(host);

  const cursorStyle = document.createElement("style");
  cursorStyle.setAttribute("data-kingscode-picker-cursor", "1");
  cursorStyle.textContent = "* {{ cursor: crosshair !important; }}";
  (document.head || rootDocEl).appendChild(cursorStyle);

  let currentTarget = null;
  let rafId = null;
  let cleanedUp = false;
  let sent = false;

  const cssEscape = (value) => {{
    if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {{
      return CSS.escape(value);
    }}
    return String(value).replace(/([^\w-])/g, "\\$1");
  }};

  const isUnique = (selector) => {{
    try {{
      return document.querySelectorAll(selector).length === 1;
    }} catch (_) {{
      return false;
    }}
  }};

  const testIdSelector = (el) => {{
    const raw = el.getAttribute ? el.getAttribute("data-testid") : null;
    if (!raw) return null;
    const trimmed = raw.trim();
    if (!trimmed) return null;
    const attrVal = trimmed.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
    const candidate = '[data-testid="' + attrVal + '"]';
    return isUnique(candidate) ? candidate : null;
  }};

  const idSelector = (el) => {{
    if (!el.id) return null;
    const trimmed = el.id.trim();
    if (!trimmed) return null;
    const candidate = "#" + cssEscape(trimmed);
    return isUnique(candidate) ? candidate : null;
  }};

  const buildSelector = (el) => {{
    if (!el || el.nodeType !== 1) return "";
    const directTestId = testIdSelector(el);
    if (directTestId) return directTestId;
    const directId = idSelector(el);
    if (directId) return directId;

    const parts = [];
    let node = el;
    while (node && node.nodeType === 1) {{
      if (node !== el) {{
        const ancTestId = testIdSelector(node);
        if (ancTestId) {{
          parts.unshift(ancTestId);
          break;
        }}
        const ancId = idSelector(node);
        if (ancId) {{
          parts.unshift(ancId);
          break;
        }}
      }}
      const tag = node.tagName.toLowerCase();
      const parent = node.parentElement;
      if (!parent || tag === "html" || tag === "body") {{
        parts.unshift(tag);
        if (isUnique(parts.join(" > "))) break;
        node = parent;
        continue;
      }}
      let sameTagCount = 0;
      let index = 0;
      const children = parent.children;
      for (let i = 0; i < children.length; i += 1) {{
        const sibling = children[i];
        if (sibling && sibling.tagName === node.tagName) {{
          sameTagCount += 1;
          if (sibling === node) index = sameTagCount;
        }}
      }}
      const segment = sameTagCount > 1 ? tag + ":nth-of-type(" + index + ")" : tag;
      parts.unshift(segment);
      if (isUnique(parts.join(" > "))) break;
      node = parent;
    }}
    return parts.join(" > ").slice(0, 1024);
  }};

  const shortBadgeLabel = (el) => {{
    const tag = el.tagName ? el.tagName.toLowerCase() : "element";
    const testId = el.getAttribute ? el.getAttribute("data-testid") : null;
    if (testId && testId.trim()) {{
      return tag + '[data-testid="' + testId.trim() + '"]';
    }}
    if (el.id && el.id.trim()) {{
      return tag + "#" + el.id.trim();
    }}
    if (typeof el.className === "string" && el.className.trim()) {{
      const classes = el.className
        .trim()
        .split(/\s+/)
        .slice(0, 2)
        .map((c) => "." + c)
        .join("");
      if (classes) return tag + classes;
    }}
    return tag;
  }};

  const elementAt = (x, y) => {{
    const hit = document.elementFromPoint(x, y);
    if (!hit || hit === host || host.contains(hit)) return null;
    return hit;
  }};

  const paintHighlight = () => {{
    rafId = null;
    if (cleanedUp) return;
    if (!currentTarget || !currentTarget.isConnected) {{
      box.style.display = "none";
      label.style.display = "none";
      return;
    }}
    const rect = currentTarget.getBoundingClientRect();
    if (rect.width <= 0 && rect.height <= 0) {{
      box.style.display = "none";
      label.style.display = "none";
      return;
    }}
    box.style.display = "block";
    box.style.left = rect.left + "px";
    box.style.top = rect.top + "px";
    box.style.width = rect.width + "px";
    box.style.height = rect.height + "px";

    label.textContent =
      shortBadgeLabel(currentTarget) +
      " \u00b7 " +
      Math.round(rect.width) +
      "\u00d7" +
      Math.round(rect.height);
    label.style.display = "block";
    const badgeHeight = 24;
    const preferTop = rect.top >= badgeHeight + 8;
    const top = preferTop
      ? Math.max(4, rect.top - badgeHeight - 4)
      : Math.min(window.innerHeight - badgeHeight - 4, rect.bottom + 6);
    const maxLeft = Math.max(4, window.innerWidth - Math.min(360, label.offsetWidth || 160) - 8);
    const left = Math.min(Math.max(4, rect.left), maxLeft);
    label.style.top = top + "px";
    label.style.left = left + "px";
  }};

  const schedulePaint = () => {{
    if (cleanedUp || rafId !== null) return;
    rafId = window.requestAnimationFrame(paintHighlight);
  }};

  const sendSentinel = (payload) => {{
    if (sent) return;
    sent = true;
    let encoded = encodeURIComponent(JSON.stringify(payload));
    while (
      encoded.length > MAX_ENCODED_FRAGMENT_BYTES &&
      payload.element &&
      typeof payload.element.htmlPreview === "string" &&
      payload.element.htmlPreview.length > 0
    ) {{
      const nextLen = Math.floor(payload.element.htmlPreview.length / 2);
      payload.element.htmlPreview = payload.element.htmlPreview.slice(0, nextLen);
      encoded = encodeURIComponent(JSON.stringify(payload));
    }}
    window.location.assign(SENTINEL_PREFIX + encoded);
  }};

  const extractElement = (el) => {{
    const rect = el.getBoundingClientRect();
    const styles = {{}};
    try {{
      const computed = window.getComputedStyle(el);
      if (computed) {{
        for (const prop of STYLE_PROPS) {{
          const val = computed.getPropertyValue(prop);
          if (val && val.trim()) {{
            styles[prop] = val.trim().slice(0, 256);
          }}
        }}
      }}
    }} catch (_) {{}}
    let htmlPreview = "";
    try {{
      htmlPreview = String(el.outerHTML || "").slice(0, MAX_HTML_CHARS);
    }} catch (_) {{}}
    return {{
      pageUrl: String(window.location.href || ""),
      pageTitle: document.title ? String(document.title) : null,
      tagName: el.tagName ? el.tagName.toLowerCase() : "div",
      selector: buildSelector(el) || null,
      htmlPreview,
      styles,
      rect: {{
        x: Math.round(rect.left * 100) / 100,
        y: Math.round(rect.top * 100) / 100,
        width: Math.round(rect.width * 100) / 100,
        height: Math.round(rect.height * 100) / 100
      }}
    }};
  }};

  const onMove = (event) => {{
    currentTarget = elementAt(event.clientX, event.clientY);
    schedulePaint();
  }};

  const onSuppress = (event) => {{
    event.preventDefault();
    event.stopImmediatePropagation();
  }};

  const onClick = (event) => {{
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.button !== 0) return;
    const picked = elementAt(event.clientX, event.clientY) || currentTarget;
    if (!picked || picked === host) return;
    const payload = {{
      nonce: NONCE,
      action: "pick",
      element: extractElement(picked)
    }};
    cleanup();
    sendSentinel(payload);
  }};

  const onKeyDown = (event) => {{
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopImmediatePropagation();
    cleanup();
    sendSentinel({{ nonce: NONCE, action: "cancel" }});
  }};

  const onViewportChange = () => {{
    schedulePaint();
  }};

  const cleanup = () => {{
    if (cleanedUp) return;
    cleanedUp = true;
    if (rafId !== null) {{
      window.cancelAnimationFrame(rafId);
      rafId = null;
    }}
    window.removeEventListener("pointermove", onMove, true);
    window.removeEventListener("mousemove", onMove, true);
    window.removeEventListener("pointerdown", onSuppress, true);
    window.removeEventListener("mousedown", onSuppress, true);
    window.removeEventListener("pointerup", onSuppress, true);
    window.removeEventListener("mouseup", onSuppress, true);
    window.removeEventListener("contextmenu", onSuppress, true);
    window.removeEventListener("click", onClick, true);
    window.removeEventListener("keydown", onKeyDown, true);
    window.removeEventListener("scroll", onViewportChange, true);
    window.removeEventListener("resize", onViewportChange, true);
    if (host.parentNode) host.parentNode.removeChild(host);
    if (cursorStyle.parentNode) cursorStyle.parentNode.removeChild(cursorStyle);
    if (window.__kingscodeElementPickerCleanup === cleanup) {{
      delete window.__kingscodeElementPickerCleanup;
    }}
  }};

  window.__kingscodeElementPickerCleanup = cleanup;
  window.addEventListener("pointermove", onMove, true);
  window.addEventListener("mousemove", onMove, true);
  window.addEventListener("pointerdown", onSuppress, true);
  window.addEventListener("mousedown", onSuppress, true);
  window.addEventListener("pointerup", onSuppress, true);
  window.addEventListener("mouseup", onSuppress, true);
  window.addEventListener("contextmenu", onSuppress, true);
  window.addEventListener("click", onClick, true);
  window.addEventListener("keydown", onKeyDown, true);
  window.addEventListener("scroll", onViewportChange, true);
  window.addEventListener("resize", onViewportChange, true);
}})();"##
    ))
}

/// Starts interactive element picking in the preview child webview and awaits either a picked
/// element or cancellation (`Ok(None)`). Only one pending pick per tab is active at a time.
#[tauri::command]
pub async fn preview_pick_element(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<Option<PreviewPickedElementPayload>, String> {
    let (label, webview) = match lookup_webview(&app, &manager, &tab_id) {
        Ok(found) => found,
        Err(err) => return Err(err),
    };

    let nonce = match generate_pick_nonce() {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let script = match build_element_picker_script(&nonce) {
        Ok(value) => value,
        Err(err) => return Err(err),
    };

    let (sender, receiver) = oneshot::channel();
    {
        let mut guard = manager.tabs.lock();
        let Some(record) = guard.get_mut(&tab_id) else {
            return Err(format!("Unknown preview tab: {tab_id}"));
        };
        if record.load_failed.is_some() || record.url.is_empty() || record.url == "about:blank" {
            cancel_pending_pick(record);
            return Ok(None);
        }
        cancel_pending_pick(record);
        record.pending_pick = Some(PendingElementPick {
            nonce: nonce.clone(),
            expected_label: label.clone(),
            sender,
        });
    }

    if let Err(err) = webview.eval(&script) {
        let mut guard = manager.tabs.lock();
        if let Some(record) = guard.get_mut(&tab_id)
            && let Some(ref pending) = record.pending_pick
            && constant_time_eq(&pending.nonce, &nonce)
        {
            record.pending_pick = None;
        }
        return Err(format!("Failed to inject element picker script: {err}"));
    }

    match receiver.await {
        Ok(picked) => Ok(picked),
        Err(_) => Ok(None),
    }
}

/// Cancels any active element picker session on a preview tab and removes its in-page overlay.
#[tauri::command]
pub fn preview_cancel_pick_element(
    app: tauri::AppHandle,
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
) -> Result<(), String> {
    let label_opt = {
        let mut guard = manager.tabs.lock();
        match guard.get_mut(&tab_id) {
            Some(record) => {
                cancel_pending_pick(record);
                if record.live {
                    Some(record.label.clone())
                } else {
                    None
                }
            }
            None => None,
        }
    };
    if let Some(label) = label_opt
        && let Some(webview) = app.get_webview(&label)
    {
        let _ = webview.eval(PICKER_CLEANUP_SCRIPT);
    }
    Ok(())
}

/// Records whether the current environment scope allows direct annotation send for a preview tab.
#[tauri::command]
pub fn preview_set_annotation_send_enabled(
    manager: tauri::State<'_, PreviewManager>,
    tab_id: String,
    enabled: bool,
) -> Result<(), String> {
    if let Some(record) = manager.tabs.lock().get_mut(&tab_id) {
        record.annotation_send_enabled = enabled;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, Ordering};

    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, NSObject};
    use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, sel};
    use objc2_foundation::{
        NSDate, NSDictionary, NSKeyValueChangeKey, NSKeyValueObservingOptions, NSNumber,
        NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSSet, NSString, NSURL, NSUUID,
        ns_string,
    };

    use super::{apply_native_nav_snapshot, data_store_id_for_profile};

    #[link(name = "WebKit", kind = "framework")]
    unsafe extern "C" {
        static WKWebsiteDataTypeCookies: &'static NSString;
        static WKWebsiteDataTypeDiskCache: &'static NSString;
        static WKWebsiteDataTypeMemoryCache: &'static NSString;
        static WKWebsiteDataTypeFetchCache: &'static NSString;
        static WKWebsiteDataTypeLocalStorage: &'static NSString;
        static WKWebsiteDataTypeSessionStorage: &'static NSString;
        static WKWebsiteDataTypeIndexedDBDatabases: &'static NSString;
    }

    pub struct NativeNavSnapshot {
        pub url: Option<String>,
        pub title: Option<String>,
        pub loading: bool,
        pub can_go_back: bool,
        pub can_go_forward: bool,
    }

    pub fn read_nav_snapshot(wk_ptr: *mut c_void) -> NativeNavSnapshot {
        let Some(wk) = (unsafe { (wk_ptr as *const AnyObject).as_ref() }) else {
            return NativeNavSnapshot {
                url: None,
                title: None,
                loading: false,
                can_go_back: false,
                can_go_forward: false,
            };
        };
        unsafe {
            let url_obj: Option<Retained<NSURL>> = msg_send![wk, URL];
            let url = url_obj
                .and_then(|u| u.absoluteString())
                .map(|s| s.to_string());
            let title_obj: Option<Retained<NSString>> = msg_send![wk, title];
            let title = title_obj.map(|s| s.to_string());
            let loading: bool = msg_send![wk, isLoading];
            let can_go_back: bool = msg_send![wk, canGoBack];
            let can_go_forward: bool = msg_send![wk, canGoForward];
            NativeNavSnapshot {
                url,
                title,
                loading,
                can_go_back,
                can_go_forward,
            }
        }
    }

    pub fn go_back(wk_ptr: *mut c_void) {
        if let Some(wk) = unsafe { (wk_ptr as *const AnyObject).as_ref() } {
            let _: *mut AnyObject = unsafe { msg_send![wk, goBack] };
        }
    }

    pub fn go_forward(wk_ptr: *mut c_void) {
        if let Some(wk) = unsafe { (wk_ptr as *const AnyObject).as_ref() } {
            let _: *mut AnyObject = unsafe { msg_send![wk, goForward] };
        }
    }

    pub fn stop_loading(wk_ptr: *mut c_void) {
        if let Some(wk) = unsafe { (wk_ptr as *const AnyObject).as_ref() } {
            let (): () = unsafe { msg_send![wk, stopLoading] };
        }
    }

    pub fn reload_from_origin(wk_ptr: *mut c_void) {
        if let Some(wk) = unsafe { (wk_ptr as *const AnyObject).as_ref() } {
            let _: *mut AnyObject = unsafe { msg_send![wk, reloadFromOrigin] };
        }
    }

    pub fn enable_devtools(wk_ptr: *mut c_void) {
        let Some(wk) = (unsafe { (wk_ptr as *const AnyObject).as_ref() }) else {
            return;
        };
        unsafe {
            let config: Option<Retained<AnyObject>> = msg_send![wk, configuration];
            if let Some(config) = config {
                let prefs: Option<Retained<AnyObject>> = msg_send![&*config, preferences];
                if let Some(prefs) = prefs {
                    let enabled = NSNumber::new_bool(true);
                    let (): () = msg_send![
                        &*prefs,
                        setValue: &*enabled,
                        forKey: ns_string!("developerExtrasEnabled")
                    ];
                }
            }
            let supports_inspectable: bool =
                msg_send![wk, respondsToSelector: sel!(setInspectable:)];
            if supports_inspectable {
                let (): () = msg_send![wk, setInspectable: true];
            }
        }
    }

    pub fn set_appearance(wk_ptr: *mut c_void, color_scheme: &str) {
        let Some(wk) = (unsafe { (wk_ptr as *const AnyObject).as_ref() }) else {
            return;
        };
        let Some(appearance_cls) = AnyClass::get(c"NSAppearance") else {
            return;
        };
        unsafe {
            match color_scheme {
                "light" => {
                    let name = NSString::from_str("NSAppearanceNameAqua");
                    let appearance: Option<Retained<AnyObject>> =
                        msg_send![appearance_cls, appearanceNamed: &*name];
                    let ptr = match appearance {
                        Some(ref obj) => Retained::as_ptr(obj),
                        None => std::ptr::null(),
                    };
                    let (): () = msg_send![wk, setAppearance: ptr];
                }
                "dark" => {
                    let name = NSString::from_str("NSAppearanceNameDarkAqua");
                    let appearance: Option<Retained<AnyObject>> =
                        msg_send![appearance_cls, appearanceNamed: &*name];
                    let ptr = match appearance {
                        Some(ref obj) => Retained::as_ptr(obj),
                        None => std::ptr::null(),
                    };
                    let (): () = msg_send![wk, setAppearance: ptr];
                }
                _ => {
                    let null_appearance: *const AnyObject = std::ptr::null();
                    let (): () = msg_send![wk, setAppearance: null_appearance];
                }
            }
        }
    }

    fn build_data_types_set(kind: &str, include_storage: bool) -> Retained<NSSet<NSString>> {
        let types: Vec<&'static NSString> = unsafe {
            match kind {
                "cookies" => vec![WKWebsiteDataTypeCookies],
                "cache" => vec![
                    WKWebsiteDataTypeDiskCache,
                    WKWebsiteDataTypeMemoryCache,
                    WKWebsiteDataTypeFetchCache,
                ],
                _ if include_storage => vec![
                    WKWebsiteDataTypeCookies,
                    WKWebsiteDataTypeDiskCache,
                    WKWebsiteDataTypeMemoryCache,
                    WKWebsiteDataTypeFetchCache,
                    WKWebsiteDataTypeLocalStorage,
                    WKWebsiteDataTypeSessionStorage,
                    WKWebsiteDataTypeIndexedDBDatabases,
                ],
                _ => vec![
                    WKWebsiteDataTypeCookies,
                    WKWebsiteDataTypeDiskCache,
                    WKWebsiteDataTypeMemoryCache,
                    WKWebsiteDataTypeFetchCache,
                ],
            }
        };
        NSSet::from_slice(&types)
    }

    unsafe fn remove_data_from_store(store: &AnyObject, kind: &str, include_storage: bool) {
        let data_types = build_data_types_set(kind, include_storage);
        let since_epoch = NSDate::dateWithTimeIntervalSince1970(0.0);
        let completion = block2::RcBlock::new(|| {});
        let (): () = unsafe {
            msg_send![
                store,
                removeDataOfTypes: &*data_types,
                modifiedSince: &*since_epoch,
                completionHandler: &*completion
            ]
        };
    }

    pub fn clear_webview_data(wk_ptr: *mut c_void, kind: &str, is_isolated_store: bool) {
        let Some(wk) = (unsafe { (wk_ptr as *const AnyObject).as_ref() }) else {
            return;
        };
        unsafe {
            let config: Option<Retained<AnyObject>> = msg_send![wk, configuration];
            let Some(config) = config else {
                return;
            };
            let store: Option<Retained<AnyObject>> = msg_send![&*config, websiteDataStore];
            let Some(store) = store else {
                return;
            };
            remove_data_from_store(&store, kind, is_isolated_store);
        }
    }

    pub fn clear_profile_stores(store_ids: &[[u8; 16]], kind: &str) {
        let Some(store_cls) = AnyClass::get(c"WKWebsiteDataStore") else {
            return;
        };
        unsafe {
            let supports_custom_stores: bool =
                msg_send![store_cls, respondsToSelector: sel!(dataStoreForIdentifier:)];
            if supports_custom_stores {
                for id_bytes in store_ids {
                    let uuid = NSUUID::from_bytes(*id_bytes);
                    let store: Option<Retained<AnyObject>> =
                        msg_send![store_cls, dataStoreForIdentifier: &*uuid];
                    if let Some(store) = store {
                        remove_data_from_store(&store, kind, true);
                    }
                }
            } else {
                // On macOS 13.x without custom dataStoreForIdentifier, preview webviews share the
                // default WKWebsiteDataStore with the main webview. Never wipe localStorage or
                // IndexedDB there; clear only cookies / HTTP caches so main app settings stay intact.
                let store: Option<Retained<AnyObject>> = msg_send![store_cls, defaultDataStore];
                if let Some(store) = store {
                    remove_data_from_store(&store, kind, false);
                }
            }
        }
        let _ = data_store_id_for_profile;
    }

    struct PreviewKvoObserverIvars {
        webview: Retained<AnyObject>,
        app: tauri::AppHandle,
        tab_id: String,
        label: String,
        detached: AtomicBool,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[ivars = PreviewKvoObserverIvars]
        struct PreviewKvoObserver;

        impl PreviewKvoObserver {
            #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
            fn observe_value_for_key_path(
                &self,
                key_path: Option<&NSString>,
                of_object: Option<&AnyObject>,
                _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
                _context: *mut c_void,
            ) {
                if self.ivars().detached.load(Ordering::SeqCst) {
                    return;
                }
                let Some(key_path) = key_path else {
                    return;
                };
                let Some(object) = of_object else {
                    return;
                };
                let relevant = key_path.isEqualToString(ns_string!("URL"))
                    || key_path.isEqualToString(ns_string!("loading"))
                    || key_path.isEqualToString(ns_string!("canGoBack"))
                    || key_path.isEqualToString(ns_string!("canGoForward"));
                if !relevant {
                    return;
                }
                let ptr = (object as *const AnyObject) as *mut c_void;
                let snapshot = read_nav_snapshot(ptr);
                apply_native_nav_snapshot(
                    &self.ivars().app,
                    &self.ivars().tab_id,
                    &self.ivars().label,
                    snapshot,
                );
            }
        }

        unsafe impl NSObjectProtocol for PreviewKvoObserver {}
    );

    const OBSERVED_KEYS: [&str; 4] = ["URL", "loading", "canGoBack", "canGoForward"];

    impl PreviewKvoObserver {
        fn detach(&self) {
            if self.ivars().detached.swap(true, Ordering::SeqCst) {
                return;
            }
            for key in OBSERVED_KEYS {
                let ns_key = NSString::from_str(key);
                unsafe {
                    let (): () = msg_send![
                        &*self.ivars().webview,
                        removeObserver: self,
                        forKeyPath: &*ns_key
                    ];
                }
            }
        }
    }

    impl Drop for PreviewKvoObserver {
        fn drop(&mut self) {
            self.detach();
        }
    }

    /// Wraps a macOS KVO observer so `PreviewManager` can retain it and detach it on the main thread.
    pub struct SendableKvoObserver(Retained<PreviewKvoObserver>);

    // SAFETY: All Objective-C KVO registration and removal happens via `run_on_main_thread` / `with_webview`.
    unsafe impl Send for SendableKvoObserver {}
    unsafe impl Sync for SendableKvoObserver {}

    impl SendableKvoObserver {
        pub fn detach_on_main_thread(&self) {
            self.0.detach();
        }
    }

    pub fn attach_kvo_observer(
        wk_ptr: *mut c_void,
        app: tauri::AppHandle,
        tab_id: String,
        label: String,
    ) -> Option<SendableKvoObserver> {
        let raw_obj = wk_ptr as *mut AnyObject;
        if raw_obj.is_null() {
            return None;
        }
        let Some(retained_wk) = (unsafe { Retained::retain(raw_obj) }) else {
            return None;
        };
        let observer = PreviewKvoObserver::alloc().set_ivars(PreviewKvoObserverIvars {
            webview: retained_wk,
            app,
            tab_id,
            label,
            detached: AtomicBool::new(false),
        });
        let observer: Retained<PreviewKvoObserver> = unsafe { msg_send![super(observer), init] };
        let options = NSKeyValueObservingOptions::New;
        for key in OBSERVED_KEYS {
            let ns_key = NSString::from_str(key);
            unsafe {
                let (): () = msg_send![
                    &*observer.ivars().webview,
                    addObserver: &*observer,
                    forKeyPath: &*ns_key,
                    options: options,
                    context: null_mut::<c_void>()
                ];
            }
        }
        let _ = <NSObject as NSObjectNSKeyValueObserverRegistration>::removeObserver_forKeyPath;
        Some(SendableKvoObserver(observer))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use url::Url;

    use super::{
        MAX_PICK_HTML_BYTES, MAX_PICK_SENTINEL_FRAGMENT_BYTES, PickSentinelError,
        PickSentinelOutcome, PreviewLiveness, PreviewPickedElementRect,
        build_element_picker_script, clamp_zoom_factor, data_store_id_for_profile,
        decode_percent_encoded_utf8, format_allowlisted_styles, generate_pick_nonce,
        next_preview_eviction_delay, normalize_color_scheme, parse_pick_sentinel_url,
        sanitize_favicon_data_url, select_preview_evictions, should_apply_tab_update,
        truncate_utf8_bytes, webview_label_for_tab,
    };

    const TTL: Duration = Duration::from_secs(5 * 60);

    fn tab(
        tab_id: &str,
        live: bool,
        visible: bool,
        hidden_for_secs: u64,
        now: Instant,
    ) -> PreviewLiveness<'_> {
        let hidden_since = match now.checked_sub(Duration::from_secs(hidden_for_secs)) {
            Some(at) => at,
            None => panic!("clock too early for the test"),
        };
        PreviewLiveness {
            tab_id,
            live,
            visible,
            hidden_since,
        }
    }

    #[test]
    fn hidden_tabs_idle_past_the_ttl_lose_their_webviews() {
        let now = Instant::now() + Duration::from_secs(3600);
        let tabs = [
            tab("old-hidden", true, false, 301, now),
            tab("recent-hidden", true, false, 10, now),
            tab("visible-long", true, true, 3000, now),
            tab("already-evicted", false, false, 3000, now),
        ];
        assert_eq!(
            select_preview_evictions(&tabs, now, TTL, 3),
            vec!["old-hidden".to_string()]
        );
    }

    #[test]
    fn hidden_tabs_beyond_the_live_cap_go_least_recently_shown_first() {
        let now = Instant::now() + Duration::from_secs(3600);
        let tabs = [
            tab("visible-a", true, true, 0, now),
            tab("visible-b", true, true, 0, now),
            tab("hidden-new", true, false, 5, now),
            tab("hidden-old", true, false, 60, now),
            tab("hidden-mid", true, false, 30, now),
        ];
        // Five live, cap three: the two least recently shown hidden tabs go.
        assert_eq!(
            select_preview_evictions(&tabs, now, TTL, 3),
            vec!["hidden-old".to_string(), "hidden-mid".to_string()]
        );
    }

    #[test]
    fn visible_tabs_are_never_evicted_even_over_the_cap() {
        let now = Instant::now() + Duration::from_secs(3600);
        let tabs = [
            tab("v1", true, true, 0, now),
            tab("v2", true, true, 0, now),
            tab("v3", true, true, 0, now),
            tab("v4", true, true, 0, now),
            tab("h1", true, false, 1, now),
        ];
        assert_eq!(
            select_preview_evictions(&tabs, now, TTL, 3),
            vec!["h1".to_string()]
        );
        let only_visible = [tab("v1", true, true, 0, now), tab("v2", true, true, 0, now)];
        assert!(select_preview_evictions(&only_visible, now, TTL, 1).is_empty());
    }

    #[test]
    fn webview_label_sanitizes_and_disambiguates_runtime_tab_ids() {
        let a = webview_label_for_tab(r#"["kingscode-local","thread-1","epoch","tab-1"]"#);
        let b = webview_label_for_tab(r#"["kingscode-local","thread-1","epoch","tab-2"]"#);
        assert!(a.starts_with("preview-"));
        assert!(b.starts_with("preview-"));
        assert_ne!(a, b);
        assert!(
            a.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        );
        assert!(a.len() <= 50);

        let empty = webview_label_for_tab("!!!");
        assert!(empty.starts_with("preview-"));
        assert!(
            empty
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        );
    }

    #[test]
    fn profile_data_store_id_isolates_profiles_and_skips_incognito() {
        assert!(data_store_id_for_profile("incognito").is_none());
        let default_a = data_store_id_for_profile("default");
        let default_b = data_store_id_for_profile("  ");
        let work = data_store_id_for_profile("profile-work");
        assert!(default_a.is_some());
        assert_eq!(default_a, default_b);
        assert_ne!(default_a, work);
    }

    #[test]
    fn zoom_and_color_scheme_helpers_handle_invalid_values() {
        assert_eq!(clamp_zoom_factor(f64::NAN), 1.0);
        assert_eq!(clamp_zoom_factor(f64::INFINITY), 1.0);
        assert_eq!(clamp_zoom_factor(0.1), 0.25);
        assert_eq!(clamp_zoom_factor(10.0), 5.0);
        assert_eq!(clamp_zoom_factor(1.25), 1.25);

        assert_eq!(normalize_color_scheme(Some("dark")), "dark");
        assert_eq!(normalize_color_scheme(Some("light")), "light");
        assert_eq!(normalize_color_scheme(Some("other")), "system");
        assert_eq!(normalize_color_scheme(None), "system");
    }

    #[test]
    fn favicon_sanitizer_accepts_bounded_data_images_only() {
        assert_eq!(
            sanitize_favicon_data_url("data:image/png;base64,abc"),
            Some("data:image/png;base64,abc".to_string())
        );
        assert!(sanitize_favicon_data_url("https://example.com/favicon.ico").is_none());
        assert!(sanitize_favicon_data_url("javascript:alert(1)").is_none());
        assert!(sanitize_favicon_data_url("").is_none());
        let huge = format!("data:image/png;base64,{}", "a".repeat(9_000));
        assert!(sanitize_favicon_data_url(&huge).is_none());
    }

    #[test]
    fn next_eviction_delay_returns_none_without_live_hidden_tabs_and_shortest_ttl_otherwise() {
        let now = Instant::now() + Duration::from_secs(3600);
        assert_eq!(next_preview_eviction_delay(&[], now, TTL), None);

        let visible_and_evicted = [
            tab("visible", true, true, 250, now),
            tab("evicted", false, false, 290, now),
        ];
        assert_eq!(
            next_preview_eviction_delay(&visible_and_evicted, now, TTL),
            None
        );

        let mixed = [
            tab("visible", true, true, 299, now),
            tab("hidden-newer", true, false, 50, now),
            tab("hidden-older", true, false, 240, now),
            tab("evicted", false, false, 299, now),
        ];
        assert_eq!(
            next_preview_eviction_delay(&mixed, now, TTL),
            Some(Duration::from_secs(60))
        );

        let overdue = [tab("hidden-overdue", true, false, 400, now)];
        assert_eq!(
            next_preview_eviction_delay(&overdue, now, TTL),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn should_apply_tab_update_rejects_evicted_and_stale_generation_callbacks() {
        assert!(should_apply_tab_update(
            true,
            "preview-tab-r2",
            "preview-tab-r2"
        ));
        assert!(!should_apply_tab_update(
            false,
            "preview-tab-r2",
            "preview-tab-r2"
        ));
        assert!(!should_apply_tab_update(
            true,
            "preview-tab-r2",
            "preview-tab-r1"
        ));
        assert!(!should_apply_tab_update(
            false,
            "preview-tab-r2",
            "preview-tab-r1"
        ));
    }

    fn percent_encode_for_test(input: &str) -> String {
        use std::fmt::Write as _;
        let mut out = String::with_capacity(input.len() * 3);
        for byte in input.as_bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                out.push(char::from(*byte));
            } else {
                let _ = write!(out, "%{byte:02X}");
            }
        }
        out
    }

    fn sentinel_url_with_json(json: &str) -> Url {
        let encoded = percent_encode_for_test(json);
        let raw = format!("https://kingscode-pick.invalid/#{encoded}");
        match Url::parse(&raw) {
            Ok(url) => url,
            Err(err) => panic!("failed to parse sentinel test url: {err}"),
        }
    }

    #[test]
    fn pick_sentinel_parses_valid_element_and_filters_styles_to_allowlist() {
        let nonce = "0123456789abcdef0123456789abcdef";
        let payload = serde_json::json!({
            "nonce": nonce,
            "action": "pick",
            "element": {
                "pageUrl": "http://localhost:5173/dashboard",
                "pageTitle": "Dashboard\nTitle",
                "tagName": "BUTTON",
                "selector": "[data-testid=\"save-btn\"]",
                "htmlPreview": "<button data-testid=\"save-btn\">Save</button>",
                "styles": {
                    "color": "rgb(255, 255, 255)",
                    "background-color": "rgb(37, 99, 235)",
                    "font-size": "14px",
                    "display": "inline-flex",
                    "evil-custom-prop": "url(javascript:alert(1))",
                    "content": "\"injected\""
                },
                "rect": {
                    "x": 12.5,
                    "y": 40.0,
                    "width": 96.0,
                    "height": -4.0
                }
            }
        });
        let url = sentinel_url_with_json(&payload.to_string());
        let outcome =
            parse_pick_sentinel_url(&url, nonce, "http://localhost:5173/", 1_700_000_000_000);
        match outcome {
            Ok(PickSentinelOutcome::Picked(picked)) => {
                assert_eq!(picked.page_url, "http://localhost:5173/dashboard");
                assert_eq!(picked.page_title.as_deref(), Some("DashboardTitle"));
                assert_eq!(picked.tag_name, "button");
                assert_eq!(
                    picked.selector.as_deref(),
                    Some("[data-testid=\"save-btn\"]")
                );
                assert_eq!(
                    picked.html_preview,
                    "<button data-testid=\"save-btn\">Save</button>"
                );
                assert_eq!(
                    picked.styles,
                    "display: inline-flex;\ncolor: rgb(255, 255, 255);\nbackground-color: rgb(37, 99, 235);\nfont-size: 14px;"
                );
                assert_eq!(
                    picked.rect,
                    PreviewPickedElementRect {
                        x: 12.5,
                        y: 40.0,
                        width: 96.0,
                        height: 0.0,
                    }
                );
                assert_eq!(picked.picked_at_ms, 1_700_000_000_000);
            }
            other => panic!("expected Picked outcome, got {other:?}"),
        }
    }

    #[test]
    fn pick_sentinel_parses_cancel_with_matching_nonce() {
        let nonce = "abcdef0123456789abcdef0123456789";
        let payload = serde_json::json!({
            "nonce": nonce,
            "action": "cancel"
        });
        let url = sentinel_url_with_json(&payload.to_string());
        assert_eq!(
            parse_pick_sentinel_url(&url, nonce, "http://localhost:5173/", 123),
            Ok(PickSentinelOutcome::Cancelled)
        );
    }

    #[test]
    fn pick_sentinel_ignores_mismatched_nonce_and_forged_urls() {
        let expected = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let wrong_pick = serde_json::json!({
            "nonce": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "action": "pick",
            "element": {
                "pageUrl": "http://localhost:5173/",
                "tagName": "div"
            }
        });
        let url = sentinel_url_with_json(&wrong_pick.to_string());
        assert!(matches!(
            parse_pick_sentinel_url(&url, expected, "http://localhost:5173/", 1),
            Err(PickSentinelError::Ignored(_))
        ));

        let wrong_cancel = serde_json::json!({
            "nonce": "wrong",
            "action": "cancel"
        });
        let cancel_url = sentinel_url_with_json(&wrong_cancel.to_string());
        assert!(matches!(
            parse_pick_sentinel_url(&cancel_url, expected, "http://localhost:5173/", 1),
            Err(PickSentinelError::Ignored(_))
        ));

        let non_sentinel = match Url::parse("https://example.com/#%7B%7D") {
            Ok(parsed) => parsed,
            Err(err) => panic!("failed to parse test URL: {err}"),
        };
        assert!(matches!(
            parse_pick_sentinel_url(&non_sentinel, expected, "http://localhost:5173/", 1),
            Err(PickSentinelError::Ignored(_))
        ));
    }

    #[test]
    fn pick_sentinel_enforces_size_caps_and_utf8_safe_html_truncation() {
        let nonce = "11111111111111111111111111111111";
        let huge_fragment = "a".repeat(MAX_PICK_SENTINEL_FRAGMENT_BYTES + 1);
        let huge_url = match Url::parse(&format!("https://kingscode-pick.invalid/#{huge_fragment}"))
        {
            Ok(parsed) => parsed,
            Err(err) => panic!("failed to parse oversized URL: {err}"),
        };
        assert!(matches!(
            parse_pick_sentinel_url(&huge_url, nonce, "http://localhost:5173/", 1),
            Err(PickSentinelError::Ignored(_))
        ));

        // Multi-byte UTF-8 HTML snippet gets truncated safely within MAX_PICK_HTML_BYTES.
        let emoji_html = "🎉".repeat(1_200);
        let truncated = truncate_utf8_bytes(&emoji_html, MAX_PICK_HTML_BYTES, true);
        assert!(truncated.len() <= MAX_PICK_HTML_BYTES);
        assert!(truncated.ends_with('…'));

        let payload = serde_json::json!({
            "nonce": nonce,
            "action": "pick",
            "element": {
                "pageUrl": "javascript:alert(1)",
                "tagName": "section",
                "htmlPreview": "x".repeat(5_000),
                "styles": {}
            }
        });
        let url = sentinel_url_with_json(&payload.to_string());
        match parse_pick_sentinel_url(&url, nonce, "http://localhost:3000/app", 42) {
            Ok(PickSentinelOutcome::Picked(picked)) => {
                // Disallowed pageUrl falls back to the trusted tab URL.
                assert_eq!(picked.page_url, "http://localhost:3000/app");
                assert!(picked.html_preview.len() <= MAX_PICK_HTML_BYTES);
                assert!(picked.html_preview.ends_with('…'));
            }
            other => panic!("expected Picked outcome with fallback URL, got {other:?}"),
        }
    }

    #[test]
    fn pick_sentinel_rejects_malformed_authorized_element_payloads() {
        let nonce = "22222222222222222222222222222222";
        let bad_tag = serde_json::json!({
            "nonce": nonce,
            "action": "pick",
            "element": {
                "pageUrl": "http://localhost:5173/",
                "tagName": "<script>"
            }
        });
        assert!(matches!(
            parse_pick_sentinel_url(
                &sentinel_url_with_json(&bad_tag.to_string()),
                nonce,
                "http://localhost:5173/",
                1
            ),
            Err(PickSentinelError::MalformedAuthorizedPayload(_))
        ));

        let no_valid_url = serde_json::json!({
            "nonce": nonce,
            "action": "pick",
            "element": {
                "pageUrl": "file:///etc/passwd",
                "tagName": "div"
            }
        });
        assert!(matches!(
            parse_pick_sentinel_url(
                &sentinel_url_with_json(&no_valid_url.to_string()),
                nonce,
                "about:blank",
                1
            ),
            Err(PickSentinelError::MalformedAuthorizedPayload(_))
        ));
    }

    #[test]
    fn percent_decoder_and_nonce_helpers_validate_inputs() {
        assert_eq!(
            decode_percent_encoded_utf8("%7B%22a%22%3A%22%E2%9C%93%22%7D", 1024),
            Ok(r#"{"a":"✓"}"#.to_string())
        );
        assert!(decode_percent_encoded_utf8("%ZZ", 64).is_err());
        assert!(decode_percent_encoded_utf8("%2", 64).is_err());
        assert!(decode_percent_encoded_utf8("abcdef", 4).is_err());

        let mut styles = HashMap::new();
        styles.insert("padding".to_string(), "8px\r\n12px".to_string());
        styles.insert("unknown".to_string(), "nope".to_string());
        assert_eq!(format_allowlisted_styles(&styles), "padding: 8px12px;");

        let nonce_a = match generate_pick_nonce() {
            Ok(val) => val,
            Err(err) => panic!("failed to generate nonce_a: {err}"),
        };
        let nonce_b = match generate_pick_nonce() {
            Ok(val) => val,
            Err(err) => panic!("failed to generate nonce_b: {err}"),
        };
        assert_eq!(nonce_a.len(), 32);
        assert!(nonce_a.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_ne!(nonce_a, nonce_b);

        let script = match build_element_picker_script(&nonce_a) {
            Ok(js) => js,
            Err(err) => panic!("failed to build picker script: {err}"),
        };
        assert!(script.contains(&nonce_a));
        assert!(script.contains("https://kingscode-pick.invalid/#"));
    }
}
