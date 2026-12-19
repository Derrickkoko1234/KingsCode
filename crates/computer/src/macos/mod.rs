//! macOS backend: Screen Recording and Accessibility permissions (CoreGraphics and
//! ApplicationServices), running apps (AppKit's `NSWorkspace`), screenshots (ScreenCaptureKit),
//! window contents (the Accessibility API) and input (CoreGraphics events).
//!
//! macOS grants these permissions to the app whose process asks, so they only mean something
//! when this code runs inside the KingsCode app. Positions are points in the global display
//! space: the origin is the main display's top left corner.

mod capture;
mod double_esc;
mod elements;
mod input;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use kingscode_protocol::{ComputerUsePermission, ComputerUsePermissionState};
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
use objc2_foundation::{NSBundle, NSDictionary, NSNumber, NSProcessInfo, NSString, NSURL};

use crate::{InstalledApp, RunningApp};
pub(crate) use capture::{capture, read_live_elements};
pub(crate) use double_esc::{DoubleEscHandle, start_double_esc_monitor};
pub(crate) use elements::{ElementHandle, focus_element, locate_element, press_element};
pub(crate) use input::{
    begin_pid_cache, drag_pointer, has_focus, last_input_at, move_pointer, owns_point,
    pointer_button, prepare_input, press_key, scroll, type_text,
};

/// Apple's one-shot screenshot API needs macOS 14.
const MINIMUM_MACOS_MAJOR_VERSION: isize = 14;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: &'static NSString;
    /// Returns a C `Boolean` (an unsigned char), not a Rust `bool`.
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
}

/// Whether this run of KingsCode already showed each system prompt. macOS shows a permission's
/// prompt once, so a later request opens System Settings instead.
static SCREEN_RECORDING_PROMPTED: AtomicBool = AtomicBool::new(false);
static ACCESSIBILITY_PROMPTED: AtomicBool = AtomicBool::new(false);

pub fn unsupported_reason() -> Option<String> {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    if version.majorVersion < MINIMUM_MACOS_MAJOR_VERSION {
        Some(format!(
            "Computer use needs macOS {MINIMUM_MACOS_MAJOR_VERSION} or later. This Mac runs macOS {}.{}.",
            version.majorVersion, version.minorVersion
        ))
    } else {
        None
    }
}

/// Every Mac that supports computer use supports all of it.
pub fn limitation() -> Option<String> {
    None
}

/// Nothing stays open between calls on macOS.
pub fn release() {}

pub fn permissions() -> Vec<ComputerUsePermissionState> {
    vec![
        ComputerUsePermissionState {
            permission: ComputerUsePermission::ScreenRecording,
            granted: screen_recording_granted(),
        },
        ComputerUsePermissionState {
            permission: ComputerUsePermission::Accessibility,
            granted: accessibility_granted(),
        },
    ]
}

pub fn request_permission(permission: ComputerUsePermission) -> Result<(), String> {
    match permission {
        ComputerUsePermission::ScreenRecording => {
            if screen_recording_granted() {
                return Ok(());
            }
            if SCREEN_RECORDING_PROMPTED.swap(true, Ordering::SeqCst) {
                return open_privacy_pane("Privacy_ScreenCapture");
            }
            // SAFETY: takes no arguments; asks macOS to show its Screen Recording prompt for
            // this process. The answer arrives later, so the result is not used.
            unsafe { CGRequestScreenCaptureAccess() };
            Ok(())
        }
        ComputerUsePermission::Accessibility => {
            if accessibility_granted() {
                return Ok(());
            }
            if ACCESSIBILITY_PROMPTED.swap(true, Ordering::SeqCst) {
                return open_privacy_pane("Privacy_Accessibility");
            }
            // SAFETY: `kAXTrustedCheckOptionPrompt` is an immutable CFString constant exported
            // by ApplicationServices, valid for the life of the process.
            let prompt_key: &NSString = unsafe { kAXTrustedCheckOptionPrompt };
            let prompt = NSNumber::new_bool(true);
            let options = NSDictionary::from_slices(&[prompt_key], &[&*prompt]);
            // SAFETY: an NSDictionary is toll-free bridged to the CFDictionary this function
            // takes, and `options` stays alive for the call. The answer arrives later, so the
            // result is not used.
            unsafe { AXIsProcessTrustedWithOptions(Retained::as_ptr(&options).cast()) };
            Ok(())
        }
    }
}

/// Why the app cannot be seen or used yet, or `Ok` when both permissions are granted.
pub(crate) fn check_permissions() -> Result<(), String> {
    let missing = if !screen_recording_granted() {
        "Screen Recording"
    } else if !accessibility_granted() {
        "Accessibility"
    } else {
        return Ok(());
    };
    Err(format!(
        "KingsCode does not have the macOS {missing} permission. Ask the user to allow it in KingsCode Settings → Computer use."
    ))
}

