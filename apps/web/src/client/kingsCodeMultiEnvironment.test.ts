import type {
  AppSettings,
  EnvHealth,
  Project as DaemonProject,
  SystemInfo,
  Thread as DaemonThread,
} from "@kingscode/protocol";
import {
  BearerConnectionTarget,
  ConnectionBlockedError,
  PrimaryConnectionTarget,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory } from "@t3tools/client-runtime/rpc";
import {
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  WS_METHODS,
  type FilesystemBrowseResult,
  type OrchestrationV2ShellStreamItem,
  type ServerLifecycleStreamEvent,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { setKingsCodeDaemonBootstrap } from "./daemonBootstrap";
import { getKingsCodeDaemonClient } from "./daemonClient";
import { createKingsCodeRpcSessionLayer, getCachedKingsCodeEnvHealth } from "./kingsCodeAdapter";

type WsListener = (event: unknown) => void;

interface MockDaemonConfig {
  readonly environmentId: string;
  readonly label: string;
  readonly token: string;
  readonly projects: ReadonlyArray<DaemonProject>;
  readonly threads: ReadonlyArray<DaemonThread>;
  readonly envHealth: EnvHealth;
  readonly onRequest?: (method: string, params: unknown) => unknown;
}

class MultiDaemonWebSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;

  static instances: Array<MultiDaemonWebSocket> = [];
  static handlersByWsPrefix = new Map<string, MockDaemonConfig>();

  readonly url: string;
  readyState = MultiDaemonWebSocket.CONNECTING;
  binaryType = "blob";
  readonly sentFrames: Array<Record<string, unknown>> = [];
  readonly rpcMethods: Array<{ readonly method: string; readonly params: unknown }> = [];
  closeCalls = 0;
  private readonly listeners = new Map<string, Set<WsListener>>();
  private readonly config: MockDaemonConfig;

  constructor(url: string) {
    this.url = url;
    const match = [...MultiDaemonWebSocket.handlersByWsPrefix.entries()].find(([prefix]) =>
      url.startsWith(prefix),
    );
    if (!match) {
      throw new Error(`No mock daemon registered for WebSocket URL ${url}`);
    }
    this.config = match[1];
    MultiDaemonWebSocket.instances.push(this);
    queueMicrotask(() => {
      if (this.readyState === MultiDaemonWebSocket.CLOSED) return;
      this.readyState = MultiDaemonWebSocket.OPEN;
      this.dispatch("open", {});
    });
  }

  addEventListener(type: string, listener: WsListener): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  send(data: string | ArrayBufferLike): void {
    if (typeof data !== "string") return;
    const frame = JSON.parse(data) as Record<string, unknown>;
    this.sentFrames.push(frame);
    if (frame.type === "auth") {
      queueMicrotask(() => {
        if (this.readyState !== MultiDaemonWebSocket.OPEN) return;
        if (frame.token !== this.config.token) {
          this.dispatch("message", {
            data: JSON.stringify({ type: "auth_err", message: "Invalid token" }),
          });
          return;
        }
        this.dispatch("message", {
          data: JSON.stringify({ type: "auth_ok", protocolVersion: 1 }),
        });
      });
      return;
    }
    if (frame.type === "req") {
      const id = String(frame.id);
      const method = String(frame.method);
      const params = frame.params;
      this.rpcMethods.push({ method, params });
      queueMicrotask(() => {
        if (this.readyState !== MultiDaemonWebSocket.OPEN) return;
        const result = this.handleRpc(method, params);
        this.dispatch("message", {
          data: JSON.stringify({ type: "res", id, ok: true, result }),
        });
      });
    }
  }

  close(): void {
    this.closeCalls += 1;
    if (this.readyState === MultiDaemonWebSocket.CLOSED) return;
    this.readyState = MultiDaemonWebSocket.CLOSED;
    this.dispatch("close", {});
  }

  private handleRpc(method: string, params: unknown): unknown {
    const custom = this.config.onRequest?.(method, params);
    if (custom !== undefined) return custom;
    switch (method) {
      case "system.info":
        return {
          environmentId: this.config.environmentId,
          appName: "KingsCode",
          version: "0.1.0",
          os: "macos",
          arch: "aarch64",
          protocolVersion: 1,
          dataDir: `/tmp/${this.config.environmentId}`,
        } satisfies SystemInfo;
      case "system.env_health":
        return this.config.envHealth;
      case "system.settings_get":
        return {
          settings: {
            defaultAgentId: "claude-code",
            worktreesDir: null,
            acpAgents: [],
          } satisfies AppSettings,
        };
      case "system.ui_settings_get":
        return { settings: {} };
      case "system.keybindings_get":
        return { rules: [] };
      case "project.list":
        return { projects: this.config.projects };
      case "git.project_identities":
        return { identities: [] };
      case "threads.subscribe":
        return { projects: this.config.projects, threads: this.config.threads };
      case "agent.list_skills":
        return { agents: [] };
      case "system.ping":
        return { ok: true };
      default:
        return {};
    }
  }

  private dispatch(type: string, event: unknown): void {
    const set = this.listeners.get(type);
    if (!set) return;
    for (const listener of set) {
      listener(event);
    }
  }
}

