import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import {
  DEFAULT_SERVER_SETTINGS,
  EditorId,
  EnvironmentId,
  MessageId,
  NodeId,
  ORCHESTRATION_V2_WS_METHODS,
  OrchestrationV2Checkpoint,
  OrchestrationV2CheckpointScope,
  OrchestrationV2ProviderThread,
  OrchestrationV2ProviderTurn,
  OrchestrationV2ThreadHistoryPage,
  ProviderAuthState,
  ProviderDriverKind,
  ProviderInstallState,
  PreviewInvalidUrlError,
  ProviderInstanceId,
  ProjectId,
  ServerProvider,
  ThreadId,
  TurnItemId,
  WS_METHODS,
  type GitActionProgressEvent,
  type OrchestrationMessageContext,
  type OrchestrationV2Command,
  type OrchestrationV2ThreadStreamItem,
  type ProviderInstanceConfig,
  type ProviderInstanceEnvironmentVariable,
  type ServerSettings,
} from "@t3tools/contracts";
import {
  deriveLatestContextWindowSnapshot,
  latestProviderTurnTokenUsage,
} from "@t3tools/client-runtime/state/context-window";
import { tokenizeCliArgs } from "@t3tools/shared/cliArgs";
import { derivePendingBackgroundWork } from "@t3tools/shared/orchestrationV2PendingBackgroundWork";
import { projectComposerContextForProvider } from "@t3tools/shared/composerContextReferences";
import {
  BearerConnectionTarget,
  ConnectionTransientError,
  PrimaryConnectionTarget,
  SshConnectionProfile,
  SshConnectionTarget,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory, type WsRpcProtocolClient } from "@t3tools/client-runtime/rpc";
import { presentThreadShell } from "@t3tools/client-runtime/state/models";
import {
  deriveLatestThreadRun,
  deriveThreadStructureRuntime,
} from "@t3tools/client-runtime/state/thread-execution";
import { asLaunchingThread, isThreadWorking } from "@t3tools/client-runtime/state/thread-inbox";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import { followLinkedThread } from "@t3tools/client-runtime/linked-thread";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import type {
  AgentInstall,
  AgentLogin,
  AgentProbe,
  AppSettings,
  EnvHealth,
  Project,
  SystemInfo,
  SystemSettingsGetResult,
  SystemUiSettingsGetResult,
  Thread,
  ThreadEventRecord,
  ThreadsSubscribeResult,
  Turn,
} from "@kingscode/protocol";

import { resolveSidebarRowStatus } from "../components/Sidebar.logic";
import { environmentCatalog } from "../connection/catalog";
import { parsePrimaryBearerTokenOption } from "../connection/platform";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { providerErrorPresentation } from "../session-logic";
import { setKingsCodeBrowserDaemonMode } from "./daemonBootstrap";
import { DaemonRpcError } from "./daemonClient";
import type {
  DaemonConnectionState,
  GlobalThreadsCallbacks,
  KingsCodeDaemonClient,
  ThreadSubscriptionCallbacks,
} from "./daemonClient";
import {
  agentIdForInstanceId,
  applyProviderInstanceMutationToAgents,
  buildThreadProjection,
  continuationDispatchText,
  createKingsCodeRpcSessionLayer,
  decodeUsageSummary,
  formatLaunchArgs,
  getCachedKingsCodeEnvHealth,
  isUntouchedDaemonDefaultInstance,
  loadKingsCodeThreadHistoryPage,
  kingsCodeAuthenticatedSessionState,
  kingsCodeProviderSessions,
  mapProjectToShell,
  MANUAL_CONTINUATION_PROMPT,
  mapSystemToServerConfig,
  mapThreadToShell,
  mapThreadUsageLimit,
  mergeAgentProbe,
  modelsForAgent,
  providerInstanceOverlay,
  providerInstancesFromAgents,
  instanceIdForAgentId,
  resolveCommitMessageWriter,
  resolveTextGenerationAgent,
  subscribeKingsCodeEnvHealth,
  usageLimitsFromProbe,
  idleCompactionFieldOf,
} from "./kingsCodeAdapter";
import {
  registerRollbackConfirmationOverride,
  RollbackConfirmationRequiredError,
  unwrapRollbackConfirmationError,
} from "./rollbackConfirmation";

const TEST_ENVIRONMENT_ID = EnvironmentId.make("11111111-1111-4111-8111-111111111111");

function sampleSystemInfo(): SystemInfo {
  return {
    environmentId: TEST_ENVIRONMENT_ID,
    appName: "KingsCode",
    version: "0.1.0",
    os: "macos",
    arch: "aarch64",
    protocolVersion: 1,
    dataDir: "/Users/test/Library/Application Support/KingsCode",
  };
}

function sampleEnvHealth(): EnvHealth {
  return {
    loginShell: "/bin/zsh",
    fromCache: false,
    refreshedAtMs: 1_700_000_000_000,
    git: {
      name: "git",
      command: "git",
      found: true,
      path: "/usr/bin/git",
      version: "2.44.0",
      meetsMinimum: true,
      error: null,
    },
    claude: {
      name: "Claude Code",
      command: "claude",
      found: true,
      path: "/usr/local/bin/claude",
      version: "1.2.3",
      meetsMinimum: true,
      error: null,
    },
    gh: {
      name: "GitHub CLI",
      command: "gh",
      found: false,
      path: null,
      version: null,
      meetsMinimum: false,
      error: "not found",
    },
    node: {
      name: "Node.js",
      command: "node",
      found: true,
      path: "/opt/homebrew/bin/node",
      version: "22.12.0",
      meetsMinimum: true,
      error: null,
    },
    acpAgents: [
      {
        name: "OpenCode (ACP)",
        command: "opencode",
        found: true,
        path: "/opt/homebrew/bin/opencode",
        version: "0.4.0",
        meetsMinimum: true,
        error: null,
      },
      {
        name: "Codex (ACP)",
        command: "codex-acp",
        found: false,
        path: null,
        version: null,
        meetsMinimum: false,
        error: "not found",
      },
      {
        name: "Antigravity (ACP)",
        command: "agy",
        found: true,
        path: "/Users/me/.local/bin/agy",
        version: "1.5.13",
        meetsMinimum: true,
        error: null,
      },
    ],
    configuredAgents: [
      {
        id: "opencode",
        displayName: "OpenCode (ACP)",
        command: "opencode",
        args: ["acp"],
        defaultModel: "opencode-acp",
        enabled: true,
        provider: "acp",
        env: [],
      },
      {
        id: "claude-code",
        displayName: "Claude Code",
        command: "claude",
        args: [],
        defaultModel: "default",
        enabled: true,
        provider: "claude_code",
        env: [],
      },
      // The daemon's Claude default before native Claude Code; saved settings may still hold it.
      {
        id: "claude-agent-acp",
        displayName: "Claude Code (ACP)",
        command: "claude-agent-acp",
        args: [],
        defaultModel: "claude-sonnet-4-5",
        enabled: true,
        provider: "acp",
        env: [],
      },
      {
        id: "codex-acp",
        displayName: "Codex (ACP)",
        command: "codex-acp",
        args: [],
        defaultModel: null,
        enabled: true,
        provider: "acp",
        env: [],
      },
      {
        id: "antigravity-acp",
        displayName: "Antigravity (ACP)",
        command: "agy",
        args: ["acp"],
        defaultModel: null,
        enabled: true,
        provider: "acp",
        env: [],
      },
    ],
    anthropicApiKeySet: true,
    anthropicBaseUrl: null,
    warnings: ["ANTHROPIC_API_KEY is set"],
    claudeSettingsSources: [],
  };
}

function sampleAppSettings(): AppSettings {
  return {
    defaultAgentId: "opencode",
    worktreesDir: null,
    acpAgents: sampleEnvHealth().configuredAgents,
  };
}

function preparedKingsCodeConnection(): PreparedConnection {
  return {
    environmentId: TEST_ENVIRONMENT_ID,
    label: "KingsCode Local",
    httpBaseUrl: "http://127.0.0.1:43123",
    socketUrl: "ws://127.0.0.1:43123/ws",
    httpAuthorization: null,
    target: PrimaryConnectionTarget.make({
      environmentId: TEST_ENVIRONMENT_ID,
      label: "KingsCode Local",
      httpBaseUrl: "http://127.0.0.1:43123",
      wsBaseUrl: "ws://127.0.0.1:43123/ws",
    }),
  };
}

describe("KingsCode peer link RPCs", () => {
  const environmentId = EnvironmentId.make("peer");
  const threadId = ThreadId.make("thread-paged");
  const target = { environmentId, threadId };
  const peerUrl = "https://peer.example";
  const linkedAt = "2026-11-01T00:00:00.000Z";
  const expiresAt = "2099-01-01T00:00:00.000Z";
  const rawLink = {
    environmentId,
    label: "Peer",
    urls: [peerUrl],
    access: "read-only",
    linkedAt,
    expiresAt,
    lastReachedAt: null,
    lastError: null,
  } as const;

  const thread: Thread = {
    id: "thread-paged",
    projectId: "proj-paged",
    title: "Paged",
    provider: "acp",
    providerAgentId: "opencode",
    model: "opencode-acp",
    providerSessionId: "sess-paged",
    workspaceMode: "local",
    runtimeMode: "approval-required",
    interactionMode: "default",
    branch: null,
    baseRef: null,
    worktreePath: null,
    status: "idle",
    archived: false,
    sideChat: false,
    lastSeq: 4,
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_020_000,
    latestTurnId: null,
    latestTurnStatus: null,
    latestTurnStartedAtMs: null,
    latestTurnFinishedAtMs: null,
  };
  const makeTurn = (index: number): Turn => ({
    id: `turn-${index}`,
    threadId: "thread-paged",
    turnIndex: index,
    status: "completed",
    headSha: null,
    preTurnCommitSha: null,
    preTurnIndexSha: null,
    preTurnRef: null,
    postTurnCommitSha: null,
    postTurnRef: null,
    inputTokens: null,
    outputTokens: null,
    contextUsedTokens: null,
    contextWindowTokens: null,
    costUsd: null,
    startedAtMs: 1_700_000_000_000 + index * 1000,
    finishedAtMs: 1_700_000_000_500 + index * 1000,
    checkpointStatus: null,
    checkpointWarning: null,
    checkpointFiles: [],
  });
  const userMessage = (index: number, seq: number): ThreadEventRecord => ({
    threadId: "thread-paged",
    seq,
    turnId: `turn-${index}`,
    createdAtMs: 1_700_000_000_000 + index * 1000,
    event: {
      kind: "user_message",
      thread_id: "thread-paged",
      turn_id: `turn-${index}`,
      message_id: `message-${index}`,
      text: `turn ${index}`,
      attachments: [],
    },
  });

  const snapshot = {
    thread,
    turns: [makeTurn(1), makeTurn(2)],
    events: [userMessage(2, 2)],
    inFlight: { messages: [], pendingApprovals: [] },
    lastReplayedSeq: 2,
    historyStartTurnIndex: 2,
  };
  const threadHistory = {
    thread,
    turns: snapshot.turns,
    events: [userMessage(1, 1)],
    snapshotSequence: 3,
    historyStartTurnIndex: null,
  };
  const descriptor = mapSystemToServerConfig(
    sampleSystemInfo(),
    sampleEnvHealth(),
    sampleAppSettings(),
  ).environment;
  const connection = (supportsLinks: boolean): PreparedConnection => ({
    ...preparedKingsCodeConnection(),
    descriptor: {
      ...descriptor,
      capabilities: supportsLinks
        ? { ...descriptor.capabilities, kingsCodePeerLinkProtocol: 1, peerLinkPairingCodes: true }
        : descriptor.capabilities,
    },
  });

  function mockPeer(onRequest: (method: string, params: unknown) => unknown) {
    const topics = new Map<string, (payload: unknown) => void>();
    const call = vi.fn(onRequest);
    const client = {
      ensureConnected: async () => undefined,
      onConnectionStateChange: (listener: (state: DaemonConnectionState) => void) => {
        listener("connected");
        return () => undefined;
      },
      subscribeTopic: (topic: string, listener: (payload: unknown) => void) => {
        topics.set(topic, listener);
        return () => topics.delete(topic);
      },
      request: async (method: string, params: unknown) => {
        if (method === "system.info") return sampleSystemInfo();
        if (method === "system.env_health") return sampleEnvHealth();
        if (method === "system.settings_get") return { settings: sampleAppSettings() };
        if (method === "system.ui_settings_get") return { settings: null };
        if (method === "system.keybindings_get") return { rules: [] };
        if (method.startsWith("peerLinks.")) return call(method, params);
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;
    return { client, topics, call };
  }

  const requestId = "request-1";
  const turnItemId = TurnItemId.make(`item-peer-link-${requestId}`);
  const record = (seq: number, event: ThreadEventRecord["event"]): ThreadEventRecord => ({
    threadId,
    seq,
    turnId: "turn-2",
    createdAtMs: thread.createdAtMs + seq,
    event,
  });
  const ids = { thread_id: threadId, turn_id: "turn-2" };
  const requestEvents = [
    record(3, {
      kind: "user_input_requested",
      ...ids,
      request_id: requestId,
      message: "Read the build logs",
      requested_schema: {
        kind: "kingscode.peer-link",
        reason: "Read the build logs",
        requestedAccess: "read-only",
      },
    }),
    record(4, {
      kind: "user_input_resolved",
      ...ids,
      request_id: requestId,
      status: "answered",
      content: {
        linkStatus: "linked",
        linkedEnvironmentId: environmentId,
        linkedLabel: "Peer",
        linkedAccess: "read-only",
      },
    }),
  ];

  it("dispatches the nine unary RPCs and decodes dates, item detail, and request outcomes", async () => {
    const toolEvents = [
      record(5, {
        kind: "tool_call_started",
        ...ids,
        call_id: "call-1",
        title: "Show logs",
        tool_kind: "execute",
        raw_input: null,
      }),
      record(6, {
        kind: "tool_call_finished",
        ...ids,
        call_id: "call-1",
        status: "completed",
        output: "preview",
        raw_output: null,
      }),
    ];
    const peer = mockPeer((method, input) => {
      switch (method) {
        case "peerLinks.list":
          return { links: [{ ...rawLink, status: "reachable" }] };
        case "peerLinks.names":
          return { links: [{ environmentId, label: "Peer" }] };
        case "peerLinks.link":
          return rawLink;
        case "peerLinks.unlink":
          return { removed: true, endedThere: true };
        case "peerLinks.answerRequest":
          return null;
        case "peerLinks.pairClient":
          return {
            type: "credential",
            environmentId,
            label: "Peer",
            urls: [peerUrl],
            credential: "fixture",
            expiresAt,
          };
        case "peerLinks.pairLink":
          return {
            type: "unsupported",
            environmentId,
            label: "Peer",
            urls: [peerUrl],
            reason: "link_access",
          };
        case "peerLinks.threadHistoryPage":
          return threadHistory;
        case "peerLinks.threadItem":
          return {
            snapshot: {
              ...snapshot,
              events: [...snapshot.events, ...requestEvents, ...toolEvents],
            },
            toolOutput:
              (input as { itemId: string }).itemId === "item-tool-call-1"
                ? { found: true, output: "Full tool log", rawOutput: null }
                : null,
          };
        default:
          throw new Error(method);
      }
    });
    const created = {
      url: peerUrl,
      alternateUrls: ["https://alternate.example"],
      pairingCode: "fixture",
      access: "read-only",
      expectedEnvironmentId: environmentId,
    } as const;
    const historyInput = { ...target, cursor: "turns-before:2" };
    const toolInput = { ...target, itemId: TurnItemId.make("item-tool-call-1"), revision: "6" };
    const requestInput = { ...target, itemId: turnItemId };
    const pairLinkInput = { environmentId, access: "read-only" } as const;
    const answer = {
      threadId,
      turnItemId,
      answer: { type: "use-existing", environmentId },
    } as const;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* (yield* RpcSessionFactory).connect(connection(true));
          const { client } = session;
          expect((yield* session.initialConfig).environment.capabilities).toMatchObject({
            kingsCodePeerLinkProtocol: 1,
            peerLinks: true,
            peerLinkPairingCodes: true,
          });
          const listed = yield* client[WS_METHODS.peerLinksList]({});
          expect(listed.links[0]?.status).toBe("reachable");
          expect(DateTime.formatIso(listed.links[0]!.expiresAt)).toBe(expiresAt);
          expect(yield* client[WS_METHODS.peerLinksNames]({})).toEqual({
            links: [{ environmentId, label: "Peer" }],
          });
          expect(
            DateTime.formatIso((yield* client[WS_METHODS.peerLinksLink](created)).linkedAt),
          ).toBe(linkedAt);
          expect(yield* client[WS_METHODS.peerLinksUnlink]({ environmentId })).toEqual({
            removed: true,
            endedThere: true,
          });
          const pairing = yield* client[WS_METHODS.peerLinksPairClient]({ environmentId });
          expect(pairing.type === "credential" && DateTime.formatIso(pairing.expiresAt)).toBe(
            expiresAt,
          );
          expect(yield* client[WS_METHODS.peerLinksPairLink](pairLinkInput)).toMatchObject({
            type: "unsupported",
            reason: "link_access",
          });
          const history = yield* client[WS_METHODS.peerLinksThreadHistoryPage](historyInput);
          expect(history).toMatchObject({
            snapshotSequence: 3,
            nextCursor: null,
            hasMoreHistory: false,
          });
          expect(history.items.map(({ item }) => item.type)).toContain("user_message");
          expect((yield* client[WS_METHODS.peerLinksThreadItem](toolInput)).item).toMatchObject({
            output: "Full tool log",
          });
          expect((yield* client[WS_METHODS.peerLinksThreadItem](requestInput)).item).toMatchObject({
            type: "link_request",
            reason: "Read the build logs",
            linkStatus: "linked",
            linkedEnvironmentId: environmentId,
          });
          expect(yield* client[WS_METHODS.peerLinksAnswerRequest](answer)).toBeUndefined();
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(peer.client))),
    );

    expect(peer.call.mock.calls).toEqual([
      ["peerLinks.list", {}],
      ["peerLinks.names", {}],
      ["peerLinks.link", created],
      ["peerLinks.unlink", { environmentId }],
      ["peerLinks.pairClient", { environmentId }],
      ["peerLinks.pairLink", pairLinkInput],
      ["peerLinks.threadHistoryPage", historyInput],
      ["peerLinks.threadItem", toolInput],
      ["peerLinks.threadItem", requestInput],
      ["peerLinks.answerRequest", answer],
    ]);
  });

  it("streams snapshots and live changes with older history retained until revocation", async () => {
    const peer = mockPeer((method, input) => {
      if (method === "peerLinks.subscribeThread") {
        expect(input).toMatchObject(target);
        expect(
          peer.topics.has(`peer-thread:${(input as { subscriptionId: string }).subscriptionId}`),
        ).toBe(true);
        return { snapshot };
      }
      if (method === "peerLinks.threadHistoryPage") return threadHistory;
      if (method === "peerLinks.unsubscribeThread") return { unsubscribed: true };
      throw new Error(method);
    });
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { client } = yield* (yield* RpcSessionFactory).connect(connection(true));
          const views =
            yield* Queue.unbounded<
              import("@t3tools/client-runtime/linked-thread").LinkedThreadView
            >();
          const following = yield* followLinkedThread({
            items: client[WS_METHODS.peerLinksSubscribeThread](target),
            historyPage: (cursor) =>
              client[WS_METHODS.peerLinksThreadHistoryPage]({ ...target, cursor }),
          }).pipe(
            Stream.runForEach((view) => Queue.offer(views, view)),
            Effect.flip,
            Effect.forkChild,
          );
          const opened = yield* Queue.take(views);
          expect(opened.thread.historyCursor).toBe("turns-before:2");
          opened.loadEarlier();
          let latest = yield* Queue.take(views);
          while (latest.thread.historyCursor !== null) latest = yield* Queue.take(views);
          const push = [...peer.topics.values()][0]!;
          push({
            kind: "durable",
            record: {
              ...userMessage(2, 3),
              event: { kind: "thread_updated", thread: { ...thread, title: "Live title" } },
            },
          });
          push({
            kind: "delta",
            delta: {
              kind: "text_delta",
              thread_id: threadId,
              turn_id: "turn-2",
              message_id: "live",
              content_index: 0,
              offset: 0,
              text: "Live preview",
            },
          });
          for (const request of requestEvents) {
            push({ kind: "durable", record: { ...request, seq: request.seq + 1 } });
          }
          while (latest.thread.projection?.thread.title !== "Live title")
            latest = yield* Queue.take(views);
          expect(latest.thread.historyCursor).toBeNull();
          expect(latest.thread.projection?.visibleTurnItems.map((row) => row.item)).toEqual(
            expect.arrayContaining([
              expect.objectContaining({ type: "user_message", messageId: "message-1" }),
              expect.objectContaining({ type: "assistant_message", messageId: "live" }),
              expect.objectContaining({
                type: "link_request",
                linkStatus: "linked",
                linkedEnvironmentId: environmentId,
              }),
            ]),
          );
          push({
            kind: "error",
            error: { reason: "rejected", label: "Peer", message: "The link was revoked." },
          });
          expect(yield* Fiber.join(following)).toMatchObject({
            _tag: "PeerLinkThreadReadError",
            reason: "rejected",
            label: "Peer",
          });
        }),
      ).pipe(
        Effect.provide(createKingsCodeRpcSessionLayer(peer.client)),
        Effect.timeout("2 seconds"),
      ),
    );
    expect(peer.topics.size).toBe(0);
    const subscribe = peer.call.mock.calls.find(
      ([method]) => method === "peerLinks.subscribeThread",
    );
    expect(subscribe).toBeDefined();
    expect(peer.call).toHaveBeenCalledWith("peerLinks.unsubscribeThread", {
      subscriptionId: (subscribe?.[1] as { subscriptionId: string } | undefined)?.subscriptionId,
    });
  });

  it("releases the topic even if the consumer leaves before the first snapshot reply", async () => {
    const opening = Promise.withResolvers<{ snapshot: typeof snapshot }>();
    const started = Promise.withResolvers<void>();
    const peer = mockPeer((method) => {
      if (method === "peerLinks.subscribeThread") {
        started.resolve();
        return opening.promise;
      }
      return { unsubscribed: true };
    });
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { client } = yield* (yield* RpcSessionFactory).connect(connection(true));
          const fiber = yield* Stream.runDrain(
            client[WS_METHODS.peerLinksSubscribeThread](target),
          ).pipe(Effect.forkChild);
          yield* Effect.promise(() => started.promise);
          yield* Fiber.interrupt(fiber);
          expect(peer.topics.size).toBe(0);
          const subscribe = peer.call.mock.calls[0]?.[1] as { subscriptionId: string };
          expect(peer.call).toHaveBeenCalledWith("peerLinks.unsubscribeThread", {
            subscriptionId: subscribe.subscriptionId,
          });
          opening.resolve({ snapshot });
        }),
      ).pipe(
        Effect.provide(createKingsCodeRpcSessionLayer(peer.client)),
        Effect.timeout("2 seconds"),
      ),
    );
  });

  it("preserves structured peer errors and maps forbidden to authorization", async () => {
    const peer = mockPeer((method) => {
      if (method === "peerLinks.link") {
        throw new DaemonRpcError({
          code: "peer_link:incompatible",
          message: JSON.stringify({ message: "Wrong environment", answeredAs: "Other peer" }),
        });
      }
      if (method === "peerLinks.threadItem") {
        throw new DaemonRpcError({
          code: "peer_thread:rejected",
          message: JSON.stringify({ message: "Revoked", label: "Peer" }),
        });
      }
      if (method === "peerLinks.answerRequest") {
        throw new DaemonRpcError({
          code: "peer_request:already_answered",
          message: JSON.stringify({ message: "Already answered" }),
        });
      }
      throw new DaemonRpcError({
        code: "forbidden",
        message: "This client lacks the access:read permission",
      });
    });
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { client } = yield* (yield* RpcSessionFactory).connect(connection(true));
          expect(
            yield* Effect.flip(
              client[WS_METHODS.peerLinksLink]({
                url: peerUrl,
                pairingCode: "fixture",
                access: "read-only",
              }),
            ),
          ).toMatchObject({
            _tag: "PeerLinkError",
            reason: "incompatible",
            answeredAs: "Other peer",
          });
          const turnItemId = TurnItemId.make("item-peer-link-request-1");
          expect(
            yield* Effect.flip(
              client[WS_METHODS.peerLinksThreadItem]({ ...target, itemId: turnItemId }),
            ),
          ).toMatchObject({
            _tag: "PeerLinkThreadReadError",
            reason: "rejected",
            label: "Peer",
          });
          expect(
            yield* Effect.flip(
              client[WS_METHODS.peerLinksAnswerRequest]({
                threadId,
                turnItemId,
                answer: { type: "decline" },
              }),
            ),
          ).toMatchObject({
            _tag: "PeerLinkRequestError",
            reason: "already_answered",
          });
          expect(yield* Effect.flip(client[WS_METHODS.peerLinksList]({}))).toMatchObject({
            _tag: "EnvironmentAuthorizationError",
            requiredScope: "access:read",
          });
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(peer.client))),
    );
  });

  it("omits peer capabilities and never dispatches a peer RPC on an older daemon", async () => {
    const peer = mockPeer(() => {
      throw new Error("old daemon");
    });
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* (yield* RpcSessionFactory).connect(connection(false));
          const { capabilities } = (yield* session.initialConfig).environment;
          expect(capabilities).not.toHaveProperty("peerLinks");
          expect(capabilities).not.toHaveProperty("kingsCodePeerLinkProtocol");
          expect(capabilities).not.toHaveProperty("peerLinkPairingCodes");
          expect(yield* session.client[WS_METHODS.peerLinksList]({})).toEqual({ links: [] });
          expect(yield* session.client[WS_METHODS.peerLinksNames]({})).toEqual({ links: [] });
          yield* Effect.flip(session.client[WS_METHODS.peerLinksUnlink]({ environmentId }));
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(peer.client))),
    );
    expect(peer.call).not.toHaveBeenCalled();
  });
});

