//! Daemon-owned browser manager: lazily spawns headless Chromium, manages per-thread tabs
//! with monotonic revisions and `PreviewEvent` broadcasts, enforces tab caps, and handles
//! profiles and deterministic shutdown.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex as AsyncMutex, broadcast};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::binary::{ResolvedBrowserBinary, discover_local_browser, ensure_browser_binary};
use crate::cdp::CdpClient;
use crate::tab::{BrowserTab, NewBrowserTabParams};
use crate::types::{
    BrowserError, BrowserProfileInfo, PreviewEvent, PreviewListResult, PreviewNavStatus,
    PreviewResizeEventRequest, PreviewSessionSnapshot, PreviewViewportSetting, TabControlOwner,
    now_iso_utc,
};
use crate::url_policy::normalize_preview_url;

/// Maximum open tabs across all threads at once (matches T3Code's 32-tab cap).
pub const MAX_OPEN_TABS: usize = 32;
/// Default browser profile id.
pub const DEFAULT_PROFILE_ID: &str = "default";
/// Built-in incognito browser profile id (isolated CDP BrowserContext).
pub const INCOGNITO_PROFILE_ID: &str = "incognito";

/// How long to wait for Chromium to print its DevTools endpoint. A cold start on a busy
/// machine (CI runners, or Windows scanning a freshly downloaded binary) can take well over
/// 15s. A Chromium that exits early still fails at once, so only a real hang waits this long.
const CHROMIUM_STARTUP_TIMEOUT: Duration = Duration::from_secs(45);
const PREVIEW_EVENT_CHANNEL_CAPACITY: usize = 256;

struct RunningBrowser {
    child: Child,
    cdp: Arc<CdpClient>,
}

/// Options for opening a new server-hosted browser tab.
#[derive(Debug, Clone)]
pub struct OpenTabOptions {
    pub thread_id: String,
    pub url: Option<String>,
    pub viewport: PreviewViewportSetting,
    pub color_scheme: String,
    pub zoom_factor: f64,
    pub profile_id: Option<String>,
    pub reveal: bool,
    pub initial_owner: TabControlOwner,
    pub automation_owner: Option<String>,
}

/// Daemon-wide coordinator for headless Chromium and all thread preview tabs.
pub struct BrowserManager {
    data_dir: PathBuf,
    server_epoch: String,
    revision: Arc<AtomicU64>,
    runtime: AsyncMutex<Option<RunningBrowser>>,
    tabs_by_thread: Mutex<HashMap<String, Vec<Arc<BrowserTab>>>>,
    profiles: Mutex<Vec<BrowserProfileInfo>>,
    default_profile_id: Mutex<String>,
    events_tx: broadcast::Sender<PreviewEvent>,
}

impl std::fmt::Debug for BrowserManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserManager")
            .field("server_epoch", &self.server_epoch)
            .field("open_tabs", &self.total_tab_count())
            .finish_non_exhaustive()
    }
}

impl BrowserManager {
    /// Creates a new `BrowserManager` rooted at `data_dir`. Chromium is not spawned until the
    /// first tab is opened.
    pub fn new(data_dir: PathBuf) -> Arc<Self> {
        let (events_tx, _) = broadcast::channel(PREVIEW_EVENT_CHANNEL_CAPACITY);
        let default_profiles = vec![
            BrowserProfileInfo {
                id: DEFAULT_PROFILE_ID.to_string(),
                name: "Default".to_string(),
                incognito: Some(false),
            },
            BrowserProfileInfo {
                id: INCOGNITO_PROFILE_ID.to_string(),
                name: "Incognito".to_string(),
                incognito: Some(true),
            },
        ];
        Arc::new(Self {
            data_dir,
            server_epoch: format!("kingscode-{}", Uuid::new_v4()),
            revision: Arc::new(AtomicU64::new(0)),
            runtime: AsyncMutex::new(None),
            tabs_by_thread: Mutex::new(HashMap::new()),
            profiles: Mutex::new(default_profiles),
            default_profile_id: Mutex::new(DEFAULT_PROFILE_ID.to_string()),
            events_tx,
        })
    }

