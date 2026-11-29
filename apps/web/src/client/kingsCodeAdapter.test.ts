import { describe, expect, it } from "vite-plus/test";
import {
  EditorId,
  EnvironmentId,
  MessageId,
  ORCHESTRATION_V2_WS_METHODS,
  OrchestrationV2Checkpoint,
  OrchestrationV2CheckpointScope,
  OrchestrationV2ProviderThread,
  OrchestrationV2ProviderTurn,
  ProviderAuthState,
  ProviderDriverKind,
  ProviderInstallState,
  ProviderInstanceId,
  ProjectId,
  ServerProvider,
  ThreadId,
  WS_METHODS,
  type OrchestrationMessageContext,
  type OrchestrationV2Command,
} from "@t3tools/contracts";
import { projectComposerContextForProvider } from "@t3tools/shared/composerContextReferences";
import {
  PrimaryConnectionTarget,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory } from "@t3tools/client-runtime/rpc";
import { presentThreadShell } from "@t3tools/client-runtime/state/models";
import { asLaunchingThread, isThreadWorking } from "@t3tools/client-runtime/state/thread-inbox";
import * as DateTime from "effect/DateTime";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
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
import { parsePrimaryBearerTokenOption } from "../connection/platform";
import type { GlobalThreadsCallbacks, KingsCodeDaemonClient } from "./daemonClient";
import {
  agentIdForInstanceId,
  applyProviderInstanceMutationToAgents,
  buildThreadProjection,
  createKingsCodeRpcSessionLayer,
  decodeUsageSummary,
  getCachedKingsCodeEnvHealth,
  KINGSCODE_ENVIRONMENT_ID,
  kingsCodeAuthenticatedSessionState,
  mapProjectToShell,
  mapSystemToServerConfig,
  mapThreadToShell,
  providerInstancesFromAgents,
  resolveCommitMessageWriter,
  resolveTextGenerationAgent,
  subscribeKingsCodeEnvHealth,
  usageLimitsFromProbe,
} from "./kingsCodeAdapter";
import {
  registerRollbackConfirmationOverride,
  RollbackConfirmationRequiredError,
  unwrapRollbackConfirmationError,
} from "./rollbackConfirmation";

function sampleSystemInfo(): SystemInfo {
  return {
    environmentId: "kingscode-local",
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
      },
      {
        id: "claude-agent-acp",
        displayName: "Claude Code (ACP)",
        command: "claude-agent-acp",
        args: [],
        defaultModel: "claude-sonnet-4-5",
        enabled: true,
        provider: "acp",
      },
      {
        id: "codex-acp",
        displayName: "Codex (ACP)",
        command: "codex-acp",
        args: [],
        defaultModel: null,
        enabled: true,
        provider: "acp",
      },
      {
        id: "antigravity-acp",
        displayName: "Antigravity (ACP)",
        command: "agy",
        args: ["acp"],
        defaultModel: null,
        enabled: true,
        provider: "acp",
      },
    ],
    anthropicApiKeySet: true,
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
    environmentId: EnvironmentId.make(KINGSCODE_ENVIRONMENT_ID),
    label: "KingsCode Local",
    httpBaseUrl: "http://127.0.0.1:43123",
    socketUrl: "ws://127.0.0.1:43123/ws",
    httpAuthorization: null,
    target: PrimaryConnectionTarget.make({
      environmentId: EnvironmentId.make(KINGSCODE_ENVIRONMENT_ID),
      label: "KingsCode Local",
      httpBaseUrl: "http://127.0.0.1:43123",
      wsBaseUrl: "ws://127.0.0.1:43123/ws",
    }),
  };
}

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
  ).providers.find((provider) => provider.instanceId === "claudeAgent");
}

