import { layerRemoteHttpClient } from "@t3tools/client-runtime/rpc";
import { Connection } from "@t3tools/client-runtime/connection";
import { ShellSnapshotLoader } from "@t3tools/client-runtime/state/shell";
import {
  BoundedThreadSnapshotLoader,
  ThreadHistoryController,
  ThreadSnapshotLoader,
} from "@t3tools/client-runtime/state/threads";
import { PullRequestDiffLoader } from "@t3tools/client-runtime/state/pull-requests";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import { Atom } from "effect/reactivity";

import { isKingsCodeDaemonActive } from "@kingscode/client/daemonBootstrap";
import { createWebKingsCodeRpcSessionLayer } from "../client/webKingsCodeAdapter";
import { layerKingsCodeHistoryHttpClient } from "@kingscode/client/kingsCodeHistoryHttp";
import { layerKingsCodePullRequestDiffLoader } from "@kingscode/client/kingsCodePullRequests";
import { createBrowserAuthAwareFetch } from "../environments/primary/auth";
import { isGuestPage } from "../guestPage";

import * as Runtime from "../lib/runtime";
import * as BackgroundActivityReporter from "../lib/backgroundActivityReporter";
import * as ConnectionPlatform from "./platform";

const layerProvidedConnectionPlatform = ConnectionPlatform.layer.pipe(Layer.provide(Runtime.layer));

const layerSnapshotLoader = Layer.mergeAll(
  BoundedThreadSnapshotLoader.layer,
  ShellSnapshotLoader.layer,
  ThreadHistoryController.layer,
  PullRequestDiffLoader.layer,
);

const layerKingsCodeSnapshotLoader = Layer.mergeAll(
  Layer.succeed(ThreadSnapshotLoader, {
    load: () => Effect.succeed({ _tag: "unavailable" as const }),
  }),
  Layer.succeed(ShellSnapshotLoader.ShellSnapshotLoader, {
    load: () => Effect.succeed(Option.none()),
  }),
  ThreadHistoryController.layer,
  layerKingsCodePullRequestDiffLoader,
);

type ConnectionLayerSource =
  | typeof Connection.layer
  | typeof layerSnapshotLoader
  | typeof Runtime.layer
  | typeof ConnectionPlatform.layer
  | typeof BackgroundActivityReporter.layerObserver
  | typeof BackgroundActivityReporter.layer;

const sharedConnectionOptions = {
  environmentThemes: true,
  usageLimitSources: true,
  usageLimitsCommand: true,
} as const;

const layerProvidedClientConnection = layerSnapshotLoader.pipe(
  Layer.provideMerge(Connection.layerWithOptions(sharedConnectionOptions)),
  Layer.provideMerge(
    Layer.mergeAll(
      Runtime.layer,
      layerProvidedConnectionPlatform,
      BackgroundActivityReporter.layerObserver,
    ),
  ),
);

const layerConnection = BackgroundActivityReporter.layer.pipe(
  Layer.provideMerge(layerProvidedClientConnection),
);

const layerKingsCodeBrowserAwareHttpClient = layerRemoteHttpClient(createBrowserAuthAwareFetch());

/**
 * The runtime, with "load earlier" thread history served by the KingsCode adapter and
 * same-origin 401 `auth_invalid` responses handled in daemon-served browser mode.
 */
const layerKingsCodeRuntime = layerKingsCodeHistoryHttpClient.pipe(
  Layer.provideMerge(layerKingsCodeBrowserAwareHttpClient),
  Layer.provideMerge(Runtime.layer),
);

const layerKingsCodeConnection = BackgroundActivityReporter.layer.pipe(
  Layer.provideMerge(
    layerKingsCodeSnapshotLoader.pipe(
      Layer.provideMerge(
        Connection.layerWithOptions(sharedConnectionOptions, createWebKingsCodeRpcSessionLayer()),
      ),
      Layer.provideMerge(
        Layer.mergeAll(
          layerKingsCodeRuntime,
          layerProvidedConnectionPlatform,
          BackgroundActivityReporter.layerObserver,
        ),
      ),
    ),
  ),
);

/**
 * A guest has no session here. Building the connection would open the page origin's environment
 * with whatever cookie this browser holds, plus every environment saved in it, so on the guest
 * page the runtime fails to build and every atom on it keeps its empty value.
 */
const layerForPage = Layer.unwrap(
  Effect.suspend(
    (): Effect.Effect<
      Layer.Layer<Layer.Success<ConnectionLayerSource>, Layer.Error<ConnectionLayerSource>>
    > => {
      if (isGuestPage()) {
        return Effect.die(new Error("The guest page has no environment connection."));
      }
      if (isKingsCodeDaemonActive()) {
        return Effect.succeed(layerKingsCodeConnection);
      }
      return Effect.succeed(layerConnection);
    },
  ),
);

export const connectionAtomRuntime: Atom.AtomRuntime<
  Layer.Success<ConnectionLayerSource>,
  Layer.Error<ConnectionLayerSource>
> = Atom.runtime(layerForPage);