describe("KingsCode adapter preview forwarding", () => {
  const threadId = ThreadId.make("preview-thread");
  const otherThreadId = ThreadId.make("other-preview-thread");
  const remoteUrl = "http://localhost:3000/app?mode=dev#top";
  const remote = preparedKingsCodeConnection();
  const remoteConnection: PreparedConnection = {
    ...remote,
    httpBaseUrl: "https://daemon.test/",
    socketUrl: "wss://daemon.test/ws",
    httpAuthorization: { _tag: "Bearer", token: "test-bearer" },
    target: BearerConnectionTarget.make({
      environmentId: TEST_ENVIRONMENT_ID,
      label: "Remote daemon",
      connectionId: "remote",
    }),
  };
  const tunnel = {
    token: "test-tunnel",
    port: 3000,
    tunnelPath: "/api/preview-tunnel/test-tunnel",
    proxyPath: "/api/preview-proxy/test-tunnel/",
  };

  afterEach(() => {
    setKingsCodeBrowserDaemonMode(null);
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  function runPreview<A, E>(
    connection: PreparedConnection,
    useClient: (client: WsRpcProtocolClient) => Effect.Effect<A, E>,
    onPreviewRpc: (method: string, params: unknown) => unknown,
  ) {
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async (method: string, params: unknown) => {
        if (method === "system.info") return sampleSystemInfo();
        if (method === "system.env_health") return sampleEnvHealth();
        if (method === "system.settings_get") return { settings: sampleAppSettings() };
        if (method === "system.ui_settings_get") return { settings: null };
        if (method === "system.keybindings_get") return { rules: [] };
        if (method.startsWith("preview.")) return onPreviewRpc(method, params);
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;
    return Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(connection);
          return yield* useClient(session.client);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );
  }

  it("keeps localhost unchanged on a local connection", async () => {
    const rpc = vi.fn();
    const preview = await runPreview(
      preparedKingsCodeConnection(),
      (client) => client[WS_METHODS.previewOpen]({ threadId, url: remoteUrl }),
      rpc,
    );
    expect(preview.navStatus).toMatchObject({ _tag: "Loading", url: remoteUrl });
    expect(rpc).not.toHaveBeenCalled();
  });

  it("uses the existing SSH target and closes its forward with the tab", async () => {
    const sshTarget = { alias: "devbox", hostname: "devbox.test", username: "dev", port: 22 };
    const target = SshConnectionTarget.make({
      environmentId: TEST_ENVIRONMENT_ID,
      label: "SSH daemon",
      connectionId: "ssh-devbox",
    });
    const getAtom = appAtomRegistry.get.bind(appAtomRegistry);
    vi.spyOn(appAtomRegistry, "get").mockImplementation((atom) =>
      atom === environmentCatalog.catalogValueAtom
        ? {
            isReady: true,
            entries: new Map([
              [
                TEST_ENVIRONMENT_ID,
                {
                  target,
                  profile: Option.some(
                    SshConnectionProfile.make({
                      environmentId: target.environmentId,
                      label: target.label,
                      connectionId: target.connectionId,
                      target: sshTarget,
                    }),
                  ),
                  enabled: true,
                },
              ],
            ]),
          }
        : getAtom(atom),
    );
    const openSshPreviewForward = vi.fn(async () => ({ localPort: 41001 }));
    const closeSshPreviewForward = vi.fn(async () => undefined);
    vi.stubGlobal(
      "window",
      Object.assign(new EventTarget(), {
        __TAURI_INTERNALS__: {},
        desktopBridge: { openSshPreviewForward, closeSshPreviewForward },
      }),
    );
    const rpc = vi.fn();
    await runPreview(
      { ...remote, target },
      (client) =>
        Effect.gen(function* () {
          const preview = yield* client[WS_METHODS.previewOpen]({
            threadId,
            url: "http://[::1]:3000/app?mode=dev#top",
          });
          expect(preview.navStatus).toMatchObject({
            url: "http://127.0.0.1:41001/app?mode=dev#top",
          });
          expect(openSshPreviewForward).toHaveBeenCalledExactlyOnceWith(sshTarget, 3000, "[::1]");
          expect(closeSshPreviewForward).not.toHaveBeenCalled();
          yield* client[WS_METHODS.previewClose]({ threadId, tabId: preview.tabId });
          expect(closeSshPreviewForward).toHaveBeenCalledExactlyOnceWith(sshTarget, 41001);
        }),
      rpc,
    );
    expect(rpc).not.toHaveBeenCalled();
  });

  it("shares a direct daemon forward across concurrent opens and cleans up both sides on disposal", async () => {
    const openPreviewTunnelProxy = vi.fn(async () => ({ localPort: 41002 }));
    const closePreviewTunnelProxy = vi.fn(async () => undefined);
    vi.stubGlobal(
      "window",
      Object.assign(new EventTarget(), {
        __TAURI_INTERNALS__: {},
        desktopBridge: { openPreviewTunnelProxy, closePreviewTunnelProxy },
      }),
    );
    const rpc = vi.fn(async (method: string) => (method === "preview.open_tunnel" ? tunnel : {}));
    await runPreview(
      remoteConnection,
      (client) =>
        Effect.gen(function* () {
          const [first, second] = yield* Effect.all(
            [
              client[WS_METHODS.previewOpen]({
                threadId,
                url: "http://127.0.0.1:3000/app?mode=dev#top",
              }),
              client[WS_METHODS.previewOpen]({
                threadId: otherThreadId,
                url: "http://127.0.0.1:3000/second",
              }),
            ],
            { concurrency: "unbounded" },
          );
          expect(first.navStatus).toMatchObject({ url: "http://127.0.0.1:41002/app?mode=dev#top" });
          expect(second.navStatus).toMatchObject({ url: "http://127.0.0.1:41002/second" });
          expect(openPreviewTunnelProxy).toHaveBeenCalledExactlyOnceWith({
            httpBaseUrl: remoteConnection.httpBaseUrl,
            bearerToken: "test-bearer",
            tunnelPath: tunnel.tunnelPath,
          });
          yield* client[WS_METHODS.previewClose]({ threadId });
          expect(closePreviewTunnelProxy).not.toHaveBeenCalled();
          // Closing a whole thread also closes its daemon-hosted browser tabs.
          expect(rpc.mock.calls).toEqual([
            ["preview.open_tunnel", { port: 3000, host: "127.0.0.1" }],
            ["preview.close", { threadId }],
          ]);
        }),
      rpc,
    );
    expect(closePreviewTunnelProxy).toHaveBeenCalledExactlyOnceWith(41002);
    expect(rpc.mock.calls).toEqual([
      ["preview.open_tunnel", { port: 3000, host: "127.0.0.1" }],
      ["preview.close", { threadId }],
      ["preview.close_tunnel", { token: tunnel.token }],
    ]);
  });

  it("opens IPv6 loopback on the browser daemon proxy and closes it with the thread", async () => {
    setKingsCodeBrowserDaemonMode({
      httpUrl: remoteConnection.httpBaseUrl,
      wsUrl: remoteConnection.socketUrl,
      environmentId: TEST_ENVIRONMENT_ID,
      label: "Browser daemon",
    });
    const connection = {
      ...remoteConnection,
      httpAuthorization: null,
      target: PrimaryConnectionTarget.make({
        environmentId: TEST_ENVIRONMENT_ID,
        label: "Browser daemon",
        httpBaseUrl: remoteConnection.httpBaseUrl,
        wsBaseUrl: remoteConnection.socketUrl,
      }),
    };
    const rpc = vi.fn(async (method: string) => (method === "preview.open_tunnel" ? tunnel : {}));
    await runPreview(
      connection,
      (client) =>
        Effect.gen(function* () {
          const preview = yield* client[WS_METHODS.previewOpen]({
            threadId,
            url: "http://[::1]/a?b=c#d",
          });
          expect(preview.navStatus).toMatchObject({
            url: "https://daemon.test/api/preview-proxy/test-tunnel/a?b=c#d",
          });
          yield* client[WS_METHODS.previewClose]({ threadId });
          expect(rpc.mock.calls).toEqual([
            ["preview.open_tunnel", { port: 80, host: "[::1]" }],
            ["preview.close", { threadId }],
            ["preview.close_tunnel", { token: tunnel.token }],
          ]);
        }),
      rpc,
    );
  });

  it.each(["http://devbox.test:3000/app", "https://localhost:3000/app"])(
    "keeps %s unchanged on a remote connection",
    async (url) => {
      const rpc = vi.fn();
      const preview = await runPreview(
        remoteConnection,
        (client) => client[WS_METHODS.previewOpen]({ threadId, url }),
        rpc,
      );
      expect(preview.navStatus).toMatchObject({ url });
      expect(rpc).not.toHaveBeenCalled();
    },
  );

  it.each(["daemon", "desktop"])(
    "shows a preview error when the %s rejects the forward",
    async (failure) => {
      const rpc = vi.fn(async (method: string) => {
        if (method === "preview.close_tunnel") return {};
        if (method === "preview.list") return { sessions: [], serverEpoch: "test", revision: 0 };
        if (failure === "daemon") throw new Error("Port is not discovered");
        return tunnel;
      });
      const openPreviewTunnelProxy = vi.fn(async () => {
        throw new Error("Proxy could not bind");
      });
      vi.stubGlobal(
        "window",
        Object.assign(new EventTarget(), {
          __TAURI_INTERNALS__: {},
          desktopBridge: { openPreviewTunnelProxy },
        }),
      );
      await runPreview(
        remoteConnection,
        (client) =>
          Effect.gen(function* () {
            const error = yield* Effect.flip(
              client[WS_METHODS.previewOpen]({ threadId, url: remoteUrl }),
            );
            expect(error).toBeInstanceOf(PreviewInvalidUrlError);
            expect(error.message).toContain("Could not forward remote preview port 3000");
            const list = yield* client[WS_METHODS.previewList]({ threadId });
            expect(list.sessions).toEqual([]);
          }),
        rpc,
      );
      if (failure === "daemon") {
        expect(openPreviewTunnelProxy).not.toHaveBeenCalled();
      } else {
        expect(rpc).toHaveBeenCalledWith("preview.close_tunnel", { token: tunnel.token });
      }
    },
  );
});

function sampleClaudeProbe(overrides: Partial<AgentProbe> = {}): AgentProbe {
  return {
    agentId: "claude-agent-acp",
    probedAtMs: 1_700_000_000_000,
    agentName: "claude-agent-acp",
    agentVersion: "0.9.0",
    configOptions: [
      {
        id: "model",
        name: "Model",
        description: null,
        category: "model",
        currentValue: "default",
        choices: [
          { value: "default", name: "Default (recommended)", description: null },
          { value: "opus", name: "Opus 5.5", description: "" },
          { value: "sonnet", name: "  ", description: null },
          { value: " ", name: "Blank", description: null },
        ],
      },
      {
        id: "effort",
        name: "Effort",
        description: "  ",
        category: "thought_level",
        currentValue: "high",
        choices: [
          { value: "default", name: "Default", description: null },
          { value: "high", name: "High", description: "" },
        ],
      },
    ],
    authState: "authenticated",
    account: {
      label: "Claude Pro",
      email: "dev@example.com",
      organization: null,
      plan: "pro",
    },
    authMethods: [
      {
        id: "claude-ai-login",
        name: "Claude Subscription",
        description: null,
        kind: "terminal",
        command: "claude-agent-acp",
        args: ["--cli", "auth", "login"],
      },
    ],
    canLogout: true,
    slashCommands: [],
    error: null,
    ...overrides,
  };
}

function mapClaudeProvider(probe: AgentProbe): ServerProvider | undefined {
  return mapSystemToServerConfig(
    sampleSystemInfo(),
    sampleEnvHealth(),
    sampleAppSettings(),
    undefined,
    new Map([[probe.agentId, probe]]),
  ).providers.find((provider) => provider.instanceId === "claude-agent-acp");
}

describe("modelsForAgent", () => {
  it("keeps a custom model's own capabilities and gives others the probed ones", () => {
    const agent = sampleAppSettings().acpAgents[0]!;
    const own = {
      optionDescriptors: [
        {
          id: "effort",
          label: "Effort",
          type: "select" as const,
          options: [{ id: "low", label: "Low" }],
        },
      ],
    };
    const models = modelsForAgent(agent, sampleClaudeProbe(), [
      { slug: "mine", name: "Mine", capabilities: own },
      { slug: "plain", name: "Plain" },
    ]);
    const mine = models.find((model) => model.slug === "mine");
    const plain = models.find((model) => model.slug === "plain");
    expect(mine?.capabilities).toEqual(own);
    expect(plain?.capabilities?.optionDescriptors?.length).toBeGreaterThan(0);
    expect(plain?.capabilities).not.toEqual(own);
  });

  it("applies per-model configOptions from AgentProbe.modelConfigOptions", () => {
    const agent = sampleAppSettings().acpAgents[0]!;
    const modeOption = {
      id: "mode",
      name: "Session Mode",
      description: null,
      category: "mode",
      currentValue: "build",
      choices: [
        { value: "build", name: "Build", description: null },
        { value: "plan", name: "Plan", description: null },
      ],
    };
    const deepseekEffort = {
      id: "effort",
      name: "Effort",
      description: null,
      category: "thought_level",
      currentValue: "default",
      choices: [
        { value: "low", name: "Low", description: null },
        { value: "high", name: "High", description: null },
        { value: "max", name: "Max", description: null },
        { value: "default", name: "Default", description: null },
      ],
    };
    const probe: AgentProbe = {
      ...sampleClaudeProbe({
        agentId: "opencode",
        configOptions: [
          {
            id: "model",
            name: "Model",
            description: null,
            category: "model",
            currentValue: "opencode/big-pickle",
            choices: [
              { value: "opencode/big-pickle", name: "OpenCode / Big Pickle", description: null },
              {
                value: "opencode/deepseek-v4.1-flash-free",
                name: "OpenCode / DeepSeek V4.1 Flash Free",
                description: null,
              },
              {
                value: "opencode/unprobed-model",
                name: "OpenCode / Unprobed",
                description: null,
              },
            ],
          },
          modeOption,
        ],
        modelConfigOptions: {
          "opencode/big-pickle": [modeOption],
          "opencode/deepseek-v4.1-flash-free": [deepseekEffort, modeOption],
        },
      }),
    };

    const models = modelsForAgent(agent, probe);
    const bigPickle = models.find((model) => model.slug === "opencode/big-pickle");
    const deepseek = models.find((model) => model.slug === "opencode/deepseek-v4.1-flash-free");
    const unprobed = models.find((model) => model.slug === "opencode/unprobed-model");

    expect(bigPickle?.capabilities?.optionDescriptors?.map((d) => d.id)).toEqual(["mode"]);
    expect(deepseek?.capabilities?.optionDescriptors?.map((d) => d.id)).toEqual(["effort", "mode"]);
    const effortDescriptor = deepseek?.capabilities?.optionDescriptors?.find(
      (d) => d.id === "effort",
    );
    expect(effortDescriptor).toMatchObject({
      id: "effort",
      type: "select",
      role: "reasoning",
      currentValue: "default",
    });
    expect(unprobed?.capabilities?.optionDescriptors?.map((d) => d.id)).toEqual(["mode"]);
  });
});

describe("mapSystemToServerConfig accent color", () => {
  it("puts the overlay's accent color on the provider snapshot the model picker reads", () => {
    const claudeInstanceId = ProviderInstanceId.make("claude-agent-acp");
    const config = mapSystemToServerConfig(
      sampleSystemInfo(),
      sampleEnvHealth(),
      sampleAppSettings(),
      {
        ...DEFAULT_SERVER_SETTINGS,
        providerInstances: {
          [claudeInstanceId]: {
            driver: ProviderDriverKind.make("claudeAgent"),
            accentColor: "#dc2626",
          },
        } as ServerSettings["providerInstances"],
      },
    );
    const claude = config.providers.find((provider) => provider.instanceId === claudeInstanceId);
    const others = config.providers.filter((provider) => provider.instanceId !== claudeInstanceId);
    expect(claude?.accentColor).toBe("#dc2626");
    expect(others.length).toBeGreaterThan(0);
    expect(others.every((provider) => provider.accentColor === undefined)).toBe(true);
  });
});

describe("resolveTextGenerationAgent", () => {
  const claudeInstanceId = ProviderInstanceId.make("claude-agent-acp");
  // The sample environment lacks the Claude adapter binary; treat it as installed here.
  const providers = mapSystemToServerConfig(
    sampleSystemInfo(),
    sampleEnvHealth(),
    sampleAppSettings(),
    undefined,
    new Map([["claude-agent-acp", sampleClaudeProbe()]]),
  ).providers.map((provider) =>
    provider.instanceId === claudeInstanceId
      ? { ...provider, availability: "available" as const }
      : provider,
  );

  it("uses the Settings model when its provider can run and offers it", () => {
    expect(
      resolveTextGenerationAgent({ instanceId: claudeInstanceId, model: "sonnet" }, providers),
    ).toEqual({
      agentId: agentIdForInstanceId(claudeInstanceId),
      model: "sonnet",
      configValues: [],
    });
  });

  it("passes the selection's effort and traits for the chosen model only", () => {
    const options = [
      { id: "effort", value: "high" },
      { id: "fast", value: true },
    ];
    expect(
      resolveTextGenerationAgent(
        { instanceId: claudeInstanceId, model: "sonnet", options },
        providers,
      )?.configValues,
    ).toEqual([{ configId: "effort", value: "high" }]);
    expect(
      resolveTextGenerationAgent(
        { instanceId: claudeInstanceId, model: "retired", options },
        providers,
      )?.configValues,
    ).toEqual([]);
  });

  it("falls back to the provider's default model when the chosen one is not offered", () => {
    expect(
      resolveTextGenerationAgent({ instanceId: claudeInstanceId, model: "retired" }, providers),
    ).toEqual({
      agentId: agentIdForInstanceId(claudeInstanceId),
      model: "default",
      configValues: [],
    });
  });

  it("falls back to the first usable provider when the chosen one is missing", () => {
    const usable = providers.filter(
      (provider) => provider.enabled && provider.availability !== "unavailable",
    );
    const first = usable[0];
    expect(first).toBeDefined();
    const resolved = resolveTextGenerationAgent(
      { instanceId: ProviderInstanceId.make("not-configured"), model: "x" },
      providers,
    );
    expect(resolved?.agentId).toBe(first ? agentIdForInstanceId(first.instanceId) : undefined);
  });

  it("prefers a usable Source Control writer model and sends the writing style", () => {
    const opencodeInstanceId = ProviderInstanceId.make("opencode");
    const settings = {
      textGenerationModelSelection: { instanceId: opencodeInstanceId, model: "opencode-acp" },
      sourceControlWriterModelSelection: { instanceId: claudeInstanceId, model: "sonnet" },
      sourceControlWritingStyle: {
        mode: "custom" as const,
        customInstructions: "Use emoji.",
        followChangeRequestTemplates: true,
      },
    };
    expect(resolveCommitMessageWriter(settings, providers)).toEqual({
      agentId: agentIdForInstanceId(claudeInstanceId),
      model: "sonnet",
      configValues: [],
      style: { mode: "custom", customInstructions: "Use emoji." },
    });

    const writerUnavailable = providers.map((provider) =>
      provider.instanceId === claudeInstanceId ? { ...provider, enabled: false } : provider,
    );
    expect(
      resolveCommitMessageWriter(
        {
          ...settings,
          sourceControlWritingStyle: {
            mode: "repo_conventions" as const,
            customInstructions: "ignored outside custom",
            followChangeRequestTemplates: true,
          },
        },
        writerUnavailable,
      ),
    ).toEqual({
      agentId: agentIdForInstanceId(opencodeInstanceId),
      model: "opencode-acp",
      configValues: [],
      style: { mode: "repo_conventions" },
    });
  });

  it("returns null when no provider can run", () => {
    const unusable = providers.map((provider) => ({ ...provider, enabled: false }));
    expect(
      resolveTextGenerationAgent({ instanceId: claudeInstanceId, model: "sonnet" }, unusable),
    ).toBeNull();
  });
});

describe("kingsCodeAdapter", () => {
  it("maps an agent probe to models, option controls, and the signed-in account", () => {
    const provider = mapClaudeProvider(sampleClaudeProbe());

    // Blank agent text must not make the provider undecodable.
    expect(Schema.is(Schema.toType(ServerProvider))(provider)).toBe(true);
    expect(provider?.models.map((model) => [model.slug, model.name, model.isDefault])).toEqual([
      ["default", "Default (recommended)", true],
      ["opus", "Opus 5.5", false],
      ["sonnet", "sonnet", false],
    ]);
    expect(provider?.models[0]?.capabilities?.optionDescriptors).toEqual([
      {
        id: "effort",
        label: "Effort",
        type: "select",
        options: [
          { id: "default", label: "Default", isDefault: false },
          { id: "high", label: "High", isDefault: true },
        ],
        currentValue: "high",
        role: "reasoning",
      },
    ]);
    expect(provider?.auth).toEqual({
      status: "authenticated",
      label: "Claude Pro",
      email: "dev@example.com",
      canLogout: true,
    });
    expect(provider?.setup).toEqual({ canAuthenticate: true, canInstall: true });
    expect(provider?.version).toBe("0.9.0");
  });

  it("reports signed-out, failed, and missing probes without claiming a sign-in", () => {
    const signedOut = mapClaudeProvider(
      sampleClaudeProbe({ authState: "unauthenticated", account: null, canLogout: false }),
    );
    expect(signedOut?.auth).toEqual({ status: "unauthenticated", canLogout: false });

    const withOpencodeProbe = mapClaudeProvider(
      sampleClaudeProbe({ agentId: "opencode", configOptions: [] }),
    );
    expect(withOpencodeProbe?.auth).toEqual({ status: "unknown" });
    expect(withOpencodeProbe?.setup).toEqual({ canAuthenticate: true, canInstall: true });
    expect(withOpencodeProbe?.models.map((model) => model.slug)).toEqual(["claude-sonnet-4-5"]);

    const installedButFailing = mapSystemToServerConfig(
      sampleSystemInfo(),
      sampleEnvHealth(),
      sampleAppSettings(),
      undefined,
      new Map([
        [
          "opencode",
          sampleClaudeProbe({ agentId: "opencode", configOptions: [], error: "Timed out" }),
        ],
      ]),
    ).providers.find((provider) => provider.instanceId === "opencode");
    expect(installedButFailing).toMatchObject({ status: "warning", message: "Timed out" });
  });

  it("signs in through the daemon's login command and verifies with a fresh probe", async () => {
    const calls: Array<{ readonly method: string; readonly params: unknown }> = [];
    const login = (overrides: Partial<AgentLogin>): AgentLogin => ({
      loginId: "login-1",
      agentId: "claude-agent-acp",
      methodId: "claude-ai-login",
      phase: "running",
      output: "abc\n",
      authorizationUrl: "https://claude.ai/oauth/authorize",
      userCode: null,
      exitCode: null,
      message: null,
      ...overrides,
    });
    let statusCalls = 0;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        calls.push({ method, params });
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "agent.probe") {
          const { agentId, refresh } = params as {
            readonly agentId: string;
            readonly refresh: boolean;
          };
          if (agentId !== "claude-agent-acp") throw new Error("probe unavailable");
          return {
            probe: refresh
              ? sampleClaudeProbe({ probedAtMs: 1_700_000_001_000 })
              : sampleClaudeProbe({ authState: "unauthenticated", account: null }),
          } as T;
        }
        if (method === "agent.login.start" || method === "agent.login.input") {
          return { login: login({}) } as T;
        }
        if (method === "agent.login.status") {
          statusCalls += 1;
          // The second report has dropped the start of the output, as the daemon's cap does.
          return {
            login: login(
              statusCalls === 1
                ? { output: "c\nPaste code: " }
                : { phase: "succeeded", exitCode: 0 },
            ),
          } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;
    const instanceId = ProviderInstanceId.make("claude-agent-acp");
    const probeCalls = () => calls.filter((call) => call.method === "agent.probe").length;

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* Effect.sleep("20 millis");
          const [states, staleError] = yield* Effect.all(
            [
              session.client[WS_METHODS.providerAuthSubscribe]({ instanceId }).pipe(
                Stream.takeUntil((state) => state.phase === "succeeded"),
                Stream.runCollect,
              ),
              Effect.gen(function* () {
                yield* Effect.sleep("20 millis");
                yield* session.client[WS_METHODS.providerAuthStart]({ instanceId });
                yield* session.client[WS_METHODS.providerAuthRespond]({
                  instanceId,
                  flowId: "login-1",
                  interactionId: "login-1",
                  response: { type: "terminal", data: "", size: { cols: 80, rows: 24 } },
                });
                yield* session.client[WS_METHODS.providerAuthRespond]({
                  instanceId,
                  flowId: "login-1",
                  interactionId: "login-1",
                  response: { type: "terminal", data: "secret-code\r" },
                });
                return yield* Effect.flip(
                  session.client[WS_METHODS.providerAuthRespond]({
                    instanceId,
                    flowId: "old-login",
                    interactionId: "old-login",
                    response: { type: "terminal", data: "x" },
                  }),
                );
              }),
            ],
            { concurrency: "unbounded" },
          );
          const config = yield* session.client[WS_METHODS.serverGetConfig]({});

          const probesAfterSignIn = probeCalls();
          yield* session.client[WS_METHODS.serverRefreshProviders]({ cwd: "/tmp/project" });
          const probesAfterFolderCheck = probeCalls();
          yield* session.client[WS_METHODS.serverRefreshProviders]({});

          return {
            states,
            staleError,
            config,
            folderCheckProbes: probesAfterFolderCheck - probesAfterSignIn,
            refreshProbes: probeCalls() - probesAfterFolderCheck,
          };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    for (const state of result.states) {
      expect(Schema.is(Schema.toType(ProviderAuthState))(state)).toBe(true);
    }
    const phases = result.states
      .map((state) => state.phase)
      .filter((phase, index, all) => phase !== all[index - 1]);
    expect(phases).toEqual(["idle", "starting", "waiting", "verifying", "succeeded"]);
    expect(result.states[0]?.methods).toEqual([
      { id: "claude-ai-login", name: "Claude Subscription", description: null, type: "terminal" },
    ]);

    const waiting = result.states.filter((state) => state.phase === "waiting");
    expect(waiting.map((state) => state.interaction)).toEqual([
      { type: "terminal", id: "login-1", output: "abc\r\n", outputOffset: 5 },
      { type: "terminal", id: "login-1", output: "c\r\nPaste code: ", outputOffset: 17 },
    ]);
    expect(waiting[0]).toMatchObject({
      flowId: "login-1",
      authorizationUrl: "https://claude.ai/oauth/authorize",
    });
    expect(result.states.at(-1)).toMatchObject({ authorizationUrl: null, interaction: null });

    expect(calls.find((call) => call.method === "agent.login.start")?.params).toEqual({
      agentId: "claude-agent-acp",
      methodId: "claude-ai-login",
    });
    expect(calls.filter((call) => call.method === "agent.login.input")).toEqual([
      { method: "agent.login.input", params: { loginId: "login-1", data: "secret-code\n" } },
    ]);
    expect(result.staleError.message).toContain("no longer active");
    expect(
      result.config.providers.find((provider) => provider.instanceId === instanceId)?.auth.status,
    ).toBe("authenticated");
    expect(result.folderCheckProbes).toBe(0);
    // A full refresh probes every configured agent once.
    expect(result.refreshProbes).toBe(sampleAppSettings().acpAgents.length);
  });

  it("opens a pull request through git.run_stacked_action and resolves pull request references", async () => {
    const calls: Array<[string, unknown]> = [];
    const pullRequest = {
      number: 42,
      title: "Add login form",
      url: "https://github.com/o/r/pull/42",
      baseRef: "main",
      headRef: "feat/login",
      state: "open",
      isDraft: false,
      updatedAt: null,
    };
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        calls.push([method, params]);
        if (method === "git.run_stacked_action") {
          return {
            action: "commit_push_pr",
            branchCreated: null,
            commitStatus: "created",
            commitSha: "abc123",
            commitSubject: "Add login form",
            pushStatus: "pushed",
            pushedBranch: "feat/login",
            upstreamBranch: "origin/feat/login",
            setUpstream: true,
            prStatus: "created",
            pullRequest,
          } as T;
        }
        if (method === "git.resolve_pull_request") return { pullRequest } as T;
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const run = <A>(
      body: (client: Record<string, (input: never) => unknown>) => Effect.Effect<A, unknown>,
    ) =>
      Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const factory = yield* RpcSessionFactory;
            const session = yield* factory.connect(preparedKingsCodeConnection());
            return yield* body(
              session.client as unknown as Record<string, (input: never) => unknown>,
            );
          }),
        ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
      );

    const events = await run((client) =>
      Stream.runCollect(
        client[WS_METHODS.gitRunStackedAction]({
          actionId: "action-1",
          cwd: "/repo",
          action: "commit_push_pr",
          commitMessage: "Add login form",
        } as never) as Stream.Stream<GitActionProgressEvent, unknown>,
      ),
    );
    const finished = Array.from(events).find((event) => event.kind === "action_finished");
    expect(finished?.kind === "action_finished" ? finished.result.pr : null).toEqual({
      status: "created",
      url: "https://github.com/o/r/pull/42",
      number: 42,
      baseBranch: "main",
      headBranch: "feat/login",
      title: "Add login form",
    });
    expect(finished?.kind === "action_finished" ? finished.result.toast.cta : null).toEqual({
      kind: "open_pr",
      label: "View pull request",
      url: "https://github.com/o/r/pull/42",
    });
    expect(Array.from(events).some((event) => event.kind === "action_failed")).toBe(false);

    const resolved = await run(
      (client) =>
        client[WS_METHODS.gitResolvePullRequest]({
          cwd: "/repo",
          reference: "42",
        } as never) as Effect.Effect<unknown, unknown>,
    );
    expect(resolved).toEqual({
      pullRequest: {
        number: 42,
        title: "Add login form",
        url: "https://github.com/o/r/pull/42",
        baseBranch: "main",
        headBranch: "feat/login",
        state: "open",
      },
    });
    // Connecting also loads providers and the shell; only the git requests matter here.
    expect(calls.map(([method]) => method).filter((method) => method.startsWith("git."))).toEqual([
      "git.run_stacked_action",
      "git.resolve_pull_request",
    ]);
  });

  it("launches a new thread by creating it on the daemon and sending the first message", async () => {
    const calls: Array<[string, unknown]> = [];
    const createdThread: Thread = {
      id: "thread-new",
      projectId: "proj-1",
      title: "Hello",
      provider: "acp",
      providerAgentId: "claude-agent-acp",
      model: "opus",
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 0,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") {
          return { rules: [] } as T;
        }
        calls.push([method, params]);
        if (method === "thread.create") {
          const p = (params ?? {}) as { id?: string };
          return { thread: { ...createdThread, id: p.id ?? createdThread.id } } as T;
        }
        if (method === "turn.send") return {} as T;
        if (method === "thread.generate_title") return { thread: createdThread } as T;
        if (method === "thread.get") {
          const p = (params ?? {}) as { threadId?: string };
          return {
            thread: { ...createdThread, id: p.threadId ?? createdThread.id },
            turns: [],
            pendingApprovals: [],
          } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const launchInput = {
      commandId: "command-1",
      threadId: "thread-new",
      projectId: "proj-1",
      title: "Hello",
      modelSelection: {
        instanceId: ProviderInstanceId.make("claudeAgent"),
        model: "opus",
        options: [{ id: "effort", value: "high" }],
      },
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "root" },
      initialMessage: { messageId: "message-new", text: "Hello", attachments: [] },
    };
    const launch = (input: unknown) =>
      Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const factory = yield* RpcSessionFactory;
            const session = yield* factory.connect(preparedKingsCodeConnection());
            return yield* session.client[ORCHESTRATION_V2_WS_METHODS.launchThread](input as never);
          }),
        ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
      );

    const result = await launch(launchInput);
    expect(result.threadId).toBe("thread-new");
    expect(result.resumed).toBe(false);
    expect(calls.map(([method]) => method)).toEqual([
      "thread.create",
      "turn.send",
      "thread.get",
      "thread.generate_title",
    ]);
    expect(calls[0]?.[1]).toMatchObject({
      id: "thread-new",
      projectId: "proj-1",
      providerAgentId: "claude-code",
      model: "opus",
      workspaceMode: "local",
      runtimeMode: "full-access",
    });
    expect(calls[1]?.[1]).toEqual({
      threadId: "thread-new",
      text: "Hello",
      messageId: "message-new",
      model: "opus",
      configValues: [{ configId: "effort", value: "high" }],
    });

    // Worktree launches forward baseRef / startFromOrigin / worktreePath to `thread.create`.
    calls.length = 0;
    const wtRes = await launch({
      ...launchInput,
      threadId: "thread-wt",
      workspaceStrategy: {
        type: "worktree",
        baseRef: "main",
        branch: "feat/x",
        startFromOrigin: true,
      },
    });
    expect(wtRes.threadId).toBe("thread-wt");
    expect(calls[0]?.[0]).toBe("thread.create");
    expect(calls[0]?.[1]).toMatchObject({
      id: "thread-wt",
      workspaceMode: "worktree",
      baseRef: "main",
      branch: "feat/x",
      startFromOrigin: true,
    });

    calls.length = 0;
    await launch({
      ...launchInput,
      threadId: "thread-ext-wt",
      workspaceStrategy: { type: "existing_worktree", worktreePath: "/tmp/wt-ext" },
    });
    expect(calls[0]?.[1]).toMatchObject({
      id: "thread-ext-wt",
      workspaceMode: "worktree",
      worktreePath: "/tmp/wt-ext",
    });
  });

  it("sends the selected model and its string options with a turn", async () => {
    const sentTurns: Array<unknown> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "turn.send") {
          sentTurns.push(params);
          return {} as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "message.dispatch",
            threadId: "thread-1",
            messageId: "message-1",
            text: "Hello",
            modelSelection: {
              instanceId: ProviderInstanceId.make("claudeAgent"),
              model: "opus",
              options: [
                { id: "effort", value: "high" },
                { id: "thinking", value: true },
              ],
            },
            dispatchMode: { type: "start_immediately" },
          } as unknown as OrchestrationV2Command);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(sentTurns).toEqual([
      {
        threadId: "thread-1",
        text: "Hello",
        messageId: "message-1",
        model: "opus",
        // The daemon hands the thread to this agent when it is not the thread's own.
        providerAgentId: "claude-code",
        configValues: [{ configId: "effort", value: "high" }],
      },
    ]);
  });

  it("routes sends during a turn to the queue or a steer, and queue commands to queue requests", async () => {
    const requests: Array<[string, unknown]> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") {
          return { rules: [] } as T;
        }
        requests.push([method, params]);
        return {} as T;
      },
    } as unknown as KingsCodeDaemonClient;
    const message = (messageId: string, extra: Record<string, unknown>) =>
      ({
        type: "message.dispatch",
        threadId: "thread-1",
        messageId,
        text: messageId,
        ...extra,
      }) as unknown as OrchestrationV2Command;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const dispatch = session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand];
          yield* dispatch(message("queued", { dispatchMode: { type: "queue_after_active" } }));
          yield* dispatch(
            message("steer", {
              dispatchMode: { type: "start_immediately" },
              deliveryIntent: "steer",
            }),
          );
          yield* dispatch(
            message("restart", { dispatchMode: { type: "restart_active", targetRunId: "run-1" } }),
          );
          yield* dispatch(message("now", { dispatchMode: { type: "start_immediately" } }));
          const command = (fields: Record<string, unknown>) =>
            ({ threadId: "thread-1", ...fields }) as unknown as OrchestrationV2Command;
          yield* dispatch(command({ type: "queue.resume" }));
          yield* dispatch(command({ type: "queued-run.start", runId: "q-1" }));
          yield* dispatch(
            command({
              type: "queued-message.promote-to-steer",
              queuedRunId: "q-2",
              targetRunId: "r",
            }),
          );
          yield* dispatch(command({ type: "queued-run.reorder", runId: "q-1", beforeRunId: null }));
          yield* dispatch(command({ type: "queued-run.cancel", runId: "q-1" }));
          yield* dispatch(command({ type: "queued-run.edit", runId: "q-2", text: "edited" }));
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(requests.map(([method]) => method)).toEqual([
      "turn.queue_add",
      "turn.steer",
      "turn.steer",
      "turn.send",
      "turn.queue_start",
      "turn.queue_start",
      "turn.queue_start",
      "turn.queue_reorder",
      "turn.queue_cancel",
      "turn.queue_edit",
    ]);
    expect(requests.slice(4).map(([, params]) => params)).toEqual([
      { threadId: "thread-1" },
      { threadId: "thread-1", queuedMessageId: "q-1" },
      { threadId: "thread-1", queuedMessageId: "q-2" },
      { threadId: "thread-1", queuedMessageId: "q-1" },
      { threadId: "thread-1", queuedMessageId: "q-1" },
      { threadId: "thread-1", queuedMessageId: "q-2", text: "edited" },
    ]);
  });

  it("maps SystemInfo, EnvHealth, and AppSettings to ServerConfig with detected EditorId entries", () => {
    const configWithoutEditors = mapSystemToServerConfig(
      sampleSystemInfo(),
      sampleEnvHealth(),
      sampleAppSettings(),
    );
    expect(configWithoutEditors.availableEditors).toEqual([]);

    const config = mapSystemToServerConfig(
      sampleSystemInfo(),
      sampleEnvHealth(),
      sampleAppSettings(),
      undefined,
      undefined,
      undefined,
      undefined,
      undefined,
      undefined,
      undefined,
      ["antigravity", "file-manager"],
    );

    expect(config.environment.environmentId).toBe(TEST_ENVIRONMENT_ID);
    expect(config.environment.platform).toEqual({
      os: "darwin",
      arch: "arm64",
      machine: "desktop",
    });

    const isValidEditor = Schema.is(EditorId);
    expect(config.availableEditors).toEqual(["antigravity", "file-manager"]);
    for (const editor of config.availableEditors) {
      expect(isValidEditor(editor)).toBe(true);
    }

    const opencode = config.providers.find((p) => p.instanceId === "opencode");
    expect(opencode?.status).toBe("ready");
    expect(opencode?.installed).toBe(true);
    expect(opencode?.driver).toBe("opencode");

    // Native Claude Code fills the Claude driver's default slot, as in T3 Code; a saved
    // claude-agent-acp agent stays a separate Claude instance under its own id.
    const claude = config.providers.find((p) => p.instanceId === "claudeAgent");
    expect(claude?.driver).toBe("claudeAgent");
    expect(claude?.displayName).toBe("Claude");
    expect(agentIdForInstanceId("claudeAgent")).toBe("claude-code");
    const claudeAcp = config.providers.find((p) => p.instanceId === "claude-agent-acp");
    expect(claudeAcp?.status).toBe("warning");
    expect(claudeAcp?.driver).toBe("claudeAgent");
    expect(claudeAcp?.displayName).toBe("Claude Code (ACP)");

    // Codex runs through its ACP adapter; when that is missing the status points to in-app install.
    const codex = config.providers.find((p) => p.instanceId === "codex");
    expect(codex?.driver).toBe("codex");
    expect(codex?.enabled).toBe(true);
    expect(codex?.installed).toBe(false);
    expect(codex?.message).toBe("Codex isn't installed yet. Install it from Settings → Providers.");

    // Antigravity runs as `agy acp`.
    const antigravity = config.providers.find((p) => p.instanceId === "antigravity");
    expect(antigravity?.driver).toBe("antigravity");
    expect(antigravity?.status).toBe("ready");
    expect(antigravity?.models.length).toBeGreaterThan(0);

    expect(Object.keys(config.settings.providerInstances).sort()).toEqual([
      "antigravity",
      "claude-agent-acp",
      "claudeAgent",
      "codex",
      "opencode",
    ]);
    // The daemon's bundled names ("Codex (ACP)") give way to the driver labels T3 Code shows.
    expect(codex?.displayName).toBe("Codex");
    expect(config.settings.providerInstances.codex?.displayName).toBeUndefined();
    expect(agentIdForInstanceId("codex")).toBe("codex-acp");
    expect(agentIdForInstanceId("antigravity")).toBe("antigravity-acp");

    const auth = kingsCodeAuthenticatedSessionState();
    expect(auth.authenticated).toBe(true);
    expect(auth.scopes?.length).toBeGreaterThan(0);
  });

  it("shows the PATH error instead of in-app install guidance when managed install is unavailable", () => {
    const windowsInfo = { ...sampleSystemInfo(), os: "windows", arch: "x86_64" };
    const baseHealth = sampleEnvHealth();
    const envHealth: EnvHealth = {
      ...baseHealth,
      acpAgents: baseHealth.acpAgents.map((agent) =>
        agent.command === "codex-acp"
          ? { ...agent, error: "'codex-acp' was not found on PATH" }
          : agent,
      ),
    };
    const config = mapSystemToServerConfig(windowsInfo, envHealth, sampleAppSettings());

    const codex = config.providers.find((p) => p.instanceId === "codex");
    expect(codex?.installed).toBe(false);
    expect(codex?.setup).toBeUndefined();
    expect(codex?.message).toBe("'codex-acp' was not found on PATH");
    expect(codex?.displayName).toBe("Codex");
  });

  it("saves provider instance changes to the daemon's ACP agents", () => {
    const agents = sampleAppSettings().acpAgents;
    const claudeDriver = ProviderDriverKind.make("claudeAgent");

    const added = applyProviderInstanceMutationToAgents(agents, {
      operation: "create",
      instanceId: ProviderInstanceId.make("claudeAgent_2"),
      instance: { driver: claudeDriver, displayName: "Work Claude", enabled: true },
    });
    expect(added.at(-1)).toEqual({
      id: "claudeAgent_2",
      displayName: "Work Claude",
      command: "claude",
      args: [],
      defaultModel: "default",
      enabled: true,
      provider: "claude_code",
      env: [],
    });
    expect(providerInstancesFromAgents(added)["claudeAgent_2" as ProviderInstanceId]?.driver).toBe(
      "claudeAgent",
    );

    const local = applyProviderInstanceMutationToAgents(agents, {
      operation: "create",
      instanceId: ProviderInstanceId.make("local_acp"),
      instance: {
        driver: ProviderDriverKind.make("acpRegistry"),
        config: {
          source: "local",
          commandPath: "/usr/local/bin/my-agent",
          commandArgs: ["--acp"],
        },
      },
    });
    expect(local.at(-1)).toMatchObject({ command: "/usr/local/bin/my-agent", args: ["--acp"] });

    const disabled = applyProviderInstanceMutationToAgents(agents, {
      operation: "upsert",
      instanceId: ProviderInstanceId.make("claudeAgent"),
      instance: { driver: claudeDriver, enabled: false },
    });
    const claudeAgentId = agentIdForInstanceId("claudeAgent");
    expect(claudeAgentId).toBe("claude-code");
    expect(disabled.find((agent) => agent.id === claudeAgentId)?.enabled).toBe(false);

    // Removing a bundled default resets it rather than deleting the agent threads rely on.
    const reset = applyProviderInstanceMutationToAgents(disabled, {
      operation: "remove",
      instanceId: ProviderInstanceId.make("claudeAgent"),
    });
    expect(reset.find((agent) => agent.id === claudeAgentId)?.enabled).toBe(true);
    expect(
      applyProviderInstanceMutationToAgents(added, {
        operation: "remove",
        instanceId: ProviderInstanceId.make("claudeAgent_2"),
      }),
    ).toEqual(agents);

    // A turned-off, untouched daemon default is hidden from Settings; Add provider re-enables it.
    const opencodeId = ProviderInstanceId.make("opencode");
    const opencodeOff = applyProviderInstanceMutationToAgents(agents, {
      operation: "upsert",
      instanceId: opencodeId,
      instance: { driver: ProviderDriverKind.make("opencode"), enabled: false },
    });
    const hiddenOpencode = providerInstancesFromAgents(opencodeOff)[opencodeId];
    expect(hiddenOpencode && isUntouchedDaemonDefaultInstance(opencodeId, hiddenOpencode)).toBe(
      true,
    );
    expect(
      isUntouchedDaemonDefaultInstance(opencodeId, {
        ...hiddenOpencode!,
        displayName: "My OpenCode",
      }),
    ).toBe(false);
    const readded = applyProviderInstanceMutationToAgents(opencodeOff, {
      operation: "create",
      instanceId: opencodeId,
      instance: { driver: ProviderDriverKind.make("opencode"), enabled: true },
    });
    expect(readded.filter((agent) => agent.id === "opencode")).toEqual([
      expect.objectContaining({ enabled: true, command: "opencode", args: ["acp"] }),
    ]);
    expect(() =>
      applyProviderInstanceMutationToAgents(agents, {
        operation: "create",
        instanceId: opencodeId,
        instance: { driver: ProviderDriverKind.make("opencode") },
      }),
    ).toThrow("already exists");

    const secondAntigravity = applyProviderInstanceMutationToAgents(agents, {
      operation: "create",
      instanceId: ProviderInstanceId.make("antigravity_2"),
      instance: { driver: ProviderDriverKind.make("antigravity") },
    });
    expect(secondAntigravity.at(-1)).toMatchObject({ command: "agy", args: ["acp"] });

    const cursor = applyProviderInstanceMutationToAgents(agents, {
      operation: "create",
      instanceId: ProviderInstanceId.make("cursor"),
      instance: { driver: ProviderDriverKind.make("cursor") },
    });
    expect(cursor.at(-1)).toMatchObject({ command: "cursor-agent", args: ["acp"] });
    const muse = applyProviderInstanceMutationToAgents(agents, {
      operation: "create",
      instanceId: ProviderInstanceId.make("muse"),
      instance: { driver: ProviderDriverKind.make("muse") },
    });
    expect(muse.at(-1)).toMatchObject({
      command: "muse",
      args: ["acp"],
      env: [{ name: "MUSE_EXPERIMENTAL_ACP", value: "on" }],
    });
    expect(() =>
      applyProviderInstanceMutationToAgents(agents, {
        operation: "create",
        instanceId: ProviderInstanceId.make("amp"),
        instance: { driver: ProviderDriverKind.make("amp") },
      }),
    ).toThrow();
  });

  it("stores Claude's auto-compact window as the variable Claude Code reads", () => {
    const claudeId = ProviderInstanceId.make("claudeAgent");
    const claudeDriver = ProviderDriverKind.make("claudeAgent");
    const saved = applyProviderInstanceMutationToAgents(sampleAppSettings().acpAgents, {
      operation: "upsert",
      instanceId: claudeId,
      instance: { driver: claudeDriver, enabled: true, config: { autoCompactWindow: "400000" } },
    });
    const claudeAgent = saved.find((agent) => instanceIdForAgentId(agent.id) === claudeId);
    expect(claudeAgent?.env).toContainEqual({
      name: "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
      value: "400000",
    });
    const projected = providerInstancesFromAgents(saved)[claudeId];
    expect(projected?.config).toMatchObject({ autoCompactWindow: "400000" });
    expect(projected?.environment ?? []).not.toContainEqual(
      expect.objectContaining({ name: "CLAUDE_CODE_AUTO_COMPACT_WINDOW" }),
    );
  });

  it("round-trips provider settings through the daemon agent and the UI overlay", () => {
    const agents = sampleAppSettings().acpAgents;
    const codexId = ProviderInstanceId.make("codex");
    const codexDriver = ProviderDriverKind.make("codex");
    const instance: ProviderInstanceConfig = {
      driver: codexDriver,
      displayName: "Work Codex",
      accentColor: "#2563eb",
      enabled: true,
      environment: [
        { name: "OPENAI_BASE_URL", value: "https://proxy.example", sensitive: false },
        { name: "OPENAI_API_KEY", value: "sk-test", sensitive: true },
      ],
      config: {
        binaryPath: "/opt/bin/codex-acp",
        homePath: "~/.codex-work",
        launchArgs: "-c 'model=\"o3\"' --flag",
        setupMode: "existing",
        customModels: [{ slug: "gpt-x", name: "GPT X" }],
      },
    };
    const saved = applyProviderInstanceMutationToAgents(agents, {
      operation: "upsert",
      instanceId: codexId,
      instance,
    });
    const codexAgent = saved.find((agent) => agent.id === "codex-acp");
    expect(codexAgent).toMatchObject({
      displayName: "Work Codex",
      command: "/opt/bin/codex-acp",
      args: ["-c", 'model="o3"', "--flag"],
      env: [
        { name: "OPENAI_BASE_URL", value: "https://proxy.example" },
        { name: "OPENAI_API_KEY", value: "sk-test" },
        { name: "CODEX_HOME", value: "~/.codex-work" },
      ],
    });

    // The overlay keeps what the agent record can't, and never a variable's value.
    const overlay = providerInstanceOverlay(instance);
    expect(overlay).toEqual({
      driver: codexDriver,
      accentColor: "#2563eb",
      environment: [{ name: "OPENAI_API_KEY", value: "", sensitive: true }],
      config: { setupMode: "existing", customModels: [{ slug: "gpt-x", name: "GPT X" }] },
    });

    const projected = providerInstancesFromAgents(saved, { [codexId]: overlay })[codexId];
    expect(projected).toEqual({
      driver: codexDriver,
      displayName: "Work Codex",
      accentColor: "#2563eb",
      enabled: true,
      environment: [
        { name: "OPENAI_BASE_URL", value: "https://proxy.example", sensitive: false },
        { name: "OPENAI_API_KEY", value: "sk-test", sensitive: true },
      ],
      config: {
        setupMode: "existing",
        customModels: [{ slug: "gpt-x", name: "GPT X" }],
        homePath: "~/.codex-work",
        binaryPath: "/opt/bin/codex-acp",
        launchArgs: "-c 'model=\"o3\"' --flag",
      },
    });

    // Cleared fields are omitted by the form and fall back to the defaults; a redacted value
    // keeps the stored one.
    const cleared = applyProviderInstanceMutationToAgents(saved, {
      operation: "upsert",
      instanceId: codexId,
      instance: {
        driver: codexDriver,
        enabled: true,
        environment: [{ name: "OPENAI_API_KEY", value: "", sensitive: true, valueRedacted: true }],
        config: {},
      },
    });
    expect(cleared.find((agent) => agent.id === "codex-acp")).toMatchObject({
      displayName: "Codex",
      command: "codex",
      args: [],
      env: [{ name: "OPENAI_API_KEY", value: "sk-test" }],
    });

    // A changed binary path keeps the instance's driver.
    expect(
      providerInstancesFromAgents(saved.map((agent) => ({ ...agent, command: "my-codex" })))[
        codexId
      ]?.driver,
    ).toBe("codex");

    expect(() =>
      applyProviderInstanceMutationToAgents(agents, {
        operation: "upsert",
        instanceId: codexId,
        instance: {
          driver: codexDriver,
          environment: [
            {
              name: "OPENAI_API_KEY",
              value: { provider: "onepassword", reference: "op://vault/item/key" },
              sensitive: true,
            } as unknown as ProviderInstanceEnvironmentVariable,
          ],
        },
      }),
    ).toThrow("secret references");
  });

  it("formats launch arguments the tokenizer reads back unchanged", () => {
    const args = ["--flag", "two words", "it's", "", 'say "hi"', "a=b,c/d"];
    expect(tokenizeCliArgs(formatLaunchArgs(args))).toEqual(args);
  });

  it("lists custom models and offers updates for KingsCode's own installs", () => {
    const codexId = ProviderInstanceId.make("codex");
    const config = mapSystemToServerConfig(
      sampleSystemInfo(),
      sampleEnvHealth(),
      sampleAppSettings(),
      {
        ...DEFAULT_SERVER_SETTINGS,
        providerInstances: {
          [codexId]: {
            driver: ProviderDriverKind.make("codex"),
            config: { customModels: ["gpt-x", { slug: "gpt-y", name: "GPT Y" }] },
          },
        },
      },
      new Map(),
      new Map([
        [
          "codex-acp",
          {
            agentId: "codex-acp",
            installId: null,
            phase: "idle",
            canInstall: true,
            downloadedBytes: 0,
            totalBytes: null,
            version: "1.0.0",
            installedVersion: "1.0.0",
            message: null,
          },
        ],
      ]),
      [],
      [],
      new Map([["codex-acp", "1.2.0"]]),
    );
    const codex = config.providers.find((provider) => provider.instanceId === codexId);
    expect(codex?.models.filter((model) => model.isCustom).map((model) => model.name)).toEqual([
      "gpt-x",
      "GPT Y",
    ]);
    expect(codex?.versionAdvisory).toMatchObject({
      status: "behind_latest",
      currentVersion: "1.0.0",
      latestVersion: "1.2.0",
      canUpdate: true,
    });
    expect(
      config.providers.find((provider) => provider.instanceId === "opencode")?.versionAdvisory,
    ).toBeUndefined();
  });

  it("maps Project and Thread records to shell representations", () => {
    const project: Project = {
      id: "proj-1",
      name: "KingsCode",
      rootPath: "/tmp/kingscode",
      defaultBranch: "main",
      setupScript: "pnpm install",
      trustClaudeSettings: false,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_005_000,
    };

    const projectShell = mapProjectToShell(project);
    expect(projectShell.id).toBe("proj-1");
    expect(projectShell.title).toBe("KingsCode");
    expect(projectShell.workspaceRoot).toBe("/tmp/kingscode");
    expect(projectShell.scripts).toHaveLength(1);

    const baseThread: Thread = {
      id: "thread-1",
      projectId: "proj-1",
      title: "Implement Phase 1",
      provider: "acp",
      providerAgentId: "opencode",
      model: "opencode-acp",
      providerSessionId: "sess-1",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: "main",
      baseRef: null,
      worktreePath: null,
      status: "waiting_approval",
      archived: false,
      lastSeq: 4,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_010_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };

    const waitingShell = mapThreadToShell(baseThread, 1);
    expect(waitingShell.status).toBe("waiting");
    expect(waitingShell.pendingRuntimeRequest).not.toBeNull();
    expect(waitingShell.archivedAt).toBeNull();

    const errorShell = mapThreadToShell({ ...baseThread, status: "error", archived: true });
    expect(errorShell.status).toBe("failed");
    expect(errorShell.archivedAt).not.toBeNull();
  });

  it("derives the sidebar state from the thread's latest turn", () => {
    const newThread: Thread = {
      id: "thread-1",
      projectId: "proj-1",
      title: "Turn state",
      provider: "acp",
      providerAgentId: "opencode",
      model: null,
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: "main",
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 0,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_010_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };
    const present = (changes: Partial<Thread>) =>
      asLaunchingThread(
        presentThreadShell(TEST_ENVIRONMENT_ID, mapThreadToShell({ ...newThread, ...changes })),
      );
    const turn = { latestTurnId: "turn-1", latestTurnStartedAtMs: 1_700_000_001_000 };
    const finishedTurn = { ...turn, latestTurnFinishedAtMs: 1_700_000_009_000 };

    const completed = present({ ...finishedTurn, latestTurnStatus: "completed" });
    expect(completed.latestRun).toMatchObject({
      runId: "turn-1",
      status: "completed",
      completedAt: "2023-11-14T22:13:29.000Z",
    });
    expect(completed.runtime?.activeRunId).toBeNull();
    expect(completed.latestUserMessageAt).toBe("2023-11-14T22:13:21.000Z");
    expect(resolveSidebarRowStatus(completed)).toBe("ready");
    expect(isThreadWorking(completed)).toBe(false);

    const running = present({ ...turn, status: "running", latestTurnStatus: "running" });
    expect(running.runtime).toMatchObject({ status: "running", activeRunId: "turn-1" });
    expect(running.latestRun?.completedAt).toBeNull();
    expect(resolveSidebarRowStatus(running)).toBe("working");
    expect(isThreadWorking(running)).toBe(true);

    const awaitingApproval = present({
      ...turn,
      status: "waiting_approval",
      latestTurnStatus: "running",
    });
    expect(awaitingApproval.runtime?.status).toBe("waiting");
    expect(resolveSidebarRowStatus(awaitingApproval)).toBe("approval");

    const interrupted = present({ ...finishedTurn, latestTurnStatus: "interrupted" });
    expect(interrupted.latestRun?.status).toBe("interrupted");
    expect(resolveSidebarRowStatus(interrupted)).toBe("ready");
    expect(isThreadWorking(interrupted)).toBe(false);

    const failed = present({ ...finishedTurn, status: "error", latestTurnStatus: "failed" });
    expect(failed.latestRun?.status).toBe("failed");
    expect(resolveSidebarRowStatus(failed)).toBe("failed");
    expect(isThreadWorking(failed)).toBe(false);

    // With no turn yet there is no run, so only a client's own launch reads as preparing.
    const unsent = presentThreadShell(TEST_ENVIRONMENT_ID, mapThreadToShell(newThread));
    expect(unsent.latestRun).toBeNull();
    expect(unsent.runtime).toBeNull();
  });

  it("projects the latest queue as queued runs, held while no turn runs", () => {
    const thread: Thread = {
      id: "thread-q",
      projectId: "proj-1",
      title: "Queue Test",
      provider: "acp",
      providerAgentId: "opencode",
      model: null,
      providerSessionId: "sess-1",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 3,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_020_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };
    const queued = (id: string, text: string, position: number) => ({
      id,
      threadId: "thread-q",
      position,
      text,
      attachments: [],
      messageId: `msg-${id}`,
      model: null,
      configValues: [],
      createdAtMs: 1_700_000_010_000 + position,
    });
    const events: ThreadEventRecord[] = [
      {
        threadId: "thread-q",
        seq: 1,
        turnId: null,
        createdAtMs: 1_700_000_010_000,
        event: {
          kind: "queue_updated",
          thread_id: "thread-q",
          queued: [queued("q-stale", "stale", 1)],
        },
      },
      {
        threadId: "thread-q",
        seq: 2,
        turnId: null,
        createdAtMs: 1_700_000_011_000,
        event: {
          kind: "queue_updated",
          thread_id: "thread-q",
          queued: [queued("q-steer", "steer first", 0), queued("q-next", "then this", 2)],
        },
      },
    ];

    const idle = buildThreadProjection({ thread, turns: [], events });
    const queuedRuns = idle.runs.filter((run) => run.status === "queued");
    expect(queuedRuns.map((run) => [run.id, run.queuePosition, run.queueHeld])).toEqual([
      ["q-steer", 1, true],
      ["q-next", 2, true],
    ]);
    expect(idle.messages.find((message) => message.id === "msg-q-next")?.text).toBe("then this");

    const running = buildThreadProjection({
      thread: { ...thread, status: "running" },
      turns: [],
      events,
    });
    expect(
      running.runs.filter((run) => run.status === "queued").every((run) => !run.queueHeld),
    ).toBe(true);
  });

  it("folds durable events, in-flight messages, live deltas, and bounded tool output into ThreadProjection", () => {
    const thread: Thread = {
      id: "thread-1",
      projectId: "proj-1",
      title: "Streaming Test",
      provider: "acp",
      providerAgentId: "opencode",
      model: null,
      providerSessionId: "sess-1",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "running",
      archived: false,
      lastSeq: 6,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_020_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };

    const turns: Turn[] = [
      {
        id: "turn-1",
        threadId: "thread-1",
        turnIndex: 0,
        status: "running",
        headSha: null,
        preTurnCommitSha: null,
        preTurnIndexSha: null,
        preTurnRef: null,
        postTurnCommitSha: null,
        postTurnRef: null,
        inputTokens: null,
        outputTokens: null,
        contextUsedTokens: null,
        contextWindowTokens: null,
        costUsd: null,
        startedAtMs: 1_700_000_001_000,
        finishedAtMs: null,
        checkpointStatus: null,
        checkpointWarning: null,
        checkpointFiles: [],
      },
    ];

    const unanswered = buildThreadProjection({ thread, turns, events: [] });
    expect(unanswered.providerTurns).toHaveLength(0);
    expect(unanswered.runs[0]?.activeAttemptId).toBeNull();

    const hugeOutput = Array.from({ length: 500 }, (_, i) => `line-${i}`).join("\n");

    const events: ThreadEventRecord[] = [
      {
        threadId: "thread-1",
        seq: 1,
        turnId: "turn-1",
        createdAtMs: 1_700_000_001_000,
        event: {
          kind: "turn_started",
          thread_id: "thread-1",
          turn_id: "turn-1",
          turn_index: 0,
          started_at_ms: 1_700_000_001_000,
        },
      },
      {
        threadId: "thread-1",
        seq: 2,
        turnId: "turn-1",
        createdAtMs: 1_700_000_002_000,
        event: {
          kind: "user_message",
          thread_id: "thread-1",
          turn_id: "turn-1",
          message_id: "msg-user-1",
          text: "Run cargo test",
          attachments: [],
        },
      },
      {
        threadId: "thread-1",
        seq: 3,
        turnId: "turn-1",
        createdAtMs: 1_700_000_003_000,
        event: {
          kind: "thinking_completed",
          thread_id: "thread-1",
          turn_id: "turn-1",
          message_id: "msg-asst-1",
          content_index: 0,
          text: "Running test suite",
        },
      },
      {
        threadId: "thread-1",
        seq: 4,
        turnId: "turn-1",
        createdAtMs: 1_700_000_004_000,
        event: {
          kind: "tool_call_started",
          thread_id: "thread-1",
          turn_id: "turn-1",
          call_id: "call-1",
          title: "cargo test",
          tool_kind: "bash",
          raw_input: { command: "cargo test" },
        },
      },
      {
        threadId: "thread-1",
        seq: 5,
        turnId: "turn-1",
        createdAtMs: 1_700_000_005_000,
        event: {
          kind: "tool_call_finished",
          thread_id: "thread-1",
          turn_id: "turn-1",
          call_id: "call-1",
          status: "completed",
          output: hugeOutput,
          raw_output: null,
        },
      },
      {
        threadId: "thread-1",
        seq: 6,
        turnId: "turn-1",
        createdAtMs: 1_700_000_006_000,
        event: {
          kind: "plan_updated",
          thread_id: "thread-1",
          turn_id: "turn-1",
          entries: [{ content: "Verify output", priority: "high", status: "in_progress" }],
        },
      },
    ];

    const projection = buildThreadProjection({
      thread,
      turns,
      events,
      inFlight: {
        messages: [
          {
            turnId: "turn-1",
            messageId: "msg-asst-2",
            kind: "text",
            contentIndex: 0,
            text: "Working on ",
          },
        ],
        pendingApprovals: [
          {
            id: "appr-1",
            threadId: "thread-1",
            turnId: "turn-1",
            toolName: "bash",
            summary: "Allow deleting temp file?",
            payload: {},
            status: "pending",
            createdAtMs: 1_700_000_007_000,
            resolvedAtMs: null,
            ruleCandidate: { toolKind: "execute", pattern: "rm tmp.txt" },
          },
        ],
      },
      liveDeltas: [
        {
          kind: "text_delta",
          thread_id: "thread-1",
          turn_id: "turn-1",
          message_id: "msg-asst-2",
          content_index: 0,
          offset: 11,
          text: "the fix...",
        },
      ],
    });

    expect(projection.runs).toHaveLength(1);
    expect(projection.providerTurns).toMatchObject([
      { runAttemptId: projection.runs[0]?.activeAttemptId, status: "running" },
    ]);
    expect(projection.messages).toHaveLength(2);
    expect(projection.messages[1]?.text).toBe("Working on the fix...");
    expect(projection.messages[1]?.streaming).toBe(true);

    const toolItem = projection.turnItems.find((item) => item.type === "command_execution");
    expect(toolItem?.type).toBe("command_execution");
    if (toolItem && toolItem.type === "command_execution") {
      expect(toolItem.output).toContain("output truncated: 500 lines");
    }

    expect(projection.plans).toHaveLength(1);
    expect(projection.runtimeRequests).toHaveLength(1);
    expect(projection.visibleTurnItems).toHaveLength(projection.turnItems.length);

    // claude-agent-acp starts a command as "Terminal" and names it in a later update.
    const toolEvent = (seq: number, event: Record<string, unknown>): ThreadEventRecord =>
      ({
        threadId: "thread-1",
        seq,
        turnId: "turn-1",
        createdAtMs: 1_700_000_000_000 + seq,
        event: { thread_id: "thread-1", turn_id: "turn-1", call_id: "call-t", ...event },
      }) as ThreadEventRecord;
    const renamed = buildThreadProjection({
      thread,
      turns,
      events: [
        events[0]!,
        toolEvent(2, {
          kind: "tool_call_started",
          title: "Terminal",
          tool_kind: "execute",
          raw_input: {},
        }),
        toolEvent(3, {
          kind: "tool_call_updated",
          status: "in_progress",
          title: "ls -la",
          output: null,
          raw_output: null,
        }),
        toolEvent(4, {
          kind: "tool_call_updated",
          status: "in_progress",
          title: null,
          output: null,
          raw_output: null,
        }),
      ],
    });
    const renamedTool = renamed.turnItems.find((item) => item.type === "command_execution");
    expect(renamedTool?.type === "command_execution" ? renamedTool.input : null).toBe("ls -la");
  });

  it("lists a launched thread in the shell without waiting for the daemon's broadcast", async () => {
    // A new thread's page subscribes to its detail only once the shell lists the thread, so a
    // missed `thread_updated` broadcast used to leave it showing "Starting <provider>" forever.
    const createdThread: Thread = {
      id: "thread-launched",
      projectId: "proj-1",
      title: "Hello",
      provider: "claude-code",
      providerAgentId: "claude-code",
      model: "opus",
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 0,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        if (method === "thread.create") return { thread: createdThread } as T;
        if (method === "turn.send") return {} as T;
        if (method === "thread.get") {
          return { thread: createdThread, turns: [], pendingApprovals: [] } as T;
        }
        // No thread in the reply, so only the launch itself can list the thread.
        if (method === "thread.generate_title") return {} as T;
        if (method === "git.project_identities") return { identities: [] } as T;
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
      // The snapshot arrives, but no `thread_updated` event ever follows.
      subscribeGlobalThreads: (callbacks: GlobalThreadsCallbacks) => {
        callbacks.onInitialSnapshot({ projects: [], threads: [], pendingApprovalsCount: 0 });
        return () => undefined;
      },
    } as unknown as KingsCodeDaemonClient;

    const shellEvents = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const fiber = yield* Effect.forkChild(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
              Stream.take(3),
              Stream.runCollect,
            ),
          );
          // Let the shell stream subscribe before the launch.
          yield* Effect.sleep("20 millis");
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.launchThread]({
            commandId: "command-launch",
            threadId: "thread-launched",
            projectId: "proj-1",
            title: "Hello",
            modelSelection: {
              instanceId: ProviderInstanceId.make("claudeAgent"),
              model: "opus",
              options: [],
            },
            runtimeMode: "full-access",
            interactionMode: "default",
            workspaceStrategy: { type: "root" },
            initialMessage: { messageId: "message-launch", text: "Hello", attachments: [] },
          } as never);
          return yield* Fiber.join(fiber);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(shellEvents.map((event) => event.kind)).toEqual([
      "snapshot",
      "synchronized",
      "thread.updated",
    ]);
    const listed = shellEvents[2];
    expect(listed?.kind === "thread.updated" ? listed.thread.id : null).toBe("thread-launched");
  });

  it("emits server lifecycle welcome/ready and shell snapshot/synchronized on connect", async () => {
    const project: Project = {
      id: "proj-connect-1",
      name: "KingsCode",
      rootPath: "/tmp/kingscode",
      defaultBranch: "main",
      setupScript: null,
      trustClaudeSettings: false,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
    };

    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") {
          return sampleSystemInfo() as T;
        }
        if (method === "system.env_health") {
          return sampleEnvHealth() as T;
        }
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
      subscribeGlobalThreads: (callbacks: GlobalThreadsCallbacks) => {
        const snapshot: ThreadsSubscribeResult = {
          projects: [project],
          threads: [],
          pendingApprovalsCount: 0,
        };
        callbacks.onInitialSnapshot(snapshot);
        return () => undefined;
      },
    } as unknown as KingsCodeDaemonClient;

    const { lifecycleEvents, shellEvents } = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const lifecycleEvents = yield* session.client[WS_METHODS.subscribeServerLifecycle](
            {},
          ).pipe(Stream.take(2), Stream.runCollect);
          const shellEvents = yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell](
            {},
          ).pipe(Stream.take(2), Stream.runCollect);
          return {
            lifecycleEvents,
            shellEvents,
          };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(lifecycleEvents).toHaveLength(2);
    expect(lifecycleEvents[0]?.type).toBe("welcome");
    if (lifecycleEvents[0]?.type === "welcome") {
      expect(lifecycleEvents[0].payload.bootstrapStatus).toBe("complete");
    }
    expect(lifecycleEvents[1]?.type).toBe("ready");

    expect(shellEvents).toHaveLength(2);
    expect(shellEvents[0]?.kind).toBe("snapshot");
    if (shellEvents[0]?.kind === "snapshot") {
      expect(shellEvents[0].snapshot.projects).toHaveLength(1);
    }
    expect(shellEvents[1]?.kind).toBe("synchronized");
  });

  it("pushes settings and provider statuses to config subscribers after adding a provider", async () => {
    const savedSettings: Array<AppSettings> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.ui_settings_set") return params as T;
        if (method === "system.settings_set") {
          const { settings } = params as { readonly settings: AppSettings };
          savedSettings.push(settings);
          return { settings } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const events = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const [collected] = yield* Effect.all(
            [
              session.client[WS_METHODS.subscribeServerConfig]({}).pipe(
                Stream.take(3),
                Stream.runCollect,
              ),
              Effect.sleep("20 millis").pipe(
                Effect.andThen(
                  session.client[WS_METHODS.serverUpdateSettings]({
                    patch: {},
                    providerInstanceMutation: {
                      operation: "create",
                      instanceId: ProviderInstanceId.make("claudeAgent_2"),
                      instance: { driver: ProviderDriverKind.make("claudeAgent"), enabled: true },
                    },
                  }),
                ),
              ),
            ],
            { concurrency: "unbounded" },
          );
          return collected;
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(savedSettings.at(-1)?.acpAgents.map((agent) => agent.id)).toContain("claudeAgent_2");
    expect(events.map((event) => event.type)).toEqual([
      "snapshot",
      "settingsUpdated",
      "providerStatuses",
    ]);
    const [, settingsEvent, statusesEvent] = events;
    if (settingsEvent?.type === "settingsUpdated") {
      expect(Object.keys(settingsEvent.payload.settings.providerInstances)).toContain(
        "claudeAgent_2",
      );
    }
    if (statusesEvent?.type === "providerStatuses") {
      expect(statusesEvent.payload.providers.map((provider) => provider.instanceId)).toContain(
        "claudeAgent_2",
      );
    }
  });

  it("tells the user how to install a missing bundled agent, and keeps the generic reason for others", () => {
    const missingAgentHealth = (command: string) => ({
      name: command,
      command,
      found: false,
      path: null,
      version: null,
      meetsMinimum: false,
      error: `'${command}' was not found on PATH`,
    });
    const envHealth: EnvHealth = {
      ...sampleEnvHealth(),
      acpAgents: ["claude-agent-acp", "opencode", "my-agent"].map(missingAgentHealth),
    };
    const customAgent = {
      id: "my-agent",
      displayName: "My Agent",
      command: "my-agent",
      args: [],
      defaultModel: null,
      enabled: true,
      provider: "acp" as const,
      env: [],
    };
    const config = mapSystemToServerConfig(sampleSystemInfo(), envHealth, {
      ...sampleAppSettings(),
      acpAgents: [...sampleAppSettings().acpAgents, customAgent],
    });
    const messageFor = (displayName: string) =>
      config.providers.find((provider) => provider.displayName === displayName)?.message;

    expect(messageFor("Claude Code (ACP)")).toBe(
      "Claude Code isn't installed yet. Install it from Settings → Providers.",
    );
    expect(messageFor("OpenCode")).toBe(
      "OpenCode isn't installed yet. Install it from Settings → Providers.",
    );
    expect(messageFor("My Agent")).toBe("'my-agent' was not found on PATH");
    expect(
      config.providers.find((provider) => provider.displayName === "My Agent")?.setup,
    ).toBeUndefined();
  });

  it("applies the UI settings saved on the daemon when the session connects", async () => {
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          // A stale providerInstances entry must not break the decode or override the agents.
          return {
            settings: {
              fastWorktreeCheckout: true,
              providerHealthRefreshInterval: 120_000,
              providerInstances: "stale",
            },
          } satisfies SystemUiSettingsGetResult as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const settings = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          return yield* session.client[WS_METHODS.serverGetSettings]({});
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(settings.fastWorktreeCheckout).toBe(true);
    expect(Duration.toMillis(settings.providerHealthRefreshInterval)).toBe(120_000);
    expect(Object.keys(settings.providerInstances).sort()).toEqual([
      "antigravity",
      "claude-agent-acp",
      "claudeAgent",
      "codex",
      "opencode",
    ]);
  });

  it("saves UI server settings and provider overlays, never variable values, to the daemon", async () => {
    const savedBlobs: Array<unknown> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.ui_settings_set") {
          const { settings } = params as { readonly settings: unknown };
          savedBlobs.push(settings);
          return { settings } as T;
        }
        if (method === "system.settings_set") {
          return { settings: (params as { readonly settings: AppSettings }).settings } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[WS_METHODS.serverUpdateSettings]({
            patch: {
              fastWorktreeCheckout: true,
              providerHealthRefreshInterval: Duration.minutes(2),
            },
          });
          const saved = yield* session.client[WS_METHODS.serverUpdateSettings]({
            patch: {},
            providerInstanceMutation: {
              operation: "upsert",
              instanceId: ProviderInstanceId.make("codex"),
              instance: {
                driver: ProviderDriverKind.make("codex"),
                accentColor: "#2563eb",
                enabled: true,
                environment: [{ name: "OPENAI_API_KEY", value: "sk-test", sensitive: true }],
                config: { binaryPath: "codex-acp" },
              },
            },
          });
          expect(saved.providerInstances["codex" as ProviderInstanceId]).toMatchObject({
            accentColor: "#2563eb",
            environment: [{ name: "OPENAI_API_KEY", value: "sk-test", sensitive: true }],
          });
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(savedBlobs).toHaveLength(2);
    expect(savedBlobs[0]).toMatchObject({
      fastWorktreeCheckout: true,
      providerHealthRefreshInterval: 120_000,
      providerInstances: {},
    });
    expect((savedBlobs[1] as Record<string, unknown>).providerInstances).toEqual({
      codex: {
        driver: "codex",
        accentColor: "#2563eb",
        environment: [{ name: "OPENAI_API_KEY", value: "", sensitive: true }],
      },
    });
  });

  it("merges settings patches per project override, null removals, and model favorites", async () => {
    const savedBlobs: Array<Record<string, unknown>> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.ui_settings_set") {
          const { settings } = params as { readonly settings: Record<string, unknown> };
          savedBlobs.push(settings);
          return { settings } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;
    const projectA = ProjectId.make("project-a");
    const projectB = ProjectId.make("project-b");

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const update = session.client[WS_METHODS.serverUpdateSettings];
          yield* update({
            patch: {
              projectSettingsOverrides: { [projectA]: { newWorktreesStartFromOrigin: true } },
            },
          });
          yield* update({
            patch: { projectSettingsOverrides: { [projectB]: { defaultAutoPull: true } } },
          });
          // Editing A keeps B.
          const edited = yield* update({
            patch: { projectSettingsOverrides: { [projectA]: { defaultAutoPull: false } } },
          });
          expect(edited.projectSettingsOverrides[projectB]).toMatchObject({
            defaultAutoPull: true,
          });
          expect(edited.projectSettingsOverrides[projectA]).toMatchObject({
            defaultAutoPull: false,
          });
          // Clearing B's only override removes the entry and still encodes.
          const cleared = yield* update({
            patch: { projectSettingsOverrides: { [projectB]: null } },
          });
          expect(cleared.projectSettingsOverrides[projectB]).toBeUndefined();
          expect(cleared.projectSettingsOverrides[projectA]).toBeDefined();
          const favorited = yield* update({
            patch: {
              setModelFavorites: [
                { provider: ProviderDriverKind.make("codex"), model: "gpt-x", favorite: true },
              ],
            },
          });
          expect(favorited.favorites).toEqual([{ provider: "codex", model: "gpt-x" }]);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(savedBlobs).toHaveLength(5);
    const overridesOf = (blob: Record<string, unknown>) =>
      blob.projectSettingsOverrides as Record<string, unknown>;
    expect(Object.keys(overridesOf(savedBlobs[2]!)).sort()).toEqual(["project-a", "project-b"]);
    expect(Object.keys(overridesOf(savedBlobs[3]!))).toEqual(["project-a"]);
    expect(savedBlobs[4]!.favorites).toEqual([{ provider: "codex", model: "gpt-x" }]);
  });

  it("checks managed provider versions only while update checks are enabled", async () => {
    const run = async (enableProviderUpdateChecks: boolean) => {
      const latestCalls: Array<unknown> = [];
      const mockClient = {
        ensureConnected: async () => undefined,
        request: async <T>(method: string, params?: unknown): Promise<T> => {
          if (method === "system.info") return sampleSystemInfo() as T;
          if (method === "system.env_health") return sampleEnvHealth() as T;
          if (method === "system.settings_get") {
            return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
          }
          if (method === "system.ui_settings_get") {
            return {
              settings: {
                enableProviderUpdateChecks,
              } as unknown as SystemUiSettingsGetResult["settings"],
            } satisfies SystemUiSettingsGetResult as T;
          }
          if (method === "agent.install.status") {
            const { agentId } = params as { readonly agentId: string };
            return {
              install: {
                agentId,
                installId: null,
                phase: "idle",
                downloadedBytes: 0,
                totalBytes: null,
                version: null,
                installedVersion: "1.0.0",
                message: null,
              },
            } as T;
          }
          if (method === "agent.install.latest") {
            latestCalls.push(params);
            return { latestVersion: "2.0.0" } as T;
          }
          if (method === "agent.probe") throw new Error("probe unavailable");
          throw new Error(`Unexpected mock RPC method: ${method}`);
        },
      } as unknown as KingsCodeDaemonClient;
      const config = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const factory = yield* RpcSessionFactory;
            const session = yield* factory.connect(preparedKingsCodeConnection());
            yield* Effect.sleep("60 millis");
            return yield* session.client[WS_METHODS.serverGetConfig]({});
          }),
        ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
      );
      return { latestCalls, config };
    };

    const disabled = await run(false);
    expect(disabled.latestCalls).toEqual([]);

    const enabled = await run(true);
    expect(enabled.latestCalls.length).toBeGreaterThan(0);
    const advisories = enabled.config.providers.flatMap((p) =>
      p.versionAdvisory?.status === "behind_latest" ? [p.versionAdvisory] : [],
    );
    expect(advisories.length).toBeGreaterThan(0);
    // Managed installs update in place, so the advisory offers a one-click update, not a command.
    expect(advisories[0]).toMatchObject({ canUpdate: true, updateCommand: null });
  });

  it("fails the settings update when the daemon cannot save the UI settings", async () => {
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.ui_settings_set") throw new Error("database is locked");
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const error = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          return yield* session.client[WS_METHODS.serverUpdateSettings]({
            patch: { fastWorktreeCheckout: true },
          }).pipe(Effect.flip);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(error).toMatchObject({ message: "database is locked" });
  });

  it("treats blank or nullish primary bearer tokens as absent Option.none()", () => {
    expect(Option.isNone(parsePrimaryBearerTokenOption(""))).toBe(true);
    expect(Option.isNone(parsePrimaryBearerTokenOption("   "))).toBe(true);
    expect(Option.isNone(parsePrimaryBearerTokenOption(null))).toBe(true);
    expect(Option.isNone(parsePrimaryBearerTokenOption(undefined))).toBe(true);
  });

  it("drives Antigravity paste-code sign-in with a credentials form and verifying phase", async () => {
    const calls: Array<{ readonly method: string; readonly params: unknown }> = [];
    const agyProbe = (authenticated: boolean): AgentProbe => ({
      agentId: "antigravity-acp",
      probedAtMs: authenticated ? 1_700_000_002_000 : 1_700_000_000_000,
      agentName: "Antigravity ACP Server",
      agentVersion: "1.5.13",
      configOptions: [],
      authState: authenticated ? "authenticated" : "unauthenticated",
      account: null,
      authMethods: [
        {
          id: "terminal-login",
          name: "Log in from the terminal",
          description: null,
          kind: "terminal",
          command: "agy",
          args: ["acp", "--login"],
        },
      ],
      canLogout: true,
      slashCommands: [],
      error: null,
    });

    let authenticated = false;
    const login = (overrides: Partial<AgentLogin>): AgentLogin => ({
      loginId: "agy-login-1",
      agentId: "antigravity-acp",
      methodId: "terminal-login",
      phase: "running",
      output: "",
      authorizationUrl: null,
      userCode: null,
      exitCode: null,
      message: null,
      ...overrides,
    });
    let statusPolls = 0;
    let submittedCode = false;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        calls.push({ method, params });
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "agent.probe") {
          const { agentId, refresh } = params as {
            readonly agentId: string;
            readonly refresh: boolean;
          };
          if (agentId !== "antigravity-acp") throw new Error("probe unavailable");
          return { probe: agyProbe(refresh && submittedCode) } as T;
        }
        if (method === "agent.login.start") {
          return { login: login({ output: "Starting..." }) } as T;
        }
        if (method === "agent.login.status") {
          statusPolls += 1;
          if (!submittedCode) {
            return {
              login: login({
                output: "Open https://accounts.google.com/o/oauth2/auth?x=1",
                authorizationUrl: "https://accounts.google.com/o/oauth2/auth?x=1",
              }),
            } as T;
          }
          return {
            login: login(
              statusPolls < 3
                ? {
                    authorizationUrl: "https://accounts.google.com/o/oauth2/auth?x=1",
                  }
                : { phase: "succeeded", exitCode: 0 },
            ),
          } as T;
        }
        if (method === "agent.login.input") {
          submittedCode = true;
          return {
            login: login({ authorizationUrl: "https://accounts.google.com/o/oauth2/auth?x=1" }),
          } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const instanceId = ProviderInstanceId.make("antigravity");
    const states = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* Effect.sleep("20 millis");
          const [collected] = yield* Effect.all(
            [
              session.client[WS_METHODS.providerAuthSubscribe]({ instanceId }).pipe(
                Stream.takeUntil((state) => state.phase === "succeeded"),
                Stream.runCollect,
              ),
              Effect.gen(function* () {
                yield* Effect.sleep("20 millis");
                yield* session.client[WS_METHODS.providerAuthStart]({ instanceId });
                yield* Effect.sleep("600 millis");
                yield* session.client[WS_METHODS.providerAuthRespond]({
                  instanceId,
                  flowId: "agy-login-1",
                  interactionId: "agy-login-1",
                  response: { type: "credentials", values: { code: "  oauth-code-abc  " } },
                });
              }),
            ],
            { concurrency: "unbounded" },
          );
          return collected;
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    for (const state of states) {
      expect(Schema.is(Schema.toType(ProviderAuthState))(state)).toBe(true);
    }
    const phases = states.map((s) => s.phase).filter((p, i, all) => p !== all[i - 1]);
    expect(phases).toEqual(["idle", "starting", "waiting", "verifying", "succeeded"]);
    const waitingState = states.find((s) => s.phase === "waiting");
    expect(waitingState).toMatchObject({
      authorizationUrl: "https://accounts.google.com/o/oauth2/auth?x=1",
      interaction: {
        type: "credentials",
        id: "agy-login-1",
        fields: [{ name: "code", label: "Code from the Antigravity page", secret: false }],
      },
    });
    expect(calls.filter((c) => c.method === "agent.login.input")).toEqual([
      { method: "agent.login.input", params: { loginId: "agy-login-1", data: "oauth-code-abc\n" } },
    ]);
  });

  it("maps Codex agent-kind auth flows to browser waiting and deviceCode interactions", async () => {
    const codexProbe = (authenticated: boolean): AgentProbe => ({
      agentId: "codex-acp",
      probedAtMs: authenticated ? 1_700_000_002_000 : 1_700_000_000_000,
      agentName: "@agentclientprotocol/codex-acp",
      agentVersion: "2.12.1",
      configOptions: [],
      authState: authenticated ? "authenticated" : "unauthenticated",
      account: null,
      authMethods: [
        {
          id: "chat-gpt",
          name: "ChatGPT",
          description: null,
          kind: "agent",
          command: "codex-acp",
          args: [],
        },
        {
          id: "chat-gpt-device-code",
          name: "ChatGPT (device code)",
          description: null,
          kind: "agent",
          command: "codex-acp",
          args: [],
        },
      ],
      canLogout: true,
      slashCommands: [],
      error: null,
    });

    let authenticated = false;
    let currentMethod = "chat-gpt";
    let statusCalls = 0;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "agent.probe") {
          const { agentId, refresh } = params as {
            readonly agentId: string;
            readonly refresh: boolean;
          };
          if (agentId !== "codex-acp") throw new Error("probe unavailable");
          return { probe: codexProbe(refresh) } as T;
        }
        if (method === "agent.login.start") {
          const { methodId } = params as { readonly methodId?: string };
          currentMethod = methodId ?? "chat-gpt";
          statusCalls = 0;
          return {
            login: {
              loginId: `codex-${currentMethod}`,
              agentId: "codex-acp",
              methodId: currentMethod,
              phase: "running",
              output: "",
              authorizationUrl: null,
              userCode: null,
              exitCode: null,
              message: null,
            } satisfies AgentLogin,
          } as T;
        }
        if (method === "agent.login.status") {
          statusCalls += 1;
          const isDevice = currentMethod === "chat-gpt-device-code";
          return {
            login: {
              loginId: `codex-${currentMethod}`,
              agentId: "codex-acp",
              methodId: currentMethod,
              phase: statusCalls >= 2 ? "succeeded" : "running",
              output: "",
              authorizationUrl: isDevice ? "https://auth.openai.com/codex/device" : null,
              userCode: isDevice ? "ABCD-1234" : null,
              exitCode: statusCalls >= 2 ? 0 : null,
              message: null,
            } satisfies AgentLogin,
          } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const instanceId = ProviderInstanceId.make("codex");
    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* Effect.sleep("20 millis");
          const [browserStates] = yield* Effect.all(
            [
              session.client[WS_METHODS.providerAuthSubscribe]({ instanceId }).pipe(
                Stream.takeUntil((s) => s.phase === "succeeded"),
                Stream.runCollect,
              ),
              Effect.sleep("20 millis").pipe(
                Effect.andThen(
                  session.client[WS_METHODS.providerAuthStart]({
                    instanceId,
                    methodId: "chat-gpt",
                  }),
                ),
              ),
            ],
            { concurrency: "unbounded" },
          );
          const [deviceStates] = yield* Effect.all(
            [
              session.client[WS_METHODS.providerAuthSubscribe]({ instanceId }).pipe(
                // Skip the previous sign-in's settled `"succeeded"` state emitted on subscribe.
                Stream.dropWhile((s) => s.phase === "succeeded"),
                Stream.takeUntil((s) => s.phase === "succeeded"),
                Stream.runCollect,
              ),
              Effect.sleep("20 millis").pipe(
                Effect.andThen(
                  session.client[WS_METHODS.providerAuthStart]({
                    instanceId,
                    methodId: "chat-gpt-device-code",
                  }),
                ),
              ),
            ],
            { concurrency: "unbounded" },
          );
          return { browserStates, deviceStates };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    const browserWaiting = result.browserStates.find((s) => s.phase === "waiting");
    expect(browserWaiting?.interaction).toBeNull();
    expect(browserWaiting?.methods).toEqual([
      { id: "chat-gpt", name: "ChatGPT", description: null, type: "agent" },
      {
        id: "chat-gpt-device-code",
        name: "ChatGPT (device code)",
        description: null,
        type: "agent",
      },
    ]);

    const deviceWaitings = result.deviceStates.filter((s) => s.phase === "waiting");
    expect(deviceWaitings.at(-1)?.interaction).toEqual({
      type: "deviceCode",
      id: "codex-chat-gpt-device-code",
      url: "https://auth.openai.com/codex/device",
      userCode: "ABCD-1234",
    });
  });

  it("streams managed provider install progress, refreshes health on success, and supports removal", async () => {
    const calls: Array<string> = [];
    let installed = false;
    let statusPolls = 0;
    const baseInstall = (overrides: Partial<AgentInstall>): AgentInstall => ({
      agentId: "codex-acp",
      installId: "inst-1",
      phase: "idle",
      canInstall: true,
      downloadedBytes: 0,
      totalBytes: null,
      version: null,
      installedVersion: installed ? "2.12.1" : null,
      message: null,
      ...overrides,
    });
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        calls.push(method);
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") {
          const base = sampleEnvHealth();
          return {
            ...base,
            acpAgents: base.acpAgents.map((agent) =>
              agent.command === "codex-acp"
                ? {
                    ...agent,
                    found: installed,
                    path: installed ? "/data/bin/codex-acp" : null,
                    version: installed ? "2.12.1" : null,
                    meetsMinimum: installed,
                    error: installed ? null : "not found",
                  }
                : agent,
            ),
          } satisfies EnvHealth as T;
        }
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "agent.probe") {
          const { agentId } = params as { readonly agentId: string };
          if (agentId !== "codex-acp") throw new Error("probe unavailable");
          return {
            probe: sampleClaudeProbe({
              agentId: "codex-acp",
              agentVersion: installed ? "2.12.1" : null,
              error: installed ? null : "missing",
            }),
          } as T;
        }
        if (method === "agent.install.status") {
          const { agentId } = params as { readonly agentId: string };
          if (agentId !== "codex-acp") {
            return { install: { ...baseInstall({ installId: null }), agentId } } as T;
          }
          statusPolls += 1;
          if (!installed && statusPolls === 1) {
            return { install: baseInstall({ installId: null }) } as T;
          }
          if (statusPolls === 2) {
            return {
              install: baseInstall({ phase: "extracting", version: "2.12.1" }),
            } as T;
          }
          installed = true;
          return {
            install: baseInstall({
              phase: "succeeded",
              version: "2.12.1",
              installedVersion: "2.12.1",
            }),
          } as T;
        }
        if (method === "agent.install.start") {
          return {
            install: baseInstall({
              phase: "downloading",
              downloadedBytes: 512,
              totalBytes: 1024,
              version: "2.12.1",
            }),
          } as T;
        }
        if (method === "agent.install.remove") {
          installed = false;
          return {
            install: baseInstall({ installId: null, phase: "idle", installedVersion: null }),
          } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const instanceId = ProviderInstanceId.make("codex");
    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* Effect.sleep("20 millis");
          const [states] = yield* Effect.all(
            [
              session.client[WS_METHODS.providerInstallSubscribe]({ instanceId }).pipe(
                Stream.takeUntil((s) => s.phase === "succeeded"),
                Stream.runCollect,
              ),
              Effect.sleep("40 millis").pipe(
                Effect.andThen(session.client[WS_METHODS.providerInstallStart]({ instanceId })),
              ),
            ],
            { concurrency: "unbounded" },
          );
          yield* Effect.sleep("30 millis");
          const afterInstall = yield* session.client[WS_METHODS.serverGetConfig]({});
          const removed = yield* session.client[WS_METHODS.providerInstallRemove]({ instanceId });
          const afterRemove = yield* session.client[WS_METHODS.serverGetConfig]({});
          return { states, afterInstall, removed, afterRemove };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    for (const state of result.states) {
      expect(Schema.is(Schema.toType(ProviderInstallState))(state)).toBe(true);
    }
    expect(result.states.map((s) => s.phase)).toEqual([
      "idle",
      "downloading",
      "extracting",
      "succeeded",
    ]);
    expect(result.states.at(-1)).toMatchObject({
      installedVersion: "2.12.1",
      canRemove: true,
    });
    expect(result.afterInstall.providers.find((p) => p.instanceId === instanceId)?.installed).toBe(
      true,
    );
    expect(result.removed).toMatchObject({
      phase: "idle",
      installedVersion: null,
      canRemove: false,
    });
    expect(result.afterRemove.providers.find((p) => p.instanceId === instanceId)?.installed).toBe(
      false,
    );
    expect(calls).toContain("system.env_health");
  });

  it("maps probe.slashCommands into ServerProvider.slashCommands with deduplication and normalized names", () => {
    const probe = sampleClaudeProbe({
      slashCommands: [
        { name: "/help", description: " Show help ", inputHint: null },
        { name: "help", description: "Duplicate", inputHint: "<ignored>" },
        { name: " /plan ", description: "Create a plan", inputHint: " <topic> " },
        { name: "  ", description: "Blank", inputHint: null },
      ],
    });
    const config = mapSystemToServerConfig(
      sampleSystemInfo(),
      sampleEnvHealth(),
      sampleAppSettings(),
      undefined,
      new Map([[probe.agentId, probe]]),
    );

    const claude = config.providers.find(
      (provider) => provider.instanceId === ProviderInstanceId.make("claude-agent-acp"),
    );
    expect(claude?.slashCommands).toEqual([
      { name: "help", description: "Show help" },
      { name: "plan", description: "Create a plan", input: { hint: "<topic>" } },
    ]);
  });

  it("serves archived shell snapshots from project.list and thread.list(includeArchived: true)", async () => {
    const calls: Array<{ method: string; params: unknown }> = [];
    const activeThread: Thread = {
      id: "thread-active",
      projectId: "proj-1",
      title: "Active",
      provider: "acp",
      providerAgentId: "claude-agent-acp",
      model: "opus",
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 1,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };
    const archivedThread: Thread = {
      ...activeThread,
      id: "thread-archived",
      title: "Archived",
      status: "waiting_approval",
      archived: true,
      lastSeq: 4,
    };
    const project: Project = {
      id: "proj-1",
      name: "KingsCode",
      rootPath: "/tmp/kingscode",
      defaultBranch: "main",
      setupScript: null,
      trustClaudeSettings: false,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
    };
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        calls.push({ method, params });
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "project.list") {
          return { projects: [project] } as T;
        }
        if (method === "thread.list") {
          return { threads: [activeThread, archivedThread] } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const snapshot = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          return yield* session.client[ORCHESTRATION_V2_WS_METHODS.getArchivedShellSnapshot]();
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(calls).toContainEqual({ method: "thread.list", params: { includeArchived: true } });
    expect(snapshot.projects.map((p) => p.id)).toEqual(["proj-1"]);
    expect(
      snapshot.threads.map((t) => ({
        id: t.id,
        hasPendingRequest: t.pendingRuntimeRequest !== null,
        isArchived: t.archivedAt !== null,
      })),
    ).toEqual([{ id: "thread-archived", hasPendingRequest: true, isArchived: true }]);
  });

  it("routes dispatchCommand model selection updates to thread.update_model and fails loudly on unsupported commands", async () => {
    const modelUpdates: Array<unknown> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "thread.update_model") {
          modelUpdates.push(params);
          return {} as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.model-selection.set",
            threadId: "thread-1",
            modelSelection: {
              instanceId: ProviderInstanceId.make("codex"),
              model: "gpt-5",
            },
          } as unknown as OrchestrationV2Command);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.visit",
            threadId: "thread-1",
          } as unknown as OrchestrationV2Command);
          const exit = yield* Effect.exit(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "thread.pin",
              threadId: "thread-1",
            } as unknown as OrchestrationV2Command),
          );
          expect(exit._tag).toBe("Failure");
          const metadataExit = yield* Effect.exit(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "thread.metadata.update",
              threadId: "thread-1",
              branch: "feat/test",
            } as unknown as OrchestrationV2Command),
          );
          expect(metadataExit._tag).toBe("Failure");
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(modelUpdates).toEqual([
      {
        threadId: "thread-1",
        model: "gpt-5",
        providerAgentId: "codex-acp",
      },
    ]);
  });

  it("wires attachment upload URLs, inline persistence, asset URLs, and turn attachment forwarding", async () => {
    const rpcCalls: Array<{ method: string; params: unknown }> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        rpcCalls.push({ method, params });
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "attachment.create_upload") {
          return {
            attachmentId: "att-upload-1",
            relativeUrl: "/api/attachments/upload/tok123",
            expiresAtMs: 1_700_000_600_000,
          } as T;
        }
        if (method === "attachment.delete") {
          return { deleted: true } as T;
        }
        if (method === "attachment.persist_inline") {
          return {
            attachments: [
              {
                id: "att-inline-1",
                name: "clip.png",
                mimeType: "image/png",
                sizeBytes: 32,
                path: "/tmp/blobs/thread-1/att-inline-1.blob",
              },
            ],
          } as T;
        }
        if (method === "attachment.create_asset_url") {
          return {
            relativeUrl: "/api/assets/assetTok/clip.png",
            expiresAtMs: 1_700_000_600_000,
            sourcePath: null,
          } as T;
        }
        if (method === "turn.send") {
          return {} as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const results = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const uploadUrl = yield* session.client[WS_METHODS.attachmentsCreateUploadUrl]({
            type: "image",
            name: "shot.png",
            mimeType: "image/png",
            sizeBytes: 128,
          });
          const persisted = yield* session.client[WS_METHODS.assetsPersistChatAttachments]({
            threadId: ThreadId.make("thread-1"),
            messageId: MessageId.make("msg-1"),
            attachments: [
              {
                type: "image",
                name: "clip.png",
                mimeType: "image/png",
                sizeBytes: 32,
                dataUrl: "data:image/png;base64,aGVsbG8=",
              },
            ],
          });
          const assetUrl = yield* session.client[WS_METHODS.assetsCreateUrl]({
            resource: {
              _tag: "attachment",
              attachmentId: "att-inline-1",
              fileName: "clip.png",
              mimeType: "image/png",
              disposition: "inline",
            },
          });
          yield* session.client[WS_METHODS.attachmentsDelete]({
            attachmentId: "att-upload-1",
          });
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "message.dispatch",
            threadId: "thread-1",
            messageId: "msg-1",
            text: "Look at this",
            attachments: persisted.attachments,
            dispatchMode: { type: "start_immediately" },
          } as unknown as OrchestrationV2Command);
          return { uploadUrl, persisted, assetUrl };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(results.uploadUrl).toEqual({
      attachmentId: "att-upload-1",
      relativeUrl: "/api/attachments/upload/tok123",
      expiresAt: 1_700_000_600_000,
    });
    expect(results.assetUrl).toEqual({
      relativeUrl: "/api/assets/assetTok/clip.png",
      expiresAt: 1_700_000_600_000,
    });
    expect(results.persisted.attachments).toEqual([
      {
        type: "image",
        id: "att-inline-1",
        name: "clip.png",
        mimeType: "image/png",
        sizeBytes: 32,
      },
    ]);
    expect(rpcCalls).toContainEqual({
      method: "turn.send",
      params: {
        threadId: "thread-1",
        text: "Look at this",
        messageId: "msg-1",
        attachments: [
          {
            id: "att-inline-1",
            name: "clip.png",
            mimeType: "image/png",
            sizeBytes: 32,
            path: null,
          },
        ],
      },
    });
  });

  it("maps persisted UserMessage attachments back into ThreadProjection messages and items", () => {
    const thread: Thread = {
      id: "thread-att",
      projectId: "proj-1",
      title: "Atts",
      provider: "acp",
      providerAgentId: "claude-agent-acp",
      model: "opus",
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 1,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "completed",
      latestTurnStartedAtMs: 1_700_000_000_000,
      latestTurnFinishedAtMs: 1_700_000_001_000,
    };
    const turn: Turn = {
      id: "turn-1",
      threadId: "thread-att",
      turnIndex: 1,
      status: "completed",
      headSha: null,
      preTurnCommitSha: null,
      preTurnIndexSha: null,
      preTurnRef: null,
      postTurnCommitSha: null,
      postTurnRef: null,
      inputTokens: null,
      outputTokens: null,
      contextUsedTokens: null,
      contextWindowTokens: null,
      costUsd: null,
      startedAtMs: 1_700_000_000_000,
      finishedAtMs: 1_700_000_001_000,
      checkpointStatus: null,
      checkpointWarning: null,
      checkpointFiles: [],
    };
    const projection = buildThreadProjection({
      thread,
      turns: [turn],
      events: [
        {
          threadId: "thread-att",
          seq: 1,
          turnId: "turn-1",
          createdAtMs: 1_700_000_000_100,
          event: {
            kind: "user_message",
            thread_id: "thread-att",
            turn_id: "turn-1",
            message_id: "m-att-1",
            text: "Attached",
            attachments: [
              {
                id: "att-1",
                name: "image.png",
                mimeType: "image/png",
                sizeBytes: 42,
                path: "/tmp/att-1.blob",
              },
              {
                id: "att-2",
                name: "notes.txt",
                mimeType: "text/plain",
                sizeBytes: 12,
                path: "/tmp/att-2.blob",
              },
            ],
          },
        },
      ],
    });

    expect(projection.messages[0]?.attachments).toEqual([
      {
        type: "image",
        id: "att-1",
        name: "image.png",
        mimeType: "image/png",
        sizeBytes: 42,
      },
      {
        type: "file",
        id: "att-2",
        name: "notes.txt",
        mimeType: "text/plain",
        sizeBytes: 12,
      },
    ]);
  });

  it("maps Stage 3 workspace, git, diff preview (DateTime.Utc), worktree occupants, and workspace asset URLs", async () => {
    const rpcCalls: Array<[string, unknown]> = [];
    const topicCallbacks = new Map<string, (payload: unknown) => void>();
    const mockClient = {
      ensureConnected: async () => undefined,
      subscribeTopic: (topic: string, listener: (payload: unknown) => void) => {
        topicCallbacks.set(topic, listener);
        return () => topicCallbacks.delete(topic);
      },
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        rpcCalls.push([method, params]);
        switch (method) {
          case "system.info":
            return sampleSystemInfo() as T;
          case "system.env_health":
            return sampleEnvHealth() as T;
          case "system.settings_get":
            return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
          case "system.ui_settings_get":
            return { settings: null } satisfies SystemUiSettingsGetResult as T;
          case "workspace.search_contents":
            return {
              matches: [
                {
                  path: "src/lib.rs",
                  lineNumber: 12,
                  lineContent: "pub fn hello() {}",
                  matchRanges: [{ start: 7, end: 12 }],
                },
              ],
              truncated: false,
              regexFallbackError: null,
            } as T;
          case "workspace.get_metadata":
            return {
              entries: [{ kind: "file", byteLength: 1024, mimeType: "text/plain" }, null],
            } as T;
          case "thread.worktree_occupants":
            return { threadIds: ["t-1", "t-2"] } as T;
          case "git.diff_preview":
            return {
              cwd: "/tmp/repo",
              generatedAtMs: 1_700_000_000_000,
              sources: [
                {
                  id: "working-tree",
                  kind: "working-tree",
                  title: "Working tree",
                  commitSubject: null,
                  baseRef: null,
                  headRef: null,
                  mergeBase: null,
                  diff: "diff --git a/a.txt b/a.txt",
                  diffHash: "abc123",
                  truncated: false,
                  patchesDeferred: false,
                  files: [
                    {
                      path: "a.txt",
                      previousPath: null,
                      changeType: "change",
                      additions: 1,
                      deletions: 0,
                    },
                  ],
                },
              ],
            } as T;
          case "thread.get":
            return {
              thread: {
                id: "t-wt",
                projectId: "p-1",
                title: "T",
                provider: "acp",
                providerAgentId: "claude-agent-acp",
                model: "opus",
                providerSessionId: null,
                workspaceMode: "worktree",
                runtimeMode: "approval-required",
                interactionMode: "default",
                branch: "feat/demo",
                baseRef: "main",
                worktreePath: "/tmp/wt-path",
                status: "idle",
                archived: false,
                lastSeq: 0,
                createdAtMs: 1,
                updatedAtMs: 1,
                latestTurnId: null,
                latestTurnStatus: null,
                latestTurnStartedAtMs: null,
                latestTurnFinishedAtMs: null,
              },
              turns: [],
              pendingApprovals: [],
            } as T;
          case "attachment.create_asset_url":
            return {
              relativeUrl: "/api/assets/tok123/logo.png",
              expiresAtMs: 1_700_000_060_000,
              sourcePath: "/tmp/wt-path/logo.png",
            } as T;
          default:
            throw new Error(`Unexpected RPC: ${method}`);
        }
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());

          const searchRes = yield* session.client[WS_METHODS.projectsSearchContents]({
            cwd: "/tmp/repo",
            query: "hello",
            limit: 20,
            caseSensitive: false,
            wholeWord: false,
            useRegex: false,
          });
          expect(searchRes.matches).toHaveLength(1);
          expect(searchRes.regexFallbackError).toBeUndefined();

          const metaRes = yield* session.client[WS_METHODS.filesystemGetMetadata]({
            paths: ["/tmp/repo/a.txt", "/tmp/repo/missing"],
          });
          expect(metaRes.entries).toEqual([
            { kind: "file", byteLength: 1024, mimeType: "text/plain" },
            null,
          ]);

          const occRes = yield* session.client[ORCHESTRATION_V2_WS_METHODS.getWorktreeThreadIds]({
            worktreePath: "/tmp/wt-path",
          });
          expect(occRes.threadIds).toEqual(["t-1", "t-2"]);

          const diffRes = yield* session.client[WS_METHODS.reviewGetDiffPreview]({
            cwd: "/tmp/repo",
          });
          expect(DateTime.isDateTime(diffRes.generatedAt)).toBe(true);
          expect(diffRes.sources[0]?.files?.[0]?.changeType).toBe("change");

          const assetRes = yield* session.client[WS_METHODS.assetsCreateUrl]({
            resource: {
              _tag: "workspace-file",
              threadId: ThreadId.make("t-wt"),
              path: "logo.png",
            },
          });
          expect(assetRes.relativeUrl).toBe("/api/assets/tok123/logo.png");
          expect(assetRes.sourcePath).toBe("/tmp/wt-path/logo.png");
          expect(rpcCalls.find(([m]) => m === "attachment.create_asset_url")?.[1]).toEqual({
            cwd: "/tmp/wt-path",
            path: "logo.png",
          });
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );
  });

  it("streams binary PTY output with split UTF-8 decoding, 64 KiB credit replenishment, and terminal RPCs", async () => {
    const rpcCalls: Array<[string, unknown]> = [];
    const sentBinary: Array<[string, Uint8Array]> = [];
    const topicCallbacks = new Map<string, (payload: unknown) => void>();
    const binaryCallbacks = new Map<string, (bytes: Uint8Array) => void>();

    const mockClient = {
      ensureConnected: async () => undefined,
      subscribeTopic: (topic: string, listener: (payload: unknown) => void) => {
        topicCallbacks.set(topic, listener);
        return () => topicCallbacks.delete(topic);
      },
      subscribePtyBinary: (ptyId: string, listener: (bytes: Uint8Array) => void) => {
        binaryCallbacks.set(ptyId, listener);
        return () => binaryCallbacks.delete(ptyId);
      },
      sendPtyBinary: (ptyId: string, payload: Uint8Array) => {
        sentBinary.push([ptyId, payload]);
        return true;
      },
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        rpcCalls.push([method, params]);
        switch (method) {
          case "system.info":
            return sampleSystemInfo() as T;
          case "system.env_health":
            return sampleEnvHealth() as T;
          case "system.settings_get":
            return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
          case "system.ui_settings_get":
            return { settings: null } satisfies SystemUiSettingsGetResult as T;
          case "pty.attach":
            return {
              snapshot: {
                ptyId: "pty-uuid-1",
                threadId: "t-term",
                terminalId: "term-1",
                cwd: "/tmp/repo",
                worktreePath: null,
                status: "running",
                pid: 4242,
                historyBase64: "",
                exitCode: null,
                exitSignal: null,
                label: "zsh",
                updatedAtMs: 1_700_000_000_000,
                sequence: 0,
                cols: 80,
                rows: 24,
                hasRunningSubprocess: false,
                error: null,
              },
              subscriberId: 7,
            } as T;
          case "pty.credit":
            return { credited: true } as T;
          case "pty.detach":
            return { detached: true } as T;
          case "pty.resize":
            return { resized: true } as T;
          case "pty.clear":
            return { cleared: true } as T;
          case "pty.close":
            return { closed: true } as T;
          case "pty.subscribe_metadata":
            return { terminals: [] } as T;
          case "pty.unsubscribe_metadata":
            return { unsubscribed: true } as T;
          default:
            throw new Error(`Unexpected RPC: ${method}`);
        }
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());

          const collected: Array<unknown> = [];
          const fiber = yield* Effect.forkChild(
            session.client[WS_METHODS.terminalAttach]({
              threadId: ThreadId.make("t-term"),
              terminalId: "term-1",
              cwd: "/tmp/repo",
            }).pipe(Stream.runForEach((ev) => Effect.sync(() => collected.push(ev)))),
          );

          // Yield to let `pty.attach` settle and register listeners.
          yield* Effect.sleep("20 millis");
          const onBinary = binaryCallbacks.get("pty-uuid-1");
          expect(onBinary).toBeDefined();

          // Split 4-byte emoji 😀 (`F0 9F 98 80`) across two binary frames to verify `stream: true`.
          onBinary!(new Uint8Array([0xf0, 0x9f]));
          onBinary!(new Uint8Array([0x98, 0x80]));
          // Send >= 64 KiB of ASCII to trigger `pty.credit` replenishment.
          onBinary!(new Uint8Array(65_536).fill(0x41));

          yield* Effect.sleep("20 millis");

          yield* session.client[WS_METHODS.terminalWrite]({
            threadId: ThreadId.make("t-term"),
            terminalId: "term-1",
            data: "ls\n",
          });
          yield* session.client[WS_METHODS.terminalResize]({
            threadId: ThreadId.make("t-term"),
            terminalId: "term-1",
            cols: 120,
            rows: 36,
          });
          yield* session.client[WS_METHODS.terminalClear]({
            threadId: ThreadId.make("t-term"),
            terminalId: "term-1",
          });
          yield* session.client[WS_METHODS.terminalClose]({
            threadId: ThreadId.make("t-term"),
            terminalId: "term-1",
          });

          const outputText = collected
            .filter(
              (e): e is { type: "output"; data: string } =>
                (e as { type?: string }).type === "output",
            )
            .map((e) => e.data)
            .join("");
          expect(outputText.startsWith("😀")).toBe(true);
          expect(outputText.length).toBeGreaterThanOrEqual(65_538);

          expect(
            rpcCalls.some(
              ([m, p]) => m === "pty.credit" && (p as { bytes: number }).bytes >= 65_536,
            ),
          ).toBe(true);
          expect(sentBinary[0]?.[0]).toBe("pty-uuid-1");
          expect(new TextDecoder().decode(sentBinary[0]?.[1])).toBe("ls\n");
          expect(rpcCalls.some(([m]) => m === "pty.resize")).toBe(true);
          expect(rpcCalls.some(([m]) => m === "pty.clear")).toBe(true);
          expect(rpcCalls.some(([m]) => m === "pty.close")).toBe(true);

          // Stop background stream fiber cleanly.
          yield* Effect.sync(() => undefined);
          void fiber;
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );
  });

  it("projects unredacted rawInput (ACP and Claude) and ruleCandidate onto approval_request items", () => {
    const thread: Thread = {
      id: "thread-appr",
      projectId: "proj-1",
      title: "Approvals",
      provider: "claude_code",
      providerAgentId: "claude-code",
      model: "sonnet",
      providerSessionId: "sess-appr",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: "/tmp/repo",
      status: "waiting_approval",
      archived: false,
      lastSeq: 1,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_005_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "running",
      latestTurnStartedAtMs: 1_700_000_001_000,
      latestTurnFinishedAtMs: null,
    };
    const projection = buildThreadProjection({
      thread,
      turns: [
        {
          id: "turn-1",
          threadId: "thread-appr",
          turnIndex: 1,
          status: "running",
          headSha: null,
          preTurnCommitSha: null,
          preTurnIndexSha: null,
          preTurnRef: null,
          postTurnCommitSha: null,
          postTurnRef: null,
          inputTokens: null,
          outputTokens: null,
          contextUsedTokens: null,
          contextWindowTokens: null,
          costUsd: null,
          startedAtMs: 1_700_000_001_000,
          finishedAtMs: null,
          checkpointStatus: null,
          checkpointWarning: null,
          checkpointFiles: [],
        },
      ],
      events: [
        {
          threadId: "thread-appr",
          seq: 1,
          turnId: "turn-1",
          createdAtMs: 1_700_000_002_000,
          event: {
            kind: "permission_requested",
            thread_id: "thread-appr",
            turn_id: "turn-1",
            approval_id: "appr-acp",
            tool_name: "Bash",
            summary: "Run git status",
            payload: {
              toolCall: { rawInput: { command: "git status --short" } },
            },
            rule_candidate: { toolKind: "execute", pattern: "git status" },
          },
        },
      ],
      inFlight: {
        messages: [],
        pendingApprovals: [
          {
            id: "appr-claude",
            threadId: "thread-appr",
            turnId: "turn-1",
            toolName: "Write",
            summary: "Write src/main.ts",
            payload: {
              input: { file_path: "/tmp/repo/src/main.ts", content: "console.log('hi')" },
            },
            status: "pending",
            createdAtMs: 1_700_000_003_000,
            resolvedAtMs: null,
            ruleCandidate: { toolKind: "edit", pattern: "src/**" },
          },
        ],
      },
    });

    const approvals = projection.turnItems.filter((item) => item.type === "approval_request");
    expect(approvals).toHaveLength(2);
    expect(approvals[0]).toMatchObject({
      requestId: "appr-acp",
      rawInput: JSON.stringify({ command: "git status --short" }, null, 2),
      ruleCandidate: { toolKind: "execute", pattern: "git status" },
    });
    expect(approvals[1]).toMatchObject({
      requestId: "appr-claude",
      rawInput: JSON.stringify(
        { file_path: "/tmp/repo/src/main.ts", content: "console.log('hi')" },
        null,
        2,
      ),
      ruleCandidate: { toolKind: "edit", pattern: "src/**" },
    });
  });

  it("projects turn checkpoints, rolled_back runs, providerThreads, and routes getTurnDiff/getFullThreadDiff/checkpoint.rollback", async () => {
    const thread: Thread = {
      id: "thread-cp",
      projectId: "proj-1",
      title: "Checkpoints",
      provider: "acp",
      providerAgentId: "claude-agent-acp",
      model: "opus",
      providerSessionId: "sess-cp",
      workspaceMode: "worktree",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: "feat/cp",
      baseRef: "main",
      worktreePath: "/tmp/wt-cp",
      status: "idle",
      archived: false,
      lastSeq: 2,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_010_000,
      latestTurnId: "turn-2",
      latestTurnStatus: "completed",
      latestTurnStartedAtMs: 1_700_000_005_000,
      latestTurnFinishedAtMs: 1_700_000_009_000,
    };
    const turns: Turn[] = [
      {
        id: "turn-1",
        threadId: "thread-cp",
        turnIndex: 1,
        status: "completed",
        headSha: "head-1",
        preTurnCommitSha: "pre-1",
        preTurnIndexSha: "idx-1",
        preTurnRef: "refs/kingscode/checkpoints/thread-cp/baseline",
        postTurnCommitSha: "post-1",
        postTurnRef: "refs/kingscode/checkpoints/thread-cp/turn-1",
        inputTokens: null,
        outputTokens: null,
        contextUsedTokens: null,
        contextWindowTokens: null,
        costUsd: null,
        startedAtMs: 1_700_000_001_000,
        finishedAtMs: 1_700_000_003_000,
        checkpointStatus: "captured",
        checkpointWarning: null,
        checkpointFiles: [{ path: "src/app.ts", kind: "type_changed", additions: 5, deletions: 2 }],
      },
      {
        id: "turn-2",
        threadId: "thread-cp",
        turnIndex: 2,
        status: "superseded",
        headSha: "head-2",
        preTurnCommitSha: "post-1",
        preTurnIndexSha: null,
        preTurnRef: null,
        postTurnCommitSha: "post-2",
        postTurnRef: "refs/kingscode/checkpoints/thread-cp/turn-2",
        inputTokens: null,
        outputTokens: null,
        contextUsedTokens: null,
        contextWindowTokens: null,
        costUsd: null,
        startedAtMs: 1_700_000_005_000,
        finishedAtMs: 1_700_000_008_000,
        checkpointStatus: "captured",
        checkpointWarning: null,
        checkpointFiles: [],
      },
    ];

    const projection = buildThreadProjection({ thread, turns, events: [] });
    for (const scope of projection.checkpointScopes) {
      expect(() =>
        Schema.decodeUnknownSync(Schema.toType(OrchestrationV2CheckpointScope))(scope),
      ).not.toThrow();
    }
    for (const cp of projection.checkpoints) {
      expect(() =>
        Schema.decodeUnknownSync(Schema.toType(OrchestrationV2Checkpoint))(cp),
      ).not.toThrow();
    }
    for (const pt of projection.providerThreads) {
      expect(() =>
        Schema.decodeUnknownSync(Schema.toType(OrchestrationV2ProviderThread))(pt),
      ).not.toThrow();
    }
    for (const pturn of projection.providerTurns) {
      expect(() =>
        Schema.decodeUnknownSync(Schema.toType(OrchestrationV2ProviderTurn))(pturn),
      ).not.toThrow();
    }
    expect(projection.checkpointScopes).toHaveLength(1);
    expect(projection.checkpointScopes[0]).toMatchObject({
      id: "scope:thread-cp",
      kind: "root_run",
      cwd: "/tmp/wt-cp",
    });
    expect(projection.checkpoints).toHaveLength(2);
    expect(projection.checkpoints[0]).toMatchObject({
      id: "cp:thread-cp:0",
      ordinalWithinScope: 0,
      appRunOrdinal: null,
      status: "ready",
    });
    expect(projection.checkpoints[1]).toMatchObject({
      id: "cp:thread-cp:1",
      ordinalWithinScope: 1,
      appRunOrdinal: 1,
      status: "ready",
      files: [{ path: "src/app.ts", kind: "modified", additions: 5, deletions: 2 }],
    });
    expect(projection.runs[0]?.checkpointId).toBe("cp:thread-cp:1");
    expect(projection.runs[1]?.status).toBe("rolled_back");
    expect(projection.runs[1]?.checkpointId).toBeNull();
    expect(projection.providerThreads[0]?.lastRunOrdinal).toBe(1);

    const rpcCalls: Array<[string, unknown]> = [];
    let rollbackCalls = 0;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        rpcCalls.push([method, params]);
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "git.turn_diff") {
          const p = params as { threadId: string; fromTurnIndex: number; toTurnIndex: number };
          return {
            threadId: p.threadId,
            fromTurnIndex: p.fromTurnIndex,
            toTurnIndex: p.toTurnIndex,
            diff: `diff ${p.fromTurnIndex}..${p.toTurnIndex}`,
            truncated: false,
          } as T;
        }
        if (method === "turn.rollback") {
          rollbackCalls += 1;
          if (rollbackCalls === 1) {
            return {
              status: "completed",
              rolledBackToTurnIndex: 1,
              supersededTurnIds: ["turn-2"],
              safetyCommitSha: "safe-1",
              headDrifted: false,
              warning: null,
              confirmationReason: null,
              affectedPaths: [],
            } as T;
          }
          return {
            status: "needs_confirmation",
            rolledBackToTurnIndex: 0,
            supersededTurnIds: [],
            safetyCommitSha: null,
            headDrifted: false,
            warning: "Would delete 250 untracked files",
            confirmationReason: "large_delete",
            affectedPaths: ["a.txt", "b.txt"],
          } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const { turnDiff, fullDiff, rollbackFailure } = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const turnDiff = yield* session.client[ORCHESTRATION_V2_WS_METHODS.getTurnDiff]({
            threadId: ThreadId.make("thread-cp"),
            fromTurnCount: 1,
            toTurnCount: 2,
            ignoreWhitespace: true,
          });
          const fullDiff = yield* session.client[ORCHESTRATION_V2_WS_METHODS.getFullThreadDiff]({
            threadId: ThreadId.make("thread-cp"),
            toTurnCount: 2,
          });
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "checkpoint.rollback",
            commandId: "cmd-rb-1",
            threadId: "thread-cp",
            scopeId: "scope:thread-cp",
            checkpointId: "cp:thread-cp:1",
            restoreFiles: true,
          } as unknown as OrchestrationV2Command);
          const rollbackFailure = yield* Effect.flip(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "checkpoint.rollback",
              commandId: "cmd-rb-2",
              threadId: "thread-cp",
              scopeId: "scope:thread-cp",
              checkpointId: "cp:thread-cp:0",
              restoreFiles: true,
            } as unknown as OrchestrationV2Command),
          );
          return { turnDiff, fullDiff, rollbackFailure };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(turnDiff).toEqual({
      threadId: "thread-cp",
      fromTurnCount: 1,
      toTurnCount: 2,
      diff: "diff 1..2",
    });
    expect(fullDiff).toEqual({
      threadId: "thread-cp",
      fromTurnCount: 0,
      toTurnCount: 2,
      diff: "diff 0..2",
    });
    expect(rpcCalls).toContainEqual([
      "turn.rollback",
      { threadId: "thread-cp", targetTurnIndex: 1, restoreFiles: true, restoreIndex: true },
    ]);
    expect(rollbackFailure.message).toContain("Would delete 250 untracked files");
  });

  it("computes providerText and forwards contextJson on launchThread/message.dispatch and restores context on user_message projection", async () => {
    const context: OrchestrationMessageContext = {
      version: 1,
      records: [
        {
          version: 1,
          contextId: "ctx_review_1" as never,
          label: "src/app.ts:10",
          kind: "review-comment",
          sectionId: "sec-1",
          sectionTitle: "src/app.ts",
          filePath: "src/app.ts",
          startIndex: 10,
          endIndex: 12,
          rangeLabel: "L10-L12",
          text: "Please handle null here",
          diff: "@@ -10,3 +10,3 @@\n-const x = a;\n+const x = b;",
        },
      ],
    };
    const promptText = "Fix [review-comment:src/app.ts:10](context:ctx_review_1)";
    const expectedProviderText = projectComposerContextForProvider({
      text: promptText,
      records: context.records,
    });
    const sentPayloads: Array<unknown> = [];
    const createdThread: Thread = {
      id: "thread-ctx",
      projectId: "proj-1",
      title: "Review",
      provider: "acp",
      providerAgentId: "claude-agent-acp",
      model: "opus",
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 0,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };

    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "thread.create") return { thread: createdThread } as T;
        if (method === "thread.get") {
          return { thread: createdThread, turns: [], pendingApprovals: [] } as T;
        }
        if (method === "turn.send") {
          sentPayloads.push(params);
          return {} as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.launchThread]({
            commandId: "cmd-launch-ctx",
            threadId: "thread-ctx",
            projectId: "proj-1",
            title: "Review",
            modelSelection: {
              instanceId: ProviderInstanceId.make("claudeAgent"),
              model: "opus",
            },
            runtimeMode: "approval-required",
            interactionMode: "default",
            workspaceStrategy: { type: "root" },
            initialMessage: {
              messageId: "msg-launch",
              text: promptText,
              context,
              attachments: [],
            },
          } as never);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "message.dispatch",
            commandId: "cmd-dispatch-ctx",
            threadId: "thread-ctx",
            messageId: "msg-follow",
            text: promptText,
            context,
            dispatchMode: { type: "start_immediately" },
          } as unknown as OrchestrationV2Command);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(sentPayloads).toHaveLength(2);
    for (const payload of sentPayloads) {
      expect(payload).toMatchObject({
        text: promptText,
        providerText: expectedProviderText,
        contextJson: context,
      });
    }

    const projection = buildThreadProjection({
      thread: createdThread,
      turns: [],
      events: [
        {
          threadId: "thread-ctx",
          seq: 1,
          turnId: "turn-1",
          createdAtMs: 1_700_000_001_000,
          event: {
            kind: "user_message",
            thread_id: "thread-ctx",
            turn_id: "turn-1",
            message_id: "msg-launch",
            text: promptText,
            attachments: [],
            context_json: context as never,
          },
        },
      ],
    });
    expect(projection.messages[0]?.context).toEqual(context);
    const userItem = projection.turnItems.find((item) => item.type === "user_message");
    expect(userItem?.type === "user_message" ? userItem.context : undefined).toEqual(context);
  });

  it("emits fast local VCS snapshot immediately and asynchronously updates PR status via git.pr_status", async () => {
    let resolvePr!: (value: unknown) => void;
    const prPromise = new Promise((resolve) => {
      resolvePr = resolve;
    });
    const mockClient = {
      ensureConnected: async () => undefined,
      subscribeTopic: () => () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "git.subscribe_status" || method === "git.status") {
          return {
            isRepo: true,
            hasPrimaryRemote: true,
            isDefaultRef: false,
            refName: "feat/pr-badge",
            hasWorkingTreeChanges: false,
            rootPath: "/tmp/repo",
            files: [],
            insertions: 0,
            deletions: 0,
            defaultBaseRef: "main",
            branchInsertions: 0,
            branchDeletions: 0,
            hasUpstream: true,
            aheadCount: 1,
            behindCount: 0,
            aheadOfDefaultCount: 1,
            refsDigest: null,
          } as T;
        }
        if (method === "git.unsubscribe_status") return {} as T;
        if (method === "git.pr_status") return (await prPromise) as T;
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const events = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const collected: Array<unknown> = [];
          const fiber = yield* Effect.forkChild(
            session.client[WS_METHODS.subscribeVcsStatus]({ cwd: "/tmp/repo" }).pipe(
              Stream.take(2),
              Stream.runForEach((ev) => Effect.sync(() => collected.push(ev))),
            ),
          );
          yield* Effect.sleep("20 millis");
          // Snapshot must already be emitted before git.pr_status resolves.
          expect(collected).toHaveLength(1);
          expect(collected[0]).toMatchObject({
            _tag: "snapshot",
            local: { refName: "feat/pr-badge" },
            remote: { pr: null },
          });
          resolvePr({
            pr: {
              number: 42,
              title: "Add PR badge",
              url: "https://github.com/org/repo/pull/42",
              baseRef: "main",
              headRef: "feat/pr-badge",
              state: "OPEN",
              isDraft: false,
              updatedAt: "2026-11-29T10:00:00Z",
            },
          });
          yield* Effect.sleep("20 millis");
          void fiber;
          return collected;
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(events).toHaveLength(2);
    expect(events[1]).toMatchObject({
      _tag: "remoteUpdated",
      remote: {
        pr: {
          number: 42,
          title: "Add PR badge",
          url: "https://github.com/org/repo/pull/42",
          baseRef: "main",
          headRef: "feat/pr-badge",
          state: "open",
          isDraft: false,
        },
      },
    });
  });

  it("maps native claude-code provider cleanly, preserves provider on settings update, and notifies EnvHealth subscribers", async () => {
    const baseHealth = sampleEnvHealth();
    const nativeHealth: EnvHealth = {
      ...baseHealth,
      claude: {
        ...baseHealth.claude,
        found: true,
        meetsMinimum: false,
        version: "1.0.0",
        error: "Claude Code CLI 1.0.0 is below minimum 2.0.0",
      },
    };

    const config = mapSystemToServerConfig(sampleSystemInfo(), nativeHealth, {
      defaultAgentId: "claude-code",
      worktreesDir: null,
      acpAgents: nativeHealth.configuredAgents,
    });
    // Native Claude Code is the default Claude slot, shown as "Claude" like T3 Code.
    const nativeProvider = config.providers.find((p) => p.instanceId === "claudeAgent");
    const acpProvider = config.providers.find((p) => p.instanceId === "claude-agent-acp");
    expect(nativeProvider).toMatchObject({
      instanceId: "claudeAgent",
      driver: "claudeAgent",
      displayName: "Claude",
      installed: true,
      status: "warning",
      message: "Claude Code CLI 1.0.0 is below minimum 2.0.0",
    });
    expect(acpProvider?.driver).toBe("claudeAgent");

    const updatedAgents = applyProviderInstanceMutationToAgents(nativeHealth.configuredAgents, {
      operation: "upsert",
      instanceId: ProviderInstanceId.make("claudeAgent"),
      instance: {
        driver: ProviderDriverKind.make("claudeAgent"),
        displayName: "Claude Code Native",
        enabled: false,
      },
    });
    expect(updatedAgents.find((a) => a.id === "claude-code")).toMatchObject({
      provider: "claude_code",
      command: "claude",
      displayName: "Claude Code Native",
      enabled: false,
    });

    let envHealthNotifications = 0;
    const unsub = subscribeKingsCodeEnvHealth(() => {
      envHealthNotifications += 1;
    });
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return nativeHealth as T;
        if (method === "system.settings_get") {
          return {
            settings: {
              defaultAgentId: "claude-code",
              worktreesDir: null,
              acpAgents: nativeHealth.configuredAgents,
            },
          } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          yield* factory.connect(preparedKingsCodeConnection());
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );
    unsub();

    expect(envHealthNotifications).toBeGreaterThanOrEqual(1);
    expect(getCachedKingsCodeEnvHealth()).toEqual(nativeHealth);
  });

  it("throws RollbackConfirmationRequiredError on needs_confirmation and consumes override on retry", async () => {
    const rollbackParams: Array<unknown> = [];
    let attempt = 0;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "turn.rollback") {
          attempt += 1;
          rollbackParams.push(params);
          if (attempt === 1) {
            return {
              status: "needs_confirmation",
              rolledBackToTurnIndex: 0,
              supersededTurnIds: [],
              safetyCommitSha: null,
              headDrifted: false,
              warning: "Rolling back would delete 250 files",
              confirmationReason: "too_many_deletions",
              affectedPaths: ["src/a.ts", "src/b.ts"],
            } as T;
          }
          return {
            status: "completed",
            rolledBackToTurnIndex: 1,
            supersededTurnIds: ["turn-2"],
            safetyCommitSha: "safe-1",
            headDrifted: false,
            warning: null,
            confirmationReason: null,
            affectedPaths: [],
          } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    registerRollbackConfirmationOverride("cmd-retry-rb", { allowLargeDelete: true });

    const { failure } = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const failure = yield* Effect.flip(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "checkpoint.rollback",
              commandId: "cmd-initial-rb",
              threadId: "thread-cp",
              scopeId: "scope:thread-cp",
              checkpointId: "cp:thread-cp:1",
              restoreFiles: true,
            } as unknown as OrchestrationV2Command),
          );
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "checkpoint.rollback",
            commandId: "cmd-retry-rb",
            threadId: "thread-cp",
            scopeId: "scope:thread-cp",
            checkpointId: "cp:thread-cp:1",
            restoreFiles: true,
          } as unknown as OrchestrationV2Command);
          return { failure };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    const unwrapped = unwrapRollbackConfirmationError(failure);
    expect(unwrapped).toBeInstanceOf(RollbackConfirmationRequiredError);
    expect(unwrapped?.details).toEqual({
      reason: "too_many_deletions",
      warning: "Rolling back would delete 250 files",
      affectedPaths: ["src/a.ts", "src/b.ts"],
    });
    expect(rollbackParams[0]).toEqual({
      threadId: "thread-cp",
      targetTurnIndex: 1,
      restoreFiles: true,
      restoreIndex: true,
    });
    expect(rollbackParams[1]).toEqual({
      threadId: "thread-cp",
      targetTurnIndex: 1,
      restoreFiles: true,
      restoreIndex: true,
      allowLargeDelete: true,
    });
  });

  it("wires orchestration.searchThreads to daemon thread.search_messages", async () => {
    const searchCalls: Array<unknown> = [];
    const matchedThread: Thread = {
      id: "thread-search-1",
      projectId: "proj-1",
      title: "Needle investigation",
      provider: "acp",
      providerAgentId: "opencode",
      model: "opencode-acp",
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: "main",
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 2,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_010_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "thread.search_messages") {
          searchCalls.push(params);
          return {
            matches: [
              {
                threadId: "thread-search-1",
                projectId: "proj-1",
                source: "assistant",
                snippet: "Found the needle in the haystack",
                createdAtMs: 1_700_000_005_000,
                messageId: "msg-42",
                hits: 2,
              },
            ],
            threads: [matchedThread],
          } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          return yield* session.client[ORCHESTRATION_V2_WS_METHODS.searchThreads]({
            query: "needle",
            projectIds: [ProjectId.make("proj-1")],
            limit: 10,
            titlesOnly: false,
          });
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(searchCalls).toEqual([
      {
        query: "needle",
        projectIds: ["proj-1"],
        limit: 10,
        titlesOnly: false,
      },
    ]);
    expect(result.matches).toEqual([
      {
        threadId: ThreadId.make("thread-search-1"),
        projectId: ProjectId.make("proj-1"),
        source: "assistant",
        snippet: "Found the needle in the haystack",
        messageCreatedAt: new Date(1_700_000_005_000).toISOString(),
        hits: 2,
        messageId: MessageId.make("msg-42"),
      },
    ]);
    expect(result.threads).toHaveLength(1);
    expect(result.threads?.[0]?.id).toBe("thread-search-1");
  });

  it("wires orchestration.searchThread and searchThreadStream with case-insensitive matching, activeIndex, and navigation", async () => {
    const rpcCalls: Array<string> = [];
    const thread: Thread = {
      id: "thread-find-1",
      projectId: "proj-1",
      title: "Find test",
      provider: "acp",
      providerAgentId: "opencode",
      model: "opencode-acp",
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 2,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_002_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "completed",
      latestTurnStartedAtMs: 1_700_000_000_000,
      latestTurnFinishedAtMs: 1_700_000_002_000,
    };
    const events: ThreadEventRecord[] = [
      {
        threadId: "thread-find-1",
        seq: 1,
        turnId: "turn-1",
        createdAtMs: 1_700_000_000_000,
        event: {
          kind: "user_message",
          turn_id: "turn-1",
          message_id: "msg-user-1",
          text: "Find Alpha and alpha here",
          attachments: [],
        },
      },
      {
        threadId: "thread-find-1",
        seq: 2,
        turnId: "turn-1",
        createdAtMs: 1_700_000_001_000,
        event: {
          kind: "message_completed",
          turn_id: "turn-1",
          message_id: "msg-asst-1",
          content_index: 0,
          text: "ALPHA once more",
        },
      },
    ];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        rpcCalls.push(method);
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "thread.get") {
          return { thread, turns: [], pendingApprovals: [] } as T;
        }
        if (method === "thread.subscribe") {
          return {
            thread,
            turns: [],
            events,
            inFlight: { messages: [], pendingApprovals: [] },
            lastReplayedSeq: 2,
          } as T;
        }
        if (method === "thread.unsubscribe") {
          return { unsubscribed: true } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const { first, stepped, wrapped, streamed } = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const first = yield* session.client[ORCHESTRATION_V2_WS_METHODS.searchThread]({
            threadId: ThreadId.make("thread-find-1"),
            query: "alpha",
          });
          const stepped = yield* session.client[ORCHESTRATION_V2_WS_METHODS.searchThread]({
            threadId: ThreadId.make("thread-find-1"),
            query: "alpha",
            start: { entryId: "msg-user-1", occurrence: 1 },
            offset: 1,
          });
          const wrapped = yield* session.client[ORCHESTRATION_V2_WS_METHODS.searchThread]({
            threadId: ThreadId.make("thread-find-1"),
            query: "alpha",
            index: 0,
            offset: -1,
          });
          const streamed = yield* session.client[ORCHESTRATION_V2_WS_METHODS.searchThreadStream]({
            threadId: ThreadId.make("thread-find-1"),
            query: "alpha",
          }).pipe(Stream.runCollect);
          return { first, stepped, wrapped, streamed };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(first).toEqual({
      complete: true,
      snapshotSequence: 2,
      totalMatches: 3,
      activeIndex: 0,
      match: { entryId: "msg-user-1", runId: "turn-1", occurrence: 0 },
      navigation: [
        { entryId: "msg-user-1", runId: "turn-1", startIndex: 0, count: 2 },
        { entryId: "msg-asst-1", runId: "turn-1", startIndex: 2, count: 1 },
      ],
    });
    expect(stepped.activeIndex).toBe(2);
    expect(stepped.match).toEqual({ entryId: "msg-asst-1", runId: "turn-1", occurrence: 0 });
    expect(wrapped.activeIndex).toBe(2);
    expect(wrapped.match).toEqual({ entryId: "msg-asst-1", runId: "turn-1", occurrence: 0 });
    expect([...streamed]).toEqual([first]);
    expect(rpcCalls).toContain("thread.unsubscribe");
  });

  it("persists keybindings via system.keybindings_set and emits keybindingsUpdated on subscribeServerConfig", async () => {
    let savedRules: Array<unknown> = [{ key: "mod+shift+k", command: "chat.new" }];
    const setCalls: Array<unknown> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") {
          return { rules: savedRules } as T;
        }
        if (method === "system.keybindings_set") {
          setCalls.push(params);
          savedRules = [...((params as { rules: Array<unknown> }).rules ?? [])];
          return { rules: savedRules } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const { initial, upserted, removed, events } = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const initial = yield* session.client[WS_METHODS.serverGetConfig]({});
          const [events, mutations] = yield* Effect.all(
            [
              session.client[WS_METHODS.subscribeServerConfig]({}).pipe(
                Stream.take(3),
                Stream.runCollect,
              ),
              Effect.gen(function* () {
                yield* Effect.sleep("10 millis");
                const upserted = yield* session.client[WS_METHODS.serverUpsertKeybinding]({
                  key: "mod+alt+k",
                  command: "chat.new",
                  replace: { key: "mod+shift+k", command: "chat.new" },
                });
                const removed = yield* session.client[WS_METHODS.serverRemoveKeybinding]({
                  key: "mod+alt+k",
                  command: "chat.new",
                });
                return { upserted, removed };
              }),
            ],
            { concurrency: "unbounded" },
          );
          return { initial, upserted: mutations.upserted, removed: mutations.removed, events };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(initial.threadFind).toBe(true);
    expect(initial.threadFindProgressive).toBe(true);
    expect(initial.scratchWorkspaceRoot).toBe(`${sampleSystemInfo().dataDir}/scratch`);
    expect(initial.keybindings).toHaveLength(1);
    expect(initial.keybindings[0]?.command).toBe("chat.new");
    expect(upserted.keybindings).toHaveLength(1);
    expect(upserted.keybindings[0]?.shortcut.altKey).toBe(true);
    expect(removed.keybindings).toEqual([]);
    expect(setCalls).toEqual([
      { rules: [{ key: "mod+alt+k", command: "chat.new" }] },
      { rules: [] },
    ]);
    expect([...events].map((e) => e.type)).toEqual([
      "snapshot",
      "keybindingsUpdated",
      "keybindingsUpdated",
    ]);
  });

  it("wires projects.ensureScratch to project.ensure_scratch and broadcasts project.updated on subscribeShell", async () => {
    const scratchProject: Project = {
      id: "proj-scratch",
      name: "Scratch",
      rootPath: "/Users/test/Library/Application Support/KingsCode/scratch",
      defaultBranch: "main",
      setupScript: null,
      trustClaudeSettings: false,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
    };
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "project.ensure_scratch") {
          return { project: scratchProject } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
      subscribeGlobalThreads: (callbacks: GlobalThreadsCallbacks) => {
        callbacks.onInitialSnapshot({
          projects: [],
          threads: [],
          pendingApprovalsCount: 0,
        });
        return () => undefined;
      },
    } as unknown as KingsCodeDaemonClient;

    const { shellItems, ensureResult } = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const [shellItems, ensureResult] = yield* Effect.all(
            [
              session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
                Stream.take(3),
                Stream.runCollect,
              ),
              Effect.gen(function* () {
                yield* Effect.sleep("10 millis");
                return yield* session.client[WS_METHODS.projectsEnsureScratch]({});
              }),
            ],
            { concurrency: "unbounded" },
          );
          return { shellItems, ensureResult };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(ensureResult).toEqual({ projectId: ProjectId.make("proj-scratch") });
    const items = [...shellItems];
    expect(items.map((item) => item.kind)).toEqual(["snapshot", "synchronized", "project.updated"]);
    expect(items[2]).toMatchObject({
      kind: "project.updated",
      project: {
        id: "proj-scratch",
        title: "Scratch",
        workspaceRoot: scratchProject.rootPath,
      },
    });
  });
});

