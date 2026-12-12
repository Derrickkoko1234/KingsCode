import * as Schema from "effect/Schema";

import { isPlainHttpPairingHost } from "./hostClassification.ts";
import { parseUrl } from "./url.ts";

const PAIRING_TOKEN_PARAM = "token";
const PAIRING_ROUTE_PARAM = "route";
// Keep in sync with the CLI in crates/daemon/src/bin/kingscode/pair.rs.
const MAX_PAIRING_ALTERNATES = 8;
const HOSTED_PAIRING_HOST_PARAM = "host";
const HOSTED_PAIRING_LABEL_PARAM = "label";
const PAIRING_APP_LINK_PARAM = "pairingUrl";
const APP_LINK_PROTOCOL = /^(?:kingscode|t3code)(?:-[a-z]+)?:$/;
const SUPPORTED_REMOTE_BACKEND_PROTOCOLS = new Set(["http:", "https:", "ws:", "wss:"]);

export const readHashParams = (url: URL): URLSearchParams =>
  new URLSearchParams(url.hash.startsWith("#") ? url.hash.slice(1) : url.hash);

export class RemoteBackendUrlMissingError extends Schema.TaggedError<RemoteBackendUrlMissingError>()(
  "RemoteBackendUrlMissingError",
  {},
) {
  override get message(): string {
    return "Enter a backend URL.";
  }
}

export class RemotePairingUrlInvalidError extends Schema.TaggedError<RemotePairingUrlInvalidError>()(
  "RemotePairingUrlInvalidError",
  {
    cause: Schema.optional(Schema.Defect()),
    protocol: Schema.optional(Schema.String),
  },
) {
  override get message(): string {
    return "Pairing URL is invalid.";
  }
}

export class RemoteBackendUrlInvalidError extends Schema.TaggedError<RemoteBackendUrlInvalidError>()(
  "RemoteBackendUrlInvalidError",
  {
    source: Schema.Literals(["direct-host", "hosted-pairing-host"]),
    cause: Schema.optional(Schema.Defect()),
    protocol: Schema.optional(Schema.String),
  },
) {
  override get message(): string {
    return "Backend URL is invalid.";
  }
}

export class RemotePairingTokenMissingError extends Schema.TaggedError<RemotePairingTokenMissingError>()(
  "RemotePairingTokenMissingError",
  { host: Schema.String },
) {
  override get message(): string {
    return "Pairing URL is missing its token.";
  }
}

export class RemotePairingCodeMissingError extends Schema.TaggedError<RemotePairingCodeMissingError>()(
  "RemotePairingCodeMissingError",
  { host: Schema.String },
) {
  override get message(): string {
    return "Enter a pairing code.";
  }
}

export const RemotePairingTargetError = Schema.Union([
  RemoteBackendUrlMissingError,
  RemotePairingUrlInvalidError,
  RemoteBackendUrlInvalidError,
  RemotePairingTokenMissingError,
  RemotePairingCodeMissingError,
]);
export type RemotePairingTargetError = typeof RemotePairingTargetError.Type;

const hasSupportedRemoteBackendProtocol = (url: URL): boolean =>
  SUPPORTED_REMOTE_BACKEND_PROTOCOLS.has(url.protocol);

const normalizeRemoteBaseUrl = (
  rawValue: string,
  source: RemoteBackendUrlInvalidError["source"],
): URL => {
  const trimmed = rawValue.trim();
  if (!trimmed) {
    throw new RemoteBackendUrlMissingError();
  }

  const withoutLeadingSlashes = trimmed.replace(/^\/+/, "");
  const normalizedInput = /^[a-zA-Z][a-zA-Z\d+-]*:\/\//.test(withoutLeadingSlashes)
    ? withoutLeadingSlashes
    : `https://${withoutLeadingSlashes}`;
  let url: URL;
  try {
    url = new URL(normalizedInput);
  } catch (cause) {
    throw new RemoteBackendUrlInvalidError({ source, cause });
  }
  if (!hasSupportedRemoteBackendProtocol(url)) {
    throw new RemoteBackendUrlInvalidError({
      source,
      protocol: url.protocol,
    });
  }
  url.pathname = "/";
  url.search = "";
  url.hash = "";
  return url;
};

