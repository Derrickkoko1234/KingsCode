//! Transparent, click-through visual agent cursor overlay for desktop computer use.
//!
//! Displays a dedicated pointer, click ripple, and agent badge at the screen coordinates of every
//! action (including accessibility `AXPress`/`AXFocused` calls that do not move the real mouse).
//! Active on macOS and Windows only; Linux is a no-op because Wayland forbids programmatic window
//! positioning and X11 `translate_coordinates` checks bounding rectangles.

use std::sync::Arc;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::time::Duration;

#[cfg(any(target_os = "macos", target_os = "windows"))]
use kingscode_computer::CursorActionKind;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use kingscode_daemon::computer_use::ComputerUseCursor;
use kingscode_daemon::DaemonHandle;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use tauri::webview::NewWindowResponse;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

pub(crate) const WINDOW_LABEL: &str = "computer-use-cursor";

/// Size of the transparent cursor overlay window in logical pixels.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const WINDOW_WIDTH: f64 = 220.0;
#[cfg(any(target_os = "macos", target_os = "windows"))]
const WINDOW_HEIGHT: f64 = 88.0;
/// Position of the cursor tip and ripple center inside `computer-cursor.html` (logical pixels).
#[cfg(any(target_os = "macos", target_os = "windows", test))]
const HOTSPOT_X: f64 = 28.0;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
const HOTSPOT_Y: f64 = 28.0;
/// Smooth glide step count and frame interval between distinct targets.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
const GLIDE_STEPS: usize = 7;
#[cfg(any(target_os = "macos", target_os = "windows"))]
const GLIDE_STEP_INTERVAL: Duration = Duration::from_millis(14);
/// Skip gliding when the target is already within this many screen units.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const MIN_GLIDE_DISTANCE: f64 = 4.0;
/// Maximum displayed length for the agent name inside the cursor pill badge.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
const MAX_AGENT_BADGE_CHARS: usize = 20;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) async fn start(_app: tauri::AppHandle, _daemon: Arc<DaemonHandle>) {}

