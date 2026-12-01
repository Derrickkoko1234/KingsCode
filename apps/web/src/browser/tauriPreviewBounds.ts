/**
 * Pure geometry helpers for translating DOM preview slot rects into Tauri child-webview
 * logical window coordinates.
 */
import type { TauriPreviewBounds } from "~/bridge/tauriPreviewBridge";
import type { RectLike } from "./tauriOverlayOcclusion";

export interface ViewportSizeLike {
  readonly width: number;
  readonly height: number;
}

/**
 * Intersects the preview slot rect with its clipping container and the window viewport,
 * returning logical window coordinates scaled by `windowZoomFactor`, or `null` when
 * the visible intersection collapses to <= 1px on either axis.
 */
export function computeNativePreviewBounds(
  slotRect: RectLike | null,
  clipRect: RectLike | null,
  viewportSize: ViewportSizeLike,
  windowZoomFactor = 1,
): TauriPreviewBounds | null {
  if (!slotRect || slotRect.width <= 0 || slotRect.height <= 0) {
    return null;
  }
  if (viewportSize.width <= 0 || viewportSize.height <= 0) {
    return null;
  }

  let left = Math.max(0, slotRect.x);
  let top = Math.max(0, slotRect.y);
  let right = Math.min(viewportSize.width, slotRect.x + slotRect.width);
  let bottom = Math.min(viewportSize.height, slotRect.y + slotRect.height);

  if (clipRect) {
    left = Math.max(left, clipRect.x);
    top = Math.max(top, clipRect.y);
    right = Math.min(right, clipRect.x + clipRect.width);
    bottom = Math.min(bottom, clipRect.y + clipRect.height);
  }

  const clippedWidth = right - left;
  const clippedHeight = bottom - top;
  if (clippedWidth <= 1 || clippedHeight <= 1) {
    return null;
  }

  const scale = Number.isFinite(windowZoomFactor) && windowZoomFactor > 0 ? windowZoomFactor : 1;
  return {
    x: Math.round(left * scale),
    y: Math.round(top * scale),
    width: Math.max(1, Math.round(clippedWidth * scale)),
    height: Math.max(1, Math.round(clippedHeight * scale)),
  };
}

/** Returns true when two Tauri preview bounds rectangles have identical rounded coordinates. */
export function tauriPreviewBoundsEqual(
  left: TauriPreviewBounds | null,
  right: TauriPreviewBounds | null,
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  return (
    left.x === right.x &&
    left.y === right.y &&
    left.width === right.width &&
    left.height === right.height
  );
}
