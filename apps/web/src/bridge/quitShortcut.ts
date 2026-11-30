import type { QuitConfirmationMode, QuitShortcutHintEvent } from "@t3tools/contracts";

/** A second Quit press within this window quits (holding the shortcut repeats the press). */
export const QUIT_CONFIRM_WINDOW_MS = 1_500;

export interface QuitShortcutControllerOptions {
  readonly readMode: () => QuitConfirmationMode;
  readonly quit: () => void;
  readonly emitHint: (hint: QuitShortcutHintEvent) => void;
  readonly now?: () => number;
  readonly setTimer?: (callback: () => void, ms: number) => unknown;
  readonly clearTimer?: (handle: unknown) => void;
}

/**
 * Applies Settings → General → Quit shortcut behavior to Quit presses. `direct` quits at once;
 * `hold` and `double-click` show a hint on the first press and quit on another press inside
 * `QUIT_CONFIRM_WINDOW_MS`. Holding the shortcut auto-repeats the press, so a hold quits too.
 */
export function createQuitShortcutController(options: QuitShortcutControllerOptions) {
  const now = options.now ?? Date.now;
  const setTimer =
    options.setTimer ?? ((callback: () => void, ms: number) => setTimeout(callback, ms));
  const clearTimer =
    options.clearTimer ??
    ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>));
  let firstPressAt: number | null = null;
  let timer: unknown = null;

  const reset = () => {
    if (timer !== null) clearTimer(timer);
    timer = null;
    firstPressAt = null;
  };

  return {
    press(): void {
      const mode = options.readMode();
      if (mode === "direct") {
        reset();
        options.quit();
        return;
      }
      const at = now();
      if (firstPressAt !== null && at - firstPressAt <= QUIT_CONFIRM_WINDOW_MS) {
        reset();
        options.emitHint({ state: "up" });
        options.quit();
        return;
      }
      reset();
      firstPressAt = at;
      options.emitHint({ state: "down", mode });
      timer = setTimer(() => {
        timer = null;
        firstPressAt = null;
        options.emitHint({ state: "up" });
      }, QUIT_CONFIRM_WINDOW_MS);
    },
  };
}

/** Ctrl+Q, the quit shortcut where the app has no native menu (Windows, Linux). */
export function isNonMacQuitShortcut(event: KeyboardEvent): boolean {
  return (
    event.ctrlKey &&
    !event.metaKey &&
    !event.altKey &&
    !event.shiftKey &&
    event.key.toLowerCase() === "q"
  );
}
