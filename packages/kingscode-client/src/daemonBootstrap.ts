/**
 * In-memory bootstrap holder for the KingsCode embedded daemon.
 * Keeps the per-launch token in memory.
 */
import type { DaemonBootstrap } from "@kingscode/protocol";
import type { EnvironmentId } from "@t3tools/contracts";

export interface KingsCodeLocalEnvironmentIdentity {
  readonly environmentId: EnvironmentId;
  readonly label: string;
}

/**
 * Daemon-served browser target supplied by the host app for session cookie and ticket auth.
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

/** Stores the caller's in-memory `DaemonBootstrap`. */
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

/** Records or clears the daemon-served browser target supplied by the host app. */
export function setKingsCodeBrowserDaemonMode(mode: KingsCodeBrowserDaemonMode | null): void {
  browserDaemonMode = mode;
}

/** Returns the active daemon-served browser target, or `null` in desktop/test/non-daemon modes. */
export function getKingsCodeBrowserDaemonMode(): KingsCodeBrowserDaemonMode | null {
  return activeBootstrap === null ? browserDaemonMode : null;
}

/** True when a daemon-served browser target is active. */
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
 * Fetches and stores the test daemon bootstrap when the caller supplies a URL.
 * Returns `null` when no URL is configured and throws if the fetch fails.
 */
export async function loadTestBootstrapIfConfigured(
  testBootstrapUrl: string | undefined,
): Promise<DaemonBootstrap | null> {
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