/// The processes of a running app; several when it was opened more than once.
pub(crate) fn instances(app_id: &str) -> Vec<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(app_id))
        .to_vec()
}

pub fn running_apps() -> Vec<RunningApp> {
    let mut apps = Vec::new();
    for app in NSWorkspace::sharedWorkspace()
        .runningApplications()
        .to_vec()
    {
        // Background agents and menu bar extras have no windows to switch to.
        if app.isTerminated() || app.activationPolicy() != NSApplicationActivationPolicy::Regular {
            continue;
        }
        let Some(bundle_id) = app.bundleIdentifier() else {
            continue;
        };
        let app_id = bundle_id.to_string();
        let name = match app.localizedName() {
            Some(name) => name.to_string(),
            None => app_id.clone(),
        };
        apps.push(RunningApp {
            name,
            app_id,
            frontmost: app.isActive(),
            hidden: app.isHidden(),
        });
    }
    apps
}

/// Resolves the display name of an installed app bundle by bundle ID without launching it.
pub fn resolve_installed_app(app_id: &str) -> Option<String> {
    autoreleasepool(|_| {
        let Some(url) = NSWorkspace::sharedWorkspace()
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(app_id))
        else {
            return None;
        };
        bundle_display_name(&url)
    })
}

/// Scans standard macOS application directories for installed `.app` bundles.
pub fn installed_apps() -> Vec<InstalledApp> {
    autoreleasepool(|_| {
        let mut dirs: Vec<PathBuf> = vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
            PathBuf::from("/System/Applications/Utilities"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Applications"));
        }
        let mut apps = Vec::new();
        for dir in dirs {
            collect_app_bundles(&dir, 0, &mut apps);
        }
        apps
    })
}

fn collect_app_bundles(dir: &Path, depth: usize, out: &mut Vec<InstalledApp>) {
    // Cap recursion at 2 levels (e.g. `/Applications/Utilities/Terminal.app`).
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_app = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if is_app {
            if let Some(app) = read_app_bundle(&path) {
                out.push(app);
            }
        } else if path.is_dir() && !path.is_symlink() {
            collect_app_bundles(&path, depth + 1, out);
        }
    }
}

fn read_app_bundle(path: &Path) -> Option<InstalledApp> {
    let Some(path_str) = path.to_str() else {
        return None;
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(path_str));
    let Some(bundle) = NSBundle::bundleWithURL(&url) else {
        return None;
    };
    let Some(bundle_id) = bundle.bundleIdentifier() else {
        return None;
    };
    let app_id = bundle_id.to_string();
    let Some(name) = bundle_display_name(&url).or_else(|| {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_string)
    }) else {
        return None;
    };
    Some(InstalledApp { name, app_id })
}

fn bundle_display_name(url: &NSURL) -> Option<String> {
    if let Some(bundle) = NSBundle::bundleWithURL(url)
        && let Some(info) = bundle.infoDictionary()
    {
        for key in ["CFBundleDisplayName", "CFBundleName"] {
            if let Some(value) = info.objectForKey(&NSString::from_str(key))
                && let Ok(name) = value.downcast::<NSString>()
            {
                let text = name.to_string();
                if !text.trim().is_empty() {
                    return Some(text);
                }
            }
        }
    }
    url.lastPathComponent().map(|component| {
        let text = component.to_string();
        text.strip_suffix(".app")
            .map_or(text.clone(), str::to_string)
    })
}

/// Launches an unopened app or sends a macOS reopen event (like clicking its Dock icon) so an
/// app running with zero open windows creates or surfaces its default window.
pub(crate) fn open_or_reopen_app(app_id: &str) -> Result<(), String> {
    match Command::new("/usr/bin/open").arg("-b").arg(app_id).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("Could not open app `{app_id}` ({status}).")),
        Err(err) => Err(format!("Could not open app `{app_id}`: {err}")),
    }
}

fn screen_recording_granted() -> bool {
    // SAFETY: takes no arguments and only reads this process's permission state.
    unsafe { CGPreflightScreenCaptureAccess() }
}

fn accessibility_granted() -> bool {
    // SAFETY: takes no arguments and only reads this process's permission state.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Opens System Settings → Privacy & Security at `anchor`, where the user turns the
/// permission on for KingsCode.
fn open_privacy_pane(anchor: &str) -> Result<(), String> {
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{anchor}");
    match Command::new("/usr/bin/open").arg(&url).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("Could not open System Settings ({status}).")),
        Err(err) => Err(format!("Could not open System Settings: {err}")),
    }
}
