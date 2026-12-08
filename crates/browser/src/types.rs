//! Shared protocol types for the daemon-hosted server browser, matching
//! `packages/contracts/src/preview.ts` and `packages/contracts/src/previewAutomation.ts`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Default viewport dimensions when a tab is opened in `fill` mode before any viewer resizes it.
pub const DEFAULT_VIEWPORT_WIDTH: u32 = 1280;
pub const DEFAULT_VIEWPORT_HEIGHT: u32 = 800;

/// Viewport preset dimensions matching `PREVIEW_VIEWPORT_PRESET_IDS`.
pub fn preset_dimensions(preset_id: &str, orientation: Option<&str>) -> Option<(u32, u32)> {
    let (base_w, base_h) = match preset_id {
        "iphone-se" => (375, 667),
        "iphone-xr" => (414, 896),
        "iphone-12-pro" => (390, 844),
        "iphone-14-pro-max" => (430, 932),
        "pixel-7" => (412, 915),
        "samsung-galaxy-s8-plus" => (360, 740),
        "samsung-galaxy-s20-ultra" => (412, 915),
        "ipad-mini" => (768, 1024),
        "ipad-air" => (820, 1180),
        "ipad-pro" => (1024, 1366),
        "surface-pro-7" => (912, 1368),
        "surface-duo" => (540, 720),
        "galaxy-z-fold-5" => (344, 882),
        "asus-zenbook-fold" => (853, 1280),
        "samsung-galaxy-a51-71" => (412, 914),
        "nest-hub" => (1024, 600),
        "nest-hub-max" => (1280, 800),
        "desktop-1920x1080" => (1920, 1080),
        "desktop-1440x900" => (1440, 900),
        "laptop-1366x768" => (1366, 768),
        "laptop-1280x800" => (1280, 800),
        "ipad-pro-11" => (834, 1194),
        "iphone-15-pro" => (393, 852),
        "pixel-8" => (412, 915),
        "galaxy-s24" => (360, 780),
        _ => return None,
    };
    match orientation {
        Some("landscape") if base_w < base_h => Some((base_h, base_w)),
        Some("portrait") if base_w > base_h => Some((base_h, base_w)),
        _ => Some((base_w, base_h)),
    }
}

/// Tagged viewport setting matching `PreviewViewportSetting` in `@t3tools/contracts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum PreviewViewportSetting {
    #[serde(rename = "fill")]
    Fill {},
    #[serde(rename = "freeform")]
    Freeform { width: u32, height: u32 },
    #[serde(rename = "preset", rename_all = "camelCase")]
    Preset {
        width: u32,
        height: u32,
        preset_id: String,
    },
}

impl Default for PreviewViewportSetting {
    fn default() -> Self {
        Self::Fill {}
    }
}

/// Rendered CSS pixel dimensions of a browser tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewRenderedViewportSize {
    pub width: u32,
    pub height: u32,
}

/// Optional download info attached to a failed navigation (e.g. direct file download).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFileDownload {
    pub id: String,
    pub file_name: String,
}

/// Tagged navigation status matching `PreviewNavStatus` in `@t3tools/contracts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum PreviewNavStatus {
    Idle {},
    Loading {
        url: String,
        title: String,
    },
    Success {
        url: String,
        title: String,
    },
    LoadFailed {
        url: String,
        title: String,
        code: i32,
        description: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        download: Option<PreviewFileDownload>,
    },
}

impl PreviewNavStatus {
    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Idle {} => None,
            Self::Loading { url, .. }
            | Self::Success { url, .. }
            | Self::LoadFailed { url, .. } => Some(url.as_str()),
        }
    }

    pub fn title(&self) -> Option<&str> {
        match self {
            Self::Idle {} => None,
            Self::Loading { title, .. }
            | Self::Success { title, .. }
            | Self::LoadFailed { title, .. } => Some(title.as_str()),
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }
}

/// Explicit UI reveal request for a tab opened/focused by an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewRevealRequest {
    pub id: String,
    pub force: bool,
}

/// Snapshot of a single preview tab matching `PreviewSessionSnapshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSessionSnapshot {
    pub thread_id: String,
    pub tab_id: String,
    pub nav_status: PreviewNavStatus,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viewport: Option<PreviewViewportSetting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_scheme: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom_factor: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headless: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reveal: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reveal_request: Option<PreviewRevealRequest>,
    pub updated_at: String,
}

/// Response to `preview.list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewListResult {
    pub sessions: Vec<PreviewSessionSnapshot>,
    pub server_epoch: String,
    pub revision: u64,
}

/// Optional request details attached to a `resized` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewResizeEventRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hard_reload: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear: Option<String>,
}

