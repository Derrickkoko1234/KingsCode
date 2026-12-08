import { useAtomValue } from "@effect/atom-react";
import { PREVIEW_STREAM_BASE_PATH } from "@t3tools/client-runtime/preview/server-browser-stream";
import {
  type DeviceHubAccess,
  resolveDeviceHubAccess,
} from "@t3tools/client-runtime/state/deviceHubAccess";
import type { EnvironmentId } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";
import { getKingsCodeDaemonBootstrap, isKingsCodeDaemonActive } from "../client/daemonBootstrap";
import { KINGSCODE_ENVIRONMENT_ID } from "../client/kingsCodeAdapter";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { environmentSession } from "./session";

const ACCESS_RETRY_INTERVAL_MS = 10_000;

const resolveKingsCodePreviewStreamAccess = (
  httpBaseUrl: string,
  token: string,
): Effect.Effect<DeviceHubAccess, Error> =>
  Effect.tryPromise({
    try: async () => {
      const origin = httpBaseUrl.replace(/\/+$/, "");
      const response = await fetch(`${origin}/api/auth/websocket-ticket/media`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${token}`,
        },
      });
      if (!response.ok) {
        throw new Error(`Preview stream ticket request failed (HTTP ${response.status})`);
      }
      const payload = (await response.json()) as { readonly ticket?: unknown };
      if (typeof payload.ticket !== "string" || payload.ticket.length === 0) {
        throw new Error("Preview stream ticket response was missing a ticket.");
      }
      const httpBase = `${origin}${PREVIEW_STREAM_BASE_PATH}`;
      const wsBase = httpBase.replace(/^http/, "ws");
      return {
        httpBase,
        wsBase,
        query: { wsTicket: payload.ticket },
        credentials: false,
      };
    },
    catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
  });

const previewStreamAccessAtom = Atom.family((environmentId: EnvironmentId) =>
  connectionAtomRuntime
    .atom((get) => {
      if (isKingsCodeDaemonActive() && environmentId === KINGSCODE_ENVIRONMENT_ID) {
        const bootstrap = getKingsCodeDaemonBootstrap();
        if (bootstrap === null) return Effect.never;
        return resolveKingsCodePreviewStreamAccess(bootstrap.httpUrl, bootstrap.token);
      }
      const prepared = Option.getOrNull(
        get(environmentSession.preparedConnectionValueAtom(environmentId)),
      );
      if (prepared === null) return Effect.never;
      return resolveDeviceHubAccess({ prepared, hubBasePath: PREVIEW_STREAM_BASE_PATH });
    })
    .pipe(Atom.setIdleTTL(60_000), Atom.withLabel(`preview-stream-access:${environmentId}`)),
);

// Only a surface the user is looking at retries a failed lookup; one-shot readers such as
// picture-in-picture see the failure at once.
const retryingPreviewStreamAccessAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get) => {
    const access = previewStreamAccessAtom(environmentId);
    const result = get(access);
    if (AsyncResult.isFailure(result)) {
      const timer = setTimeout(() => get.refresh(access), ACCESS_RETRY_INTERVAL_MS);
      get.addFinalizer(() => clearTimeout(timer));
    }
    return result;
  }),
);

export function usePreviewStreamAccess(
  environmentId: EnvironmentId,
  options?: { readonly retry: boolean },
): DeviceHubAccess | null {
  const result = useAtomValue(
    options?.retry
      ? retryingPreviewStreamAccessAtom(environmentId)
      : previewStreamAccessAtom(environmentId),
  );
  return AsyncResult.isSuccess(result) ? result.value : null;
}

export function refreshPreviewStreamAccess(environmentId: EnvironmentId): void {
  appAtomRegistry.refresh(previewStreamAccessAtom(environmentId));
}

export function readPreviewStreamAccess(
  environmentId: EnvironmentId,
  refresh: boolean,
): Promise<DeviceHubAccess | null> {
  const atom = previewStreamAccessAtom(environmentId);
  if (refresh) appAtomRegistry.refresh(atom);
  return Effect.runPromise(
    AtomRegistry.getResult(appAtomRegistry, atom, { suspendOnWaiting: true }).pipe(
      Effect.timeout("10 seconds"),
      Effect.orElseSucceed(() => null),
    ),
  );
}