describe("resolveTextGenerationAgent", () => {
  const claudeInstanceId = ProviderInstanceId.make("claudeAgent");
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
    ).toEqual({ agentId: agentIdForInstanceId(claudeInstanceId), model: "sonnet" });
  });

  it("falls back to the provider's default model when the chosen one is not offered", () => {
    expect(
      resolveTextGenerationAgent({ instanceId: claudeInstanceId, model: "retired" }, providers),
    ).toEqual({ agentId: agentIdForInstanceId(claudeInstanceId), model: "default" });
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
    const instanceId = ProviderInstanceId.make("claudeAgent");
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
    expect(calls.map(([method]) => method)).toEqual(["thread.create", "turn.send", "thread.get"]);
    expect(calls[0]?.[1]).toMatchObject({
      id: "thread-new",
      projectId: "proj-1",
      providerAgentId: "claude-agent-acp",
      model: "opus",
      workspaceMode: "local",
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

  it("maps SystemInfo, EnvHealth, and AppSettings to ServerConfig with valid EditorId entries", () => {
    const config = mapSystemToServerConfig(
      sampleSystemInfo(),
      sampleEnvHealth(),
      sampleAppSettings(),
    );

    expect(config.environment.environmentId).toBe(KINGSCODE_ENVIRONMENT_ID);
    expect(config.environment.platform).toEqual({
      os: "darwin",
      arch: "arm64",
      machine: "desktop",
    });

    const isValidEditor = Schema.is(EditorId);
    expect(config.availableEditors.length).toBeGreaterThan(0);
    for (const editor of config.availableEditors) {
      expect(isValidEditor(editor)).toBe(true);
    }

    const opencode = config.providers.find((p) => p.instanceId === "opencode");
    expect(opencode?.status).toBe("ready");
    expect(opencode?.installed).toBe(true);
    expect(opencode?.driver).toBe("opencode");

    // The bundled Claude ACP agent fills the Claude driver's default slot.
    const claudeAcp = config.providers.find((p) => p.instanceId === "claudeAgent");
    expect(claudeAcp?.status).toBe("warning");
    expect(claudeAcp?.driver).toBe("claudeAgent");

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
      "claudeAgent",
      "codex",
      "opencode",
    ]);
    expect(agentIdForInstanceId("codex")).toBe("codex-acp");
    expect(agentIdForInstanceId("antigravity")).toBe("antigravity-acp");

    const auth = kingsCodeAuthenticatedSessionState();
    expect(auth.authenticated).toBe(true);
    expect(auth.scopes?.length).toBeGreaterThan(0);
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
      command: "claude-agent-acp",
      args: [],
      defaultModel: "claude-sonnet-4-5",
      enabled: true,
      provider: "acp",
    });
    expect(providerInstancesFromAgents(added)["claudeAgent_2" as ProviderInstanceId]?.driver).toBe(
      "claudeAgent",
    );

    const local = applyProviderInstanceMutationToAgents(agents, {
      operation: "create",
      instanceId: ProviderInstanceId.make("local_acp"),
      instance: {
        driver: ProviderDriverKind.make("acpRegistry"),
        config: { source: "local", command: "/usr/local/bin/my-agent", commandArgs: ["--acp"] },
      },
    });
    expect(local.at(-1)).toMatchObject({ command: "/usr/local/bin/my-agent", args: ["--acp"] });

    const disabled = applyProviderInstanceMutationToAgents(agents, {
      operation: "upsert",
      instanceId: ProviderInstanceId.make("claudeAgent"),
      instance: { driver: claudeDriver, enabled: false },
    });
    const claudeAgentId = agentIdForInstanceId("claudeAgent");
    expect(claudeAgentId).toBe("claude-agent-acp");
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

    const secondAntigravity = applyProviderInstanceMutationToAgents(agents, {
      operation: "create",
      instanceId: ProviderInstanceId.make("antigravity_2"),
      instance: { driver: ProviderDriverKind.make("antigravity") },
    });
    expect(secondAntigravity.at(-1)).toMatchObject({ command: "agy", args: ["acp"] });

    expect(() =>
      applyProviderInstanceMutationToAgents(agents, {
        operation: "create",
        instanceId: ProviderInstanceId.make("cursor"),
        instance: { driver: ProviderDriverKind.make("cursor") },
      }),
    ).toThrow("can't run Cursor");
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
        presentThreadShell(
          KINGSCODE_ENVIRONMENT_ID,
          mapThreadToShell({ ...newThread, ...changes }),
        ),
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
    const unsent = presentThreadShell(KINGSCODE_ENVIRONMENT_ID, mapThreadToShell(newThread));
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
    expect(messageFor("OpenCode (ACP)")).toBe(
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
      "claudeAgent",
      "codex",
      "opencode",
    ]);
  });

  it("saves UI server settings to the daemon without provider instances", async () => {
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
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(mockClient))),
    );

    expect(savedBlobs).toHaveLength(1);
    expect(savedBlobs[0]).toMatchObject({
      fastWorktreeCheckout: true,
      providerHealthRefreshInterval: 120_000,
    });
    expect(savedBlobs[0]).not.toHaveProperty("providerInstances");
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
      (provider) => provider.instanceId === ProviderInstanceId.make("claudeAgent"),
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
      configuredAgents: [
        {
          id: "claude-code",
          displayName: "Claude Code",
          command: "claude",
          args: [],
          defaultModel: "claude-sonnet-4-5",
          enabled: true,
          provider: "claude_code",
        },
        ...baseHealth.configuredAgents,
      ],
    };

    const config = mapSystemToServerConfig(sampleSystemInfo(), nativeHealth, {
      defaultAgentId: "claude-code",
      worktreesDir: null,
      acpAgents: nativeHealth.configuredAgents,
    });
    const nativeProvider = config.providers.find((p) => p.instanceId === "claude-code");
    const acpProvider = config.providers.find((p) => p.instanceId === "claudeAgent");
    expect(nativeProvider).toMatchObject({
      instanceId: "claude-code",
      driver: "claudeAgent",
      displayName: "Claude Code",
      installed: true,
      status: "warning",
      message: "Claude Code CLI 1.0.0 is below minimum 2.0.0",
    });
    expect(acpProvider?.instanceId).toBe("claudeAgent");

    const updatedAgents = applyProviderInstanceMutationToAgents(nativeHealth.configuredAgents, {
      operation: "upsert",
      instanceId: ProviderInstanceId.make("claude-code"),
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
          ],
          sources: [],
          pricing: { status: "fresh", source: "litellm", fetchedAt: null, knownModels: 1 },
          scanDurationMs: 3,
          modelFilter: null,
        },
        input,
      ),
    );
    const [bucket] = summary.buckets;
    expect(bucket?.sourcePath).toBe("/home/me/.claude/projects");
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
});