function makeEnvHealth(shell: string): EnvHealth {
  const tool = (name: string) => ({
    name,
    command: name,
    found: true,
    path: `/usr/bin/${name}`,
    version: "1.0.0",
    meetsMinimum: true,
    error: null,
  });
  return {
    loginShell: shell,
    fromCache: false,
    refreshedAtMs: 1_700_000_000_000,
    git: tool("git"),
    node: tool("node"),
    gh: tool("gh"),
    claude: tool("claude"),
    anthropicApiKeySet: false,
    anthropicBaseUrl: null,
    warnings: [],
    claudeSettingsSources: [],
    acpAgents: [],
    configuredAgents: [],
  };
}

function makeProject(id: string, name: string, rootPath: string): DaemonProject {
  return {
    id,
    name,
    rootPath,
    defaultBranch: "main",
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_000,
    setupScript: null,
    trustClaudeSettings: false,
    trackedFolders: [],
    envVars: {},
  };
}

const ENV_A = EnvironmentId.make("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
const ENV_B = EnvironmentId.make("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");

describe("multi-environment KingsCode sessions", () => {
  afterEach(() => {
    setKingsCodeDaemonBootstrap(null);
    getKingsCodeDaemonClient().resetConnection("test cleanup");
    MultiDaemonWebSocket.instances = [];
    MultiDaemonWebSocket.handlersByWsPrefix.clear();
    vi.unstubAllGlobals();
  });

  it("creates isolated clients for two PreparedConnections, tags emitted entities with their own environmentId, and disposes owned clients on close", async () => {
    vi.stubGlobal("WebSocket", MultiDaemonWebSocket);
    setKingsCodeDaemonBootstrap({
      httpUrl: "http://127.0.0.1:43123",
      wsUrl: "ws://127.0.0.1:43123/ws",
      token: "token-local",
    });

    const healthA = makeEnvHealth("/bin/zsh");
    const healthB = makeEnvHealth("/bin/bash");

    MultiDaemonWebSocket.handlersByWsPrefix.set("ws://127.0.0.1:43123/ws", {
      environmentId: ENV_A,
      label: "MacBook Pro",
      token: "token-local",
      projects: [makeProject("proj-a", "Alpha", "/Users/dev/alpha")],
      threads: [],
      envHealth: healthA,
    });
    MultiDaemonWebSocket.handlersByWsPrefix.set("ws://127.0.0.1:43124/ws", {
      environmentId: ENV_B,
      label: "Linux GPU Box",
      token: "token-remote-b",
      projects: [makeProject("proj-b", "Beta", "/srv/beta")],
      threads: [],
      envHealth: healthB,
    });

    const connA: PreparedConnection = {
      environmentId: ENV_A,
      label: "MacBook Pro",
      httpBaseUrl: "http://127.0.0.1:43123",
      socketUrl: "ws://127.0.0.1:43123/ws?orchestrationProtocol=2",
      httpAuthorization: null,
      target: PrimaryConnectionTarget.make({
        environmentId: ENV_A,
        label: "MacBook Pro",
        httpBaseUrl: "http://127.0.0.1:43123",
        wsBaseUrl: "ws://127.0.0.1:43123/ws",
      }),
    };
    const connB: PreparedConnection = {
      environmentId: ENV_B,
      label: "Linux GPU Box",
      httpBaseUrl: "http://127.0.0.1:43124",
      socketUrl: "ws://127.0.0.1:43124/ws?orchestrationProtocol=2",
      httpAuthorization: { _tag: "Bearer", token: "token-remote-b" },
      target: BearerConnectionTarget.make({
        environmentId: ENV_B,
        label: "Linux GPU Box",
        connectionId: "conn-b",
      }),
      descriptor: {
        environmentId: ENV_B,
        label: "Linux GPU Box",
        platform: { os: "linux", arch: "x64", machine: "server" },
        serverVersion: "0.1.0",
        orchestrationProtocolVersion: 2,
        capabilities: { repositoryIdentity: true },
      },
    };

    const result = await Effect.runPromise(
      Effect.gen(function* () {
        const factory = yield* RpcSessionFactory;
        const scopeA = yield* Scope.make();
        const scopeB = yield* Scope.make();

        const sessionA = yield* factory.connect(connA).pipe(Scope.provide(scopeA));
        const sessionB = yield* factory.connect(connB).pipe(Scope.provide(scopeB));

        const configA = yield* sessionA.initialConfig;
        const configB = yield* sessionB.initialConfig;

        const lifecycleA = yield* (
          sessionA.client[WS_METHODS.subscribeServerLifecycle]({}) as Stream.Stream<
            ServerLifecycleStreamEvent,
            Error
          >
        ).pipe(Stream.take(2), Stream.runCollect);
        const lifecycleB = yield* (
          sessionB.client[WS_METHODS.subscribeServerLifecycle]({}) as Stream.Stream<
            ServerLifecycleStreamEvent,
            Error
          >
        ).pipe(Stream.take(2), Stream.runCollect);

        const shellA = yield* (
          sessionA.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}) as Stream.Stream<
            OrchestrationV2ShellStreamItem,
            Error
          >
        ).pipe(Stream.take(1), Stream.runCollect);
        const shellB = yield* (
          sessionB.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}) as Stream.Stream<
            OrchestrationV2ShellStreamItem,
            Error
          >
        ).pipe(Stream.take(1), Stream.runCollect);

        const envHealthADuring = getCachedKingsCodeEnvHealth(ENV_A);
        const envHealthBDuring = getCachedKingsCodeEnvHealth(ENV_B);

        // Close remote session B and confirm its socket closes while local session A remains alive.
        yield* Scope.close(scopeB, Exit.void);
        yield* sessionA.probe;

        yield* Scope.close(scopeA, Exit.void);
        return {
          configA,
          configB,
          lifecycleA,
          lifecycleB,
          shellA,
          shellB,
          envHealthADuring,
          envHealthBDuring,
        };
      }).pipe(Effect.provide(createKingsCodeRpcSessionLayer())),
    );

    // Two distinct WebSocket connections were opened to their respective URLs with their own tokens.
    expect(MultiDaemonWebSocket.instances).toHaveLength(2);
    const [wsA, wsB] = MultiDaemonWebSocket.instances;
    expect(wsA!.url).toBe("ws://127.0.0.1:43123/ws");
    expect(wsB!.url).toBe("ws://127.0.0.1:43124/ws?orchestrationProtocol=2");
    expect(wsA!.sentFrames[0]).toEqual({ type: "auth", token: "token-local" });
    expect(wsB!.sentFrames[0]).toEqual({ type: "auth", token: "token-remote-b" });
    expect(wsB!.closeCalls).toBeGreaterThanOrEqual(1);

    // Each server config & lifecycle stream carries its own environmentId and metadata.
    expect(result.configA.environment.environmentId).toBe(ENV_A);
    expect(result.configA.environment.label).toBe("MacBook Pro");
    expect(result.configB.environment.environmentId).toBe(ENV_B);
    expect(result.configB.environment.label).toBe("Linux GPU Box");
    expect(result.configB.environment.platform.machine).toBe("server");
    expect(result.configB.availableEditors).toEqual([]);

    const [welcomeA, readyA] = result.lifecycleA;
    const [welcomeB, readyB] = result.lifecycleB;
    expect(welcomeA?.type === "welcome" && welcomeA.payload.environment.environmentId).toBe(ENV_A);
    expect(readyA?.type === "ready" && readyA.payload.environment.environmentId).toBe(ENV_A);
    expect(welcomeB?.type === "welcome" && welcomeB.payload.environment.environmentId).toBe(ENV_B);
    expect(readyB?.type === "ready" && readyB.payload.environment.environmentId).toBe(ENV_B);

    // Shell snapshots come from each session's own daemon without cross-talk.
    const snapA = result.shellA[0];
    const snapB = result.shellB[0];
    expect(snapA?.kind === "snapshot" && snapA.snapshot.projects.map((p) => p.title)).toEqual([
      "Alpha",
    ]);
    expect(snapB?.kind === "snapshot" && snapB.snapshot.projects.map((p) => p.title)).toEqual([
      "Beta",
    ]);

    // EnvHealth cache is scoped per environment without cross-talk.
    expect(result.envHealthADuring?.loginShell).toBe("/bin/zsh");
    expect(result.envHealthBDuring?.loginShell).toBe("/bin/bash");
  });

  it("rejects non-local connections with null or DPoP authorization", async () => {
    vi.stubGlobal("WebSocket", MultiDaemonWebSocket);
    setKingsCodeDaemonBootstrap({
      httpUrl: "http://127.0.0.1:43123",
      wsUrl: "ws://127.0.0.1:43123/ws",
      token: "token-local",
    });

    const baseRemote: Omit<PreparedConnection, "httpAuthorization"> = {
      environmentId: ENV_B,
      label: "Remote Server",
      httpBaseUrl: "http://127.0.0.1:43124",
      socketUrl: "ws://127.0.0.1:43124/ws",
      target: BearerConnectionTarget.make({
        environmentId: ENV_B,
        label: "Remote Server",
        connectionId: "conn-b",
      }),
    };

    const nullAuthError = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          return yield* factory
            .connect({ ...baseRemote, httpAuthorization: null })
            .pipe(Effect.flip);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer())),
    );
    expect(nullAuthError).toBeInstanceOf(ConnectionBlockedError);
    expect(nullAuthError.detail).toContain("Bearer authentication is required");

    const dpopAuthError = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          return yield* factory
            .connect({
              ...baseRemote,
              httpAuthorization: {
                _tag: "Dpop",
                accessToken: "dpop-token",
                expiresAtEpochMs: Date.now() + 60_000,
              },
            })
            .pipe(Effect.flip);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer())),
    );
    expect(dpopAuthError).toBeInstanceOf(ConnectionBlockedError);
    expect(dpopAuthError.detail).toContain("DPoP authentication is not yet supported");
    expect(MultiDaemonWebSocket.instances).toHaveLength(0);
  });

  it("routes filesystemBrowse to the session daemon RPC and rejects shellOpenInEditor on remote environments", async () => {
    vi.stubGlobal("WebSocket", MultiDaemonWebSocket);
    setKingsCodeDaemonBootstrap({
      httpUrl: "http://127.0.0.1:43123",
      wsUrl: "ws://127.0.0.1:43123/ws",
      token: "token-local",
    });

    const browseResult: FilesystemBrowseResult = {
      parentPath: "/srv",
      entries: [
        { name: "app", fullPath: "/srv/app" },
        { name: "models", fullPath: "/srv/models" },
      ],
    };

    MultiDaemonWebSocket.handlersByWsPrefix.set("ws://127.0.0.1:43124/ws", {
      environmentId: ENV_B,
      label: "Linux GPU Box",
      token: "token-remote-b",
      projects: [],
      threads: [],
      envHealth: makeEnvHealth("/bin/bash"),
      onRequest: (method) => {
        if (method === "filesystem.browse") {
          return browseResult;
        }
        return undefined;
      },
    });

    const remoteConnection: PreparedConnection = {
      environmentId: ENV_B,
      label: "Linux GPU Box",
      httpBaseUrl: "http://127.0.0.1:43124",
      socketUrl: "ws://127.0.0.1:43124/ws",
      httpAuthorization: { _tag: "Bearer", token: "token-remote-b" },
      target: BearerConnectionTarget.make({
        environmentId: ENV_B,
        label: "Linux GPU Box",
        connectionId: "conn-b",
      }),
    };

    const outcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(remoteConnection);

          const browsed = yield* session.client[WS_METHODS.filesystemBrowse]({
            partialPath: "/srv/",
            cwd: "/srv/app",
          }) as Effect.Effect<FilesystemBrowseResult, Error>;

          const openEditorError = yield* (
            session.client[WS_METHODS.shellOpenInEditor]({
              cwd: "/srv/app",
              editor: "vscode",
            }) as Effect.Effect<void, Error>
          ).pipe(Effect.flip);

          return { browsed, openEditorError };
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer())),
    );

    expect(outcome.browsed).toEqual(browseResult);
    expect(
      MultiDaemonWebSocket.instances[0]!.rpcMethods.find(
        (call) => call.method === "filesystem.browse",
      ),
    ).toEqual({
      method: "filesystem.browse",
      params: { partialPath: "/srv/", cwd: "/srv/app" },
    });
    expect(outcome.openEditorError.message).toBe(
      "Open in editor is only available for this computer.",
    );
  });
});