    /// Returns whether a Chromium binary is already installed locally (fast non-blocking check).
    pub fn has_local_browser(&self) -> bool {
        discover_local_browser(&self.data_dir).is_some()
    }

    /// Server epoch shared between `preview.list` and `preview.subscribe`.
    pub fn server_epoch(&self) -> &str {
        &self.server_epoch
    }

    /// Subscribes to `PreviewEvent` updates across all threads.
    pub fn subscribe_events(&self) -> broadcast::Receiver<PreviewEvent> {
        self.events_tx.subscribe()
    }

    /// Lists all configured browser profiles and the default profile id.
    pub fn profiles(&self) -> (Vec<BrowserProfileInfo>, String) {
        let list = self.profiles.lock().clone();
        let default_id = self.default_profile_id.lock().clone();
        (list, default_id)
    }

    /// Updates reported browser profiles from the UI.
    pub fn report_profiles(&self, profiles: Vec<BrowserProfileInfo>, default_profile_id: String) {
        if !profiles.is_empty() {
            *self.profiles.lock() = profiles;
        }
        if !default_profile_id.trim().is_empty() {
            *self.default_profile_id.lock() = default_profile_id;
        }
    }

    /// Resolves a profile id or display name to a canonical profile id.
    pub fn resolve_profile_id(&self, raw: Option<&str>) -> String {
        let Some(input) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return self.default_profile_id.lock().clone();
        };
        let guard = self.profiles.lock();
        if let Some(found) = guard
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(input) || p.name.eq_ignore_ascii_case(input))
        {
            return found.id.clone();
        }
        sanitize_profile_id(input)
    }

    fn next_revision(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn total_tab_count(&self) -> usize {
        self.tabs_by_thread.lock().values().map(Vec::len).sum()
    }

    /// Lists all open tabs for `thread_id` with current epoch and revision.
    pub fn list_tabs(&self, thread_id: &str) -> PreviewListResult {
        let tabs = self.thread_tabs(thread_id);
        let sessions = tabs.iter().map(|tab| tab.snapshot()).collect();
        PreviewListResult {
            sessions,
            server_epoch: self.server_epoch.clone(),
            revision: self.revision.load(Ordering::SeqCst),
        }
    }

    /// Returns all live `BrowserTab` handles belonging to `thread_id`.
    pub fn thread_tabs(&self, thread_id: &str) -> Vec<Arc<BrowserTab>> {
        match self.tabs_by_thread.lock().get(thread_id) {
            Some(list) => list.clone(),
            None => Vec::new(),
        }
    }

    /// Looks up a specific tab for `(thread_id, tab_id)`.
    pub fn get_tab(&self, thread_id: &str, tab_id: &str) -> Option<Arc<BrowserTab>> {
        self.tabs_by_thread
            .lock()
            .get(thread_id)
            .and_then(|list| list.iter().find(|t| t.tab_id == tab_id).cloned())
    }

    /// Resolves an optional `tab_id` for agent automation:
    /// - If `tab_id` is given, looks it up strictly.
    /// - If omitted and the thread has 1 tab, returns it.
    /// - If omitted and the thread has multiple tabs, picks the sole tab owned by `caller_id` or
    ///   returns `AmbiguousTab`.
    pub fn resolve_tab_for_agent(
        &self,
        thread_id: &str,
        tab_id: Option<&str>,
        caller_id: &str,
    ) -> Result<Arc<BrowserTab>, BrowserError> {
        if let Some(id) = tab_id {
            return match self.get_tab(thread_id, id) {
                Some(tab) => Ok(tab),
                None => Err(BrowserError::TabNotFound(id.to_string())),
            };
        }
        let tabs = self.thread_tabs(thread_id);
        if tabs.is_empty() {
            return Err(BrowserError::NoActiveTab);
        }
        if tabs.len() == 1 {
            return match tabs.into_iter().next() {
                Some(tab) => Ok(tab),
                None => Err(BrowserError::NoActiveTab),
            };
        }
        let owned: Vec<Arc<BrowserTab>> = tabs
            .into_iter()
            .filter(|tab| {
                let (_, _, automation_owner, _, _) = tab.control_state();
                automation_owner.as_deref() == Some(caller_id)
            })
            .collect();
        if owned.len() == 1 {
            return match owned.into_iter().next() {
                Some(tab) => Ok(tab),
                None => Err(BrowserError::AmbiguousTab),
            };
        }
        Err(BrowserError::AmbiguousTab)
    }

    /// Ensures the daemon's headless Chromium instance is running and returns its `CdpClient`.
    async fn ensure_cdp(&self) -> Result<Arc<CdpClient>, BrowserError> {
        let mut guard = self.runtime.lock().await;
        if let Some(running) = guard.as_mut() {
            let exited = matches!(running.child.try_wait(), Ok(Some(_)));
            if !exited && running.cdp.is_alive() {
                return Ok(Arc::clone(&running.cdp));
            }
            let _ = running.child.kill().await;
            running.cdp.close();
            *guard = None;
        }

        let binary = match ensure_browser_binary(&self.data_dir).await {
            Ok(b) => b,
            Err(err) => return Err(BrowserError::Unavailable(err.to_string())),
        };
        let profile_dir = self
            .data_dir
            .join("browser")
            .join("profiles")
            .join(DEFAULT_PROFILE_ID);
        let downloads_dir = self.data_dir.join("browser").join("downloads");
        if let Err(err) = tokio::fs::create_dir_all(&profile_dir).await {
            return Err(BrowserError::Unavailable(format!(
                "failed to create browser profile dir: {err}"
            )));
        }
        if let Err(err) = tokio::fs::create_dir_all(&downloads_dir).await {
            return Err(BrowserError::Unavailable(format!(
                "failed to create browser downloads dir: {err}"
            )));
        }

        let (mut child, ws_url) = match spawn_chromium(&binary, &profile_dir).await {
            Ok(pair) => pair,
            Err(err) => return Err(err),
        };

        let cdp = match CdpClient::connect(&ws_url).await {
            Ok(client) => client,
            Err(err) => {
                let _ = child.kill().await;
                return Err(BrowserError::Unavailable(err.to_string()));
            }
        };

        let _ = cdp
            .send(
                None,
                "Browser.setDownloadBehavior",
                json!({
                    "behavior": "allowAndName",
                    "downloadPath": downloads_dir.to_string_lossy(),
                    "eventsEnabled": true,
                }),
            )
            .await;

        *guard = Some(RunningBrowser {
            child,
            cdp: Arc::clone(&cdp),
        });
        Ok(cdp)
    }

    /// Opens a new server-hosted tab in `thread_id`, optionally navigating to `url`.
    pub async fn open_tab(
        self: &Arc<Self>,
        options: OpenTabOptions,
    ) -> Result<(Arc<BrowserTab>, PreviewSessionSnapshot), BrowserError> {
        let normalized_url = match &options.url {
            Some(raw) => match normalize_preview_url(raw) {
                Ok(u) => Some(u),
                Err(err) => return Err(BrowserError::InvalidUrl(err.to_string())),
            },
            None => None,
        };

        if self.total_tab_count() >= MAX_OPEN_TABS {
            return Err(BrowserError::TabLimitReached(MAX_OPEN_TABS));
        }

        let cdp = match self.ensure_cdp().await {
            Ok(c) => c,
            Err(err) => return Err(err),
        };

        let profile_id = self.resolve_profile_id(options.profile_id.as_deref());
        let is_incognito = profile_id.eq_ignore_ascii_case(INCOGNITO_PROFILE_ID)
            || self
                .profiles
                .lock()
                .iter()
                .any(|p| p.id == profile_id && p.incognito == Some(true));

        let browser_context_id = if is_incognito {
            match cdp
                .send(
                    None,
                    "Target.createBrowserContext",
                    json!({ "disposeOnDetach": true }),
                )
                .await
            {
                Ok(val) => val
                    .get("browserContextId")
                    .and_then(Value::as_str)
                    .map(String::from),
                Err(err) => {
                    warn!(error = %err, "failed to create incognito browser context");
                    None
                }
            }
        } else {
            None
        };

        let mut create_params = json!({ "url": "about:blank" });
        if let Some(ctx_id) = &browser_context_id
            && let Some(obj) = create_params.as_object_mut()
        {
            obj.insert("browserContextId".to_string(), json!(ctx_id));
        }

        let target_res = match cdp.send(None, "Target.createTarget", create_params).await {
            Ok(val) => val,
            Err(err) => return Err(BrowserError::Cdp(err.to_string())),
        };
        let Some(target_id) = target_res
            .get("targetId")
            .and_then(Value::as_str)
            .map(String::from)
        else {
            return Err(BrowserError::Cdp(
                "Target.createTarget returned no targetId".to_string(),
            ));
        };

        let attach_res = match cdp
            .send(
                None,
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
            )
            .await
        {
            Ok(val) => val,
            Err(err) => {
                let _ = cdp
                    .send(None, "Target.closeTarget", json!({ "targetId": target_id }))
                    .await;
                return Err(BrowserError::Cdp(err.to_string()));
            }
        };
        let Some(session_id) = attach_res
            .get("sessionId")
            .and_then(Value::as_str)
            .map(String::from)
        else {
            let _ = cdp
                .send(None, "Target.closeTarget", json!({ "targetId": target_id }))
                .await;
            return Err(BrowserError::Cdp(
                "Target.attachToTarget returned no sessionId".to_string(),
            ));
        };

        let tab_id = format!("tab-{}", Uuid::new_v4());
        let downloads_dir = self.data_dir.join("browser").join("downloads");
        let manager_weak = Arc::downgrade(self);
        let on_snapshot_change = Arc::new(move |snap: PreviewSessionSnapshot, is_resize: bool| {
            let Some(manager) = manager_weak.upgrade() else {
                return;
            };
            manager.emit_snapshot_event(snap, is_resize, None);
        });

        let tab = match BrowserTab::create(NewBrowserTabParams {
            tab_id: tab_id.clone(),
            thread_id: options.thread_id.clone(),
            profile_id,
            opener_tab_id: None,
            target_id,
            session_id,
            browser_context_id,
            downloads_dir,
            viewport: options.viewport,
            color_scheme: options.color_scheme,
            zoom_factor: options.zoom_factor,
            reveal: options.reveal,
            initial_owner: options.initial_owner,
            automation_owner: options.automation_owner,
            cdp,
            on_snapshot_change,
        })
        .await
        {
            Ok(t) => t,
            Err(err) => return Err(err),
        };

        {
            let mut guard = self.tabs_by_thread.lock();
            guard
                .entry(options.thread_id.clone())
                .or_default()
                .push(Arc::clone(&tab));
        }

        let initial_snapshot = tab.snapshot();
        let rev = self.next_revision();
        let _ = self.events_tx.send(PreviewEvent::Opened {
            thread_id: options.thread_id.clone(),
            tab_id: tab_id.clone(),
            created_at: initial_snapshot.updated_at.clone(),
            server_epoch: self.server_epoch.clone(),
            revision: rev,
            snapshot: initial_snapshot.clone(),
        });

        if let Some(url) = normalized_url {
            match tab.navigate(&url, "load", None).await {
                Ok(after_nav) => return Ok((tab, after_nav)),
                Err(err) => {
                    warn!(tab_id = %tab_id, error = %err, "initial navigation failed");
                    let snap = tab.snapshot();
                    return Ok((tab, snap));
                }
            }
        }

        Ok((tab, initial_snapshot))
    }

    fn emit_snapshot_event(
        &self,
        snapshot: PreviewSessionSnapshot,
        is_resize: bool,
        request: Option<PreviewResizeEventRequest>,
    ) {
        let rev = self.next_revision();
        let event = if is_resize {
            PreviewEvent::Resized {
                thread_id: snapshot.thread_id.clone(),
                tab_id: snapshot.tab_id.clone(),
                created_at: snapshot.updated_at.clone(),
                server_epoch: self.server_epoch.clone(),
                revision: rev,
                snapshot,
                request,
            }
        } else if let PreviewNavStatus::LoadFailed {
            url,
            title,
            code,
            description,
            download,
        } = &snapshot.nav_status
        {
            PreviewEvent::Failed {
                thread_id: snapshot.thread_id.clone(),
                tab_id: snapshot.tab_id.clone(),
                created_at: snapshot.updated_at.clone(),
                server_epoch: self.server_epoch.clone(),
                revision: rev,
                url: url.clone(),
                title: title.clone(),
                code: *code,
                description: description.clone(),
                download: download.clone(),
            }
        } else {
            PreviewEvent::Navigated {
                thread_id: snapshot.thread_id.clone(),
                tab_id: snapshot.tab_id.clone(),
                created_at: snapshot.updated_at.clone(),
                server_epoch: self.server_epoch.clone(),
                revision: rev,
                snapshot,
            }
        };
        let _ = self.events_tx.send(event);
    }

    /// Resizes a tab and returns the updated snapshot.
    pub async fn resize_tab(
        &self,
        thread_id: &str,
        tab_id: &str,
        viewport: PreviewViewportSetting,
    ) -> Result<PreviewSessionSnapshot, BrowserError> {
        let Some(tab) = self.get_tab(thread_id, tab_id) else {
            return Err(BrowserError::TabNotFound(tab_id.to_string()));
        };
        match tab.set_viewport(viewport).await {
            Ok((snap, _)) => Ok(snap),
            Err(err) => Err(err),
        }
    }

    /// Adjusts color scheme, zoom, hard reload, or browsing data clear on a tab.
    pub async fn adjust_tab(
        &self,
        thread_id: &str,
        tab_id: &str,
        color_scheme: Option<&str>,
        zoom_factor: Option<f64>,
        hard_reload: bool,
        clear: Option<&str>,
    ) -> Result<PreviewSessionSnapshot, BrowserError> {
        let Some(tab) = self.get_tab(thread_id, tab_id) else {
            return Err(BrowserError::TabNotFound(tab_id.to_string()));
        };
        if let Some(scheme) = color_scheme
            && let Err(err) = tab.set_color_scheme(scheme).await
        {
            return Err(err);
        }
        if let Some(zoom) = zoom_factor
            && let Err(err) = tab.set_zoom_factor(zoom).await
        {
            return Err(err);
        }
        if let Some(target) = clear
            && let Err(err) = tab.clear_browsing_data(target).await
        {
            return Err(err);
        }
        if hard_reload && let Err(err) = tab.reload(true).await {
            return Err(err);
        }
        Ok(tab.snapshot())
    }

    /// Closes one tab (`tab_id: Some(...)`) or all tabs for `thread_id` (`tab_id: None`).
    pub async fn close_tabs(&self, thread_id: &str, tab_id: Option<&str>) {
        let to_close: Vec<Arc<BrowserTab>> = {
            let mut guard = self.tabs_by_thread.lock();
            match tab_id {
                Some(id) => {
                    let Some(list) = guard.get_mut(thread_id) else {
                        return;
                    };
                    let mut removed = Vec::new();
                    list.retain(|tab| {
                        if tab.tab_id == id {
                            removed.push(Arc::clone(tab));
                            false
                        } else {
                            true
                        }
                    });
                    if list.is_empty() {
                        guard.remove(thread_id);
                    }
                    removed
                }
                None => match guard.remove(thread_id) {
                    Some(list) => list,
                    None => Vec::new(),
                },
            }
        };

        for tab in to_close {
            tab.close().await;
            let rev = self.next_revision();
            let _ = self.events_tx.send(PreviewEvent::Closed {
                thread_id: thread_id.to_string(),
                tab_id: tab.tab_id.clone(),
                created_at: now_iso_utc(),
                server_epoch: self.server_epoch.clone(),
                revision: rev,
            });
        }
    }

    /// Clears cookies and cache across active browser sessions for `profile_id`.
    pub async fn clear_profile(&self, profile_id: &str) -> Result<(), BrowserError> {
        let tabs: Vec<Arc<BrowserTab>> = self
            .tabs_by_thread
            .lock()
            .values()
            .flatten()
            .filter(|tab| tab.profile_id == profile_id)
            .cloned()
            .collect();
        for tab in tabs {
            let _ = tab.clear_browsing_data("cookies").await;
            let _ = tab.clear_browsing_data("cache").await;
        }
        Ok(())
    }

    /// Closes all tabs and terminates the headless Chromium child process.
    pub async fn shutdown(&self) {
        let all_tabs: Vec<Arc<BrowserTab>> = {
            let mut guard = self.tabs_by_thread.lock();
            guard.drain().flat_map(|(_, v)| v).collect()
        };
        for tab in all_tabs {
            tab.close().await;
        }
        let mut guard = self.runtime.lock().await;
        if let Some(mut running) = guard.take() {
            running.cdp.close();
            let _ = running.child.kill().await;
            let _ = running.child.wait().await;
        }
    }
}

