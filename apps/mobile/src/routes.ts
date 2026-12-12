// Normalizes pairing links and applies the cleartext policy before a route can be used.
import { parseUrl } from "@t3tools/shared/url";
import { isPlainHttpPairingHost } from "@t3tools/shared/hostClassification";
import {
  MOBILE_PAIRING_URL,
  readHashParams,
  readPairingAppLink,
  resolveRemotePairingTarget,
} from "@t3tools/shared/remote";

export type PairingInput = Parameters<typeof resolveRemotePairingTarget>[0];
export type RouteResult =
  | "pending"
  | "connected"
  | "refused plain HTTP"
  | "unreachable"
  | "auth rejected"
  | "timeout";
export interface RouteDiagnostic {
  readonly route: string;
  readonly result: RouteResult;
  readonly latencyMs?: number;
  readonly lastError?: string;
}

const PUSH_UUID = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
const PUSH_THREAD_LINK = new RegExp(`^kingscode://thread/(${PUSH_UUID})/(${PUSH_UUID})$`, "u");

/** Accepts the gateway's canonical links and sends alerts for forgotten machines to Inbox. */
export function resolvePushNotificationRoute(
  deepLink: unknown,
  environments: readonly { readonly id: string }[],
) {
  const inbox = "/(tabs)/(inbox)" as const;
  if (deepLink === "kingscode:///") return inbox;
  if (typeof deepLink !== "string") return null;
  const match = PUSH_THREAD_LINK.exec(deepLink);
  // A regex end anchor also matches before a final newline.
  if (!match || match[0] !== deepLink) return null;
  const [, environmentId, threadId] = match;
  if (!environments.some(({ id }) => id === environmentId)) return inbox;
  return {
    pathname: "/thread/[environmentId]/[threadId]" as const,
    params: { environmentId, threadId },
  };
}

class PlainHttpRefusedError extends Error {
  constructor(hostname: string) {
    super(
      `Plain HTTP is only allowed on local or private network addresses. Use HTTPS for ${hostname}.`,
    );
  }
}

