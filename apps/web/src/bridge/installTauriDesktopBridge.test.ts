import { describe, expect, it, vi } from "vitest";

import {
  installWindowCloseShortcutGuard,
  isWindowCloseShortcut,
} from "./installTauriDesktopBridge";

describe("installWindowCloseShortcutGuard", () => {
  it("prevents default on Cmd+W and Ctrl+W without blocking other shortcuts", () => {
    const listeners = new Map<string, Set<(event: KeyboardEvent) => void>>();
    const mockWindow = {
      addEventListener: (type: string, fn: EventListenerOrEventListenerObject) => {
        const set = listeners.get(type) ?? new Set();
        set.add(fn as (event: KeyboardEvent) => void);
        listeners.set(type, set);
      },
      removeEventListener: (type: string, fn: EventListenerOrEventListenerObject) => {
        listeners.get(type)?.delete(fn as (event: KeyboardEvent) => void);
      },
    };

    const dispose = installWindowCloseShortcutGuard(mockWindow);
    const dispatchKey = (init: Partial<KeyboardEvent>) => {
      const preventDefault = vi.fn();
      const event = {
        metaKey: false,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        key: "",
        preventDefault,
        ...init,
      } as unknown as KeyboardEvent;
      for (const fn of listeners.get("keydown") ?? []) {
        fn(event);
      }
      return preventDefault;
    };

    expect(
      isWindowCloseShortcut({
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        key: "w",
      }),
    ).toBe(true);
    expect(dispatchKey({ metaKey: true, key: "w" })).toHaveBeenCalledTimes(1);
    expect(dispatchKey({ ctrlKey: true, key: "W" })).toHaveBeenCalledTimes(1);
    expect(dispatchKey({ metaKey: true, shiftKey: true, key: "w" })).not.toHaveBeenCalled();
    expect(dispatchKey({ metaKey: true, altKey: true, key: "w" })).not.toHaveBeenCalled();
    expect(dispatchKey({ metaKey: true, key: "k" })).not.toHaveBeenCalled();
    expect(dispatchKey({ key: "w" })).not.toHaveBeenCalled();

    dispose();
    expect(dispatchKey({ metaKey: true, key: "w" })).not.toHaveBeenCalled();
  });
});
