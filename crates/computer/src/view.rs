//! What an agent sees of one app: a screenshot of its windows and the elements in them.
//!
//! Backends report positions in the operating system's own screen units. Agents only ever see
//! screenshot pixels, so this module converts between the two.

use std::collections::HashMap;

use serde::Serialize;

/// Most elements one view lists; a longer tree is cut and marked truncated.
pub(crate) const MAX_ELEMENTS: usize = 400;
/// Most accessibility nodes visited in a single capture so huge container trees cannot burn the budget.
pub(crate) const MAX_VISITED_NODES: usize = 2_000;
/// Deepest level of an app's element tree that is read.
pub(crate) const MAX_DEPTH: usize = 40;
/// Longest element name or value returned.
pub(crate) const MAX_TEXT_CHARS: usize = 200;
/// Longest side of a screenshot in pixels. 1280px keeps UI labels crisp while cutting
/// image encoding, transfer size, and vision token latency significantly.
pub(crate) const MAX_IMAGE_EDGE: f64 = 1_280.0;

/// What parts of an app to collect during a capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureOptions {
    /// Capture and encode the screenshot image.
    pub screenshot: bool,
    /// Walk and return the accessibility element tree.
    pub elements: bool,
}

impl CaptureOptions {
    pub const FULL: Self = Self {
        screenshot: true,
        elements: true,
    };

    pub const SCREENSHOT_ONLY: Self = Self {
        screenshot: true,
        elements: false,
    };

    pub const ELEMENTS_ONLY: Self = Self {
        screenshot: false,
        elements: true,
    };
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self::FULL
    }
}

/// A rectangle in the operating system's screen units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScreenRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ScreenRect {
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    /// The smallest rectangle holding both.
    pub fn union(&self, other: &ScreenRect) -> ScreenRect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        ScreenRect {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }

    /// The part of this rectangle inside `other`, or `None` when they do not overlap.
    pub fn intersection(&self, other: &ScreenRect) -> Option<ScreenRect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let clipped = ScreenRect {
            x,
            y,
            width: (self.x + self.width).min(other.x + other.width) - x,
            height: (self.y + self.height).min(other.y + other.height) - y,
        };
        if clipped.is_empty() {
            None
        } else {
            Some(clipped)
        }
    }
}

/// Finds an element again later: child positions from the app's root, plus what it looked like,
/// so a changed window is noticed instead of the wrong element being pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ElementRef {
    pub path: Vec<usize>,
    pub role: String,
    pub name: Option<String>,
}

/// One element as a backend read it.
#[derive(Debug, Clone)]
pub(crate) struct RawElement {
    pub reference: ElementRef,
    /// What the element holds (a field's text). Never set for password fields.
    pub value: Option<String>,
    pub enabled: bool,
    pub focused: bool,
    /// Its position on screen, when the app reports one.
    pub frame: Option<ScreenRect>,
    /// Live macOS accessibility handle for O(1) element lookup without re-walking the tree.
    #[cfg(target_os = "macos")]
    pub handle: Option<crate::macos::ElementHandle>,
}

/// One capture as a backend made it.
pub(crate) struct RawCapture {
    /// Encoded screenshot bytes (empty when `CaptureOptions::screenshot` is false).
    pub image: Vec<u8>,
    pub image_mime_type: &'static str,
    pub image_width: u32,
    pub image_height: u32,
    /// The part of the screen the image shows.
    pub area: ScreenRect,
    pub elements: Vec<RawElement>,
    pub truncated: bool,
}

/// One element an agent can name by `id` in its next action. Positions are screenshot pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Element {
    /// Valid for this view only.
    pub id: usize,
    /// What it is, in the operating system's words, e.g. `AXButton`.
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub focused: bool,
    /// `[x, y, width, height]`, absent when the element is not in the screenshot or the app does
    /// not say where it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[i64; 4]>,
}

