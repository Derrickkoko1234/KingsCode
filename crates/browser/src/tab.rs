//! Single daemon-hosted browser tab backed by one flattened CDP target session.
//!
//! Coordinates both live viewer streaming (screencast JPEG frames + mouse/keyboard/wheel relay)
//! and agent automation (`preview_navigate`, `preview_snapshot`, `preview_act`, `preview_evaluate`,
//! `preview_wait_for`, `preview_resize`, `preview_set_appearance`, `preview_dialog`).

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};
use tracing::debug;
use uuid::Uuid;

use crate::ax_tree::build_accessibility_tree;
use crate::cdp::CdpClient;
use crate::locators::{
    PAGE_METADATA_SCRIPT, focus_and_maybe_clear_script, probe_editable_script,
    resolve_point_script, select_option_script, wait_condition_script,
};
use crate::types::{
    ActionEvent, ActiveFileChooser, ActiveJsDialog, AutomationSnapshotResult, BrowserError,
    ConsoleEntry, DEFAULT_VIEWPORT_HEIGHT, DEFAULT_VIEWPORT_WIDTH, LoadErrorInfo, NetworkEntry,
    PreviewNavStatus, PreviewRenderedViewportSize, PreviewRevealRequest, PreviewSessionSnapshot,
    PreviewViewportSetting, RecordedDownload, SnapshotScreenshot, TabControlOwner, TabStreamPacket,
    now_iso_utc,
};
use crate::url_policy::normalize_preview_url;

const MAX_TELEMETRY_ENTRIES: usize = 150;
const STREAM_CHANNEL_CAPACITY: usize = 64;
const DEFAULT_WAIT_TIMEOUT_MS: u64 = 15_000;
const MAX_WAIT_TIMEOUT_MS: u64 = 60_000;
const POLL_INTERVAL: Duration = Duration::from_millis(120);
const MAX_EVALUATE_CHARS: usize = 64_000;

/// Callback invoked whenever a tab's public `PreviewSessionSnapshot` changes.
pub type SnapshotNotifyFn = Arc<dyn Fn(PreviewSessionSnapshot, bool) + Send + Sync>;

struct TabMutableState {
    nav_status: PreviewNavStatus,
    can_go_back: bool,
    can_go_forward: bool,
    viewport_setting: PreviewViewportSetting,
    rendered_viewport: PreviewRenderedViewportSize,
    color_scheme: String,
    zoom_factor: f64,
    reveal: bool,
    reveal_request: Option<PreviewRevealRequest>,
    updated_at: String,
    owner: TabControlOwner,
    human_viewer_id: Option<String>,
    automation_owner: Option<String>,
    generation: u64,
    dialog: Option<ActiveJsDialog>,
    file_chooser: Option<ActiveFileChooser>,
    downloads: Vec<RecordedDownload>,
    pending_downloads: HashMap<String, (String, String)>,
    console_entries: VecDeque<ConsoleEntry>,
    network_entries: VecDeque<NetworkEntry>,
    network_by_request_id: HashMap<String, usize>,
    action_timeline: VecDeque<ActionEvent>,
    screencast_active: bool,
    screencast_max_width: u32,
    screencast_max_height: u32,
}

/// Live CDP-backed tab shared between agents and UI viewers.
pub struct BrowserTab {
    pub tab_id: String,
    pub thread_id: String,
    pub profile_id: String,
    pub opener_tab_id: Option<String>,
    pub target_id: String,
    pub session_id: String,
    pub browser_context_id: Option<String>,
    pub downloads_dir: PathBuf,
    cdp: Arc<CdpClient>,
    state: Mutex<TabMutableState>,
    stream_tx: broadcast::Sender<TabStreamPacket>,
    viewer_count: AtomicUsize,
    pointer_seq: AtomicU64,
    load_notify: Arc<Notify>,
    dom_notify: Arc<Notify>,
    closed: AtomicBool,
    event_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    on_snapshot_change: SnapshotNotifyFn,
}

impl std::fmt::Debug for BrowserTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserTab")
            .field("tab_id", &self.tab_id)
            .field("thread_id", &self.thread_id)
            .field("target_id", &self.target_id)
            .finish_non_exhaustive()
    }
}

/// Parameters for creating a new `BrowserTab` around an attached CDP session.
pub struct NewBrowserTabParams {
    pub tab_id: String,
    pub thread_id: String,
    pub profile_id: String,
    pub opener_tab_id: Option<String>,
    pub target_id: String,
    pub session_id: String,
    pub browser_context_id: Option<String>,
    pub downloads_dir: PathBuf,
    pub viewport: PreviewViewportSetting,
    pub color_scheme: String,
    pub zoom_factor: f64,
    pub reveal: bool,
    pub initial_owner: TabControlOwner,
    pub automation_owner: Option<String>,
    pub cdp: Arc<CdpClient>,
    pub on_snapshot_change: SnapshotNotifyFn,
}

impl BrowserTab {
    /// Initializes CDP domains on an already-attached target session and starts its event loop.
    pub async fn create(params: NewBrowserTabParams) -> Result<Arc<Self>, BrowserError> {
        let initial_size = match &params.viewport {
            PreviewViewportSetting::Fill {} => PreviewRenderedViewportSize {
                width: DEFAULT_VIEWPORT_WIDTH,
                height: DEFAULT_VIEWPORT_HEIGHT,
            },
            PreviewViewportSetting::Freeform { width, height }
            | PreviewViewportSetting::Preset { width, height, .. } => PreviewRenderedViewportSize {
                width: *width,
                height: *height,
            },
        };

        let (stream_tx, _) = broadcast::channel(STREAM_CHANNEL_CAPACITY);
        let tab = Arc::new(Self {
            tab_id: params.tab_id,
            thread_id: params.thread_id,
            profile_id: params.profile_id,
            opener_tab_id: params.opener_tab_id,
            target_id: params.target_id,
            session_id: params.session_id,
            browser_context_id: params.browser_context_id,
            downloads_dir: params.downloads_dir,
            cdp: params.cdp,
            state: Mutex::new(TabMutableState {
                nav_status: PreviewNavStatus::Idle {},
                can_go_back: false,
                can_go_forward: false,
                viewport_setting: params.viewport,
                rendered_viewport: initial_size,
                color_scheme: params.color_scheme,
                zoom_factor: params.zoom_factor,
                reveal: params.reveal,
                reveal_request: None,
                updated_at: now_iso_utc(),
                owner: params.initial_owner,
                human_viewer_id: None,
                automation_owner: params.automation_owner,
                generation: 1,
                dialog: None,
                file_chooser: None,
                downloads: Vec::new(),
                pending_downloads: HashMap::new(),
                console_entries: VecDeque::new(),
                network_entries: VecDeque::new(),
                network_by_request_id: HashMap::new(),
                action_timeline: VecDeque::new(),
                screencast_active: false,
                screencast_max_width: DEFAULT_VIEWPORT_WIDTH,
                screencast_max_height: DEFAULT_VIEWPORT_HEIGHT,
            }),
            stream_tx,
            viewer_count: AtomicUsize::new(0),
            pointer_seq: AtomicU64::new(0),
            load_notify: Arc::new(Notify::new()),
            dom_notify: Arc::new(Notify::new()),
            closed: AtomicBool::new(false),
            event_task: Mutex::new(None),
            on_snapshot_change: params.on_snapshot_change,
        });

        if let Err(err) = tab.enable_cdp_domains().await {
            return Err(err);
        }
        tab.apply_viewport_metrics(initial_size.width, initial_size.height)
            .await;
        let scheme = tab.state.lock().color_scheme.clone();
        let _ = tab.apply_color_scheme_cdp(&scheme).await;
        tab.spawn_event_listener();

        Ok(tab)
    }

    async fn enable_cdp_domains(&self) -> Result<(), BrowserError> {
        let domains = [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Log.enable", json!({})),
            ("Network.enable", json!({})),
            ("DOM.enable", json!({})),
            ("Accessibility.enable", json!({})),
            (
                "Page.setInterceptFileChooserDialog",
                json!({ "enabled": true }),
            ),
        ];
        for (method, params) in domains {
            if let Err(err) = self.cdp.send(Some(&self.session_id), method, params).await {
                if method == "Page.enable" || method == "Runtime.enable" {
                    return Err(BrowserError::Cdp(err.to_string()));
                }
                debug!(tab_id = %self.tab_id, method, error = %err, "optional CDP domain enable failed");
            }
        }
        Ok(())
    }

