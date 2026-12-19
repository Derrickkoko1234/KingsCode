//! Mouse and keyboard input with CoreGraphics events, and the checks that it reaches the
//! approved app.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSApplicationActivationOptions, NSWorkspace};
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFBoolean, CFRetained, CFString, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventType, CGMouseButton, CGScrollEventUnit,
};

use super::elements::{app_element, element_attribute, unminimize_windows};
use super::{check_permissions, instances};
use crate::act::MouseButton;
use crate::keys::{Key, KeyPress, Modifiers, NamedKey};

/// How long an app may take to come to the front.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(2);
/// Poll interval while waiting for macOS window activation.
const ACTIVATION_POLL_INTERVAL: Duration = Duration::from_millis(15);
/// `kCGAnyInputEventType`.
const ANY_INPUT_EVENT: CGEventType = CGEventType(u32::MAX);
/// Most UTF-16 units macOS takes in one keyboard event.
const MAX_UNITS_PER_EVENT: usize = 20;

/// Brings the app to the front and waits until it has the keyboard.
pub(crate) fn prepare_input(app_id: &str) -> Result<(), String> {
    if let Err(message) = check_permissions() {
        return Err(message);
    }
    match has_focus(app_id) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(message) => return Err(message),
    }
    autoreleasepool(|_| {
        for app in instances(app_id) {
            app.unhide();
            app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
        }
        unminimize_windows(app_id);
        // From macOS 14 an app can refuse to give up the front; the Accessibility permission
        // lets KingsCode insist.
        if let Some(app) = app_element(app_id) {
            // SAFETY: sets a boolean attribute to a boolean.
            unsafe {
                app.set_attribute_value(&CFString::from_str("AXFrontmost"), CFBoolean::new(true))
            };
        }
    });
    let deadline = Instant::now() + ACTIVATION_TIMEOUT;
    while Instant::now() < deadline {
        std::thread::sleep(ACTIVATION_POLL_INTERVAL);
        match has_focus(app_id) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(message) => return Err(message),
        }
    }
    Err("The app could not be brought to the front.".to_string())
}

/// Whether typed keys would go to the app.
pub(crate) fn has_focus(app_id: &str) -> Result<bool, String> {
    autoreleasepool(|_| {
        let frontmost = NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .and_then(|app| app.bundleIdentifier())
            .map(|bundle_id| bundle_id.to_string());
        if frontmost.as_deref() != Some(app_id) {
            return Ok(false);
        }
        // Launchers such as Spotlight take the keyboard without becoming the frontmost app.
        // SAFETY: takes no arguments.
        let system = unsafe { AXUIElement::new_system_wide() };
        match element_attribute(&system, "AXFocusedApplication").and_then(|app| process_id(&app)) {
            Some(pid) => Ok(is_instance(app_id, pid)),
            None => Ok(true),
        }
    })
}

fn process_id(element: &AXUIElement) -> Option<i32> {
    let mut pid = 0;
    // SAFETY: `pid` is a valid place for the result.
    let error = unsafe { element.pid(NonNull::from(&mut pid)) };
    if error == AXError::Success {
        Some(pid)
    } else {
        None
    }
}

thread_local! {
    /// Scoped PID cache for the currently executing `act_sequence` on this thread, avoiding
    /// repeated `NSRunningApplication::runningApplicationsWithBundleIdentifier` IPCs during drags
    /// and multi-step typing.
    static ACTIVE_APP_PIDS: RefCell<Option<(String, Vec<i32>)>> = const { RefCell::new(None) };
}

/// RAII guard that populates and clears the thread-local PID cache for one `act_sequence`.
pub(crate) struct PidCacheGuard;

impl Drop for PidCacheGuard {
    fn drop(&mut self) {
        ACTIVE_APP_PIDS.with(|cell| {
            *cell.borrow_mut() = None;
        });
    }
}

pub(crate) fn begin_pid_cache(app_id: &str) -> PidCacheGuard {
    let pids: Vec<i32> = instances(app_id)
        .iter()
        .map(|app| app.processIdentifier())
        .collect();
    ACTIVE_APP_PIDS.with(|cell| {
        *cell.borrow_mut() = Some((app_id.to_string(), pids));
    });
    PidCacheGuard
}

fn is_instance(app_id: &str, pid: i32) -> bool {
    let cached_hit = ACTIVE_APP_PIDS.with(|cell| {
        if let Some((cached_id, pids)) = cell.borrow().as_ref()
            && cached_id == app_id
            && pids.contains(&pid)
        {
            return true;
        }
        false
    });
    if cached_hit {
        return true;
    }
    let pids: Vec<i32> = instances(app_id)
        .iter()
        .map(|app| app.processIdentifier())
        .collect();
    let matched = pids.contains(&pid);
    ACTIVE_APP_PIDS.with(|cell| {
        if let Some((cached_id, cached_pids)) = cell.borrow_mut().as_mut()
            && cached_id == app_id
        {
            *cached_pids = pids;
        }
    });
    matched
}

