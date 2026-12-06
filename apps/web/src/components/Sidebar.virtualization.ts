/**
 * Pure windowing and layout helpers for virtualizing long sidebar thread lists
 * while preserving @dnd-kit/sortable compatibility, keyboard tree navigation,
 * active-row scroll-into-view, and folder collapse/expand behavior.
 */

/** Thread-row count above which the sidebar enables windowing. */
export const SIDEBAR_VIRTUALIZATION_THRESHOLD = 50;

/** Extra viewport pixels rendered above and below the visible scroll window. */
export const SIDEBAR_VIRTUAL_OVERSCAN_PX = 400;

/** Fallback viewport height used before the scroll container reports a layout box. */
export const SIDEBAR_DEFAULT_VIEWPORT_HEIGHT_PX = 720;

/** Vertical flex gap (`gap-px`) between sibling `<li>` rows in the sidebar list. */
export const SIDEBAR_LIST_GAP_PX = 1;

/** Estimated outer heights in pixels matching the sidebar row CSS classes. */
export const SIDEBAR_ROW_ESTIMATED_HEIGHT_PX = {
  card: 82,
  slim: 36,
  folder: 36,
  "folder-multiline": 48,
  "folder-header": 40,
  "folder-header-first": 32,
  "section-header": 32,
  "zero-marker": 0,
} as const;

export interface SidebarVirtualLayoutItem {
  readonly id: string;
  readonly estimatedHeightPx: number;
  readonly focusable?: boolean;
  readonly alwaysMount?: boolean;
  readonly navigationParentId?: string | undefined;
}

export interface SidebarVirtualLayout {
  readonly offsetsPx: ReadonlyArray<number>;
  readonly heightsPx: ReadonlyArray<number>;
  readonly totalHeightPx: number;
}

export interface SidebarVirtualRange {
  readonly startIndex: number;
  readonly endIndex: number;
}

export type SidebarVirtualSegment =
  | { readonly kind: "item"; readonly index: number }
  | {
      readonly kind: "spacer";
      readonly key: string;
      readonly startIndex: number;
      readonly endIndex: number;
      readonly heightPx: number;
    };

/**
 * Returns true when the sidebar thread list is long enough to benefit from
 * windowing; short lists (<= threshold) render every row directly to keep
 * existing motion and layout behavior identical.
 */
export function shouldVirtualizeSidebarList(
  threadRowCount: number,
  threshold = SIDEBAR_VIRTUALIZATION_THRESHOLD,
): boolean {
  return threadRowCount > threshold;
}

/**
 * Computes prefix-sum vertical offsets and total height for the sidebar items.
 * Zero-height markers (`h-0 -mb-px`) contribute zero net height because their
 * negative margin cancels the list's `gap-px`.
 */
export function computeSidebarVirtualLayout(
  items: ReadonlyArray<SidebarVirtualLayoutItem>,
  measuredHeightsById?: ReadonlyMap<string, number>,
  gapPx = SIDEBAR_LIST_GAP_PX,
): SidebarVirtualLayout {
  const count = items.length;
  const offsetsPx: number[] = [];
  const heightsPx: number[] = [];
  let cursorPx = 0;
  let hasNonZeroItem = false;

  for (let index = 0; index < count; index += 1) {
    const item = items[index]!;
    offsetsPx.push(cursorPx);
    if (item.estimatedHeightPx <= 0) {
      heightsPx.push(0);
      continue;
    }
    const measured = measuredHeightsById?.get(item.id);
    const heightPx = measured !== undefined && measured > 0 ? measured : item.estimatedHeightPx;
    heightsPx.push(heightPx);
    cursorPx += heightPx + gapPx;
    hasNonZeroItem = true;
  }

  return {
    offsetsPx,
    heightsPx,
    totalHeightPx: hasNonZeroItem ? Math.max(0, cursorPx - gapPx) : 0,
  };
}

/**
 * Computes the inclusive `[startIndex, endIndex]` window of items overlapping
 * the scroll viewport plus vertical overscan using binary search.
 */
export function computeSidebarVirtualRange(input: {
  readonly layout: SidebarVirtualLayout;
  readonly scrollTopPx: number;
  readonly viewportHeightPx: number;
  readonly listOffsetTopPx?: number;
  readonly overscanPx?: number;
}): SidebarVirtualRange {
  const { layout, scrollTopPx, viewportHeightPx } = input;
  const count = layout.heightsPx.length;
  if (count === 0) {
    return { startIndex: 0, endIndex: -1 };
  }

  const effectiveViewportHeightPx =
    viewportHeightPx > 0 ? viewportHeightPx : SIDEBAR_DEFAULT_VIEWPORT_HEIGHT_PX;
  const overscanPx = input.overscanPx ?? SIDEBAR_VIRTUAL_OVERSCAN_PX;
  const relativeScrollTopPx = Math.max(0, scrollTopPx - (input.listOffsetTopPx ?? 0));
  const minVisibleY = Math.max(0, relativeScrollTopPx - overscanPx);
  const maxVisibleY = relativeScrollTopPx + effectiveViewportHeightPx + overscanPx;

  // Find the first item whose bottom edge reaches or passes minVisibleY.
  let low = 0;
  let high = count - 1;
  let startIndex = count - 1;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    const bottom = layout.offsetsPx[mid]! + layout.heightsPx[mid]!;
    if (bottom >= minVisibleY) {
      startIndex = mid;
      high = mid - 1;
    } else {
      low = mid + 1;
    }
  }

  // Find the last item whose top edge is at or above maxVisibleY.
  low = startIndex;
  high = count - 1;
  let endIndex = startIndex;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    if (layout.offsetsPx[mid]! <= maxVisibleY) {
      endIndex = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }

  return { startIndex, endIndex };
}

