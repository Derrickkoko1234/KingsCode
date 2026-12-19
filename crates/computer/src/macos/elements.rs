//! Reads and presses what is in an app's windows with the macOS Accessibility API.
//!
//! Uses batched `AXUIElementCopyMultipleAttributeValues` IPCs, `AXVisibleChildren` where
//! supported, focused-window-first traversal, and live `AXUIElement` handles so snapshots
//! complete in milliseconds instead of hitting multi-second timeouts.

use std::collections::HashSet;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use objc2::rc::autoreleasepool;
use objc2_application_services::{
    AXCopyMultipleAttributeOptions, AXError, AXUIElement, AXValue, AXValueType,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};

use super::instances;
use crate::view::{
    ElementRef, MAX_DEPTH, MAX_ELEMENTS, MAX_VISITED_NODES, RawElement, ScreenRect, clean_text,
};

/// Upper bound on accessibility tree traversal so even pathological apps stay snappy.
const READ_TIME_LIMIT: Duration = Duration::from_millis(1_200);
/// Seconds one IPC message may take before timing out.
const MESSAGE_TIMEOUT_SECONDS: f32 = 0.25;

/// Containers that say nothing by themselves. Their contents are still read.
const LAYOUT_ROLES: &[&str] = &[
    "AXGroup",
    "AXUnknown",
    "AXSplitGroup",
    "AXSplitter",
    "AXScrollArea",
    "AXLayoutArea",
    "AXLayoutItem",
    "AXList",
    "AXRow",
    "AXColumn",
    "AXCell",
];

/// Leaf roles that do not contain interactive descendants, skipping redundant `AXChildren` IPCs.
const LEAF_ROLES: &[&str] = &[
    "AXStaticText",
    "AXImage",
    "AXSplitter",
    "AXScrollBar",
    "AXValueIndicator",
    "AXBusyIndicator",
    "AXProgressIndicator",
    "AXRelevanceIndicator",
];

/// Live accessibility handle kept alongside a snapshot so actions target the element in O(1)
/// without re-walking from `AXApplication`.
#[derive(Debug, Clone)]
pub(crate) struct ElementHandle(CFRetained<AXUIElement>);

impl ElementHandle {
    /// Whether two live accessibility handles refer to the same UI element (`CFEqual`).
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

// SAFETY: Apple's `AXUIElementRef` is an immutable, thread-safe Mach port wrapper with atomic
// CoreFoundation reference counting, and per-thread tool calls are serialized by `call_lock`.
unsafe impl Send for ElementHandle {}
unsafe impl Sync for ElementHandle {}

/// Process IDs for which `AXManualAccessibility` has already been enabled.
fn manual_ax_pids() -> &'static Mutex<HashSet<i32>> {
    static PIDS: OnceLock<Mutex<HashSet<i32>>> = OnceLock::new();
    PIDS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn attr_array(names: &[&str]) -> CFRetained<CFArray> {
    let strings: Vec<CFRetained<CFString>> =
        names.iter().map(|name| CFString::from_str(name)).collect();
    let array = CFArray::from_retained_objects(&strings);
    // SAFETY: `CFArray<CFString>` has the exact same layout as opaque `CFArray`.
    unsafe { CFRetained::cast_unchecked::<CFArray>(array) }
}

fn copy_multiple(element: &AXUIElement, attributes: &CFArray) -> Option<Vec<CFRetained<CFType>>> {
    let mut raw: *const CFArray = std::ptr::null();
    // SAFETY: `raw` is a valid out-pointer; `empty()` lets unsupported attributes return sentinel
    // `AXError` values instead of aborting the batch.
    let error = unsafe {
        element.copy_multiple_attribute_values(
            attributes,
            AXCopyMultipleAttributeOptions::empty(),
            NonNull::from(&mut raw),
        )
    };
    if error != AXError::Success {
        return None;
    }
    let array = match NonNull::new(raw.cast_mut()) {
        // SAFETY: "copy" transfers ownership to us.
        Some(ptr) => unsafe { CFRetained::from_raw(ptr) },
        None => return None,
    };
    // SAFETY: Accessibility API always populates this array with CoreFoundation objects.
    let typed = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(array) };
    Some(typed.to_vec())
}

