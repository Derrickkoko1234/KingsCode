import { describe, expect, it, vi } from "vite-plus/test";

import {
  clearShapes,
  getMarkupRectBounds,
  type MarkupArrowShape,
  type MarkupFreehandShape,
  type MarkupRectShape,
  normalizeMarkupShape,
  pushShape,
  renderMarkupShapes,
  undoShape,
} from "./composerImageMarkup.logic";

const style = { color: "#ef4444", strokeWidth: 0.005 } as const;

const rectangle: MarkupRectShape = {
  ...style,
  type: "rect",
  start: { x: 0.1, y: 0.2 },
  end: { x: 0.5, y: 0.6 },
};

const arrow: MarkupArrowShape = {
  ...style,
  type: "arrow",
  start: { x: 0.1, y: 0.5 },
  end: { x: 0.9, y: 0.5 },
};

function createMockContext() {
  const mocks = {
    save: vi.fn(),
    restore: vi.fn(),
    beginPath: vi.fn(),
    rect: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    closePath: vi.fn(),
    stroke: vi.fn(),
    fill: vi.fn(),
    arc: vi.fn(),
  };
  const context = {
    ...mocks,
    strokeStyle: "",
    fillStyle: "",
    lineWidth: 1,
    lineCap: "butt",
    lineJoin: "miter",
  } as unknown as CanvasRenderingContext2D;
  return { context, mocks };
}

describe("markup shape history", () => {
  it("pushes, undoes, and clears without mutating prior histories", () => {
    const initial = Object.freeze([rectangle]);
    const withArrow = pushShape(initial, arrow);

    expect(initial).toEqual([rectangle]);
    expect(withArrow).toEqual([rectangle, arrow]);
    expect(withArrow).not.toBe(initial);
    expect(undoShape(withArrow)).toEqual(initial);
    expect(undoShape(initial)).toEqual([]);
    expect(clearShapes()).toEqual([]);
  });

  it("normalizes shapes when pushing them", () => {
    const result = pushShape([], {
      ...arrow,
      start: { x: -1, y: 2 },
      end: { x: 0.25, y: Number.NaN },
      strokeWidth: 100,
    });

    expect(result[0]).toMatchObject({
      start: { x: 0, y: 1 },
      end: { x: 0.25, y: 0 },
      strokeWidth: 0.05,
    });
  });
});

describe("markup normalization", () => {
  it("clamps rectangle points and computes direction-independent bounds", () => {
    const shape: MarkupRectShape = {
      ...rectangle,
      start: { x: 0.8, y: 1.4 },
      end: { x: -0.2, y: 0.2 },
    };

    expect(normalizeMarkupShape(shape)).toMatchObject({
      start: { x: 0.8, y: 1 },
      end: { x: 0, y: 0.2 },
    });
    expect(getMarkupRectBounds(shape)).toEqual({
      x: 0,
      y: 0.2,
      width: 0.8,
      height: 0.8,
    });
  });

  it("clamps arrow endpoints and non-finite coordinates", () => {
    const shape: MarkupArrowShape = {
      ...arrow,
      start: { x: Number.NaN, y: -0.5 },
      end: { x: 1.5, y: 0.25 },
    };

    expect(normalizeMarkupShape(shape)).toMatchObject({
      start: { x: 0, y: 0 },
      end: { x: 1, y: 0.25 },
    });
  });

  it("clamps every freehand point without changing the source path", () => {
    const points = [
      { x: -0.1, y: 0.2 },
      { x: 0.5, y: 1.5 },
      { x: Number.POSITIVE_INFINITY, y: Number.NaN },
    ];
    const shape: MarkupFreehandShape = { ...style, type: "freehand", points };

    expect(normalizeMarkupShape(shape)).toMatchObject({
      points: [
        { x: 0, y: 0.2 },
        { x: 0.5, y: 1 },
        { x: 0, y: 0 },
      ],
    });
    expect(points[0]).toEqual({ x: -0.1, y: 0.2 });
    expect(points[2]).toEqual({ x: Number.POSITIVE_INFINITY, y: Number.NaN });
  });
});

describe("renderMarkupShapes", () => {
  it("draws a scaled rectangle outline with a proportional stroke", () => {
    const { context, mocks } = createMockContext();

    renderMarkupShapes(context, 800, 400, [rectangle]);

    expect(mocks.rect).toHaveBeenCalledWith(80, 80, 320, 160);
    expect(mocks.stroke).toHaveBeenCalledOnce();
    expect(context.lineWidth).toBe(2);
    expect(context.strokeStyle).toBe(style.color);
    expect(mocks.save).toHaveBeenCalledOnce();
    expect(mocks.restore).toHaveBeenCalledOnce();
  });

  it("draws an arrow line and a clean filled arrowhead", () => {
    const { context, mocks } = createMockContext();

    renderMarkupShapes(context, 800, 400, [arrow]);

    expect(mocks.moveTo).toHaveBeenNthCalledWith(1, 80, 200);
    expect(mocks.lineTo).toHaveBeenNthCalledWith(1, 720, 200);
    expect(mocks.stroke).toHaveBeenCalledOnce();
    expect(mocks.moveTo).toHaveBeenNthCalledWith(2, 720, 200);
    expect(mocks.lineTo).toHaveBeenNthCalledWith(2, 696, 212);
    expect(mocks.lineTo).toHaveBeenNthCalledWith(3, 696, 188);
    expect(mocks.closePath).toHaveBeenCalledOnce();
    expect(mocks.fill).toHaveBeenCalledOnce();
  });

  it("draws freehand paths through every normalized point", () => {
    const { context, mocks } = createMockContext();
    const freehand: MarkupFreehandShape = {
      ...style,
      type: "freehand",
      points: [
        { x: 0.1, y: 0.1 },
        { x: 0.2, y: 0.2 },
        { x: 0.3, y: 0.15 },
      ],
    };

    renderMarkupShapes(context, 800, 400, [freehand]);

    expect(mocks.moveTo).toHaveBeenCalledWith(80, 40);
    expect(mocks.lineTo).toHaveBeenNthCalledWith(1, 160, 80);
    expect(mocks.lineTo).toHaveBeenNthCalledWith(2, 240, 60);
    expect(mocks.stroke).toHaveBeenCalledOnce();
  });

  it("draws a dot for a single-point freehand mark", () => {
    const { context, mocks } = createMockContext();
    const freehand: MarkupFreehandShape = {
      ...style,
      type: "freehand",
      points: [{ x: 0.5, y: 0.5 }],
    };

    renderMarkupShapes(context, 800, 400, [freehand]);

    expect(mocks.arc).toHaveBeenCalledWith(400, 200, 1, 0, Math.PI * 2);
    expect(mocks.fill).toHaveBeenCalledOnce();
  });

  it("does not touch the context for empty markup or invalid dimensions", () => {
    const { context, mocks } = createMockContext();

    renderMarkupShapes(context, 800, 400, []);
    renderMarkupShapes(context, 0, 400, [rectangle]);

    expect(mocks.save).not.toHaveBeenCalled();
    expect(mocks.rect).not.toHaveBeenCalled();
  });
});
