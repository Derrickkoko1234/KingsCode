/**
 * In-memory bootstrap holder for the KingsCode embedded daemon.
 * Never persists the per-launch token to `localStorage` or URL query parameters.
 */
import type { DaemonBootstrap } from "@kingscode/protocol";
import type { EnvironmentId } from "@t3tools/contracts";

export interface KingsCodeLocalEnvironmentIdentity {
  readonly environmentId: EnvironmentId;
  readonly label: string;
}

/**
 * Primary daemon target when `apps/web` is served directly by a KingsCode daemon in a regular
 * browser (no Tauri runtime, no test bootstrap). Authenticates via same-origin session cookie
 * and single-use WebSocket tickets instead of an in-memory launch token.
 */
export interface KingsCodeBrowserDaemonMode {
  readonly httpUrl: string;
  readonly wsUrl: string;
  readonly environmentId: EnvironmentId;
  readonly label: string;
}

let activeBootstrap: DaemonBootstrap | null = null;
let localEnvironmentIdentity: KingsCodeLocalEnvironmentIdentity | null = null;
let browserDaemonMode: KingsCodeBrowserDaemonMode | null = null;

/** Stores the in-memory `DaemonBootstrap` resolved from Tauri IPC or test harness. */
export function setKingsCodeDaemonBootstrap(bootstrap: DaemonBootstrap | null): void {
  if (bootstrap === null || bootstrap.httpUrl !== activeBootstrap?.httpUrl) {
    localEnvironmentIdentity = null;
  }
  if (bootstrap !== null) {
    browserDaemonMode = null;
  }
  activeBootstrap = bootstrap;
}

/** Returns the active in-memory `DaemonBootstrap`, or `null` when running without a launch-token daemon. */
export function getKingsCodeDaemonBootstrap(): DaemonBootstrap | null {
  return activeBootstrap;
}

/** Records or clears daemon-served browser mode discovered from `window.location.origin`. */
export function setKingsCodeBrowserDaemonMode(mode: KingsCodeBrowserDaemonMode | null): void {
  browserDaemonMode = mode;
}

/** Returns the active daemon-served browser target, or `null` in desktop/test/non-daemon modes. */
export function getKingsCodeBrowserDaemonMode(): KingsCodeBrowserDaemonMode | null {
  return activeBootstrap === null ? browserDaemonMode : null;
}

/** True when `apps/web` is running in a normal browser served directly by a KingsCode daemon. */
export function isKingsCodeBrowserMode(): boolean {
  return activeBootstrap === null && browserDaemonMode !== null;
}

/** Records the persisted identity discovered from the local daemon's environment descriptor. */
export function setKingsCodeLocalEnvironmentIdentity(
  identity: KingsCodeLocalEnvironmentIdentity | null,
): void {
  localEnvironmentIdentity = identity;
}

/** Returns the local daemon's resolved `EnvironmentId`, or `null` before discovery completes. */
export function getKingsCodeLocalEnvironmentId(): EnvironmentId | null {
  return localEnvironmentIdentity?.environmentId ?? null;
}

/** Returns the local daemon's resolved label, or `null` before discovery completes. */
export function getKingsCodeLocalEnvironmentLabel(): string | null {
  return localEnvironmentIdentity?.label ?? null;
}

/** True once a KingsCode daemon (desktop, test-bootstrap, or daemon-served browser) is active. */
export function isKingsCodeDaemonActive(): boolean {
  return activeBootstrap !== null || browserDaemonMode !== null;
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
    const winOverride = (window as { readonly __KINGSCODE_TEST_BOOTSTRAP_URL__?: unknown })
      .__KINGSCODE_TEST_BOOTSTRAP_URL__;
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
