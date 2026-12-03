//! Main window monitor-clamping math and child-webview bounds synchronization.
//!
//! Keeps restored or newly created `"main"` windows inside the target monitor's
//! usable work area (especially on smaller displays such as 1280x720) and keeps
//! the `"main"` webview's bounds aligned with `window.inner_size()` when Tauri's
//! `"unstable"` child-webview feature is enabled.

/// Monitor usable work area in physical pixels (excluding OS taskbars/docks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkArea {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Clamped window size, position, and minimum inner size in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClampedWindowRect {
    pub inner_width: u32,
    pub inner_height: u32,
    pub outer_x: i32,
    pub outer_y: i32,
    pub min_inner_width: u32,
    pub min_inner_height: u32,
}

/// Clamps a window's inner size, minimum inner size, and outer position so the
/// full outer frame fits within `work_area`.
pub fn clamp_window_to_work_area(
    desired_inner: (u32, u32),
    desired_outer_pos: (i32, i32),
    min_inner: (u32, u32),
    frame_chrome: (u32, u32),
    work_area: WorkArea,
) -> ClampedWindowRect {
    let max_inner_w = work_area.width.saturating_sub(frame_chrome.0).max(1);
    let max_inner_h = work_area.height.saturating_sub(frame_chrome.1).max(1);

    // Clamp minimum constraints down to what the monitor can actually host so
    // tiny or high-DPI-scaled work areas never reject the subsequent resize.
    let min_inner_width = min_inner.0.min(max_inner_w);
    let min_inner_height = min_inner.1.min(max_inner_h);

    let inner_width = desired_inner.0.clamp(min_inner_width, max_inner_w);
    let inner_height = desired_inner.1.clamp(min_inner_height, max_inner_h);

    let outer_w = inner_width.saturating_add(frame_chrome.0);
    let outer_h = inner_height.saturating_add(frame_chrome.1);

    let outer_x = clamp_axis_position(desired_outer_pos.0, outer_w, work_area.x, work_area.width);
    let outer_y = clamp_axis_position(desired_outer_pos.1, outer_h, work_area.y, work_area.height);

    ClampedWindowRect {
        inner_width,
        inner_height,
        outer_x,
        outer_y,
        min_inner_width,
        min_inner_height,
    }
}

fn clamp_axis_position(desired_pos: i32, outer_span: u32, work_start: i32, work_span: u32) -> i32 {
    if outer_span >= work_span {
        return work_start;
    }

    let min_pos = i64::from(work_start);
    let max_pos = min_pos + i64::from(work_span) - i64::from(outer_span);
    let clamped = i64::from(desired_pos).clamp(min_pos, max_pos);

    match i32::try_from(clamped) {
        Ok(pos) => pos,
        Err(_) => {
            if clamped < 0 {
                i32::MIN
            } else {
                i32::MAX
            }
        }
    }
}

/// Clamps the main window's size, min size, and position to its monitor's work area.
///
/// Leaves maximized or fullscreen windows untouched so the OS manages their geometry.
pub fn clamp_main_window_to_monitor(
    window: &tauri::WebviewWindow,
    default_min_logical: (f64, f64),
) {
    if window.is_maximized().is_ok_and(|maximized| maximized)
        || window.is_fullscreen().is_ok_and(|fullscreen| fullscreen)
    {
        return;
    }

    let monitor = match window.current_monitor() {
        Ok(Some(monitor)) => monitor,
        _ => match window.primary_monitor() {
            Ok(Some(monitor)) => monitor,
            _ => return,
        },
    };

    let Ok(inner) = window.inner_size() else {
        return;
    };
    let Ok(outer) = window.outer_size() else {
        return;
    };
    let Ok(pos) = window.outer_position() else {
        return;
    };

    let raw_work_area = monitor.work_area();
    let work_area = WorkArea {
        x: raw_work_area.position.x,
        y: raw_work_area.position.y,
        width: raw_work_area.size.width,
        height: raw_work_area.size.height,
    };
    let scale = monitor.scale_factor();
    let frame_chrome = (
        outer.width.saturating_sub(inner.width),
        outer.height.saturating_sub(inner.height),
    );
    let min_phys: tauri::PhysicalSize<u32> =
        tauri::LogicalSize::new(default_min_logical.0, default_min_logical.1).to_physical(scale);

    let clamped = clamp_window_to_work_area(
        (inner.width, inner.height),
        (pos.x, pos.y),
        (min_phys.width, min_phys.height),
        frame_chrome,
        work_area,
    );

    if clamped.min_inner_width < min_phys.width || clamped.min_inner_height < min_phys.height {
        let _ = window.set_min_size(Some(tauri::PhysicalSize::new(
            clamped.min_inner_width,
            clamped.min_inner_height,
        )));
    }
    if clamped.inner_width != inner.width || clamped.inner_height != inner.height {
        let _ = window.set_size(tauri::PhysicalSize::new(
            clamped.inner_width,
            clamped.inner_height,
        ));
    }
    if clamped.outer_x != pos.x || clamped.outer_y != pos.y {
        let _ = window.set_position(tauri::PhysicalPosition::new(
            clamped.outer_x,
            clamped.outer_y,
        ));
    }
}