pub(super) fn attribute(element: &AXUIElement, name: &str) -> Option<CFRetained<CFType>> {
    let mut value: *const CFType = std::ptr::null();
    // SAFETY: `value` is a valid place for the result.
    let error = unsafe {
        element.copy_attribute_value(&CFString::from_str(name), NonNull::from(&mut value))
    };
    if error != AXError::Success {
        return None;
    }
    // SAFETY: a "copy" function hands over a reference, which the wrapper releases.
    NonNull::new(value.cast_mut()).map(|value| unsafe { CFRetained::from_raw(value) })
}

fn cf_text(value: &CFType) -> Option<String> {
    if let Some(text) = value.downcast_ref::<CFString>() {
        return clean_text(&text.to_string());
    }
    if let Some(flag) = value.downcast_ref::<CFBoolean>() {
        return Some(flag.as_bool().to_string());
    }
    match value.downcast_ref::<CFNumber>() {
        Some(number) => number.as_f64().map(|number| number.to_string()),
        None => None,
    }
}

fn cf_flag(value: &CFType) -> Option<bool> {
    value.downcast_ref::<CFBoolean>().map(|flag| flag.as_bool())
}

fn cf_struct<T: Default>(value: &CFType, kind: AXValueType) -> Option<T> {
    let Some(ax_value) = value.downcast_ref::<AXValue>() else {
        return None;
    };
    // SAFETY: `ax_value` is a live `AXValue` retained for this call.
    if unsafe { ax_value.r#type() } != kind {
        return None;
    }
    let mut result = T::default();
    // SAFETY: `result` matches `kind` verified above.
    let copied = unsafe { ax_value.value(kind, NonNull::from(&mut result).cast()) };
    if copied { Some(result) } else { None }
}

fn cf_rect(value: &CFType) -> Option<ScreenRect> {
    cf_struct::<CGRect>(value, AXValueType::CGRect).map(|rect| ScreenRect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    })
}

fn cf_elements(value: &CFType) -> Option<Vec<CFRetained<AXUIElement>>> {
    let Some(array) = value.downcast_ref::<CFArray>() else {
        return None;
    };
    // SAFETY: Accessibility API arrays hold CFType elements, each checked via `downcast` below.
    let typed = unsafe { &*(std::ptr::from_ref(array).cast::<CFArray<CFType>>()) };
    Some(
        typed
            .to_vec()
            .into_iter()
            .filter_map(|child| child.downcast::<AXUIElement>().ok())
            .collect(),
    )
}

fn flag_attribute(element: &AXUIElement, name: &str) -> Option<bool> {
    attribute(element, name).and_then(|value| cf_flag(&value))
}

pub(super) fn element_attribute(
    element: &AXUIElement,
    name: &str,
) -> Option<CFRetained<AXUIElement>> {
    attribute(element, name).and_then(|value| value.downcast::<AXUIElement>().ok())
}

fn element_list_attribute(element: &AXUIElement, name: &str) -> Vec<CFRetained<AXUIElement>> {
    let Some(value) = attribute(element, name) else {
        return Vec::new();
    };
    match cf_elements(&value) {
        Some(elements) => elements,
        None => Vec::new(),
    }
}

fn children(element: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
    element_list_attribute(element, "AXChildren")
}

/// The app's accessibility element; the first instance when it was opened more than once.
pub(super) fn app_element(app_id: &str) -> Option<CFRetained<AXUIElement>> {
    let apps = instances(app_id);
    let Some(app) = apps.first() else {
        return None;
    };
    // SAFETY: any process ID is accepted; messages to one that quit just fail.
    let element = unsafe { AXUIElement::new_application(app.processIdentifier()) };
    unsafe { element.set_messaging_timeout(MESSAGE_TIMEOUT_SECONDS) };
    Some(element)
}

/// Unminimizes any minimized windows belonging to `app_id` and raises them. Returns whether any
/// window was restored from the Dock.
pub(crate) fn unminimize_windows(app_id: &str) -> bool {
    autoreleasepool(|_| {
        let Some(app) = app_element(app_id) else {
            return false;
        };
        let mut restored = false;
        for window in element_list_attribute(&app, "AXWindows") {
            if flag_attribute(&window, "AXMinimized") == Some(true) {
                // SAFETY: sets boolean attribute `AXMinimized` to false and raises the window.
                let error = unsafe {
                    window.set_attribute_value(
                        &CFString::from_str("AXMinimized"),
                        CFBoolean::new(false),
                    )
                };
                if error == AXError::Success {
                    unsafe {
                        let _ = window.perform_action(&CFString::from_str("AXRaise"));
                    }
                    restored = true;
                }
            }
        }
        restored
    })
}