// serde's `skip_serializing_if` passes a reference.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_true(flag: &bool) -> bool {
    *flag
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(flag: &bool) -> bool {
    !*flag
}

/// Differences in an app's accessibility elements compared to its previous snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementDiff {
    pub added: Vec<Element>,
    pub updated: Vec<Element>,
    pub removed: Vec<usize>,
    pub unchanged_count: usize,
}

/// One app's windows and elements at one moment.
pub struct AppView {
    /// Encoded screenshot bytes (`image_mime_type`), or empty when screenshot capture was skipped.
    pub image: Vec<u8>,
    pub image_mime_type: &'static str,
    pub width: u32,
    pub height: u32,
    pub elements: Vec<Element>,
    /// Whether this capture actually read the accessibility tree (false for `screenshot`-only).
    pub elements_captured: bool,
    /// The app has more elements than were read.
    pub elements_truncated: bool,
    pub(crate) raw_elements: Vec<RawElement>,
    pub(crate) area: ScreenRect,
    /// Maps stable element IDs to their index in `elements` and `raw_elements`.
    id_to_index: HashMap<usize, usize>,
}

impl AppView {
    #[cfg(test)]
    pub(crate) fn from_raw(raw: RawCapture) -> Self {
        let mut next_id = 0;
        Self::from_raw_with_previous(raw, true, None, &mut next_id)
    }

    /// Builds a view assigning stable element IDs carried over from `previous` when the same UI
    /// element is still present, and allocating monotonically increasing IDs from `next_id` for
    /// newly discovered elements so stale IDs from older snapshots never silently target new ones.
    pub(crate) fn from_raw_with_previous(
        raw: RawCapture,
        elements_captured: bool,
        previous: Option<&AppView>,
        next_id: &mut usize,
    ) -> Self {
        let assigned_ids = assign_element_ids(&raw.elements, previous, next_id);
        let mut view = AppView {
            image: raw.image,
            image_mime_type: raw.image_mime_type,
            width: raw.image_width,
            height: raw.image_height,
            elements: Vec::with_capacity(raw.elements.len()),
            elements_captured,
            elements_truncated: raw.truncated,
            raw_elements: Vec::new(),
            area: raw.area,
            id_to_index: HashMap::with_capacity(raw.elements.len()),
        };
        for (index, (element, id)) in raw.elements.iter().zip(assigned_ids).enumerate() {
            view.id_to_index.insert(id, index);
            view.elements.push(Element {
                id,
                role: element.reference.role.clone(),
                name: element.reference.name.clone(),
                value: element.value.clone(),
                enabled: element.enabled,
                focused: element.focused,
                bounds: element
                    .frame
                    .filter(|frame| frame.intersection(&view.area).is_some())
                    .map(|frame| view.to_image_bounds(&frame)),
            });
        }
        view.raw_elements = raw.elements;
        view
    }

    /// Computes added, updated, and removed elements relative to `previous` using stable IDs.
    pub fn diff_since(&self, previous: &AppView) -> ElementDiff {
        let mut added = Vec::new();
        let mut updated = Vec::new();
        let mut unchanged_count = 0;
        for current in &self.elements {
            match previous
                .id_to_index
                .get(&current.id)
                .and_then(|index| previous.elements.get(*index))
            {
                None => added.push(current.clone()),
                Some(prior) if prior == current => unchanged_count += 1,
                Some(_) => updated.push(current.clone()),
            }
        }
        let mut removed = Vec::new();
        for prior in &previous.elements {
            if !self.id_to_index.contains_key(&prior.id) {
                removed.push(prior.id);
            }
        }
        ElementDiff {
            added,
            updated,
            removed,
            unchanged_count,
        }
    }

    /// Whether this view's captured screenshot bytes and dimensions match `previous`.
    pub fn has_same_image(&self, previous: &AppView) -> bool {
        !self.image.is_empty()
            && self.width == previous.width
            && self.height == previous.height
            && self.image_mime_type == previous.image_mime_type
            && self.image == previous.image
    }