    fn spawn_event_listener(self: &Arc<Self>) {
        let mut rx = self.cdp.subscribe_events();
        let weak = Arc::downgrade(self);
        let my_session_id = self.session_id.clone();

        let handle = tokio::spawn(async move {
            loop {
                let event = match rx.recv().await {
                    Ok(ev) => ev,
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        debug!(skipped, "tab CDP event listener lagged");
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                if event.session_id.as_deref() != Some(my_session_id.as_str()) {
                    // Also capture browser-level download events matching this session when applicable.
                    if event.method == "Browser.downloadWillBegin"
                        || event.method == "Browser.downloadProgress"
                    {
                        let Some(tab) = weak.upgrade() else {
                            break;
                        };
                        tab.handle_download_event(&event.method, &event.params);
                    }
                    continue;
                }
                let Some(tab) = weak.upgrade() else {
                    break;
                };
                tab.handle_cdp_event(&event.method, &event.params).await;
            }
        });
        *self.event_task.lock() = Some(handle);
    }

    async fn handle_cdp_event(&self, method: &str, params: &Value) {
        match method {
            "Page.frameNavigated" => {
                // Only update top-level frame navigations (no `parentId`).
                let Some(frame) = params.get("frame") else {
                    return;
                };
                if frame.get("parentId").and_then(Value::as_str).is_some() {
                    return;
                }
                let url = match frame.get("url").and_then(Value::as_str) {
                    Some(u) => u.to_string(),
                    None => return,
                };
                self.refresh_navigation_history().await;
                let snapshot = {
                    let mut guard = self.state.lock();
                    let prev_title = match guard.nav_status.title() {
                        Some(t) => t.to_string(),
                        None => String::new(),
                    };
                    guard.nav_status = PreviewNavStatus::Loading {
                        url,
                        title: prev_title,
                    };
                    guard.updated_at = now_iso_utc();
                    self.build_snapshot_locked(&guard)
                };
                (self.on_snapshot_change)(snapshot, false);
            }
            "Page.navigatedWithinDocument" => {
                let Some(url) = params.get("url").and_then(Value::as_str) else {
                    return;
                };
                self.refresh_navigation_history().await;
                let title = self.fetch_title().await;
                let snapshot = {
                    let mut guard = self.state.lock();
                    guard.nav_status = PreviewNavStatus::Success {
                        url: url.to_string(),
                        title,
                    };
                    guard.updated_at = now_iso_utc();
                    self.build_snapshot_locked(&guard)
                };
                (self.on_snapshot_change)(snapshot, false);
            }
            "Page.domContentEventFired" => {
                self.dom_notify.notify_waiters();
            }
            "Page.loadEventFired" => {
                self.refresh_navigation_history().await;
                let (url, title) = self.fetch_url_and_title().await;
                let snapshot = {
                    let mut guard = self.state.lock();
                    let final_url = if !url.is_empty() {
                        url
                    } else {
                        match guard.nav_status.url() {
                            Some(u) => u.to_string(),
                            None => "about:blank".to_string(),
                        }
                    };
                    guard.nav_status = PreviewNavStatus::Success {
                        url: final_url,
                        title,
                    };
                    guard.updated_at = now_iso_utc();
                    self.build_snapshot_locked(&guard)
                };
                self.load_notify.notify_waiters();
                (self.on_snapshot_change)(snapshot, false);
            }
            "Page.screencastFrame" => {
                let Some(data_b64) = params.get("data").and_then(Value::as_str) else {
                    return;
                };
                let ack_id = match params.get("sessionId").and_then(Value::as_i64) {
                    Some(id) => id,
                    None => 0,
                };
                let (width, height) = match params.get("metadata") {
                    Some(meta) => {
                        let w = meta
                            .get("deviceWidth")
                            .and_then(Value::as_f64)
                            .map(|v| v.max(1.0) as u32);
                        let h = meta
                            .get("deviceHeight")
                            .and_then(Value::as_f64)
                            .map(|v| v.max(1.0) as u32);
                        match (w, h) {
                            (Some(w), Some(h)) => (w, h),
                            _ => {
                                let vp = self.state.lock().rendered_viewport;
                                (vp.width, vp.height)
                            }
                        }
                    }
                    None => {
                        let vp = self.state.lock().rendered_viewport;
                        (vp.width, vp.height)
                    }
                };
                match STANDARD.decode(data_b64) {
                    Ok(jpeg) => {
                        if self.stream_tx.receiver_count() > 0 {
                            let _ = self.stream_tx.send(TabStreamPacket::Frame {
                                jpeg,
                                session_id_ack: ack_id,
                                width,
                                height,
                            });
                        } else if ack_id > 0 {
                            let _ = self.ack_screencast_frame(ack_id).await;
                        }
                    }
                    Err(err) => {
                        debug!(error = %err, "failed to decode screencast JPEG frame");
                        if ack_id > 0 {
                            let _ = self.ack_screencast_frame(ack_id).await;
                        }
                    }
                }
            }
            "Page.javascriptDialogOpening" => {
                let dialog_type = match params.get("type").and_then(Value::as_str) {
                    Some(t) => t.to_string(),
                    None => "alert".to_string(),
                };
                let message = match params.get("message").and_then(Value::as_str) {
                    Some(m) => m.to_string(),
                    None => String::new(),
                };
                let default_value = match params.get("defaultPrompt").and_then(Value::as_str) {
                    Some(d) => d.to_string(),
                    None => String::new(),
                };
                let dialog = ActiveJsDialog {
                    dialog_type,
                    message,
                    default_value,
                };
                {
                    let mut guard = self.state.lock();
                    guard.dialog = Some(dialog);
                }
                self.broadcast_control_state();
            }
            "Page.javascriptDialogClosed" => {
                {
                    let mut guard = self.state.lock();
                    guard.dialog = None;
                }
                self.broadcast_control_state();
            }
            "Page.fileChooserOpened" => {
                let mode = match params.get("mode").and_then(Value::as_str) {
                    Some(m) => m,
                    None => "selectSingle",
                };
                let backend_node_id = params.get("backendNodeId").and_then(Value::as_i64);
                let chooser = ActiveFileChooser {
                    id: Uuid::new_v4().to_string(),
                    multiple: mode == "selectMultiple",
                    accept: String::new(),
                    backend_node_id,
                };
                {
                    let mut guard = self.state.lock();
                    guard.file_chooser = Some(chooser.clone());
                }
                let _ = self
                    .stream_tx
                    .send(TabStreamPacket::FileChooserOpened(chooser));
            }
            "Runtime.consoleAPICalled" => {
                let level = match params.get("type").and_then(Value::as_str) {
                    Some(t) => t.to_string(),
                    None => "log".to_string(),
                };
                let text = format_console_args(params.get("args"));
                if !text.is_empty() {
                    let mut guard = self.state.lock();
                    push_bounded(
                        &mut guard.console_entries,
                        ConsoleEntry {
                            level,
                            text,
                            timestamp: now_iso_utc(),
                            source: Some("console".to_string()),
                        },
                    );
                }
            }
            "Runtime.exceptionThrown" => {
                let details = params.get("exceptionDetails");
                let text = details
                    .and_then(|d| {
                        d.get("exception")
                            .and_then(|e| e.get("description"))
                            .and_then(Value::as_str)
                            .or_else(|| d.get("text").and_then(Value::as_str))
                    })
                    .map(String::from);
                if let Some(text) = text {
                    let mut guard = self.state.lock();
                    push_bounded(
                        &mut guard.console_entries,
                        ConsoleEntry {
                            level: "error".to_string(),
                            text,
                            timestamp: now_iso_utc(),
                            source: Some("exception".to_string()),
                        },
                    );
                }
            }
            "Log.entryAdded" => {
                if let Some(entry) = params.get("entry") {
                    let level = match entry.get("level").and_then(Value::as_str) {
                        Some(l) => l.to_string(),
                        None => "info".to_string(),
                    };
                    let text = match entry.get("text").and_then(Value::as_str) {
                        Some(t) => t.to_string(),
                        None => String::new(),
                    };
                    let source = entry
                        .get("source")
                        .and_then(Value::as_str)
                        .map(String::from);
                    if !text.is_empty() {
                        let mut guard = self.state.lock();
                        push_bounded(
                            &mut guard.console_entries,
                            ConsoleEntry {
                                level,
                                text,
                                timestamp: now_iso_utc(),
                                source,
                            },
                        );
                    }
                }
            }
            "Network.requestWillBeSent" => {
                let Some(req_id) = params.get("requestId").and_then(Value::as_str) else {
                    return;
                };
                let Some(req) = params.get("request") else {
                    return;
                };
                let url = match req.get("url").and_then(Value::as_str) {
                    Some(u) => u.to_string(),
                    None => return,
                };
                let method = match req.get("method").and_then(Value::as_str) {
                    Some(m) => m.to_string(),
                    None => "GET".to_string(),
                };
                let mut guard = self.state.lock();
                if guard.network_entries.len() >= MAX_TELEMETRY_ENTRIES {
                    guard.network_entries.pop_front();
                    guard.network_by_request_id.clear();
                }
                let idx = guard.network_entries.len();
                guard.network_entries.push_back(NetworkEntry {
                    url,
                    method,
                    status: None,
                    failed: false,
                    error_text: None,
                    timestamp: now_iso_utc(),
                });
                guard.network_by_request_id.insert(req_id.to_string(), idx);
            }
            "Network.responseReceived" => {
                let Some(req_id) = params.get("requestId").and_then(Value::as_str) else {
                    return;
                };
                let status = params
                    .get("response")
                    .and_then(|r| r.get("status"))
                    .and_then(Value::as_i64);
                let mut guard = self.state.lock();
                if let Some(&idx) = guard.network_by_request_id.get(req_id)
                    && let Some(entry) = guard.network_entries.get_mut(idx)
                {
                    entry.status = status;
                    if let Some(code) = status
                        && code >= 400
                    {
                        entry.failed = true;
                    }
                }
            }
            "Network.loadingFailed" => {
                let Some(req_id) = params.get("requestId").and_then(Value::as_str) else {
                    return;
                };
                let err_text = params
                    .get("errorText")
                    .and_then(Value::as_str)
                    .map(String::from);
                let mut guard = self.state.lock();
                if let Some(&idx) = guard.network_by_request_id.get(req_id)
                    && let Some(entry) = guard.network_entries.get_mut(idx)
                {
                    entry.failed = true;
                    entry.error_text = err_text;
                }
            }
            _ => {}
        }
    }

    fn handle_download_event(&self, method: &str, params: &Value) {
        match method {
            "Browser.downloadWillBegin" => {
                let Some(guid) = params.get("guid").and_then(Value::as_str) else {
                    return;
                };
                let url = match params.get("url").and_then(Value::as_str) {
                    Some(u) => u.to_string(),
                    None => String::new(),
                };
                let file_name = match params.get("suggestedFilename").and_then(Value::as_str) {
                    Some(name) if !name.is_empty() => name.to_string(),
                    _ => format!("download-{guid}"),
                };
                self.state
                    .lock()
                    .pending_downloads
                    .insert(guid.to_string(), (file_name, url));
            }
            "Browser.downloadProgress" => {
                let Some(guid) = params.get("guid").and_then(Value::as_str) else {
                    return;
                };
                let state = match params.get("state").and_then(Value::as_str) {
                    Some(s) => s,
                    None => return,
                };
                if state != "completed" {
                    return;
                }
                let size_bytes = match params.get("receivedBytes").and_then(Value::as_f64) {
                    Some(b) if b >= 0.0 => b as u64,
                    _ => 0,
                };
                let entry = {
                    let mut guard = self.state.lock();
                    let Some((file_name, url)) = guard.pending_downloads.remove(guid) else {
                        return;
                    };
                    let path = self.downloads_dir.join(&file_name);
                    let record = RecordedDownload {
                        id: guid.to_string(),
                        file_name,
                        path: path.to_string_lossy().into_owned(),
                        size_bytes,
                        url,
                        completed_at: now_iso_utc(),
                    };
                    guard.downloads.push(record.clone());
                    record
                };
                let _ = self.stream_tx.send(TabStreamPacket::Download(entry));
            }
            _ => {}
        }
    }

    fn build_snapshot_locked(&self, guard: &TabMutableState) -> PreviewSessionSnapshot {
        PreviewSessionSnapshot {
            thread_id: self.thread_id.clone(),
            tab_id: self.tab_id.clone(),
            nav_status: guard.nav_status.clone(),
            can_go_back: guard.can_go_back,
            can_go_forward: guard.can_go_forward,
            viewport: Some(guard.viewport_setting.clone()),
            color_scheme: Some(guard.color_scheme.clone()),
            zoom_factor: Some(guard.zoom_factor),
            profile_id: Some(self.profile_id.clone()),
            runtime: Some("server".to_string()),
            headless: Some(true),
            automation_owner: guard.automation_owner.clone(),
            reveal: Some(guard.reveal),
            reveal_request: guard.reveal_request.clone(),
            updated_at: guard.updated_at.clone(),
        }
    }

    /// Returns the current public snapshot of this tab.
    pub fn snapshot(&self) -> PreviewSessionSnapshot {
        let guard = self.state.lock();
        self.build_snapshot_locked(&guard)
    }

    /// Returns true when at least one UI viewer is streaming this tab.
    pub fn is_visible(&self) -> bool {
        self.viewer_count.load(Ordering::SeqCst) > 0
    }

    /// Returns the rendered CSS viewport dimensions.
    pub fn rendered_viewport(&self) -> PreviewRenderedViewportSize {
        self.state.lock().rendered_viewport
    }

    /// Returns current viewport setting.
    pub fn viewport_setting(&self) -> PreviewViewportSetting {
        self.state.lock().viewport_setting.clone()
    }

    /// Returns current control state `(owner, human_viewer_id, automation_owner, generation, dialog)`.
    pub fn control_state(
        &self,
    ) -> (
        TabControlOwner,
        Option<String>,
        Option<String>,
        u64,
        Option<ActiveJsDialog>,
    ) {
        let guard = self.state.lock();
        (
            guard.owner,
            guard.human_viewer_id.clone(),
            guard.automation_owner.clone(),
            guard.generation,
            guard.dialog.clone(),
        )
    }

    /// Returns active file chooser, if any.
    pub fn active_file_chooser(&self) -> Option<ActiveFileChooser> {
        self.state.lock().file_chooser.clone()
    }

    /// Returns completed downloads recorded on this tab.
    pub fn downloads(&self) -> Vec<RecordedDownload> {
        self.state.lock().downloads.clone()
    }

    /// Subscribes to live screencast and control stream packets.
    pub fn subscribe_stream(&self) -> broadcast::Receiver<TabStreamPacket> {
        self.stream_tx.subscribe()
    }

    /// Registers a live viewer and starts CDP screencast if not already running.
    pub async fn attach_viewer(&self, max_width: u32, max_height: u32) {
        let prev = self.viewer_count.fetch_add(1, Ordering::SeqCst);
        let should_start = {
            let mut guard = self.state.lock();
            let capped_w = max_width.clamp(320, 2560);
            let capped_h = max_height.clamp(240, 2560);
            if prev == 0
                || capped_w > guard.screencast_max_width
                || capped_h > guard.screencast_max_height
            {
                guard.screencast_max_width = capped_w;
                guard.screencast_max_height = capped_h;
                true
            } else {
                !guard.screencast_active
            }
        };
        if should_start {
            self.start_screencast().await;
        }
    }

    /// Detaches a live viewer, releasing human control if it held it, and stops screencast when
    /// no viewers remain.
    pub async fn detach_viewer(&self, viewer_id: &str) {
        let mut released_human = false;
        {
            let mut guard = self.state.lock();
            if guard.owner == TabControlOwner::Human
                && guard.human_viewer_id.as_deref() == Some(viewer_id)
            {
                guard.owner = TabControlOwner::Unclaimed;
                guard.human_viewer_id = None;
                guard.generation += 1;
                released_human = true;
            }
        }
        if released_human {
            self.broadcast_control_state();
        }
        let prev = self.viewer_count.fetch_sub(1, Ordering::SeqCst);
        if prev <= 1 {
            self.stop_screencast().await;
        }
    }

    async fn start_screencast(&self) {
        let (max_w, max_h) = {
            let mut guard = self.state.lock();
            guard.screencast_active = true;
            (guard.screencast_max_width, guard.screencast_max_height)
        };
        let _ = self
            .cdp
            .send(
                Some(&self.session_id),
                "Page.startScreencast",
                json!({
                    "format": "jpeg",
                    "quality": 80,
                    "maxWidth": max_w,
                    "maxHeight": max_h,
                    "everyNthFrame": 1,
                }),
            )
            .await;
    }

    async fn stop_screencast(&self) {
        {
            let mut guard = self.state.lock();
            if !guard.screencast_active {
                return;
            }
            guard.screencast_active = false;
        }
        let _ = self
            .cdp
            .send(Some(&self.session_id), "Page.stopScreencast", json!({}))
            .await;
    }

    /// Sends CDP `Page.screencastFrameAck` after a viewer acknowledges a frame.
    pub async fn ack_screencast_frame(&self, frame_session_id: i64) -> Result<(), BrowserError> {
        self.cdp
            .send(
                Some(&self.session_id),
                "Page.screencastFrameAck",
                json!({ "sessionId": frame_session_id }),
            )
            .await
            .map(|_| ())
            .map_err(|err| BrowserError::Cdp(err.to_string()))
    }

    /// Captures a single JPEG still immediately (used when a new viewer connects to an idle page
    /// that isn't repainting yet).
    pub async fn capture_jpeg_still(&self) -> Result<Vec<u8>, BrowserError> {
        let res = match self
            .cdp
            .send(
                Some(&self.session_id),
                "Page.captureScreenshot",
                json!({ "format": "jpeg", "quality": 80 }),
            )
            .await
        {
            Ok(v) => v,
            Err(err) => return Err(BrowserError::Cdp(err.to_string())),
        };
        let Some(b64) = res.get("data").and_then(Value::as_str) else {
            return Err(BrowserError::Cdp("missing screenshot data".to_string()));
        };
        match STANDARD.decode(b64) {
            Ok(bytes) => Ok(bytes),
            Err(err) => Err(BrowserError::Cdp(format!(
                "invalid screenshot base64: {err}"
            ))),
        }
    }

    /// Grants human control to `viewer_id`.
    pub fn take_human_control(&self, viewer_id: &str) {
        {
            let mut guard = self.state.lock();
            guard.owner = TabControlOwner::Human;
            guard.human_viewer_id = Some(viewer_id.to_string());
            guard.generation += 1;
        }
        self.broadcast_control_state();
    }

    /// Releases human control held by `viewer_id`.
    pub fn release_human_control(&self, viewer_id: &str) {
        let changed = {
            let mut guard = self.state.lock();
            if guard.owner == TabControlOwner::Human
                && guard.human_viewer_id.as_deref() == Some(viewer_id)
            {
                guard.owner = TabControlOwner::Unclaimed;
                guard.human_viewer_id = None;
                guard.generation += 1;
                true
            } else {
                false
            }
        };
        if changed {
            self.broadcast_control_state();
        }
    }

    /// Checks whether an agent (`caller_id`) may perform mutating actions on this tab, claiming it
    /// if currently unclaimed.
    pub fn claim_for_agent(&self, caller_id: &str) -> Result<(), BrowserError> {
        let changed = {
            let mut guard = self.state.lock();
            match guard.owner {
                TabControlOwner::Human => return Err(BrowserError::ControlConflict),
                TabControlOwner::Agent => {
                    if guard.automation_owner.as_deref() == Some(caller_id)
                        || guard.automation_owner.is_none()
                    {
                        guard.automation_owner = Some(caller_id.to_string());
                        false
                    } else {
                        // Allow the same thread's new session to take over an older session's tab.
                        guard.automation_owner = Some(caller_id.to_string());
                        guard.generation += 1;
                        true
                    }
                }
                TabControlOwner::Unclaimed => {
                    guard.owner = TabControlOwner::Agent;
                    guard.automation_owner = Some(caller_id.to_string());
                    guard.generation += 1;
                    true
                }
            }
        };
        if changed {
            self.broadcast_control_state();
        }
        Ok(())
    }

    /// Marks the tab for reveal in the UI and notifies subscribers.
    pub fn request_reveal(&self, reveal: bool, force: bool) -> PreviewSessionSnapshot {
        let snapshot = {
            let mut guard = self.state.lock();
            guard.reveal = reveal;
            if reveal {
                guard.reveal_request = Some(PreviewRevealRequest {
                    id: Uuid::new_v4().to_string(),
                    force,
                });
            }
            guard.updated_at = now_iso_utc();
            self.build_snapshot_locked(&guard)
        };
        (self.on_snapshot_change)(snapshot.clone(), false);
        snapshot
    }

    fn broadcast_control_state(&self) {
        let (owner, human_viewer_id, generation, dialog) = {
            let guard = self.state.lock();
            (
                guard.owner,
                guard.human_viewer_id.clone(),
                guard.generation,
                guard.dialog.clone(),
            )
        };
        let _ = self.stream_tx.send(TabStreamPacket::Control {
            owner,
            human_viewer_id,
            generation,
            dialog,
        });
    }

    fn emit_agent_pointer(&self, phase: &'static str, x: f64, y: f64) {
        let sequence = self.pointer_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.stream_tx.send(TabStreamPacket::Pointer {
            phase,
            x,
            y,
            sequence,
        });
    }

    fn record_action_start(&self, action: &str) -> String {
        let id = Uuid::new_v4().to_string();
        let mut guard = self.state.lock();
        push_bounded(
            &mut guard.action_timeline,
            ActionEvent {
                id: id.clone(),
                action: action.to_string(),
                status: "running".to_string(),
                started_at: now_iso_utc(),
                completed_at: None,
                error: None,
            },
        );
        id
    }

    fn record_action_finish(&self, id: &str, err: Option<&str>) {
        let mut guard = self.state.lock();
        if let Some(entry) = guard.action_timeline.iter_mut().rev().find(|e| e.id == id) {
            entry.completed_at = Some(now_iso_utc());
            match err {
                None => entry.status = "succeeded".to_string(),
                Some(message) => {
                    entry.status = "failed".to_string();
                    entry.error = Some(message.to_string());
                }
            }
        }
    }

    /// Navigates the tab to `raw_url`, waiting according to `readiness` (`load`, `domContentLoaded`, `none`).
    pub async fn navigate(
        &self,
        raw_url: &str,
        readiness: &str,
        timeout_ms: Option<u64>,
    ) -> Result<PreviewSessionSnapshot, BrowserError> {
        let normalized = match normalize_preview_url(raw_url) {
            Ok(u) => u,
            Err(err) => return Err(BrowserError::InvalidUrl(err.to_string())),
        };
        let action_id = self.record_action_start("navigate");

        let timeout_ms_val = match timeout_ms {
            Some(ms) => ms,
            None => DEFAULT_WAIT_TIMEOUT_MS,
        };
        let timeout = Duration::from_millis(timeout_ms_val.clamp(1_000, MAX_WAIT_TIMEOUT_MS));

        let load_fut = self.load_notify.notified();
        let dom_fut = self.dom_notify.notified();
        tokio::pin!(load_fut);
        tokio::pin!(dom_fut);

        {
            let mut guard = self.state.lock();
            guard.nav_status = PreviewNavStatus::Loading {
                url: normalized.clone(),
                title: String::new(),
            };
            guard.updated_at = now_iso_utc();
            let snap = self.build_snapshot_locked(&guard);
            drop(guard);
            (self.on_snapshot_change)(snap, false);
        }

        let nav_res = match self
            .cdp
            .send_with_timeout(
                Some(&self.session_id),
                "Page.navigate",
                json!({ "url": normalized }),
                timeout,
            )
            .await
        {
            Ok(val) => val,
            Err(err) => {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(BrowserError::Cdp(err.to_string()));
            }
        };

        if let Some(error_text) = nav_res.get("errorText").and_then(Value::as_str)
            && !error_text.is_empty()
        {
            let snapshot = {
                let mut guard = self.state.lock();
                guard.nav_status = PreviewNavStatus::LoadFailed {
                    url: normalized.clone(),
                    title: String::new(),
                    code: -1,
                    description: error_text.to_string(),
                    download: None,
                };
                guard.updated_at = now_iso_utc();
                self.build_snapshot_locked(&guard)
            };
            (self.on_snapshot_change)(snapshot.clone(), false);
            self.record_action_finish(&action_id, Some(error_text));
            return Ok(snapshot);
        }

        match readiness {
            "none" => {}
            "domContentLoaded" => {
                let _ = tokio::time::timeout(timeout, dom_fut).await;
            }
            _ => {
                let _ = tokio::time::timeout(timeout, load_fut).await;
            }
        }

        self.refresh_navigation_history().await;
        let (final_url, title) = self.fetch_url_and_title().await;
        let snapshot = {
            let mut guard = self.state.lock();
            let url = if !final_url.is_empty() {
                final_url
            } else {
                normalized
            };
            if !matches!(guard.nav_status, PreviewNavStatus::LoadFailed { .. }) {
                guard.nav_status = PreviewNavStatus::Success { url, title };
            }
            guard.updated_at = now_iso_utc();
            self.build_snapshot_locked(&guard)
        };
        (self.on_snapshot_change)(snapshot.clone(), false);
        self.record_action_finish(&action_id, None);
        Ok(snapshot)
    }

    /// Navigates backwards (`delta == -1`) or forwards (`delta == 1`) in session history.
    pub async fn history_delta(&self, delta: i32) -> Result<(), BrowserError> {
        let history = match self
            .cdp
            .send(
                Some(&self.session_id),
                "Page.getNavigationHistory",
                json!({}),
            )
            .await
        {
            Ok(v) => v,
            Err(err) => return Err(BrowserError::Cdp(err.to_string())),
        };
        let Some(current_idx) = history.get("currentIndex").and_then(Value::as_i64) else {
            return Ok(());
        };
        let Some(entries) = history.get("entries").and_then(Value::as_array) else {
            return Ok(());
        };
        let target_idx = current_idx + i64::from(delta);
        if target_idx < 0 {
            return Ok(());
        }
        let Ok(target_usize) = usize::try_from(target_idx) else {
            return Ok(());
        };
        let Some(entry_id) = entries
            .get(target_usize)
            .and_then(|e| e.get("id"))
            .and_then(Value::as_i64)
        else {
            return Ok(());
        };
        match self
            .cdp
            .send(
                Some(&self.session_id),
                "Page.navigateToHistoryEntry",
                json!({ "entryId": entry_id }),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Reloads the page.
    pub async fn reload(&self, ignore_cache: bool) -> Result<(), BrowserError> {
        match self
            .cdp
            .send(
                Some(&self.session_id),
                "Page.reload",
                json!({ "ignoreCache": ignore_cache }),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Stops any in-flight page load.
    pub async fn stop_loading(&self) -> Result<(), BrowserError> {
        match self
            .cdp
            .send(Some(&self.session_id), "Page.stopLoading", json!({}))
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Resizes the tab viewport and emits a `resized` event.
    pub async fn set_viewport(
        &self,
        setting: PreviewViewportSetting,
    ) -> Result<(PreviewSessionSnapshot, PreviewRenderedViewportSize), BrowserError> {
        let size = match &setting {
            PreviewViewportSetting::Fill {} => self.state.lock().rendered_viewport,
            PreviewViewportSetting::Freeform { width, height }
            | PreviewViewportSetting::Preset { width, height, .. } => PreviewRenderedViewportSize {
                width: (*width).clamp(240, 3840),
                height: (*height).clamp(240, 3840),
            },
        };
        self.apply_viewport_metrics(size.width, size.height).await;
        let snapshot = {
            let mut guard = self.state.lock();
            guard.viewport_setting = setting;
            guard.rendered_viewport = size;
            guard.updated_at = now_iso_utc();
            self.build_snapshot_locked(&guard)
        };
        let _ = self.stream_tx.send(TabStreamPacket::Viewport {
            width: size.width,
            height: size.height,
        });
        (self.on_snapshot_change)(snapshot.clone(), true);
        Ok((snapshot, size))
    }

    /// Resizes the rendered viewport in `fill` mode (triggered by viewer container resize).
    pub async fn resize_fill_viewport(&self, width: u32, height: u32) {
        let clamped_w = width.clamp(240, 3840);
        let clamped_h = height.clamp(240, 3840);
        let should_apply = {
            let mut guard = self.state.lock();
            if !matches!(guard.viewport_setting, PreviewViewportSetting::Fill {}) {
                return;
            }
            if guard.rendered_viewport.width == clamped_w
                && guard.rendered_viewport.height == clamped_h
            {
                return;
            }
            guard.rendered_viewport = PreviewRenderedViewportSize {
                width: clamped_w,
                height: clamped_h,
            };
            true
        };
        if should_apply {
            self.apply_viewport_metrics(clamped_w, clamped_h).await;
            let _ = self.stream_tx.send(TabStreamPacket::Viewport {
                width: clamped_w,
                height: clamped_h,
            });
        }
    }

    async fn apply_viewport_metrics(&self, width: u32, height: u32) {
        let _ = self
            .cdp
            .send(
                Some(&self.session_id),
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": width,
                    "height": height,
                    "deviceScaleFactor": 1,
                    "mobile": false,
                }),
            )
            .await;
    }

    /// Sets emulated `prefers-color-scheme` (`system`, `light`, `dark`).
    pub async fn set_color_scheme(
        &self,
        color_scheme: &str,
    ) -> Result<PreviewSessionSnapshot, BrowserError> {
        let normalized = match color_scheme {
            "light" | "dark" | "system" => color_scheme,
            other => {
                return Err(BrowserError::InvalidInput(format!(
                    "Invalid colorScheme `{other}`: expected system, light, or dark."
                )));
            }
        };
        if let Err(err) = self.apply_color_scheme_cdp(normalized).await {
            return Err(err);
        }
        let snapshot = {
            let mut guard = self.state.lock();
            guard.color_scheme = normalized.to_string();
            guard.updated_at = now_iso_utc();
            self.build_snapshot_locked(&guard)
        };
        (self.on_snapshot_change)(snapshot.clone(), true);
        Ok(snapshot)
    }

    async fn apply_color_scheme_cdp(&self, color_scheme: &str) -> Result<(), BrowserError> {
        let features = match color_scheme {
            "light" => json!([{ "name": "prefers-color-scheme", "value": "light" }]),
            "dark" => json!([{ "name": "prefers-color-scheme", "value": "dark" }]),
            _ => json!([]),
        };
        match self
            .cdp
            .send(
                Some(&self.session_id),
                "Emulation.setEmulatedMedia",
                json!({ "features": features }),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Updates zoom factor via CSS page zoom and emits a `resized` event.
    pub async fn set_zoom_factor(
        &self,
        zoom_factor: f64,
    ) -> Result<PreviewSessionSnapshot, BrowserError> {
        let clamped = zoom_factor.clamp(0.25, 5.0);
        let _ = self
            .cdp
            .send(
                Some(&self.session_id),
                "Emulation.setPageScaleFactor",
                json!({ "pageScaleFactor": clamped }),
            )
            .await;
        let snapshot = {
            let mut guard = self.state.lock();
            guard.zoom_factor = clamped;
            guard.updated_at = now_iso_utc();
            self.build_snapshot_locked(&guard)
        };
        (self.on_snapshot_change)(snapshot.clone(), true);
        Ok(snapshot)
    }

    /// Clears cookies or cache for the tab's browser session.
    pub async fn clear_browsing_data(&self, kind: &str) -> Result<(), BrowserError> {
        let method = match kind {
            "cookies" => "Network.clearBrowserCookies",
            "cache" => "Network.clearBrowserCache",
            other => {
                return Err(BrowserError::InvalidInput(format!(
                    "Invalid clear target `{other}`: expected cookies or cache."
                )));
            }
        };
        match self
            .cdp
            .send(Some(&self.session_id), method, json!({}))
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Accepts or dismisses the active JavaScript dialog.
    pub async fn handle_dialog(
        &self,
        accept: bool,
        prompt_text: Option<&str>,
    ) -> Result<(), BrowserError> {
        let mut params = json!({ "accept": accept });
        if let Some(text) = prompt_text
            && let Some(obj) = params.as_object_mut()
        {
            obj.insert("promptText".to_string(), json!(text));
        }
        match self
            .cdp
            .send(
                Some(&self.session_id),
                "Page.handleJavaScriptDialog",
                params,
            )
            .await
        {
            Ok(_) => {
                self.state.lock().dialog = None;
                self.broadcast_control_state();
                Ok(())
            }
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Satisfies an active file chooser (or cancels it when `paths` is empty).
    pub async fn fulfill_file_chooser(
        &self,
        chooser_id: &str,
        paths: &[String],
    ) -> Result<(), BrowserError> {
        let backend_node_id = {
            let mut guard = self.state.lock();
            match &guard.file_chooser {
                Some(fc) if fc.id == chooser_id => {
                    let node_id = fc.backend_node_id;
                    guard.file_chooser = None;
                    node_id
                }
                _ => {
                    return Err(BrowserError::InvalidInput(
                        "No matching file chooser is currently open.".to_string(),
                    ));
                }
            }
        };
        let _ = self.stream_tx.send(TabStreamPacket::FileChooserClosed {
            id: chooser_id.to_string(),
        });
        if let Some(node_id) = backend_node_id
            && !paths.is_empty()
        {
            let _ = self
                .cdp
                .send(
                    Some(&self.session_id),
                    "DOM.setFileInputFiles",
                    json!({
                        "backendNodeId": node_id,
                        "files": paths,
                    }),
                )
                .await;
        }
        Ok(())
    }

    /// Captures full page state for `preview_snapshot`: URL, title, visible text, pruned
    /// accessibility tree, console logs, network entries, action timeline, and PNG screenshot.
    pub async fn capture_snapshot(
        &self,
        pixels_required: bool,
    ) -> Result<AutomationSnapshotResult, BrowserError> {
        let meta = match self.eval_json(PAGE_METADATA_SCRIPT, false).await {
            Ok(v) => v,
            Err(_) => json!({}),
        };

        let ax_nodes = match self
            .cdp
            .send(
                Some(&self.session_id),
                "Accessibility.getFullAXTree",
                json!({ "depth": 16 }),
            )
            .await
        {
            Ok(res) => match res.get("nodes").and_then(Value::as_array) {
                Some(arr) => arr.clone(),
                None => Vec::new(),
            },
            Err(err) => {
                debug!(error = %err, "Accessibility.getFullAXTree failed");
                Vec::new()
            }
        };
        let accessibility_tree = build_accessibility_tree(&ax_nodes);

        let vp = self.state.lock().rendered_viewport;
        let width = match meta.get("width").and_then(Value::as_u64) {
            Some(w) if w > 0 => match u32::try_from(w) {
                Ok(n) => n,
                Err(_) => vp.width,
            },
            _ => vp.width,
        };
        let height = match meta.get("height").and_then(Value::as_u64) {
            Some(h) if h > 0 => match u32::try_from(h) {
                Ok(n) => n,
                Err(_) => vp.height,
            },
            _ => vp.height,
        };

        let screenshot_data = if pixels_required {
            match self
                .cdp
                .send(
                    Some(&self.session_id),
                    "Page.captureScreenshot",
                    json!({ "format": "png", "fromSurface": true }),
                )
                .await
            {
                Ok(res) => match res.get("data").and_then(Value::as_str) {
                    Some(b64) => b64.to_string(),
                    None => String::new(),
                },
                Err(err) => return Err(BrowserError::Cdp(err.to_string())),
            }
        } else {
            String::new()
        };

        let guard = self.state.lock();
        let url = match meta.get("url").and_then(Value::as_str) {
            Some(u) if !u.is_empty() => u.to_string(),
            _ => match guard.nav_status.url() {
                Some(u) => u.to_string(),
                None => "about:blank".to_string(),
            },
        };
        let title = match meta.get("title").and_then(Value::as_str) {
            Some(t) => t.to_string(),
            None => match guard.nav_status.title() {
                Some(t) => t.to_string(),
                None => String::new(),
            },
        };
        let visible_text = match meta.get("visibleText").and_then(Value::as_str) {
            Some(t) => t.to_string(),
            None => String::new(),
        };
        let load_error = match &guard.nav_status {
            PreviewNavStatus::LoadFailed {
                url,
                code,
                description,
                ..
            } => Some(LoadErrorInfo {
                url: url.clone(),
                code: *code,
                description: description.clone(),
            }),
            _ => None,
        };

        Ok(AutomationSnapshotResult {
            tab_id: self.tab_id.clone(),
            url,
            title,
            loading: guard.nav_status.is_loading(),
            load_error,
            visible_text,
            accessibility_tree,
            console_entries: guard.console_entries.iter().cloned().collect(),
            network_entries: guard.network_entries.iter().cloned().collect(),
            action_timeline: guard.action_timeline.iter().cloned().collect(),
            screenshot: SnapshotScreenshot {
                mime_type: "image/png".to_string(),
                data: screenshot_data,
                width,
                height,
            },
        })
    }

    /// Resolves a target locator/selector with actionability polling up to `timeout_ms`.
    async fn wait_for_point(
        &self,
        target: &str,
        timeout_ms: Option<u64>,
    ) -> Result<(f64, f64), BrowserError> {
        let target_json = match serde_json::to_string(target) {
            Ok(s) => s,
            Err(err) => return Err(BrowserError::InvalidInput(err.to_string())),
        };
        let script = resolve_point_script(&target_json);
        let timeout_ms_val = match timeout_ms {
            Some(ms) => ms,
            None => DEFAULT_WAIT_TIMEOUT_MS,
        };
        let deadline =
            Instant::now() + Duration::from_millis(timeout_ms_val.clamp(500, MAX_WAIT_TIMEOUT_MS));

        loop {
            if let Ok(res) = self.eval_json(&script, false).await {
                let found = match res.get("found").and_then(Value::as_bool) {
                    Some(b) => b,
                    None => false,
                };
                let visible = match res.get("visible").and_then(Value::as_bool) {
                    Some(b) => b,
                    None => false,
                };
                if found && visible {
                    let x = match res.get("x").and_then(Value::as_f64) {
                        Some(v) => v,
                        None => 0.0,
                    };
                    let y = match res.get("y").and_then(Value::as_f64) {
                        Some(v) => v,
                        None => 0.0,
                    };
                    return Ok((x, y));
                }
            }
            if Instant::now() >= deadline {
                return Err(BrowserError::Timeout(format!(
                    "Element `{target}` did not become visible before timeout."
                )));
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Clicks a locator/selector or explicit `(x, y)` coordinates.
    pub async fn act_click(
        &self,
        target: Option<&str>,
        point: Option<(f64, f64)>,
        button: &str,
        click_count: i32,
        timeout_ms: Option<u64>,
    ) -> Result<(f64, f64), BrowserError> {
        let action_id = self.record_action_start("click");
        let coords = match (target, point) {
            (Some(spec), _) => match self.wait_for_point(spec, timeout_ms).await {
                Ok(pt) => pt,
                Err(err) => {
                    self.record_action_finish(&action_id, Some(&err.to_string()));
                    return Err(err);
                }
            },
            (None, Some(pt)) => pt,
            (None, None) => {
                let err = BrowserError::InvalidInput(
                    "click requires locator, selector, or x/y coordinates.".to_string(),
                );
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
        };

        let count = click_count.clamp(1, 3);
        let buttons_mask = match button {
            "right" => 2,
            "middle" => 4,
            _ => 1,
        };
        self.emit_agent_pointer("move", coords.0, coords.1);
        let _ = self
            .dispatch_mouse("move", coords.0, coords.1, "none", 0, 0, 0)
            .await;
        self.emit_agent_pointer("click", coords.0, coords.1);
        for step in 1..=count {
            if let Err(err) = self
                .dispatch_mouse("down", coords.0, coords.1, button, buttons_mask, step, 0)
                .await
            {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
            if let Err(err) = self
                .dispatch_mouse("up", coords.0, coords.1, button, 0, step, 0)
                .await
            {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
        }
        self.record_action_finish(&action_id, None);
        Ok(coords)
    }

    /// Hovers over a locator/selector or `(x, y)` point.
    pub async fn act_hover(
        &self,
        target: Option<&str>,
        point: Option<(f64, f64)>,
        timeout_ms: Option<u64>,
    ) -> Result<(f64, f64), BrowserError> {
        let action_id = self.record_action_start("hover");
        let coords = match (target, point) {
            (Some(spec), _) => match self.wait_for_point(spec, timeout_ms).await {
                Ok(pt) => pt,
                Err(err) => {
                    self.record_action_finish(&action_id, Some(&err.to_string()));
                    return Err(err);
                }
            },
            (None, Some(pt)) => pt,
            (None, None) => {
                let err = BrowserError::InvalidInput(
                    "hover requires locator, selector, or x/y coordinates.".to_string(),
                );
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
        };
        self.emit_agent_pointer("move", coords.0, coords.1);
        if let Err(err) = self
            .dispatch_mouse("move", coords.0, coords.1, "none", 0, 0, 0)
            .await
        {
            self.record_action_finish(&action_id, Some(&err.to_string()));
            return Err(err);
        }
        self.record_action_finish(&action_id, None);
        Ok(coords)
    }

    /// Focuses an optional target, optionally clears its value, and types `text`.
    pub async fn act_type(
        &self,
        target: Option<&str>,
        point: Option<(f64, f64)>,
        text: &str,
        clear: bool,
        timeout_ms: Option<u64>,
    ) -> Result<(), BrowserError> {
        let action_id = self.record_action_start("type");
        if let Some(spec) = target {
            if let Err(err) = self.wait_for_point(spec, timeout_ms).await {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
            let target_json = match serde_json::to_string(spec) {
                Ok(s) => s,
                Err(err) => return Err(BrowserError::InvalidInput(err.to_string())),
            };
            let script = focus_and_maybe_clear_script(&target_json, clear);
            if let Ok(res) = self.eval_json(&script, false).await
                && let (Some(x), Some(y)) = (
                    res.get("x").and_then(Value::as_f64),
                    res.get("y").and_then(Value::as_f64),
                )
            {
                self.emit_agent_pointer("click", x, y);
            }
        } else if let Some((x, y)) = point {
            let _ = self
                .act_click(None, Some((x, y)), "left", 1, timeout_ms)
                .await;
            if clear {
                let _ = self.act_press("a", 2).await;
                let _ = self.act_press("Backspace", 0).await;
            }
        } else if clear {
            let _ = self.act_press("a", 2).await;
            let _ = self.act_press("Backspace", 0).await;
        }

        if let Err(err) = self.insert_text(text).await {
            self.record_action_finish(&action_id, Some(&err.to_string()));
            return Err(err);
        }
        self.record_action_finish(&action_id, None);
        Ok(())
    }

    /// Presses a single key (with optional CDP modifier bitmask: Alt=1, Ctrl=2, Meta=4, Shift=8).
    pub async fn act_press(&self, key: &str, modifiers: i32) -> Result<(), BrowserError> {
        let action_id = self.record_action_start("press");
        let (code, key_code, text) = map_key_definition(key, modifiers);
        if let Err(err) = self
            .dispatch_key(
                "down",
                key,
                code,
                Some(key_code),
                text.as_deref(),
                modifiers,
            )
            .await
        {
            self.record_action_finish(&action_id, Some(&err.to_string()));
            return Err(err);
        }
        if let Err(err) = self
            .dispatch_key("up", key, code, Some(key_code), None, modifiers)
            .await
        {
            self.record_action_finish(&action_id, Some(&err.to_string()));
            return Err(err);
        }
        self.record_action_finish(&action_id, None);
        Ok(())
    }

    /// Selects option(s) on a `<select>` element by value or visible label.
    pub async fn act_select(
        &self,
        target: &str,
        values: &[String],
        timeout_ms: Option<u64>,
    ) -> Result<Vec<String>, BrowserError> {
        let action_id = self.record_action_start("select");
        if let Err(err) = self.wait_for_point(target, timeout_ms).await {
            self.record_action_finish(&action_id, Some(&err.to_string()));
            return Err(err);
        }
        let target_json = match serde_json::to_string(target) {
            Ok(s) => s,
            Err(err) => return Err(BrowserError::InvalidInput(err.to_string())),
        };
        let values_json = match serde_json::to_string(values) {
            Ok(s) => s,
            Err(err) => return Err(BrowserError::InvalidInput(err.to_string())),
        };
        let script = select_option_script(&target_json, &values_json);
        let res = match self.eval_json(&script, false).await {
            Ok(v) => v,
            Err(err) => {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
        };
        if res.get("ok").and_then(Value::as_bool) != Some(true) {
            let msg = match res.get("error").and_then(Value::as_str) {
                Some(e) => e.to_string(),
                None => "select failed".to_string(),
            };
            self.record_action_finish(&action_id, Some(&msg));
            return Err(BrowserError::ActionFailed(msg));
        }
        let selected: Vec<String> = match res.get("selected").and_then(Value::as_array) {
            Some(arr) => arr
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            None => Vec::new(),
        };
        self.record_action_finish(&action_id, None);
        Ok(selected)
    }

    /// Drags from `source` locator to `target` locator.
    pub async fn act_drag(
        &self,
        source: &str,
        target: &str,
        timeout_ms: Option<u64>,
    ) -> Result<(), BrowserError> {
        let action_id = self.record_action_start("drag");
        let from = match self.wait_for_point(source, timeout_ms).await {
            Ok(pt) => pt,
            Err(err) => {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
        };
        let to = match self.wait_for_point(target, timeout_ms).await {
            Ok(pt) => pt,
            Err(err) => {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
        };
        self.emit_agent_pointer("move", from.0, from.1);
        let _ = self
            .dispatch_mouse("move", from.0, from.1, "none", 0, 0, 0)
            .await;
        self.emit_agent_pointer("click", from.0, from.1);
        let _ = self
            .dispatch_mouse("down", from.0, from.1, "left", 1, 1, 0)
            .await;
        let mid_x = (from.0 + to.0) / 2.0;
        let mid_y = (from.1 + to.1) / 2.0;
        let _ = self
            .dispatch_mouse("move", mid_x, mid_y, "left", 1, 0, 0)
            .await;
        self.emit_agent_pointer("move", to.0, to.1);
        let _ = self
            .dispatch_mouse("move", to.0, to.1, "left", 1, 0, 0)
            .await;
        let _ = self.dispatch_mouse("up", to.0, to.1, "left", 0, 1, 0).await;
        self.record_action_finish(&action_id, None);
        Ok(())
    }

    /// Uploads local files to an active file chooser or `<input type="file">` element.
    pub async fn act_upload(
        &self,
        target: Option<&str>,
        paths: &[String],
    ) -> Result<(), BrowserError> {
        let action_id = self.record_action_start("upload");
        if paths.is_empty() {
            let err =
                BrowserError::InvalidInput("upload requires at least one file path.".to_string());
            self.record_action_finish(&action_id, Some(&err.to_string()));
            return Err(err);
        }
        for path in paths {
            if !std::path::Path::new(path).is_file() {
                let err = BrowserError::InvalidInput(format!("Upload file not found: {path}"));
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
        }
        if let Some(chooser) = self.active_file_chooser() {
            if let Err(err) = self.fulfill_file_chooser(&chooser.id, paths).await {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
            self.record_action_finish(&action_id, None);
            return Ok(());
        }
        let Some(spec) = target else {
            let err = BrowserError::InvalidInput(
                "No open file chooser; provide locator or selector for the <input type=\"file\">."
                    .to_string(),
            );
            self.record_action_finish(&action_id, Some(&err.to_string()));
            return Err(err);
        };
        let target_json = match serde_json::to_string(spec) {
            Ok(s) => s,
            Err(err) => return Err(BrowserError::InvalidInput(err.to_string())),
        };
        let eval_expr = format!(
            r#"(() => {{ {} return __kcResolveTarget({}); }})()"#,
            crate::locators::LOCATOR_RESOLVER_JS,
            target_json
        );
        let eval_res = match self
            .cdp
            .send(
                Some(&self.session_id),
                "Runtime.evaluate",
                json!({ "expression": eval_expr, "returnByValue": false }),
            )
            .await
        {
            Ok(v) => v,
            Err(err) => {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(BrowserError::Cdp(err.to_string()));
            }
        };
        let Some(object_id) = eval_res
            .get("result")
            .and_then(|r| r.get("objectId"))
            .and_then(Value::as_str)
        else {
            let err = BrowserError::ActionFailed(format!("File input `{spec}` not found."));
            self.record_action_finish(&action_id, Some(&err.to_string()));
            return Err(err);
        };
        let set_res = self
            .cdp
            .send(
                Some(&self.session_id),
                "DOM.setFileInputFiles",
                json!({ "objectId": object_id, "files": paths }),
            )
            .await;
        match set_res {
            Ok(_) => {
                self.record_action_finish(&action_id, None);
                Ok(())
            }
            Err(err) => {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                Err(BrowserError::Cdp(err.to_string()))
            }
        }
    }

    /// Scrolls the page or a target element by `(delta_x, delta_y)`.
    pub async fn act_scroll(
        &self,
        target: Option<&str>,
        point: Option<(f64, f64)>,
        delta_x: f64,
        delta_y: f64,
        timeout_ms: Option<u64>,
    ) -> Result<(), BrowserError> {
        let action_id = self.record_action_start("scroll");
        let coords = match (target, point) {
            (Some(spec), _) => match self.wait_for_point(spec, timeout_ms).await {
                Ok(pt) => pt,
                Err(err) => {
                    self.record_action_finish(&action_id, Some(&err.to_string()));
                    return Err(err);
                }
            },
            (None, Some(pt)) => pt,
            (None, None) => {
                let vp = self.state.lock().rendered_viewport;
                (f64::from(vp.width) / 2.0, f64::from(vp.height) / 2.0)
            }
        };
        if let Err(err) = self
            .dispatch_wheel(coords.0, coords.1, delta_x, delta_y, 0)
            .await
        {
            self.record_action_finish(&action_id, Some(&err.to_string()));
            return Err(err);
        }
        self.record_action_finish(&action_id, None);
        Ok(())
    }

    /// Evaluates a JavaScript expression in the page and returns its JSON value.
    pub async fn evaluate(
        &self,
        expression: &str,
        await_promise: bool,
    ) -> Result<Value, BrowserError> {
        let trimmed = expression.trim();
        if trimmed.is_empty() {
            return Err(BrowserError::InvalidInput(
                "`expression` must not be empty.".to_string(),
            ));
        }
        if trimmed.chars().count() > MAX_EVALUATE_CHARS {
            return Err(BrowserError::InvalidInput(format!(
                "`expression` exceeds {MAX_EVALUATE_CHARS} characters."
            )));
        }
        let action_id = self.record_action_start("evaluate");
        match self.eval_json(trimmed, await_promise).await {
            Ok(val) => {
                self.record_action_finish(&action_id, None);
                Ok(val)
            }
            Err(err) => {
                self.record_action_finish(&action_id, Some(&err.to_string()));
                Err(err)
            }
        }
    }

    /// Waits until a locator/selector becomes visible, page text appears, and/or URL contains a substring.
    pub async fn wait_for(
        &self,
        target: Option<&str>,
        text: Option<&str>,
        url_includes: Option<&str>,
        timeout_ms: Option<u64>,
    ) -> Result<(), BrowserError> {
        if target.is_none() && text.is_none() && url_includes.is_none() {
            return Err(BrowserError::InvalidInput(
                "Provide at least one wait condition (locator, selector, text, or urlIncludes)."
                    .to_string(),
            ));
        }
        let action_id = self.record_action_start("waitFor");
        let target_json = match target {
            Some(t) => match serde_json::to_string(t) {
                Ok(s) => Some(s),
                Err(err) => return Err(BrowserError::InvalidInput(err.to_string())),
            },
            None => None,
        };
        let text_json = match text {
            Some(t) => match serde_json::to_string(t) {
                Ok(s) => Some(s),
                Err(err) => return Err(BrowserError::InvalidInput(err.to_string())),
            },
            None => None,
        };
        let url_json = match url_includes {
            Some(u) => match serde_json::to_string(u) {
                Ok(s) => Some(s),
                Err(err) => return Err(BrowserError::InvalidInput(err.to_string())),
            },
            None => None,
        };
        let script = wait_condition_script(
            target_json.as_deref(),
            text_json.as_deref(),
            url_json.as_deref(),
        );
        let timeout_ms_val = match timeout_ms {
            Some(ms) => ms,
            None => DEFAULT_WAIT_TIMEOUT_MS,
        };
        let deadline =
            Instant::now() + Duration::from_millis(timeout_ms_val.clamp(500, MAX_WAIT_TIMEOUT_MS));
        loop {
            if let Ok(Value::Bool(true)) = self.eval_json(&script, false).await {
                self.record_action_finish(&action_id, None);
                return Ok(());
            }
            if Instant::now() >= deadline {
                let err =
                    BrowserError::Timeout("Timed out waiting for page condition.".to_string());
                self.record_action_finish(&action_id, Some(&err.to_string()));
                return Err(err);
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Probes whether the element at `(x, y)` is editable (used by mobile/touch viewers).
    pub async fn probe_editable(&self, x: f64, y: f64) -> bool {
        matches!(
            self.eval_json(&probe_editable_script(x, y), false).await,
            Ok(Value::Bool(true))
        )
    }

    /// Dispatches a low-level mouse event over CDP (`move`, `down`, `up`).
    #[allow(clippy::too_many_arguments)]
    pub async fn dispatch_mouse(
        &self,
        action: &str,
        x: f64,
        y: f64,
        button: &str,
        buttons: i32,
        click_count: i32,
        modifiers: i32,
    ) -> Result<(), BrowserError> {
        let event_type = match action {
            "down" => "mousePressed",
            "up" => "mouseReleased",
            _ => "mouseMoved",
        };
        match self
            .cdp
            .send(
                Some(&self.session_id),
                "Input.dispatchMouseEvent",
                json!({
                    "type": event_type,
                    "x": x,
                    "y": y,
                    "button": button,
                    "buttons": buttons,
                    "clickCount": click_count,
                    "modifiers": modifiers,
                }),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Dispatches a mouse wheel scroll event over CDP.
    pub async fn dispatch_wheel(
        &self,
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
        modifiers: i32,
    ) -> Result<(), BrowserError> {
        match self
            .cdp
            .send(
                Some(&self.session_id),
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseWheel",
                    "x": x,
                    "y": y,
                    "deltaX": delta_x,
                    "deltaY": delta_y,
                    "modifiers": modifiers,
                }),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Dispatches a low-level keyboard event over CDP (`down`, `up`).
    pub async fn dispatch_key(
        &self,
        action: &str,
        key: &str,
        code: &str,
        key_code: Option<i32>,
        text: Option<&str>,
        modifiers: i32,
    ) -> Result<(), BrowserError> {
        let event_type = if action == "up" {
            "keyUp"
        } else if text.is_some() {
            "keyDown"
        } else {
            "rawKeyDown"
        };
        let mut params = json!({
            "type": event_type,
            "key": key,
            "code": code,
            "modifiers": modifiers,
        });
        if let Some(obj) = params.as_object_mut() {
            if let Some(vk) = key_code {
                obj.insert("windowsVirtualKeyCode".to_string(), json!(vk));
                obj.insert("nativeVirtualKeyCode".to_string(), json!(vk));
            }
            if let Some(t) = text {
                obj.insert("text".to_string(), json!(t));
                obj.insert("unmodifiedText".to_string(), json!(t));
            }
        }
        match self
            .cdp
            .send(Some(&self.session_id), "Input.dispatchKeyEvent", params)
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Inserts arbitrary Unicode text into the focused element over CDP.
    pub async fn insert_text(&self, text: &str) -> Result<(), BrowserError> {
        match self
            .cdp
            .send(
                Some(&self.session_id),
                "Input.insertText",
                json!({ "text": text }),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(BrowserError::Cdp(err.to_string())),
        }
    }

    /// Closes this tab's CDP target and stops its background event listener.
    pub async fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(handle) = self.event_task.lock().take() {
            handle.abort();
        }
        let _ = self
            .cdp
            .send(
                None,
                "Target.closeTarget",
                json!({ "targetId": self.target_id }),
            )
            .await;
    }

    async fn eval_json(
        &self,
        expression: &str,
        await_promise: bool,
    ) -> Result<Value, BrowserError> {
        let res = match self
            .cdp
            .send(
                Some(&self.session_id),
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": await_promise,
                }),
            )
            .await
        {
            Ok(v) => v,
            Err(err) => return Err(BrowserError::Cdp(err.to_string())),
        };
        if let Some(exc) = res.get("exceptionDetails") {
            let desc = exc
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(Value::as_str)
                .or_else(|| exc.get("text").and_then(Value::as_str));
            let msg = match desc {
                Some(s) => s.to_string(),
                None => "JavaScript evaluation threw an exception".to_string(),
            };
            return Err(BrowserError::ActionFailed(msg));
        }
        let value = match res.get("result").and_then(|r| r.get("value")) {
            Some(v) => v.clone(),
            None => Value::Null,
        };
        Ok(value)
    }

    async fn fetch_title(&self) -> String {
        match self.eval_json("String(document.title || '')", false).await {
            Ok(Value::String(s)) => s,
            _ => String::new(),
        }
    }

    async fn fetch_url_and_title(&self) -> (String, String) {
        match self
            .eval_json(
                "({ url: String(location.href || ''), title: String(document.title || '') })",
                false,
            )
            .await
        {
            Ok(val) => {
                let url = match val.get("url").and_then(Value::as_str) {
                    Some(s) => s.to_string(),
                    None => String::new(),
                };
                let title = match val.get("title").and_then(Value::as_str) {
                    Some(s) => s.to_string(),
                    None => String::new(),
                };
                (url, title)
            }
            Err(_) => (String::new(), String::new()),
        }
    }

    async fn refresh_navigation_history(&self) {
        let Ok(history) = self
            .cdp
            .send(
                Some(&self.session_id),
                "Page.getNavigationHistory",
                json!({}),
            )
            .await
        else {
            return;
        };
        let current = match history.get("currentIndex").and_then(Value::as_i64) {
            Some(i) => i,
            None => return,
        };
        let len = match history
            .get("entries")
            .and_then(Value::as_array)
            .map(Vec::len)
        {
            Some(n) => n as i64,
            None => return,
        };
        let mut guard = self.state.lock();
        guard.can_go_back = current > 0;
        guard.can_go_forward = current + 1 < len;
    }
}

fn push_bounded<T>(queue: &mut VecDeque<T>, item: T) {
    if queue.len() >= MAX_TELEMETRY_ENTRIES {
        queue.pop_front();
    }
    queue.push_back(item);
}

fn format_console_args(args: Option<&Value>) -> String {
    let Some(list) = args.and_then(Value::as_array) else {
        return String::new();
    };
    let mut parts = Vec::with_capacity(list.len());
    for item in list {
        if let Some(val) = item.get("value") {
            match val {
                Value::String(s) => parts.push(s.clone()),
                other => parts.push(other.to_string()),
            }
        } else if let Some(desc) = item.get("description").and_then(Value::as_str) {
            parts.push(desc.to_string());
        } else if let Some(t) = item.get("type").and_then(Value::as_str) {
            parts.push(format!("[{t}]"));
        }
    }
    parts.join(" ")
}

fn map_key_definition(key: &str, modifiers: i32) -> (&'static str, i32, Option<String>) {
    match key {
        "Enter" => ("Enter", 13, Some("\r".to_string())),
        "Tab" => ("Tab", 9, None),
        "Backspace" => ("Backspace", 8, None),
        "Delete" => ("Delete", 46, None),
        "Escape" => ("Escape", 27, None),
        "ArrowUp" => ("ArrowUp", 38, None),
        "ArrowDown" => ("ArrowDown", 40, None),
        "ArrowLeft" => ("ArrowLeft", 37, None),
        "ArrowRight" => ("ArrowRight", 39, None),
        "Home" => ("Home", 36, None),
        "End" => ("End", 35, None),
        "PageUp" => ("PageUp", 33, None),
        "PageDown" => ("PageDown", 34, None),
        " " | "Space" => ("Space", 32, Some(" ".to_string())),
        other => {
            let mut chars = other.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                let vk = ch.to_ascii_uppercase() as i32;
                let text = if (modifiers & (2 | 4)) == 0 {
                    Some(other.to_string())
                } else {
                    None
                };
                ("", vk, text)
            } else {
                ("", 0, None)
            }
        }
    }
}
