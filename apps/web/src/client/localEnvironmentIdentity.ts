/**
 * Resolves the local KingsCode daemon's persisted identity from its environment descriptor and
 * migrates UI state saved under the legacy `"kingscode-local"` id.
 */
import type { DaemonBootstrap } from "@kingscode/protocol";
import { EnvironmentId } from "@t3tools/contracts";

import { isTauriRuntime } from "../bridge/tauriNative";
import { isGuestPage } from "../guestPage";
import { isHostedStaticApp } from "../hostedPairing";
import {
  getKingsCodeDaemonBootstrap,
  getKingsCodeLocalEnvironmentId,
  getKingsCodeLocalEnvironmentLabel,
  setKingsCodeBrowserDaemonMode,
  setKingsCodeLocalEnvironmentIdentity,
  type KingsCodeBrowserDaemonMode,
  type KingsCodeLocalEnvironmentIdentity,
} from "./daemonBootstrap";
import { migrateLegacyLocalEnvironmentId } from "./migrateLegacyLocalEnvironmentId";

const LOCAL_DESCRIPTOR_FETCH_TIMEOUT_MS = 3_000;
const DEFAULT_LOCAL_LABEL = "KingsCode Local";

/**
 * Fetches `/.well-known/t3/environment` from `httpBaseUrl` without credentials and parses its
 * environment identity. Returns `null` on any transport, HTTP, timeout, or schema failure.
 */
export async function fetchKingsCodeEnvironmentDescriptor(
  httpBaseUrl: string,
): Promise<KingsCodeLocalEnvironmentIdentity | null> {
  try {
    const url = `${httpBaseUrl.replace(/\/+$/, "")}/.well-known/t3/environment`;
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
    return {
      environmentId: EnvironmentId.make(raw.environmentId.trim()),
      label:
        typeof raw.label === "string" && raw.label.trim().length > 0
          ? raw.label.trim()
          : DEFAULT_LOCAL_LABEL,
    };
  } catch {
    return null;
  }
}

/**
 * Fetches `/.well-known/t3/environment` from the local daemon, records the identity, and runs the
 * one-time legacy id migration. The request omits credentials: the descriptor is public, and the
 * daemon's CORS policy does not allow credentialed requests. Returns `null` on any failure.
 */
export async function discoverKingsCodeLocalEnvironment(
  bootstrap: DaemonBootstrap,
): Promise<KingsCodeLocalEnvironmentIdentity | null> {
  const identity = await fetchKingsCodeEnvironmentDescriptor(bootstrap.httpUrl);
  if (identity === null) {
    return null;
  }
  setKingsCodeLocalEnvironmentIdentity(identity);
  await migrateLegacyLocalEnvironmentId(identity.environmentId).catch(() => undefined);
  return identity;
}

/**
 * Detects whether `apps/web` is being served directly by a KingsCode daemon in a regular browser
 * (not inside Tauri, no launch/test bootstrap active, not a guest or hosted-static page) by
 * probing the credential-free `GET <window.location.origin>/.well-known/t3/environment` endpoint.
 */
export async function detectKingsCodeBrowserDaemonMode(): Promise<KingsCodeBrowserDaemonMode | null> {
  if (isTauriRuntime() || getKingsCodeDaemonBootstrap() !== null) {
    setKingsCodeBrowserDaemonMode(null);
    return null;
  }
  if (
    typeof window === "undefined" ||
    window.location === undefined ||
    typeof window.location.origin !== "string"
  ) {
    setKingsCodeBrowserDaemonMode(null);
    return null;
  }

  let originUrl: URL;
  try {
    originUrl = new URL(window.location.origin);
  } catch {
    setKingsCodeBrowserDaemonMode(null);
    return null;
  }
  if (originUrl.protocol !== "http:" && originUrl.protocol !== "https:") {
    setKingsCodeBrowserDaemonMode(null);
    return null;
  }

  let pageUrl: URL;
  try {
    pageUrl =
      typeof window.location.href === "string"
        ? new URL(window.location.href)
        : new URL(originUrl.origin);
  } catch {
    pageUrl = new URL(originUrl.origin);
  }
  if (isGuestPage() || isHostedStaticApp(pageUrl)) {
    setKingsCodeBrowserDaemonMode(null);
    return null;
  }

  const httpUrl = originUrl.origin;
  const identity = await fetchKingsCodeEnvironmentDescriptor(httpUrl);
  if (identity === null) {
    setKingsCodeBrowserDaemonMode(null);
    return null;
  }

  const wsProtocol = originUrl.protocol === "https:" ? "wss:" : "ws:";
  const mode: KingsCodeBrowserDaemonMode = {
    httpUrl,
    wsUrl: `${wsProtocol}//${originUrl.host}/ws`,
    environmentId: identity.environmentId,
    label: identity.label,
  };
  setKingsCodeBrowserDaemonMode(mode);
  return mode;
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