fn sanitize_profile_id(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(48)
        .collect();
    if cleaned.is_empty() {
        DEFAULT_PROFILE_ID.to_string()
    } else {
        cleaned
    }
}

async fn spawn_chromium(
    binary: &ResolvedBrowserBinary,
    user_data_dir: &Path,
) -> Result<(Child, String), BrowserError> {
    let mut cmd = Command::new(&binary.path);
    if !binary.is_headless_shell {
        cmd.arg("--headless=new");
    }
    cmd.args([
        "--remote-debugging-address=127.0.0.1",
        "--remote-debugging-port=0",
        "--disable-gpu",
        "--disable-dev-shm-usage",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-sync",
        "--disable-extensions",
        "--disable-component-update",
        "--disable-popup-blocking",
        "--mute-audio",
        "--hide-scrollbars",
        "--window-size=1280,800",
    ]);
    if std::env::var("KINGSCODE_SERVER_BROWSER_SANDBOX").as_deref() == Ok("0") {
        cmd.arg("--no-sandbox");
    }
    cmd.arg(format!("--user-data-dir={}", user_data_dir.display()));
    cmd.arg("about:blank");

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return Err(BrowserError::Unavailable(format!(
                "failed to launch {}: {err}",
                binary.path.display()
            )));
        }
    };

    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill().await;
        return Err(BrowserError::Unavailable(
            "Chromium stderr pipe unavailable".to_string(),
        ));
    };

    let ws_url = match read_devtools_ws_url(stderr).await {
        Ok(url) => url,
        Err(err) => {
            let _ = child.kill().await;
            return Err(err);
        }
    };

    info!(binary = %binary.path.display(), "headless Chromium ready for server browser");
    Ok((child, ws_url))
}