/// Enables Chromium/Electron accessibility once per process ID instead of every capture.
fn ensure_manual_accessibility(app: &AXUIElement, pid: i32) {
    let already_set = match manual_ax_pids().lock() {
        Ok(mut set) => !set.insert(pid),
        Err(_) => false,
    };
    if already_set {
        return;
    }
    // SAFETY: sets a boolean attribute to a boolean. Non-Electron apps ignore it.
    unsafe {
        app.set_attribute_value(
            &CFString::from_str("AXManualAccessibility"),
            CFBoolean::new(true),
        )
    };
}

/// The elements inside `area`, and whether some were left out.
pub(super) fn read(app_id: &str, area: &ScreenRect) -> (Vec<RawElement>, bool) {
    autoreleasepool(|_| {
        let apps = instances(app_id);
        let Some(running) = apps.first() else {
            return (Vec::new(), false);
        };
        let pid = running.processIdentifier();
        // SAFETY: valid PID from `NSRunningApplication`.
        let app = unsafe { AXUIElement::new_application(pid) };
        unsafe { app.set_messaging_timeout(MESSAGE_TIMEOUT_SECONDS) };
        ensure_manual_accessibility(&app, pid);

        let mut reader = Reader {
            area,
            deadline: Instant::now() + READ_TIME_LIMIT,
            elements: Vec::with_capacity(128),
            visited: 0,
            truncated: false,
            node_attrs: attr_array(&[
                "AXRole",
                "AXSubrole",
                "AXTitle",
                "AXDescription",
                "AXPlaceholderValue",
                "AXValue",
                "AXFrame",
                "AXEnabled",
                "AXFocused",
                "AXSelected",
                "AXVisibleChildren",
            ]),
            pos_size_attrs: attr_array(&["AXPosition", "AXSize"]),
        };

        // Read open menus first so dropdown/context menu items are never dropped by MAX_ELEMENTS,
        // then prioritize the focused/main window so active controls land before background ones.
        let mut roots = Vec::new();
        if let Some(menubar) = element_attribute(&app, "AXMenuBar") {
            for item in children(&menubar) {
                if flag_attribute(&item, "AXSelected") == Some(true) {
                    roots.push(item);
                }
            }
        }
        let focused = element_attribute(&app, "AXFocusedWindow")
            .or_else(|| element_attribute(&app, "AXMainWindow"));
        if let Some(ref win) = focused {
            roots.push(win.clone());
        }
        for win in element_list_attribute(&app, "AXWindows") {
            if !roots.iter().any(|existing| existing == &win) {
                roots.push(win);
            }
        }
        if roots.is_empty() {
            reader.read_children(&app, &mut Vec::new(), "AXApplication");
        } else {
            for (index, root) in roots.iter().enumerate() {
                if reader.at_limit() {
                    reader.truncated = true;
                    break;
                }
                if flag_attribute(root, "AXMinimized") == Some(true) {
                    continue;
                }
                let mut path = vec![index];
                reader.read_element(root, &mut path, "AXApplication");
            }
        }
        (reader.elements, reader.truncated)
    })
}

struct Reader<'a> {
    area: &'a ScreenRect,
    deadline: Instant,
    elements: Vec<RawElement>,
    visited: usize,
    truncated: bool,
    node_attrs: CFRetained<CFArray>,
    pos_size_attrs: CFRetained<CFArray>,
}

