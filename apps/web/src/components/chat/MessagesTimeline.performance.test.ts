import { describe, expect, it, vi } from "vite-plus/test";

import {
  areSelectedTimelineRowIdsEqual,
  computeSelectedTimelineRowIds,
  resolveTimelineItemType,
  TIMELINE_LONG_MESSAGE_CHAR_THRESHOLD,
  TIMELINE_MEDIUM_MESSAGE_CHAR_THRESHOLD,
  type TimelineSelectionElementLike,
  type TimelineSelectionLike,
  type TimelineSelectionNodeLike,
  type TimelineSelectionRangeLike,
} from "./MessagesTimeline.performance";

class FakeElement implements TimelineSelectionElementLike {
  parentElement: FakeElement | null = null;
  children: FakeElement[] = [];
  readonly attributes = new Map<string, string>();
  readonly querySelectorAllSpy = vi.fn<() => Iterable<TimelineSelectionElementLike>>(() =>
    this.collectMatching("[data-timeline-row-id]"),
  );

  constructor(rowId?: string) {
    if (rowId !== undefined) {
      this.attributes.set("data-timeline-row-id", rowId);
    }
  }

  appendChild(child: FakeElement): FakeElement {
    child.parentElement = this;
    this.children.push(child);
    return child;
  }

  get nextElementSibling(): FakeElement | null {
    if (this.parentElement === null) return null;
    const index = this.parentElement.children.indexOf(this);
    if (index < 0) return null;
    return this.parentElement.children[index + 1] ?? null;
  }

  contains(other: TimelineSelectionNodeLike | null): boolean {
    let current: TimelineSelectionNodeLike | null = other;
    while (current !== null) {
      if (current === this) return true;
      current = current.parentElement;
    }
    return false;
  }

  getAttribute(name: string): string | null {
    return this.attributes.get(name) ?? null;
  }

  matches(selector: string): boolean {
    if (selector === "[data-timeline-row-id]") {
      return this.attributes.has("data-timeline-row-id");
    }
    return false;
  }

  closest(selector: string): FakeElement | null {
    if (this.matches(selector)) return this;
    return this.parentElement?.closest(selector) ?? null;
  }

  querySelector(selector: string): FakeElement | null {
    for (const child of this.children) {
      if (child.matches(selector)) return child;
      const found = child.querySelector(selector);
      if (found !== null) return found;
    }
    return null;
  }

  private collectMatching(selector: string): FakeElement[] {
    const matches: FakeElement[] = [];
    for (const child of this.children) {
      if (child.matches(selector)) matches.push(child);
      matches.push(...child.collectMatching(selector));
    }
    return matches;
  }

  querySelectorAll(selector: string): Iterable<TimelineSelectionElementLike> {
    if (selector === "[data-timeline-row-id]") {
      return this.querySelectorAllSpy();
    }
    return this.collectMatching(selector);
  }
}

class FakeTextNode implements TimelineSelectionNodeLike {
  constructor(readonly parentElement: FakeElement | null) {}

  contains(other: TimelineSelectionNodeLike | null): boolean {
    return other === this;
  }
}

function buildTimelineFixture(rowIds: ReadonlyArray<string>) {
  const documentBody = new FakeElement();
  const outsideElement = documentBody.appendChild(new FakeElement());
  const viewport = documentBody.appendChild(new FakeElement());
  const listContent = viewport.appendChild(new FakeElement());
  const rowsById = new Map<string, { slot: FakeElement; row: FakeElement; text: FakeTextNode }>();

  for (const rowId of rowIds) {
    const slot = listContent.appendChild(new FakeElement());
    const frame = slot.appendChild(new FakeElement());
    const row = frame.appendChild(new FakeElement(rowId));
    const text = new FakeTextNode(row);
    rowsById.set(rowId, { slot, row, text });
  }

  return { documentBody, outsideElement, viewport, listContent, rowsById };
}

