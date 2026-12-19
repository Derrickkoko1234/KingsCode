//! Screenshots of one app with ScreenCaptureKit, which leaves every other app out of the image
//! itself, so a window lying over the app never shows.
//!
//! When an approved app is not yet open, hidden, minimized, on another Space, or running with
//! zero open windows, capture surfaces or launches it automatically before taking the snapshot.
//! Screenshot capture and accessibility tree reading run in parallel.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSBitmapImageFileType, NSBitmapImageRep,
    NSImageCompressionFactor,
};
use objc2_core_foundation::{CFBoolean, CFString, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCRunningApplication, SCScreenshotManager, SCShareableContent,
    SCStreamConfiguration, SCWindow,
};

use super::{check_permissions, elements, instances, open_or_reopen_app};
use crate::view::{CaptureOptions, RawCapture, ScreenRect, image_size};

/// How long macOS may take to answer a single ScreenCaptureKit request.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for a newly launched, reopened, or unminimized window to appear on screen.
const SURFACE_TIMEOUT: Duration = Duration::from_secs(4);
/// Poll interval while waiting for a surfaced or launched window to appear.
const SURFACE_POLL_INTERVAL: Duration = Duration::from_millis(60);
/// Minimum dimension in points for a window to count as a real application window rather than
/// a 1x1 tracking helper or tiny menu-bar status icon.
const MIN_WINDOW_EDGE_POINTS: f64 = 24.0;
/// JPEG quality factor (0.0..=1.0). 0.78 keeps UI text crisp while cutting payload size ~85%
/// and encoding time ~8x compared to PNG.
const JPEG_QUALITY: f64 = 0.78;

pub(crate) fn capture(app_id: &str, options: CaptureOptions) -> Result<RawCapture, String> {
    autoreleasepool(|_| {
        if let Err(message) = check_permissions() {
            return Err(message);
        }
        let (content, display, area) = match find_or_surface_window(app_id) {
            Ok(found) => found,
            Err(message) => return Err(message),
        };

        let (screenshot_result, (elements, truncated)) = if options.screenshot && options.elements {
            std::thread::scope(|scope| {
                let ax_handle = scope.spawn(|| elements::read(app_id, &area));
                let shot = take_screenshot(&content, app_id, &display, &area);
                let ax = match ax_handle.join() {
                    Ok(result) => result,
                    Err(_) => (Vec::new(), true),
                };
                (shot, ax)
            })
        } else if options.screenshot {
            (
                take_screenshot(&content, app_id, &display, &area),
                (Vec::new(), false),
            )
        } else {
            let scale = display_scale(&content, app_id, &display);
            let (width, height) = image_size(area.width, area.height, scale);
            let shot = Ok(Screenshot {
                bytes: Vec::new(),
                mime_type: "image/jpeg",
                width,
                height,
            });
            let ax = if options.elements {
                elements::read(app_id, &area)
            } else {
                (Vec::new(), false)
            };
            (shot, ax)
        };

        let screenshot = match screenshot_result {
            Ok(screenshot) => screenshot,
            Err(message) => return Err(message),
        };
        Ok(RawCapture {
            image: screenshot.bytes,
            image_mime_type: screenshot.mime_type,
            image_width: screenshot.width,
            image_height: screenshot.height,
            area,
            elements,
            truncated,
        })
    })
}

/// Reads the current accessibility elements of an already-visible app without ever launching,
/// reopening, unhiding, or activating windows (used by mid-batch `waitFor` and live queries).
pub(crate) fn read_live_elements(app_id: &str) -> Result<Vec<crate::view::RawElement>, String> {
    autoreleasepool(|_| {
        if let Err(message) = check_permissions() {
            return Err(message);
        }
        let content = match shareable_content() {
            Ok(content) => content,
            Err(message) => return Err(message),
        };
        let (_, area) = match visible_area(&content, app_id) {
            Ok(found) => found,
            Err(message) => return Err(message),
        };
        let (elements, _) = elements::read(app_id, &area);
        Ok(elements)
    })
}

/// Finds an on-screen window for `app_id`, automatically unhiding, unminimizing, activating,
/// reopening, or launching the app when it currently has no window on screen.
fn find_or_surface_window(
    app_id: &str,
) -> Result<
    (
        Retained<SCShareableContent>,
        Retained<SCDisplay>,
        ScreenRect,
    ),
    String,