    /// Public metadata for element `id` in this view, if present.
    pub fn element_info(&self, id: usize) -> Option<&Element> {
        self.id_to_index
            .get(&id)
            .and_then(|index| self.elements.get(*index))
    }

    /// Snapshot elements whose image-pixel `bounds` contain `(x, y)`, ordered from smallest area
    /// to largest so specific controls come before enclosing containers.
    pub fn elements_at_point(&self, x: f64, y: f64) -> Vec<&Element> {
        if !x.is_finite() || !y.is_finite() {
            return Vec::new();
        }
        let mut hits: Vec<(&Element, i64)> = self
            .elements
            .iter()
            .filter_map(|element| {
                let Some([bx, by, bw, bh]) = element.bounds else {
                    return None;
                };
                if bw <= 0 || bh <= 0 {
                    return None;
                }
                let left = bx as f64;
                let top = by as f64;
                let right = (bx.saturating_add(bw)) as f64;
                let bottom = (by.saturating_add(bh)) as f64;
                if x >= left && x < right && y >= top && y < bottom {
                    Some((element, bw.saturating_mul(bh)))
                } else {
                    None
                }
            })
            .collect();
        hits.sort_by_key(|(_, area)| *area);
        hits.into_iter().map(|(element, _)| element).collect()
    }

    fn to_image_bounds(&self, frame: &ScreenRect) -> [i64; 4] {
        let horizontal = f64::from(self.width) / self.area.width;
        let vertical = f64::from(self.height) / self.area.height;
        [
            ((frame.x - self.area.x) * horizontal).round() as i64,
            ((frame.y - self.area.y) * vertical).round() as i64,
            (frame.width * horizontal).round() as i64,
            (frame.height * vertical).round() as i64,
        ]
    }

    /// Where a screenshot pixel is on screen.
    ///
    /// # Errors
    /// When the point is outside the screenshot.
    pub(crate) fn to_screen(&self, x: f64, y: f64) -> Result<(f64, f64), String> {
        let (width, height) = (f64::from(self.width), f64::from(self.height));
        if !(0.0..width).contains(&x) || !(0.0..height).contains(&y) {
            return Err(format!(
                "({x}, {y}) is outside the {}x{} screenshot",
                self.width, self.height
            ));
        }
        Ok((
            self.area.x + x * self.area.width / width,
            self.area.y + y * self.area.height / height,
        ))
    }

    pub(crate) fn element(&self, id: usize) -> Result<&RawElement, String> {
        match self
            .id_to_index
            .get(&id)
            .and_then(|index| self.raw_elements.get(*index))
        {
            Some(element) => Ok(element),
            None => Err(format!(
                "There is no element {id} in the last snapshot of this app"
            )),
        }
    }
}

/// Whether two raw elements represent the same underlying UI element.
/// On macOS prefers `CFEqual` on live `AXUIElement` handles, falling back to `(path, role, name)`.
fn same_raw_element(left: &RawElement, right: &RawElement) -> bool {
    #[cfg(target_os = "macos")]
    if let (Some(left_handle), Some(right_handle)) = (&left.handle, &right.handle) {
        return left_handle.is_same(right_handle);
    }
    left.reference == right.reference
}

fn assign_element_ids(
    current: &[RawElement],
    previous: Option<&AppView>,
    next_id: &mut usize,
) -> Vec<usize> {
    let mut ids = Vec::with_capacity(current.len());
    let Some(previous) = previous else {
        for _ in current {
            let id = *next_id;
            *next_id += 1;
            ids.push(id);
        }
        return ids;
    };

    let mut used = vec![false; previous.raw_elements.len()];
    for element in current {
        let matched = previous.raw_elements.iter().enumerate().find(|(idx, prev)| {
            matches!(used.get(*idx), Some(false)) && same_raw_element(prev, element)
        });
        if let Some((idx, _)) = matched
            && let Some(prev_el) = previous.elements.get(idx)
        {
            if let Some(slot) = used.get_mut(idx) {
                *slot = true;
            }
            ids.push(prev_el.id);
        } else {
            let id = *next_id;
            *next_id += 1;
            ids.push(id);
        }
    }
    ids
}