describe("usage mapping", () => {
  it("decodes daemon usage totals, leaving out bucket fields the daemon sent as null", async () => {
    const input = {
      sinceDay: "2026-11-01",
      untilDay: "2026-11-02",
      timeZone: "UTC",
    } as Parameters<typeof decodeUsageSummary>[1];
    const summary = await Effect.runPromise(
      decodeUsageSummary(
        {
          contractVersion: 6,
          readAt: "2026-11-02T00:00:00Z",
          timeZone: "UTC",
          sinceDay: "2026-11-01",
          untilDay: "2026-11-02",
          buckets: [
            {
              day: "2026-11-01",
              hourStart: null,
              provider: "claude",
              model: "claude-opus-5-5",
              sourcePath: "/home/me/.claude/projects",
              totals: {
                uncachedInputTokens: 1,
                cachedInputTokens: 2,
                cacheCreationTokens: 3,
                outputTokens: 4,
                reasoningTokens: 0,
              },
              costUsd: 0.5,
              cacheSavingsUsd: 0.1,
              categoryCostUsd: null,
              fastCostUsd: null,
              ultrafastCostUsd: null,
              speedPremiumUsd: null,
              costSource: "modelPriced",
              records: 1,
              unpricedRecords: 0,
              unpricedTokens: 0,
              sessions: 1,
            },
            {
              day: "2026-11-01",
              hourStart: null,
              provider: "opencode",
              model: "gemini-2.5-pro",
              sourcePath: "/home/me/.local/share/opencode",
              totals: {
                uncachedInputTokens: 10,
                cachedInputTokens: 0,
                cacheCreationTokens: 0,
                outputTokens: 5,
                reasoningTokens: 0,
              },
              costUsd: 0.01,
              cacheSavingsUsd: 0,
              categoryCostUsd: null,
              fastCostUsd: null,
              ultrafastCostUsd: null,
              speedPremiumUsd: null,
              costSource: "modelPriced",
              records: 1,
              unpricedRecords: 0,
              unpricedTokens: 0,
              sessions: 1,
            },
            {
              day: "2026-11-01",
              hourStart: null,
              provider: "antigravity",
              model: "claude-opus-4-5",
              sourcePath: "/home/me/.gemini/antigravity-cli/brain",
              totals: {
                uncachedInputTokens: 20,
                cachedInputTokens: 5,
                cacheCreationTokens: 0,
                outputTokens: 8,
                reasoningTokens: 0,
              },
              costUsd: 0.02,
              cacheSavingsUsd: 0.001,
              categoryCostUsd: null,
              fastCostUsd: null,
              ultrafastCostUsd: null,
              speedPremiumUsd: null,
              costSource: "modelPriced",
              records: 1,
              unpricedRecords: 0,
              unpricedTokens: 0,
              sessions: 1,
            },
          ],
          sources: [
            {
              fingerprint: {
                hostId: "host-1",
                provider: "opencode",
                resolvedHomePath: "/home/me/.local/share/opencode",
                volumeId: "1:2",
              },
              status: "ok",
              scannedFiles: 1,
              skippedFiles: 0,
              malformedRecords: 0,
              distinctSessions: 1,
              message: null,
            },
            {
              fingerprint: {
                hostId: "host-1",
                provider: "antigravity",
                resolvedHomePath: "/home/me/.gemini/antigravity-cli/brain",
                volumeId: "1:3",
              },
              status: "ok",
              scannedFiles: 1,
              skippedFiles: 0,
              malformedRecords: 0,
              distinctSessions: 1,
              message: null,
            },
          ],
          pricing: { status: "fresh", source: "litellm", fetchedAt: null, knownModels: 1 },
          scanDurationMs: 3,
          modelFilter: null,
        },
        input,
      ),
    );
    const [bucket, opencodeBucket, antigravityBucket] = summary.buckets;
    expect(bucket?.sourcePath).toBe("/home/me/.claude/projects");
    expect(opencodeBucket?.provider).toBe("opencode");
    expect(antigravityBucket?.provider).toBe("antigravity");
    expect(bucket !== undefined && "hourStart" in bucket).toBe(false);
    expect(bucket !== undefined && "categoryCostUsd" in bucket).toBe(false);
    expect("modelFilter" in summary).toBe(false);
  });

  it("maps probe limits to provider usage limits", () => {
    const limits = usageLimitsFromProbe({
      checkedAtMs: 0,
      windows: [
        {
          id: "five_hour",
          kind: "session",
          label: "Session",
          usedPercent: 42,
          resetsAt: "2026-11-29T20:00:00.123456+00:00",
          windowDurationMins: 300,
        },
        {
          id: "monthly_spend",
          kind: "monthly",
          label: "Monthly spend",
          usedPercent: 120,
          resetsAt: null,
          windowDurationMins: null,
        },
      ],
      zeroSpendCap: false,
      unavailable: null,
    });
    expect(limits.checkedAt).toBe("1970-01-01T00:00:00.000Z");
    expect(limits.windows[0]?.resetsAt).toBe("2026-11-29T20:00:00.123Z");
    expect(limits.windows[1]).toEqual({
      id: "monthly_spend",
      kind: "monthly",
      label: "Monthly spend",
      usedPercent: 100,
    });
    expect("unavailable" in limits).toBe(false);
  });

  it("shows a Claude Task call as a subagent card and links the subagent's own calls to it", () => {
    const thread: Thread = {
      id: "thread-sub",
      projectId: "proj-1",
      title: "Subagents",
      provider: "acp",
      providerAgentId: "claude-agent-acp",
      model: null,
      providerSessionId: "session-1",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "running",
      archived: false,
      lastSeq: 3,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "running",
      latestTurnStartedAtMs: 1_700_000_000_000,
      latestTurnFinishedAtMs: null,
    };
    const toolStarted = (
      seq: number,
      callId: string,
      title: string,
      rawInput: Record<string, string>,
      parentCallId: string | null,
    ): ThreadEventRecord => ({
      threadId: "thread-sub",
      seq,
      turnId: "turn-1",
      createdAtMs: 1_700_000_000_000 + seq,
      event: {
        kind: "tool_call_started",
        thread_id: "thread-sub",
        turn_id: "turn-1",
        call_id: callId,
        title,
        tool_kind: "other",
        raw_input: rawInput,
        parent_call_id: parentCallId,
      },
    });
    const events: ThreadEventRecord[] = [
      toolStarted(
        1,
        "task-1",
        "Explore the repo",
        { subagent_type: "Explore", description: "Explore", prompt: "Find the auth code" },
        null,
      ),
      toolStarted(2, "child-1", "Read src/auth.ts", { file_path: "src/auth.ts" }, "task-1"),
      toolStarted(3, "main-1", "cargo test", { command: "cargo test" }, null),
    ];
    const projection = buildThreadProjection({
      thread,
      turns: [],
      events,
      inFlight: { messages: [], pendingApprovals: [] },
    });
    const card = projection.turnItems.find((item) => item.id === "item-tool-task-1");
    expect(card?.type).toBe("subagent");
    if (card?.type !== "subagent") throw new Error("expected a subagent card");
    expect(card.prompt).toBe("Find the auth code");
    expect(card.progress).toBe("Read src/auth.ts");
    expect(card.origin).toBe("provider_native");
    const child = projection.turnItems.find((item) => item.id === "item-tool-child-1");
    expect(child?.parentItemId).toBe("item-tool-task-1");
    const mainCall = projection.turnItems.find((item) => item.id === "item-tool-main-1");
    expect(mainCall?.type).toBe("command_execution");
    expect(mainCall?.parentItemId).toBeNull();
  });

  it("shows a Claude web-fetch agent call as a page fetch and strips report markup", () => {
    const thread: Thread = {
      id: "thread-fetch",
      projectId: "proj-1",
      title: "Fetch",
      sideChat: false,
      provider: "acp",
      providerAgentId: "claude-agent-acp",
      model: null,
      providerSessionId: "session-1",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "running",
      archived: false,
      lastSeq: 6,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "running",
      latestTurnStartedAtMs: 1_700_000_000_000,
      latestTurnFinishedAtMs: null,
    };
    const base = { threadId: "thread-fetch", turnId: "turn-1" } as const;
    const started = (
      seq: number,
      callId: string,
      title: string,
      toolKind: string,
      rawInput: Record<string, string>,
      parentCallId: string | null,
    ): ThreadEventRecord => ({
      ...base,
      seq,
      createdAtMs: 1_700_000_000_000 + seq,
      event: {
        kind: "tool_call_started",
        thread_id: "thread-fetch",
        turn_id: "turn-1",
        call_id: callId,
        title,
        tool_kind: toolKind,
        raw_input: rawInput,
        parent_call_id: parentCallId,
      },
    });
    const finished = (seq: number, callId: string, output: string): ThreadEventRecord => ({
      ...base,
      seq,
      createdAtMs: 1_700_000_000_000 + seq,
      event: {
        kind: "tool_call_finished",
        thread_id: "thread-fetch",
        turn_id: "turn-1",
        call_id: callId,
        status: "completed",
        output,
        raw_output: null,
      },
    });
    const markup =
      "<tools-used-before-summary>WebFetch</tools-used-before-summary> " +
      "[Harness note, not part of the agent's report: saved [1] file]";
    const events: ThreadEventRecord[] = [
      started(
        1,
        "fetch-1",
        "Read SubQ docs",
        "think",
        {
          subagent_type: "web-fetch",
          description: "Read SubQ docs",
          prompt: "Read https://docs.subq.ai/. Which models does it list?",
        },
        null,
      ),
      started(2, "child-1", "WebFetch", "fetch", { url: "https://docs.subq.ai/" }, "fetch-1"),
      finished(3, "child-1", "page text"),
      finished(4, "fetch-1", `SubQ lists Savant.\n\n${markup}`),
      started(5, "task-1", "Explore", "think", { subagent_type: "Explore", prompt: "Look" }, null),
      finished(6, "task-1", `${markup}\nFound it.`),
    ];
    const projection = buildThreadProjection({
      thread,
      turns: [],
      events,
      inFlight: { messages: [], pendingApprovals: [] },
    });

    const fetch = projection.turnItems.find((item) => item.id === "item-tool-fetch-1");
    expect(fetch?.type).toBe("dynamic_tool");
    if (fetch?.type !== "dynamic_tool") throw new Error("expected a tool row");
    expect(fetch.title).toBe("Fetched https://docs.subq.ai/");
    expect(fetch.output).toBe("SubQ lists Savant.");
    // The agent's own fetch is the same page: only the agent's row shows it.
    expect(projection.turnItems.some((item) => item.id === "item-tool-child-1")).toBe(false);

    const card = projection.turnItems.find((item) => item.id === "item-tool-task-1");
    expect(card?.type).toBe("subagent");
    if (card?.type !== "subagent") throw new Error("expected a subagent card");
    expect(card.result).toBe("Found it.");
  });

  it("lists the agent's running background tasks as pending background work after the turn", () => {
    const thread: Thread = {
      id: "thread-bg",
      projectId: "proj-1",
      title: "Background",
      sideChat: false,
      provider: "claude_code",
      providerAgentId: "claude-code",
      model: null,
      providerSessionId: "session-bg",
      workspaceMode: "local",
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 2,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_002_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "completed",
      latestTurnStartedAtMs: 1_700_000_000_000,
      latestTurnFinishedAtMs: 1_700_000_002_000,
    };
    const turns: Turn[] = [
      {
        id: "turn-1",
        threadId: "thread-bg",
        turnIndex: 1,
        status: "completed",
        headSha: null,
        preTurnCommitSha: null,
        preTurnIndexSha: null,
        preTurnRef: null,
        postTurnCommitSha: null,
        postTurnRef: null,
        inputTokens: null,
        outputTokens: null,
        contextUsedTokens: null,
        contextWindowTokens: null,
        costUsd: null,
        startedAtMs: 1_700_000_000_000,
        finishedAtMs: 1_700_000_002_000,
        checkpointStatus: "captured",
        checkpointWarning: null,
        checkpointFiles: [],
      },
    ];
    const events: ThreadEventRecord[] = [
      {
        threadId: "thread-bg",
        turnId: "turn-1",
        seq: 1,
        createdAtMs: 1_700_000_000_000,
        event: {
          kind: "turn_started",
          thread_id: "thread-bg",
          turn_id: "turn-1",
          started_at_ms: 1_700_000_000_000,
        },
      },
      {
        threadId: "thread-bg",
        turnId: "turn-1",
        seq: 2,
        createdAtMs: 1_700_000_002_000,
        event: {
          kind: "turn_completed",
          thread_id: "thread-bg",
          turn_id: "turn-1",
          stop_reason: "end_turn",
          finished_at_ms: 1_700_000_002_000,
        },
      },
    ];
    const projection = buildThreadProjection({
      thread,
      turns,
      events,
      inFlight: {
        messages: [],
        pendingApprovals: [],
        backgroundTasks: [
          {
            taskId: "bwatch",
            taskType: "local_bash",
            description: "Wait for main CI run",
            callId: "toolu_watch",
          },
        ],
      },
    });

    const providerThread = projection.providerThreads[0];
    expect(() =>
      Schema.decodeUnknownSync(Schema.toType(OrchestrationV2ProviderThread))(providerThread),
    ).not.toThrow();
    expect(providerThread?.pendingBackgroundTasks).toEqual([
      {
        taskId: "bwatch",
        kind: "command",
        description: "Wait for main CI run",
        itemId: "item-tool-toolu_watch",
        nativeItemId: "toolu_watch",
      },
    ]);
    // What the thread's background-work bar shows once the turn has ended.
    const pending = derivePendingBackgroundWork({
      latestRun: projection.runs.at(-1),
      providerThreads: projection.providerThreads,
      turnItems: projection.turnItems,
      runs: projection.runs,
    });
    expect(pending.map((task) => task.taskId)).toEqual(["bwatch"]);

    // Without reported tasks the thread has none, so the bar stays hidden.
    const idle = buildThreadProjection({ thread, turns, events });
    expect(idle.providerThreads[0]?.pendingBackgroundTasks).toEqual([]);
  });

  it("discovers GitHub, creates and clones projects, and streams clone progress", async () => {
    const calls: Array<[string, unknown]> = [];
    const cloneSnapshot = {
      projectId: "proj-clone",
      workspaceRoot: "/Users/me/code/repo",
      title: "repo",
      url: "https://github.com/o/repo.git",
      parentPath: "/Users/me/code",
      directoryName: "repo",
      stage: "cloning",
      phase: "receiving",
      percent: 42,
      detail: "Receiving objects:  42%",
      startedAtMs: 1_700_000_000_000,
      endedAtMs: null,
      error: null,
      sequence: 3,
    };
    const mockClient = {
      ensureConnected: async () => undefined,
      subscribeTopic: () => () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        calls.push([method, params]);
        if (method === "server.discover_source_control") {
          return {
            gitAvailable: true,
            gitVersion: "2.47.0",
            gitDetail: null,
            ghAvailable: true,
            ghVersion: "2.60.0",
            ghDetail: null,
            ghAuthenticated: true,
            ghAccount: { host: "github.com", login: "octocat", active: true },
            ghAuthDetail: null,
          } as T;
        }
        if (method === "project.create_new") {
          return {
            project: {
              id: "proj-new",
              name: "demo",
              rootPath: "/Users/me/KingsCode Projects/demo",
              setupScript: null,
              createdAtMs: 0,
              updatedAtMs: 0,
            },
          } as T;
        }
        if (method === "git.clone") {
          return {
            snapshot: cloneSnapshot,
            project: null,
            workspaceRoot: cloneSnapshot.workspaceRoot,
            title: "repo",
            alreadyCloned: false,
          } as T;
        }
        if (method === "git.clone_subscribe") return { clones: [cloneSnapshot] } as T;
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const results = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const discovery = yield* session.client[WS_METHODS.serverDiscoverSourceControl]({});
          const created = yield* session.client[WS_METHODS.projectsCreateNew]({
            name: "demo",
          } as never);
          const started = yield* session.client[WS_METHODS.projectCloneStart]({
            projectId: "proj-clone",
            title: "repo",
            createdAt: "2026-01-01T00:00:00.000Z",
            remoteUrl: "https://github.com/o/repo.git",
            destinationPath: "/Users/me/code/repo",
          } as never);
          const firstClones = yield* Stream.runHead(
            session.client[WS_METHODS.subscribeProjectClones]({}),
          );
          return { discovery, created, started, firstClones };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    const github = results.discovery.sourceControlProviders[0];
    expect(github?.kind).toBe("github");
    expect(github?.auth.status).toBe("authenticated");
    expect(github ? Option.getOrNull(github.auth.account) : null).toBe("octocat");
    expect(results.created).toEqual({
      projectId: "proj-new",
      workspaceRoot: "/Users/me/KingsCode Projects/demo",
    });
    expect(results.started.cwd).toBe("/Users/me/code/repo");
    const clones = Option.getOrNull(results.firstClones);
    expect(clones?.[0]).toMatchObject({
      projectId: "proj-clone",
      phase: "running",
      stage: "receiving",
      percent: 42,
    });
    expect(calls.find(([method]) => method === "git.clone")?.[1]).toEqual({
      url: "https://github.com/o/repo.git",
      parentPath: "/Users/me/code",
      directoryName: "repo",
      projectId: "proj-clone",
      title: "repo",
      wait: false,
      registerProject: true,
    });
  });

  it("files threads with thread.organize and shows pins, settles and snoozes", async () => {
    const filedThread: Thread = {
      id: "thread-filed",
      projectId: "proj-1",
      title: "Filed",
      provider: "acp",
      providerAgentId: "opencode",
      model: null,
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 0,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "completed",
      latestTurnStartedAtMs: 1_700_000_000_000,
      latestTurnFinishedAtMs: 1_700_000_001_000,
      organization: {
        pinnedAtMs: 1_700_000_002_000,
        pinOrderKey: "a0",
        activeOrderKey: null,
        settledOverride: "settled",
        settledAtMs: 1_700_000_003_000,
        unsettledAtMs: null,
        snoozedUntilMs: 1_800_000_000_000,
        snoozedAtMs: 1_700_000_004_000,
        autoSettleDisabledAtMs: null,
      },
    };
    const projected = buildThreadProjection({
      thread: filedThread,
      turns: [],
      events: [],
      inFlight: { messages: [], pendingApprovals: [] },
    }).thread;
    expect(projected.settledOverride).toBe("settled");
    expect(projected.pinOrderKey).toBe("a0");
    expect(projected.pinnedAt ? DateTime.toEpochMillis(projected.pinnedAt) : null).toBe(
      1_700_000_002_000,
    );
    expect(projected.snoozedUntil ? DateTime.toEpochMillis(projected.snoozedUntil) : null).toBe(
      1_800_000_000_000,
    );

    const calls: Array<[string, unknown]> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        calls.push([method, params]);
        if (method === "thread.organize") return { thread: filedThread } as T;
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const dispatch = (command: unknown) =>
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand](
              command as OrchestrationV2Command,
            );
          const threadId = ThreadId.make("thread-filed");
          yield* dispatch({ type: "thread.pin", commandId: "c1", threadId, orderKey: "a1" });
          yield* dispatch({
            type: "thread.settle",
            commandId: "c2",
            threadId,
            expectedLatestRunId: "turn-1",
          });
          yield* dispatch({
            type: "thread.snooze",
            commandId: "c3",
            threadId,
            snoozedUntil: "2027-01-01T00:00:00.000Z",
          });
          yield* dispatch({ type: "thread.unsnooze", commandId: "c4", threadId, reason: "user" });
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(
      calls.filter(([method]) => method === "thread.organize").map(([, params]) => params),
    ).toEqual([
      { threadId: "thread-filed", action: { action: "pin", order_key: "a1" } },
      { threadId: "thread-filed", action: { action: "settle", expected_latest_turn_id: "turn-1" } },
      {
        threadId: "thread-filed",
        action: { action: "snooze", snoozed_until_ms: Date.parse("2027-01-01T00:00:00.000Z") },
      },
      { threadId: "thread-filed", action: { action: "unsnooze" } },
    ]);
  });

  it("force-stops a thread through turn.force_stop and advertises the capability", async () => {
    const calls: Array<[string, unknown]> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        calls.push([method, params]);
        if (method === "turn.force_stop") return { killed: true } as T;
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const config = yield* session.client[WS_METHODS.serverGetConfig]({} as never);
          expect(config.environment.capabilities.threadForceStop).toBe(true);
          return yield* session.client[ORCHESTRATION_V2_WS_METHODS.forceStopThread]({
            threadId: ThreadId.make("thread-stuck"),
            runId: "turn-7",
          } as never);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );
    expect(result).toEqual({ outcome: "killed", sharedWithThreadIds: [] });
    expect(calls.filter(([method]) => method === "turn.force_stop")).toEqual([
      ["turn.force_stop", { threadId: "thread-stuck", turnId: "turn-7" }],
    ]);
  });

  it("forks threads at a run or checkpoint and shows the fork's lineage", async () => {
    const forkThread: Thread = {
      id: "thread-fork",
      projectId: "proj-1",
      title: "Original fork",
      provider: "acp",
      providerAgentId: "opencode",
      model: null,
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 0,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
      forkedFromThreadId: "thread-source",
      forkedFromTurnId: "turn-2",
    };
    const projection = buildThreadProjection({
      thread: forkThread,
      turns: [],
      events: [],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    expect(projection.thread.lineage).toEqual({
      parentThreadId: "thread-source",
      relationshipToParent: "fork",
      rootThreadId: "thread-source",
    });
    expect(projection.thread.forkedFrom).toEqual({
      type: "run",
      threadId: "thread-source",
      runId: "turn-2",
    });

    const calls: Array<[string, unknown]> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        calls.push([method, params]);
        if (method === "thread.fork") return { thread: forkThread } as T;
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.fork",
            commandId: "cmd-fork-run",
            createdBy: "user",
            creationSource: "web",
            sourceThreadId: ThreadId.make("thread-source"),
            targetThreadId: ThreadId.make("thread-fork"),
            sourcePoint: { type: "run", runId: "turn-2" },
            title: "Original fork",
          } as unknown as OrchestrationV2Command);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.fork",
            commandId: "cmd-fork-checkpoint",
            createdBy: "user",
            creationSource: "web",
            sourceThreadId: ThreadId.make("thread-source"),
            targetThreadId: ThreadId.make("thread-fork-2"),
            sourcePoint: { type: "checkpoint", checkpointId: "cp:thread-source:1" },
          } as unknown as OrchestrationV2Command);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(calls.filter(([method]) => method === "thread.fork")).toEqual([
      [
        "thread.fork",
        {
          sourceThreadId: "thread-source",
          targetThreadId: "thread-fork",
          upToTurnId: "turn-2",
          title: "Original fork",
        },
      ],
      [
        "thread.fork",
        { sourceThreadId: "thread-source", targetThreadId: "thread-fork-2", upToTurnIndex: 1 },
      ],
    ]);
  });

  it("maps a bot's chat to a lineage with its botId", () => {
    const botThread: Thread = {
      id: "thread-bot",
      projectId: "proj-1",
      title: "Bot chat",
      botId: "bot-1",
      sideChat: false,
      provider: "acp",
      providerAgentId: "opencode",
      model: null,
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 0,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };
    const projection = buildThreadProjection({
      thread: botThread,
      turns: [],
      events: [],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    expect(projection.thread.lineage).toEqual({
      parentThreadId: null,
      relationshipToParent: null,
      rootThreadId: "thread-bot",
      botId: "bot-1",
    });
  });

  it("maps daemon thread runtimeMode into shell and thread projections and forwards runtime mode commands", async () => {
    const storedThread: Thread = {
      id: "thread-rt",
      projectId: "proj-1",
      title: "Runtime mode thread",
      provider: "acp",
      providerAgentId: "opencode",
      model: "opencode-acp",
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "auto-accept-edits",
      interactionMode: "default",
      branch: "main",
      baseRef: "main",
      worktreePath: "/tmp/proj",
      status: "idle",
      archived: false,
      lastSeq: 1,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };

    expect(mapThreadToShell(storedThread).runtimeMode).toBe("auto-accept-edits");
    expect(
      buildThreadProjection({
        thread: storedThread,
        turns: [],
        events: [],
        inFlight: { messages: [], pendingApprovals: [] },
      }).thread.runtimeMode,
    ).toBe("auto-accept-edits");

    const calls: Array<[string, unknown]> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") {
          return { rules: [] } as T;
        }
        calls.push([method, params]);
        if (method === "thread.set_runtime_mode") {
          const p = (params ?? {}) as { runtimeMode?: Thread["runtimeMode"] };
          return {
            thread: { ...storedThread, runtimeMode: p.runtimeMode ?? "approval-required" },
          } as T;
        }
        if (method === "thread.create") {
          return { thread: storedThread } as T;
        }
        if (method === "thread.get") {
          return { thread: storedThread, turns: [], pendingApprovals: [] } as T;
        }
        if (method === "turn.send") return {} as T;
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.runtime-mode.set",
            commandId: "cmd-rt-set",
            threadId: ThreadId.make("thread-rt"),
            runtimeMode: "full-access",
          } as unknown as OrchestrationV2Command);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.create",
            commandId: "cmd-rt-create",
            createdBy: "user",
            creationSource: "web",
            threadId: ThreadId.make("thread-rt-new"),
            projectId: ProjectId.make("proj-1"),
            title: "Created thread",
            modelSelection: {
              instanceId: ProviderInstanceId.make("opencode"),
              model: "opencode-acp",
            },
            runtimeMode: "auto",
            interactionMode: "default",
            branch: null,
            worktreePath: null,
          } as unknown as OrchestrationV2Command);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.launchThread]({
            commandId: "cmd-rt-resume",
            threadId: ThreadId.make("thread-rt"),
            reuseExistingThread: true,
            projectId: ProjectId.make("proj-1"),
            title: "Runtime mode thread",
            modelSelection: {
              instanceId: ProviderInstanceId.make("opencode"),
              model: "opencode-acp",
            },
            runtimeMode: "full-access",
            interactionMode: "default",
            workspaceStrategy: { type: "root" },
            initialMessage: { messageId: MessageId.make("msg-1"), text: "hi", attachments: [] },
          } as never);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(calls[0]).toEqual([
      "thread.set_runtime_mode",
      { threadId: "thread-rt", runtimeMode: "full-access" },
    ]);
    expect(calls[1]?.[0]).toBe("thread.create");
    expect(calls[1]?.[1]).toMatchObject({
      id: "thread-rt-new",
      runtimeMode: "auto",
    });
    expect(calls.slice(2).map(([method]) => method)).toEqual([
      "thread.get",
      "thread.set_runtime_mode",
      "turn.send",
      "thread.get",
    ]);
    expect(calls[3]).toEqual([
      "thread.set_runtime_mode",
      { threadId: "thread-rt", runtimeMode: "full-access" },
    ]);
  });

  it("maps daemon thread interactionMode, forwards interaction-mode commands, and projects proposed_plan events", async () => {
    const storedThread: Thread = {
      id: "thread-plan",
      projectId: "proj-1",
      title: "Plan mode thread",
      provider: "acp",
      providerAgentId: "opencode",
      model: "opencode-acp",
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "plan",
      branch: "main",
      baseRef: "main",
      worktreePath: "/tmp/proj",
      status: "idle",
      archived: false,
      lastSeq: 4,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_005_000,
      latestTurnId: "turn-2",
      latestTurnStatus: "completed",
      latestTurnStartedAtMs: 1_700_000_001_000,
      latestTurnFinishedAtMs: 1_700_000_005_000,
    };

    expect(mapThreadToShell(storedThread).interactionMode).toBe("plan");

    const projection = buildThreadProjection({
      thread: storedThread,
      turns: [
        {
          id: "turn-1",
          threadId: "thread-plan",
          turnIndex: 1,
          status: "completed",
          stopReason: "end_turn",
          contextUsed: null,
          contextSize: null,
          costUsd: null,
          startedAtMs: 1_700_000_001_000,
          finishedAtMs: 1_700_000_002_000,
        },
        {
          id: "turn-2",
          threadId: "thread-plan",
          turnIndex: 2,
          status: "completed",
          stopReason: "end_turn",
          contextUsed: null,
          contextSize: null,
          costUsd: null,
          startedAtMs: 1_700_000_003_000,
          finishedAtMs: 1_700_000_005_000,
        },
      ],
      events: [
        {
          seq: 1,
          threadId: "thread-plan",
          turnId: "turn-1",
          createdAtMs: 1_700_000_002_000,
          event: {
            kind: "proposed_plan",
            thread_id: "thread-plan",
            turn_id: "turn-1",
            plan_id: "plan-1",
            markdown: "# First Plan",
          },
        },
        {
          seq: 2,
          threadId: "thread-plan",
          turnId: "turn-2",
          createdAtMs: 1_700_000_004_000,
          event: {
            kind: "proposed_plan",
            thread_id: "thread-plan",
            turn_id: "turn-2",
            plan_id: "plan-2",
            markdown: "# Revised Plan",
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });

    expect(projection.thread.interactionMode).toBe("plan");
    expect(projection.plans).toEqual([
      expect.objectContaining({
        id: "plan-1",
        status: "superseded",
        kind: "proposed_plan",
        markdown: "# First Plan",
      }),
      expect.objectContaining({
        id: "plan-2",
        status: "active",
        kind: "proposed_plan",
        markdown: "# Revised Plan",
      }),
    ]);
    const proposedItems = projection.visibleTurnItems
      .map((entry) => entry.item)
      .filter((item) => item.type === "proposed_plan");
    expect(proposedItems).toEqual([
      expect.objectContaining({
        type: "proposed_plan",
        planId: "plan-1",
        markdown: "# First Plan",
        streaming: false,
      }),
      expect.objectContaining({
        type: "proposed_plan",
        planId: "plan-2",
        markdown: "# Revised Plan",
        streaming: false,
      }),
    ]);

    const calls: Array<[string, unknown]> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") {
          return { rules: [] } as T;
        }
        calls.push([method, params]);
        if (method === "thread.set_interaction_mode") {
          const p = (params ?? {}) as { interactionMode?: Thread["interactionMode"] };
          return {
            thread: { ...storedThread, interactionMode: p.interactionMode ?? "default" },
          } as T;
        }
        if (method === "thread.create") {
          return { thread: storedThread } as T;
        }
        if (method === "thread.get") {
          return { thread: storedThread, turns: [], pendingApprovals: [] } as T;
        }
        if (method === "turn.send") return {} as T;
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.interaction-mode.set",
            commandId: "cmd-im-set",
            threadId: ThreadId.make("thread-plan"),
            interactionMode: "default",
          } as unknown as OrchestrationV2Command);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.create",
            commandId: "cmd-im-create",
            createdBy: "user",
            creationSource: "web",
            threadId: ThreadId.make("thread-plan-new"),
            projectId: ProjectId.make("proj-1"),
            title: "Created plan thread",
            modelSelection: {
              instanceId: ProviderInstanceId.make("opencode"),
              model: "opencode-acp",
            },
            runtimeMode: "approval-required",
            interactionMode: "plan",
            branch: null,
            worktreePath: null,
          } as unknown as OrchestrationV2Command);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.launchThread]({
            commandId: "cmd-im-resume",
            threadId: ThreadId.make("thread-plan"),
            reuseExistingThread: true,
            projectId: ProjectId.make("proj-1"),
            title: "Plan mode thread",
            modelSelection: {
              instanceId: ProviderInstanceId.make("opencode"),
              model: "opencode-acp",
            },
            runtimeMode: "approval-required",
            interactionMode: "default",
            workspaceStrategy: { type: "root" },
            initialMessage: { messageId: MessageId.make("msg-1"), text: "hi", attachments: [] },
          } as never);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(calls[0]).toEqual([
      "thread.set_interaction_mode",
      { threadId: "thread-plan", interactionMode: "default" },
    ]);
    expect(calls[1]?.[0]).toBe("thread.create");
    expect(calls[1]?.[1]).toMatchObject({
      id: "thread-plan-new",
      interactionMode: "plan",
    });
    expect(calls.slice(2).map(([method]) => method)).toEqual([
      "thread.get",
      "thread.set_interaction_mode",
      "turn.send",
      "thread.get",
    ]);
    expect(calls[3]).toEqual([
      "thread.set_interaction_mode",
      { threadId: "thread-plan", interactionMode: "default" },
    ]);
  });

  it("projects user_input_requested/resolved events, shell pendingRuntimeRequest, and routes respond/dismiss", async () => {
    const thread: Thread = {
      id: "thread-ui",
      projectId: "proj-1",
      title: "User Input Test",
      provider: "acp",
      providerAgentId: "claude-agent-acp",
      model: "opus",
      providerSessionId: "sess-ui",
      workspaceMode: "local",
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "waiting_approval",
      archived: false,
      lastSeq: 1,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_002_000,
      latestTurnId: "turn-ui-1",
      latestTurnStatus: "running",
      latestTurnStartedAtMs: 1_700_000_001_000,
      latestTurnFinishedAtMs: null,
      pendingRequestKind: "user_input",
    };

    const shell = mapThreadToShell(thread, 0);
    expect(shell.pendingRuntimeRequest?.kind).toBe("user_input");

    const schema = {
      type: "object",
      properties: {
        question_0: {
          type: "string",
          title: "Database",
          description: "Which database?",
          oneOf: [
            { const: "Postgres", title: "Postgres" },
            { const: "SQLite", title: "SQLite" },
          ],
        },
        question_0_custom: {
          type: "string",
          title: "Other",
        },
        retries: {
          type: "integer",
          title: "Retries",
          description: "How many retries?",
        },
      },
      required: ["retries"],
    };

    const pendingProjection = buildThreadProjection({
      thread,
      turns: [
        {
          id: "turn-ui-1",
          threadId: "thread-ui",
          turnIndex: 1,
          status: "running",
          headSha: null,
          preTurnCommitSha: null,
          preTurnIndexSha: null,
          preTurnRef: null,
          postTurnCommitSha: null,
          postTurnRef: null,
          inputTokens: null,
          outputTokens: null,
          contextUsedTokens: null,
          contextWindowTokens: null,
          costUsd: null,
          startedAtMs: 1_700_000_001_000,
          finishedAtMs: null,
          checkpointStatus: null,
          checkpointWarning: null,
          checkpointFiles: [],
        },
      ],
      events: [
        {
          threadId: "thread-ui",
          seq: 1,
          turnId: "turn-ui-1",
          createdAtMs: 1_700_000_002_000,
          event: {
            kind: "user_input_requested",
            thread_id: "thread-ui",
            turn_id: "turn-ui-1",
            request_id: "ui-req-1",
            message: "Choose options",
            requested_schema: schema,
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });

    expect(pendingProjection.runtimeRequests).toHaveLength(1);
    expect(pendingProjection.runtimeRequests[0]).toMatchObject({
      id: "ui-req-1",
      kind: "user_input",
      status: "pending",
    });
    const uiItem = pendingProjection.turnItems.find((item) => item.type === "user_input_request");
    expect(uiItem).toMatchObject({
      type: "user_input_request",
      requestId: "ui-req-1",
      questions: [
        {
          id: "question_0",
          header: "Database",
          question: "Which database?",
          required: false,
        },
        {
          id: "retries",
          header: "Retries",
          question: "How many retries?",
        },
      ],
    });

    const answeredProjection = buildThreadProjection({
      thread: { ...thread, status: "running", pendingRequestKind: undefined },
      turns: [],
      events: [
        {
          threadId: "thread-ui",
          seq: 1,
          turnId: "turn-ui-1",
          createdAtMs: 1_700_000_002_000,
          event: {
            kind: "user_input_requested",
            thread_id: "thread-ui",
            turn_id: "turn-ui-1",
            request_id: "ui-req-1",
            message: "Choose options",
            requested_schema: schema,
          },
        },
        {
          threadId: "thread-ui",
          seq: 2,
          turnId: "turn-ui-1",
          createdAtMs: 1_700_000_003_000,
          event: {
            kind: "user_input_resolved",
            thread_id: "thread-ui",
            turn_id: "turn-ui-1",
            request_id: "ui-req-1",
            status: "answered",
            content: { question_0_custom: "DuckDB", retries: 2 },
          },
        },
      ],
    });
    expect(answeredProjection.runtimeRequests[0]).toMatchObject({
      id: "ui-req-1",
      kind: "user_input",
      status: "resolved",
      answers: { question_0: "DuckDB", retries: 2 },
    });

    // Unparseable schema falls back to a single free-text `response` question.
    const fallbackProjection = buildThreadProjection({
      thread,
      turns: [],
      events: [
        {
          threadId: "thread-ui",
          seq: 1,
          turnId: "turn-ui-1",
          createdAtMs: 1_700_000_002_000,
          event: {
            kind: "user_input_requested",
            thread_id: "thread-ui",
            turn_id: "turn-ui-1",
            request_id: "ui-fallback",
            message: "Enter your note",
            requested_schema: { type: "object", properties: { nested: { type: "object" } } },
          },
        },
      ],
    });
    expect(
      fallbackProjection.turnItems.find((item) => item.type === "user_input_request"),
    ).toMatchObject({
      requestId: "ui-fallback",
      questions: [
        {
          id: "response",
          header: "Question",
          question: "Enter your note",
          options: [],
        },
      ],
    });

    const calls: Array<[string, unknown]> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "thread.get") {
          const reqThreadId = (params as { threadId: string }).threadId;
          if (reqThreadId === "thread-fallback") {
            return {
              thread: { ...thread, id: "thread-fallback" },
              turns: [],
              pendingApprovals: [],
              pendingUserInputs: [
                {
                  id: "ui-fallback",
                  threadId: "thread-fallback",
                  turnId: "turn-ui-1",
                  message: "Enter your note",
                  requestedSchema: { type: "object", properties: { nested: { type: "object" } } },
                  status: "pending",
                  content: null,
                  createdAtMs: 1_700_000_002_000,
                  resolvedAtMs: null,
                },
              ],
            } as T;
          }
          return {
            thread,
            turns: [],
            pendingApprovals: [],
            pendingUserInputs: [
              {
                id: "ui-req-1",
                threadId: "thread-ui",
                turnId: "turn-ui-1",
                message: "Choose options",
                requestedSchema: schema,
                status: "pending",
                content: null,
                createdAtMs: 1_700_000_002_000,
                resolvedAtMs: null,
              },
            ],
          } as T;
        }
        if (method === "user_input.respond") {
          calls.push([method, params]);
          return {
            userInput: {
              id: "ui-req-1",
              threadId: "thread-ui",
              turnId: "turn-ui-1",
              message: "Choose options",
              requestedSchema: schema,
              status: "answered",
              content: null,
              createdAtMs: 1_700_000_002_000,
              resolvedAtMs: 1_700_000_003_000,
            },
            alreadyResolved: false,
          } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "runtime-request.respond",
            commandId: "cmd-ui-accept",
            threadId: ThreadId.make("thread-ui"),
            requestId: "ui-req-1",
            answers: { question_0: "DuckDB", retries: "3" },
          } as unknown as OrchestrationV2Command);

          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "runtime-request.respond",
            commandId: "cmd-ui-fallback",
            threadId: ThreadId.make("thread-fallback"),
            requestId: "ui-fallback",
            answers: { response: "hello world" },
          } as unknown as OrchestrationV2Command);

          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.user-input.dismiss",
            commandId: "cmd-ui-dismiss",
            threadId: ThreadId.make("thread-ui"),
            requestId: "ui-req-1",
          } as unknown as OrchestrationV2Command);

          const missingErr = yield* Effect.flip(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "runtime-request.respond",
              commandId: "cmd-ui-missing",
              threadId: ThreadId.make("thread-ui"),
              requestId: "ui-req-1",
              answers: { question_0: "Postgres" },
            } as unknown as OrchestrationV2Command),
          );
          expect(missingErr.message).toContain("required");
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(calls).toEqual([
      [
        "user_input.respond",
        {
          threadId: "thread-ui",
          requestId: "ui-req-1",
          action: "accept",
          content: { question_0_custom: "DuckDB", retries: 3 },
        },
      ],
      [
        "user_input.respond",
        {
          threadId: "thread-fallback",
          requestId: "ui-fallback",
          action: "accept",
          content: { response: "hello world" },
        },
      ],
      [
        "user_input.respond",
        {
          threadId: "thread-ui",
          requestId: "ui-req-1",
          action: "decline",
        },
      ],
    ]);
  });

  it("projects context_usage events and Turn token column fallback onto providerTurns and feeds the context meter", async () => {
    const baseThread: Thread = {
      id: "thread-ctx",
      projectId: "proj-ctx",
      title: "Context Usage",
      provider: "acp",
      providerAgentId: "opencode",
      model: "opencode-acp",
      providerSessionId: "sess-ctx",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "running",
      archived: false,
      lastSeq: 3,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_020_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };

    const makeTurn = (overrides: Partial<Turn> = {}): Turn => ({
      id: "turn-1",
      threadId: "thread-ctx",
      turnIndex: 1,
      status: "completed",
      headSha: null,
      preTurnCommitSha: null,
      preTurnIndexSha: null,
      preTurnRef: null,
      postTurnCommitSha: null,
      postTurnRef: null,
      inputTokens: null,
      outputTokens: null,
      contextUsedTokens: null,
      contextWindowTokens: null,
      costUsd: null,
      startedAtMs: 1_700_000_001_000,
      finishedAtMs: 1_700_000_010_000,
      checkpointStatus: null,
      checkpointWarning: null,
      checkpointFiles: [],
      ...overrides,
    });

    // 1. Newest context_usage event sets tokenUsage on that providerTurn (and size=0 -> maxTokens: null).
    const eventProjection = buildThreadProjection({
      thread: baseThread,
      turns: [makeTurn({ status: "running", finishedAtMs: null })],
      events: [
        {
          threadId: "thread-ctx",
          seq: 1,
          turnId: "turn-1",
          createdAtMs: 1_700_000_002_000,
          event: {
            kind: "context_usage",
            thread_id: "thread-ctx",
            turn_id: "turn-1",
            used: 1200,
            size: 200_000,
            cost_usd: 0.001,
          },
        },
        {
          threadId: "thread-ctx",
          seq: 2,
          turnId: "turn-1",
          createdAtMs: 1_700_000_005_000,
          event: {
            kind: "context_usage",
            thread_id: "thread-ctx",
            turn_id: "turn-1",
            used: 4500,
            size: 200_000,
            cost_usd: 0.004,
            auto_compact_threshold: 117_000,
          },
        },
      ],
    });

    expect(eventProjection.providerTurns).toHaveLength(1);
    expect(eventProjection.providerTurns[0]?.tokenUsage).toEqual({
      usedTokens: 4500,
      maxTokens: 200_000,
      autoCompactThreshold: 117_000,
      updatedAt: new Date(1_700_000_005_000).toISOString(),
    });
    const activeProviderThread = eventProjection.providerThreads.find(
      (pt) => pt.id === eventProjection.thread.activeProviderThreadId,
    );
    const liveUsage = latestProviderTurnTokenUsage(
      eventProjection.providerTurns,
      eventProjection,
      activeProviderThread,
    );
    const snapshot = deriveLatestContextWindowSnapshot(
      eventProjection.visibleTurnItems,
      liveUsage,
      activeProviderThread,
    );
    expect(snapshot).toMatchObject({
      usedTokens: 4500,
      maxTokens: 200_000,
      usedPercentage: 2.25,
      autoCompactThreshold: 117_000,
    });

    const zeroSizeProjection = buildThreadProjection({
      thread: baseThread,
      turns: [makeTurn()],
      events: [
        {
          threadId: "thread-ctx",
          seq: 1,
          turnId: "turn-1",
          createdAtMs: 1_700_000_003_000,
          event: {
            kind: "context_usage",
            thread_id: "thread-ctx",
            turn_id: "turn-1",
            used: 900,
            size: 0,
            cost_usd: null,
          },
        },
      ],
    });
    expect(zeroSizeProjection.providerTurns[0]?.tokenUsage).toEqual({
      usedTokens: 900,
      maxTokens: null,
      updatedAt: new Date(1_700_000_003_000).toISOString(),
    });

    // 2. Fallback from Turn columns when no context_usage event is present (e.g. thread.get).
    const fallbackProjection = buildThreadProjection({
      thread: { ...baseThread, status: "idle" },
      turns: [
        makeTurn({
          contextUsedTokens: 8200,
          contextWindowTokens: 128_000,
          inputTokens: 7000,
          outputTokens: 1200,
        }),
      ],
      events: [],
    });
    expect(fallbackProjection.providerTurns[0]?.tokenUsage).toEqual({
      usedTokens: 8200,
      maxTokens: 128_000,
      inputTokens: 7000,
      outputTokens: 1200,
      updatedAt: new Date(1_700_000_010_000).toISOString(),
    });

    // 3. Omit tokenUsage when nothing is known.
    const emptyProjection = buildThreadProjection({
      thread: { ...baseThread, status: "idle" },
      turns: [makeTurn()],
      events: [],
    });
    expect(emptyProjection.providerTurns[0]?.tokenUsage).toBeUndefined();

    // 4. Live subscription re-projects immediately when context_usage arrives mid-turn.
    let capturedCallbacks: ThreadSubscriptionCallbacks | null = null;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
      subscribeThread: (_threadId: string, callbacks: ThreadSubscriptionCallbacks) => {
        capturedCallbacks = callbacks;
        callbacks.onInitialSnapshot({
          thread: baseThread,
          turns: [makeTurn({ status: "running", finishedAtMs: null })],
          events: [],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 0,
        });
        return () => undefined;
      },
    } as unknown as KingsCodeDaemonClient;

    const projections: Array<number | undefined> = [];
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const stream = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: ThreadId.make("thread-ctx"),
          });
          const fiber = yield* Stream.runForEach(Stream.take(stream, 3), (item) =>
            Effect.sync(() => {
              if (item.kind === "snapshot") {
                projections.push(item.projection.providerTurns[0]?.tokenUsage?.usedTokens);
              }
            }),
          ).pipe(Effect.forkChild);
          yield* Effect.sleep("10 millis");
          capturedCallbacks?.onEvent(1, {
            kind: "context_usage",
            thread_id: "thread-ctx",
            turn_id: "turn-1",
            used: 3333,
            size: 100_000,
            cost_usd: 0.002,
          });
          yield* Fiber.await(fiber);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );
    expect(projections).toEqual([undefined, 3333]);
  });

  it("marks clipped tool outputs with outputOmitted and resolves full items via getTurnItem and subscribeCommandOutput", async () => {
    const thread: Thread = {
      id: "thread-tools",
      projectId: "proj-tools",
      title: "Tool Output",
      provider: "acp",
      providerAgentId: "opencode",
      model: "opencode-acp",
      providerSessionId: "sess-tools",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "running",
      archived: false,
      lastSeq: 3,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_010_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };
    const turns: Turn[] = [
      {
        id: "turn-t1",
        threadId: "thread-tools",
        turnIndex: 1,
        status: "running",
        headSha: null,
        preTurnCommitSha: null,
        preTurnIndexSha: null,
        preTurnRef: null,
        postTurnCommitSha: null,
        postTurnRef: null,
        inputTokens: null,
        outputTokens: null,
        contextUsedTokens: null,
        contextWindowTokens: null,
        costUsd: null,
        startedAtMs: 1_700_000_001_000,
        finishedAtMs: null,
        checkpointStatus: null,
        checkpointWarning: null,
        checkpointFiles: [],
      },
    ];

    const fullLongOutput = Array.from({ length: 300 }, (_, i) => `row-${i}`).join("\n");
    const shortOutput = "ok";
    const spilledFullOutput = "B".repeat(70_000);
    const events: ThreadEventRecord[] = [
      {
        threadId: "thread-tools",
        seq: 1,
        turnId: "turn-t1",
        createdAtMs: 1_700_000_002_000,
        event: {
          kind: "tool_call_started",
          thread_id: "thread-tools",
          turn_id: "turn-t1",
          call_id: "call-short",
          title: "echo ok",
          tool_kind: "execute",
          raw_input: { command: "echo ok" },
        },
      },
      {
        threadId: "thread-tools",
        seq: 2,
        turnId: "turn-t1",
        createdAtMs: 1_700_000_003_000,
        event: {
          kind: "tool_call_finished",
          thread_id: "thread-tools",
          turn_id: "turn-t1",
          call_id: "call-short",
          status: "completed",
          output: shortOutput,
          raw_output: null,
        },
      },
      {
        threadId: "thread-tools",
        seq: 3,
        turnId: "turn-t1",
        createdAtMs: 1_700_000_004_000,
        event: {
          kind: "tool_call_started",
          thread_id: "thread-tools",
          turn_id: "turn-t1",
          call_id: "call-long",
          title: "seq 300",
          tool_kind: "execute",
          raw_input: { command: "seq 300" },
        },
      },
      {
        threadId: "thread-tools",
        seq: 4,
        turnId: "turn-t1",
        createdAtMs: 1_700_000_005_000,
        event: {
          kind: "tool_call_finished",
          thread_id: "thread-tools",
          turn_id: "turn-t1",
          call_id: "call-long",
          status: "completed",
          output: fullLongOutput,
          raw_output: null,
        },
      },
      {
        threadId: "thread-tools",
        seq: 5,
        turnId: "turn-t1",
        createdAtMs: 1_700_000_006_000,
        event: {
          kind: "tool_call_started",
          thread_id: "thread-tools",
          turn_id: "turn-t1",
          call_id: "call-spilled",
          title: "cat big.txt",
          tool_kind: "execute",
          raw_input: { command: "cat big.txt" },
        },
      },
      {
        threadId: "thread-tools",
        seq: 6,
        turnId: "turn-t1",
        createdAtMs: 1_700_000_007_000,
        event: {
          kind: "tool_call_finished",
          thread_id: "thread-tools",
          turn_id: "turn-t1",
          call_id: "call-spilled",
          status: "completed",
          output: "BBBB\n...[truncated; full output in blob blob-123]",
          raw_output: null,
        },
      },
    ];

    const clippedProjection = buildThreadProjection({ thread, turns, events });
    const shortItem = clippedProjection.turnItems.find((i) => i.id === "item-tool-call-short");
    const longItem = clippedProjection.turnItems.find((i) => i.id === "item-tool-call-long");
    const spilledItem = clippedProjection.turnItems.find((i) => i.id === "item-tool-call-spilled");
    expect(shortItem?.type === "command_execution" ? shortItem.outputOmitted : "x").toBeUndefined();
    expect(longItem?.type === "command_execution" ? longItem.outputOmitted : false).toBe(true);
    expect(spilledItem?.type === "command_execution" ? spilledItem.outputOmitted : false).toBe(
      true,
    );

    let activeCallbacks: ThreadSubscriptionCallbacks | null = null;
    let unsubscribedCount = 0;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "thread.get") {
          return {
            thread,
            turns,
            pendingApprovals: [],
          } as T;
        }
        if (method === "thread.subscribe") {
          return {
            thread,
            turns,
            events: [
              ...events,
              {
                threadId: "thread-tools",
                seq: 7,
                turnId: "turn-t1",
                createdAtMs: 1_700_000_008_000,
                event: {
                  kind: "tool_call_started",
                  thread_id: "thread-tools",
                  turn_id: "turn-t1",
                  call_id: "call-live",
                  title: "tail -f",
                  tool_kind: "execute",
                  raw_input: { command: "tail -f" },
                },
              },
            ],
            inFlight: { messages: [], pendingApprovals: [] },
            lastReplayedSeq: 7,
          } as T;
        }
        if (method === "thread.unsubscribe") {
          return { unsubscribed: true } as T;
        }
        if (method === "thread.tool_output") {
          const p = params as { readonly callId: string };
          if (p.callId === "call-spilled") {
            return {
              found: true,
              output: spilledFullOutput,
              rawOutput: null,
              truncated: false,
            } as T;
          }
          return { found: false, output: null, rawOutput: null, truncated: false } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
      subscribeThread: (_threadId: string, callbacks: ThreadSubscriptionCallbacks) => {
        activeCallbacks = callbacks;
        callbacks.onInitialSnapshot({
          thread,
          turns,
          events: [
            {
              threadId: "thread-tools",
              seq: 7,
              turnId: "turn-t1",
              createdAtMs: 1_700_000_008_000,
              event: {
                kind: "tool_call_started",
                thread_id: "thread-tools",
                turn_id: "turn-t1",
                call_id: "call-live",
                title: "tail -f",
                tool_kind: "execute",
                raw_input: { command: "tail -f" },
              },
            },
            {
              threadId: "thread-tools",
              seq: 8,
              turnId: "turn-t1",
              createdAtMs: 1_700_000_009_000,
              event: {
                kind: "tool_call_updated",
                thread_id: "thread-tools",
                turn_id: "turn-t1",
                call_id: "call-live",
                status: "running",
                title: null,
                output: "line-1\n",
                raw_output: null,
              },
            },
          ],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 8,
        });
        return () => {
          unsubscribedCount += 1;
        };
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const config = yield* session.client[WS_METHODS.serverGetConfig](undefined);
          expect(config.environment.capabilities.commandOutputStreaming).toBe(true);

          const fullRes = yield* session.client[ORCHESTRATION_V2_WS_METHODS.getTurnItem]({
            threadId: ThreadId.make("thread-tools"),
            itemId: TurnItemId.make("item-tool-call-long"),
          });
          expect(fullRes.item?.type).toBe("command_execution");
          if (fullRes.item?.type === "command_execution") {
            expect(fullRes.item.output).toBe(fullLongOutput);
            expect(fullRes.item.outputOmitted).toBeUndefined();
          }

          const spilledRes = yield* session.client[ORCHESTRATION_V2_WS_METHODS.getTurnItem]({
            threadId: ThreadId.make("thread-tools"),
            itemId: TurnItemId.make("item-tool-call-spilled"),
          });
          if (spilledRes.item?.type === "command_execution") {
            expect(spilledRes.item.output).toBe(spilledFullOutput);
          }

          const missingRes = yield* session.client[ORCHESTRATION_V2_WS_METHODS.getTurnItem]({
            threadId: ThreadId.make("thread-tools"),
            itemId: TurnItemId.make("item-tool-unknown"),
          });
          expect(missingRes.item).toBeNull();

          const frames: Array<{
            readonly kind: string;
            readonly text: string;
            readonly truncated: boolean;
            readonly running: boolean;
          }> = [];
          const outStream = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeCommandOutput]({
            threadId: ThreadId.make("thread-tools"),
            itemId: TurnItemId.make("item-tool-call-live"),
          });
          const fiber = yield* Stream.runForEach(outStream, (frame) =>
            Effect.sync(() => {
              frames.push(frame);
            }),
          ).pipe(Effect.forkChild);

          yield* Effect.sleep("10 millis");
          activeCallbacks?.onDeltas([
            {
              kind: "tool_output_delta",
              thread_id: "thread-tools",
              turn_id: "turn-t1",
              call_id: "call-live",
              chunk: "line-2\n",
            },
          ]);
          activeCallbacks?.onEvent(9, {
            kind: "tool_call_finished",
            thread_id: "thread-tools",
            turn_id: "turn-t1",
            call_id: "call-live",
            status: "completed",
            output: "line-1\nline-2\ndone\n",
            raw_output: null,
          });
          yield* Fiber.await(fiber);

          expect(frames).toEqual([
            { kind: "replace", text: "line-1\n", truncated: false, running: true },
            { kind: "append", text: "line-2\n", truncated: false, running: true },
            { kind: "append", text: "done\n", truncated: false, running: false },
          ]);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );
    expect(unsubscribedCount).toBe(1);
  });

  it("calls thread.generate_title for thread.metadata.update with regenerateTitle and surfaces errors", async () => {
    const generateCalls: Array<unknown> = [];
    const renameCalls: Array<unknown> = [];
    let shouldFailGenerate = false;

    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return {
            settings: {
              textGenerationModelSelection: {
                instanceId: "opencode",
                model: "opencode-acp",
              },
              threadTitleInstructions: "Keep titles under 5 words.",
            } as unknown as SystemUiSettingsGetResult["settings"],
          } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") {
          return { rules: [] } as T;
        }
        if (method === "thread.rename") {
          renameCalls.push(params);
          return {} as T;
        }
        if (method === "thread.generate_title") {
          generateCalls.push(params);
          if (shouldFailGenerate) {
            throw new Error("Title generation backend failed");
          }
          return {} as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.metadata.update",
            commandId: "cmd-rename",
            threadId: ThreadId.make("thread-1"),
            title: "Manual Title",
          } as unknown as OrchestrationV2Command);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.metadata.update",
            commandId: "cmd-regen",
            threadId: ThreadId.make("thread-1"),
            regenerateTitle: true,
          } as unknown as OrchestrationV2Command);

          shouldFailGenerate = true;
          const failure = yield* Effect.flip(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "thread.metadata.update",
              commandId: "cmd-regen-fail",
              threadId: ThreadId.make("thread-1"),
              regenerateTitle: true,
            } as unknown as OrchestrationV2Command),
          );
          expect(failure.message).toContain("Title generation backend failed");
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(renameCalls).toEqual([{ threadId: "thread-1", title: "Manual Title" }]);
    expect(generateCalls).toEqual([
      {
        threadId: "thread-1",
        textGenerationAgentId: "opencode",
        textGenerationModel: "opencode-acp",
        instructions: "Keep titles under 5 words.",
      },
      {
        threadId: "thread-1",
        textGenerationAgentId: "opencode",
        textGenerationModel: "opencode-acp",
        instructions: "Keep titles under 5 words.",
      },
    ]);
  });

  it("persists a started thread's branch and worktree through thread.update_workspace", async () => {
    const workspaceCalls: Array<unknown> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        if (method === "thread.update_workspace") {
          workspaceCalls.push(params);
          return {
            thread: { id: "thread-1", projectId: "proj-1", title: "T", latestTurnId: null },
          } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.metadata.update",
            commandId: "cmd-branch",
            threadId: ThreadId.make("thread-1"),
            branch: "feature/x",
            worktreePath: "/tmp/wt-x",
          } as unknown as OrchestrationV2Command);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.metadata.update",
            commandId: "cmd-clear",
            threadId: ThreadId.make("thread-1"),
            worktreePath: null,
          } as unknown as OrchestrationV2Command);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(workspaceCalls).toEqual([
      { threadId: "thread-1", branch: "feature/x", worktreePath: "/tmp/wt-x" },
      { threadId: "thread-1", clearWorktreePath: true },
    ]);
  });

  it("triggers background thread.generate_title on first turn when configured and skips when unavailable or renamed", async () => {
    const runScenario = async (options: {
      readonly hasUsableProvider: boolean;
      readonly failBackgroundGenerate?: boolean;
    }) => {
      const generateCalls: Array<unknown> = [];
      const createdThread: Thread = {
        id: "thread-auto",
        projectId: "proj-1",
        title: "Fix login bug",
        provider: "acp",
        providerAgentId: "opencode",
        model: "opencode-acp",
        providerSessionId: null,
        workspaceMode: "local",
        runtimeMode: "approval-required",
        interactionMode: "default",
        branch: null,
        baseRef: null,
        worktreePath: null,
        status: "idle",
        archived: false,
        lastSeq: 0,
        createdAtMs: 1_700_000_000_000,
        updatedAtMs: 1_700_000_000_000,
        latestTurnId: null,
        latestTurnStatus: null,
        latestTurnStartedAtMs: null,
        latestTurnFinishedAtMs: null,
      };
      const envHealth = sampleEnvHealth();
      const disabledSettings: AppSettings = {
        ...sampleAppSettings(),
        acpAgents: sampleAppSettings().acpAgents.map((agent) => ({
          ...agent,
          enabled: options.hasUsableProvider,
        })),
      };
      const mockClient = {
        ensureConnected: async () => undefined,
        request: async <T>(method: string, params?: unknown): Promise<T> => {
          if (method === "system.info") return sampleSystemInfo() as T;
          if (method === "system.env_health") return envHealth as T;
          if (method === "system.settings_get") {
            return { settings: disabledSettings } satisfies SystemSettingsGetResult as T;
          }
          if (method === "system.ui_settings_get") {
            return {
              settings: (options.hasUsableProvider
                ? {
                    textGenerationModelSelection: {
                      instanceId: "opencode",
                      model: "opencode-acp",
                    },
                    threadTitleInstructions: "Short title",
                  }
                : null) as unknown as SystemUiSettingsGetResult["settings"],
            } satisfies SystemUiSettingsGetResult as T;
          }
          if (method === "system.keybindings_get") {
            return { rules: [] } as T;
          }
          if (method === "thread.create") {
            const p = (params ?? {}) as { id?: string; title?: string };
            return {
              thread: {
                ...createdThread,
                id: p.id ?? createdThread.id,
                title: p.title ?? "New thread",
              },
            } as T;
          }
          if (method === "turn.send") return {} as T;
          if (method === "thread.rename") return {} as T;
          if (method === "thread.get") {
            const p = (params ?? {}) as { threadId?: string };
            return {
              thread: { ...createdThread, id: p.threadId ?? createdThread.id },
              turns: [],
              pendingApprovals: [],
            } as T;
          }
          if (method === "thread.generate_title") {
            generateCalls.push(params);
            if (options.failBackgroundGenerate) {
              throw new Error("background failure must not fail send");
            }
            return { thread: createdThread } as T;
          }
          throw new Error(`Unexpected mock RPC method: ${method}`);
        },
      } as unknown as KingsCodeDaemonClient;

      await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const factory = yield* RpcSessionFactory;
            const session = yield* factory.connect(preparedKingsCodeConnection());
            // 1. launchThread with matching auto-derived title -> triggers on first turn.
            yield* session.client[ORCHESTRATION_V2_WS_METHODS.launchThread]({
              commandId: "cmd-launch-auto",
              threadId: "thread-auto",
              projectId: "proj-1",
              title: "Fix login bug",
              modelSelection: {
                instanceId: ProviderInstanceId.make("opencode"),
                model: "opencode-acp",
              },
              runtimeMode: "approval-required",
              interactionMode: "default",
              workspaceStrategy: { type: "root" },
              initialMessage: { messageId: "msg-1", text: "Fix login bug", attachments: [] },
            } as never);

            // 2. message.dispatch on newly created un-renamed thread -> triggers once on first turn, not on second.
            yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "thread.create",
              commandId: "cmd-create-empty",
              createdBy: "user",
              creationSource: "web",
              threadId: ThreadId.make("thread-dispatch"),
              projectId: ProjectId.make("proj-1"),
              title: "New thread",
              modelSelection: {
                instanceId: ProviderInstanceId.make("opencode"),
                model: "opencode-acp",
              },
              runtimeMode: "approval-required",
              interactionMode: "default",
              branch: null,
              worktreePath: null,
            } as unknown as OrchestrationV2Command);
            yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "message.dispatch",
              commandId: "cmd-msg-1",
              threadId: ThreadId.make("thread-dispatch"),
              messageId: MessageId.make("msg-d1"),
              text: "Add unit tests",
              attachments: [],
              dispatchMode: { type: "start_immediately" },
            } as unknown as OrchestrationV2Command);
            yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "message.dispatch",
              commandId: "cmd-msg-2",
              threadId: ThreadId.make("thread-dispatch"),
              messageId: MessageId.make("msg-d2"),
              text: "Follow up question",
              attachments: [],
              dispatchMode: { type: "start_immediately" },
            } as unknown as OrchestrationV2Command);

            // 3. User-renamed thread before first message -> does NOT trigger background title generation.
            yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "thread.create",
              commandId: "cmd-create-renamed",
              createdBy: "user",
              creationSource: "web",
              threadId: ThreadId.make("thread-renamed"),
              projectId: ProjectId.make("proj-1"),
              title: "New thread",
              modelSelection: {
                instanceId: ProviderInstanceId.make("opencode"),
                model: "opencode-acp",
              },
              runtimeMode: "approval-required",
              interactionMode: "default",
              branch: null,
              worktreePath: null,
            } as unknown as OrchestrationV2Command);
            yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "thread.metadata.update",
              commandId: "cmd-user-rename",
              threadId: ThreadId.make("thread-renamed"),
              title: "My Custom Thread Name",
            } as unknown as OrchestrationV2Command);
            yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "message.dispatch",
              commandId: "cmd-msg-renamed",
              threadId: ThreadId.make("thread-renamed"),
              messageId: MessageId.make("msg-r1"),
              text: "Explain the codebase",
              attachments: [],
              dispatchMode: { type: "start_immediately" },
            } as unknown as OrchestrationV2Command);
          }),
        ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
      );
      return generateCalls;
    };

    const configuredCalls = await runScenario({
      hasUsableProvider: true,
      failBackgroundGenerate: true,
    });
    expect(configuredCalls).toEqual([
      {
        threadId: "thread-auto",
        textGenerationAgentId: "opencode",
        textGenerationModel: "opencode-acp",
        instructions: "Short title",
        // Automatic titles only replace the title the thread had when generation started.
        onlyIfTitleIs: "Fix login bug",
      },
      {
        threadId: "thread-dispatch",
        textGenerationAgentId: "opencode",
        textGenerationModel: "opencode-acp",
        instructions: "Short title",
        onlyIfTitleIs: "New thread",
      },
    ]);

    const unavailableCalls = await runScenario({ hasUsableProvider: false });
    expect(unavailableCalls).toEqual([]);
  });
});

