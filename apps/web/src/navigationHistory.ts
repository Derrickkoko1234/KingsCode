import { useSyncExternalStore } from "react";
import type { AnyRouter } from "@tanstack/react-router";

export type HistoryDirection = "back" | "forward";

// The Navigation API is missing from older WebKit (Tauri on macOS before Safari 26.2).
// Without it, the router's own history index stands in for `canGoBack`/`canGoForward`.
function readNavigationApi(): Navigation | undefined {
  return typeof window === "undefined" ? undefined : window.navigation;
}

let currentIndex = 0;
// Furthest entry reachable with Forward. A push drops every entry after it.
let lastIndex = 0;
const listeners = new Set<() => void>();

/** Tracks the router's history position for runtimes without the Navigation API. */
export function startNavigationHistoryTracking(router: AnyRouter): () => void {
  if (readNavigationApi() !== undefined) return () => {};
  currentIndex = router.history.location.state.__TSR_index ?? 0;
  lastIndex = currentIndex;
  return router.history.subscribe(({ location, action }) => {
    currentIndex = location.state.__TSR_index ?? currentIndex;
    lastIndex = action.type === "PUSH" ? currentIndex : Math.max(lastIndex, currentIndex);
    for (const listener of listeners) listener();
  });
}

function subscribeToNavigationHistory(onChange: () => void): () => void {
  const navigation = readNavigationApi();
  if (navigation === undefined) {
    listeners.add(onChange);
    return () => listeners.delete(onChange);
  }
  navigation.addEventListener("currententrychange", onChange);
  return () => navigation.removeEventListener("currententrychange", onChange);
}

export function canNavigateHistory(direction: HistoryDirection): boolean {
  const navigation = readNavigationApi();
  if (navigation === undefined) {
    return direction === "back" ? currentIndex > 0 : currentIndex < lastIndex;
  }
  return direction === "back" ? navigation.canGoBack : navigation.canGoForward;
}

export function navigateHistory(direction: HistoryDirection) {
  if (direction === "back") window.history.back();
  else window.history.forward();
}

/** Desktop only: Chromium has the Navigation API; WebKit may fall back to the router index. */
export function useCanNavigateHistory(direction: HistoryDirection): boolean {
  return useSyncExternalStore(subscribeToNavigationHistory, () => canNavigateHistory(direction));
}