/** Returns a canonical HTTP(S) origin. Paths, userinfo and query/fragment data are excluded. */
export function readRouteOrigin(value: string): string | null {
  const input = value.trim();
  if (!/^https?:\/\/[^/@?#\\\s]+\/?$/iu.test(input)) return null;
  try {
    return new URL(input).origin;
  } catch {
    return null;
  }
}

/** Validates a route before either fetch or WebSocket receives it. */
export function requireAllowedRoute(route: string): URL {
  const origin = readRouteOrigin(route);
  if (!origin) throw new Error("Expected an HTTP or HTTPS origin.");
  const url = new URL(origin);
  if (isRefusedHttpRoute(url)) {
    throw new PlainHttpRefusedError(url.hostname);
  }
  return url;
}

/** Only pairing paths can route an incoming app link to the pairing screen. */
export function isPairingLink(value: string): boolean {
  if (readPairingAppLink(value) !== null) return true;
  try {
    const url = new URL(value);
    if (url.protocol === "kingscode:") {
      return url.hostname === "pair" && (url.pathname === "" || url.pathname === "/");
    }
    return (
      (url.protocol === "https:" || url.protocol === "http:") &&
      (url.pathname === "/pair" || url.pathname === "/pair/")
    );
  } catch {
    return false;
  }
}

/** Resolves wrapped app links, native fragment links and manual input through the shared parser. */
export function resolveMobilePairingTarget(input: PairingInput) {
  const link = input.pairingUrl?.trim();
  let pairingUrl = link ? (readPairingAppLink(link) ?? link) : undefined;
  const url = pairingUrl && parseUrl(pairingUrl);
  if (url && url.hostname === new URL(MOBILE_PAIRING_URL).hostname) {
    const wrapped = readHashParams(url).get("pairingUrl");
    if (!pairingUrl?.startsWith(`${MOBILE_PAIRING_URL}#`) || !wrapped || !isPairingLink(wrapped)) {
      throw new Error("Enter a complete KingsCode mobile link.");
    }
    pairingUrl = wrapped;
  }
  if (pairingUrl && /^kingscode:\/\//i.test(pairingUrl)) {
    if (!isPairingLink(pairingUrl)) throw new Error("Enter a KingsCode pairing link.");
    const appUrl = new URL(pairingUrl);
    const primary = readRouteOrigin(readHashParams(appUrl).get("route") ?? "");
    if (!primary) throw new Error("The pairing link is missing its primary route.");
    const directUrl = new URL("/pair", primary);
    directUrl.hash = appUrl.hash;
    pairingUrl = directUrl.toString();
  }

  const target = resolveRemotePairingTarget(pairingUrl ? { pairingUrl } : input);
  const primary = readRouteOrigin(target.httpBaseUrl);
  if (!primary) throw new Error("Enter a daemon address without a username or password.");
  const fragment = pairingUrl ? readHashParams(new URL(pairingUrl)) : null;
  const alternates = fragment?.get("token")?.trim() ? fragment.getAll("route") : [];
  let allowed = target.routes;

  // The shared parser drops every route when the primary fails its policy. Allow a safe
  // alternate to take over while retaining the refused primary for diagnostics.
  if (allowed.length === 0 && fragment) {
    const fallback = alternates
      .map(readRouteOrigin)
      .find((origin) => origin && !isRefusedHttpRoute(new URL(origin)));
    if (fallback) {
      const fallbackUrl = new URL("/pair", fallback);
      fallbackUrl.hash = fragment.toString();
      allowed = resolveRemotePairingTarget({ pairingUrl: fallbackUrl.toString() }).routes;
    }
  }

  const routes = new Set([primary]);
  for (const candidate of alternates) {
    const origin = readRouteOrigin(candidate);
    if (origin && (allowed.includes(origin) || isRefusedHttpRoute(new URL(origin))))
      routes.add(origin);
    if (routes.size === 9) break; // Same primary + alternate limit as the shared parser.
  }
  return { credential: target.credential, routes: [...routes] };
}

function isRefusedHttpRoute(url: URL): boolean {
  return url.protocol === "http:" && !isPlainHttpPairingHost(url.hostname);
}

/** Converts a route failure into a user-facing result without exposing its cause or request body. */
export function classifyRouteError(
  route: string,
  error: unknown,
  latencyMs?: number,
): RouteDiagnostic {
  if (error instanceof PlainHttpRefusedError) {
    return { route, result: "refused plain HTTP", lastError: error.message };
  }
  const tag =
    typeof error === "object" && error !== null && "_tag" in error ? error._tag : undefined;
  const status =
    typeof error === "object" && error !== null && "status" in error ? error.status : undefined;
  if (
    tag === "RemoteEnvironmentAuthTimeoutError" ||
    (error instanceof Error && /timed out|stopped responding/i.test(error.message))
  ) {
    return {
      route,
      result: "timeout",
      latencyMs,
      lastError: "The daemon did not respond in time.",
    };
  }
  if (
    tag === "EnvironmentRequestInvalidError" &&
    typeof error === "object" &&
    error !== null &&
    "reason" in error &&
    error.reason === "scope_not_granted"
  ) {
    return {
      route,
      result: "auth rejected",
      latencyMs,
      lastError: "The pairing code does not grant project access.",
    };
  }
  if (
    (error instanceof Error && error.name === "DaemonAuthError") ||
    (error instanceof Error && "code" in error && error.code === "forbidden") ||
    tag === "EnvironmentAuthInvalidError" ||
    tag === "EnvironmentOperationForbiddenError" ||
    tag === "EnvironmentScopeRequiredError" ||
    status === 401 ||
    status === 403
  ) {
    return {
      route,
      result: "auth rejected",
      latencyMs,
      lastError: "The daemon rejected the credential or its permissions.",
    };
  }
  let lastError = "Could not reach the daemon.";
  if (tag === "RemoteEnvironmentAuthInvalidJsonError") {
    lastError = "The endpoint returned an invalid daemon response.";
  } else if (typeof status === "number") {
    lastError = `The daemon endpoint returned HTTP ${status}.`;
  } else if (error instanceof RouteUnavailableError) {
    lastError = error.message;
  }
  return { route, result: "unreachable", latencyMs, lastError };
}

/** A locally generated error whose message is safe to display. */
export class RouteUnavailableError extends Error {}

/** Tries routes sequentially and reports every attempted route, stopping at the first success. */
export async function tryRoutes<Result>(
  routes: readonly string[],
  attempt: (url: URL) => Promise<Result>,
  report: (diagnostic: RouteDiagnostic) => void,
  signal?: AbortSignal,
): Promise<Result | undefined> {
  for (const route of routes) {
    signal?.throwIfAborted();
    const started = performance.now();
    let result: Result;
    try {
      result = await attempt(requireAllowedRoute(route));
    } catch (error) {
      signal?.throwIfAborted();
      report(classifyRouteError(route, error, Math.round(performance.now() - started)));
      continue;
    }
    signal?.throwIfAborted();
    report({ route, result: "connected", latencyMs: Math.round(performance.now() - started) });
    return result;
  }
}
