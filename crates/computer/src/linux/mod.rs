//! Linux backend. X11 and Wayland work so differently that each has its own module; this one
//! picks between them and adds the elements, which both read from AT-SPI.
//!
//! On X11 any app may see and control any other. On Wayland the desktop asks the user to pick
//! the window to share, and only some desktops let an app send input at all.

mod atspi;
mod keysyms;
mod wayland;
mod x11;

use std::time::Instant;

use kingscode_protocol::{ComputerUsePermission, ComputerUsePermissionState};

use crate::act::MouseButton;
use crate::image::Pixels;
use crate::keys::KeyPress;
use crate::view::{CaptureOptions, RawCapture, RawElement, ScreenRect, image_size};
use crate::{InstalledApp, RunningApp};
use atspi::{AccessibilityBus, AppWindows};
use x11::Display;

const NO_ACCESSIBILITY: &str = "The accessibility service (AT-SPI) is not running, so elements cannot be used. Use points from the screenshot instead.";

fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty())
}

pub fn unsupported_reason() -> Option<String> {
    if is_wayland() {
        return wayland::unsupported_reason();
    }
    match Display::open() {
        Ok(_) => None,
        Err(_) => Some("KingsCode is not running in a desktop session.".to_string()),
    }
}

pub fn limitation() -> Option<String> {
    if is_wayland() {
        Some(wayland::limitation())
    } else {
        None
    }
}

/// Linux has no lasting permission: Wayland desktops ask each time a window is shared.
pub fn permissions() -> Vec<ComputerUsePermissionState> {
    Vec::new()
}

pub fn request_permission(_permission: ComputerUsePermission) -> Result<(), String> {
    Err("Linux needs no permission in advance for computer use.".to_string())
}

pub fn running_apps() -> Vec<RunningApp> {
    if is_wayland() {
        return wayland::running_apps();
    }
    match Display::open() {
        Ok(display) => display.running_apps(),
        Err(_) => Vec::new(),
    }
}

pub fn installed_apps() -> Vec<InstalledApp> {
    Vec::new()
}

pub fn resolve_installed_app(_app_id: &str) -> Option<String> {
    None
}

pub fn release() {
    if is_wayland() {
        wayland::release();
    }
}

/// Passive hardware double-Escape monitoring is not available on Linux/Wayland.
pub(crate) struct DoubleEscHandle;

pub(crate) fn start_double_esc_monitor(
    _on_trigger: std::sync::Arc<dyn Fn() + Send + Sync>,
) -> Option<DoubleEscHandle> {
    None
}