function createSelection(range: TimelineSelectionRangeLike | null): TimelineSelectionLike {
  return {
    isCollapsed: range === null || range.collapsed,
    rangeCount: range === null ? 0 : 1,
    getRangeAt: () => {
      if (range === null) {
        throw new Error("No range available");
      }
      return range;
    },
  };
}

describe("resolveTimelineItemType", () => {
  it("returns item.kind directly for non-message rows", () => {
    expect(resolveTimelineItemType({ kind: "work" })).toBe("work");
    expect(resolveTimelineItemType({ kind: "turn-fold" })).toBe("turn-fold");
    expect(resolveTimelineItemType({ kind: "assistant-meta" })).toBe("assistant-meta");
  });

  it("buckets short and medium messages by role and length", () => {
    expect(
      resolveTimelineItemType({
        kind: "message",
        message: { role: "assistant", text: "" },
      }),
    ).toBe("message:assistant:0");

    expect(
      resolveTimelineItemType({
        kind: "message",
        message: {
          role: "user",
          text: "x".repeat(TIMELINE_MEDIUM_MESSAGE_CHAR_THRESHOLD - 1),
        },
      }),
    ).toBe("message:user:0");

    expect(
      resolveTimelineItemType({
        kind: "message",
        message: {
          role: "assistant",
          text: "x".repeat(TIMELINE_MEDIUM_MESSAGE_CHAR_THRESHOLD),
        },
      }),
    ).toBe("message:assistant:1");

    expect(
      resolveTimelineItemType({
        kind: "message",
        message: {
          role: "assistant",
          text: "x".repeat(TIMELINE_LONG_MESSAGE_CHAR_THRESHOLD - 1),
        },
      }),
    ).toBe("message:assistant:1");
  });

  it("shares a long-message bucket for messages >= 4,000 chars so containers recycle", () => {
    const firstLongAssistant = resolveTimelineItemType({
      kind: "message",
      message: {
        role: "assistant",
        text: "a".repeat(TIMELINE_LONG_MESSAGE_CHAR_THRESHOLD),
      },
    });
    const secondLongAssistant = resolveTimelineItemType({
      kind: "message",
      message: {
        role: "assistant",
        text: "b".repeat(50_000),
      },
    });
    const longUser = resolveTimelineItemType({
      kind: "message",
      message: {
        role: "user",
        text: "u".repeat(12_000),
      },
    });

    expect(firstLongAssistant).toBe("message:assistant:long");
    expect(secondLongAssistant).toBe("message:assistant:long");
    expect(longUser).toBe("message:user:long");
  });
});

