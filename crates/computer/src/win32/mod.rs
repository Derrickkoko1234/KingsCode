//! Windows backend: window lists and screenshots (Windows Graphics Capture), window contents (UI Automation) and
//! input (`SendInput`).
//!
//! Windows asks the user nothing before one app controls another, so the daemon's approvals and
//! [`crate::blocked_reason`] are the only gate. Windows itself keeps normal apps from sending
//! input to apps running as administrator; [`input::prepare_input`] reports that.
//!
//! Positions are physical pixels of the virtual desktop. The KingsCode app is aware of
//! per-monitor scaling, so Windows never converts them.

mod capture;
mod double_esc;
mod elements;
mod input;
mod windows_list;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use kingscode_protocol::{ComputerUsePermission, ComputerUsePermissionState};
use windows::Win32::UI::WindowsAndMessaging::{SW_RESTORE, SetForegroundWindow, ShowWindow};

use crate::image::join_windows;
use crate::view::{CaptureOptions, RawCapture, ScreenRect, image_size};
use crate::{InstalledApp, RunningApp};
pub(crate) use double_esc::{DoubleEscHandle, start_double_esc_monitor};
pub(crate) use elements::{focus_element, locate_element, press_element};
pub(crate) use input::{
    drag_pointer, has_focus, last_input_at, move_pointer, owns_point, pointer_button,
    prepare_input, press_key, scroll, type_text,
};
use windows_list::{
    app_windows, capture_window, foreground_app, is_hidden, switchable_windows, window_app,
};

pub fn unsupported_reason() -> Option<String> {
    (!capture::is_supported()).then(|| {
        "Window capture requires Windows 10 version 1903 or later and graphics capture support."
            .to_string()
    })
}

pub fn limitation() -> Option<String> {
    None
}

/// Nothing stays open between calls on Windows.
pub fn release() {}

/// Windows has no permission for this.
pub fn permissions() -> Vec<ComputerUsePermissionState> {
    Vec::new()
}

pub fn request_permission(_permission: ComputerUsePermission) -> Result<(), String> {
    Err("Windows needs no permission for computer use.".to_string())
}

pub fn running_apps() -> Vec<RunningApp> {
    let frontmost = foreground_app();
    let mut apps: Vec<RunningApp> = Vec::new();
    for window in switchable_windows() {
        let Some(app_id) = window_app(window) else {
            continue;
        };
        let hidden = is_hidden(window);
        if let Some(known) = apps.iter_mut().find(|app| app.app_id == app_id) {
            known.hidden &= hidden;
            continue;
        }
        let name = match Path::new(&app_id).file_stem() {
            Some(stem) => stem.to_string_lossy().into_owned(),
            None => app_id.clone(),
        };
        apps.push(RunningApp {
            name,
            frontmost: frontmost.as_deref() == Some(app_id.as_str()),
            app_id,
            hidden,
        });
    }
    apps
}

/// Resolves an installed Windows executable path when the app is not currently running.
pub fn resolve_installed_app(app_id: &str) -> Option<String> {
    let path = Path::new(app_id);
    if !path.is_file() {
        return None;
    }
    let is_exe = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if !is_exe {
        return None;
    }
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
}

/// Installed apps discovery is currently scoped to explicit executable paths on Windows.
pub fn installed_apps() -> Vec<InstalledApp> {
    Vec::new()
}

/// Surfaces minimized windows or launches an unopened executable so `capture` works on apps that
/// do not currently have a visible window on screen.
fn ensure_windows(app_id: &str) -> Vec<windows::Win32::Foundation::HWND> {
    let windows = app_windows(app_id);
    if !windows.is_empty() {
        return windows;
    }
    let mut restored_or_launched = false;
    for window in switchable_windows() {
        if window_app(window).as_deref() == Some(app_id) && is_hidden(window) {
            // SAFETY: valid top-level HWND enumerated above.
            unsafe {
                let _ = ShowWindow(window, SW_RESTORE);
                let _ = SetForegroundWindow(window);
            }
            restored_or_launched = true;
        }
    }
    if !restored_or_launched
        && resolve_installed_app(app_id).is_some()
        && Command::new(app_id).spawn().is_ok()
    {
        restored_or_launched = true;
    }
    if !restored_or_launched {
        return Vec::new();
    }
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(60));
        let windows = app_windows(app_id);
        if !windows.is_empty() {
            return windows;
        }
    }
    Vec::new()
}

