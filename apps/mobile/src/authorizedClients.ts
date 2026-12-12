// Presents the daemon's authorized clients and selects the matching revocation operation.
import {
  AuthAccessReadScope,
  AuthAccessStreamError,
  AuthAccessWriteScope,
  sessionGrantsScope,
  type AuthClientSession,
  type AuthRevokeClientSessionInput,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";

type ClientRevocation =
  | { readonly kind: "current" }
  | { readonly kind: "others" }
  | { readonly kind: "single"; readonly input: AuthRevokeClientSessionInput };

/** The access stream carries the daemon's denial message without its RPC error code. */
export function isAuthorizedClientsReadDenied(error: unknown) {
  return (
    error instanceof AuthAccessStreamError &&
    error.message === `This client lacks the ${AuthAccessReadScope} permission`
  );
}

/** Matches web's order: current device, connected clients, then newest first. */
export function sortAuthorizedClients(clients: readonly AuthClientSession[]) {
  return [...clients].sort(
    (left, right) =>
      Number(right.current) - Number(left.current) ||
      Number(right.connected) - Number(left.connected) ||
      DateTime.toEpochMillis(right.issuedAt) - DateTime.toEpochMillis(left.issuedAt),
  );
}

/** Uses the server's current-session flag and the grants recorded for that session. */
export function hasAuthorizedClientsWriteAccess(clients: readonly AuthClientSession[]) {
  const current = clients.find((client) => client.current);
  return (
    current !== undefined &&
    sessionGrantsScope({ ...current, authenticated: true }, AuthAccessWriteScope)
  );
}

/** Resolves a device label and SF Symbol from the available metadata. */
export function presentAuthorizedClient(client: AuthClientSession, currentPlatform: string) {
  const { label, deviceType, os, surface } = client.client;
  const platform = client.current
    ? currentPlatform
    : deviceType === "ios" || deviceType === "android"
      ? deviceType
      : surface === "mobile-app"
        ? os?.toLowerCase()
        : undefined;
  let presentation: {
    readonly surfaceLabel: string;
    readonly icon: "iphone" | "desktopcomputer" | "globe" | "terminal" | "link";
  };
  if (client.subject === "peer-link") presentation = { surfaceLabel: "Peer link", icon: "link" };
  else if (surface === "mobile-web") presentation = { surfaceLabel: "Mobile web", icon: "globe" };
  else if (surface === "web") presentation = { surfaceLabel: "Browser", icon: "globe" };
  else if (platform === "ios") presentation = { surfaceLabel: "iOS", icon: "iphone" };
  else if (platform === "android") presentation = { surfaceLabel: "Android", icon: "iphone" };
  else if (surface === "mobile-app") presentation = { surfaceLabel: "Mobile app", icon: "iphone" };
  else if (surface === "mobile" || deviceType === "mobile" || deviceType === "tablet") {
    presentation = { surfaceLabel: "Mobile web", icon: "globe" };
  } else if (surface === "cli" || deviceType === "bot") {
    presentation = { surfaceLabel: "CLI", icon: "terminal" };
  } else if (surface === "desktop" || deviceType === "desktop") {
    presentation = { surfaceLabel: "Desktop", icon: "desktopcomputer" };
  } else presentation = { surfaceLabel: "Browser", icon: "globe" };

  return { ...presentation, name: label ?? presentation.surfaceLabel };
}

/** Builds the request for a selected device, or a bulk request when no device is selected. */
export function buildClientRevocation(client: AuthClientSession | null): ClientRevocation {
  if (client === null) return { kind: "others" };
  if (client.current) return { kind: "current" };
  return { kind: "single", input: { sessionId: client.sessionId } };
}

/** Access operations bound to the authenticated session of one paired machine. */
export interface AuthorizedClientsSession {
  /** Reads the initial access-stream snapshot on this session's socket. */
  readonly list: (signal: AbortSignal) => Promise<readonly AuthClientSession[]>;
  /** Revokes access over HTTP on this session's verified route. */
  readonly revoke: (revocation: ClientRevocation) => Promise<void>;
}
