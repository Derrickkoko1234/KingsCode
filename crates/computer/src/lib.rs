//! Desktop computer use for KingsCode agents.
//!
//! The same functions exist on every platform; each platform's module implements them with
//! that operating system's public APIs. An agent works with one app at a time: [`capture`]
//! returns an [`AppView`] (a screenshot of only that app's windows plus its elements), and
//! [`act`] performs one [`Action`] against that view.
//!
//! This crate only talks to the operating system. Whether an agent may use it at all (the
//! setting, bot chats, Plan mode, approvals) is decided by the daemon. The exception is
//! [`blocked_reason`]: the apps no approval can unlock.
//!
//! Every call blocks, some for seconds, so callers run them off the async runtime.

mod act;
mod blocked;
mod double_esc;
mod keys;
mod view;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as backend;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as backend;
#[cfg(target_os = "windows")]
mod win32;
#[cfg(target_os = "windows")]
use win32 as backend;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod image;

pub use act::{
    Action, CursorActionKind, CursorEvent, ElementQuery, ElementTarget, MAX_BATCH_WAIT_MS,
    MouseButton, SequenceError, Target, act, act_sequence, has_risky_label,
    is_actionable_click_role, is_risky_click_target, normalize_role_token,
};
pub use blocked::blocked_reason;
pub use double_esc::{DoubleEscGuard, start_double_esc_monitor};
pub use keys::{Key, KeyPress, Modifiers, NamedKey};
pub use view::{AppView, CaptureOptions, Element, ElementDiff};

use kingscode_protocol::{ComputerUsePermission, ComputerUsePermissionState};
use serde::Serialize;

/// An app running on this computer that the user can switch to (it has a Dock icon on macOS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningApp {
    /// The name the system shows for the app, e.g. `Finder`.
    pub name: String,
    /// The stable ID the tools use to name this app: the bundle ID on macOS, the executable
    /// path on Windows, the window class (X11) or executable name (Wayland) on Linux.
    pub app_id: String,
    /// It is the app receiving keyboard input.
    pub frontmost: bool,
    /// The user hid it, so its windows are not on screen.
    pub hidden: bool,
}

/// An installed desktop app that can be opened even when it is not currently running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    /// The display name of the app, e.g. `Notes`.
    pub name: String,
    /// The stable app ID (bundle ID on macOS, executable path on Windows, desktop/exec on Linux).
    pub app_id: String,
}

/// This computer's operating system as Rust names it: `macos`, `windows` or `linux`.
pub fn platform() -> &'static str {
    std::env::consts::OS
}

/// Why computer use cannot run on this computer, for people to read, or `None` when it can
/// (permissions aside).
pub fn unsupported_reason() -> Option<String> {
    backend::unsupported_reason()
}

/// Something this computer cannot do although computer use works, for people to read: a Linux
/// desktop that shares its screen but not its mouse and keyboard.
pub fn limitation() -> Option<String> {
    backend::limitation()
}

/// The permissions computer use needs here and whether KingsCode holds each. Empty where the
/// operating system asks for none.
pub fn permissions() -> Vec<ComputerUsePermissionState> {
    backend::permissions()
}

/// Asks the operating system for `permission`: the system prompt the first time, then the
/// System Settings pane where the user can turn it on.
///
/// # Errors
/// When the platform has no such permission or System Settings could not be opened.
pub fn request_permission(permission: ComputerUsePermission) -> Result<(), String> {
    backend::request_permission(permission)
}

/// Running apps the user can switch to, frontmost first, then by name. Empty where computer use
/// is not available.
pub fn running_apps() -> Vec<RunningApp> {
    let mut apps = backend::running_apps();
    sort_apps(&mut apps);
    apps
}

/// Installed desktop apps on this machine, sorted by name. Used when an agent wants to discover
/// and open an app that is not running yet.
pub fn installed_apps() -> Vec<InstalledApp> {
    let mut seen = std::collections::HashSet::new();
    let mut apps: Vec<InstalledApp> = backend::installed_apps()
        .into_iter()
        .filter(|app| seen.insert(app.app_id.clone()))
        .collect();
    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
}

/// Resolves an app's display name and whether it is currently running. Checks running apps first,
/// then installed apps so unopened apps can be approved and launched cleanly.
pub fn resolve_app(app_id: &str) -> Option<(String, bool)> {
    if let Some(app) = backend::running_apps()
        .into_iter()
        .find(|app| app.app_id == app_id)
    {
        return Some((app.name, true));
    }
    backend::resolve_installed_app(app_id).map(|name| (name, false))
}

/// OS sharing state scoped to one approval. Dropping the approval discards its restore token.
#[derive(Default)]
pub struct CaptureSession {
    #[cfg(target_os = "linux")]
    restore_token: std::sync::Mutex<Option<String>>,
}

/// Captures the app's windows and reads its elements (both screenshot and accessibility tree).
///
/// # Errors
/// When the app cannot be opened or surfaced, has no window, or the system refused the capture.
pub fn capture(app_id: &str, session: &std::sync::Arc<CaptureSession>) -> Result<AppView, String> {
    capture_with_options(app_id, session, CaptureOptions::FULL)
}

/// Captures selected parts of the app (screenshot, accessibility elements, or both). If the app
/// is not running, hidden, minimized, on another desktop, or has no open window, the backend
/// launches or surfaces it first.
///
/// # Errors
/// When the app cannot be opened or surfaced, has no window, or the system refused the capture.
pub fn capture_with_options(
    app_id: &str,
    session: &std::sync::Arc<CaptureSession>,
    options: CaptureOptions,
) -> Result<AppView, String> {
    let mut next_id = 0;
    capture_with_previous(app_id, session, options, None, &mut next_id)
}

/// Captures selected parts of the app while preserving stable element IDs from `previous` and
/// assigning monotonically increasing IDs from `next_id` to newly discovered elements.
///
/// # Errors
/// When the app cannot be opened or surfaced, has no window, or the system refused the capture.
pub fn capture_with_previous(
    app_id: &str,
    session: &std::sync::Arc<CaptureSession>,
    options: CaptureOptions,
    previous: Option<&AppView>,
    next_id: &mut usize,
) -> Result<AppView, String> {
    #[cfg(target_os = "linux")]
    let captured = backend::capture(app_id, session, options);
    #[cfg(not(target_os = "linux"))]
    let captured = {
        let _ = session;
        backend::capture(app_id, options)
    };
    match captured {
        Ok(raw) => Ok(AppView::from_raw_with_previous(
            raw,
            options.elements,
            previous,
            next_id,
        )),
        Err(message) => Err(message),
    }
}

/// Ends anything the operating system keeps open between calls (the Wayland screen-sharing
/// session). The next [`capture`] starts over.
pub fn release() {
    backend::release();
}

fn sort_apps(apps: &mut [RunningApp]) {
    apps.sort_by(|left, right| {
        right
            .frontmost
            .cmp(&left.frontmost)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
}

#[cfg(test)]
mod tests {
    use super::{RunningApp, sort_apps};

    fn app(name: &str, frontmost: bool) -> RunningApp {
        RunningApp {
            name: name.to_string(),
            app_id: format!("com.example.{}", name.to_lowercase()),
            frontmost,
            hidden: false,
        }
    }

    #[test]
    fn apps_sort_frontmost_first_then_by_name_ignoring_case() {
        let mut apps = vec![
            app("safari", false),
            app("Xcode", true),
            app("Finder", false),
        ];
        sort_apps(&mut apps);
        let names: Vec<&str> = apps.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, vec!["Xcode", "Finder", "safari"]);
    }
}