impl Reader<'_> {
    fn at_limit(&self) -> bool {
        self.elements.len() >= MAX_ELEMENTS
            || self.visited >= MAX_VISITED_NODES
            || Instant::now() >= self.deadline
    }

    fn fallback_frame(&self, element: &AXUIElement) -> Option<ScreenRect> {
        let Some(values) = copy_multiple(element, &self.pos_size_attrs) else {
            return None;
        };
        let position = values
            .first()
            .and_then(|v| cf_struct::<CGPoint>(v, AXValueType::CGPoint));
        let size = values
            .get(1)
            .and_then(|v| cf_struct::<CGSize>(v, AXValueType::CGSize));
        match (position, size) {
            (Some(position), Some(size)) => Some(ScreenRect {
                x: position.x,
                y: position.y,
                width: size.width,
                height: size.height,
            }),
            _ => None,
        }
    }

    fn read_children(&mut self, parent: &AXUIElement, path: &mut Vec<usize>, parent_role: &str) {
        self.read_child_list(&children(parent), path, parent_role);
    }

    fn read_child_list(
        &mut self,
        list: &[CFRetained<AXUIElement>],
        path: &mut Vec<usize>,
        parent_role: &str,
    ) {
        if path.len() >= MAX_DEPTH {
            self.truncated = true;
            return;
        }
        for (index, child) in list.iter().enumerate() {
            if self.at_limit() {
                self.truncated = true;
                return;
            }
            path.push(index);
            self.read_element(child, path, parent_role);
            path.pop();
        }
    }

    fn read_element(
        &mut self,
        element: &CFRetained<AXUIElement>,
        path: &mut Vec<usize>,
        parent_role: &str,
    ) {
        self.visited += 1;
        let Some(values) = copy_multiple(element, &self.node_attrs) else {
            return;
        };
        let role = match values.first().and_then(|v| cf_text(v)) {
            Some(role) => role,
            None => "AXUnknown".to_string(),
        };
        let subrole = values.get(1).and_then(|v| cf_text(v));
        let name = values
            .get(2)
            .and_then(|v| cf_text(v))
            .or_else(|| values.get(3).and_then(|v| cf_text(v)))
            .or_else(|| values.get(4).and_then(|v| cf_text(v)));
        let is_password = subrole.as_deref() == Some("AXSecureTextField");
        let value = if is_password {
            None
        } else {
            values.get(5).and_then(|v| cf_text(v))
        };
        let mut frame = values.get(6).and_then(|v| cf_rect(v));
        if frame.is_none() && !LAYOUT_ROLES.contains(&role.as_str()) {
            frame = self.fallback_frame(element);
        }

        // Prune scrolled-away rows and off-screen subtrees before fetching their children.
        let is_outside =
            frame.is_some_and(|frame| !frame.is_empty() && frame.intersection(self.area).is_none());
        let is_menu = role.starts_with("AXMenu");
        if is_outside && !is_menu && parent_role != "AXApplication" {
            return;
        }

        let is_closed_menu =
            role == "AXMenuBarItem" && values.get(9).and_then(|v| cf_flag(v)) != Some(true);
        let is_layout = LAYOUT_ROLES.contains(&role.as_str());
        if !is_layout || name.is_some() || value.is_some() {
            let enabled = values.get(7).and_then(|v| cf_flag(v)) != Some(false);
            let focused = values.get(8).and_then(|v| cf_flag(v)) == Some(true);
            self.elements.push(RawElement {
                reference: ElementRef {
                    path: path.clone(),
                    role: role.clone(),
                    name,
                },
                value,
                enabled,
                focused,
                frame,
                handle: Some(ElementHandle(element.clone())),
            });
        }
        if is_closed_menu || LEAF_ROLES.contains(&role.as_str()) {
            return;
        }
        // Prefer `AXVisibleChildren` when the app exposes it (e.g. tables, outlines, scroll areas)
        // so we never materialize thousands of off-screen rows.
        if let Some(visible) = values.get(10).and_then(|v| cf_elements(v)) {
            if !visible.is_empty() {
                self.read_child_list(&visible, path, &role);
                return;
            }
            // An empty `AXVisibleChildren` on a scroll/table/list/outline means nothing is visible.
            if matches!(
                role.as_str(),
                "AXTable" | "AXOutline" | "AXList" | "AXScrollArea"
            ) {
                return;
            }
        }
        self.read_children(element, path, &role);
    }
}