pub(crate) fn capture(
    app_id: &str,
    session: &std::sync::Arc<crate::CaptureSession>,
    options: CaptureOptions,
) -> Result<RawCapture, String> {
    let read_elements = || match with_elements(app_id, |bus, windows| Ok(bus.read(windows))) {
        Ok(read) => read,
        Err(_) => (Vec::<RawElement>::new(), true),
    };
    let take_shot = || -> Result<(ScreenRect, Vec<u8>, u32, u32), String> {
        let captured: Result<(ScreenRect, Pixels), String> = if is_wayland() {
            wayland::capture(app_id, session)
        } else {
            match Display::open() {
                Ok(display) => match display.capture(app_id) {
                    Ok(captured) => Ok(captured),
                    // Surface minimized or other-workspace windows automatically on X11.
                    Err(_) => {
                        let _ = display.activate(app_id);
                        display.capture(app_id)
                    }
                },
                Err(message) => Err(message),
            }
        };
        let (area, pixels) = match captured {
            Ok(captured) => captured,
            Err(message) => return Err(message),
        };
        let screenshot = match pixels.to_screenshot() {
            Ok(screenshot) => screenshot,
            Err(message) => return Err(message),
        };
        Ok((area, screenshot.png, screenshot.width, screenshot.height))
    };

    let (shot_result, (elements, truncated)) = if options.screenshot && options.elements {
        std::thread::scope(|scope| {
            let ax = scope.spawn(read_elements);
            let shot = take_shot();
            let elements = match ax.join() {
                Ok(result) => result,
                Err(_) => (Vec::new(), true),
            };
            (shot, elements)
        })
    } else if options.screenshot {
        (take_shot(), (Vec::new(), false))
    } else {
        let elements = if options.elements {
            read_elements()
        } else {
            (Vec::new(), false)
        };
        let area = ScreenRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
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

/// Reads live AT-SPI elements without activating windows or triggering a Wayland screen capture.
pub(crate) fn read_live_elements(app_id: &str) -> Result<Vec<RawElement>, String> {
    match with_elements(app_id, |bus, windows| Ok(bus.read(windows))) {
        Ok((elements, _)) => Ok(elements),
        Err(message) => Err(message),
    }
}

/// Runs `work` with the accessibility bus and what identifies the app's windows on it.
fn with_elements<T>(
    app_id: &str,
    work: impl FnOnce(&AccessibilityBus, &AppWindows<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let Some(bus) = AccessibilityBus::connect() else {
        return Err(NO_ACCESSIBILITY.to_string());
    };
    if is_wayland() {
        let shared_size = wayland::shared_window_size(app_id);
        return work(
            &bus,
            &AppWindows {
                is_app: &|process_id, name| wayland::app_id_of(process_id, name) == app_id,
                window_origin: &|_, size| wayland::window_origin(shared_size, size),
            },
        );
    }
    let windows = match Display::open() {
        Ok(display) => display.app_windows(app_id),
        Err(message) => return Err(message),
    };
    work(
        &bus,
        &AppWindows {
            is_app: &|process_id, _| {
                windows
                    .iter()
                    .any(|window| window.process_id == Some(process_id))
            },
            window_origin: &|title, _| {
                let titled = windows.iter().find(|window| window.title == title);
                let found = match windows.as_slice() {
                    [only] => Some(only),
                    _ => titled,
                };
                found.map(|window| (window.frame.x, window.frame.y))
            },
        },
    )
}

pub(crate) fn locate_element(app_id: &str, raw: &RawElement) -> Result<Option<ScreenRect>, String> {
    with_elements(app_id, |bus, windows| bus.locate(windows, &raw.reference))
}

/// Presses the element through the app itself. `false` when it offers no press.
pub(crate) fn press_element(app_id: &str, raw: &RawElement) -> Result<bool, String> {
    with_elements(app_id, |bus, windows| bus.press(windows, &raw.reference))
}

/// Moves the keyboard focus to the element. `false` when the app does not let it.
pub(crate) fn focus_element(app_id: &str, raw: &RawElement) -> Result<bool, String> {
    with_elements(app_id, |bus, windows| bus.focus(windows, &raw.reference))
}

/// Runs `on_x11` with a connection to the X server.
fn with_display<T>(on_x11: impl FnOnce(&Display) -> Result<T, String>) -> Result<T, String> {
    match Display::open() {
        Ok(display) => on_x11(&display),
        Err(message) => Err(message),
    }
}

/// Brings the app to the front, or on Wayland checks that the user did.
pub(crate) fn prepare_input(app_id: &str) -> Result<(), String> {
    if is_wayland() {
        wayland::prepare_input(app_id)
    } else {
        with_display(|display| display.activate(app_id))
    }
}

/// Whether typed keys would go to the app.
pub(crate) fn has_focus(app_id: &str) -> Result<bool, String> {
    if is_wayland() {
        wayland::has_focus(app_id)
    } else {
        with_display(|display| Ok(display.has_focus(app_id)))
    }
}

/// Whether input at a point would go to the app.
pub(crate) fn owns_point(app_id: &str, x: f64, y: f64) -> Result<bool, String> {
    if is_wayland() {
        Ok(wayland::is_in_shared_window(app_id, x, y))
    } else {
        with_display(|display| Ok(display.owns_point(app_id, x, y)))
    }
}

/// When any input last happened. Wayland does not tell apps.
pub(crate) fn last_input_at() -> Option<Instant> {
    if is_wayland() {
        return None;
    }
    match Display::open() {
        Ok(display) => display.last_input_at(),
        Err(_) => None,
    }
}

pub(crate) fn move_pointer(x: f64, y: f64) -> Result<(), String> {
    if is_wayland() {
        wayland::move_pointer(x, y)
    } else {
        with_display(|display| display.move_pointer(x, y))
    }
}

/// Linux has no separate drag event: the pointer moves with the button held.
pub(crate) fn drag_pointer(x: f64, y: f64) -> Result<(), String> {
    move_pointer(x, y)
}

/// Presses or releases a button where the pointer is. Apps count double clicks themselves.
pub(crate) fn pointer_button(
    _x: f64,
    _y: f64,
    button: MouseButton,
    pressed: bool,
    _click: u8,
) -> Result<(), String> {
    if is_wayland() {
        wayland::pointer_button(button, pressed)
    } else {
        with_display(|display| display.pointer_button(button, pressed))
    }
}

/// Scrolls where the pointer is.
pub(crate) fn scroll(_x: f64, _y: f64, lines_down: i32, lines_right: i32) -> Result<(), String> {
    if is_wayland() {
        wayland::scroll(lines_down, lines_right)
    } else {
        with_display(|display| display.scroll(lines_down, lines_right))
    }
}

pub(crate) fn press_key(press: &KeyPress) -> Result<(), String> {
    if is_wayland() {
        wayland::press_key(press)
    } else {
        with_display(|display| display.press_key(press))
    }
}

pub(crate) fn type_text(text: &str) -> Result<(), String> {
    if is_wayland() {
        wayland::type_text(text)
    } else {
        with_display(|display| display.type_text(text))
    }
}
