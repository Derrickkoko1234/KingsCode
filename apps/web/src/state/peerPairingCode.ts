import {
  createMcpApprovalCodeCommand,
  createPeerPairingCodeCommand,
} from "@t3tools/client-runtime/state/peerPairingCode";
import { runAtomCommand, squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import type { PreparedConnection } from "@t3tools/client-runtime/connection";
import {
  AdvertisedEndpoint,
  type AuthMcpClientAccess,
  type AuthPairingCredentialResult,
  type AuthPeerPairingGrant,
  type EnvironmentId,
} from "@t3tools/contracts";
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import { useEffect, useState } from "react";

import { connectionAtomRuntime } from "../connection/runtime";
import { readDesktopPrimaryBearerToken } from "../environments/primary/desktopAuth";
import { isLoopbackHostname } from "../environments/primary/target";
import { appAtomRegistry } from "../rpc/atomRegistry";

const mintPairingCode = createPeerPairingCodeCommand(connectionAtomRuntime);
const mintMcpApprovalCode = createMcpApprovalCodeCommand(connectionAtomRuntime);

/** Ordered origins the daemon accepts. Loopback only identifies a machine when entered explicitly. */
export function peerOrigins(addresses: ReadonlyArray<string>, allowLoopback: boolean): string[] {
  const origins = new Set<string>();
  for (const address of addresses) {
    const raw = address.trim();
    // Check the authority before URL parsing can normalize userinfo, paths, or whitespace away.
    if (!/^https?:\/\/[^/@\\?#\s]+\/?$/i.test(raw)) continue;
    try {
      const url = new URL(raw);
      const loopback =
        isLoopbackHostname(url.hostname) || /^127\.\d+\.\d+\.\d+$/.test(url.hostname);
      if ((allowLoopback && loopback) || (!loopback && url.protocol === "https:")) {
        origins.add(url.origin);
      }
    } catch {
      // Ignore malformed candidates. The daemon also validates every submitted address.
    }
  }
  return [...origins].slice(0, 8);
}

const decodeEndpoints = Schema.decodeUnknownSync(
  Schema.Struct({ endpoints: Schema.Array(AdvertisedEndpoint) }),
);

async function readPeerEndpoints(connection: PreparedConnection, signal: AbortSignal) {
  const authorization = connection.httpAuthorization;
  if (authorization?._tag === "Dpop") return [];
  const token =
    authorization?.token ??
    (connection.target._tag === "PrimaryConnectionTarget"
      ? await readDesktopPrimaryBearerToken()
      : null);
  const reply = await fetch(new URL("/api/exposure/endpoints", connection.httpBaseUrl), {
    ...(token ? { headers: { authorization: `Bearer ${token}` } } : {}),
    credentials: token ? "omit" : "include",
    redirect: "error",
    signal: AbortSignal.any([signal, AbortSignal.timeout(3000)]),
  });
  if (!reply.ok) return [];
  const available = decodeEndpoints(await reply.json()).endpoints.filter(
    ({ status }) => status === "available",
  );
  return peerOrigins(
    [
      ...available.filter(({ provider }) => provider.id === "tailscale"),
      ...available.filter(({ provider }) => provider.id !== "tailscale"),
    ].map(({ httpBaseUrl }) => httpBaseUrl),
    false,
  );
}

/** Fetches a selected machine's inventory using the client's authorized session there. */
export function usePeerLinkEndpoints(connection: PreparedConnection | null, enabled: boolean) {
  const [inventory, setInventory] = useState<{
    connection: PreparedConnection;
    urls: string[];
  } | null>(null);
  useEffect(() => {
    if (!enabled || connection === null) return;
    const controller = new AbortController();
    void readPeerEndpoints(connection, controller.signal)
      .catch(() => [])
      .then((urls) => {
        if (!controller.signal.aborted) setInventory({ connection, urls });
      });
    return () => controller.abort();
  }, [connection, enabled]);
  const active = enabled && connection !== null;
  const known = active && inventory !== null && inventory.connection === connection;
  return { urls: known ? inventory.urls : [], pending: active && !known };
}

/**
 * A fresh pairing code minted on `environmentId` with this client's session
 * there, for linking with `access` and an optional explicit grant. A session
 * without permission receives `PeerPairingCodeError`.
 */
export async function mintPairingCodeOn(
  environmentId: EnvironmentId,
  access: AuthMcpClientAccess,
  peerGrant?: AuthPeerPairingGrant,
): Promise<Result.Result<string, unknown>> {
  const result = await runAtomCommand(
    appAtomRegistry,
    mintPairingCode,
    { environmentId, input: peerGrant === undefined ? access : { access, peerGrant } },
    { reportFailure: false, reportDefect: false },
  );
  return result._tag === "Success"
    ? Result.succeed(result.value)
    : Result.fail(squashAtomCommandFailure(result));
}

/** A fresh code on `environmentId` that approves one app's sign-in at `access`. */
export async function mintMcpApprovalCodeOn(
  environmentId: EnvironmentId,
  access: AuthMcpClientAccess,
): Promise<Result.Result<AuthPairingCredentialResult, unknown>> {
  const result = await runAtomCommand(
    appAtomRegistry,
    mintMcpApprovalCode,
    { environmentId, input: access },
    { reportFailure: false },
  );
  return result._tag === "Success"
    ? Result.succeed(result.value)
    : Result.fail(squashAtomCommandFailure(result));
}
