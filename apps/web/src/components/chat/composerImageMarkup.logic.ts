/** Normalized drawing geometry and immutable history for composer image markup. */

export type MarkupTool = "rect" | "arrow" | "freehand";

export interface MarkupPoint {
  readonly x: number;
  readonly y: number;
}

interface MarkupShapeStyle {
  readonly color: string;
  /** Stroke width as a fraction of the image's shorter edge. */
  readonly strokeWidth: number;
}

export interface MarkupRectShape extends MarkupShapeStyle {
  readonly type: "rect";
  readonly start: MarkupPoint;
  readonly end: MarkupPoint;
}

export interface MarkupArrowShape extends MarkupShapeStyle {
  readonly type: "arrow";
  readonly start: MarkupPoint;
  readonly end: MarkupPoint;
}

export interface MarkupFreehandShape extends MarkupShapeStyle {
  readonly type: "freehand";
  readonly points: ReadonlyArray<MarkupPoint>;
}

export type MarkupShape = MarkupRectShape | MarkupArrowShape | MarkupFreehandShape;

export interface MarkupRectBounds {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export const MARKUP_STROKE_COLORS = [
  "#ef4444",
  "#f59e0b",
  "#3b82f6",
  "#22c55e",
  "#ffffff",
] as const;

export const MARKUP_STROKE_WIDTHS = [0.0025, 0.005, 0.01] as const;
export const DEFAULT_MARKUP_STROKE_WIDTH = MARKUP_STROKE_WIDTHS[1];
export const MAX_MARKUP_EXPORT_EDGE = 4096;

const EMPTY_SHAPES: ReadonlyArray<MarkupShape> = Object.freeze([]);

function clampUnitInterval(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.min(1, value)) : 0;
}

/** Clamps a display-space point into the image's normalized coordinate system. */
export function normalizeMarkupPoint(point: MarkupPoint): MarkupPoint {
  return {
    x: clampUnitInterval(point.x),
    y: clampUnitInterval(point.y),
  };
}

function normalizeStrokeWidth(strokeWidth: number): number {
  if (!Number.isFinite(strokeWidth)) return DEFAULT_MARKUP_STROKE_WIDTH;
  return Math.max(0.001, Math.min(0.05, strokeWidth));
}

/** Returns a clamped, independently owned shape without mutating the input. */
export function normalizeMarkupShape(shape: MarkupShape): MarkupShape {
  const style = {
    color: shape.color,
    strokeWidth: normalizeStrokeWidth(shape.strokeWidth),
  };
  switch (shape.type) {
    case "rect":
    case "arrow":
      return {
        ...style,
        type: shape.type,
        start: normalizeMarkupPoint(shape.start),
        end: normalizeMarkupPoint(shape.end),
      };
    case "freehand":
      return {
        ...style,
        type: "freehand",
        points: shape.points.map(normalizeMarkupPoint),
      };
  }
}

/** Normalized bounds for a rectangle, including rectangles drawn in any direction. */
export function getMarkupRectBounds(shape: MarkupRectShape): MarkupRectBounds {
  const start = normalizeMarkupPoint(shape.start);
  const end = normalizeMarkupPoint(shape.end);
  return {
    x: Math.min(start.x, end.x),
    y: Math.min(start.y, end.y),
    width: Math.abs(end.x - start.x),
    height: Math.abs(end.y - start.y),
  };
}

/** Appends a normalized shape to a new history array. */
export function pushShape(shapes: ReadonlyArray<MarkupShape>, shape: MarkupShape): MarkupShape[] {
  return [...shapes, normalizeMarkupShape(shape)];
}

/** Removes the most recently added shape without mutating the supplied history. */
export function undoShape(shapes: ReadonlyArray<MarkupShape>): MarkupShape[] {
  return shapes.slice(0, -1);
}

/** Returns the shared empty markup history. */
export function clearShapes(): ReadonlyArray<MarkupShape> {
  return EMPTY_SHAPES;
}

/** False for gestures that would not leave a visible mark. */
export function hasMarkupShapeContent(shape: MarkupShape): boolean {
  switch (shape.type) {
    case "rect": {
      const bounds = getMarkupRectBounds(shape);
      return bounds.width > 0 && bounds.height > 0;
    }
    case "arrow":
      return shape.start.x !== shape.end.x || shape.start.y !== shape.end.y;
    case "freehand":
      return shape.points.length > 0;
  }
}

function drawArrowHead(
  context: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D,
  start: MarkupPoint,
  end: MarkupPoint,
  width: number,
  height: number,
  shorterEdge: number,
): void {
  const startX = start.x * width;
  const startY = start.y * height;
  const endX = end.x * width;
  const endY = end.y * height;
  const deltaX = endX - startX;
  const deltaY = endY - startY;
  const length = Math.hypot(deltaX, deltaY);
  if (length === 0) return;

  const headLength = Math.min(shorterEdge * 0.06, length * 0.4);
  const headWidth = headLength * 0.5;
  const unitX = deltaX / length;
  const unitY = deltaY / length;
  const baseX = endX - unitX * headLength;
  const baseY = endY - unitY * headLength;

  context.beginPath();
  context.moveTo(endX, endY);
  context.lineTo(baseX - unitY * headWidth, baseY + unitX * headWidth);
  context.lineTo(baseX + unitY * headWidth, baseY - unitX * headWidth);
  context.closePath();
  context.fill();
}

/**
 * Draws normalized shapes at any canvas size. Stroke widths scale with the shorter edge so the
 * preview and exported image keep the same relative markup.
 */
export function renderMarkupShapes(
  context: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D,
  width: number,
  height: number,
  shapes: ReadonlyArray<MarkupShape>,
): void {
  if (
    shapes.length === 0 ||
    !Number.isFinite(width) ||
    !Number.isFinite(height) ||
    width <= 0 ||
    height <= 0
  ) {
    return;
  }

  const shorterEdge = Math.min(width, height);
  context.save();
  try {
    context.lineCap = "round";
    context.lineJoin = "round";
    for (const rawShape of shapes) {
      const shape = normalizeMarkupShape(rawShape);
      context.strokeStyle = shape.color;
      context.fillStyle = shape.color;
      context.lineWidth = shape.strokeWidth * shorterEdge;
      context.beginPath();

      switch (shape.type) {
        case "rect": {
          const bounds = getMarkupRectBounds(shape);
          context.rect(
            bounds.x * width,
            bounds.y * height,
            bounds.width * width,
            bounds.height * height,
          );
          context.stroke();
          break;
        }
        case "arrow": {
          const start = normalizeMarkupPoint(shape.start);
          const end = normalizeMarkupPoint(shape.end);
          context.moveTo(start.x * width, start.y * height);
          context.lineTo(end.x * width, end.y * height);
          context.stroke();
          drawArrowHead(context, start, end, width, height, shorterEdge);
          break;
        }
        case "freehand": {
          const points = shape.points;
          const first = points[0];
          if (!first) break;
          if (points.length === 1) {
            context.arc(first.x * width, first.y * height, context.lineWidth / 2, 0, Math.PI * 2);
            context.fill();
            break;
          }
          context.moveTo(first.x * width, first.y * height);
          for (const point of points.slice(1)) {
            context.lineTo(point.x * width, point.y * height);
          }
          context.stroke();
          break;
        }
      }
    }
  } finally {
    context.restore();
  }
}
