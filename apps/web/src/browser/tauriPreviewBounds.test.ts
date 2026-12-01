import { describe, expect, it } from "vite-plus/test";

import { computeNativePreviewBounds, tauriPreviewBoundsEqual } from "./tauriPreviewBounds";

describe("computeNativePreviewBounds", () => {
  it("clips the slot rect to both the panel clip rect and viewport, and applies window zoom", () => {
    const result = computeNativePreviewBounds(
      { x: 520.4, y: 79.6, width: 600, height: 800 },
      { x: 500, y: 60, width: 500, height: 700 },
      { width: 1280, height: 800 },
      1,
    );
    expect(result).toEqual({ x: 520, y: 80, width: 480, height: 680 });

    const zoomed = computeNativePreviewBounds(
      { x: 100, y: 50, width: 400, height: 300 },
      null,
      { width: 1280, height: 800 },
      1.25,
    );
    expect(zoomed).toEqual({ x: 125, y: 63, width: 500, height: 375 });
  });

  it("returns null when clipped outside the viewport or collapsed to <= 1px", () => {
    expect(
      computeNativePreviewBounds(
        { x: 1300, y: 50, width: 300, height: 400 },
        null,
        { width: 1280, height: 800 },
      ),
    ).toBeNull();

    expect(
      computeNativePreviewBounds(
        { x: 500, y: 50, width: 1, height: 400 },
        null,
        { width: 1280, height: 800 },
      ),
    ).toBeNull();
  });

  it("compares bounds by value", () => {
    expect(
      tauriPreviewBoundsEqual(
        { x: 10, y: 20, width: 300, height: 400 },
        { x: 10, y: 20, width: 300, height: 400 },
      ),
    ).toBe(true);
    expect(
      tauriPreviewBoundsEqual(
        { x: 10, y: 20, width: 300, height: 400 },
        { x: 11, y: 20, width: 300, height: 400 },
      ),
    ).toBe(false);
  });
});
