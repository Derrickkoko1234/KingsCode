//! Show the Stop control before the daemon may capture a window or send input.

use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kingscode_daemon::{DaemonHandle, DaemonState};
use kingscode_protocol::ComputerUseActivity;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

pub(crate) const WINDOW_LABEL: &str = "computer-use-stop";
/// How long to wait for the previous Stop bar to close before showing the next.
const DISMISS_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "CTRL+ALT+CMD+Period"
} else {
    "CTRL+ALT+SHIFT+Period"
};

/// Reserve the shortcut and passive double-Escape monitor only while the agent is using the
/// computer. Keeps a single Stop bar WebView alive and hides/reuses it across calls so switching
/// apps or updating the live step label does not pay a full WKWebView teardown/rebuild.
pub(crate) async fn start(app: tauri::AppHandle, daemon: Arc<DaemonHandle>) {
    let state = daemon.state();
    let mut activity = state.computer_use.subscribe_activity();
    let mut step_label = state.computer_use.subscribe_step_label();
    let mut registered = None;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let mut double_esc: Option<kingscode_computer::DoubleEscGuard> = None;
    let mut active_activity: Option<ComputerUseActivity> = None;
    let page_loaded = Arc::new(AtomicBool::new(false));

    loop {
        tokio::select! {
            changed = activity.changed() => {
                if changed.is_err() {
                    break;
                }
                let current = activity.borrow_and_update().clone();
                if let Some(shortcut) = registered.take()
                    && let Err(err) = app.global_shortcut().unregister(shortcut)
                {
                    tracing::warn!(error = %err, "could not release computer use shortcut");
                }
                active_activity = current.clone();
                match current {
                    Some(current) => {
                        let settings = state.background.ui_settings(&state.store).await;
                        let shortcut = settings
                            .value(kingscode_daemon::computer_use::STOP_SHORTCUT_KEY)
                            .and_then(serde_json::Value::as_str)
                            .map(str::trim)
                            .filter(|value| !value.is_empty());
                        registered = register_shortcut(&app, state, shortcut);
                        #[cfg(any(target_os = "macos", target_os = "windows"))]
                        if double_esc.is_none() {
                            let stop_state = Arc::clone(state);
                            if let Ok(guard) = tauri::async_runtime::spawn_blocking(move || {
                                kingscode_computer::start_double_esc_monitor(Arc::new(move || {
                                    stop(&stop_state);
                                }))
                            })
                            .await
                            {
                                double_esc = guard;
                            }
                        }
                        let current_step = step_label.borrow().clone();
                        let reused = page_loaded.load(Ordering::SeqCst)
                            && reuse_bar(
                                &app,
                                state,
                                &current,
                                registered.is_some(),
                                current_step.as_deref(),
                            );
                        if !reused {
                            dismiss_bar(&app).await;
                            page_loaded.store(false, Ordering::SeqCst);
                            if let Err(err) = show_bar(
                                &app,
                                state,
                                &current,
                                registered.is_some(),
                                current_step.as_deref(),
                                Arc::clone(&page_loaded),
                            ) {
                                tracing::error!(error = %err, "could not show computer use Stop bar");
                            }
                        }
                    }
                    None => {
                        #[cfg(any(target_os = "macos", target_os = "windows"))]
                        if let Some(guard) = double_esc.take() {
                            tauri::async_runtime::spawn_blocking(move || drop(guard));
                        }
                        if !page_loaded.load(Ordering::SeqCst) || !hide_bar(&app) {
                            dismiss_bar(&app).await;
                            page_loaded.store(false, Ordering::SeqCst);
                        }
                    }
                }
            }
            changed = step_label.changed() => {
                if changed.is_err() {
                    break;
                }
                let current_step = step_label.borrow_and_update().clone();
                if active_activity.is_some() && page_loaded.load(Ordering::SeqCst) {
                    update_step_text(&app, current_step.as_deref());
                }
            }
        }
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(guard) = double_esc.take() {
        let _ = tauri::async_runtime::spawn_blocking(move || drop(guard)).await;
    }
}

fn bar_label(activity: &ComputerUseActivity, has_shortcut: bool) -> String {
    let warning = if has_shortcut {
        ""
    } else {
        "Shortcut unavailable · "
    };
    format!(
        "{warning}{} is using {}",
        activity.agent_name, activity.app_name
    )
}

/// Updates only the secondary step line without re-running the readiness handshake or touching the
/// global shortcut.
fn update_step_text(app: &tauri::AppHandle, step: Option<&str>) {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        return;
    };
    let text = match step {
        Some(step) => step,
        None => "",
    };
    let script = format!(
        r#"(() => {{ const el = document.getElementById("step"); if (el) el.textContent = el.title = {}; }})()"#,
        serde_json::Value::String(text.to_string())
    );
    let _ = window.eval(&script);
}