/// Trims and shortens text from an app; `None` when nothing is left.
pub(crate) fn clean_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() <= MAX_TEXT_CHARS {
        return Some(trimmed.to_string());
    }
    let mut short: String = trimmed.chars().take(MAX_TEXT_CHARS).collect();
    short.push('…');
    Some(short)
}

/// The pixel size of a screenshot of a `width` by `height` area whose screen has `scale` pixels
/// per unit, within [`MAX_IMAGE_EDGE`].
pub(crate) fn image_size(width: f64, height: f64, scale: f64) -> (u32, u32) {
    let longest = (width.max(height) * scale).max(1.0);
    let factor = if longest > MAX_IMAGE_EDGE {
        scale * MAX_IMAGE_EDGE / longest
    } else {
        scale
    };
    (
        (width * factor).round().max(1.0) as u32,
        (height * factor).round().max(1.0) as u32,
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn element(role: &str, name: &str, frame: Option<ScreenRect>) -> RawElement {
        RawElement {
            reference: ElementRef {
                path: vec![0],
                role: role.to_string(),
                name: clean_text(name),
            },
            value: None,
            enabled: true,
            focused: false,
            frame,
            #[cfg(target_os = "macos")]
            handle: None,
        }
    }

    pub(crate) fn view(elements: Vec<RawElement>) -> AppView {
        // A 400x200 area at (100, 50) shown as an 800x400 image, like a Retina window.
        AppView::from_raw(RawCapture {
            image: Vec::new(),
            image_mime_type: "image/jpeg",
            image_width: 800,
            image_height: 400,
            area: ScreenRect {
                x: 100.0,
                y: 50.0,
                width: 400.0,
                height: 200.0,
            },
            elements,
            truncated: false,
        })
    }

    #[test]
    fn image_and_screen_positions_convert_both_ways() {
        let frame = ScreenRect {
            x: 150.0,
            y: 75.0,
            width: 50.0,
            height: 20.0,
        };
        let view = view(vec![element("AXButton", "OK", Some(frame))]);
        let bounds = view.elements.first().and_then(|element| element.bounds);
        assert_eq!(bounds, Some([100, 50, 100, 40]));
        assert_eq!(view.to_screen(100.0, 50.0), Ok((150.0, 75.0)));
    }

    #[test]
    fn points_outside_the_screenshot_are_refused() {
        let view = view(Vec::new());
        assert!(view.to_screen(800.0, 10.0).is_err());
        assert!(view.to_screen(-1.0, 10.0).is_err());
        assert!(view.to_screen(f64::NAN, 10.0).is_err());
        assert!(view.element(0).is_err());
    }

    #[test]
    fn large_screenshots_are_scaled_down_and_small_ones_keep_their_pixels() {
        assert_eq!(image_size(400.0, 200.0, 2.0), (800, 400));
        assert_eq!(image_size(2560.0, 1280.0, 1.0), (1280, 640));
        assert_eq!(image_size(1280.0, 640.0, 2.0), (1280, 640));
    }

    #[test]
    fn element_text_is_trimmed_and_shortened() {
        assert_eq!(clean_text("  Save  "), Some("Save".to_string()));
        assert_eq!(clean_text(" \n "), None);
        let long = clean_text(&"é".repeat(MAX_TEXT_CHARS + 5));
        assert_eq!(
            long.map(|text| text.chars().count()),
            Some(MAX_TEXT_CHARS + 1)
        );
    }

    #[test]
    fn rectangles_join_and_clip() {
        let left = ScreenRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let right = ScreenRect { x: 5.0, ..left };
        assert_eq!(left.union(&right).width, 15.0);
        assert_eq!(left.intersection(&right).map(|rect| rect.width), Some(5.0));
        let apart = ScreenRect { x: 20.0, ..left };
        assert_eq!(left.intersection(&apart), None);
    }

    fn raw_with_path(path: Vec<usize>, role: &str, name: &str, value: Option<&str>) -> RawElement {
        RawElement {
            reference: ElementRef {
                path,
                role: role.to_string(),
                name: clean_text(name),
            },
            value: value.and_then(clean_text),
            enabled: true,
            focused: false,
            frame: Some(ScreenRect {
                x: 110.0,
                y: 60.0,
                width: 40.0,
                height: 20.0,
            }),
            #[cfg(target_os = "macos")]
            handle: None,
        }
    }

    fn capture_from(elements: Vec<RawElement>, image: Vec<u8>) -> RawCapture {
        RawCapture {
            image,
            image_mime_type: "image/jpeg",
            image_width: 800,
            image_height: 400,
            area: ScreenRect {
                x: 100.0,
                y: 50.0,
                width: 400.0,
                height: 200.0,
            },
            elements,
            truncated: false,
        }
    }

    #[test]
    fn stable_ids_carry_over_and_removed_ids_never_collide() {
        let mut next_id = 0;
        let first = AppView::from_raw_with_previous(
            capture_from(
                vec![
                    raw_with_path(vec![0, 0], "AXButton", "Save", None),
                    raw_with_path(vec![0, 1], "AXButton", "Cancel", None),
                ],
                vec![1, 2, 3],
            ),
            true,
            None,
            &mut next_id,
        );
        assert_eq!(next_id, 2);
        assert_eq!(first.elements.first().map(|el| el.id), Some(0));
        assert_eq!(first.elements.get(1).map(|el| el.id), Some(1));

        // Remove "Save" (id 0), keep "Cancel" (id 1), update value, add "Export" (must get id 2, not 0).
        let second = AppView::from_raw_with_previous(
            capture_from(
                vec![
                    raw_with_path(vec![0, 1], "AXButton", "Cancel", Some("active")),
                    raw_with_path(vec![0, 2], "AXButton", "Export", None),
                ],
                vec![1, 2, 3],
            ),
            true,
            Some(&first),
            &mut next_id,
        );
        assert_eq!(next_id, 3);
        assert!(second.element(0).is_err());
        assert_eq!(
            second.element_info(1).and_then(|el| el.name.as_deref()),
            Some("Cancel")
        );
        assert_eq!(
            second.element_info(2).and_then(|el| el.name.as_deref()),
            Some("Export")
        );
        assert!(second.has_same_image(&first));

        let diff = second.diff_since(&first);
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added.first().map(|el| el.id), Some(2));
        assert_eq!(diff.updated.len(), 1);
        assert_eq!(diff.updated.first().map(|el| el.id), Some(1));
        assert_eq!(diff.removed, vec![0]);
        assert_eq!(diff.unchanged_count, 0);
    }

    #[test]
    fn elements_at_point_orders_specific_controls_before_enclosing_containers() {
        let dialog = element(
            "AXGroup",
            "Dialog",
            Some(ScreenRect {
                x: 100.0,
                y: 50.0,
                width: 200.0,
                height: 100.0,
            }),
        );
        let delete_btn = element(
            "AXButton",
            "Delete",
            Some(ScreenRect {
                x: 150.0,
                y: 75.0,
                width: 50.0,
                height: 20.0,
            }),
        );
        let v = view(vec![dialog, delete_btn]);
        // `delete_btn` maps to image bounds [100, 50, 100, 40].
        let hits = v.elements_at_point(120.0, 60.0);
        assert_eq!(hits.len(), 2);
        assert_eq!(
            hits.first().and_then(|el| el.name.as_deref()),
            Some("Delete")
        );
        assert_eq!(hits.get(1).and_then(|el| el.name.as_deref()), Some("Dialog"));
        // Point outside both elements yields nothing.
        assert!(v.elements_at_point(750.0, 350.0).is_empty());
    }
}
