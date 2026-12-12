// Uses the shared daemon descriptor, bearer exchange and first-frame WebSocket auth.
import {
  DaemonAuthError,
  DaemonRpcError,
  type KingsCodeDaemonClient,
} from "@kingscode/client/daemonClient";
import { daemonTopicStream } from "@kingscode/client/kingsCodeAutomation";
import { loadKingsCodePullRequestDiff } from "@kingscode/client/kingsCodePullRequests";
import {
  createKingsCodeRpcSessionLayer,
  loadKingsCodeThreadHistoryPage,
} from "@kingscode/client/kingsCodeAdapter";
import type { KingsCodePreviewTunnel } from "@kingscode/client/kingsCodePlatformHooks";
import type {
  BotChatsListResult,
  BotChatsNewResult,
  BotEventTriggersListResult,
  BotItemShowResult,
  BotItemsListResult,
  BotListResult,
  BotRunsListResult,
  BotSchedulesListResult,
  GitDiffPreviewParams,
  GitDiffPreviewResult,
  NotificationActResult,
  NotificationListResult,
} from "@kingscode/protocol";
import {
  bootstrapRemoteBearerSession,
  registerRemoteLiveActivityToken,
  registerRemotePushToken,
  unregisterRemoteLiveActivityToken,
  unregisterRemotePushToken,
} from "@t3tools/client-runtime/authorization";
import { BearerConnectionTarget, ConnectionBlockedError } from "@t3tools/client-runtime/connection";
import { fetchRemoteEnvironmentDescriptor } from "@t3tools/client-runtime/environment";
import {
  executeEnvironmentHttpRequest,
  makeEnvironmentHttpApiGroupClient,
  makeEnvironmentHttpApiUrlBuilder,
  RpcSessionFactory,
} from "@t3tools/client-runtime/rpc";
import { resolveAssetUrl } from "@t3tools/client-runtime/state/assets";
import { applyShellStreamEvent } from "@t3tools/client-runtime/state/shell";
import { applyTerminalMetadataStreamEvent } from "@t3tools/client-runtime/state/terminal";
import {
  applyWorkflowRunsUpdate,
  AuthStandardClientScopes,
  DEFAULT_MAX_TERMINAL_BUFFER_BYTES,
  ORCHESTRATION_V2_WS_METHODS,
  WS_METHODS,
  type AuthPushTokenUnregistrationRequest,
  type GitRunStackedActionResult,
  type OrchestrationV2ShellSnapshot,
  type TerminalSummary,
  type ThreadId,
  type VcsStatusResult,
  type WorkflowRunsSnapshot,
} from "@t3tools/contracts";
import { applyGitStatusStreamEvent } from "@t3tools/shared/git";
import { FetchHttpClient, HttpClient } from "effect/http";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { isRunningInExpoGo } from "expo";
import { fetch } from "expo/fetch";
import { Platform } from "react-native";

import { createPreviewProxy } from "./devServerPreview.ts";
import { openNativePreviewTunnel } from "./devServerPreviewNative.ts";
import { readCredential } from "./environmentStorage.ts";
import { mobileKingsCodePlatform } from "./mobileKingsCodePlatform.ts";
import type { PushRegistration } from "./pushAlerts.ts";
import { resolveMobilePairingTarget, RouteUnavailableError, tryRoutes } from "./routes.ts";
import type { PairingInput, RouteDiagnostic } from "./routes.ts";
import type { SavedEnvironment } from "./savedEnvironments.ts";
import { PeerLinkSessionError, sanitizePeerError } from "./watchPeerThread.ts";
import type { ThreadSession } from "./watchThread.ts";

const HTTP_TIMEOUT_MS = 5_000;
const SHELL_TIMEOUT_MS = 15_000;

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

/**
 * Reads the machine's name from the first reachable route without spending the one-time code,
 * so the user can confirm which computer they are pairing with.
 * Throws with every route's failure when none answers.
 */