/// Whether the topmost thing at a point is the app's.
pub(crate) fn owns_point(app_id: &str, x: f64, y: f64) -> Result<bool, String> {
    autoreleasepool(|_| {
        // SAFETY: takes no arguments.
        let system = unsafe { AXUIElement::new_system_wide() };
        let mut found: *const AXUIElement = std::ptr::null();
        // SAFETY: `found` is a valid place for the result.
        let error = unsafe {
            system.copy_element_at_position(x as f32, y as f32, NonNull::from(&mut found))
        };
        let element = match NonNull::new(found.cast_mut()) {
            // SAFETY: a "copy" function hands over a reference, which the wrapper releases.
            Some(element) if error == AXError::Success => unsafe { CFRetained::from_raw(element) },
            _ => return Ok(false),
        };
        // Web pages are drawn by a helper process, but their window belongs to the browser.
        let owner = match element_attribute(&element, "AXWindow") {
            Some(window) => process_id(&window),
            None => process_id(&element),
        };
        Ok(owner.is_some_and(|pid| is_instance(app_id, pid)))
    })
}

/// When the user last touched a real mouse or keyboard.
pub(crate) fn last_input_at() -> Option<Instant> {
    let seconds = CGEventSource::seconds_since_last_event_type(
        CGEventSourceStateID::HIDSystemState,
        ANY_INPUT_EVENT,
    );
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    Instant::now().checked_sub(Duration::from_secs_f64(seconds))
}

fn event_source() -> Option<CFRetained<CGEventSource>> {
    CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
}

/// Sends an event below the hardware level, so it never looks like the user's own input.
fn post(event: Option<CFRetained<CGEvent>>) -> Result<(), String> {
    match event {
        Some(event) => {
            CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&event));
            Ok(())
        }
        None => Err("macOS could not create the input event.".to_string()),
    }
}

fn pointer_event(
    kind: CGEventType,
    x: f64,
    y: f64,
    button: CGMouseButton,
) -> Option<CFRetained<CGEvent>> {
    CGEvent::new_mouse_event(event_source().as_deref(), kind, CGPoint { x, y }, button)
}

pub(crate) fn move_pointer(x: f64, y: f64) -> Result<(), String> {
    post(pointer_event(
        CGEventType::MouseMoved,
        x,
        y,
        CGMouseButton::Left,
    ))
}

/// Moves the pointer with the left button held.
pub(crate) fn drag_pointer(x: f64, y: f64) -> Result<(), String> {
    post(pointer_event(
        CGEventType::LeftMouseDragged,
        x,
        y,
        CGMouseButton::Left,
    ))
}

/// Presses or releases a button. `click` is 1 for the first click, 2 for the second of a double
/// click and so on; macOS does not count them itself.
pub(crate) fn pointer_button(
    x: f64,
    y: f64,
    button: MouseButton,
    pressed: bool,
    click: u8,
) -> Result<(), String> {
    let (kind, button) = match (button, pressed) {
        (MouseButton::Left, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left),
        (MouseButton::Left, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left),
        (MouseButton::Right, true) => (CGEventType::RightMouseDown, CGMouseButton::Right),
        (MouseButton::Right, false) => (CGEventType::RightMouseUp, CGMouseButton::Right),
        (MouseButton::Middle, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center),
        (MouseButton::Middle, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center),
    };
    let event = pointer_event(kind, x, y, button);
    CGEvent::set_integer_value_field(
        event.as_deref(),
        CGEventField::MouseEventClickState,
        i64::from(click),
    );
    post(event)
}

/// Scrolls where the pointer is. CoreGraphics counts up and left as positive.
pub(crate) fn scroll(_x: f64, _y: f64, lines_down: i32, lines_right: i32) -> Result<(), String> {
    post(CGEvent::new_scroll_wheel_event2(
        event_source().as_deref(),
        CGScrollEventUnit::Line,
        2,
        -lines_down,
        -lines_right,
        0,
    ))
}

pub(crate) fn press_key(press: &KeyPress) -> Result<(), String> {
    let Some(code) = key_code(press.key) else {
        return Err("That key cannot be pressed on this Mac.".to_string());
    };
    let flags = event_flags(press.modifiers);
    let source = event_source();
    let mut result = Ok(());
    for pressed in [true, false] {
        let event = CGEvent::new_keyboard_event(source.as_deref(), code, pressed);
        CGEvent::set_flags(event.as_deref(), flags);
        result = result.and(post(event));
    }
    result
}