const toHttpBaseUrl = (url: URL): string => {
  const next = new URL(url.toString());
  if (next.protocol === "ws:") {
    next.protocol = "http:";
  } else if (next.protocol === "wss:") {
    next.protocol = "https:";
  }
  next.pathname = "/";
  next.search = "";
  next.hash = "";
  return next.toString();
};

const toWsBaseUrl = (url: URL): string => {
  const next = new URL(url.toString());
  if (next.protocol === "http:") {
    next.protocol = "ws:";
  } else if (next.protocol === "https:") {
    next.protocol = "wss:";
  }
  next.pathname = "/";
  next.search = "";
  next.hash = "";
  return next.toString();
};

function readPairingOrigin(value: string): string | null {
  // Routes are origins. Reject even empty userinfo, query, or fragment before URL normalization.
  const origin = value.trim();
  if (!/^https?:\/\/[^/@?#\\\s]+\/?$/iu.test(origin)) return null;
  const url = parseUrl(origin);
  return url && (url.protocol === "https:" || isPlainHttpPairingHost(url.hostname))
    ? url.origin
    : null;
}

function collectPairingAlternates(primaryOrigin: string, candidates: readonly string[]): string[] {
  const alternates = new Set<string>();
  for (const candidate of candidates) {
    const origin = readPairingOrigin(candidate);
    if (origin === null || origin === primaryOrigin) continue;
    alternates.add(origin);
    if (alternates.size === MAX_PAIRING_ALTERNATES) break;
  }
  return [...alternates];
}

function resolvePairingTarget(
  backendUrl: URL,
  credential: string,
  alternateRoutes: readonly string[] = [],
): ResolvedRemotePairingTarget {
  const httpBaseUrl = toHttpBaseUrl(backendUrl);
  const primaryOrigin = readPairingOrigin(httpBaseUrl);
  return {
    credential,
    httpBaseUrl,
    wsBaseUrl: toWsBaseUrl(backendUrl),
    // Legacy pairing fields retain their behavior even if their address fails the route policy.
    routes:
      primaryOrigin === null
        ? []
        : [primaryOrigin, ...collectPairingAlternates(primaryOrigin, alternateRoutes)],
  };
}

export interface ResolvedRemotePairingTarget {
  readonly credential: string;
  readonly httpBaseUrl: string;
  readonly wsBaseUrl: string;
  /** Validated HTTP(S) origins, with the primary first when it meets the route policy. */
  readonly routes: readonly string[];
}

export interface HostedPairingRequest {
  readonly host: string;
  readonly token: string;
  readonly label: string;
}

export const getPairingTokenFromUrl = (url: URL): string | null => {
  const hashToken = readHashParams(url).get(PAIRING_TOKEN_PARAM)?.trim() ?? "";
  if (hashToken.length > 0) {
    return hashToken;
  }

  const searchToken = url.searchParams.get(PAIRING_TOKEN_PARAM)?.trim() ?? "";
  return searchToken.length > 0 ? searchToken : null;
};

export const stripPairingTokenFromUrl = (url: URL): URL => {
  const next = new URL(url.toString());
  const hashParams = readHashParams(next);
  if (hashParams.has(PAIRING_TOKEN_PARAM)) {
    hashParams.delete(PAIRING_TOKEN_PARAM);
    next.hash = hashParams.toString();
  }
  next.searchParams.delete(PAIRING_TOKEN_PARAM);
  return next;
};

/** Writes the token and any validated alternate origins to the pairing URL fragment. */
export const setPairingTokenOnUrl = (
  url: URL,
  credential: string,
  alternateRoutes: readonly string[] = [],
  primaryOrigin: string = url.origin,
): URL => {
  const next = new URL(url.toString());
  next.searchParams.delete(PAIRING_TOKEN_PARAM);
  const fragment = new URLSearchParams([[PAIRING_TOKEN_PARAM, credential]]);
  const normalizedPrimaryOrigin = readPairingOrigin(primaryOrigin);
  if (normalizedPrimaryOrigin !== null) {
    for (const route of collectPairingAlternates(normalizedPrimaryOrigin, alternateRoutes)) {
      fragment.append(PAIRING_ROUTE_PARAM, route);
    }
  }
  next.hash = fragment.toString();
  return next;
};

export const readHostedPairingRequest = (url: URL): HostedPairingRequest | null => {
  const host = url.searchParams.get(HOSTED_PAIRING_HOST_PARAM)?.trim() ?? "";
  const token = getPairingTokenFromUrl(url)?.trim() ?? "";
  const label = url.searchParams.get(HOSTED_PAIRING_LABEL_PARAM)?.trim() ?? "";

  if (!host || !token) {
    return null;
  }

  return {
    host,
    token,
    label,
  };
};

/** Keep the entire daemon URL, including private network addresses, out of HTTP requests. */
export const MOBILE_PAIRING_URL = "https://kingscode.dev/pair";

/** Constructs a verified app link without changing the daemon's pairing payload. */
export const buildMobilePairingLink = (pairingUrl: string): string =>
  `${MOBILE_PAIRING_URL}#${new URLSearchParams([[PAIRING_APP_LINK_PARAM, pairingUrl]])}`;

/** Wraps a pairing URL in the `kingscode://pair` link that desktop opens and mobile scans. */
export const buildPairingAppLink = (pairingUrl: string): string =>
  `kingscode://pair?${new URLSearchParams([[PAIRING_APP_LINK_PARAM, pairingUrl]])}`;

/** Reads the pairing URL from a `kingscode://pair` (or legacy `t3code://pair`) link on any app channel scheme. */
export const readPairingAppLink = (value: string): string | null => {
  const url = parseUrl(value);
  if (!url) return null;
  if (!APP_LINK_PROTOCOL.test(url.protocol) || url.host !== "pair") return null;
  if (url.pathname !== "" && url.pathname !== "/") return null;
  return url.searchParams.get(PAIRING_APP_LINK_PARAM)?.trim() || null;
};

export const resolveRemotePairingTarget = (input: {
  readonly pairingUrl?: string;
  readonly host?: string;
  readonly pairingCode?: string;
}): ResolvedRemotePairingTarget => {
  const pairingUrl = input.pairingUrl?.trim() ?? "";
  if (pairingUrl.length > 0) {
    let url: URL;
    try {
      url = new URL(pairingUrl);
    } catch (cause) {
      throw new RemotePairingUrlInvalidError({ cause });
    }
    if (!hasSupportedRemoteBackendProtocol(url)) {
      throw new RemotePairingUrlInvalidError({
        protocol: url.protocol,
      });
    }
    const fragment = readHashParams(url);
    const alternateRoutes = fragment.get(PAIRING_TOKEN_PARAM)?.trim()
      ? fragment.getAll(PAIRING_ROUTE_PARAM)
      : [];
    const hostedPairingRequest = readHostedPairingRequest(url);
    if (hostedPairingRequest) {
      const hostedBackendUrl = normalizeRemoteBaseUrl(
        hostedPairingRequest.host,
        "hosted-pairing-host",
      );
      return resolvePairingTarget(hostedBackendUrl, hostedPairingRequest.token, alternateRoutes);
    }

    const credential = getPairingTokenFromUrl(url) ?? "";
    if (!credential) {
      throw new RemotePairingTokenMissingError({ host: url.host });
    }
    return resolvePairingTarget(url, credential, alternateRoutes);
  }

  const host = input.host?.trim() ?? "";
  const pairingCode = input.pairingCode?.trim() ?? "";
  if (!host) {
    throw new RemoteBackendUrlMissingError();
  }
  const normalizedHost = normalizeRemoteBaseUrl(host, "direct-host");
  if (!pairingCode) {
    throw new RemotePairingCodeMissingError({ host: normalizedHost.host });
  }

  return resolvePairingTarget(normalizedHost, pairingCode);
};