describe("idleCompactionFieldOf", () => {
  it("reads the daemon's idle compaction marker and ignores anything else", () => {
    expect(idleCompactionFieldOf({ idleCompaction: "beforeCacheExpires" })).toEqual({
      idleCompaction: "beforeCacheExpires",
    });
    expect(idleCompactionFieldOf({ idleCompaction: "later" })).toEqual({});
    expect(idleCompactionFieldOf({ records: [] })).toEqual({});
    expect(idleCompactionFieldOf(null)).toEqual({});
    expect(idleCompactionFieldOf(undefined)).toEqual({});
  });
});

describe("usage limits", () => {
  const RESET_AT_MS = 1_800_000_000_000;
  const RESET_AT = new Date(RESET_AT_MS).toISOString();

  function limitedThread(overrides: Partial<Thread> = {}): Thread {
    return {
      id: "thread-limited",
      projectId: "proj-1",
      title: "Limited",
      provider: "claude_code",
      providerAgentId: "claude-code",
      model: null,
      providerSessionId: null,
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "error",
      archived: false,
      lastSeq: 3,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_001_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "failed",
      latestTurnStartedAtMs: 1_700_000_000_000,
      latestTurnFinishedAtMs: 1_700_000_001_000,
      usageLimit: {
        turnId: "turn-1",
        resetAtMs: RESET_AT_MS,
        autoResume: null,
        snooze: false,
        resumeAttempts: 0,
      },
      ...overrides,
    };
  }

  it("shows a limited thread as a usage-limit failure with its reset and recovery", () => {
    const shell = mapThreadToShell(limitedThread());
    expect(shell.status).toBe("failed");
    expect(shell.lastErrorClass).toBe("usage_limit");
    expect(shell.usageLimitResetAt).toBe(RESET_AT);
    expect(shell.limitRecovery).toEqual({
      runId: "turn-1",
      resetAt: RESET_AT,
      autoResume: false,
    });

    // The sidebar row reads the runtime the shell presents.
    const presented = presentThreadShell(EnvironmentId.make("env"), shell);
    expect(resolveSidebarRowStatus(presented)).toBe("limited");
  });

  it("leaves a thread that is not limited without limit fields", () => {
    const shell = mapThreadToShell(limitedThread({ usageLimit: undefined }));
    expect(shell.lastErrorClass).toBeUndefined();
    expect(shell.usageLimitResetAt).toBeUndefined();
    expect(shell.limitRecovery).toBeUndefined();
    expect(mapThreadUsageLimit({ usageLimit: undefined }, true)).toEqual({});

    const nullShell = mapThreadToShell(limitedThread({ usageLimit: null }));
    expect(nullShell.lastErrorClass).toBeUndefined();
    expect(nullShell.usageLimitResetAt).toBeUndefined();
    expect(nullShell.limitRecovery).toBeUndefined();
    expect(mapThreadUsageLimit({ usageLimit: null }, true)).toEqual({});
  });

  it("follows the global auto-resume setting until the user chooses", () => {
    const usageLimit = limitedThread().usageLimit;
    if (usageLimit === undefined || usageLimit === null) throw new Error("fixture");
    expect(mapThreadUsageLimit({ usageLimit }, true).limitRecovery?.autoResume).toBe(true);
    expect(
      mapThreadUsageLimit({ usageLimit: { ...usageLimit, autoResume: false } }, true).limitRecovery
        ?.autoResume,
    ).toBe(false);
    expect(
      mapThreadUsageLimit({ usageLimit: { ...usageLimit, autoResume: true } }, false).limitRecovery
        ?.autoResume,
    ).toBe(true);
  });

  it("carries the recovery's snooze and its snoozedUntil, and has no recovery without a reset", () => {
    const usageLimit = limitedThread().usageLimit;
    if (usageLimit === undefined || usageLimit === null) throw new Error("fixture");
    const snoozed = mapThreadToShell(
      limitedThread({
        usageLimit: { ...usageLimit, snooze: true },
        organization: {
          pinnedAtMs: null,
          pinOrderKey: null,
          activeOrderKey: null,
          settledOverride: null,
          settledAtMs: null,
          unsettledAtMs: null,
          snoozedUntilMs: RESET_AT_MS,
          snoozedAtMs: 1_700_000_002_000,
          autoSettleDisabledAtMs: null,
        },
      }),
    );
    expect(snoozed.limitRecovery?.snooze).toBe(true);
    expect(snoozed.snoozedUntil ? DateTime.toEpochMillis(snoozed.snoozedUntil) : null).toBe(
      RESET_AT_MS,
    );

    const noReset = mapThreadUsageLimit({ usageLimit: { ...usageLimit, resetAtMs: null } }, true);
    expect(noReset.lastErrorClass).toBe("usage_limit");
    expect(noReset.usageLimitResetAt).toBeNull();
    expect(noReset.limitRecovery).toBeNull();
  });

  it("records a usage-limit turn failure as a usage_limit run failure with its reset time", () => {
    const thread = limitedThread();
    const failedAtMs = 1_700_000_001_000;
    const failedTurn = {
      id: "turn-1",
      threadId: thread.id,
      turnIndex: 1,
      status: "failed",
      headSha: null,
      preTurnCommitSha: null,
      preTurnIndexSha: null,
      preTurnRef: null,
      postTurnCommitSha: null,
      postTurnRef: null,
      inputTokens: null,
      outputTokens: null,
      contextUsedTokens: null,
      contextWindowTokens: null,
      costUsd: null,
      startedAtMs: 1_700_000_000_000,
      finishedAtMs: failedAtMs,
    };
    const projection = buildThreadProjection({
      thread,
      turns: [failedTurn],
      events: [
        {
          threadId: thread.id,
          seq: 1,
          turnId: "turn-1",
          createdAtMs: failedAtMs,
          event: {
            kind: "turn_failed",
            thread_id: thread.id,
            turn_id: "turn-1",
            message: "You've hit your 5-hour limit",
            auth_required: false,
            failure_class: "usage_limit",
            usage_limit_reset_at_ms: RESET_AT_MS,
            finished_at_ms: failedAtMs,
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    const failures = projection.turnItems.flatMap((item) =>
      item.type === "error" ? [item.failure] : [],
    );
    expect(failures).toEqual([
      {
        class: "usage_limit",
        message: "You've hit your 5-hour limit",
        code: null,
        retryable: true,
        resetAt: RESET_AT,
      },
    ]);
    // The recovery banner reads the runtime derived from that failure.
    const runtime = deriveThreadStructureRuntime(projection);
    expect(runtime?.status).toBe("failed");
    expect(runtime?.lastErrorClass).toBe("usage_limit");
    expect(runtime?.usageLimitResetAt).toBe(RESET_AT);

    // An ordinary failure stays an ordinary error.
    const plain = buildThreadProjection({
      thread: limitedThread({ usageLimit: undefined }),
      turns: [failedTurn],
      events: [
        {
          threadId: thread.id,
          seq: 1,
          turnId: "turn-1",
          createdAtMs: failedAtMs,
          event: {
            kind: "turn_failed",
            thread_id: thread.id,
            turn_id: "turn-1",
            message: "Rate limit exceeded",
            auth_required: false,
            finished_at_ms: failedAtMs,
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    expect(
      plain.turnItems.flatMap((item) => (item.type === "error" ? [item.failure.class] : [])),
    ).toEqual(["provider_error"]);
  });

  it("sends the banner's choices to thread.limit_recovery and a continuation prompt for Resume", async () => {
    const requests: Array<[string, unknown]> = [];
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        requests.push([method, params]);
        return {} as T;
      },
    } as unknown as KingsCodeDaemonClient;

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const dispatch = (command: Record<string, unknown>) =>
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              threadId: "thread-limited",
              ...command,
            } as unknown as OrchestrationV2Command);
          const recovery = { runId: "turn-1", resetAt: RESET_AT };
          // Resume at reset (and Resume now, once the reset has passed), then Cancel auto-resume.
          yield* dispatch({
            type: "thread.metadata.update",
            commandId: "c1",
            limitRecovery: { ...recovery, autoResume: true },
          });
          yield* dispatch({
            type: "thread.metadata.update",
            commandId: "c2",
            limitRecovery: { ...recovery, autoResume: false },
          });
          // Snooze until reset, then Wake now.
          yield* dispatch({
            type: "thread.metadata.update",
            commandId: "c3",
            limitRecovery: { ...recovery, snooze: true },
          });
          yield* dispatch({
            type: "thread.metadata.update",
            commandId: "c4",
            limitRecovery: { ...recovery, snooze: false },
          });
          // The composer's Resume has no text of its own.
          yield* dispatch({
            type: "message.dispatch",
            messageId: "m1",
            text: "",
            manualContinuationOfRunId: "turn-1",
            dispatchMode: { type: "start_immediately" },
          });
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    const base = { threadId: "thread-limited", turnId: "turn-1", resetAtMs: RESET_AT_MS };
    expect(requests.filter(([method]) => method !== "thread.get")).toEqual([
      ["thread.limit_recovery", { ...base, autoResume: true }],
      ["thread.limit_recovery", { ...base, autoResume: false }],
      ["thread.limit_recovery", { ...base, snooze: true }],
      ["thread.limit_recovery", { ...base, snooze: false }],
      [
        "turn.send",
        { threadId: "thread-limited", text: MANUAL_CONTINUATION_PROMPT, messageId: "m1" },
      ],
    ]);
  });

  it("only substitutes the continuation prompt for an empty continuation", () => {
    expect(continuationDispatchText({ text: "" })).toBe("");
    expect(continuationDispatchText({ text: "  ", manualContinuationOfRunId: "r" })).toBe(
      MANUAL_CONTINUATION_PROMPT,
    );
    expect(continuationDispatchText({ text: "", usageLimitContinuationOfRunId: "r" })).toBe(
      MANUAL_CONTINUATION_PROMPT,
    );
    expect(continuationDispatchText({ text: "keep going", manualContinuationOfRunId: "r" })).toBe(
      "keep going",
    );
  });

  it("tracks live inboundFrames, fails closed on socket disconnect, and resets the daemon connection on close", async () => {
    let frameCount = 4;
    let resetCalls = 0;
    const stateListeners = new Set<(state: DaemonConnectionState) => void>();
    const mockClient = {
      ensureConnected: async () => undefined,
      getInboundFrameCount: () => frameCount,
      resetConnection: () => {
        resetCalls += 1;
      },
      onConnectionStateChange: (listener: (state: DaemonConnectionState) => void) => {
        stateListeners.add(listener);
        listener("connected");
        return () => {
          stateListeners.delete(listener);
        };
      },
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        if (method === "agent.probe") {
          return { probe: sampleClaudeProbe() } as T;
        }
        if (method === "agent.list_skills") {
          return { agents: [] } as T;
        }
        throw new Error(`Unexpected mock RPC method: ${method}`);
      },
    } as unknown as KingsCodeDaemonClient;

    const closedExit = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          expect(yield* session.inboundFrames).toBe(4);
          frameCount = 9;
          expect(yield* session.inboundFrames).toBe(9);

          const closedFiber = yield* Effect.forkChild(Effect.exit(session.closed));
          yield* Effect.yieldNow;
          for (const listener of stateListeners) {
            listener("disconnected");
          }
          return yield* Fiber.join(closedFiber);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(Exit.isFailure(closedExit)).toBe(true);
    if (Exit.isFailure(closedExit)) {
      expect(Cause.squash(closedExit.cause)).toBeInstanceOf(ConnectionTransientError);
    }
    expect(resetCalls).toBe(1);
    expect(stateListeners.size).toBe(0);
  });

  it("resets the daemon connection when initial bootstrap RPCs fail", async () => {
    let resetCalls = 0;
    const mockClient = {
      ensureConnected: async () => undefined,
      resetConnection: () => {
        resetCalls += 1;
      },
      onConnectionStateChange: (listener: (state: DaemonConnectionState) => void) => {
        listener("connected");
        return () => undefined;
      },
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") {
          throw new Error("RPC 'system.info' timed out after 30000ms");
        }
        return {} as T;
      },
    } as unknown as KingsCodeDaemonClient;

    const exit = await Effect.runPromise(
      Effect.exit(
        Effect.scoped(
          Effect.gen(function* () {
            const factory = yield* RpcSessionFactory;
            return yield* factory.connect(preparedKingsCodeConnection());
          }),
        ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
      ),
    );

    expect(Exit.isFailure(exit)).toBe(true);
    expect(resetCalls).toBe(1);
  });
});

describe("thread history paging", () => {
  it("opens a thread on its recent turns and loads older ones through history pages", async () => {
    const thread: Thread = {
      id: "thread-paged",
      projectId: "proj-paged",
      title: "Paged",
      provider: "acp",
      providerAgentId: "opencode",
      model: "opencode-acp",
      providerSessionId: "sess-paged",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 4,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_020_000,
      latestTurnId: null,
      latestTurnStatus: null,
      latestTurnStartedAtMs: null,
      latestTurnFinishedAtMs: null,
    };
    const makeTurn = (index: number): Turn => ({
      id: `turn-${index}`,
      threadId: "thread-paged",
      turnIndex: index,
      status: "completed",
      headSha: null,
      preTurnCommitSha: null,
      preTurnIndexSha: null,
      preTurnRef: null,
      postTurnCommitSha: null,
      postTurnRef: null,
      inputTokens: null,
      outputTokens: null,
      contextUsedTokens: null,
      contextWindowTokens: null,
      costUsd: null,
      startedAtMs: 1_700_000_000_000 + index * 1000,
      finishedAtMs: 1_700_000_000_500 + index * 1000,
      checkpointStatus: null,
      checkpointWarning: null,
      checkpointFiles: [],
    });
    const userMessage = (index: number, seq: number): ThreadEventRecord => ({
      threadId: "thread-paged",
      seq,
      turnId: `turn-${index}`,
      createdAtMs: 1_700_000_000_000 + index * 1000,
      event: {
        kind: "user_message",
        thread_id: "thread-paged",
        turn_id: `turn-${index}`,
        message_id: `message-${index}`,
        text: `turn ${index}`,
        attachments: [],
      },
    });

    const subscribeOptions: unknown[] = [];
    const historyRequests: unknown[] = [];
    let capturedCallbacks: ThreadSubscriptionCallbacks | null = null;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "thread.history_page") {
          historyRequests.push(params);
          // An older turn with each kind of timeline item, which must all encode for HTTP.
          const olderTurn = (
            seq: number,
            event: ThreadEventRecord["event"],
          ): ThreadEventRecord => ({
            threadId: "thread-paged",
            seq,
            turnId: "turn-1",
            createdAtMs: 1_700_000_001_000 + seq,
            event,
          });
          const ids = { thread_id: "thread-paged", turn_id: "turn-1" };
          return {
            events: [
              userMessage(1, 1),
              olderTurn(5, {
                kind: "thinking_completed",
                ...ids,
                message_id: "think-1",
                content_index: 0,
                text: "hmm",
              }),
              olderTurn(6, {
                kind: "tool_call_started",
                ...ids,
                call_id: "call-1",
                title: "ls",
                tool_kind: "execute",
                raw_input: { command: "ls" },
              }),
              olderTurn(7, {
                kind: "tool_call_finished",
                ...ids,
                call_id: "call-1",
                status: "completed",
                output: "a\nb\n",
                raw_output: null,
              }),
              olderTurn(8, {
                kind: "plan_updated",
                ...ids,
                entries: [{ content: "step", priority: null, status: "completed" }],
              }),
              olderTurn(9, {
                kind: "message_completed",
                ...ids,
                message_id: "reply-1",
                content_index: 0,
                text: "done",
              }),
            ],
            historyStartTurnIndex: null,
          } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
      subscribeThread: (
        _threadId: string,
        callbacks: ThreadSubscriptionCallbacks,
        options?: unknown,
      ) => {
        capturedCallbacks = callbacks;
        subscribeOptions.push(options);
        // The daemon replays only turn 2; turn 1 is older history.
        callbacks.onInitialSnapshot({
          thread,
          turns: [makeTurn(1), makeTurn(2)],
          events: [userMessage(2, 2)],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 2,
          historyStartTurnIndex: 2,
        });
        return () => undefined;
      },
    } as unknown as KingsCodeDaemonClient;

    const messageIdsOf = (item: OrchestrationV2ThreadStreamItem): string[] =>
      item.kind === "snapshot"
        ? item.projection.visibleTurnItems.flatMap((row) =>
            row.item.type === "user_message" ? [String(row.item.messageId)] : [],
          )
        : [];
    const snapshots: OrchestrationV2ThreadStreamItem[] = [];
    let page: Awaited<ReturnType<typeof loadKingsCodeThreadHistoryPage>> = null;
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const stream = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: ThreadId.make("thread-paged"),
            acceptBoundedSnapshot: true,
          });
          const fiber = yield* Stream.runForEach(Stream.take(stream, 3), (item) =>
            Effect.sync(() => {
              if (item.kind === "snapshot") snapshots.push(item);
            }),
          ).pipe(Effect.forkChild);
          yield* Effect.sleep("10 millis");
          const firstCursor = snapshots[0]?.kind === "snapshot" ? snapshots[0].historyCursor : null;
          page = yield* Effect.promise(() =>
            loadKingsCodeThreadHistoryPage({
              threadId: "thread-paged",
              cursor: firstCursor ?? "",
            }),
          );
          // Any later change re-projects with the loaded turn still in place.
          capturedCallbacks?.onEvent(3, {
            kind: "mode_changed",
            thread_id: "thread-paged",
            mode_id: "default",
          });
          yield* Fiber.await(fiber);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(subscribeOptions).toEqual([{ tailTurns: 20 }]);
    const first = snapshots[0];
    expect(first?.kind === "snapshot" && first.hasMoreHistory).toBe(true);
    expect(first?.kind === "snapshot" && first.historyCursor).toBe("turns-before:2");
    expect(first ? messageIdsOf(first) : []).toEqual(["message-2"]);

    expect(historyRequests).toEqual([
      { threadId: "thread-paged", beforeTurnIndex: 2, turnCount: 20 },
    ]);
    expect(page).not.toBeNull();
    // The page goes over the runtime's HTTP contract, so it must encode as one.
    expect(() => Schema.encodeSync(OrchestrationV2ThreadHistoryPage)(page!)).not.toThrow();
    expect(page?.hasMoreHistory).toBe(false);
    expect(page?.nextCursor).toBeNull();
    expect(
      page?.items.flatMap((row) =>
        row.item.type === "user_message" ? [String(row.item.messageId)] : [],
      ),
    ).toEqual(["message-1"]);
    expect(new Set(page?.items.map((row) => row.item.type))).toEqual(
      new Set(["user_message", "reasoning", "command_execution", "todo_list", "assistant_message"]),
    );

    const latest = snapshots.at(-1);
    expect(latest ? messageIdsOf(latest) : []).toEqual(["message-1", "message-2"]);
    expect(latest?.kind === "snapshot" && latest.hasMoreHistory).toBe(false);
  });

  it("defers older-turn subagent cards until their history page loads, then places them in order", async () => {
    const parentThread: Thread = {
      id: "thread-paged-subagent",
      projectId: "proj-1",
      title: "Paged Thread With Subagent",
      provider: "acp",
      providerAgentId: "claude-code-acp",
      model: "claude-opus-4-6",
      providerSessionId: "session-paged-subagent",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: "main",
      baseRef: "main",
      worktreePath: null,
      status: "idle",
      archived: false,
      lastSeq: 6,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_020_000,
      latestTurnId: "turn-2",
      latestTurnStatus: "completed",
      latestTurnStartedAtMs: 1_700_000_010_000,
      latestTurnFinishedAtMs: 1_700_000_015_000,
    };
    const subagentThread: Thread = {
      ...parentThread,
      id: "thread-child-from-turn-1",
      title: "Old subagent",
      createdAtMs: 1_700_000_002_000,
      updatedAtMs: 1_700_000_004_000,
      latestTurnId: "child-turn-1",
      latestTurnStatus: "completed",
      latestTurnStartedAtMs: 1_700_000_002_000,
      latestTurnFinishedAtMs: 1_700_000_004_000,
      subagent: {
        parentThreadId: parentThread.id,
        taskId: "task-from-turn-1",
        parentTurnId: "turn-1",
        prompt: "Check something in turn 1",
        role: "research",
        resultSummary: "Checked",
      },
    };
    const makeTurn = (index: number): Turn => ({
      id: `turn-${index}`,
      threadId: parentThread.id,
      turnIndex: index,
      status: "completed",
      headSha: null,
      preTurnCommitSha: null,
      preTurnIndexSha: null,
      preTurnRef: null,
      postTurnCommitSha: null,
      postTurnRef: null,
      inputTokens: null,
      outputTokens: null,
      contextUsedTokens: null,
      contextWindowTokens: null,
      costUsd: null,
      startedAtMs: 1_700_000_000_000 + index * 5_000,
      finishedAtMs: 1_700_000_003_000 + index * 5_000,
      checkpointStatus: null,
      checkpointWarning: null,
      checkpointFiles: [],
    });

    let capturedCallbacks: ThreadSubscriptionCallbacks | null = null;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        if (method === "git.project_identities") return { identities: [] } as T;
        if (method === "thread.history_page") {
          return {
            events: [
              {
                threadId: parentThread.id,
                seq: 1,
                turnId: "turn-1",
                createdAtMs: 1_700_000_005_000,
                event: {
                  kind: "user_message",
                  thread_id: parentThread.id,
                  turn_id: "turn-1",
                  message_id: "msg-user-1",
                  text: "Run a subagent",
                  attachments: [],
                },
              },
              {
                threadId: parentThread.id,
                seq: 2,
                turnId: "turn-1",
                createdAtMs: 1_700_000_006_000,
                event: {
                  kind: "tool_call_started",
                  thread_id: parentThread.id,
                  turn_id: "turn-1",
                  call_id: "call-delegate-1",
                  title: "delegate_task",
                  tool_kind: "other",
                  raw_input: { task: "Check something" },
                },
              },
              {
                threadId: parentThread.id,
                seq: 3,
                turnId: "turn-1",
                createdAtMs: 1_700_000_006_500,
                event: {
                  kind: "tool_call_finished",
                  thread_id: parentThread.id,
                  turn_id: "turn-1",
                  call_id: "call-delegate-1",
                  status: "completed",
                  output: JSON.stringify({ childNodeId: "task-from-turn-1" }),
                  raw_output: null,
                },
              },
              {
                threadId: parentThread.id,
                seq: 4,
                turnId: "turn-1",
                createdAtMs: 1_700_000_008_000,
                event: {
                  kind: "message_completed",
                  thread_id: parentThread.id,
                  turn_id: "turn-1",
                  message_id: "msg-assistant-1",
                  content_index: 0,
                  text: "Delegated.",
                },
              },
            ],
            historyStartTurnIndex: null,
          } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
      subscribeGlobalThreads: (callbacks: GlobalThreadsCallbacks) => {
        callbacks.onInitialSnapshot({
          projects: [],
          threads: [parentThread, subagentThread],
          pendingApprovalsCount: 0,
        });
        return () => undefined;
      },
      subscribeThread: (_threadId: string, callbacks: ThreadSubscriptionCallbacks) => {
        capturedCallbacks = callbacks;
        callbacks.onInitialSnapshot({
          thread: parentThread,
          turns: [makeTurn(1), makeTurn(2)],
          events: [
            {
              threadId: parentThread.id,
              seq: 5,
              turnId: "turn-2",
              createdAtMs: 1_700_000_010_000,
              event: {
                kind: "user_message",
                thread_id: parentThread.id,
                turn_id: "turn-2",
                message_id: "msg-user-2",
                text: "Are you done?",
                attachments: [],
              },
            },
            {
              threadId: parentThread.id,
              seq: 6,
              turnId: "turn-2",
              createdAtMs: 1_700_000_012_000,
              event: {
                kind: "message_completed",
                thread_id: parentThread.id,
                turn_id: "turn-2",
                message_id: "msg-assistant-2",
                content_index: 0,
                text: "Yes.",
              },
            },
          ],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 6,
          historyStartTurnIndex: 2,
        });
        return () => undefined;
      },
    } as unknown as KingsCodeDaemonClient;

    const snapshots: Extract<OrchestrationV2ThreadStreamItem, { kind: "snapshot" }>[] = [];
    let page: Awaited<ReturnType<typeof loadKingsCodeThreadHistoryPage>> = null;
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          // Populate the adapter's cached thread list so `subagentChildrenFor` sees the child.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
            Stream.take(1),
            Stream.runCollect,
          );
          const stream = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: ThreadId.make(parentThread.id),
            acceptBoundedSnapshot: true,
          });
          const fiber = yield* Stream.runForEach(Stream.take(stream, 3), (item) =>
            Effect.sync(() => {
              if (item.kind === "snapshot") snapshots.push(item);
            }),
          ).pipe(Effect.forkChild);
          yield* Effect.sleep("10 millis");
          const firstCursor = snapshots[0]?.historyCursor ?? "";
          page = yield* Effect.promise(() =>
            loadKingsCodeThreadHistoryPage({
              threadId: parentThread.id,
              cursor: firstCursor,
            }),
          );
          capturedCallbacks?.onEvent(7, {
            kind: "mode_changed",
            thread_id: parentThread.id,
            mode_id: "default",
          });
          yield* Fiber.await(fiber);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    // Before loading earlier history: Lineage still has the subagent, but Turn 2's timeline is clean.
    expect(snapshots[0]?.projection.subagents.map((s) => s.id)).toEqual([
      NodeId.make("task-from-turn-1"),
    ]);
    expect(
      snapshots[0]?.projection.visibleTurnItems.map((row) => `${row.item.runId}:${row.item.type}`),
    ).toEqual(["turn-2:user_message", "turn-2:assistant_message"]);

    // Loading earlier history returns Turn 1 with the subagent card right after `delegate_task`.
    expect(page?.items.map((row) => `${row.item.runId}:${row.item.type}`)).toEqual([
      "turn-1:user_message",
      "turn-1:dynamic_tool",
      "turn-1:subagent",
      "turn-1:assistant_message",
    ]);

    // Subsequent snapshots keep Turn 1's subagent card in Turn 1, never after Turn 2.
    expect(
      snapshots
        .at(-1)
        ?.projection.visibleTurnItems.map((row) => `${row.item.runId}:${row.item.type}`),
    ).toEqual([
      "turn-1:user_message",
      "turn-1:dynamic_tool",
      "turn-1:subagent",
      "turn-1:assistant_message",
      "turn-2:user_message",
      "turn-2:assistant_message",
    ]);
  });
});

