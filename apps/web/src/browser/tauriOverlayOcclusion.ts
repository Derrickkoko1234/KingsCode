/**
 * Detects HTML overlays (menus, dialogs, popovers, sheets, tooltips, toasts, context menus)
 * that intersect a native Tauri child webview's screen bounds.
 *
 * Native WKWebView child views paint above the main window's DOM layer on macOS, so the preview
 * host hides the native child webview whenever an app overlay intersects its slot rect.
 */
import { useEffect, useState } from "react";

export interface RectLike {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

const OVERLAY_CANDIDATE_SELECTOR = [
  '[data-slot$="-popup"]',
  '[data-slot$="-backdrop"]',
  '[data-slot="menu-sub-content"]',
  '[data-slot="toast-root"]',
  '[data-slot="toast-viewport"] > *',
  '[data-context-menu="true"]',
  "[data-app-modal]",
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[role="menu"]',
  '[role="tooltip"]',
  '[role="listbox"]',
].join(",");

/** Returns true when two non-empty screen-space rectangles intersect. */
export function rectsOverlap(left: RectLike, right: RectLike): boolean {
  if (left.width <= 0 || left.height <= 0 || right.width <= 0 || right.height <= 0) {
    return false;
  }
  return (
    left.x < right.x + right.width &&
    left.x + left.width > right.x &&
    left.y < right.y + right.height &&
    left.y + left.height > right.y
  );
}

/** Returns true when an element is painted on screen (not hidden, collapsed, or fully transparent). */
export function isElementVisibleForOcclusion(element: Element): boolean {
  if (element.hasAttribute("hidden") || element.getAttribute("aria-hidden") === "true") {
    return false;
  }
  if (element.hasAttribute("data-closed") && !element.hasAttribute("data-open")) {
    return false;
  }
  const view = element.ownerDocument.defaultView;
  if (view) {
    const style = view.getComputedStyle(element);
    if (style.display === "none" || style.visibility === "hidden" || style.opacity === "0") {
      return false;
    }
    // Inline listboxes inside forms/sidebars are layout content, not floating overlays.
    if (
      element.getAttribute("role") === "listbox" &&
      !element.getAttribute("data-slot")?.endsWith("-popup") &&
      style.position !== "fixed" &&
      style.position !== "absolute"
    ) {
      return false;
    }
  }
  return true;
}

/**
 * Returns true if `candidate` belongs to the same sheet portal that already encloses `previewSlot`
 * (for example when the right-hand Browser panel itself opens inside a narrow-viewport Sheet).
 */
function isOwnEnclosingSheetOverlay(candidate: Element, previewSlot: Element | null): boolean {
  if (!previewSlot) return false;
  if (candidate.contains(previewSlot) || previewSlot.contains(candidate)) {
    return true;
  }
  if (candidate.getAttribute("data-slot") !== "sheet-backdrop") {
    return false;
  }
  const enclosingSheet = previewSlot.closest('[data-slot="sheet-viewport"]');
  if (!enclosingSheet) return false;
  return (
    enclosingSheet.parentElement !== null &&
    enclosingSheet.parentElement === candidate.parentElement
  );
}

/**
 * Checks whether any visible app overlay in `root` overlaps `previewRect`.
 *
 * Elements that enclose or belong to `previewSlot` (or its own enclosing sheet backdrop) are
 * ignored so a preview rendered inside a sheet does not occlude itself.
 */
export function hasOverlappingOverlay(
  previewRect: RectLike | null,
  root: ParentNode | null = typeof document === "undefined" ? null : document,
  previewSlot: Element | null = null,
): boolean {
  if (!previewRect || previewRect.width <= 0 || previewRect.height <= 0 || !root) {
    return false;
  }
  const candidates = root.querySelectorAll(OVERLAY_CANDIDATE_SELECTOR);
  for (const candidate of candidates) {
    if (
      candidate.hasAttribute("data-preview-viewport") ||
      candidate.hasAttribute("data-preview-tab")
    ) {
      continue;
    }
    if (isOwnEnclosingSheetOverlay(candidate, previewSlot)) {
      continue;
    }
    if (!isElementVisibleForOcclusion(candidate)) {
      continue;
    }
    const rect = candidate.getBoundingClientRect();
    if (
      rectsOverlap(previewRect, {
        x: rect.left,
        y: rect.top,
        width: rect.width,
        height: rect.height,
      })
    ) {
      return true;
    }
  }
  return false;
}

/**
 * React hook that reports whether any floating overlay currently intersects the preview's rect.
 * Watches DOM mutations on `document.body` as well as viewport resize/scroll events.
 */
export function usePreviewOverlayOccluded(
  previewRect: RectLike | null,
  enabled: boolean,
  previewSlot: Element | null,
): boolean {
  const [occluded, setOccluded] = useState(false);

  const rectX = previewRect?.x ?? 0;
  const rectY = previewRect?.y ?? 0;
  const rectWidth = previewRect?.width ?? 0;
  const rectHeight = previewRect?.height ?? 0;
  const hasRect = previewRect !== null && rectWidth > 0 && rectHeight > 0;

  useEffect(() => {
    if (!enabled || !hasRect || typeof document === "undefined") {
      setOccluded(false);
      return;
    }

    const rect: RectLike = { x: rectX, y: rectY, width: rectWidth, height: rectHeight };
    let frameId: number | null = null;

    const evaluate = () => {
      frameId = null;
      const next = hasOverlappingOverlay(rect, document, previewSlot);
      setOccluded((previous) => (previous === next ? previous : next));
    };

    const scheduleEvaluate = () => {
      // Check immediately so menus/dialogs hide the native view on the very first frame,
      // and re-check on the next animation frame once popper/positioner lays out its final rect.
      const immediate = hasOverlappingOverlay(rect, document, previewSlot);
      setOccluded((previous) => (previous === immediate ? previous : immediate));
      if (frameId === null) {
        frameId = window.requestAnimationFrame(evaluate);
      }
    };

    scheduleEvaluate();

    const observer = new MutationObserver(scheduleEvaluate);
    observer.observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: [
        "style",
        "class",
        "hidden",
        "aria-hidden",
        "data-open",
        "data-closed",
        "data-slot",
        "role",
      ],
    });
    window.addEventListener("resize", scheduleEvaluate);
    window.addEventListener("scroll", scheduleEvaluate, true);

    return () => {
      observer.disconnect();
      window.removeEventListener("resize", scheduleEvaluate);
      window.removeEventListener("scroll", scheduleEvaluate, true);
      if (frameId !== null) {
        window.cancelAnimationFrame(frameId);
      }
    };
  }, [enabled, hasRect, previewSlot, rectHeight, rectWidth, rectX, rectY]);

  return enabled && hasRect ? occluded : false;
}