export async function discoverPairingMachine(input: PairingInput) {
  const { routes } = resolveMobilePairingTarget(input);
  const diagnostics: RouteDiagnostic[] = [];
  const machine = await tryRoutes(
    routes,
    async (url) => ({ label: (await readDescriptor(url)).label, address: url.host }),
    (diagnostic) => diagnostics.push(diagnostic),
  );
  if (!machine) {
    throw new Error(diagnostics.map(({ route, lastError }) => `${route}: ${lastError}`).join("\n"));
  }
  return machine;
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

/** Updates this pairing's native push registration on a verified route. */
export async function updateDaemonPushRegistration(
  environment: SavedEnvironment,
  platform: AuthPushTokenUnregistrationRequest["platform"],
  registration: PushRegistration,
  signal?: AbortSignal,
) {
  return updateDaemonRegistration(
    environment,
    (input) =>
      registration
        ? registerRemotePushToken({ ...input, registration }).pipe(Effect.asVoid)
        : unregisterRemotePushToken({ ...input, platform }).pipe(Effect.asVoid),
    signal,
  );
}

export async function updateDaemonLiveActivityRegistration(
  environment: SavedEnvironment,
  threadId: string,
  activityToken: string | null,
) {
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 15_000);
  try {
    return await updateDaemonRegistration(
      environment,
      (input) =>
        activityToken === null
          ? unregisterRemoteLiveActivityToken({ ...input, threadId })
          : registerRemoteLiveActivityToken({
              ...input,
              registration: { threadId, activityToken },
            }),
      controller.signal,
    );
  } finally {
    clearTimeout(timeout);
  }
}

async function updateDaemonRegistration(
  environment: SavedEnvironment,
  update: (input: {
    readonly httpBaseUrl: string;
    readonly bearerToken: string;
    readonly timeoutMs: number;
  }) => ReturnType<typeof registerRemoteLiveActivityToken>,
  signal?: AbortSignal,
) {
  const bearerToken = await readCredential(environment.id);
  if (!bearerToken) return false;
  const result = await tryRoutes(
    environment.routes,
    async (url) => {
      const descriptor = await readDescriptor(url, signal);
      if (descriptor.environmentId !== environment.id) {
        throw new RouteUnavailableError("This address belongs to a different KingsCode machine.");
      }
      const input = { httpBaseUrl: url.origin, bearerToken, timeoutMs: HTTP_TIMEOUT_MS };
      await Effect.runPromise(update(input).pipe(Effect.provide(httpClient)), { signal });
      return true;
    },
    () => {},
    signal,
  );
  return result === true;
}

