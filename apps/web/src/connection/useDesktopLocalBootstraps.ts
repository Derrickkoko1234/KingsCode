import { useAtomValue } from "@effect/atom-react";
import type { DesktopEnvironmentBootstrap } from "@t3tools/contracts";
import { Atom } from "effect/reactivity";

import { readDesktopSecondaryBootstraps } from "./desktopLocal";

/**
 * Fallback poll interval when the window stays focused with no bridge push event.
 * Focus, visibility, and online events trigger immediate refreshes in between.
 */
export const DESKTOP_LOCAL_BOOTSTRAP_FALLBACK_POLL_MS = 30_000;

export interface DesktopLocalBootstrapsAtomOptions {
  readonly readBootstraps?: () => ReadonlyArray<DesktopEnvironmentBootstrap>;
  readonly windowTarget?: Pick<Window, "addEventListener" | "removeEventListener"> | undefined;
  readonly documentTarget?:
    | (Pick<Document, "addEventListener" | "removeEventListener"> & {
        readonly visibilityState?: DocumentVisibilityState;
      })
    | undefined;
  readonly fallbackPollMs?: number;
}

/**
 * Builds the atom tracking secondary desktop-local environment bootstraps.
 *
 * `window.desktopBridge` exposes no change event for `getLocalEnvironmentBootstraps`, so this
 * refreshes immediately on window focus, online, and tab visibility transitions, with a slow
 * visible-only fallback interval (`>= 30s`) instead of frequent polling. Failed reads retain the
 * last successful snapshot, and unchanged snapshots return the same array reference.
 */
export function createDesktopLocalBootstrapsAtom(
  options: DesktopLocalBootstrapsAtomOptions = {},
): Atom.Atom<ReadonlyArray<DesktopEnvironmentBootstrap>> {
  const readBootstraps = options.readBootstraps ?? readDesktopSecondaryBootstraps;
  const fallbackPollMs = options.fallbackPollMs ?? DESKTOP_LOCAL_BOOTSTRAP_FALLBACK_POLL_MS;

  return Atom.make((get) => {
    const windowTarget =
      "windowTarget" in options
        ? options.windowTarget
        : typeof window !== "undefined"
          ? window
          : undefined;
    const documentTarget =
      "documentTarget" in options
        ? options.documentTarget
        : typeof document !== "undefined"
          ? document
          : undefined;

    const refresh = () => {
      get.setSelf(readBootstraps());
    };
    const handleVisibilityChange = () => {
      if (documentTarget?.visibilityState !== "hidden") {
        refresh();
      }
    };
    const handleFallbackTick = () => {
      if (documentTarget?.visibilityState === "hidden") {
        return;
      }
      refresh();
    };

    windowTarget?.addEventListener("focus", refresh);
    windowTarget?.addEventListener("online", refresh);
    documentTarget?.addEventListener("visibilitychange", handleVisibilityChange);
    const interval = setInterval(handleFallbackTick, fallbackPollMs);

    get.addFinalizer(() => {
      clearInterval(interval);
      windowTarget?.removeEventListener("focus", refresh);
      windowTarget?.removeEventListener("online", refresh);
      documentTarget?.removeEventListener("visibilitychange", handleVisibilityChange);
    });

    return readBootstraps();
  }).pipe(Atom.withLabel("desktop-local-bootstraps"));
}

const desktopLocalBootstrapsAtom = createDesktopLocalBootstrapsAtom();

/** Subscribes to secondary desktop-local environment bootstraps. */
export function useDesktopLocalBootstraps(): ReadonlyArray<DesktopEnvironmentBootstrap> {
  return useAtomValue(desktopLocalBootstrapsAtom);
}
