import { describe, expect, it } from "vite-plus/test";
import type { QuitConfirmationMode, QuitShortcutHintEvent } from "@t3tools/contracts";
import { createQuitShortcutController, QUIT_CONFIRM_WINDOW_MS } from "./quitShortcut";

function setup(mode: QuitConfirmationMode) {
  let time = 0;
  let pending: (() => void) | null = null;
  const hints: QuitShortcutHintEvent[] = [];
  let quits = 0;
  const controller = createQuitShortcutController({
    readMode: () => mode,
    quit: () => {
      quits += 1;
    },
    emitHint: (hint) => hints.push(hint),
    now: () => time,
    setTimer: (callback) => {
      pending = callback;
      return 1;
    },
    clearTimer: () => {
      pending = null;
    },
  });
  return {
    controller,
    hints,
    quits: () => quits,
    advance: (ms: number) => {
      time += ms;
    },
    fireTimer: () => {
      const callback = pending;
      pending = null;
      callback?.();
    },
  };
}

describe("createQuitShortcutController", () => {
  it("quits at once in direct mode", () => {
    const t = setup("direct");
    t.controller.press();
    expect(t.quits()).toBe(1);
    expect(t.hints).toEqual([]);
  });

  it("shows the hold hint and quits on the repeated press", () => {
    const t = setup("hold");
    t.controller.press();
    expect(t.quits()).toBe(0);
    expect(t.hints).toEqual([{ state: "down", mode: "hold" }]);
    t.advance(400);
    t.controller.press();
    expect(t.quits()).toBe(1);
    expect(t.hints.at(-1)).toEqual({ state: "up" });
  });

  it("forgets a press once the window passes", () => {
    const t = setup("double-click");
    t.controller.press();
    t.advance(QUIT_CONFIRM_WINDOW_MS + 1);
    t.fireTimer();
    expect(t.hints).toEqual([{ state: "down", mode: "double-click" }, { state: "up" }]);
    t.controller.press();
    expect(t.quits()).toBe(0);
    t.advance(200);
    t.controller.press();
    expect(t.quits()).toBe(1);
  });
});
