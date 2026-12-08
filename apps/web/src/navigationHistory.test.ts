import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRouter } from "@tanstack/react-router";

type Listener = (args: {
  location: { state: { __TSR_index: number } };
  action: { type: "PUSH" | "REPLACE" | "BACK" | "FORWARD" };
}) => void;

function fakeRouter(initialIndex: number) {
  let listener: Listener | null = null;
  const router = {
    history: {
      location: { state: { __TSR_index: initialIndex } },
      subscribe: (cb: Listener) => {
        listener = cb;
        return () => {
          listener = null;
        };
      },
    },
  } as unknown as AnyRouter;
  const emit = (type: "PUSH" | "REPLACE" | "BACK" | "FORWARD", index: number) =>
    listener?.({ location: { state: { __TSR_index: index } }, action: { type } });
  return { router, emit };
}

describe("navigationHistory without the Navigation API", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.resetModules();
  });

  it("derives back/forward availability from the router index", async () => {
    vi.stubGlobal("window", {});
    const { canNavigateHistory, startNavigationHistoryTracking } =
      await import("./navigationHistory");
    const { router, emit } = fakeRouter(0);
    startNavigationHistoryTracking(router);

    expect(canNavigateHistory("back")).toBe(false);
    expect(canNavigateHistory("forward")).toBe(false);

    emit("PUSH", 1);
    emit("PUSH", 2);
    expect(canNavigateHistory("back")).toBe(true);
    expect(canNavigateHistory("forward")).toBe(false);

    emit("BACK", 1);
    expect(canNavigateHistory("forward")).toBe(true);

    emit("REPLACE", 1);
    expect(canNavigateHistory("forward")).toBe(true);

    // A push from the middle of history drops the forward entries.
    emit("PUSH", 2);
    expect(canNavigateHistory("forward")).toBe(false);

    emit("BACK", 1);
    emit("BACK", 0);
    expect(canNavigateHistory("back")).toBe(false);
    expect(canNavigateHistory("forward")).toBe(true);
  });
});
