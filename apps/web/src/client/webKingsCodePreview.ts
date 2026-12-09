import type {
  PreviewCloseTunnelParams,
  PreviewCloseTunnelResult,
  PreviewOpenTunnelParams,
  PreviewOpenTunnelResult,
} from "@kingscode/protocol";
import type { PreparedConnection } from "@t3tools/client-runtime/connection";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";

import { isTauriRuntime } from "../bridge/tauriNative";
import { isDesktopLocalConnectionTarget } from "../connection/desktopLocal";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { createKingsCodePreviewRegistry, type PreviewLoopbackTarget } from "./kingsCodePreview";
import type { KingsCodePreviewRegistry } from "./kingsCodePreviewRegistry";

export function createWebPreviewRegistry({
  connection,
  isLocalConnection,
  isBrowserDaemonActive,
  runDaemonRpc,
}: {
  readonly connection: PreparedConnection;
  readonly isLocalConnection: boolean;
  readonly isBrowserDaemonActive: boolean;
  readonly runDaemonRpc: <T>(method: string, params: unknown) => Effect.Effect<T, Error>;
}): KingsCodePreviewRegistry {
  const openPreviewForward = Effect.fn("kingsCodeAdapter.openPreviewForward")(function* ({
    port,
    host,
  }: PreviewLoopbackTarget) {
    const desktopBridge = isTauriRuntime() ? window.desktopBridge : undefined;
    const target = connection.target;
    if (desktopBridge && target._tag === "SshConnectionTarget") {
      // The catalog depends on this adapter's runtime, and is ready by the first preview.
      const { environmentCatalog } = yield* Effect.tryPromise(
        () => import("../connection/catalog"),
      );
      const entry = appAtomRegistry
        .get(environmentCatalog.catalogValueAtom)
        .entries.get(connection.environmentId);
      const route =
        entry &&
        [entry, ...(entry.alternateRoutes ?? [])].find(
          ({ target: candidate }) =>
            candidate._tag === "SshConnectionTarget" &&
            candidate.connectionId === target.connectionId,
        );
      const profile = route && Option.getOrUndefined(route.profile);
      if (profile?._tag !== "SshConnectionProfile") {
        return yield* Effect.fail(new Error("The SSH preview target is unavailable."));
      }
      const sshTarget = profile.target;
      const { localPort } = yield* Effect.tryPromise(() =>
        desktopBridge.openSshPreviewForward(sshTarget, port, host),
      );
      return {
        baseUrl: `http://127.0.0.1:${localPort}/`,
        close: Effect.ignore(
          Effect.tryPromise(() => desktopBridge.closeSshPreviewForward(sshTarget, localPort)),
        ),
      };
    }

    const auth = connection.httpAuthorization;
    if (!isBrowserDaemonActive && (!desktopBridge || auth?._tag !== "Bearer")) {
      return yield* Effect.fail(new Error("Preview forwarding is unavailable on this connection."));
    }

    const request: PreviewOpenTunnelParams = {
      port,
      ...(host === undefined ? {} : { host }),
    };
    const { token, proxyPath, tunnelPath } = yield* runDaemonRpc<PreviewOpenTunnelResult>(
      "preview.open_tunnel",
      request,
    );
    const closeRequest: PreviewCloseTunnelParams = { token };
    const closeTunnel = Effect.ignore(
      runDaemonRpc<PreviewCloseTunnelResult>("preview.close_tunnel", closeRequest),
    );
    if (desktopBridge && auth?._tag === "Bearer") {
      const { localPort } = yield* Effect.tryPromise(() =>
        desktopBridge.openPreviewTunnelProxy({
          httpBaseUrl: connection.httpBaseUrl,
          bearerToken: auth.token,
          tunnelPath,
        }),
      ).pipe(Effect.onError(() => closeTunnel));
      return {
        baseUrl: `http://127.0.0.1:${localPort}/`,
        close: Effect.ignore(
          Effect.tryPromise(() => desktopBridge.closePreviewTunnelProxy(localPort)),
        ).pipe(Effect.andThen(closeTunnel)),
      };
    }
    return {
      baseUrl: `${new URL(connection.httpBaseUrl).origin}${proxyPath}`,
      close: closeTunnel,
    };
  });
  const localPreview = isLocalConnection || isDesktopLocalConnectionTarget(connection.target);
  return createKingsCodePreviewRegistry(
    localPreview
      ? {}
      : {
          openForward: openPreviewForward,
          defaultForwardHost:
            isTauriRuntime() && connection.target._tag === "SshConnectionTarget"
              ? "127.0.0.1"
              : undefined,
        },
  );
}