/// Updates the existing Stop bar label and shows it without rebuilding the WebView.
fn reuse_bar(
    app: &tauri::AppHandle,
    state: &Arc<DaemonState>,
    activity: &ComputerUseActivity,
    has_shortcut: bool,
    step: Option<&str>,
) -> bool {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        return false;
    };
    let label = bar_label(activity, has_shortcut);
    let step_text = match step {
        Some(step) => step,
        None => "",
    };
    let script = format!(
        r#"(() => {{ const el = document.getElementById("activity"); if (el) el.textContent = el.title = {}; const step = document.getElementById("step"); if (step) step.textContent = step.title = {}; }})()"#,
        serde_json::Value::String(label),
        serde_json::Value::String(step_text.to_string()),
    );
    if window.eval(&script).is_err() || window.show().is_err() {
        return false;
    }
    let _ = window.set_always_on_top(true);
    if state.computer_use.activity().as_ref() == Some(activity) {
        state.computer_use.set_indicator_ready(true);
    }
    true
}

/// Hides the Stop bar while keeping its WebView warm for instant reuse.
fn hide_bar(app: &tauri::AppHandle) -> bool {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        return true;
    };
    window.hide().is_ok()
}

/// Closes the Stop bar and waits until Tauri frees its label. `destroy` only queues the close,
/// and building the next bar under the same label fails until the window is gone.
async fn dismiss_bar(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        return;
    };
    let (destroyed_sender, destroyed) = tokio::sync::oneshot::channel();
    let destroyed_sender = parking_lot::Mutex::new(Some(destroyed_sender));
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed)
            && let Some(sender) = destroyed_sender.lock().take()
        {
            // Nobody waits any more once the timeout below passed.
            let _ = sender.send(());
        }
    });
    if let Err(err) = window.destroy() {
        tracing::warn!(error = %err, "could not dismiss computer use indicator");
        return;
    }
    if tokio::time::timeout(DISMISS_TIMEOUT, destroyed)
        .await
        .is_err()
    {
        tracing::warn!("computer use indicator was not destroyed in time");
    }
}

fn stop(state: &Arc<DaemonState>) {
    let state = Arc::clone(state);
    tauri::async_runtime::spawn(async move {
        kingscode_daemon::computer_use::stop(&state).await;
    });
}

fn register_shortcut(
    app: &tauri::AppHandle,
    state: &Arc<DaemonState>,
    configured: Option<&str>,
) -> Option<Shortcut> {
    let shortcut = match Shortcut::from_str(configured.map_or(DEFAULT_SHORTCUT, |value| value)) {
        Ok(shortcut) => shortcut,
        Err(err) => {
            tracing::warn!(error = %err, "invalid computer use shortcut");
            return None;
        }
    };
    let state = Arc::clone(state);
    match app
        .global_shortcut()
        .on_shortcut(shortcut, move |_, _, event| {
            if event.state == ShortcutState::Pressed {
                stop(&state);
            }
        }) {
        Ok(()) => Some(shortcut),
        Err(err) => {
            tracing::warn!(error = %err, "could not register computer use shortcut");
            None
        }
    }
}

fn show_bar(
    app: &tauri::AppHandle,
    state: &Arc<DaemonState>,
    activity: &ComputerUseActivity,
    has_shortcut: bool,
    step: Option<&str>,
    page_loaded: Arc<AtomicBool>,
) -> tauri::Result<()> {
    let state = Arc::clone(state);
    let activity = activity.clone();
    let label = bar_label(&activity, has_shortcut);
    let step_text = match step {
        Some(step) => step,
        None => "",
    };
    let script = format!(
        r#"
        window.addEventListener("DOMContentLoaded", () => {{
            const label = document.getElementById("activity");
            label.textContent = label.title = {};
            const step = document.getElementById("step");
            if (step) step.textContent = step.title = {};
            if (document.querySelector("a")) location.href = "https://kingscode-ready.invalid/";
        }}, {{once:true}});
    "#,
        serde_json::Value::String(label),
        serde_json::Value::String(step_text.to_string()),
    );
    let app_for_nav = app.clone();
    let builder = WebviewWindowBuilder::new(
        app,
        WINDOW_LABEL,
        WebviewUrl::App("computer-use.html".into()),
    )
    .title("KingsCode computer use")
    .inner_size(450.0, 56.0)
    .focused(false)
    .resizable(false)
    .minimizable(false)
    .closable(false)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .initialization_script(script)
    .on_navigation(move |url| {
        match url.host_str() {
            Some("kingscode-stop.invalid") => stop(&state),
            Some("kingscode-ready.invalid") => {
                page_loaded.store(true, Ordering::SeqCst);
                if state.computer_use.activity().as_ref() == Some(&activity) {
                    state.computer_use.set_indicator_ready(true);
                    // Re-apply the latest step label in case it changed before DOMContentLoaded.
                    let latest_step = state.computer_use.step_label();
                    let app_handle = app_for_nav.clone();
                    tauri::async_runtime::spawn(async move {
                        update_step_text(&app_handle, latest_step.as_deref());
                    });
                }
            }
            _ => {
                return url.path() == "/computer-use.html"
                    && super::navigation::is_allowed_navigation_url(url, cfg!(debug_assertions));
            }
        }
        false
    });
    builder.build().map(|_| ())
}
