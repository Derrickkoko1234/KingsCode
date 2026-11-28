/**
 * In-memory bootstrap holder for the KingsCode embedded daemon.
 * Never persists the per-launch token to `localStorage` or URL query parameters.
 */
import type { DaemonBootstrap } from "@kingscode/protocol";

let activeBootstrap: DaemonBootstrap | null = null;

/** Stores the in-memory `DaemonBootstrap` resolved from Tauri IPC or test harness. */
export function setKingsCodeDaemonBootstrap(bootstrap: DaemonBootstrap | null): void {
  activeBootstrap = bootstrap;
}

/** Returns the active in-memory `DaemonBootstrap`, or `null` when running without the daemon. */
export function getKingsCodeDaemonBootstrap(): DaemonBootstrap | null {
  return activeBootstrap;
}

/** True once the KingsCode daemon bootstrap has been loaded in memory. */
export function isKingsCodeDaemonActive(): boolean {
  return activeBootstrap !== null;
}

/**
 * Loads daemon bootstrap from `VITE_KINGSCODE_TEST_BOOTSTRAP_URL` or a loopback-only
 * `window.__KINGSCODE_TEST_BOOTSTRAP_URL__` override configured for Playwright E2E tests
 * against a daemon compiled with `test-bootstrap`.
 */
export async function loadTestBootstrapIfConfigured(): Promise<DaemonBootstrap | null> {
  let testBootstrapUrl = import.meta.env.VITE_KINGSCODE_TEST_BOOTSTRAP_URL?.trim();
  if (
    !testBootstrapUrl &&
    typeof window !== "undefined" &&
    (window.location.hostname === "127.0.0.1" || window.location.hostname === "localhost")
  ) {
    const winOverride = (
      window as { readonly __KINGSCODE_TEST_BOOTSTRAP_URL__?: unknown }
    ).__KINGSCODE_TEST_BOOTSTRAP_URL__;
    if (typeof winOverride === "string" && winOverride.trim().length > 0) {
      testBootstrapUrl = winOverride.trim();
    }
  }
  if (!testBootstrapUrl) {
    return null;
  }

  const response = await fetch(testBootstrapUrl);
  if (!response.ok) {
    throw new Error(`Failed to fetch test daemon bootstrap (${response.status})`);
  }
  const bootstrap = (await response.json()) as DaemonBootstrap;
  setKingsCodeDaemonBootstrap(bootstrap);
  return bootstrap;
}