/// Subscribes to live computer-use activity and cursor cues, lazily warming a single click-through
/// overlay window while active and hiding it immediately when idle or stopped.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) async fn start(app: tauri::AppHandle, daemon: Arc<DaemonHandle>) {
    let state = daemon.state();
    let mut activity = state.computer_use.subscribe_activity();
    let mut cursor_rx = state.computer_use.subscribe_cursor();
    let page_loaded = Arc::new(AtomicBool::new(false));
    let mut is_visible = false;
    let mut current_pos: Option<(f64, f64)> = None;
    let mut last_seq: u64 = 0;

    if activity.borrow().is_some() {
        ensure_cursor_window(&app, state, Arc::clone(&page_loaded));
    }

    loop {
        tokio::select! {
            changed = activity.changed() => {
                if changed.is_err() {
                    break;
                }
                if activity.borrow_and_update().is_some() {
                    ensure_cursor_window(&app, state, Arc::clone(&page_loaded));
                } else {
                    current_pos = None;
                    is_visible = false;
                    hide_cursor_window(&app);
                }
            }
            changed = cursor_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                let next_cursor = cursor_rx.borrow_and_update().clone();
                let Some(next_cursor) = next_cursor else {
                    current_pos = None;
                    is_visible = false;
                    hide_cursor_window(&app);
                    continue;
                };
                if activity.borrow().is_none() || next_cursor.seq == last_seq {
                    continue;
                }
                last_seq = next_cursor.seq;
                ensure_cursor_window(&app, state, Arc::clone(&page_loaded));
                let target = (next_cursor.x, next_cursor.y);
                let should_glide = next_cursor.kind != CursorActionKind::DragMove
                    && current_pos.is_some_and(|from| distance(from, target) > MIN_GLIDE_DISTANCE);
                let mut interrupted = false;

                if should_glide
                    && let Some(from) = current_pos
                {
                    let points = glide_points(from, target, GLIDE_STEPS);
                    // Glide through intermediate points; the final point is positioned below
                    // right before triggering the click ripple.
                    let intermediate_count = points.len().saturating_sub(1);
                    for (px, py) in points.into_iter().take(intermediate_count) {
                        if !position_and_ensure_visible(&app, px, py, &mut is_visible) {
                            break;
                        }
                        current_pos = Some((px, py));
                        loop {
                            tokio::select! {
                                _ = tokio::time::sleep(GLIDE_STEP_INTERVAL) => {
                                    break;
                                }
                                res = cursor_rx.changed() => {
                                    if res.is_err() {
                                        return;
                                    }
                                    // Re-mark so the outer loop processes the new cue instead of
                                    // waiting for a subsequent change.
                                    cursor_rx.mark_changed();
                                    interrupted = true;
                                    break;
                                }
                                res = activity.changed() => {
                                    if res.is_err() {
                                        return;
                                    }
                                    if activity.borrow_and_update().is_none() {
                                        current_pos = None;
                                        is_visible = false;
                                        hide_cursor_window(&app);
                                        interrupted = true;
                                        break;
                                    }
                                    // Still active (e.g. switched apps); continue gliding cleanly.
                                }
                            }
                        }
                        if interrupted {
                            break;
                        }
                    }
                }

                if interrupted || activity.borrow().is_none() {
                    continue;
                }

                if position_and_ensure_visible(&app, target.0, target.1, &mut is_visible) {
                    current_pos = Some(target);
                    if page_loaded.load(Ordering::SeqCst) {
                        apply_cursor_visual(&app, &next_cursor);
                    }
                }
            }
        }
    }
    hide_cursor_window(&app);
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn ease_out_cubic(t: f64) -> f64 {
    let clamped = t.clamp(0.0, 1.0);
    1.0 - (1.0 - clamped).powi(3)
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn glide_points(from: (f64, f64), to: (f64, f64), steps: usize) -> Vec<(f64, f64)> {
    let count = steps.max(1);
    let mut points = Vec::with_capacity(count);
    for step in 1..=count {
        let t = ease_out_cubic(step as f64 / count as f64);
        points.push((
            from.0 + (to.0 - from.0) * t,
            from.1 + (to.1 - from.1) * t,
        ));
    }
    points
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn distance(a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    (dx * dx + dy * dy).sqrt()
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn window_origin_for_hotspot(x: f64, y: f64, hotspot_scale: f64) -> (f64, f64) {
    (x - HOTSPOT_X * hotspot_scale, y - HOTSPOT_Y * hotspot_scale)
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn sanitize_cursor_agent_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let single = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.is_empty() {
        return "Agent".to_string();
    }
    if single.chars().count() > MAX_AGENT_BADGE_CHARS {
        let mut short: String = single.chars().take(MAX_AGENT_BADGE_CHARS).collect();
        short.push('…');
        short
    } else {
        single
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn cursor_kind_name(kind: kingscode_computer::CursorActionKind) -> &'static str {
    match kind {
        kingscode_computer::CursorActionKind::Click => "click",
        kingscode_computer::CursorActionKind::DoubleClick => "doubleClick",
        kingscode_computer::CursorActionKind::RightClick => "rightClick",
        kingscode_computer::CursorActionKind::DragStart => "dragStart",
        kingscode_computer::CursorActionKind::DragMove => "dragMove",
        kingscode_computer::CursorActionKind::DragEnd => "dragEnd",
        kingscode_computer::CursorActionKind::Scroll => "scroll",
        kingscode_computer::CursorActionKind::Focus => "focus",
        kingscode_computer::CursorActionKind::Type => "type",
    }
}

/// Initialization script injected into `computer-cursor.html` (avoiding inline `<script>` tags
/// so the page complies with Tauri's strict `script-src 'self'` CSP).
#[cfg(any(target_os = "macos", target_os = "windows"))]
const CURSOR_INIT_SCRIPT: &str = r##"
(() => {
  const ACCENTS = {
    click: "#38bdf8",
    doubleClick: "#38bdf8",
    rightClick: "#f59e0b",
    dragStart: "#818cf8",
    dragMove: "#818cf8",
    dragEnd: "#818cf8",
    scroll: "#22d3ee",
    focus: "#a78bfa",
    type: "#a78bfa",
  };
  const TAGS = {
    click: "",
    doubleClick: "2x",
    rightClick: "Right",
    dragStart: "Drag",
    dragMove: "Drag",
    dragEnd: "",
    scroll: "Scroll",
    focus: "Focus",
    type: "Type",
  };
  window.__kcCursor = (agent, kind) => {
    const accent = ACCENTS[kind] || "#38bdf8";
    document.documentElement.style.setProperty("--accent", accent);
    const agentEl = document.getElementById("agent");
    if (agentEl) agentEl.textContent = agent || "Agent";
    const tagEl = document.getElementById("tag");
    if (tagEl) tagEl.textContent = TAGS[kind] ?? "";

    const r1 = document.getElementById("r1");
    const r2 = document.getElementById("r2");
    const pointer = document.getElementById("pointer");
    if (!r1 || !r2 || !pointer) return;

    r1.classList.remove("pulse", "hold");
    r2.classList.remove("pulse-second");
    pointer.classList.remove("press");
    void r1.offsetWidth;

    if (kind === "dragStart" || kind === "dragMove") {
      r1.classList.add("hold");
    } else if (kind === "doubleClick") {
      r1.classList.add("pulse");
      r2.classList.add("pulse-second");
      pointer.classList.add("press");
    } else if (kind !== "dragEnd") {
      r1.classList.add("pulse");
      if (kind === "click" || kind === "rightClick") {
        pointer.classList.add("press");
      }
    }
  };
  window.addEventListener("DOMContentLoaded", () => {
    location.href = "https://kingscode-cursor-ready.invalid/";
  }, { once: true });
})();
"##;

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn ensure_cursor_window(
    app: &tauri::AppHandle,
    state: &Arc<kingscode_daemon::DaemonState>,
    page_loaded: Arc<AtomicBool>,
) {
    if app.get_webview_window(WINDOW_LABEL).is_some() {
        return;
    }
    page_loaded.store(false, Ordering::SeqCst);
    let state_for_nav = Arc::clone(state);
    let app_for_nav = app.clone();
    let loaded_for_nav = Arc::clone(&page_loaded);
    let builder = WebviewWindowBuilder::new(
        app,
        WINDOW_LABEL,
        WebviewUrl::App("computer-cursor.html".into()),
    )
    .title("KingsCode computer cursor")
    .inner_size(WINDOW_WIDTH, WINDOW_HEIGHT)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .closable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .focusable(false)
    .visible(false)
    .initialization_script(CURSOR_INIT_SCRIPT)
    .on_new_window(|_url, _features| NewWindowResponse::Deny)
    .on_navigation(move |url| {
        if url.host_str() == Some("kingscode-cursor-ready.invalid") {
            loaded_for_nav.store(true, Ordering::SeqCst);
            let latest = state_for_nav.computer_use.subscribe_cursor().borrow().clone();
            if let Some(cursor) = latest {
                let app_handle = app_for_nav.clone();
                tauri::async_runtime::spawn(async move {
                    apply_cursor_visual(&app_handle, &cursor);
                });
            }
            return false;
        }
        url.path() == "/computer-cursor.html"
            && super::navigation::is_allowed_navigation_url(url, cfg!(debug_assertions))
    });
    match builder.build() {
        Ok(window) => {
            if let Err(err) = window.set_ignore_cursor_events(true) {
                tracing::warn!(error = %err, "could not make visual cursor click-through");
            }
            #[cfg(target_os = "macos")]
            configure_macos_overlay(&window);
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not create visual cursor overlay window");
        }
    }
}

/// Applies macOS overlay window properties on the main thread: click-through, floating above open
/// menus, excluded from screen sharing/capture, and visible across all Spaces / fullscreen apps.
#[cfg(target_os = "macos")]
fn configure_macos_overlay(window: &tauri::WebviewWindow) {
    let window_for_main = window.clone();
    let _ = window.run_on_main_thread(move || {
        use objc2_app_kit::{
            NSPopUpMenuWindowLevel, NSWindow, NSWindowCollectionBehavior, NSWindowSharingType,
        };

        let Ok(ptr) = window_for_main.ns_window() else {
            return;
        };
        if ptr.is_null() {
            return;
        }
        // SAFETY: `ns_window()` returns a valid `NSWindow` pointer owned by Tauri, accessed here
        // on the AppKit main thread.
        let ns_window = unsafe { &*(ptr.cast::<NSWindow>()) };
        ns_window.setIgnoresMouseEvents(true);
        ns_window.setHasShadow(false);
        ns_window.setLevel(NSPopUpMenuWindowLevel);
        ns_window.setSharingType(NSWindowSharingType::None);
        ns_window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
    });
}

/// Moves the overlay so its cursor tip aligns with `(x, y)` and shows it if currently hidden.
/// Click-through mode is configured once at window creation; `.focusable(false)` keeps `show()`
/// from stealing keyboard focus on macOS and Windows.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn position_and_ensure_visible(
    app: &tauri::AppHandle,
    x: f64,
    y: f64,
    is_visible: &mut bool,
) -> bool {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    {
        let (ox, oy) = window_origin_for_hotspot(x, y, 1.0);
        if window
            .set_position(tauri::LogicalPosition::new(ox, oy))
            .is_err()
        {
            return false;
        }
    }
    #[cfg(target_os = "windows")]
    {
        let current_scale = match window.scale_factor() {
            Ok(scale) if scale.is_finite() && scale > 0.0 => scale,
            _ => 1.0,
        };
        let target_scale = match app.monitor_from_point(x, y) {
            Ok(Some(monitor))
                if monitor.scale_factor().is_finite() && monitor.scale_factor() > 0.0 =>
            {
                monitor.scale_factor()
            }
            _ => current_scale,
        };
        let (ox, oy) = window_origin_for_hotspot(x, y, target_scale);
        let pos = tauri::PhysicalPosition::new(ox.round() as i32, oy.round() as i32);
        if window.set_position(pos).is_err() {
            return false;
        }
        // Re-apply once after crossing between monitors with different DPI scales so Windows
        // settles at the exact target hotspot coordinates.
        if (target_scale - current_scale).abs() > f64::EPSILON {
            let _ = window.set_position(pos);
        }
    }
    if !*is_visible {
        if window.show().is_err() {
            return false;
        }
        *is_visible = true;
    }
    true
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn apply_cursor_visual(app: &tauri::AppHandle, cursor: &ComputerUseCursor) {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        return;
    };
    let agent = sanitize_cursor_agent_name(&cursor.agent_name);
    let kind = cursor_kind_name(cursor.kind);
    let script = format!(
        r#"(() => {{ if (typeof window.__kcCursor === "function") window.__kcCursor({}, {}); }})()"#,
        serde_json::Value::String(agent),
        serde_json::Value::String(kind.to_string()),
    );
    let _ = window.eval(&script);
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn hide_cursor_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        let _ = window.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glide_points_ease_smoothly_and_land_exactly_on_target() {
        let points = glide_points((100.0, 200.0), (300.0, 400.0), GLIDE_STEPS);
        assert_eq!(points.len(), GLIDE_STEPS);
        assert_eq!(points.last().copied(), Some((300.0, 400.0)));
        // Ease-out cubic makes more progress in the first step than in the last step.
        if let (Some(first), Some(prev), Some(last)) = (
            points.first().copied(),
            points.get(GLIDE_STEPS - 2).copied(),
            points.last().copied(),
        ) {
            assert!((first.0 - 100.0) > (last.0 - prev.0));
        } else {
            panic!("glide_points must produce GLIDE_STEPS entries");
        }
    }

    #[test]
    fn hotspot_origin_offsets_by_scaled_hotspot() {
        assert_eq!(
            window_origin_for_hotspot(500.0, 300.0, 1.0),
            (500.0 - HOTSPOT_X, 300.0 - HOTSPOT_Y)
        );
        assert_eq!(
            window_origin_for_hotspot(500.0, 300.0, 2.0),
            (500.0 - HOTSPOT_X * 2.0, 300.0 - HOTSPOT_Y * 2.0)
        );
    }

    #[test]
    fn agent_badge_sanitizes_control_chars_and_truncates() {
        assert_eq!(sanitize_cursor_agent_name("  \n\t "), "Agent");
        let long = sanitize_cursor_agent_name("Claude\nOpus 5.5 Very Long Display Name");
        assert!(!long.contains('\n'));
        assert!(long.ends_with('…'));
        assert_eq!(long.chars().count(), MAX_AGENT_BADGE_CHARS + 1);
    }
}
