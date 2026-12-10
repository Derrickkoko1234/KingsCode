import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import {
  CommandId,
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  PreviewInvalidUrlError,
  ThreadId,
  WS_METHODS,
} from "@t3tools/contracts";
import {
  PrimaryConnectionTarget,
  SshConnectionProfile,
  SshConnectionTarget,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory } from "@t3tools/client-runtime/rpc";
import { presentThreadShell } from "@t3tools/client-runtime/state/models";
import { asLaunchingThread, isThreadWorking } from "@t3tools/client-runtime/state/thread-inbox";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type { Thread } from "@kingscode/protocol";
import { resolveSidebarRowStatus } from "../components/Sidebar.logic";
import { environmentCatalog } from "../connection/catalog";
import { parsePrimaryBearerTokenOption } from "../connection/platform";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { providerErrorPresentation } from "../session-logic";
import { setKingsCodeBrowserDaemonMode } from "@kingscode/client/daemonBootstrap";
import type { KingsCodeDaemonClient } from "@kingscode/client/daemonClient";
import { buildThreadProjection, mapThreadToShell } from "@kingscode/client/kingsCodeAdapter";
import { createWebKingsCodeRpcSessionLayer } from "./webKingsCodeAdapter";
import {
  createPreviewRunner,
  preparedKingsCodeConnection,
  previewFixture,
  sampleAppSettings,
  sampleEnvHealth,
  sampleSystemInfo,
  TEST_ENVIRONMENT_ID,
  RESET_AT,
  limitedThread,
  baseRetryThread,
  baseRunningTurn,
} from "@kingscode/client/kingsCodeAdapter.testkit";

describe("KingsCode adapter preview forwarding", () => {
  const { threadId, remoteUrl, remote, remoteConnection } = previewFixture;
  const otherThreadId = ThreadId.make("other-preview-thread");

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

  const runPreview = createPreviewRunner(createWebKingsCodeRpcSessionLayer);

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

  it("looks up the matching alternate SSH route on open and closes its forward with the tab", async () => {
    const sshTarget = { alias: "devbox", hostname: "devbox.test", username: "dev", port: 22 };
    const target = SshConnectionTarget.make({
      environmentId: TEST_ENVIRONMENT_ID,
      label: "SSH daemon",
      connectionId: "ssh-devbox",
    });
    const getAtom = appAtomRegistry.get.bind(appAtomRegistry);
    const get = vi.spyOn(appAtomRegistry, "get").mockImplementation((atom) =>
      atom === environmentCatalog.catalogValueAtom
        ? {
            isReady: true,
            entries: new Map([
              [
                TEST_ENVIRONMENT_ID,
                {
                  target: remoteConnection.target,
                  profile: Option.none(),
                  enabled: true,
                  alternateRoutes: [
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
          expect(get).not.toHaveBeenCalledWith(environmentCatalog.catalogValueAtom);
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
    expect(closePreviewTunnelProxy.mock.invocationCallOrder[0]).toBeLessThan(
      rpc.mock.invocationCallOrder[2]!,
    );
    expect(rpc.mock.calls).toEqual([
      ["preview.open_tunnel", { port: 3000, host: "127.0.0.1" }],
      ["preview.close", { threadId }],
      ["preview.close_tunnel", { token: tunnel.token }],
    ]);
  });

  it("opens IPv6 loopback on the browser daemon proxy and closes it when the thread is deleted", async () => {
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
            runtime: "server",
          });
          expect(preview.navStatus).toMatchObject({
            url: "https://daemon.test/api/preview-proxy/test-tunnel/a?b=c#d",
          });
          yield* client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.delete",
            commandId: CommandId.make("delete-preview-thread"),
            threadId,
          });
          expect(rpc.mock.calls).toEqual([
            ["preview.open_tunnel", { port: 80, host: "[::1]" }],
            ["thread.delete", { threadId }],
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

describe("kingsCodeAdapter", () => {
  it("refreshes local editors on focus and removes both lifecycle listeners when the session closes", async () => {
    const invoke = vi.fn(async (command: string) =>
      command === "list_available_editors" ? ["vscode", "unknown-editor"] : undefined,
    );
    const target = Object.assign(new EventTarget(), { __TAURI_INTERNALS__: { invoke } });
    const addListener = vi.spyOn(target, "addEventListener");
    const removeListener = vi.spyOn(target, "removeEventListener");
    vi.stubGlobal("window", target);

    const request = vi.fn(async (method: string) => {
      switch (method) {
        case "system.info":
          return sampleSystemInfo();
        case "system.env_health":
          return sampleEnvHealth();
        case "system.settings_get":
          return { settings: sampleAppSettings() };
        case "system.ui_settings_get":
          return { settings: null };
        case "system.keybindings_get":
          return { rules: [] };
        default:
          throw new Error(`Unexpected mock RPC method: ${method}`);
      }
    });
    const client = {
      ensureConnected: async () => undefined,
      request,
    } as unknown as KingsCodeDaemonClient;

    try {
      await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const session = yield* (yield* RpcSessionFactory).connect(
              preparedKingsCodeConnection(),
            );
            expect((yield* session.initialConfig).availableEditors).toEqual(["vscode"]);
            yield* session.client[WS_METHODS.shellOpenInEditor]({
              cwd: "/workspace",
              editor: "vscode",
            });
            expect(invoke).toHaveBeenCalledWith(
              "open_in_editor",
              { editorId: "vscode", path: "/workspace" },
              undefined,
            );

            invoke.mockClear();
            request.mockClear();
            target.dispatchEvent(new Event("focus"));
            expect(invoke).toHaveBeenCalledWith("list_available_editors", {}, undefined);
            expect(request).toHaveBeenCalledWith("system.keybindings_get", {});
          }),
        ).pipe(Effect.provide(createWebKingsCodeRpcSessionLayer(client))),
      );

      for (const event of ["focus", "online"]) {
        const registered = addListener.mock.calls.find(([name]) => name === event);
        expect(registered?.[1]).toBeTypeOf("function");
        expect(removeListener).toHaveBeenCalledWith(event, registered?.[1]);
      }
      request.mockClear();
      target.dispatchEvent(new Event("focus"));
      expect(request).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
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
      sideChat: false,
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

  it("treats blank or nullish primary bearer tokens as absent Option.none()", () => {
    expect(Option.isNone(parsePrimaryBearerTokenOption(""))).toBe(true);
    expect(Option.isNone(parsePrimaryBearerTokenOption("   "))).toBe(true);
    expect(Option.isNone(parsePrimaryBearerTokenOption(null))).toBe(true);
    expect(Option.isNone(parsePrimaryBearerTokenOption(undefined))).toBe(true);
  });
});

describe("usage limits", () => {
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
});

describe("network retry, connecting startupPhase, and mergeAgentProbe", () => {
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
});
