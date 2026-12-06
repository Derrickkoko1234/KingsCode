/**
 * Pure performance helpers for MessagesTimeline: LegendList item-type bucketing
 * for component recycling and bounded DOM selection-to-row resolution.
 */

const TIMELINE_ROW_SELECTOR = "[data-timeline-row-id]";
const TIMELINE_ROW_ATTRIBUTE = "data-timeline-row-id";
const EMPTY_TIMELINE_ROW_IDS: ReadonlyArray<string> = [];

/** Character threshold above which messages share a recycled long-message bucket. */
export const TIMELINE_LONG_MESSAGE_CHAR_THRESHOLD = 4_000;

/** Character threshold separating short and medium recycled message buckets. */
export const TIMELINE_MEDIUM_MESSAGE_CHAR_THRESHOLD = 2_000;

export interface TimelineItemTypeInput {
  readonly kind: string;
  readonly message?: {
    readonly role: string;
    readonly text: string;
  };
}

/**
 * Resolves the LegendList recycle pool key for a timeline row.
 *
 * Non-message rows recycle by `kind`. Messages are bucketed by role and length
 * band (`0`, `1`, `long`) so messages >= 4,000 chars reuse a shared pool instead
 * of allocating an unbounded per-message container pool.
 */
export function resolveTimelineItemType(item: TimelineItemTypeInput): string {
  if (item.kind !== "message" || item.message === undefined) {
    return item.kind;
  }
  const textLength = item.message.text.length;
  if (textLength >= TIMELINE_LONG_MESSAGE_CHAR_THRESHOLD) {
    return `message:${item.message.role}:long`;
  }
  const lengthBucket = textLength >= TIMELINE_MEDIUM_MESSAGE_CHAR_THRESHOLD ? 1 : 0;
  return `message:${item.message.role}:${lengthBucket}`;
}

export interface TimelineSelectionNodeLike {
  readonly parentElement: TimelineSelectionElementLike | null;
  contains(other: TimelineSelectionNodeLike | null): boolean;
}

export interface TimelineSelectionElementLike extends TimelineSelectionNodeLike {
  readonly nextElementSibling: TimelineSelectionElementLike | null;
  closest(selector: string): TimelineSelectionElementLike | null;
  getAttribute(name: string): string | null;
  matches(selector: string): boolean;
  querySelector(selector: string): TimelineSelectionElementLike | null;
  querySelectorAll(selector: string): Iterable<TimelineSelectionElementLike>;
}

export interface TimelineSelectionRangeLike {
  readonly collapsed: boolean;
  readonly startContainer: TimelineSelectionNodeLike;
  readonly endContainer: TimelineSelectionNodeLike;
  readonly commonAncestorContainer: TimelineSelectionNodeLike;
  intersectsNode(node: TimelineSelectionNodeLike): boolean;
}

export interface TimelineSelectionLike {
  readonly isCollapsed: boolean;
  readonly rangeCount: number;
  getRangeAt(index: number): TimelineSelectionRangeLike;
}

function isSelectionElement(
  node: TimelineSelectionNodeLike | null,
): node is TimelineSelectionElementLike {
  return (
    node !== null &&
    "closest" in node &&
    typeof (node as Partial<TimelineSelectionElementLike>).closest === "function"
  );
}

function toSelectionElement(
  node: TimelineSelectionNodeLike | null,
): TimelineSelectionElementLike | null {
  if (node === null) return null;
  return isSelectionElement(node) ? node : node.parentElement;
}

function findClosestTimelineRow(
  node: TimelineSelectionNodeLike | null,
  viewport: TimelineSelectionElementLike,
): TimelineSelectionElementLike | null {
  const element = toSelectionElement(node);
  if (element === null) return null;
  const row = element.closest(TIMELINE_ROW_SELECTOR);
  if (row === null || !viewport.contains(row)) return null;
  return row;
}

function findDirectChildOf(
  descendant: TimelineSelectionElementLike,
  ancestor: TimelineSelectionElementLike,
): TimelineSelectionElementLike | null {
  let current: TimelineSelectionElementLike | null = descendant;
  while (current !== null && current.parentElement !== ancestor) {
    current = current.parentElement;
  }
  return current;
}

function appendUniqueRowId(
  rowIds: string[],
  seen: Set<string>,
  row: TimelineSelectionElementLike | null,
): void {
  if (row === null) return;
  const rowId = row.getAttribute(TIMELINE_ROW_ATTRIBUTE);
  if (!rowId || seen.has(rowId)) return;
  seen.add(rowId);
  rowIds.push(rowId);
}

/**
 * Computes the timeline row IDs intersected by the active DOM selection.
 *
 * Bails out early when the selection is collapsed, empty, or outside the
 * viewport. When the selection endpoints resolve to timeline row ancestors,
 * handles single-row selections in O(1) and multi-row selections via a bounded
 * sibling walk between the two endpoints, falling back to a viewport scan only
 * when endpoints fall outside individual rows (for example, Select All).
 */