/// Validates a live element handle (O(1) single batched IPC) and returns its element and frame.
fn resolve_live(
    app_id: &str,
    raw: &RawElement,
) -> Result<(CFRetained<AXUIElement>, Option<ScreenRect>), String> {
    if let Some(handle) = &raw.handle {
        let attrs = attr_array(&[
            "AXRole",
            "AXTitle",
            "AXDescription",
            "AXPlaceholderValue",
            "AXFrame",
        ]);
        if let Some(values) = copy_multiple(&handle.0, &attrs) {
            let role = match values.first().and_then(|v| cf_text(v)) {
                Some(role) => role,
                None => "AXUnknown".to_string(),
            };
            let name = values
                .get(1)
                .and_then(|v| cf_text(v))
                .or_else(|| values.get(2).and_then(|v| cf_text(v)))
                .or_else(|| values.get(3).and_then(|v| cf_text(v)));
            if role == raw.reference.role && name == raw.reference.name {
                let mut frame = values.get(4).and_then(|v| cf_rect(v));
                if frame.is_none() {
                    let ps_attrs = attr_array(&["AXPosition", "AXSize"]);
                    if let Some(ps) = copy_multiple(&handle.0, &ps_attrs) {
                        let pos = ps
                            .first()
                            .and_then(|v| cf_struct::<CGPoint>(v, AXValueType::CGPoint));
                        let size = ps
                            .get(1)
                            .and_then(|v| cf_struct::<CGSize>(v, AXValueType::CGSize));
                        if let (Some(pos), Some(size)) = (pos, size) {
                            frame = Some(ScreenRect {
                                x: pos.x,
                                y: pos.y,
                                width: size.width,
                                height: size.height,
                            });
                        }
                    }
                }
                return Ok((handle.0.clone(), frame));
            }
        }
        return Err(element_changed());
    }
    // Fallback when no live handle is cached.
    let Some(mut element) = app_element(app_id) else {
        return Err("The app is no longer running.".to_string());
    };
    for index in &raw.reference.path {
        let next = children(&element).into_iter().nth(*index);
        element = match next {
            Some(child) => child,
            None => return Err(element_changed()),
        };
    }
    let attrs = attr_array(&[
        "AXRole",
        "AXTitle",
        "AXDescription",
        "AXPlaceholderValue",
        "AXFrame",
    ]);
    let Some(values) = copy_multiple(&element, &attrs) else {
        return Err(element_changed());
    };
    let role = match values.first().and_then(|v| cf_text(v)) {
        Some(role) => role,
        None => "AXUnknown".to_string(),
    };
    let name = values
        .get(1)
        .and_then(|v| cf_text(v))
        .or_else(|| values.get(2).and_then(|v| cf_text(v)))
        .or_else(|| values.get(3).and_then(|v| cf_text(v)));
    if role == raw.reference.role && name == raw.reference.name {
        let frame = values.get(4).and_then(|v| cf_rect(v));
        Ok((element, frame))
    } else {
        Err(element_changed())
    }
}

fn element_changed() -> String {
    "The app's window changed since the last snapshot, so that element is gone. Take a new snapshot."
        .to_string()
}

pub(crate) fn locate_element(app_id: &str, raw: &RawElement) -> Result<Option<ScreenRect>, String> {
    autoreleasepool(|_| match resolve_live(app_id, raw) {
        Ok((_, frame)) => Ok(frame.filter(|frame| !frame.is_empty())),
        Err(message) => Err(message),
    })
}

/// Presses the element through the app itself. `false` when it has no press action.
pub(crate) fn press_element(app_id: &str, raw: &RawElement) -> Result<bool, String> {
    autoreleasepool(|_| {
        let (element, _) = match resolve_live(app_id, raw) {
            Ok(found) => found,
            Err(message) => return Err(message),
        };
        // SAFETY: performs a named action; an element without it reports an error.
        let error = unsafe { element.perform_action(&CFString::from_str("AXPress")) };
        match error {
            // An app that opens a dialog answers only once the dialog closes, so a timeout
            // means the press arrived.
            AXError::Success | AXError::CannotComplete => Ok(true),
            _ => Ok(false),
        }
    })
}

/// Moves the keyboard focus to the element. `false` when the app does not let it.
pub(crate) fn focus_element(app_id: &str, raw: &RawElement) -> Result<bool, String> {
    autoreleasepool(|_| {
        let (element, _) = match resolve_live(app_id, raw) {
            Ok(found) => found,
            Err(message) => return Err(message),
        };
        // SAFETY: sets a boolean attribute to a boolean.
        let error = unsafe {
            element.set_attribute_value(&CFString::from_str("AXFocused"), CFBoolean::new(true))
        };
        // Some apps accept the request and ignore it, so ask what happened.
        Ok(error == AXError::Success && flag_attribute(&element, "AXFocused") == Some(true))
    })
}