describe("network retry, connecting startupPhase, and mergeAgentProbe", () => {
  function baseRetryThread(overrides: Partial<Thread> = {}): Thread {
    return {
      id: "thread-retry",
      projectId: "proj-1",
      title: "Retry Thread",
      provider: "acp",
      providerAgentId: "antigravity-acp",
      model: "gemini-pro-orchestrator-neon",
      providerSessionId: "session-agy-1",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: null,
      baseRef: null,
      worktreePath: null,
      status: "running",
      archived: false,
      lastSeq: 1,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_001_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "running",
      latestTurnStartedAtMs: 1_700_000_000_000,
      latestTurnFinishedAtMs: null,
      ...overrides,
    };
  }

  function baseRunningTurn(overrides: Partial<Turn> = {}): Turn {
    return {
      id: "turn-1",
      threadId: "thread-retry",
      turnIndex: 1,
      status: "running",
      headSha: null,
      preTurnCommitSha: null,
      preTurnIndexSha: null,
      preTurnRef: null,
      postTurnCommitSha: null,
      postTurnRef: null,
      inputTokens: null,
      outputTokens: null,
      contextUsedTokens: null,
      contextWindowTokens: null,
      costUsd: null,
      startedAtMs: 1_700_000_000_000,
      finishedAtMs: null,
      ...overrides,
    };
  }

  it("projects provider_retry_updated into retry error items and merges turn_failed without duplicates", () => {
    const thread = baseRetryThread();
    const startedMs = 1_700_000_001_000;
    const recoveredMs = 1_700_000_004_000;

    // 1. Running retry row
    const runningProjection = buildThreadProjection({
      thread,
      turns: [baseRunningTurn()],
      events: [
        {
          threadId: thread.id,
          seq: 1,
          turnId: "turn-1",
          createdAtMs: startedMs,
          event: {
            kind: "provider_retry_updated",
            thread_id: thread.id,
            turn_id: "turn-1",
            status: "running",
            message: "There was a network issue connecting to the server, please try again.",
            attempt: 1,
            max_attempts: 10,
            retry_delay_ms: 2_000,
            updated_at_ms: startedMs,
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    const runningErrors = runningProjection.turnItems.filter((item) => item.type === "error");
    expect(runningErrors).toHaveLength(1);
    expect(providerErrorPresentation(runningErrors[0]!)).toEqual({
      label: "Retrying provider (1/10)",
      detail:
        "There was a network issue connecting to the server, please try again. Retrying in 2s.",
    });

    // 2. Recovered retry updates same item in-place and preserves startedAt
    const recoveredProjection = buildThreadProjection({
      thread: baseRetryThread({ status: "idle", latestTurnStatus: "completed" }),
      turns: [baseRunningTurn({ status: "completed", finishedAtMs: recoveredMs })],
      events: [
        {
          threadId: thread.id,
          seq: 1,
          turnId: "turn-1",
          createdAtMs: startedMs,
          event: {
            kind: "provider_retry_updated",
            thread_id: thread.id,
            turn_id: "turn-1",
            status: "running",
            message: "There was a network issue connecting to the server, please try again.",
            attempt: 1,
            max_attempts: 10,
            retry_delay_ms: 2_000,
            updated_at_ms: startedMs,
          },
        },
        {
          threadId: thread.id,
          seq: 2,
          turnId: "turn-1",
          createdAtMs: recoveredMs,
          event: {
            kind: "provider_retry_updated",
            thread_id: thread.id,
            turn_id: "turn-1",
            status: "completed",
            message: "There was a network issue connecting to the server, please try again.",
            attempt: 1,
            max_attempts: 10,
            updated_at_ms: recoveredMs,
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    const recoveredErrors = recoveredProjection.turnItems.filter((item) => item.type === "error");
    expect(recoveredErrors).toHaveLength(1);
    expect(DateTime.toEpochMillis(recoveredErrors[0]!.startedAt!)).toBe(startedMs);
    expect(providerErrorPresentation(recoveredErrors[0]!)).toEqual({
      label: "Provider recovered (1/10 retries)",
      detail: "There was a network issue connecting to the server, please try again.",
    });

    // 3. Exhausted retry merged into turn_failed keeps a single error card
    const failedProjection = buildThreadProjection({
      thread: baseRetryThread({ status: "error", latestTurnStatus: "failed" }),
      turns: [baseRunningTurn({ status: "failed", finishedAtMs: recoveredMs })],
      events: [
        {
          threadId: thread.id,
          seq: 1,
          turnId: "turn-1",
          createdAtMs: startedMs,
          event: {
            kind: "provider_retry_updated",
            thread_id: thread.id,
            turn_id: "turn-1",
            status: "running",
            message: "fetch failed: ECONNRESET",
            attempt: 2,
            max_attempts: 10,
            retry_delay_ms: 4_000,
            updated_at_ms: startedMs,
          },
        },
        {
          threadId: thread.id,
          seq: 2,
          turnId: "turn-1",
          createdAtMs: recoveredMs,
          event: {
            kind: "turn_failed",
            thread_id: thread.id,
            turn_id: "turn-1",
            message: "fetch failed: ECONNRESET",
            auth_required: false,
            finished_at_ms: recoveredMs,
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    const failedErrors = failedProjection.turnItems.filter((item) => item.type === "error");
    expect(failedErrors).toHaveLength(1);
    expect(failedErrors[0]!.retry?.retryDelayMs).toBeNull();
    expect(providerErrorPresentation(failedErrors[0]!)).toEqual({
      label: "Provider error after 2/10 retries",
      detail: "fetch failed: ECONNRESET",
    });

    // 4. Interrupted retry via provider_retry_updated
    const interruptedProjection = buildThreadProjection({
      thread: baseRetryThread({ status: "idle", latestTurnStatus: "interrupted" }),
      turns: [baseRunningTurn({ status: "interrupted", finishedAtMs: recoveredMs })],
      events: [
        {
          threadId: thread.id,
          seq: 1,
          turnId: "turn-1",
          createdAtMs: startedMs,
          event: {
            kind: "provider_retry_updated",
            thread_id: thread.id,
            turn_id: "turn-1",
            status: "interrupted",
            message: "fetch failed: ECONNRESET",
            attempt: 1,
            max_attempts: 10,
            updated_at_ms: recoveredMs,
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    const interruptedErrors = interruptedProjection.turnItems.filter(
      (item) => item.type === "error",
    );
    expect(interruptedErrors).toHaveLength(1);
    expect(providerErrorPresentation(interruptedErrors[0]!)).toEqual({
      label: "Provider retry stopped (1/10)",
      detail: "fetch failed: ECONNRESET",
    });

    // 5. Safety net closes still-running retry items on turn_completed and turn_interrupted
    const safetyCompleted = buildThreadProjection({
      thread: baseRetryThread({ status: "idle", latestTurnStatus: "completed" }),
      turns: [baseRunningTurn({ status: "completed", finishedAtMs: recoveredMs })],
      events: [
        {
          threadId: thread.id,
          seq: 1,
          turnId: "turn-1",
          createdAtMs: startedMs,
          event: {
            kind: "provider_retry_updated",
            thread_id: thread.id,
            turn_id: "turn-1",
            status: "running",
            message: "Socket disconnected",
            attempt: 1,
            max_attempts: 10,
            retry_delay_ms: 2_000,
            updated_at_ms: startedMs,
          },
        },
        {
          threadId: thread.id,
          seq: 2,
          turnId: "turn-1",
          createdAtMs: recoveredMs,
          event: {
            kind: "turn_completed",
            thread_id: thread.id,
            turn_id: "turn-1",
            stop_reason: "end_turn",
            finished_at_ms: recoveredMs,
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    const safetyErrors = safetyCompleted.turnItems.filter((item) => item.type === "error");
    expect(safetyErrors).toHaveLength(1);
    expect(safetyErrors[0]!.status).toBe("completed");
    expect(safetyErrors[0]!.retry?.retryDelayMs).toBeNull();
  });

  it("sets startupPhase='connecting' on active session only before output or retry items", () => {
    const thread = baseRetryThread();
    const ts = DateTime.makeUnsafe(1_700_000_000_000);
    const instanceId = ProviderInstanceId.make("antigravity");

    const connectingSessions = kingsCodeProviderSessions(
      thread,
      instanceId,
      "/tmp/repo",
      thread.model,
      ts,
      ts,
      true,
    );
    expect(connectingSessions[0]?.startupPhase).toBe("connecting");

    const plainSessions = kingsCodeProviderSessions(
      thread,
      instanceId,
      "/tmp/repo",
      thread.model,
      ts,
      ts,
      false,
    );
    expect(plainSessions[0]).toBeDefined();
    expect("startupPhase" in plainSessions[0]!).toBe(false);

    // Before first output or retry on an active running turn
    const connectingProjection = buildThreadProjection({
      thread,
      turns: [baseRunningTurn()],
      events: [
        {
          threadId: thread.id,
          seq: 1,
          turnId: "turn-1",
          createdAtMs: 1_700_000_000_100,
          event: {
            kind: "user_message",
            thread_id: thread.id,
            turn_id: "turn-1",
            message_id: "msg-user-1",
            text: "Hello",
            attachments: [],
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    expect(connectingProjection.providerSessions[0]?.startupPhase).toBe("connecting");
    expect(deriveLatestThreadRun(connectingProjection)?.providerStartingLabel).toBe(
      "Connecting to Antigravity",
    );

    // Once provider_retry_updated arrives, startupPhase is cleared
    const retryingProjection = buildThreadProjection({
      thread,
      turns: [baseRunningTurn()],
      events: [
        {
          threadId: thread.id,
          seq: 1,
          turnId: "turn-1",
          createdAtMs: 1_700_000_000_100,
          event: {
            kind: "user_message",
            thread_id: thread.id,
            turn_id: "turn-1",
            message_id: "msg-user-1",
            text: "Hello",
            attachments: [],
          },
        },
        {
          threadId: thread.id,
          seq: 2,
          turnId: "turn-1",
          createdAtMs: 1_700_000_001_000,
          event: {
            kind: "provider_retry_updated",
            thread_id: thread.id,
            turn_id: "turn-1",
            status: "running",
            message: "Retrying connection",
            attempt: 1,
            max_attempts: 10,
            retry_delay_ms: 2_000,
            updated_at_ms: 1_700_000_001_000,
          },
        },
      ],
      inFlight: { messages: [], pendingApprovals: [] },
    });
    expect("startupPhase" in (retryingProjection.providerSessions[0] ?? {})).toBe(false);
    expect(deriveLatestThreadRun(retryingProjection)?.providerStartingLabel).toBeUndefined();
  });

  it("preserves cached models and auth across transient probe failures in mergeAgentProbe", () => {
    const previous: AgentProbe = {
      ...sampleClaudeProbe({
        agentId: "antigravity-acp",
        agentName: "Antigravity",
        agentVersion: "1.5.13",
        modelConfigOptions: {
          "claude-opus-4-6": [
            {
              id: "effort",
              name: "Effort",
              description: null,
              category: "thought_level",
              currentValue: "high",
              choices: [
                { value: "low", name: "Low", description: null },
                { value: "high", name: "High", description: null },
              ],
            },
          ],
        },
        slashCommands: [{ name: "plan", description: "Plan", inputHint: null }],
        usageLimits: {
          planName: "Pro",
          primary: null,
          secondary: null,
          extraUsage: null,
          unavailableReason: null,
          updatedAtMs: 1_700_000_000_000,
        },
      }),
    };

    const offlineProbe: AgentProbe = {
      agentId: "antigravity-acp",
      probedAtMs: 1_700_000_060_000,
      agentName: null,
      agentVersion: null,
      configOptions: [],
      slashCommands: [],
      authState: "unknown",
      account: null,
      authMethods: [],
      canLogout: false,
      error: "Timed out after 20s waiting for agent handshake",
      usageLimits: null,
    };

    const merged = mergeAgentProbe(previous, offlineProbe);
    expect(merged.error).toBe(offlineProbe.error);
    expect(merged.probedAtMs).toBe(offlineProbe.probedAtMs);
    expect(merged.agentName).toBe(previous.agentName);
    expect(merged.agentVersion).toBe(previous.agentVersion);
    expect(merged.configOptions).toEqual(previous.configOptions);
    expect(merged.modelConfigOptions).toEqual(previous.modelConfigOptions);
    expect(merged.slashCommands).toEqual(previous.slashCommands);
    expect(merged.authState).toBe("authenticated");
    expect(merged.account).toEqual(previous.account);
    expect(merged.authMethods).toEqual(previous.authMethods);
    expect(merged.canLogout).toBe(true);
    expect(merged.usageLimits).toEqual(previous.usageLimits);

    // Explicit unauthenticated state is never overwritten by cached auth/models
    const signedOutProbe: AgentProbe = {
      ...offlineProbe,
      authState: "unauthenticated",
      error: "Authentication required",
    };
    expect(mergeAgentProbe(previous, signedOutProbe)).toEqual(signedOutProbe);

    // Healthy probe replaces cached data cleanly
    const recoveredProbe: AgentProbe = {
      ...offlineProbe,
      agentName: "Antigravity",
      agentVersion: "1.5.14",
      error: null,
    };
    expect(mergeAgentProbe(previous, recoveredProbe)).toEqual(recoveredProbe);
  });

  it("projects update_steps and TodoWrite tool calls into todo_list plans instead of raw tool rows", () => {
    const thread: DaemonThread = {
      id: "thread-steps",
      projectId: "proj-1",
      title: "Release flow",
      agentId: "antigravity-acp",
      model: "gemini",
      worktreePath: null,
      branch: "main",
      interactionMode: "default",
      status: "running",
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_005_000,
    };
    const turns: Turn[] = [
      {
        id: "turn-1",
        threadId: thread.id,
        prompt: "Cut 0.2.4",
        status: "running",
        startedAtMs: 1_700_000_001_000,
        endedAtMs: null,
        error: null,
      },
    ];
    const events: ThreadEventRecord[] = [
      {
        threadId: thread.id,
        seq: 1,
        turnId: "turn-1",
        createdAtMs: 1_700_000_002_000,
        event: {
          kind: "tool_call_started",
          thread_id: thread.id,
          turn_id: "turn-1",
          call_id: "call-steps-1",
          title: "Run update_steps",
          tool_kind: "other",
          raw_input: {
            steps: [
              { title: "Fix drift", status: "done" },
              { title: "Skip wait", status: "skipped" },
              { title: "Merge PRs", status: "in_progress" },
              { title: "Cut release", status: "pending" },
            ],
          },
          parent_call_id: null,
        },
      },
      {
        threadId: thread.id,
        seq: 2,
        turnId: "turn-1",
        createdAtMs: 1_700_000_003_000,
        event: {
          kind: "tool_call_finished",
          thread_id: thread.id,
          turn_id: "turn-1",
          call_id: "call-steps-1",
          status: "completed",
          output: "OK",
          raw_output: null,
          images: [],
        },
      },
      {
        threadId: thread.id,
        seq: 3,
        turnId: "turn-1",
        createdAtMs: 1_700_000_004_000,
        event: {
          kind: "tool_call_started",
          thread_id: thread.id,
          turn_id: "turn-1",
          call_id: "call-subagent-steps",
          title: "Run update_steps",
          tool_kind: "other",
          raw_input: {
            steps: [{ title: "Subagent internal step", status: "in_progress" }],
          },
          parent_call_id: "call-parent-subagent",
        },
      },
    ];

    const projection = buildThreadProjection({ thread, turns, events });
    expect(projection.plans).toEqual([
      expect.objectContaining({
        kind: "todo_list",
        status: "active",
        steps: [
          { id: "turn-1-step-0", text: "Fix drift", status: "completed" },
          { id: "turn-1-step-1", text: "Skip wait", status: "completed" },
          { id: "turn-1-step-2", text: "Merge PRs", status: "running" },
          { id: "turn-1-step-3", text: "Cut release", status: "pending" },
        ],
      }),
    ]);
    expect(
      projection.turnItems.filter(
        (item) => item.type === "dynamic_tool" && item.title.includes("update_steps"),
      ),
    ).toHaveLength(1);
    expect(projection.turnItems.filter((item) => item.type === "todo_list")).toHaveLength(1);
  });

  it("updates live currentThread.status on thread_status_changed so queued runs become held when idle", async () => {
    const runningThread: Thread = {
      id: "thread-live-status",
      projectId: "proj-1",
      title: "Main thread",
      provider: "claude_code",
      providerAgentId: "claude-code",
      model: "claude-sonnet-4-6",
      providerSessionId: "sess-1",
      workspaceMode: "local",
      runtimeMode: "approval-required",
      interactionMode: "default",
      branch: "main",
      baseRef: null,
      worktreePath: null,
      status: "running",
      archived: false,
      sideChat: false,
      lastSeq: 2,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_002_000,
      latestTurnId: "turn-1",
      latestTurnStatus: "running",
      latestTurnStartedAtMs: 1_700_000_000_000,
      latestTurnFinishedAtMs: null,
    };
    const runningTurn: Turn = {
      id: "turn-1",
      threadId: runningThread.id,
      turnIndex: 1,
      status: "running",
      headSha: null,
      preTurnCommitSha: null,
      preTurnIndexSha: null,
      preTurnRef: null,
      postTurnCommitSha: null,
      postTurnRef: null,
      inputTokens: null,
      outputTokens: null,
      contextUsedTokens: null,
      contextWindowTokens: null,
      costUsd: null,
      startedAtMs: 1_700_000_000_000,
      finishedAtMs: null,
      checkpointStatus: null,
      checkpointWarning: null,
      checkpointFiles: [],
    };
    let capturedCallbacks: ThreadSubscriptionCallbacks | null = null;
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string): Promise<T> => {
        if (method === "system.info") return sampleSystemInfo() as T;
        if (method === "system.env_health") return sampleEnvHealth() as T;
        if (method === "system.settings_get") {
          return { settings: sampleAppSettings() } satisfies SystemSettingsGetResult as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: null } satisfies SystemUiSettingsGetResult as T;
        }
        if (method === "system.keybindings_get") return { rules: [] } as T;
        if (method === "git.project_identities") return { identities: [] } as T;
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
      subscribeGlobalThreads: (callbacks: GlobalThreadsCallbacks) => {
        callbacks.onInitialSnapshot({
          projects: [],
          threads: [runningThread],
          pendingApprovalsCount: 0,
        });
        return () => undefined;
      },
      subscribeThread: (_threadId: string, callbacks: ThreadSubscriptionCallbacks) => {
        capturedCallbacks = callbacks;
        callbacks.onInitialSnapshot({
          thread: runningThread,
          turns: [runningTurn],
          events: [
            {
              threadId: runningThread.id,
              seq: 1,
              turnId: "turn-1",
              createdAtMs: 1_700_000_000_000,
              event: {
                kind: "user_message",
                thread_id: runningThread.id,
                turn_id: "turn-1",
                message_id: "msg-user-1",
                text: "Kick off subagent",
                attachments: [],
              },
            },
            {
              threadId: runningThread.id,
              seq: 2,
              turnId: null,
              createdAtMs: 1_700_000_001_000,
              event: {
                kind: "queue_updated",
                thread_id: runningThread.id,
                queued: [
                  {
                    id: "q-1",
                    threadId: runningThread.id,
                    position: 1,
                    text: "Paused follow-up",
                    attachments: [],
                    messageId: "msg-q-1",
                    model: null,
                    configValues: [],
                    createdAtMs: 1_700_000_001_000,
                  },
                ],
              },
            },
          ],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 2,
        });
        return () => undefined;
      },
    } as unknown as KingsCodeDaemonClient;

    const snapshots: Extract<OrchestrationV2ThreadStreamItem, { kind: "snapshot" }>[] = [];
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedKingsCodeConnection());
          const stream = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: ThreadId.make(runningThread.id),
          });
          const fiber = yield* Stream.runForEach(Stream.take(stream, 3), (item) =>
            Effect.sync(() => {
              if (item.kind === "snapshot") snapshots.push(item);
            }),
          ).pipe(Effect.forkChild);
          yield* Effect.sleep("10 millis");
          capturedCallbacks?.onEvent(3, {
            kind: "thread_status_changed",
            thread_id: runningThread.id,
            status: "idle",
            message: null,
          });
          capturedCallbacks?.onEvent(4, {
            kind: "turn_interrupted",
            thread_id: runningThread.id,
            turn_id: "turn-1",
            reason: "cancelled",
            finished_at_ms: 1_700_000_005_000,
          });
          yield* Fiber.await(fiber);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    const initialQueued = snapshots[0]?.projection.runs.find((r) => r.status === "queued");
    expect(initialQueued?.queueHeld).toBe(false);

    const latestProjection = snapshots.at(-1)?.projection;
    expect(latestProjection).toBeDefined();
    const settledQueued = latestProjection!.runs.find((r) => r.status === "queued");
    expect(settledQueued?.queueHeld).toBe(true);
    expect(deriveThreadStructureRuntime(latestProjection!)?.status).toBe("interrupted");
  });
});