export function computeSelectedTimelineRowIds(
  viewport: TimelineSelectionElementLike,
  selection: TimelineSelectionLike | null,
): ReadonlyArray<string> {
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) {
    return EMPTY_TIMELINE_ROW_IDS;
  }
  const range = selection.getRangeAt(0);
  if (range.collapsed) {
    return EMPTY_TIMELINE_ROW_IDS;
  }

  const commonAncestor = range.commonAncestorContainer;
  const insideViewport = viewport.contains(commonAncestor);
  if (!insideViewport) {
    // Disjoint subtrees cannot intersect the timeline at all.
    if (!commonAncestor.contains(viewport) || !range.intersectsNode(viewport)) {
      return EMPTY_TIMELINE_ROW_IDS;
    }
  }

  const startRow = findClosestTimelineRow(range.startContainer, viewport);
  const endRow = findClosestTimelineRow(range.endContainer, viewport);

  if (startRow !== null && endRow !== null) {
    if (startRow === endRow) {
      const rowId = startRow.getAttribute(TIMELINE_ROW_ATTRIBUTE);
      return rowId ? [rowId] : EMPTY_TIMELINE_ROW_IDS;
    }

    const commonElement = toSelectionElement(commonAncestor);
    if (commonElement !== null) {
      const startBranch = findDirectChildOf(startRow, commonElement);
      const endBranch = findDirectChildOf(endRow, commonElement);
      if (startBranch !== null && endBranch !== null && startBranch !== endBranch) {
        const rowIds: string[] = [];
        const seen = new Set<string>();
        let cursor: TimelineSelectionElementLike | null = startBranch;
        let reachedEnd = false;
        while (cursor !== null) {
          if (cursor === startBranch) {
            appendUniqueRowId(rowIds, seen, startRow);
          } else if (cursor === endBranch) {
            appendUniqueRowId(rowIds, seen, endRow);
            reachedEnd = true;
            break;
          } else {
            // Each LegendList slot contains at most one row element at shallow depth;
            // querySelector stops immediately without traversing nested markdown nodes.
            const row = cursor.matches(TIMELINE_ROW_SELECTOR)
              ? cursor
              : cursor.querySelector(TIMELINE_ROW_SELECTOR);
            if (row !== null && range.intersectsNode(row)) {
              appendUniqueRowId(rowIds, seen, row);
            }
          }
          cursor = cursor.nextElementSibling;
        }
        if (reachedEnd) {
          return rowIds.length === 0 ? EMPTY_TIMELINE_ROW_IDS : rowIds;
        }
      }
    }
  }

  // Fallback for selections that start or end outside row elements (e.g. header/footer or Select All).
  const fallbackRowIds: string[] = [];
  const seen = new Set<string>();
  for (const row of viewport.querySelectorAll(TIMELINE_ROW_SELECTOR)) {
    if (range.intersectsNode(row)) {
      appendUniqueRowId(fallbackRowIds, seen, row);
    }
  }
  return fallbackRowIds.length === 0 ? EMPTY_TIMELINE_ROW_IDS : fallbackRowIds;
}

/**
 * Returns true when two selected timeline row ID lists represent the same set
 * of row IDs, avoiding unnecessary React state updates when selection changes
 * stay within the same rows (or recycled rows swap DOM order).
 */
export function areSelectedTimelineRowIdsEqual(
  left: ReadonlyArray<string>,
  right: ReadonlyArray<string>,
): boolean {
  if (left === right) return true;
  if (left.length !== right.length) {
    if (left.length === 0 || right.length === 0) return false;
    const leftSet = new Set(left);
    const rightSet = new Set(right);
    if (leftSet.size !== rightSet.size) return false;
    for (const id of rightSet) {
      if (!leftSet.has(id)) return false;
    }
    return true;
  }
  if (left.every((id, index) => id === right[index])) {
    return true;
  }
  const leftSet = new Set(left);
  return right.every((id) => leftSet.has(id)) && new Set(right).size === leftSet.size;
}

export interface TimelineMinimapIndexRange {
  readonly start: number;
  readonly end: number;
}

/**
 * Resolves the contiguous `[start, end]` range of minimap items whose turn spans
 * intersect `[visibleStart, visibleEnd]`, in O(log N) over sorted `rowIndices`.
 *
 * Returns `null` when no turn intersects the visible range.
 */
export function resolveVisibleMinimapItemRange(
  rowIndices: ReadonlyArray<number>,
  visibleStart: number | null | undefined,
  visibleEnd: number | null | undefined,
): TimelineMinimapIndexRange | null {
  const count = rowIndices.length;
  if (count === 0 || visibleStart == null || visibleEnd == null) {
    return null;
  }

  // Last turn starting at or before `visibleEnd` (upper bound - 1).
  let low = 0;
  let high = count - 1;
  let end = -1;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    if (rowIndices[mid]! <= visibleEnd) {
      end = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  if (end < 0) return null;

  // First turn whose span reaches past `visibleStart`: the last turn starting at
  // or before `visibleStart`, or index 0 if the first turn starts after `visibleStart`.
  low = 0;
  high = end;
  let start = 0;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    if (rowIndices[mid]! <= visibleStart) {
      start = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return start <= end ? { start, end } : null;
}