> {
    let content = match shareable_content() {
        Ok(content) => content,
        Err(message) => return Err(message),
    };
    if let Ok((display, area)) = visible_area(&content, app_id) {
        return Ok((content, display, area));
    }

    let running = instances(app_id);
    let mut reopened = false;
    if running.is_empty() {
        if let Err(message) = open_or_reopen_app(app_id) {
            return Err(message);
        }
        reopened = true;
    } else {
        for app in &running {
            app.unhide();
            app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
        }
        elements::unminimize_windows(app_id);
        if let Some(app) = elements::app_element(app_id) {
            // SAFETY: sets boolean attribute `AXFrontmost` to true.
            unsafe {
                app.set_attribute_value(&CFString::from_str("AXFrontmost"), CFBoolean::new(true))
            };
        }
    }

    let deadline = Instant::now() + SURFACE_TIMEOUT;
    let reopen_after = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        std::thread::sleep(SURFACE_POLL_INTERVAL);
        if let Ok(content) = shareable_content()
            && let Ok((display, area)) = visible_area(&content, app_id)
        {
            return Ok((content, display, area));
        }
        // If an already-running macOS app still has no window after unhide/unminimize/activate
        // (e.g. user closed its last window with Cmd+W), send a Dock-style reopen event.
        if !reopened && Instant::now() >= reopen_after {
            let _ = open_or_reopen_app(app_id);
            reopened = true;
        }
    }
    Err("The app has no window on screen even after trying to open and surface it.".to_string())
}

fn to_screen_rect(rect: CGRect) -> ScreenRect {
    ScreenRect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}

fn error_text(error: *mut NSError) -> String {
    // SAFETY: ScreenCaptureKit passes null or an error that lives for the callback.
    match unsafe { error.as_ref() } {
        Some(error) => format!(
            "macOS could not capture the screen: {}",
            error.localizedDescription()
        ),
        None => "macOS could not capture the screen.".to_string(),
    }
}

/// The windows, displays and apps macOS lets KingsCode capture now.
fn shareable_content() -> Result<Retained<SCShareableContent>, String> {
    let (sender, receiver) = mpsc::channel();
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: the pointer is null or a valid object for the length of the callback, and
            // retaining it keeps it alive afterwards. The object never changes, so it can move
            // to the waiting thread.
            let result = match unsafe { Retained::retain(content) } {
                Some(content) => Ok(content),
                None => Err(error_text(error)),
            };
            // The receiver is gone only when the wait timed out.
            let _ = sender.send(result);
        },
    );
    // SAFETY: the block takes the two pointers this method documents, and is kept by the
    // method until it ran.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &handler,
        );
    }
    match receiver.recv_timeout(CAPTURE_TIMEOUT) {
        Ok(result) => result,
        Err(_) => Err("macOS did not answer the screen capture request in time.".to_string()),
    }
}

fn belongs_to(window: &SCWindow, app_id: &str) -> bool {
    // SAFETY: reads immutable properties of a live object.
    match unsafe { window.owningApplication() } {
        Some(app) => unsafe { app.bundleIdentifier() }.to_string() == app_id,
        None => false,
    }
}

fn is_meaningful_frame(frame: &ScreenRect) -> bool {
    !frame.is_empty()
        && frame.width >= MIN_WINDOW_EDGE_POINTS
        && frame.height >= MIN_WINDOW_EDGE_POINTS
}

/// The display showing most of the app, and the part of it the app's windows cover.
/// Prefers normal application windows (`windowLayer == 0`) so menu-bar status icons or tiny
/// invisible helper windows do not hijack or stretch the capture rectangle.
fn visible_area(
    content: &SCShareableContent,
    app_id: &str,
) -> Result<(Retained<SCDisplay>, ScreenRect), String> {
    // SAFETY: reads immutable properties of live objects.
    let app_windows: Vec<(isize, ScreenRect)> = unsafe { content.windows() }
        .to_vec()
        .iter()
        .filter(|window| belongs_to(window, app_id))
        .map(|window| {
            let layer = unsafe { window.windowLayer() };
            let frame = to_screen_rect(unsafe { window.frame() });
            (layer, frame)
        })
        .filter(|(_, frame)| is_meaningful_frame(frame))
        .collect();

    let normal_frames: Vec<ScreenRect> = app_windows
        .iter()
        .filter(|(layer, _)| *layer == 0)
        .map(|(_, frame)| *frame)
        .collect();
    let frames: Vec<ScreenRect> = if normal_frames.is_empty() {
        // Fall back to floating panels below the status-bar layer (layer 25).
        app_windows
            .iter()
            .filter(|(layer, _)| *layer < 25)
            .map(|(_, frame)| *frame)
            .collect()
    } else {
        normal_frames
    };

    let mut best: Option<(Retained<SCDisplay>, ScreenRect, f64)> = None;
    // SAFETY: as above.
    for display in unsafe { content.displays() }.to_vec() {
        let display_frame = to_screen_rect(unsafe { display.frame() });
        let mut area: Option<ScreenRect> = None;
        let mut covered = 0.0;
        for frame in &frames {
            let Some(visible) = frame.intersection(&display_frame) else {
                continue;
            };
            covered += visible.width * visible.height;
            area = Some(match area {
                Some(area) => area.union(&visible),
                None => visible,
            });
        }
        let is_better = match &best {
            Some((_, _, best_covered)) => covered > *best_covered,
            None => true,
        };
        if let Some(area) = area
            && is_better
        {
            best = Some((display, area, covered));
        }
    }
    match best {
        Some((display, area, _)) => Ok((display, area)),
        None => Err(
            "The app has no window on screen. It may be hidden, minimized, on another desktop, or not running."
                .to_string(),
        ),
    }
}

