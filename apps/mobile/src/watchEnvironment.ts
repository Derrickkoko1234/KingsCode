// Runs one foreground connection per saved machine and owns its route retries.
import type { NotificationListResult } from "@kingscode/protocol";
import type { OrchestrationV2ShellSnapshot } from "@t3tools/contracts";
import * as Network from "expo-network";
import { AppState } from "react-native";

import { connectDaemonRoute } from "./daemon.ts";
import { readCredential } from "./environmentStorage.ts";
import { subscribeAppActive, subscribeNetwork } from "./mobileKingsCodePlatform.ts";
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
import type { ThreadSession } from "./watchThread.ts";

export interface ConnectionSnapshot {
  readonly status: ConnectionStatus;
  readonly shell?: OrchestrationV2ShellSnapshot;
  readonly threadSession?: ThreadSession;
  readonly notifications?: NotificationListResult;
  readonly notificationStatus?: "loading" | "ready" | "error";
  readonly diagnostics: readonly RouteDiagnostic[];
}

/** Watches app and network state and closes the current socket as soon as the session pauses. */
export function watchEnvironment(
  environment: SavedEnvironment,
  publish: (snapshot: ConnectionSnapshot, shellChanged: boolean) => void,
) {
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
  // Hold the last good shell while the connection retries or the phone is offline.
  let shell: OrchestrationV2ShellSnapshot | undefined;
  let threadSession: ThreadSession | undefined;

  let notifications: NotificationListResult | undefined;
  let notificationStatus: ConnectionSnapshot["notificationStatus"];

  function publishSnapshot(status: ConnectionStatus, shellChanged = false) {
    publish(
      {
        status,
        shell,
        threadSession: status === "connected" ? threadSession : undefined,
        notifications,
        notificationStatus: status === "connected" ? notificationStatus : undefined,
        diagnostics: [...diagnostics.values()],
      },
      shellChanged,
    );
  }

  function scheduleRetry(
    hasRetryableFailure: boolean,
    isAuthRejected: boolean,
    nextRoutes = environment.routes,
  ) {
    const delayMs = getRetryDelayMs(failedCycles, hasRetryableFailure);
    if (delayMs === null) {
      publishSnapshot(isAuthRejected ? "auth rejected" : "offline");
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
    let latestShell: OrchestrationV2ShellSnapshot | undefined;
    let isConnected = false;
    let hasDisconnected = false;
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
          connectDaemonRoute(
            url,
            environment,
            token,
            cycle.signal,
            (snapshot) => {
              if (cycle.signal.aborted) return;
              latestShell = snapshot;
              if (isConnected) {
                shell = snapshot;
                publishSnapshot("connected", true);
              }
            },
            (error) => {
              if (cycle.signal.aborted) return;
              hasDisconnected = true;
              isConnected = false;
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
            },
          ),
        (diagnostic) => {
          if (hasDisconnected) return;
          diagnostics.set(diagnostic.route, diagnostic);
          if (diagnostic.result !== "connected") failures.push(diagnostic);
          publishSnapshot("connecting");
        },
        cycle.signal,
      );
      if (cycle.signal.aborted || hasDisconnected) return;
      if (result) {
        failedCycles = 0;
        isConnected = true;
        shell = latestShell ?? result.shell;
        threadSession = result.threadSession;
        notificationStatus = "loading";
        publishSnapshot("connected", true);
        // Keep the unread badge live across tabs, with a fresh snapshot on each new socket.
        threadSession.notifications.subscribe(
          (snapshot) => {
            if (cycle.signal.aborted || !isConnected) return;
            notifications = snapshot;
            notificationStatus = "ready";
            publishSnapshot("connected");
          },
          () => {
            if (cycle.signal.aborted || !isConnected) return;
            notificationStatus = "error";
            publishSnapshot("connected");
          },
        );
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

  async function restart() {
    if (isStopped) return;
    stopCycle();
    failedCycles = 0;
    const availability = getConnectionAvailability(isActive, isNetworkConnected);
    if (availability === "ready") await connect();
    else publishSnapshot(availability);
  }

  const unsubscribeApp = subscribeAppActive((active) => {
    isActive = active;
    void restart();
  });
  const unsubscribeNetwork = subscribeNetwork((isConnected) => {
    hasNetworkEvent = true;
    isNetworkConnected = isConnected;
    void restart();
  });
  void Network.getNetworkStateAsync()
    .then((state) => {
      if (isStopped || hasNetworkEvent) return;
      isNetworkConnected = state.isConnected;
      if (isNetworkConnected === false && isActive) void restart();
    })
    .catch(() => {});
  void restart();

  return {
    refresh: restart,
    stop() {
      isStopped = true;
      unsubscribeApp();
      unsubscribeNetwork();
      stopCycle();
    },
  };
}