/**
 * Resolves the small set of item indices that must remain mounted outside the
 * visible window so dnd-kit drag boundaries, active-row scroll-into-view,
 * inline renaming, and keyboard tree navigation (ArrowUp/Down/Left/Right/Home/End)
 * continue to operate seamlessly on virtualized lists.
 */
export function resolveSidebarPinnedIndices(input: {
  readonly items: ReadonlyArray<SidebarVirtualLayoutItem>;
  readonly pinnedItemIds: ReadonlySet<string>;
  readonly focusedRowId: string | null;
}): ReadonlySet<number> {
  const { items, pinnedItemIds, focusedRowId } = input;
  const pinned = new Set<number>();
  let firstFocusableIndex = -1;
  let lastFocusableIndex = -1;
  let focusedIndex = -1;

  for (let index = 0; index < items.length; index += 1) {
    const item = items[index]!;
    if (item.alwaysMount || pinnedItemIds.has(item.id)) {
      pinned.add(index);
    }
    if (item.focusable) {
      if (firstFocusableIndex === -1) firstFocusableIndex = index;
      lastFocusableIndex = index;
      if (focusedRowId !== null && item.id === focusedRowId) {
        focusedIndex = index;
      }
    }
  }

  // Pin boundary focusable rows so Home/End keyboard navigation always reaches true ends.
  if (firstFocusableIndex >= 0) pinned.add(firstFocusableIndex);
  if (lastFocusableIndex >= 0) pinned.add(lastFocusableIndex);

  if (focusedIndex >= 0) {
    pinned.add(focusedIndex);
    // Keep immediate focusable neighbors mounted so ArrowUp/ArrowDown/ArrowRight never stall.
    for (let cursor = focusedIndex - 1; cursor >= 0; cursor -= 1) {
      if (items[cursor]!.focusable) {
        pinned.add(cursor);
        break;
      }
    }
    for (let cursor = focusedIndex + 1; cursor < items.length; cursor += 1) {
      if (items[cursor]!.focusable) {
        pinned.add(cursor);
        break;
      }
    }
    // Keep the focused row's parent folder/shelf header mounted so ArrowLeft can jump to it.
    const parentId = items[focusedIndex]!.navigationParentId;
    if (parentId !== undefined) {
      for (let cursor = focusedIndex - 1; cursor >= 0; cursor -= 1) {
        if (items[cursor]!.id === parentId) {
          pinned.add(cursor);
          break;
        }
      }
    }
  }

  return pinned;
}

/**
 * Turns the visible range and pinned indices into an ordered sequence of mounted
 * item segments and collapsed spacer segments that preserve exact vertical
 * offsets for every mounted row in the `<ul>`.
 */
export function buildSidebarVirtualSegments(input: {
  readonly layout: SidebarVirtualLayout;
  readonly range: SidebarVirtualRange;
  readonly pinnedIndices: ReadonlySet<number>;
  readonly gapPx?: number;
}): ReadonlyArray<SidebarVirtualSegment> {
  const { layout, range, pinnedIndices } = input;
  const gapPx = input.gapPx ?? SIDEBAR_LIST_GAP_PX;
  const count = layout.heightsPx.length;
  if (count === 0) return [];

  const segments: SidebarVirtualSegment[] = [];
  let spacerSlot = 0;
  let index = 0;

  while (index < count) {
    const isMounted =
      (index >= range.startIndex && index <= range.endIndex) || pinnedIndices.has(index);
    if (isMounted) {
      segments.push({ kind: "item", index });
      index += 1;
      continue;
    }

    const startIndex = index;
    let nonZeroCount = 0;
    let heightSumPx = 0;
    while (
      index < count &&
      !(index >= range.startIndex && index <= range.endIndex) &&
      !pinnedIndices.has(index)
    ) {
      const heightPx = layout.heightsPx[index]!;
      if (heightPx > 0) {
        heightSumPx += heightPx;
        nonZeroCount += 1;
      }
      index += 1;
    }
    const endIndex = index - 1;

    if (nonZeroCount > 0) {
      segments.push({
        kind: "spacer",
        key: `virtual-spacer-${spacerSlot}`,
        startIndex,
        endIndex,
        // Sibling flex `gap-px` already supplies the outer gaps; the spacer absorbs only inner gaps.
        heightPx: heightSumPx + (nonZeroCount - 1) * gapPx,
      });
      spacerSlot += 1;
    }
  }

  return segments;
}