async fn read_devtools_ws_url(stderr: tokio::process::ChildStderr) -> Result<String, BrowserError> {
    let mut reader = BufReader::new(stderr).lines();
    let deadline = tokio::time::Instant::now() + CHROMIUM_STARTUP_TIMEOUT;
    let mut recent_lines = Vec::new();

    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(BrowserError::Unavailable(format!(
                "timed out waiting for Chromium DevTools endpoint (stderr: {})",
                recent_lines.join(" | ")
            )));
        }
        match tokio::time::timeout(remaining, reader.next_line()).await {
            Ok(Ok(Some(line))) => {
                if let Some(pos) = line.find("DevTools listening on ") {
                    let prefix_len = "DevTools listening on ".len();
                    if let Some(url) = line.get(pos + prefix_len..) {
                        let trimmed = url.trim();
                        if trimmed.starts_with("ws://") {
                            // Keep draining stderr in the background so Chromium never blocks on a full pipe.
                            tokio::spawn(async move {
                                while let Ok(Some(extra)) = reader.next_line().await {
                                    debug!(chromium_stderr = %extra, "chromium stderr");
                                }
                            });
                            return Ok(trimmed.to_string());
                        }
                    }
                }
                if recent_lines.len() < 8 {
                    recent_lines.push(line);
                }
            }
            Ok(Ok(None)) => {
                return Err(BrowserError::Unavailable(format!(
                    "Chromium exited before exposing DevTools (stderr: {})",
                    recent_lines.join(" | ")
                )));
            }
            Ok(Err(err)) => {
                return Err(BrowserError::Unavailable(format!(
                    "failed reading Chromium stderr: {err}"
                )));
            }
            Err(_) => {
                return Err(BrowserError::Unavailable(format!(
                    "timed out waiting for Chromium DevTools endpoint (stderr: {})",
                    recent_lines.join(" | ")
                )));
            }
        }
    }
}
