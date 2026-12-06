import type { DesktopEnvironmentBootstrap } from "@t3tools/contracts";
import { AtomRegistry } from "effect/reactivity";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  DESKTOP_LOCAL_BOOTSTRAP_FALLBACK_POLL_MS,
  createDesktopLocalBootstrapsAtom,
} from "./useDesktopLocalBootstraps";

function createFakeEventTarget() {
  const listeners = new Map<string, Set<EventListenerOrEventListenerObject>>();
  return {
    addEventListener(type: string, listener: EventListenerOrEventListenerObject) {
      let set = listeners.get(type);
      if (!set) {
        set = new Set();
        listeners.set(type, set);
      }
      set.add(listener);
    },
    removeEventListener(type: string, listener: EventListenerOrEventListenerObject) {
      listeners.get(type)?.delete(listener);
    },
    dispatch(type: string) {
      for (const listener of listeners.get(type) ?? []) {
        if (typeof listener === "function") {
          listener(new Event(type));
        } else {
          listener.handleEvent(new Event(type));
        }
      }
    },
    listenerCount(type: string) {
      return listeners.get(type)?.size ?? 0;
    },
  };
}

const SAMPLE_BOOTSTRAP: DesktopEnvironmentBootstrap = {
  id: "wsl:ubuntu",
  label: "WSL Ubuntu",
  httpBaseUrl: "http://127.0.0.1:44444",
  wsBaseUrl: "ws://127.0.0.1:44444/ws",
};

describe("createDesktopLocalBootstrapsAtom", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("refreshes immediately on focus, online, and visible visibilitychange, uses >=30s visible-only fallback, and cleans up", () => {
    vi.useFakeTimers();
    expect(DESKTOP_LOCAL_BOOTSTRAP_FALLBACK_POLL_MS).toBeGreaterThanOrEqual(30_000);

    const fakeWindow = createFakeEventTarget();
    const fakeDocument = Object.assign(createFakeEventTarget(), {
      visibilityState: "visible" as DocumentVisibilityState,
    });

    let current: ReadonlyArray<DesktopEnvironmentBootstrap> = [];
    let readCount = 0;
    const atom = createDesktopLocalBootstrapsAtom({
      readBootstraps: () => {
        readCount += 1;
        return current;
      },
      windowTarget: fakeWindow,
      documentTarget: fakeDocument,
    });

    const registry = AtomRegistry.make();
    const observed: Array<ReadonlyArray<DesktopEnvironmentBootstrap>> = [];
    const unsubscribe = registry.subscribe(atom, (value) => observed.push(value), {
      immediate: true,
    });

    expect(readCount).toBe(1);
    expect(observed).toEqual([[]]);

    // Advancing 10s must not trigger the old 2s interval.
    vi.advanceTimersByTime(10_000);
    expect(readCount).toBe(1);

    // Focus event immediately picks up new bootstraps.
    current = [SAMPLE_BOOTSTRAP];
    fakeWindow.dispatch("focus");
    expect(readCount).toBe(2);
    expect(observed.at(-1)).toEqual([SAMPLE_BOOTSTRAP]);

    // Online event triggers refresh.
    fakeWindow.dispatch("online");
    expect(readCount).toBe(3);

    // Hidden document skips both visibilitychange refresh and 30s fallback ticks.
    fakeDocument.visibilityState = "hidden";
    fakeDocument.dispatch("visibilitychange");
    expect(readCount).toBe(3);
    vi.advanceTimersByTime(DESKTOP_LOCAL_BOOTSTRAP_FALLBACK_POLL_MS * 2);
    expect(readCount).toBe(3);

    // Becoming visible again triggers an immediate refresh.
    fakeDocument.visibilityState = "visible";
    fakeDocument.dispatch("visibilitychange");
    expect(readCount).toBe(4);

    // Visible fallback tick fires after DESKTOP_LOCAL_BOOTSTRAP_FALLBACK_POLL_MS.
    vi.advanceTimersByTime(DESKTOP_LOCAL_BOOTSTRAP_FALLBACK_POLL_MS);
    expect(readCount).toBe(5);

    // Disposing removes all event listeners and stops timers.
    unsubscribe();
    registry.dispose();
    expect(fakeWindow.listenerCount("focus")).toBe(0);
    expect(fakeWindow.listenerCount("online")).toBe(0);
    expect(fakeDocument.listenerCount("visibilitychange")).toBe(0);

    vi.advanceTimersByTime(DESKTOP_LOCAL_BOOTSTRAP_FALLBACK_POLL_MS * 2);
    expect(readCount).toBe(5);
  });
});
