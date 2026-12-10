// Runs one foreground connection per saved machine and owns its route retries.
import * as Network from "expo-network";
import { AppState } from "react-native";

import { connectDaemonRoute } from "./daemon.ts";
import { readCredential } from "./environmentStorage.ts";
import {
  getConnectionAvailability,
  getRetryDelayMs,
  getRoutesAfterDisconnect,
  type ConnectionStatus,
} from "./reconnect.ts";
import {
  classifyRouteError,
  requireAllowedRoute,
  tryRoutes,
  type RouteDiagnostic,
} from "./routes.ts";
import type { SavedEnvironment } from "./savedEnvironments.ts";

export interface ConnectionSnapshot {
  readonly status: ConnectionStatus;
  readonly projectCount?: number;
  readonly diagnostics: readonly RouteDiagnostic[];
}

/** Watches app and network state and closes the current socket as soon as the session pauses. */
export function watchEnvironment(
  environment: SavedEnvironment,
  publish: (snapshot: ConnectionSnapshot) => void,
): () => void {
  const diagnostics = new Map<string, RouteDiagnostic>();
  for (const route of environment.routes) {
    try {
      requireAllowedRoute(route);
      diagnostics.set(route, { route, result: "pending" });
    } catch (error) {
      diagnostics.set(route, classifyRouteError(route, error));
    }
  }

  let isActive = AppState.currentState === "active";
  let isNetworkConnected: boolean | undefined;
  let hasNetworkEvent = false;
  let isStopped = false;
  let failedCycles = 0;
  let activeCycle: AbortController | undefined;
  let retryTimer: ReturnType<typeof setTimeout> | undefined;

  function publishSnapshot(status: ConnectionStatus, projectCount?: number) {
    publish({ status, projectCount, diagnostics: [...diagnostics.values()] });
  }

  function scheduleRetry(
    hasRetryableFailure: boolean,
    isAuthRejected: boolean,
    nextRoutes = environment.routes,
  ) {
    const delayMs = getRetryDelayMs(failedCycles, hasRetryableFailure);
    if (delayMs === null) {
      publishSnapshot(isAuthRejected ? "auth rejected" : "waiting");
      return;
    }
    failedCycles += 1;
    publishSnapshot("waiting");
    retryTimer = setTimeout(() => void connect(nextRoutes), delayMs);
  }

  async function connect(routes = environment.routes) {
    if (isStopped || getConnectionAvailability(isActive, isNetworkConnected) !== "ready") return;
    const cycle = new AbortController();
    activeCycle = cycle;
    publishSnapshot("connecting");
    const failures: RouteDiagnostic[] = [];
    try {
      const token = await readCredential(environment.id);
      if (cycle.signal.aborted) return;
      if (!token) {
        for (const [route, diagnostic] of diagnostics) {
          if (diagnostic.result === "refused plain HTTP") continue;
          diagnostics.set(route, {
            route,
            result: "auth rejected",
            lastError: "The saved credential is missing. Pair this machine again.",
          });
        }
        scheduleRetry(false, true);
        return;
      }
      const result = await tryRoutes(
        routes,
        (url) =>
          connectDaemonRoute(url, environment.id, token, cycle.signal, (error) => {
            if (cycle.signal.aborted) return;
            const diagnostic = classifyRouteError(
              url.origin,
              error,
              diagnostics.get(url.origin)?.latencyMs,
            );
            diagnostics.set(url.origin, diagnostic);
            // A disconnect should check the other routes even if this one rejected the token.
            scheduleRetry(
              true,
              diagnostic.result === "auth rejected",
              getRoutesAfterDisconnect(environment.routes, url.origin),
            );
          }),
        (diagnostic) => {
          diagnostics.set(diagnostic.route, diagnostic);
          if (diagnostic.result !== "connected") failures.push(diagnostic);
          publishSnapshot("connecting");
        },
        cycle.signal,
      );
      if (cycle.signal.aborted) return;
      if (result) {
        failedCycles = 0;
        publishSnapshot("connected", result.projectCount);
      } else {
        scheduleRetry(
          failures.some(({ result }) => result === "unreachable" || result === "timeout"),
          failures.some(({ result }) => result === "auth rejected"),
        );
      }
    } catch {
      if (cycle.signal.aborted) return;
      for (const [route, diagnostic] of diagnostics) {
        if (diagnostic.result === "refused plain HTTP") continue;
        diagnostics.set(route, {
          route,
          result: "unreachable",
          lastError: "Could not read the saved credential.",
        });
      }
      scheduleRetry(true, false);
    }
  }

  function stopCycle() {
    clearTimeout(retryTimer);
    activeCycle?.abort();
  }

  function restart() {
    if (isStopped) return;
    stopCycle();
    failedCycles = 0;
    const availability = getConnectionAvailability(isActive, isNetworkConnected);
    if (availability === "ready") void connect();
    else publishSnapshot(availability);
  }

  const appSubscription = AppState.addEventListener("change", (state) => {
    const nextActive = state === "active";
    if (isActive === nextActive) return;
    isActive = nextActive;
    restart();
  });
  const networkSubscription = Network.addNetworkStateListener((state) => {
    hasNetworkEvent = true;
    isNetworkConnected = state.isConnected;
    restart();
  });
  void Network.getNetworkStateAsync()
    .then((state) => {
      if (isStopped || hasNetworkEvent) return;
      isNetworkConnected = state.isConnected;
      if (isNetworkConnected === false && isActive) restart();
    })
    .catch(() => {});
  restart();

  return () => {
    isStopped = true;
    appSubscription.remove();
    networkSubscription.remove();
    stopCycle();
  };
}
