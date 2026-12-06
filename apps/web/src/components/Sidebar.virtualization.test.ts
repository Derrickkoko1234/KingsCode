import { describe, expect, it } from "vite-plus/test";

import {
  buildSidebarVirtualSegments,
  computeSidebarVirtualLayout,
  computeSidebarVirtualRange,
  resolveSidebarPinnedIndices,
  shouldVirtualizeSidebarList,
  SIDEBAR_LIST_GAP_PX,
  SIDEBAR_ROW_ESTIMATED_HEIGHT_PX,
  SIDEBAR_VIRTUALIZATION_THRESHOLD,
  type SidebarVirtualLayoutItem,
} from "./Sidebar.virtualization";

function makeCardItems(count: number): SidebarVirtualLayoutItem[] {
  return Array.from({ length: count }, (_, index) => ({
    id: `thread-${index}`,
    estimatedHeightPx: SIDEBAR_ROW_ESTIMATED_HEIGHT_PX.card,
    focusable: true,
  }));
}

describe("shouldVirtualizeSidebarList", () => {
  it("disables virtualization for short lists at or below the threshold", () => {
    expect(shouldVirtualizeSidebarList(0)).toBe(false);
    expect(shouldVirtualizeSidebarList(10)).toBe(false);
    expect(shouldVirtualizeSidebarList(SIDEBAR_VIRTUALIZATION_THRESHOLD)).toBe(false);
  });

  it("enables virtualization once thread rows exceed the threshold", () => {
    expect(shouldVirtualizeSidebarList(SIDEBAR_VIRTUALIZATION_THRESHOLD + 1)).toBe(true);
    expect(shouldVirtualizeSidebarList(250)).toBe(true);
    expect(shouldVirtualizeSidebarList(20, 15)).toBe(true);
    expect(shouldVirtualizeSidebarList(15, 15)).toBe(false);
  });
});

describe("computeSidebarVirtualLayout", () => {
  it("computes prefix-sum offsets with gap-px and zero net height for zero-height markers", () => {
    const items: SidebarVirtualLayoutItem[] = [
      { id: "marker:pinned-header", estimatedHeightPx: 0, alwaysMount: true },
      { id: "thread-0", estimatedHeightPx: 82, focusable: true },
      { id: "marker:pinned-divider", estimatedHeightPx: 0, alwaysMount: true },
      { id: "thread-1", estimatedHeightPx: 82, focusable: true },
      { id: "shelf:settled", estimatedHeightPx: 32, focusable: true, alwaysMount: true },
    ];

    const layout = computeSidebarVirtualLayout(items);
    expect(layout.offsetsPx).toEqual([0, 0, 83, 83, 166]);
    expect(layout.heightsPx).toEqual([0, 82, 0, 82, 32]);
    // 82 + 1 + 82 + 1 + 32 = 198
    expect(layout.totalHeightPx).toBe(198);
  });

  it("applies measured heights when available", () => {
    const items = makeCardItems(3);
    const measured = new Map([["thread-1", 64]]);

    const layout = computeSidebarVirtualLayout(items, measured);
    expect(layout.heightsPx).toEqual([82, 64, 82]);
    expect(layout.offsetsPx).toEqual([0, 83, 148]);
    expect(layout.totalHeightPx).toBe(230);
  });

  it("handles an empty item list", () => {
    expect(computeSidebarVirtualLayout([])).toEqual({
      offsetsPx: [],
      heightsPx: [],
      totalHeightPx: 0,
    });
  });
});

describe("computeSidebarVirtualRange", () => {
  it("returns an empty range for an empty layout", () => {
    const layout = computeSidebarVirtualLayout([]);
    expect(
      computeSidebarVirtualRange({
        layout,
        scrollTopPx: 0,
        viewportHeightPx: 600,
      }),
    ).toEqual({ startIndex: 0, endIndex: -1 });
  });

  it("windows a 200-row list around scrollTop with overscan", () => {
    const items = makeCardItems(200);
    const layout = computeSidebarVirtualLayout(items);

    const topRange = computeSidebarVirtualRange({
      layout,
      scrollTopPx: 0,
      viewportHeightPx: 500,
      overscanPx: 250,
    });
    expect(topRange.startIndex).toBe(0);
    expect(topRange.endIndex).toBeLessThan(15);

    const middleRange = computeSidebarVirtualRange({
      layout,
      scrollTopPx: 83 * 100,
      viewportHeightPx: 500,
      overscanPx: 250,
    });
    expect(middleRange.startIndex).toBeGreaterThan(90);
    expect(middleRange.startIndex).toBeLessThan(100);
    expect(middleRange.endIndex).toBeGreaterThan(105);
    expect(middleRange.endIndex).toBeLessThan(115);
  });

  it("accounts for listOffsetTopPx above the virtualized items", () => {
    const items = makeCardItems(100);
    const layout = computeSidebarVirtualLayout(items);

    const range = computeSidebarVirtualRange({
      layout,
      scrollTopPx: 1000,
      listOffsetTopPx: 1000,
      viewportHeightPx: 400,
      overscanPx: 0,
    });
    expect(range.startIndex).toBe(0);
  });

  it("uses the default viewport height when the scroll container has zero layout height", () => {
    const items = makeCardItems(100);
    const layout = computeSidebarVirtualLayout(items);

    const range = computeSidebarVirtualRange({
      layout,
      scrollTopPx: 0,
      viewportHeightPx: 0,
      overscanPx: 0,
    });
    expect(range.startIndex).toBe(0);
    expect(range.endIndex).toBeGreaterThan(0);
    expect(range.endIndex).toBeLessThan(20);
  });
});