/** Opens a bearer RPC session and returns its first shell and thread subscriptions. */
export async function connectDaemonRoute(
  url: URL,
  environment: SavedEnvironment,
  token: string,
  signal: AbortSignal,
  onShell: (snapshot: OrchestrationV2ShellSnapshot) => void,
  onDisconnect: (error: Error) => void,
): Promise<{
  readonly shell: OrchestrationV2ShellSnapshot;
  readonly threadSession: ThreadSession;
}> {
  if (Platform.OS === "android" && isRunningInExpoGo()) {
    throw new RouteUnavailableError(ANDROID_BUILD_REQUIRED);
  }

  const descriptor = await readDescriptor(url, signal);
  if (descriptor.environmentId !== environment.id) {
    throw new RouteUnavailableError("This address belongs to a different KingsCode machine.");
  }
  if (signal.aborted) throw new Error("The connection attempt was cancelled.");

  const wsUrl = new URL("/ws", url);
  wsUrl.protocol = url.protocol === "https:" ? "wss:" : "ws:";

  return new Promise((resolve, reject) => {
    const sessionController = new AbortController();
    const close = () => sessionController.abort();
    signal.addEventListener("abort", close, { once: true });
    const timeout = setTimeout(() => {
      reject(new Error("Timed out synchronizing the daemon thread list."));
      close();
    }, SHELL_TIMEOUT_MS);
    let snapshot: OrchestrationV2ShellSnapshot | undefined;
    let previewTunnel: KingsCodePreviewTunnel | undefined;
    let daemonClient: KingsCodeDaemonClient | undefined;
    const mobileSessionLayer = createKingsCodeRpcSessionLayer({
      ...mobileKingsCodePlatform,
      getDaemonClient(bootstrap) {
        daemonClient = mobileKingsCodePlatform.getDaemonClient(bootstrap);
        return daemonClient;
      },
      onPreviewTunnelAvailable: (tunnel) => {
        previewTunnel = tunnel;
      },
    });

    const runSession = Effect.gen(function* () {
      const factory = yield* RpcSessionFactory;
      const session = yield* factory.connect({
        environmentId: descriptor.environmentId,
        label: environment.label,
        httpBaseUrl: url.origin,
        socketUrl: wsUrl.href,
        httpAuthorization: { _tag: "Bearer", token },
        descriptor,
        target: new BearerConnectionTarget({
          environmentId: descriptor.environmentId,
          connectionId: environment.id,
          label: environment.label,
        }),
      });
      // These daemon-native RPCs use the transport created and disposed by the adapter.
      if (!daemonClient) throw new Error("The machine has no daemon transport.");
      const client: KingsCodeDaemonClient = daemonClient;
      const peerLinksSupported = descriptor.capabilities.kingsCodePeerLinkProtocol === 1;
      const tunnel = previewTunnel;
      const openPreviews = new Set<Promise<{ readonly token: string }>>();
      const closePreviews = new Map<string, Promise<unknown>>();
      function closePreview(token: string) {
        const pending = closePreviews.get(token);
        if (pending) return pending;
        const closing = (tunnel?.close({ token }) ?? Promise.resolve()).finally(() =>
          closePreviews.delete(token),
        );
        closePreviews.set(token, closing);
        return closing;
      }
      // The adapter disposes its socket after this finalizer. Allow pending opens to return
      // their tokens on a graceful shutdown, with a bound for an unresponsive connection.
      yield* Effect.addFinalizer(() =>
        Effect.promise(async () => {
          await Promise.allSettled(
            [...openPreviews].map(async (opening) => closePreview((await opening).token)),
          );
        }).pipe(Effect.timeoutOption("1 second"), Effect.asVoid),
      );
      const threadRemovalListeners = new Set<(threadId: ThreadId) => void>();
      async function runCommand<Result, Failure>(
        command: () => Effect.Effect<Result, Failure>,
        signal?: AbortSignal,
      ) {
        const sessionSignal = sessionController.signal;
        const disconnected = () => new Error("The machine is disconnected.");
        if (sessionSignal.aborted) throw disconnected();
        if (signal?.aborted) throw new Error("The request was cancelled.");
        const request = signal ? new AbortController() : undefined;
        const cancel = () => request?.abort();
        if (signal) {
          signal.addEventListener("abort", cancel, { once: true });
          sessionSignal.addEventListener("abort", cancel, { once: true });
        }
        try {
          return await Effect.runPromise(command(), { signal: request?.signal ?? sessionSignal });
        } catch (error) {
          if (sessionSignal.aborted) throw disconnected();
          throw error;
        } finally {
          signal?.removeEventListener("abort", cancel);
          sessionSignal.removeEventListener("abort", cancel);
        }
      }
      function runSubscription<Event, Failure>(
        stream: Stream.Stream<Event, Failure>,
        onEvent: (event: Event) => void,
        onEnd: (error?: unknown) => void,
      ) {
        const subscription = new AbortController();
        const sessionSignal = sessionController.signal;
        const unsubscribe = () => subscription.abort();
        if (sessionSignal.aborted) return unsubscribe;
        sessionSignal.addEventListener("abort", unsubscribe, { once: true });
        const follow = stream.pipe(Stream.runForEach((event) => Effect.sync(() => onEvent(event))));
        function end(error?: unknown) {
          sessionSignal.removeEventListener("abort", unsubscribe);
          if (!subscription.signal.aborted) onEnd(error);
        }
        void Effect.runPromise(follow, { signal: subscription.signal }).then(end, end);
        return unsubscribe;
      }
      function requestDaemon<Result>(method: string, params: unknown, signal?: AbortSignal) {
        return runCommand(
          () => Effect.tryPromise(() => client.request<Result>(method, params)),
          signal,
        );
      }
      function followDaemonSnapshots<Snapshot>(
        topic: "bots" | "notifications",
        onSnapshot: (snapshot: Snapshot) => void,
        onEnd: () => void,
      ) {
        const read = (payload: unknown) => payload as Snapshot;
        return runSubscription(
          daemonTopicStream({
            client,
            topic,
            method: `${topic}.subscribe`,
            params: {},
            mapSnapshot: read,
            mapUpdate: read,
            fullSnapshotUpdates: true,
          }),
          onSnapshot,
          onEnd,
        );
      }
      async function runPeerCommand<Result, Failure>(
        command: () => Effect.Effect<Result, Failure>,
        fallback: PeerLinkSessionError["code"],
        signal?: AbortSignal,
      ) {
        try {
          return await runCommand(command, signal);
        } catch (error) {
          if (sessionController.signal.aborted) throw new PeerLinkSessionError("disconnected");
          if (signal?.aborted) throw new PeerLinkSessionError("cancelled");
          if (!peerLinksSupported) throw new PeerLinkSessionError("unsupported");
          throw sanitizePeerError(error, fallback);
        }
      }
      const threadSession: ThreadSession = {
        authorizedClients: {
          list: (signal) =>
            runCommand(
              () =>
                session.client[WS_METHODS.subscribeAuthAccess]({}).pipe(
                  Stream.filter((event) => event.type === "snapshot"),
                  Stream.runHead,
                  Effect.flatMap(
                    Option.match({
                      onNone: () => Effect.fail(new Error("The authorized clients stream closed.")),
                      onSome: (event) => Effect.succeed(event.payload.clientSessions),
                    }),
                  ),
                  Effect.timeout(HTTP_TIMEOUT_MS),
                ),
              signal,
            ),
          async revoke(revocation) {
            const headers = { authorization: `Bearer ${token}` };
            if (revocation.kind === "current") {
              if (sessionController.signal.aborted) throw new Error("The machine is disconnected.");
              const logoutUrl = new URL("/api/auth/logout", url).href;
              // Logout kicks this socket before returning. Let the HTTP reply finish independently.
              await Effect.runPromise(
                executeEnvironmentHttpRequest(
                  logoutUrl,
                  HTTP_TIMEOUT_MS,
                  HttpClient.post(logoutUrl, { headers }).pipe(
                    Effect.flatMap(({ status }) =>
                      status === 200 || status === 401
                        ? Effect.void
                        : Effect.fail(new Error("Could not revoke this device.")),
                    ),
                  ),
                ).pipe(Effect.provide(httpClient)),
              );
              return;
            }
            const urls = makeEnvironmentHttpApiUrlBuilder(url.origin).auth;
            await runCommand(() =>
              makeEnvironmentHttpApiGroupClient(url.origin, "auth").pipe(
                Effect.flatMap((client) =>
                  revocation.kind === "single"
                    ? executeEnvironmentHttpRequest(
                        urls.revokeClient(),
                        HTTP_TIMEOUT_MS,
                        client.revokeClient({ headers, payload: revocation.input }),
                      ).pipe(Effect.asVoid)
                    : executeEnvironmentHttpRequest(
                        urls.revokeOtherClients(),
                        HTTP_TIMEOUT_MS,
                        client.revokeOtherClients({ headers }),
                      ).pipe(Effect.asVoid),
                ),
                Effect.provide(httpClient),
              ),
            );
          },
        },
        getThreadTitles: (threadIds, signal) =>
          runCommand(
            () => session.client[ORCHESTRATION_V2_WS_METHODS.getThreadTitles]({ threadIds }),
            signal,
          ),
        peerLinks: {
          supported: peerLinksSupported,
          names: (signal) =>
            runPeerCommand(
              () => session.client[WS_METHODS.peerLinksNames]({}),
              "query_failed",
              signal,
            ),
          subscribeThread: (target, onItems, onEnd) =>
            // Closing the Effect stream makes the adapter unsubscribe on this same socket.
            runSubscription(
              session.client[WS_METHODS.peerLinksSubscribeThread](target).pipe(Stream.chunks),
              onItems,
              (error) =>
                onEnd(
                  peerLinksSupported
                    ? sanitizePeerError(error, "unreachable")
                    : new PeerLinkSessionError("unsupported"),
                ),
            ),
          loadHistory: (input, signal) =>
            runPeerCommand(
              () => session.client[WS_METHODS.peerLinksThreadHistoryPage](input),
              "history_failed",
              signal,
            ),
          getThreadItem: (input, signal) =>
            runPeerCommand(
              () => session.client[WS_METHODS.peerLinksThreadItem](input),
              "unreachable",
              signal,
            ),
        },
        pullRequests: {
          list: (input, signal) =>
            runCommand(() => session.client[WS_METHODS.pullRequestsList](input), signal),
          detail: (input, signal) =>
            runCommand(() => session.client[WS_METHODS.pullRequestsDetail](input), signal),
          summary: (input, signal) =>
            runCommand(() => session.client[WS_METHODS.pullRequestsSummary](input), signal),
          checks: (input, signal) =>
            runCommand(() => session.client[WS_METHODS.pullRequestsChecks](input), signal),
          // Web's diff bridge uses the gh controller registered by this same RPC session.
          diff: (input, signal) =>
            runCommand(
              () =>
                Effect.tryPromise(() =>
                  loadKingsCodePullRequestDiff(input, descriptor.environmentId),
                ),
              signal,
            ),
          subscribeRefreshes: (receive, onEnd) =>
            runSubscription(
              session.client[WS_METHODS.pullRequestsSubscribeRefreshes]({}),
              receive,
              onEnd,
            ),
          resolve: (input, signal) =>
            runCommand(() => session.client[WS_METHODS.gitResolvePullRequest](input), signal),
          prepare: (input) =>
            runCommand(() => session.client[WS_METHODS.gitPreparePullRequestThread](input)),
          getServerConfig: () => runCommand(() => session.initialConfig),
        },
        subscribe(threadId, onItems, onEnd) {
          const subscription = new AbortController();
          const sessionSignal = sessionController.signal;
          const unsubscribe = () => subscription.abort();
          if (sessionSignal.aborted) return unsubscribe;
          const threadRemoved = (removedId: ThreadId) => {
            if (removedId !== threadId || subscription.signal.aborted) return;
            unsubscribe();
            onEnd("missing");
          };
          threadRemovalListeners.add(threadRemoved);
          sessionSignal.addEventListener("abort", unsubscribe, { once: true });
          const followThread = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId,
            acceptBoundedSnapshot: true,
            requestCompletionMarker: true,
          }).pipe(Stream.runForEachArray((items) => Effect.sync(() => onItems(items))));
          void Effect.runPromise(followThread, { signal: subscription.signal })
            .then(
              () => {
                if (!subscription.signal.aborted) onEnd("error");
              },
              (error: unknown) => {
                if (!subscription.signal.aborted) {
                  onEnd(
                    error instanceof DaemonRpcError && error.code === "not_found"
                      ? "missing"
                      : "error",
                  );
                }
              },
            )
            .finally(() => {
              threadRemovalListeners.delete(threadRemoved);
              sessionSignal.removeEventListener("abort", unsubscribe);
            });
          return unsubscribe;
        },
        loadHistory: (threadId, cursor) =>
          // This is the loader behind web's history HTTP layer. It pages on this socket.
          loadKingsCodeThreadHistoryPage({ threadId, cursor, httpBaseUrl: url.origin }),
        dispatch: (command) =>
          runCommand(() =>
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand](command).pipe(
              Effect.asVoid,
            ),
          ),
        forceStopThread: (input) =>
          runCommand(() => session.client[ORCHESTRATION_V2_WS_METHODS.forceStopThread](input)),
        subscribePromptSuggestion: (threadId, onSuggestion) =>
          runSubscription(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribePromptSuggestion]({ threadId }),
            onSuggestion,
            // A suggestion is optional; its stream ending just leaves none offered.
            () => {},
          ),
        subscribeServerConfig: (onConfig, onEnd) =>
          runSubscription(
            session.subscribeServerConfig().pipe(Stream.mapEffect(() => session.initialConfig)),
            onConfig,
            () => onEnd?.(),
          ),
        bots: {
          subscribe: (onSnapshot, onEnd) =>
            followDaemonSnapshots<BotListResult>("bots", onSnapshot, onEnd),
          readSummary: async (id, limit, signal) => {
            const [runs, items, schedules, triggers] = await Promise.all([
              requestDaemon<BotRunsListResult>("bots.runs.list", { id, limit }, signal),
              requestDaemon<BotItemsListResult>("bots.items.list", { id }, signal),
              requestDaemon<BotSchedulesListResult>("bots.schedules.list", { id }, signal),
              requestDaemon<BotEventTriggersListResult>("bots.eventTriggers.list", { id }, signal),
            ]);
            return {
              runs: runs.runs,
              items: items.items,
              schedules: schedules.schedules,
              triggers: triggers.triggers,
            };
          },
          listChats: (id, signal) =>
            requestDaemon<BotChatsListResult>("bots.chats.list", { id }, signal),
          startChat: async (id) =>
            (await requestDaemon<BotChatsNewResult>("bots.chats.new", { id })).thread.id,
          showItem: (id, signal) =>
            requestDaemon<BotItemShowResult>("bots.items.show", { id }, signal),
          answerItem: async (id, answer) => {
            await requestDaemon("bots.items.answer", { id, answer });
          },
        },
        notifications: {
          subscribe: (onSnapshot, onEnd) =>
            followDaemonSnapshots<NotificationListResult>("notifications", onSnapshot, onEnd),
          markRead: async (ids) => {
            await requestDaemon("notifications.markRead", { ids });
          },
          act: (id, actionIndex) =>
            requestDaemon<NotificationActResult>("notifications.act", { id, actionIndex }),
        },
        automations: {
          subscribeScheduledTasks: (onSnapshot, onEnd) =>
            runSubscription(
              session.client[WS_METHODS.scheduledTasksSubscribe]({}),
              onSnapshot,
              onEnd,
            ),
          subscribeWorkflows: (onSnapshot, onEnd) =>
            runSubscription(
              session.client[WS_METHODS.workflowsSubscribe]({ changes: true }).pipe(
                Stream.mapAccum(
                  (): WorkflowRunsSnapshot | undefined => undefined,
                  (snapshot, update) => {
                    const next = applyWorkflowRunsUpdate(snapshot, update);
                    return [next, [next]] as const;
                  },
                ),
              ),
              onSnapshot,
              onEnd,
            ),
          setScheduledTaskEnabled: (input) =>
            runCommand(() => session.client[WS_METHODS.scheduledTasksSetEnabled](input)),
          runScheduledTaskNow: (input) =>
            runCommand(() => session.client[WS_METHODS.scheduledTasksRunNow](input)),
          getWorkflowRun: (runId, signal) =>
            runCommand(() => session.client[WS_METHODS.workflowsGet]({ runId }), signal),
        },
        refreshUsageProviders: () =>
          runCommand(() =>
            session.client[WS_METHODS.serverRefreshProviders]({}).pipe(Effect.asVoid),
          ),
        async getHostResources(signal) {
          try {
            return await runCommand(
              () =>
                session.client[WS_METHODS.serverGetHostResources]({}).pipe(
                  Effect.timeout("5 seconds"),
                ),
              signal,
            );
          } catch (error) {
            if (
              error instanceof DaemonRpcError &&
              (error.code === "method_not_found" || error.code === "forbidden")
            )
              return null;
            throw error;
          }
        },
        refreshComposerProviders: (input) =>
          runCommand(() =>
            session.client[WS_METHODS.serverRefreshProviders](input).pipe(Effect.asVoid),
          ),
        async createAttachmentUpload(input) {
          const { attachmentId, relativeUrl } = await runCommand(() =>
            session.client[WS_METHODS.attachmentsCreateUploadUrl](input),
          );
          const uploadUrl = resolveAssetUrl(url.origin, relativeUrl);
          if (!uploadUrl || new URL(uploadUrl).origin !== url.origin) {
            await this.deleteAttachmentUpload(attachmentId).catch(() => {});
            throw new Error("The machine returned an invalid attachment upload URL.");
          }
          return { attachmentId, uploadUrl };
        },
        deleteAttachmentUpload: (attachmentId) =>
          runCommand(() =>
            session.client[WS_METHODS.attachmentsDelete]({ attachmentId }).pipe(Effect.asVoid),
          ),
        launchThread: (input) =>
          runCommand(() => session.client[ORCHESTRATION_V2_WS_METHODS.launchThread](input)),
        answerSecret: (input) =>
          runCommand(() =>
            session.client[WS_METHODS.secretsAnswerRequest](input).pipe(Effect.asVoid),
          ),
        listEntries: (input, signal) =>
          Effect.runPromise(session.client[WS_METHODS.projectsListEntries](input), { signal }),
        searchEntries: (input, signal) =>
          Effect.runPromise(session.client[WS_METHODS.projectsSearchEntries](input), { signal }),
        readFile: (input, signal) =>
          Effect.runPromise(session.client[WS_METHODS.projectsReadFile](input), { signal }),
        getFullThreadDiff: (input, signal) =>
          Effect.runPromise(session.client[ORCHESTRATION_V2_WS_METHODS.getFullThreadDiff](input), {
            signal,
          }),
        createAssetUrl: async (input, signal) => {
          const { relativeUrl } = await Effect.runPromise(
            session.client[WS_METHODS.assetsCreateUrl](input),
            { signal },
          );
          return new URL(relativeUrl, url.origin).toString();
        },
        getTurnDiff: (input, signal) =>
          Effect.runPromise(session.client[ORCHESTRATION_V2_WS_METHODS.getTurnDiff](input), {
            signal,
          }),
        subscribeGitStatus(cwd, onStatus, onError) {
          let status: VcsStatusResult | null = null;
          return runSubscription(
            session.client[WS_METHODS.subscribeVcsStatus]({ cwd }),
            (event) => {
              status = applyGitStatusStreamEvent(status, event);
              onStatus(status);
            },
            onError,
          );
        },
        runGitAction(input, onProgress) {
          let result: GitRunStackedActionResult | undefined;
          return runCommand(() =>
            session.client[WS_METHODS.gitRunStackedAction](input).pipe(
              Stream.runForEach((event) =>
                Effect.sync(() => onProgress(event)).pipe(
                  Effect.andThen(() => {
                    if (event.kind === "action_finished") result = event.result;
                    if (event.kind !== "action_failed") return Effect.void;
                    const detail =
                      event.reason === "timeout"
                        ? `${event.message} The action may still finish on the machine.`
                        : event.message;
                    return Effect.fail(new Error(detail));
                  }),
                ),
              ),
              Effect.flatMap(() =>
                result
                  ? Effect.succeed(result)
                  : Effect.fail(new Error("Git action ended without a result.")),
              ),
            ),
          );
        },
        pull: (cwd) => runCommand(() => session.client[WS_METHODS.vcsPull]({ cwd })),
        listRefs: (input) => runCommand(() => session.client[WS_METHODS.vcsListRefs](input)),
        switchRef: (input) => runCommand(() => session.client[WS_METHODS.vcsSwitchRef](input)),
        createRef: (input) => runCommand(() => session.client[WS_METHODS.vcsCreateRef](input)),
        readWorkingTreeFileDiff: (cwd, path, signal) => {
          const params: GitDiffPreviewParams = {
            cwd,
            sourceKind: "working-tree",
            file: { path, previousPath: null, sourceKind: "working-tree" },
          };
          return requestDaemon<GitDiffPreviewResult>("git.diff_preview", params, signal);
        },
        stageGitHunk: async (input) => {
          await requestDaemon("git.stage_hunk", input);
        },
        listTerminals(threadId, onList, onError) {
          let terminals: readonly TerminalSummary[] = [];
          let hasSnapshot = false;
          return runSubscription(
            session.client[WS_METHODS.subscribeTerminalMetadata]({}),
            (event) => {
              if (
                event.type !== "snapshot" &&
                (!hasSnapshot ||
                  (event.type === "remove" ? event.threadId : event.terminal.threadId) !== threadId)
              )
                return;
              terminals = applyTerminalMetadataStreamEvent(terminals, event);
              if (event.type === "snapshot") {
                hasSnapshot = true;
                terminals = terminals.filter((terminal) => terminal.threadId === threadId);
              }
              onList(terminals);
            },
            onError,
          );
        },
        openTerminal: (input) => runCommand(() => session.client[WS_METHODS.terminalOpen](input)),
        attachTerminal: (input, onEvent, onError) =>
          runSubscription(
            session.client[WS_METHODS.terminalAttach]({
              ...input,
              maxHistoryBytes: DEFAULT_MAX_TERMINAL_BUFFER_BYTES,
              supportsSnapshotSequenceState: true,
              binaryOutput: true,
            }),
            onEvent,
            onError,
          ),
        writeTerminal: (input) => runCommand(() => session.client[WS_METHODS.terminalWrite](input)),
        resizeTerminal: (input) =>
          runCommand(() => session.client[WS_METHODS.terminalResize](input)),
        closeTerminal: (input) => runCommand(() => session.client[WS_METHODS.terminalClose](input)),
        subscribeDevServers: (onServers, onError) =>
          runSubscription(
            session.client[WS_METHODS.subscribeDiscoveredLocalServers]({}),
            ({ servers }) => onServers(servers),
            onError,
          ),
        async openPreviewTunnel(input, useNativeRelay = false) {
          if (!tunnel || sessionController.signal.aborted)
            throw new Error("The machine is disconnected.");
          // Keep the open reply observable after screen cleanup so its token can be released.
          const opening = tunnel.open(input);
          openPreviews.add(opening);
          let previewToken: string | undefined;
          try {
            const result = await opening;
            previewToken = result.token;
            const pathProxy = createPreviewProxy(url.origin, result.proxyPath);
            if (!pathProxy) throw new Error("The preview address is unavailable.");
            // A native loopback relay serves the dev server from its root, so absolute asset
            // paths and hot reload work. Builds without it keep the path proxy.
            const relay = useNativeRelay
              ? await openNativePreviewTunnel({
                  httpBaseUrl: url.origin,
                  bearerToken: token,
                  tunnelPath: result.tunnelPath,
                  signal: sessionController.signal,
                })
              : null;
            if (sessionController.signal.aborted) {
              await relay?.close();
              throw new Error("The machine is disconnected.");
            }
            return {
              proxy: relay?.proxy ?? pathProxy,
              async close() {
                await relay?.close();
                await closePreview(result.token).then(() => openPreviews.delete(opening));
              },
            };
          } catch (error) {
            if (previewToken) await closePreview(previewToken).catch(() => undefined);
            openPreviews.delete(opening);
            throw error;
          }
        },
      };
      const followShell = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
        Stream.runForEachArray((items) =>
          Effect.sync(() => {
            const previous = snapshot;
            for (const item of items) {
              if (item.kind === "snapshot") snapshot = item.snapshot;
              else if (snapshot && "sequence" in item) {
                // KingsCode announces deletion on the shell, even with a detail stream open.
                if (item.kind === "thread.removed" && item.sequence > snapshot.snapshotSequence) {
                  for (const listener of threadRemovalListeners) listener(item.threadId);
                }
                snapshot = applyShellStreamEvent(snapshot, item);
              }
            }
            if (!snapshot || snapshot === previous) return;
            if (previous) onShell(snapshot);
            else {
              clearTimeout(timeout);
              resolve({ shell: snapshot, threadSession });
            }
          }),
        ),
        Effect.andThen(Effect.fail(new RouteUnavailableError("The daemon thread stream closed."))),
      );
      return yield* Effect.raceFirst(session.closed, followShell);
    }).pipe(Effect.provide(mobileSessionLayer), Effect.scoped);

    void Effect.runPromise(runSession, { signal: sessionController.signal }).catch(
      (error: unknown) => {
        clearTimeout(timeout);
        signal.removeEventListener("abort", close);
        close();
        const failure =
          error instanceof ConnectionBlockedError && error.reason === "authentication"
            ? new DaemonAuthError(error.message)
            : error instanceof Error
              ? error
              : new Error("Could not synchronize the daemon thread list.");
        if (!snapshot) reject(failure);
        else if (!signal.aborted) onDisconnect(failure);
      },
    );
  });
}