/// Server event broadcast on `preview.subscribe`, matching `PreviewEvent` in `@t3tools/contracts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PreviewEvent {
    #[serde(rename_all = "camelCase")]
    Opened {
        thread_id: String,
        tab_id: String,
        created_at: String,
        server_epoch: String,
        revision: u64,
        snapshot: PreviewSessionSnapshot,
    },
    #[serde(rename_all = "camelCase")]
    Navigated {
        thread_id: String,
        tab_id: String,
        created_at: String,
        server_epoch: String,
        revision: u64,
        snapshot: PreviewSessionSnapshot,
    },
    #[serde(rename_all = "camelCase")]
    Resized {
        thread_id: String,
        tab_id: String,
        created_at: String,
        server_epoch: String,
        revision: u64,
        snapshot: PreviewSessionSnapshot,
        #[serde(skip_serializing_if = "Option::is_none")]
        request: Option<PreviewResizeEventRequest>,
    },
    #[serde(rename_all = "camelCase")]
    Failed {
        thread_id: String,
        tab_id: String,
        created_at: String,
        server_epoch: String,
        revision: u64,
        url: String,
        title: String,
        code: i32,
        description: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        download: Option<PreviewFileDownload>,
    },
    #[serde(rename_all = "camelCase")]
    Closed {
        thread_id: String,
        tab_id: String,
        created_at: String,
        server_epoch: String,
        revision: u64,
    },
}

/// Who currently controls a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TabControlOwner {
    Agent,
    Human,
    Unclaimed,
}

impl TabControlOwner {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Human => "human",
            Self::Unclaimed => "unclaimed",
        }
    }
}

/// Active JavaScript alert/confirm/prompt/beforeunload dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveJsDialog {
    #[serde(rename = "type")]
    pub dialog_type: String,
    pub message: String,
    pub default_value: String,
}

/// Active `<input type="file">` chooser waiting for files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveFileChooser {
    pub id: String,
    pub multiple: bool,
    pub accept: String,
    pub backend_node_id: Option<i64>,
}

/// Completed download record tracked on a tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedDownload {
    pub id: String,
    pub file_name: String,
    pub path: String,
    pub size_bytes: u64,
    pub url: String,
    pub completed_at: String,
}

/// Console log entry captured from CDP `Runtime.consoleAPICalled` / `Log.entryAdded`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleEntry {
    pub level: String,
    pub text: String,
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Network request/response entry captured from CDP `Network.*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkEntry {
    pub url: String,
    pub method: String,
    pub status: Option<i64>,
    pub failed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_text: Option<String>,
    pub timestamp: String,
}

/// Action timeline record for agent automation calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionEvent {
    pub id: String,
    pub action: String,
    pub status: String,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Load error metadata for `PreviewAutomationStatus` and `PreviewAutomationSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadErrorInfo {
    pub url: String,
    pub code: i32,
    pub description: String,
}

/// Screenshot data captured from CDP `Page.captureScreenshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotScreenshot {
    pub mime_type: String,
    pub data: String,
    pub width: u32,
    pub height: u32,
}

/// Result of `preview_snapshot`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationSnapshotResult {
    pub tab_id: String,
    pub url: String,
    pub title: String,
    pub loading: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_error: Option<LoadErrorInfo>,
    pub visible_text: String,
    pub accessibility_tree: Value,
    pub console_entries: Vec<ConsoleEntry>,
    pub network_entries: Vec<NetworkEntry>,
    pub action_timeline: Vec<ActionEvent>,
    pub screenshot: SnapshotScreenshot,
}

/// Profile descriptor exposed in `preview_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserProfileInfo {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incognito: Option<bool>,
}

/// Live stream message fanned out from a `BrowserTab` to connected WebSocket viewers.
#[derive(Debug, Clone)]
pub enum TabStreamPacket {
    /// Raw JPEG bytes from CDP `Page.screencastFrame`.
    Frame {
        jpeg: Vec<u8>,
        session_id_ack: i64,
        width: u32,
        height: u32,
    },
    Viewport {
        width: u32,
        height: u32,
    },
    Control {
        owner: TabControlOwner,
        human_viewer_id: Option<String>,
        generation: u64,
        dialog: Option<ActiveJsDialog>,
    },
    Pointer {
        phase: &'static str,
        x: f64,
        y: f64,
        sequence: u64,
    },
    FileChooserOpened(ActiveFileChooser),
    FileChooserClosed {
        id: String,
    },
    Download(RecordedDownload),
    Popup {
        tab_id: String,
    },
    Clipboard {
        text: String,
    },
}

/// Errors returned by browser tab / manager operations.
#[derive(Debug, Clone, thiserror::Error)]
pub enum BrowserError {
    #[error("{0}")]
    InvalidUrl(String),
    #[error("{0}")]
    InvalidInput(String),
    #[error("No preview browser is available: {0}")]
    Unavailable(String),
    #[error("Preview tab `{0}` was not found.")]
    TabNotFound(String),
    #[error("No active preview tab was found. Call preview_open first.")]
    NoActiveTab,
    #[error(
        "Multiple browser tabs belong to this session. Pass a tabId from preview_open or from the tabs listed by preview_status."
    )]
    AmbiguousTab,
    #[error(
        "This browser tab is currently controlled by the user. Wait for the user to release control or open a new tab."
    )]
    ControlConflict,
    #[error("Tab limit reached ({0} open tabs). Close an unused tab first.")]
    TabLimitReached(usize),
    #[error("Timed out: {0}")]
    Timeout(String),
    #[error("{0}")]
    ActionFailed(String),
    #[error("CDP error: {0}")]
    Cdp(String),
}

/// Returns current UTC timestamp in ISO-8601 format (`2026-12-08T08:00:00Z`).
pub fn now_iso_utc() -> String {
    jiff::Timestamp::now().to_string()
}