struct Screenshot {
    bytes: Vec<u8>,
    mime_type: &'static str,
    width: u32,
    height: u32,
}

fn content_filter(
    content: &SCShareableContent,
    app_id: &str,
    display: &SCDisplay,
) -> Retained<SCContentFilter> {
    // SAFETY: reads immutable properties of live objects.
    let apps: Vec<Retained<SCRunningApplication>> = unsafe { content.applications() }
        .to_vec()
        .into_iter()
        .filter(|app| unsafe { app.bundleIdentifier() }.to_string() == app_id)
        .collect();
    // SAFETY: the display and apps come from the same shareable content.
    unsafe {
        SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            display,
            &NSArray::from_retained_slice(&apps),
            &NSArray::<SCWindow>::new(),
        )
    }
}

fn display_scale(content: &SCShareableContent, app_id: &str, display: &SCDisplay) -> f64 {
    let filter = content_filter(content, app_id, display);
    // SAFETY: available from macOS 14, which computer use requires.
    f64::from(unsafe { filter.pointPixelScale() })
}

fn take_screenshot(
    content: &SCShareableContent,
    app_id: &str,
    display: &SCDisplay,
    area: &ScreenRect,
) -> Result<Screenshot, String> {
    let filter = content_filter(content, app_id, display);
    // SAFETY: available from macOS 14, which computer use requires.
    let scale = f64::from(unsafe { filter.pointPixelScale() });
    let (width, height) = image_size(area.width, area.height, scale);
    let display_frame = to_screen_rect(unsafe { display.frame() });
    // SAFETY: plain setters on a new object. The source rectangle is in the display's own
    // space, whose origin is the display's corner.
    let configuration = unsafe {
        let configuration = SCStreamConfiguration::new();
        configuration.setSourceRect(CGRect {
            origin: CGPoint {
                x: area.x - display_frame.x,
                y: area.y - display_frame.y,
            },
            size: CGSize {
                width: area.width,
                height: area.height,
            },
        });
        configuration.setWidth(width as usize);
        configuration.setHeight(height as usize);
        configuration.setShowsCursor(false);
        configuration
    };

    let (sender, receiver) = mpsc::channel();
    let handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        // SAFETY: null or a valid image for the length of the callback.
        let result = match unsafe { image.as_ref() } {
            Some(image) => encode_image(image),
            None => Err(error_text(error)),
        };
        let _ = sender.send(result);
    });
    // SAFETY: the block takes the two pointers this method documents.
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &configuration,
            Some(&handler),
        );
    }
    match receiver.recv_timeout(CAPTURE_TIMEOUT) {
        Ok(Ok((bytes, mime_type))) => Ok(Screenshot {
            bytes,
            mime_type,
            width,
            height,
        }),
        Ok(Err(message)) => Err(message),
        Err(_) => Err("macOS did not finish the screenshot in time.".to_string()),
    }
}

fn encode_image(image: &CGImage) -> Result<(Vec<u8>, &'static str), String> {
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
    let quality = NSNumber::new_f64(JPEG_QUALITY);
    // SAFETY: `NSImageCompressionFactor` is an immutable AppKit key valid for the process life,
    // and `NSNumber` is a valid `AnyObject` value for JPEG compression factor.
    let jpeg_props = unsafe {
        let key: &NSString = NSImageCompressionFactor;
        let value: &AnyObject = &*Retained::as_ptr(&quality).cast::<AnyObject>();
        NSDictionary::from_slices(&[key], &[value])
    };
    let jpeg_data = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::JPEG, &jpeg_props)
    };
    if let Some(data) = jpeg_data {
        return Ok((data.to_vec(), "image/jpeg"));
    }
    // Fallback to PNG if AppKit ever refuses JPEG encoding for an unusual colorspace.
    let png_data = unsafe {
        bitmap.representationUsingType_properties(
            NSBitmapImageFileType::PNG,
            &NSDictionary::<NSString, AnyObject>::new(),
        )
    };
    match png_data {
        Some(data) => Ok((data.to_vec(), "image/png")),
        None => Err("Encoding the screenshot failed.".to_string()),
    }
}