/// Syncs the `"main"` webview's child bounds to the window's current inner size.
///
/// `Cargo.toml` enables `tauri` feature `"unstable"` for preview child webviews,
/// which causes `WebviewWindowBuilder` to host `"main"` as a `WindowChild` without
/// `wry`'s native Win32 `WM_SIZE` subclass. Calling `set_bounds` keeps the
/// underlying `ICoreWebView2Controller` aligned with `window.inner_size()` across
/// state restore, clamping, resizes, and DPI changes while preserving `auto_resize`
/// (`tauri-runtime-wry` updates the stored proportional rates inside `SetBounds`).
pub fn sync_main_webview_bounds(window: &tauri::WebviewWindow) {
    let Ok(inner) = window.inner_size() else {
        return;
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let webview: &tauri::Webview = window.as_ref();
    let _ = webview.set_bounds(tauri::Rect {
        position: tauri::PhysicalPosition::new(0, 0).into(),
        size: inner.into(),
    });
}

#[cfg(test)]
mod tests {
    use super::{ClampedWindowRect, WorkArea, clamp_window_to_work_area};

    #[test]
    fn clamps_oversized_restored_window_to_1280x720_work_area() {
        let work_area = WorkArea {
            x: 0,
            y: 0,
            width: 1280,
            height: 672,
        };
        let clamped = clamp_window_to_work_area(
            (1920, 1050),
            (120, 60),
            (900, 600),
            (16, 39),
            work_area,
        );

        assert_eq!(
            clamped,
            ClampedWindowRect {
                inner_width: 1264,
                inner_height: 633,
                outer_x: 0,
                outer_y: 0,
                min_inner_width: 900,
                min_inner_height: 600,
            }
        );
        assert!(clamped.inner_width + 16 <= work_area.width);
        assert!(clamped.inner_height + 39 <= work_area.height);
    }

    #[test]
    fn clamps_default_1280x820_height_on_1280x720_monitor() {
        let work_area = WorkArea {
            x: 0,
            y: 0,
            width: 1280,
            height: 672,
        };
        let clamped = clamp_window_to_work_area(
            (1280, 820),
            (0, 0),
            (900, 600),
            (16, 39),
            work_area,
        );

        assert_eq!(
            clamped,
            ClampedWindowRect {
                inner_width: 1264,
                inner_height: 633,
                outer_x: 0,
                outer_y: 0,
                min_inner_width: 900,
                min_inner_height: 600,
            }
        );
    }

    #[test]
    fn clamps_offscreen_saved_positions_back_inside_work_area() {
        let work_area = WorkArea {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };

        let too_far_right = clamp_window_to_work_area(
            (1280, 820),
            (2500, 100),
            (900, 600),
            (16, 39),
            work_area,
        );
        assert_eq!(too_far_right.outer_x, 1920 - (1280 + 16));
        assert_eq!(too_far_right.outer_y, 100);

        let too_far_left_and_top = clamp_window_to_work_area(
            (1280, 820),
            (-500, -500),
            (900, 600),
            (16, 39),
            work_area,
        );
        assert_eq!(too_far_left_and_top.outer_x, 0);
        assert_eq!(too_far_left_and_top.outer_y, 0);
    }

    #[test]
    fn clamps_min_size_safely_on_tiny_work_area() {
        let work_area = WorkArea {
            x: 40,
            y: 24,
            width: 640,
            height: 480,
        };
        let clamped = clamp_window_to_work_area(
            (1280, 820),
            (200, 200),
            (900, 600),
            (16, 39),
            work_area,
        );

        assert_eq!(
            clamped,
            ClampedWindowRect {
                inner_width: 624,
                inner_height: 441,
                outer_x: 40,
                outer_y: 24,
                min_inner_width: 624,
                min_inner_height: 441,
            }
        );

        let extreme_tiny = clamp_window_to_work_area(
            (1280, 820),
            (999, 999),
            (900, 600),
            (16, 39),
            WorkArea {
                x: 10,
                y: 20,
                width: 8,
                height: 12,
            },
        );
        assert_eq!(
            extreme_tiny,
            ClampedWindowRect {
                inner_width: 1,
                inner_height: 1,
                outer_x: 10,
                outer_y: 20,
                min_inner_width: 1,
                min_inner_height: 1,
            }
        );
    }

    #[test]
    fn leaves_centered_1280x820_on_1920x1080_unchanged() {
        let work_area = WorkArea {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let clamped = clamp_window_to_work_area(
            (1280, 820),
            (312, 90),
            (900, 600),
            (16, 39),
            work_area,
        );

        assert_eq!(
            clamped,
            ClampedWindowRect {
                inner_width: 1280,
                inner_height: 820,
                outer_x: 312,
                outer_y: 90,
                min_inner_width: 900,
                min_inner_height: 600,
            }
        );
    }
}