describe("resolveSidebarPinnedIndices", () => {
  it("pins structural markers, active/dragged/renaming rows, Home/End boundaries, and focus navigation neighbors", () => {
    const items: SidebarVirtualLayoutItem[] = [
      { id: "marker:pinned-header", estimatedHeightPx: 0, alwaysMount: true },
      { id: "folder:alpha", estimatedHeightPx: 40, focusable: true },
      {
        id: "thread-0",
        estimatedHeightPx: 36,
        focusable: true,
        navigationParentId: "folder:alpha",
      },
      {
        id: "thread-1",
        estimatedHeightPx: 36,
        focusable: true,
        navigationParentId: "folder:alpha",
      },
      {
        id: "thread-2",
        estimatedHeightPx: 36,
        focusable: true,
        navigationParentId: "folder:alpha",
      },
      {
        id: "thread-3",
        estimatedHeightPx: 36,
        focusable: true,
        navigationParentId: "folder:alpha",
      },
      {
        id: "thread-4",
        estimatedHeightPx: 36,
        focusable: true,
        navigationParentId: "folder:alpha",
      },
      { id: "shelf:settled", estimatedHeightPx: 32, focusable: true, alwaysMount: true },
    ];

    const pinned = resolveSidebarPinnedIndices({
      items,
      pinnedItemIds: new Set(["thread-4"]),
      focusedRowId: "thread-2",
    });

    // Always-mount markers
    expect(pinned.has(0)).toBe(true);
    expect(pinned.has(7)).toBe(true);
    // Home/End focusable boundaries
    expect(pinned.has(1)).toBe(true);
    expect(pinned.has(7)).toBe(true);
    // Active/dragged/renaming pinned id
    expect(pinned.has(6)).toBe(true);
    // Focused row, immediate neighbors (ArrowUp/ArrowDown), and parent folder header (ArrowLeft)
    expect(pinned.has(3)).toBe(true);
    expect(pinned.has(4)).toBe(true);
    expect(pinned.has(5)).toBe(true);
    // Unrelated row remains unpinned
    expect(pinned.has(2)).toBe(false);
  });
});

describe("buildSidebarVirtualSegments", () => {
  it("preserves exact total height and vertical offsets across spacers and pinned rows", () => {
    const items = makeCardItems(100);
    const layout = computeSidebarVirtualLayout(items);
    const pinnedIndices = new Set([0, 20, 99]);
    const range = { startIndex: 50, endIndex: 60 };

    const segments = buildSidebarVirtualSegments({
      layout,
      range,
      pinnedIndices,
    });

    const mountedIndices = segments
      .filter((segment) => segment.kind === "item")
      .map((segment) => segment.index);
    expect(mountedIndices).toEqual([0, 20, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 99]);

    // Simulate flex-col with gap-px and verify every mounted row lands at its exact unvirtualized offset.
    let renderedTopPx = 0;
    for (const [segmentIndex, segment] of segments.entries()) {
      if (segmentIndex > 0) renderedTopPx += SIDEBAR_LIST_GAP_PX;
      if (segment.kind === "spacer") {
        renderedTopPx += segment.heightPx;
      } else {
        expect(renderedTopPx).toBe(layout.offsetsPx[segment.index]);
        renderedTopPx += layout.heightsPx[segment.index]!;
      }
    }
    expect(renderedTopPx).toBe(layout.totalHeightPx);
  });

  it("omits zero-height spacers", () => {
    const items: SidebarVirtualLayoutItem[] = [
      { id: "marker:a", estimatedHeightPx: 0 },
      { id: "thread-0", estimatedHeightPx: 82, focusable: true },
    ];
    const layout = computeSidebarVirtualLayout(items);

    const segments = buildSidebarVirtualSegments({
      layout,
      range: { startIndex: 1, endIndex: 1 },
      pinnedIndices: new Set(),
    });

    expect(segments).toEqual([{ kind: "item", index: 1 }]);
  });
});
