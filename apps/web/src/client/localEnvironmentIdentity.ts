/**
 * Resolves the local KingsCode daemon's persisted identity from its environment descriptor and
 * migrates UI state saved under the legacy `"kingscode-local"` id.
 */
import type { DaemonBootstrap } from "@kingscode/protocol";
import { EnvironmentId } from "@t3tools/contracts";

import {
  getKingsCodeDaemonBootstrap,
  getKingsCodeLocalEnvironmentId,
  getKingsCodeLocalEnvironmentLabel,
  setKingsCodeLocalEnvironmentIdentity,
  type KingsCodeLocalEnvironmentIdentity,
} from "./daemonBootstrap";
import { migrateLegacyLocalEnvironmentId } from "./migrateLegacyLocalEnvironmentId";

const LOCAL_DESCRIPTOR_FETCH_TIMEOUT_MS = 3_000;
const DEFAULT_LOCAL_LABEL = "KingsCode Local";

/**
 * Fetches `/.well-known/t3/environment` from the local daemon, records the identity, and runs the
 * one-time legacy id migration. The request omits credentials: the descriptor is public, and the
 * daemon's CORS policy does not allow credentialed requests. Returns `null` on any failure.
 */
export async function discoverKingsCodeLocalEnvironment(
  bootstrap: DaemonBootstrap,
): Promise<KingsCodeLocalEnvironmentIdentity | null> {
  try {
    const url = `${bootstrap.httpUrl.replace(/\/+$/, "")}/.well-known/t3/environment`;
    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
    const timeoutId =
      controller !== null
        ? globalThis.setTimeout(() => controller.abort(), LOCAL_DESCRIPTOR_FETCH_TIMEOUT_MS)
        : null;
    let response: Response;
    try {
      response = await fetch(url, {
        credentials: "omit",
        ...(controller !== null ? { signal: controller.signal } : {}),
      });
    } finally {
      if (timeoutId !== null) {
        globalThis.clearTimeout(timeoutId);
      }
    }
    if (!response.ok) {
      return null;
    }
    const raw = (await response.json()) as {
      readonly environmentId?: unknown;
      readonly label?: unknown;
    };
    if (typeof raw.environmentId !== "string" || raw.environmentId.trim().length === 0) {
      return null;
    }
    const identity: KingsCodeLocalEnvironmentIdentity = {
      environmentId: EnvironmentId.make(raw.environmentId.trim()),
      label:
        typeof raw.label === "string" && raw.label.trim().length > 0
          ? raw.label.trim()
          : DEFAULT_LOCAL_LABEL,
    };
    setKingsCodeLocalEnvironmentIdentity(identity);
    await migrateLegacyLocalEnvironmentId(identity.environmentId).catch(() => undefined);
    return identity;
  } catch {
    return null;
  }
}

/**
 * Returns the local daemon identity, reusing the one discovered at startup for the same daemon and
 * fetching it otherwise.
 */
export async function resolveKingsCodeLocalEnvironment(
  bootstrap: DaemonBootstrap,
): Promise<KingsCodeLocalEnvironmentIdentity | null> {
  const knownId = getKingsCodeLocalEnvironmentId();
  if (knownId !== null && getKingsCodeDaemonBootstrap()?.httpUrl === bootstrap.httpUrl) {
    return {
      environmentId: knownId,
      label: getKingsCodeLocalEnvironmentLabel() ?? DEFAULT_LOCAL_LABEL,
    };
  }
  return discoverKingsCodeLocalEnvironment(bootstrap);
}