/// Types text by its characters, whatever the keyboard layout.
pub(crate) fn type_text(text: &str) -> Result<(), String> {
    let mut units: Vec<u16> = Vec::with_capacity(MAX_UNITS_PER_EVENT);
    for character in text.chars() {
        // A character outside the basic range takes two units, which must stay together.
        if units.len() + character.len_utf16() > MAX_UNITS_PER_EVENT {
            if let Err(message) = type_units(&units) {
                return Err(message);
            }
            units.clear();
        }
        let mut encoded = [0; 2];
        units.extend_from_slice(character.encode_utf16(&mut encoded));
    }
    if units.is_empty() {
        Ok(())
    } else {
        type_units(&units)
    }
}

fn type_units(units: &[u16]) -> Result<(), String> {
    let source = event_source();
    let mut result = Ok(());
    for pressed in [true, false] {
        let event = CGEvent::new_keyboard_event(source.as_deref(), 0, pressed);
        // Keys the user may be holding must not turn the text into shortcuts.
        CGEvent::set_flags(event.as_deref(), CGEventFlags(0));
        // SAFETY: the pointer and length describe `units`, which macOS copies.
        unsafe {
            CGEvent::keyboard_set_unicode_string(
                event.as_deref(),
                units.len() as _,
                units.as_ptr(),
            );
        }
        result = result.and(post(event));
    }
    result
}

fn event_flags(modifiers: Modifiers) -> CGEventFlags {
    let mut flags = CGEventFlags(0);
    if modifiers.command {
        flags |= CGEventFlags::MaskCommand;
    }
    if modifiers.control {
        flags |= CGEventFlags::MaskControl;
    }
    if modifiers.alt {
        flags |= CGEventFlags::MaskAlternate;
    }
    if modifiers.shift {
        flags |= CGEventFlags::MaskShift;
    }
    flags
}

/// The virtual key code, by position on a US keyboard, as `HIToolbox/Events.h` lists them.
fn key_code(key: Key) -> Option<u16> {
    let code = match key {
        Key::Named(named) => match named {
            NamedKey::Enter => 0x24,
            NamedKey::Tab => 0x30,
            NamedKey::Space => 0x31,
            NamedKey::Backspace => 0x33,
            NamedKey::Delete => 0x75,
            NamedKey::Escape => 0x35,
            NamedKey::Left => 0x7B,
            NamedKey::Right => 0x7C,
            NamedKey::Down => 0x7D,
            NamedKey::Up => 0x7E,
            NamedKey::Home => 0x73,
            NamedKey::End => 0x77,
            NamedKey::PageUp => 0x74,
            NamedKey::PageDown => 0x79,
            NamedKey::Function(number) => match number {
                1 => 0x7A,
                2 => 0x78,
                3 => 0x63,
                4 => 0x76,
                5 => 0x60,
                6 => 0x61,
                7 => 0x62,
                8 => 0x64,
                9 => 0x65,
                10 => 0x6D,
                11 => 0x67,
                12 => 0x6F,
                _ => return None,
            },
        },
        Key::Character(character) => match character {
            'a' => 0x00,
            's' => 0x01,
            'd' => 0x02,
            'f' => 0x03,
            'h' => 0x04,
            'g' => 0x05,
            'z' => 0x06,
            'x' => 0x07,
            'c' => 0x08,
            'v' => 0x09,
            'b' => 0x0B,
            'q' => 0x0C,
            'w' => 0x0D,
            'e' => 0x0E,
            'r' => 0x0F,
            'y' => 0x10,
            't' => 0x11,
            '1' => 0x12,
            '2' => 0x13,
            '3' => 0x14,
            '4' => 0x15,
            '6' => 0x16,
            '5' => 0x17,
            '=' | '+' => 0x18,
            '9' => 0x19,
            '7' => 0x1A,
            '-' => 0x1B,
            '8' => 0x1C,
            '0' => 0x1D,
            ']' => 0x1E,
            'o' => 0x1F,
            'u' => 0x20,
            '[' => 0x21,
            'i' => 0x22,
            'p' => 0x23,
            'l' => 0x25,
            'j' => 0x26,
            '\'' => 0x27,
            'k' => 0x28,
            ';' => 0x29,
            '\\' => 0x2A,
            ',' => 0x2B,
            '/' => 0x2C,
            'n' => 0x2D,
            'm' => 0x2E,
            '.' => 0x2F,
            '`' => 0x32,
            _ => return None,
        },
    };
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_letter_digit_and_function_key_has_its_own_code() {
        let mut codes: Vec<Option<u16>> = ('a'..='z')
            .chain('0'..='9')
            .map(|character| key_code(Key::Character(character)))
            .chain((1..=12).map(|number| key_code(Key::Named(NamedKey::Function(number)))))
            .collect();
        assert!(codes.iter().all(Option::is_some));
        let count = codes.len();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), count);
    }
}
