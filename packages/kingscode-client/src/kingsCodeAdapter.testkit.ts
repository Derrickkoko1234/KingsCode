import type { AppSettings, EnvHealth, SystemInfo, Thread, Turn } from "@kingscode/protocol";
import {
  BearerConnectionTarget,
  PrimaryConnectionTarget,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory, type WsRpcProtocolClient } from "@t3tools/client-runtime/rpc";
import { EnvironmentId, ThreadId } from "@t3tools/contracts";
import * as Effect from "effect/Effect";

import type { KingsCodeDaemonClient } from "./daemonClient.ts";
import type { createKingsCodeRpcSessionLayer } from "./kingsCodeAdapter.ts";
import type { KingsCodePlatformHooks } from "./kingsCodePlatformHooks.ts";

export const testKingsCodePlatform: KingsCodePlatformHooks = {
  getDaemonClient: () => {
    throw new Error("This test must supply a daemon client override");
  },
  subscribeLifecycle: () => () => undefined,
  createSubscriptionId: () => crypto.randomUUID(),
};

export const TEST_ENVIRONMENT_ID = EnvironmentId.make("11111111-1111-4111-8111-111111111111");

export function sampleSystemInfo(): SystemInfo {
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

export function sampleEnvHealth(): EnvHealth {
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

export function sampleAppSettings(): AppSettings {
  return {
    defaultAgentId: "opencode",
    worktreesDir: null,
    acpAgents: sampleEnvHealth().configuredAgents,
    outboundNotifications: {
      gatewayUrl: "",
      webhookUrl: "",
      approvalRequested: true,
      userInputRequested: true,
      secretRequested: true,
      turnCompleted: true,
      turnFailed: true,
      botNotification: true,
    },
  };
}

export function preparedKingsCodeConnection(): PreparedConnection {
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

const previewThreadId = ThreadId.make("preview-thread");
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

export const previewFixture = { threadId: previewThreadId, remoteUrl, remote, remoteConnection };

export function createPreviewRunner(
  createSessionLayer: (
    client: KingsCodeDaemonClient,
  ) => ReturnType<typeof createKingsCodeRpcSessionLayer>,
) {
  return function runPreview<A, E>(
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
        if (method.startsWith("preview.") || method === "thread.delete") {
          return onPreviewRpc(method, params);
        }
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
      ).pipe(Effect.provide(createSessionLayer(mockClient))),
    );
  };
}

export const RESET_AT_MS = 1_800_000_000_000;
export const RESET_AT = new Date(RESET_AT_MS).toISOString();

export function limitedThread(overrides: Partial<Thread> = {}): Thread {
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
    sideChat: false,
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

export function baseRetryThread(overrides: Partial<Thread> = {}): Thread {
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
    sideChat: false,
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

export function baseRunningTurn(overrides: Partial<Turn> = {}): Turn {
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
    checkpointStatus: null,
    checkpointWarning: null,
    checkpointFiles: [],
    ...overrides,
  };
}