describe("computeSelectedTimelineRowIds", () => {
  it("bails out early for null, empty, or collapsed selections", () => {
    const { viewport, rowsById } = buildTimelineFixture(["row-1", "row-2"]);
    const row1 = rowsById.get("row-1")!;

    expect(computeSelectedTimelineRowIds(viewport, null)).toEqual([]);
    expect(computeSelectedTimelineRowIds(viewport, createSelection(null))).toEqual([]);
    expect(
      computeSelectedTimelineRowIds(
        viewport,
        createSelection({
          collapsed: true,
          startContainer: row1.text,
          endContainer: row1.text,
          commonAncestorContainer: row1.row,
          intersectsNode: () => true,
        }),
      ),
    ).toEqual([]);
    expect(viewport.querySelectorAllSpy).not.toHaveBeenCalled();
  });

  it("bails out early when the selection is outside the timeline viewport", () => {
    const { documentBody, outsideElement, viewport } = buildTimelineFixture(["row-1", "row-2"]);
    const outsideText = new FakeTextNode(outsideElement);

    expect(
      computeSelectedTimelineRowIds(
        viewport,
        createSelection({
          collapsed: false,
          startContainer: outsideText,
          endContainer: outsideText,
          commonAncestorContainer: outsideElement,
          intersectsNode: () => false,
        }),
      ),
    ).toEqual([]);

    expect(
      computeSelectedTimelineRowIds(
        viewport,
        createSelection({
          collapsed: false,
          startContainer: outsideText,
          endContainer: outsideText,
          commonAncestorContainer: documentBody,
          intersectsNode: () => false,
        }),
      ),
    ).toEqual([]);
    expect(viewport.querySelectorAllSpy).not.toHaveBeenCalled();
  });

  it("resolves a single-row selection from closest() without scanning the viewport", () => {
    const { viewport, rowsById } = buildTimelineFixture(["row-1", "row-2", "row-3"]);
    const row2 = rowsById.get("row-2")!;

    const result = computeSelectedTimelineRowIds(
      viewport,
      createSelection({
        collapsed: false,
        startContainer: row2.text,
        endContainer: row2.text,
        commonAncestorContainer: row2.row,
        intersectsNode: (node) => node === row2.row || node === viewport,
      }),
    );

    expect(result).toEqual(["row-2"]);
    expect(viewport.querySelectorAllSpy).not.toHaveBeenCalled();
  });

  it("walks only sibling slots between start and end rows for multi-row selections", () => {
    const { viewport, listContent, rowsById } = buildTimelineFixture([
      "row-1",
      "row-2",
      "row-3",
      "row-4",
      "row-5",
    ]);
    const row2 = rowsById.get("row-2")!;
    const row3 = rowsById.get("row-3")!;
    const row4 = rowsById.get("row-4")!;
    const intersectsSpy = vi.fn(
      (node: TimelineSelectionNodeLike) =>
        node === viewport || node === row2.row || node === row3.row || node === row4.row,
    );

    const result = computeSelectedTimelineRowIds(
      viewport,
      createSelection({
        collapsed: false,
        startContainer: row2.text,
        endContainer: row4.text,
        commonAncestorContainer: listContent,
        intersectsNode: intersectsSpy,
      }),
    );

    expect(result).toEqual(["row-2", "row-3", "row-4"]);
    expect(viewport.querySelectorAllSpy).not.toHaveBeenCalled();
    // Only the intermediate row needed an intersection check; rows outside the endpoints were untouched.
    expect(intersectsSpy).toHaveBeenCalledTimes(1);
    expect(intersectsSpy).toHaveBeenCalledWith(row3.row);
  });

  it("falls back to scanning the viewport when selection endpoints sit outside row elements", () => {
    const { documentBody, outsideElement, viewport, rowsById } = buildTimelineFixture([
      "row-1",
      "row-2",
      "row-3",
    ]);
    const row1 = rowsById.get("row-1")!;
    const row2 = rowsById.get("row-2")!;

    const result = computeSelectedTimelineRowIds(
      viewport,
      createSelection({
        collapsed: false,
        startContainer: outsideElement,
        endContainer: viewport,
        commonAncestorContainer: documentBody,
        intersectsNode: (node) => node === viewport || node === row1.row || node === row2.row,
      }),
    );

    expect(result).toEqual(["row-1", "row-2"]);
    expect(viewport.querySelectorAllSpy).toHaveBeenCalledTimes(1);
  });
});

describe("areSelectedTimelineRowIdsEqual", () => {
  it("treats identical sets as equal regardless of recycled DOM order", () => {
    expect(areSelectedTimelineRowIdsEqual([], [])).toBe(true);
    expect(areSelectedTimelineRowIdsEqual(["row-1", "row-2"], ["row-1", "row-2"])).toBe(true);
    expect(areSelectedTimelineRowIdsEqual(["row-1", "row-2"], ["row-2", "row-1"])).toBe(true);
    expect(areSelectedTimelineRowIdsEqual(["row-1"], ["row-1", "row-2"])).toBe(false);
    expect(areSelectedTimelineRowIdsEqual(["row-1", "row-2"], ["row-1", "row-3"])).toBe(false);
  });
});