pub(crate) fn capture(app_id: &str, options: CaptureOptions) -> Result<RawCapture, String> {
    let windows = ensure_windows(app_id);
    if windows.is_empty() {
        return Err(
            "The app has no window on screen. It may be minimized, on another desktop, or not running."
                .to_string(),
        );
    }

    let (shot_result, (elements, truncated)) = if options.screenshot && options.elements {
        // `HWND` holds a raw pointer (`!Send`), so pass numeric handle values across the thread.
        let handles: Vec<usize> = windows.iter().map(|window| window.0 as usize).collect();
        std::thread::scope(|scope| {
            let ax = scope.spawn(move || {
                let hwnds: Vec<windows::Win32::Foundation::HWND> = handles
                    .into_iter()
                    .map(|raw| windows::Win32::Foundation::HWND(raw as *mut std::ffi::c_void))
                    .collect();
                elements::read(&hwnds)
            });
            let shot = capture_windows_screenshot(&windows, app_id);
            let elements = match ax.join() {
                Ok(result) => result,
                Err(_) => (Vec::new(), true),
            };
            (shot, elements)
        })
    } else if options.screenshot {
        (
            capture_windows_screenshot(&windows, app_id),
            (Vec::new(), false),
        )
    } else {
        let elements = if options.elements {
            elements::read(&windows)
        } else {
            (Vec::new(), false)
        };
        let area = match windows_union_rect(&windows) {
            Some(area) => area,
            None => ScreenRect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
        };
        let (width, height) = image_size(area.width, area.height, 1.0);
        (Ok((area, Vec::new(), width, height)), elements)
    };

    let (area, image, image_width, image_height) = match shot_result {
        Ok(result) => result,
        Err(message) => return Err(message),
    };
    Ok(RawCapture {
        image,
        image_mime_type: "image/png",
        image_width,
        image_height,
        area,
        elements,
        truncated,
    })
}

/// Reads accessibility elements of currently visible windows without launching or restoring the app.
pub(crate) fn read_live_elements(app_id: &str) -> Result<Vec<crate::view::RawElement>, String> {
    let windows = app_windows(app_id);
    if windows.is_empty() {
        return Err("The app has no window on screen.".to_string());
    }
    let (elements, _) = elements::read(&windows);
    Ok(elements)
}

fn capture_windows_screenshot(
    windows: &[windows::Win32::Foundation::HWND],
    app_id: &str,
) -> Result<(ScreenRect, Vec<u8>, u32, u32), String> {
    // Windows are listed top to bottom and drawn bottom to top.
    let images: Vec<_> = windows
        .iter()
        .rev()
        .filter_map(|window| capture_window(*window, app_id))
        .collect();
    let Some((area, canvas)) = join_windows(&images) else {
        return Err(
            "The app has no window on screen. It may be minimized, on another desktop, or not running."
                .to_string(),
        );
    };
    let screenshot = match canvas.to_screenshot() {
        Ok(screenshot) => screenshot,
        Err(message) => return Err(message),
    };
    Ok((area, screenshot.png, screenshot.width, screenshot.height))
}

fn windows_union_rect(windows: &[windows::Win32::Foundation::HWND]) -> Option<ScreenRect> {
    let mut area: Option<ScreenRect> = None;
    for window in windows {
        if let Some(frame) = windows_list::window_rect(*window) {
            area = Some(match area {
                Some(current) => current.union(&frame),
                None => frame,
            });
        }
    }
    area
}
