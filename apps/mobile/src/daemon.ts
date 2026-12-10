// Uses the shared daemon descriptor, bearer exchange and first-frame WebSocket auth.
import { DaemonAuthError, KingsCodeDaemonClient } from "@kingscode/client/daemonClient";
import type { ProjectListResult } from "@kingscode/protocol";
import { bootstrapRemoteBearerSession } from "@t3tools/client-runtime/authorization";
import { fetchRemoteEnvironmentDescriptor } from "@t3tools/client-runtime/environment";
import { AuthStandardClientScopes } from "@t3tools/contracts";
import { FetchHttpClient } from "effect/http";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { isRunningInExpoGo } from "expo";
import { fetch } from "expo/fetch";
import { Platform } from "react-native";

import { resolveMobilePairingTarget, RouteUnavailableError, tryRoutes } from "./routes.ts";
import type { PairingInput, RouteDiagnostic } from "./routes.ts";

const HTTP_TIMEOUT_MS = 5_000;
const PROJECT_LIST_TIMEOUT_MS = 8_000;

const httpClient = FetchHttpClient.layer.pipe(
  Layer.provide(
    Layer.succeed(FetchHttpClient.Fetch, (input, init) =>
      fetch(input, { ...init, redirect: "error", credentials: "omit" }),
    ),
  ),
);

const ANDROID_BUILD_REQUIRED =
  "Pairing on Android requires a KingsCode development or release build.";

/** Exchanges a one-time code on the first usable route and returns the daemon identity and bearer. */
export async function pairWithDaemon(input: PairingInput) {
  const deviceType = Platform.OS;
  if (deviceType !== "ios" && deviceType !== "android") {
    throw new Error("Pairing is available on iOS and Android.");
  }
  if (deviceType === "android" && isRunningInExpoGo()) throw new Error(ANDROID_BUILD_REQUIRED);

  const { routes, credential } = resolveMobilePairingTarget(input);
  const diagnostics: RouteDiagnostic[] = [];
  const result = await tryRoutes(
    routes,
    async (url) => {
      // Discover the machine before spending the one-time code.
      const descriptor = await readDescriptor(url);
      const access = await Effect.runPromise(
        bootstrapRemoteBearerSession({
          httpBaseUrl: url.origin,
          credential,
          // Same grant as a remotely paired browser, so later phases don't need a re-pair.
          scopes: AuthStandardClientScopes,
          clientMetadata: { deviceType, surface: "mobile-app" },
          timeoutMs: HTTP_TIMEOUT_MS,
        }).pipe(Effect.provide(httpClient)),
      );
      return {
        environment: { id: descriptor.environmentId, label: descriptor.label, routes },
        credential: access.access_token,
      };
    },
    (diagnostic) => diagnostics.push(diagnostic),
  );
  if (!result) {
    throw new Error(diagnostics.map(({ route, lastError }) => `${route}: ${lastError}`).join("\n"));
  }
  return result;
}

function readDescriptor(url: URL, signal?: AbortSignal) {
  return Effect.runPromise(
    fetchRemoteEnvironmentDescriptor({
      httpBaseUrl: url.origin,
      timeoutMs: HTTP_TIMEOUT_MS,
    }).pipe(Effect.provide(httpClient)),
    { signal },
  );
}

/** Opens an authenticated socket and verifies it with the same project RPC as the web adapter. */
export async function connectDaemonRoute(
  url: URL,
  environmentId: string,
  token: string,
  signal: AbortSignal,
  onDisconnect: (error: Error) => void,
) {
  if (Platform.OS === "android" && isRunningInExpoGo()) {
    throw new RouteUnavailableError(ANDROID_BUILD_REQUIRED);
  }

  const descriptor = await readDescriptor(url, signal);
  if (descriptor.environmentId !== environmentId) {
    throw new RouteUnavailableError("This address belongs to a different KingsCode machine.");
  }
  if (signal.aborted) throw new Error("The connection attempt was cancelled.");

  const wsUrl = new URL("/ws", url);
  wsUrl.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  const client = new KingsCodeDaemonClient(() => ({
    httpUrl: url.origin,
    wsUrl: wsUrl.href,
    token,
  }));
  let isClosed = false;
  let wasAuthenticated = false;
  let hasProjectCount = false;
  let authError: DaemonAuthError | undefined;
  const disconnected = new RouteUnavailableError("The daemon socket disconnected.");
  const close = () => {
    if (isClosed) return;
    isClosed = true;
    signal.removeEventListener("abort", close);
    client.dispose();
  };
  signal.addEventListener("abort", close, { once: true });
  client.onAuthError((error) => {
    authError = error;
  });
  client.onConnectionStateChange((state) => {
    if (state === "connected") wasAuthenticated = true;
    if (state === "disconnected" && wasAuthenticated && !isClosed) {
      // The app owns failover and backoff across routes, so stop the client's same-route retry.
      close();
      if (hasProjectCount) onDisconnect(authError ?? disconnected);
    }
  });

  let timeout: ReturnType<typeof setTimeout> | undefined;
  try {
    const { projects } = await Promise.race([
      client.request<ProjectListResult>("project.list"),
      new Promise<never>((_, reject) => {
        timeout = setTimeout(
          () => reject(new Error("Timed out listing daemon projects.")),
          PROJECT_LIST_TIMEOUT_MS,
        );
      }),
    ]);
    if (isClosed) throw disconnected;
    hasProjectCount = true;
    return { projectCount: projects.length };
  } catch (error) {
    close();
    throw authError ?? error;
  } finally {
    clearTimeout(timeout);
  }
}
