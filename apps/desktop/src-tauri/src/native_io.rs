//! Native drag-out and clipboard access for the webview (macOS AppKit; other platforms report
//! "unsupported" and the webview falls back to web APIs).

use std::path::{Path, PathBuf};

/// Validates a path the webview wants to drag out: absolute and existing, so a bad request
/// cannot start a drag that carries nothing.
pub fn validate_drag_path(raw: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err("Only absolute paths can be dragged out.".to_string());
    }
    match path.try_exists() {
        Ok(true) => Ok(path),
        Ok(false) => Err("The file does not exist on this computer.".to_string()),
        Err(error) => Err(format!("Could not read the file: {error}")),
    }
}

/// Builds the file URL string a drag item carries for `path`.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn file_url_string(path: &Path) -> Result<String, String> {
    match url::Url::from_file_path(path) {
        Ok(url) => Ok(url.into()),
        Err(()) => Err("The path cannot be expressed as a file URL.".to_string()),
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::OnceCell;
    use std::path::Path;

    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{
        NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
        NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSPasteboardTypeString,
        NSPasteboardWriting, NSView, NSWorkspace,
    };
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSURL};

    // Drag source offering copy to every drop target, including other apps.
    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "KingsCodeFileDragSource"]
        struct FileDragSource;

        unsafe impl NSObjectProtocol for FileDragSource {}

        unsafe impl NSDraggingSource for FileDragSource {
            #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
            fn source_operation_mask(
                &self,
                _session: &NSDraggingSession,
                _context: NSDraggingContext,
            ) -> NSDragOperation {
                NSDragOperation::Copy | NSDragOperation::Generic
            }
        }
    );

    impl FileDragSource {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(());
            unsafe { msg_send![super(this), init] }
        }
    }

    thread_local! {
        /// The session keeps no strong reference to its source, so one lives for the process.
        static SOURCE: OnceCell<Retained<FileDragSource>> = const { OnceCell::new() };
    }

    fn shared_source(mtm: MainThreadMarker) -> Retained<FileDragSource> {
        SOURCE.with(|cell| cell.get_or_init(|| FileDragSource::new(mtm)).clone())
    }

    /// The left-button event that started (or continues) the drag. A command arrives after the
    /// original mouse event was handled, so when AppKit holds no suitable current event one is
    /// synthesised at the cursor: the button is still down, which is all a drag session needs.
    fn drag_event(mtm: MainThreadMarker, view: &NSView) -> Option<Retained<NSEvent>> {
        let app = NSApplication::sharedApplication(mtm);
        if let Some(current) = app.currentEvent() {
            let kind = current.r#type();
            if kind == NSEventType::LeftMouseDown || kind == NSEventType::LeftMouseDragged {
                return Some(current);
            }
        }
        let Some(window) = view.window() else {
            return None;
        };
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::LeftMouseDragged,
            window.mouseLocationOutsideOfEventStream(),
            NSEventModifierFlags::empty(),
            0.0,
            window.windowNumber(),
            None,
            0,
            1,
            1.0,
        )
    }

    /// Starts a native drag of `path` from `view`. Must run on the main thread.
    pub fn begin_drag(mtm: MainThreadMarker, view: &NSView, path: &Path) -> Result<(), String> {
        let url_string = match super::file_url_string(path) {
            Ok(url) => url,
            Err(error) => return Err(error),
        };
        let Some(url) = NSURL::URLWithString(&NSString::from_str(&url_string)) else {
            return Err("The file URL is invalid.".to_string());
        };
        let Some(event) = drag_event(mtm, view) else {
            return Err("No mouse event is available to start the drag.".to_string());
        };

        let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*url);
        let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), writer);
        let icon = NSWorkspace::sharedWorkspace()
            .iconForFile(&NSString::from_str(&path.to_string_lossy()));
        let origin = view.convertPoint_fromView(event.locationInWindow(), None);
        let frame = NSRect::new(
            NSPoint::new(origin.x - 24.0, origin.y - 24.0),
            NSSize::new(48.0, 48.0),
        );
        unsafe { item.setDraggingFrame_contents(frame, Some(&icon)) };

        let items = NSArray::from_retained_slice(&[item]);
        let source = shared_source(mtm);
        view.beginDraggingSessionWithItems_event_source(
            &items,
            &event,
            ProtocolObject::from_ref(&*source),
        );
        Ok(())
    }

    /// Plain text on the general pasteboard.
    pub fn clipboard_text() -> Option<String> {
        let pasteboard = objc2_app_kit::NSPasteboard::generalPasteboard();
        let text = unsafe { pasteboard.stringForType(NSPasteboardTypeString) };
        text.map(|text| text.to_string())
    }
}

/// Starts a native macOS file drag of `path` from the main window. Resolves `false` where native
/// drag-out is unsupported so the webview keeps its HTML5 drag.
#[tauri::command]
pub fn start_file_drag(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    path: String,
) -> Result<bool, String> {
    let path = match validate_drag_path(&path) {
        Ok(path) => path,
        Err(error) => return Err(error),
    };
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSView;

        let ns_view = match window.ns_view() {
            Ok(pointer) => pointer,
            Err(error) => return Err(format!("The window has no native view: {error}")),
        };
        let address = ns_view as usize;
        let run = move || -> Result<(), String> {
            let Some(mtm) = MainThreadMarker::new() else {
                return Err("Native drag must start on the main thread.".to_string());
            };
            // SAFETY: `ns_view` is the live content view of the window, used on the main thread
            // inside this call only.
            let view: &NSView = unsafe { &*(address as *const NSView) };
            imp::begin_drag(mtm, view, &path)
        };
        if MainThreadMarker::new().is_some() {
            return match run() {
                Ok(()) => Ok(true),
                Err(error) => Err(error),
            };
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        if let Err(error) = app.run_on_main_thread(move || {
            let _ = sender.send(run());
        }) {
            return Err(format!("Could not reach the main thread: {error}"));
        }
        match receiver.recv_timeout(std::time::Duration::from_secs(2)) {
            Ok(Ok(())) => Ok(true),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("The drag did not start in time.".to_string()),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, window, path);
        Ok(false)
    }
}

/// Plain text on the system clipboard; `None` when it holds none, or off macOS (the webview
/// then reads through `navigator.clipboard`).
#[tauri::command]
pub fn read_clipboard_text() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        imp::clipboard_text()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_paths_must_be_absolute_and_exist() {
        assert!(validate_drag_path("relative/file.txt").is_err());
        let dir = tempfile::tempdir();
        let Ok(dir) = dir else {
            return;
        };
        let file = dir.path().join("a.txt");
        assert!(validate_drag_path(&file.to_string_lossy()).is_err());
        assert!(std::fs::write(&file, "x").is_ok());
        assert_eq!(
            validate_drag_path(&file.to_string_lossy()),
            Ok(file.clone())
        );
    }

    #[test]
    fn file_urls_percent_encode_the_path() {
        let dir = tempfile::tempdir();
        let Ok(dir) = dir else {
            return;
        };
        let file = dir.path().join("with space.txt");
        let url = file_url_string(&file);
        assert!(
            matches!(&url, Ok(value) if value.starts_with("file://") && value.ends_with("with%20space.txt"))
        );
    }
}
