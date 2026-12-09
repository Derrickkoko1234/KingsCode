const INITIAL_RETRY_MS = 1_000;
const MAX_RETRY_MS = 30_000;

export type ConnectionStatus =
  | "connecting"
  | "connected"
  | "waiting"
  | "offline"
  | "paused"
  | "auth rejected";

/** Connections can run only in the foreground and with a network. Unknown reachability is usable. */
export function getConnectionAvailability(isActive: boolean, isConnected: boolean | undefined) {
  if (!isActive) return "paused";
  if (isConnected === false) return "offline";
  return "ready";
}

/** Retries transient failures with a capped exponential delay. An exhausted auth cycle requires repair. */
export function getRetryDelayMs(failedCycles: number, hasRetryableFailure: boolean): number | null {
  if (!hasRetryableFailure) return null;
  return Math.min(INITIAL_RETRY_MS * 2 ** failedCycles, MAX_RETRY_MS);
}

/** Gives other routes a chance after a live socket fails. Fresh cycles use the saved order. */
export function getRoutesAfterDisconnect(routes: readonly string[], failedRoute: string) {
  return [...routes.filter((route) => route !== failedRoute), failedRoute];
}
