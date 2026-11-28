/**
 * Protocol adapter translating between the KingsCode Rust daemon's domain/RPC
 * types (`@kingscode/protocol`) and `@t3tools/client-runtime`'s Effect RPC
 * session interface (`RpcSessionFactory` / `@t3tools/contracts`).
 */
import type {
  AcpAgentConfig,
  AgentConfigOption,
  AgentConfigValue,
  AgentInstall,
  AgentInstallResult,
  AgentLogin,
  AgentLoginResult,
  AgentProbe,
  AgentProbeResult,
  AppSettings,
  ApprovalDecision as DaemonApprovalDecision,
  DurableEvent,
  EnvHealth,
  EphemeralDelta,
  InFlightSnapshot,
  Project as DaemonProject,
  ProjectAddResult,
  ProjectUpdateResult,
  SystemInfo,
  SystemSettingsGetResult,
  SystemSettingsSetResult,
  SystemUiSettingsGetResult,
  SystemUiSettingsSetResult,
  Thread as DaemonThread,
  ThreadCreateResult,
  ThreadEventRecord,
  ThreadGetResult,
  ThreadSubscribeResult,
  ThreadsSubscribeResult,
  Turn as DaemonTurn,
} from "@kingscode/protocol";
import {
  AuthStandardClientScopes,
  DEFAULT_SERVER_SETTINGS,
  defaultInstanceIdForDriver,
  EnvironmentId,
  MessageId,
  NodeId,
  ORCHESTRATION_PROTOCOL_VERSION,
  ORCHESTRATION_V2_WS_METHODS,
  PlanId,
  PROVIDER_DISPLAY_NAMES,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderSessionId,
  ProviderSetupError,
  ProviderThreadId,
  ProviderTurnId,
  RuntimeRequestId,
  resolveProviderInstanceEnabled,
  RunAttemptId,
  RunId,
  ServerSettings,
  ThreadId,
  TurnItemId,
  WS_METHODS,
  type AuthSessionState,
  type EditorId,
  type ExecutionEnvironmentDescriptor,
  type FilesystemBrowseResult,
  type IsoDateTime,
  type ModelSelection,
  type OrchestrationProjectShell,
  type OrchestrationV2AppThread,
  type OrchestrationV2Command,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2PlanArtifact,
  type OrchestrationV2PlanStep,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2Run,
  type OrchestrationV2RuntimeRequest,
  type OrchestrationV2ShellSnapshot,
  type OrchestrationV2ShellStreamItem,
  type OrchestrationV2ShellThreadStatus,
  type OrchestrationV2ThreadLaunchInput,
  type OrchestrationV2ThreadLaunchResult,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ThreadShell,
  type OrchestrationV2ThreadStreamItem,
  type OrchestrationV2TurnItem,
  type OrchestrationV2TurnItemStatus,
  type Project as ContractProject,
  type ProjectListEntriesResult,
  type ProjectMutation,
  type ProviderApprovalDecision,
  type ProviderAuthCancelInput,
  type ProviderAuthMethod,
  type ProviderAuthRespondInput,
  type ProviderAuthStartInput,
  type ProviderAuthState,
  type ProviderInstallCancelInput,
  type ProviderInstallState,
  type ProviderInstanceConfig,
  type ProviderInstanceMutation,
  type ProviderOptionDescriptor,
  type ProviderOptionSelection,
  type ProviderSetupInput,
  type ServerAuthDescriptor,
  type ServerConfig,
  type ServerConfigStreamEvent,
  type ServerLifecycleStreamEvent,
  type ServerProvider,
  type ServerProviderAuth,
  type ServerProviderModel,
  type VcsListRefsResult,
} from "@t3tools/contracts";
import {
  ConnectionTransientError,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory, type RpcSession, type WsRpcProtocolClient } from "@t3tools/client-runtime/rpc";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { invoke } from "@tauri-apps/api/core";

import { notifyIfUnfocused } from "../bridge/installTauriDesktopBridge";
import { getKingsCodeDaemonClient, type KingsCodeDaemonClient } from "./daemonClient";
import { answerUnsupportedRpc } from "./kingsCodeUnsupported";
import { truncateToolOutput } from "./toolOutputTruncate";

/** Stable local environment identifier reported by the embedded KingsCode daemon. */
export const KINGSCODE_ENVIRONMENT_ID = EnvironmentId.make("kingscode-local");

const KINGSCODE_AUTH_DESCRIPTOR: ServerAuthDescriptor = {
  policy: "desktop-managed-local",
  bootstrapMethods: ["desktop-bootstrap"],
  sessionMethods: ["bearer-access-token"],
  sessionCookieName: "kingscode_session",
};

const VALID_AVAILABLE_EDITORS: ReadonlyArray<EditorId> = [
  "vscode",
  "cursor",
  "zed",
  "file-manager",
];

function utcFromMs(ms: number): DateTime.Utc {
  return DateTime.makeUnsafe(Number.isFinite(ms) ? ms : Date.now());
}

function isoFromMs(ms: number): IsoDateTime {
  return new Date(Number.isFinite(ms) ? ms : Date.now()).toISOString() as IsoDateTime;
}

function mapPlatformOs(
  os: string,
): ExecutionEnvironmentDescriptor["platform"]["os"] {
  switch (os.toLowerCase()) {
    case "macos":
    case "darwin":
      return "darwin";
    case "windows":
    case "win32":
      return "windows";
    case "linux":
      return "linux";
    default:
      return "unknown";
  }
}

function mapPlatformArch(
  arch: string,
): ExecutionEnvironmentDescriptor["platform"]["arch"] {
  switch (arch.toLowerCase()) {
    case "aarch64":
    case "arm64":
      return "arm64";
    case "x86_64":
    case "x64":
    case "amd64":
      return "x64";
    default:
      return "other";
  }
}

function mapShellThreadStatus(status: DaemonThread["status"]): OrchestrationV2ShellThreadStatus {
  switch (status) {
    case "running":
    case "setup_running":
      return "running";
    case "waiting_approval":
      return "waiting";
    case "error":
    case "setup_failed":
    case "worktree_missing":
      return "failed";
    case "idle":
      return "idle";
  }
}

function mapTurnStatusToRunStatus(status: DaemonTurn["status"]): OrchestrationV2Run["status"] {
  switch (status) {
    case "running":
      return "running";
    case "completed":
      return "completed";
    case "interrupted":
      return "interrupted";
    case "failed":
      return "failed";
    case "superseded":
      return "cancelled";
  }
}

function mapApprovalDecisionToDaemon(
  decision: ProviderApprovalDecision | undefined,
): DaemonApprovalDecision {
  switch (decision) {
    case "accept":
      return "allow_once";
    case "acceptForSession":
    case "acceptAlways":
      return "allow_project";
    case "decline":
    case "cancel":
    default:
      return "deny";
  }
}

function mapPlanStepStatus(status: string): OrchestrationV2PlanStep["status"] {
  const normalized = status.toLowerCase();
  if (normalized === "completed" || normalized === "done") {
    return "completed";
  }
  if (normalized === "in_progress" || normalized === "running" || normalized === "active") {
    return "running";
  }
  return "pending";
}

function mapToolStatus(status: string, fallback: OrchestrationV2TurnItemStatus): OrchestrationV2TurnItemStatus {
  const normalized = status.toLowerCase();
  if (normalized === "completed" || normalized === "done" || normalized === "success") {
    return "completed";
  }
  if (normalized === "failed" || normalized === "error") {
    return "failed";
  }
  if (normalized === "cancelled" || normalized === "canceled") {
    return "cancelled";
  }
  if (normalized === "interrupted") {
    return "interrupted";
  }
  if (normalized === "running" || normalized === "in_progress" || normalized === "pending") {
    return "running";
  }
  return fallback;
}

function formatRawInputSummary(title: string, rawInput: unknown): string {
  if (typeof rawInput === "string" && rawInput.trim().length > 0) {
    return rawInput;
  }
  if (rawInput !== null && typeof rawInput === "object") {
    const obj = rawInput as Record<string, unknown>;
    if (typeof obj.command === "string" && obj.command.trim().length > 0) {
      return obj.command;
    }
    try {
      const json = JSON.stringify(rawInput);
      if (json && json !== "{}" && json !== "null") {
        return `${title} ${json}`;
      }
    } catch {
      // Fall back to title only when rawInput is non-serializable.
    }
  }
  return title || "tool_call";
}

function extractRawOutputText(output: string | null, rawOutput: unknown): string {
  if (output !== null && output.length > 0) {
    return output;
  }
  if (typeof rawOutput === "string") {
    return rawOutput;
  }
  if (rawOutput !== null && rawOutput !== undefined) {
    try {
      return JSON.stringify(rawOutput, null, 2);
    } catch {
      return String(rawOutput);
    }
  }
  return "";
}

function isTauriEnvironment(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/**
 * Returns a synthesized `AuthSessionState` granting standard client scopes for the
 * local Tauri-authenticated daemon connection.
 */
export function kingsCodeAuthenticatedSessionState(): AuthSessionState {
  const scopes = [...AuthStandardClientScopes];
  return {
    authenticated: true,
    auth: KINGSCODE_AUTH_DESCRIPTOR,
    scopes,
    permissions: scopes,
    sessionMethod: "bearer-access-token",
  };
}

/**
 * Provider drivers the daemon runs through a bundled ACP agent. The daemon keeps its own agent
 * ids, so each driver's default provider instance (`claudeAgent`, `opencode`, `codex`,
 * `antigravity`) maps to one. Keep in sync with `AppSettings::default` in crates/protocol.
 */
const DRIVER_ACP_AGENTS: ReadonlyArray<{
  readonly driver: ProviderDriverKind;
  readonly defaults: AcpAgentConfig;
}> = [
  {
    driver: ProviderDriverKind.make("claudeAgent"),
    defaults: {
      id: "claude-agent-acp",
      displayName: "Claude Code (ACP)",
      command: "claude-agent-acp",
      args: [],
      defaultModel: "claude-sonnet-4-5",
      enabled: true,
    },
  },
  {
    driver: ProviderDriverKind.make("opencode"),
    defaults: {
      id: "opencode",
      displayName: "OpenCode (ACP)",
      command: "opencode",
      args: ["acp"],
      defaultModel: "opencode-acp",
      enabled: true,
    },
  },
  {
    driver: ProviderDriverKind.make("codex"),
    defaults: {
      id: "codex-acp",
      displayName: "Codex (ACP)",
      command: "codex-acp",
      args: [],
      defaultModel: null,
      enabled: true,
    },
  },
  {
    driver: ProviderDriverKind.make("antigravity"),
    defaults: {
      id: "antigravity-acp",
      displayName: "Antigravity (ACP)",
      command: "agy",
      args: ["acp"],
      defaultModel: null,
      enabled: true,
    },
  },
];

const ACP_REGISTRY_DRIVER = ProviderDriverKind.make("acpRegistry");

/** The provider instance id the UI uses for a daemon ACP agent id. */
export function instanceIdForAgentId(agentId: string): ProviderInstanceId {
  const bundled = DRIVER_ACP_AGENTS.find((entry) => entry.defaults.id === agentId);
  return bundled ? defaultInstanceIdForDriver(bundled.driver) : ProviderInstanceId.make(agentId);
}

/** The daemon ACP agent id that runs a UI provider instance. */
export function agentIdForInstanceId(instanceId: string): string {
  const bundled = DRIVER_ACP_AGENTS.find(
    (entry) => defaultInstanceIdForDriver(entry.driver) === instanceId,
  );
  return bundled ? bundled.defaults.id : instanceId;
}

function commandBaseName(command: string): string {
  const segments = command.trim().split(/[\\/]/);
  return segments[segments.length - 1] ?? "";
}

/** Infers the provider driver from the command an ACP agent launches. */
function driverForAgent(agent: AcpAgentConfig): ProviderDriverKind {
  const baseName = commandBaseName(agent.command);
  const bundled = DRIVER_ACP_AGENTS.find(
    (entry) => commandBaseName(entry.defaults.command) === baseName,
  );
  return bundled ? bundled.driver : ACP_REGISTRY_DRIVER;
}

/**
 * Encodes the UI-owned server settings into the JSON blob the daemon stores. Durations become
 * milliseconds, which is why the schema encoder is needed. Provider instances are left out
 * because the daemon's ACP agent list owns them. Throws if a value fails the schema.
 */
function encodeUiServerSettings(settings: ServerSettings) {
  const { providerInstances: _providerInstances, ...uiSettings } =
    Schema.encodeSync(ServerSettings)(settings);
  return uiSettings;
}

/**
 * Decodes the stored UI settings blob, filling missing fields with defaults. A blob that no
 * longer decodes is logged and replaced by defaults so the server still connects.
 */
function decodeStoredUiServerSettings(stored: unknown): Effect.Effect<ServerSettings> {
  // Null until the first save, so there is nothing to decode and nothing to log.
  if (stored === null || stored === undefined) return Effect.succeed(DEFAULT_SERVER_SETTINGS);
  // A stale providerInstances entry in the blob is dropped so it cannot fail the whole decode.
  const storedRecord = stored as Record<string, unknown>;
  const { providerInstances: _providerInstances, ...uiSettings } = storedRecord;
  return Schema.decodeUnknownEffect(ServerSettings)(uiSettings).pipe(
    Effect.catch((cause) =>
      Effect.logWarning(
        `Ignoring stored UI server settings that no longer decode: ${String(cause)}`,
      ).pipe(Effect.as(DEFAULT_SERVER_SETTINGS)),
    ),
  );
}

/** Projects the daemon's ACP agents into the `providerInstances` settings map the UI edits. */
export function providerInstancesFromAgents(
  agents: ReadonlyArray<AcpAgentConfig>,
): ServerSettings["providerInstances"] {
  const instances: Record<string, ProviderInstanceConfig> = {};
  for (const agent of agents) {
    const driver = driverForAgent(agent);
    instances[instanceIdForAgentId(agent.id)] = {
      driver,
      ...(agent.displayName.trim() ? { displayName: agent.displayName.trim() } : {}),
      enabled: agent.enabled,
      ...(driver === ACP_REGISTRY_DRIVER
        ? { config: { source: "local", command: agent.command, commandArgs: agent.args } }
        : {}),
    };
  }
  return instances as ServerSettings["providerInstances"];
}

function readLocalAcpCommand(
  config: unknown,
): { readonly command: string; readonly args: Array<string> } | null {
  if (config === null || typeof config !== "object") return null;
  const { source, command, commandArgs } = config as {
    readonly source?: unknown;
    readonly command?: unknown;
    readonly commandArgs?: unknown;
  };
  if (source !== "local" || typeof command !== "string" || command.trim() === "") return null;
  const args = Array.isArray(commandArgs)
    ? commandArgs.filter((arg): arg is string => typeof arg === "string")
    : [];
  return { command: command.trim(), args };
}

/**
 * Applies a settings-panel provider instance change to the daemon's ACP agent list.
 * Removing a bundled driver's default instance resets it to its defaults instead.
 *
 * @throws Error when the driver cannot run on the daemon, or `create` reuses an existing id.
 */
export function applyProviderInstanceMutationToAgents(
  agents: ReadonlyArray<AcpAgentConfig>,
  mutation: ProviderInstanceMutation,
): Array<AcpAgentConfig> {
  const agentId = agentIdForInstanceId(mutation.instanceId);
  const existing = agents.find((agent) => agent.id === agentId);
  const bundledDefault = DRIVER_ACP_AGENTS.find((entry) => entry.defaults.id === agentId)?.defaults;

  if (mutation.operation === "remove") {
    if (bundledDefault) {
      return agents.map((agent) => (agent.id === agentId ? { ...bundledDefault } : agent));
    }
    return agents.filter((agent) => agent.id !== agentId);
  }

  if (mutation.operation === "create" && existing) {
    throw new Error(`A provider named '${mutation.instanceId}' already exists.`);
  }

  const { instance } = mutation;
  const bundledDriver = DRIVER_ACP_AGENTS.find((entry) => entry.driver === instance.driver);
  const localCommand =
    instance.driver === ACP_REGISTRY_DRIVER ? readLocalAcpCommand(instance.config) : null;
  if (!bundledDriver && !localCommand) {
    const driverName = PROVIDER_DISPLAY_NAMES[instance.driver] ?? instance.driver;
    throw new Error(
      `KingsCode can't run ${driverName} yet. It supports Claude Code, Codex, Antigravity, OpenCode, and local ACP commands.`,
    );
  }

  // Keep the stored launch command unless this instance changes driver or gives a local command.
  const keepsExistingLaunch =
    existing !== undefined && !localCommand && driverForAgent(existing) === instance.driver;
  const launch = localCommand ??
    (keepsExistingLaunch
      ? { command: existing.command, args: existing.args }
      : { command: bundledDriver!.defaults.command, args: bundledDriver!.defaults.args });
  const next: AcpAgentConfig = {
    id: agentId,
    displayName:
      instance.displayName ??
      existing?.displayName ??
      bundledDriver?.defaults.displayName ??
      mutation.instanceId,
    command: launch.command,
    args: [...launch.args],
    defaultModel: existing?.defaultModel ?? bundledDriver?.defaults.defaultModel ?? null,
    enabled: resolveProviderInstanceEnabled(instance),
  };
  return existing
    ? agents.map((agent) => (agent.id === agentId ? next : agent))
    : [...agents, next];
}

/** The ACP agents the UI shows: the saved list, or the daemon's defaults before any is saved. */
function selectConfiguredAgents(
  appSettings: AppSettings,
  envHealth: EnvHealth,
): ReadonlyArray<AcpAgentConfig> {
  return appSettings.acpAgents.length > 0 ? appSettings.acpAgents : envHealth.configuredAgents;
}

/**
 * An agent's select options with blank and repeated entries removed. Agent-supplied text is
 * unchecked, and one blank string would make the whole server config fail to decode.
 */
function usableChoices(option: AgentConfigOption): AgentConfigOption["choices"] {
  const seenValues = new Set<string>();
  return option.choices.flatMap((choice) => {
    const value = choice.value.trim();
    if (!value || seenValues.has(value)) return [];
    seenValues.add(value);
    return [{ value, name: choice.name.trim() || value, description: choice.description }];
  });
}

/** Maps every non-model config option (effort, mode, speed, ...) to a model picker control. */
function optionDescriptorsFromProbe(probe: AgentProbe): Array<ProviderOptionDescriptor> {
  return probe.configOptions.flatMap((option): Array<ProviderOptionDescriptor> => {
    const id = option.id.trim();
    const choices = usableChoices(option);
    if (option.category === "model" || !id || choices.length === 0) return [];
    const description = option.description?.trim();
    const currentValue = option.currentValue?.trim();
    return [
      {
        id,
        label: option.name.trim() || id,
        ...(description ? { description } : {}),
        type: "select",
        options: choices.map((choice) => {
          const choiceDescription = choice.description?.trim();
          return {
            id: choice.value,
            label: choice.name,
            ...(choiceDescription ? { description: choiceDescription } : {}),
            isDefault: choice.value === currentValue,
          };
        }),
        ...(currentValue ? { currentValue } : {}),
        ...(option.category === "thought_level" ? { role: "reasoning" as const } : {}),
        ...(option.category === "mode" ? { role: "mode" as const } : {}),
      },
    ];
  });
}

/**
 * The picker's models for an agent. Until a probe reports a model option, the agent's default
 * model stands in so threads can still be started.
 */
function modelsForAgent(
  agent: AcpAgentConfig,
  probe: AgentProbe | undefined,
): Array<ServerProviderModel> {
  const optionDescriptors = probe ? optionDescriptorsFromProbe(probe) : [];
  const capabilities = optionDescriptors.length > 0 ? { optionDescriptors } : null;
  const modelOption = probe?.configOptions.find((option) => option.category === "model");
  const models = (modelOption ? usableChoices(modelOption) : []).map((choice) => ({
    slug: choice.value,
    name: choice.name,
    isCustom: false,
    isDefault: choice.value === modelOption?.currentValue?.trim(),
    capabilities,
  }));
  if (models.length > 0) return models;
  const fallbackSlug = agent.defaultModel?.trim() || agent.id;
  return [
    { slug: fallbackSlug, name: fallbackSlug, isCustom: false, isDefault: true, capabilities },
  ];
}

function providerAuthFromProbe(probe: AgentProbe | undefined): ServerProviderAuth {
  if (!probe) return { status: "unknown" };
  const label = probe.account?.label.trim();
  const email = probe.account?.email?.trim();
  return {
    status: probe.authState,
    canLogout: probe.canLogout,
    ...(probe.authState === "authenticated" && label ? { label } : {}),
    ...(probe.authState === "authenticated" && email ? { email } : {}),
  };
}

/**
 * Shown in place of the generic "not found on PATH" reason when a bundled agent's CLI is
 * missing, keyed by launch command. Other agents keep the generic reason, since their install
 * path is unknown.
 */
const MISSING_AGENT_INSTALL_GUIDANCE: Record<string, string> = {
  "claude-agent-acp": "Claude Code isn't installed yet. Install it from Settings → Providers.",
  opencode: "OpenCode isn't installed yet. Install it from Settings → Providers.",
  "codex-acp": "Codex isn't installed yet. Install it from Settings → Providers.",
  agy: "Antigravity isn't installed yet. Install it from Settings → Providers.",
};

const MANAGED_INSTALL_COMMANDS = new Set(["claude-agent-acp", "codex-acp", "opencode", "agy"]);

function isSupportedInstallPlatform(info: SystemInfo): boolean {
  const os = mapPlatformOs(info.os);
  const arch = mapPlatformArch(info.arch);
  return (os === "darwin" || os === "linux") && (arch === "arm64" || arch === "x64");
}

/**
 * Converts daemon `SystemInfo`, `EnvHealth`, and `AppSettings` into a T3 `ServerConfig`
 * populated with configured ACP/Claude providers and valid `@t3tools/contracts` editor IDs.
 * `probesByAgentId` supplies each agent's models and sign-in state; an agent without a probe
 * reports unknown sign-in.
 */
export function mapSystemToServerConfig(
  info: SystemInfo,
  envHealth: EnvHealth,
  appSettings: AppSettings,
  serverSettings: ServerSettings = DEFAULT_SERVER_SETTINGS,
  probesByAgentId: ReadonlyMap<string, AgentProbe> = new Map(),
  installsByAgentId: ReadonlyMap<string, AgentInstall> = new Map(),
): ServerConfig {
  const environmentId = EnvironmentId.make(info.environmentId || KINGSCODE_ENVIRONMENT_ID);
  const dataDir = info.dataDir.trim() || "/";
  const checkedAt = isoFromMs(envHealth.refreshedAtMs ?? Date.now());
  const configuredAgents = selectConfiguredAgents(appSettings, envHealth);

  const providers: ServerProvider[] = configuredAgents.map((agent) => {
    const toolStatus = envHealth.acpAgents.find(
      (candidate) =>
        candidate.command === agent.command ||
        candidate.name === agent.displayName ||
        candidate.name === agent.id,
    );
    const driver = driverForAgent(agent);
    const probe = probesByAgentId.get(agent.id);
    const install = installsByAgentId.get(agent.id);
    const canInstall =
      install?.canInstall ??
      (MANAGED_INSTALL_COMMANDS.has(agent.command.trim()) && isSupportedInstallPlatform(info));
    const found = toolStatus?.found ?? false;
    const version = probe?.agentVersion?.trim() || toolStatus?.version?.trim() || null;
    // Surfaced only when `found` is false (see the `installed` branch below).
    const unavailableReason =
      MISSING_AGENT_INSTALL_GUIDANCE[agent.command] ??
      toolStatus?.error ??
      `${agent.command} not found on PATH`;
    const probeError = probe?.error?.trim();

    return {
      instanceId: instanceIdForAgentId(agent.id),
      driver,
      displayName: agent.displayName,
      enabled: agent.enabled,
      installed: found,
      version,
      status: found && !probeError ? "ready" : "warning",
      availability: found ? "available" : "unavailable",
      ...(found
        ? probeError
          ? { message: probeError }
          : {}
        : { unavailableReason, message: unavailableReason }),
      auth: providerAuthFromProbe(probe),
      // Omitted for unprobed custom commands so the UI does not report that no sign-in exists.
      ...(probe
        ? { setup: { canAuthenticate: probe.authMethods.length > 0, canInstall } }
        : canInstall
          ? { setup: { canAuthenticate: true, canInstall: true } }
          : {}),
      checkedAt,
      models: modelsForAgent(agent, probe),
      slashCommands: [],
      skills: [],
    };
  });

  const descriptor: ExecutionEnvironmentDescriptor = {
    environmentId,
    label: "KingsCode Local",
    platform: {
      os: mapPlatformOs(info.os),
      arch: mapPlatformArch(info.arch),
      machine: "desktop",
    },
    serverVersion: info.version || "0.1.0",
    orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
    capabilities: {
      repositoryIdentity: false,
      connectionProbe: true,
      threadStop: true,
    },
  };

  return {
    environment: descriptor,
    auth: KINGSCODE_AUTH_DESCRIPTOR,
    cwd: dataDir,
    keybindingsConfigPath: `${dataDir}/keybindings.json`,
    keybindings: [],
    issues: [],
    providers,
    availableEditors: [...VALID_AVAILABLE_EDITORS],
    observability: {
      logsDirectoryPath: `${dataDir}/logs`,
      localTracingEnabled: false,
      otlpTracesEnabled: false,
      otlpMetricsEnabled: false,
      otlpLogsEnabled: false,
    },
    settings: {
      ...serverSettings,
      providerInstances: providerInstancesFromAgents(configuredAgents),
    },
  };
}

/** Converts a KingsCode `Project` record into an `OrchestrationProjectShell`. */
export function mapProjectToShell(project: DaemonProject): OrchestrationProjectShell {
  const setupCommand = project.setupScript?.trim();
  return {
    id: ProjectId.make(project.id),
    title: project.name.trim() || project.rootPath,
    workspaceRoot: project.rootPath,
    defaultModelSelection: null,
    scripts: setupCommand
      ? [
          {
            id: "setup",
            name: "Setup",
            command: setupCommand,
            icon: "configure",
            runOnWorktreeCreate: true,
          },
        ]
      : [],
    createdAt: isoFromMs(project.createdAtMs),
    updatedAt: isoFromMs(project.updatedAtMs),
  };
}

function mapProjectToContract(project: DaemonProject): ContractProject {
  return {
    ...mapProjectToShell(project),
    deletedAt: null,
  };
}

/**
 * The shell status of a thread: its latest turn's, as the daemon records it. The thread's own
 * status only adds what a turn can't say: a pending approval, a failure, or no turn yet.
 */
function resolveThreadShellStatus(thread: DaemonThread): OrchestrationV2ShellThreadStatus {
  const threadStatus = mapShellThreadStatus(thread.status);
  if (thread.latestTurnStatus === null) return threadStatus;
  if (thread.latestTurnStatus === "running") {
    return thread.status === "waiting_approval" ? "waiting" : "running";
  }
  // A finished turn reads as its own run status, never "idle": the sidebar shows an idle
  // runtime as waiting on background work.
  return threadStatus === "failed" ? "failed" : mapTurnStatusToRunStatus(thread.latestTurnStatus);
}

/** Converts a KingsCode `Thread` record into an `OrchestrationV2ThreadShell`. */
export function mapThreadToShell(
  thread: DaemonThread,
  pendingApprovalsCount: number = 0,
): OrchestrationV2ThreadShell {
  const threadId = ThreadId.make(thread.id);
  const instanceId = instanceIdForAgentId(thread.providerAgentId || "opencode");
  const modelSelection: ModelSelection = {
    instanceId,
    model: thread.model?.trim() || thread.providerAgentId || "default",
  };
  const createdAt = utcFromMs(thread.createdAtMs);
  const updatedAt = utcFromMs(thread.updatedAtMs);
  const shellStatus = resolveThreadShellStatus(thread);
  // Run ids are daemon turn ids, matching the runs in `buildThreadProjection`.
  const latestRunId = thread.latestTurnId === null ? null : RunId.make(thread.latestTurnId);
  const isTurnRunning = thread.latestTurnStatus === "running";
  const latestTurnStartedAt =
    thread.latestTurnStartedAtMs === null ? null : utcFromMs(thread.latestTurnStartedAtMs);

  const pendingRequest: OrchestrationV2ThreadShell["pendingRuntimeRequest"] =
    pendingApprovalsCount > 0 || thread.status === "waiting_approval"
      ? {
          id: RuntimeRequestId.make(`pending-${thread.id}`),
          kind: "permission",
          createdAt: updatedAt,
          blocking: true,
        }
      : null;

  return {
    createdBy: "user",
    creationSource: "user_ui",
    id: threadId,
    projectId: ProjectId.make(thread.projectId),
    title: thread.title.trim() || "New Thread",
    providerInstanceId: instanceId,
    modelSelection,
    runtimeMode: "approval-required",
    interactionMode: "default",
    branch: thread.branch?.trim() ? thread.branch : null,
    worktreePath: thread.worktreePath?.trim() ? thread.worktreePath : null,
    lineage: {
      parentThreadId: null,
      relationshipToParent: null,
      rootThreadId: threadId,
    },
    forkedFrom: null,
    activeProviderThreadId: thread.providerSessionId
      ? ProviderThreadId.make(thread.providerSessionId)
      : null,
    latestRunId,
    latestRunRequestedAt: latestTurnStartedAt,
    latestRunStartedAt: latestTurnStartedAt,
    latestRunCompletedAt:
      thread.latestTurnFinishedAtMs === null ? null : utcFromMs(thread.latestTurnFinishedAtMs),
    activeRunId: isTurnRunning ? latestRunId : null,
    activityRunStatus: !isTurnRunning
      ? null
      : thread.status === "waiting_approval"
        ? "waiting"
        : "running",
    status: shellStatus,
    pendingRuntimeRequest: pendingRequest,
    latestVisibleMessage: null,
    // Every turn starts with the user's message.
    latestUserMessageAt: latestTurnStartedAt,
    hasActionableProposedPlan: false,
    itemCount: 0,
    visibleItemCount: 0,
    createdAt,
    updatedAt,
    archivedAt: thread.archived ? updatedAt : null,
    settledOverride: null,
    settledAt: null,
    deletedAt: null,
  };
}

export interface BuildThreadProjectionInput {
  readonly thread: DaemonThread;
  readonly turns: ReadonlyArray<DaemonTurn>;
  readonly events: ReadonlyArray<ThreadEventRecord>;
  readonly inFlight?: InFlightSnapshot;
  readonly liveDeltas?: ReadonlyArray<EphemeralDelta>;
}

interface ToolAccumulator {
  readonly callId: string;
  readonly turnId: string;
  readonly runId: RunId | null;
  readonly nodeId: NodeId;
  title: string;
  input: string;
  rawOutput: string;
  status: OrchestrationV2TurnItemStatus;
  outputIndicatesFailure: boolean;
  startedAt: DateTime.Utc;
  completedAt: DateTime.Utc | null;
  updatedAt: DateTime.Utc;
}

/**
 * Projects a KingsCode thread's turns, durable `ThreadEventRecord` timeline,
 * mid-turn `InFlightSnapshot`, and coalesced `EphemeralDelta` frames into a
 * complete `OrchestrationV2ThreadProjection`, enforcing `truncateToolOutput`
 * on all tool outputs.
 */
export function buildThreadProjection(
  input: BuildThreadProjectionInput,
): OrchestrationV2ThreadProjection {
  const { thread, turns, events, inFlight, liveDeltas = [] } = input;
  const threadId = ThreadId.make(thread.id);
  const instanceId = instanceIdForAgentId(thread.providerAgentId || "opencode");
  const modelSelection: ModelSelection = {
    instanceId,
    model: thread.model?.trim() || thread.providerAgentId || "default",
  };
  const createdAt = utcFromMs(thread.createdAtMs);
  const updatedAt = utcFromMs(thread.updatedAtMs);

  const appThread: OrchestrationV2AppThread = {
    createdBy: "user",
    creationSource: "user_ui",
    id: threadId,
    projectId: ProjectId.make(thread.projectId),
    title: thread.title.trim() || "New Thread",
    providerInstanceId: instanceId,
    modelSelection,
    runtimeMode: "approval-required",
    interactionMode: "default",
    branch: thread.branch?.trim() ? thread.branch : null,
    worktreePath: thread.worktreePath?.trim() ? thread.worktreePath : null,
    activeProviderThreadId: thread.providerSessionId
      ? ProviderThreadId.make(thread.providerSessionId)
      : null,
    lineage: {
      parentThreadId: null,
      relationshipToParent: null,
      rootThreadId: threadId,
    },
    forkedFrom: null,
    createdAt,
    updatedAt,
    archivedAt: thread.archived ? updatedAt : null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
  };

  const sortedEvents = [...events].sort((left, right) => left.seq - right.seq);
  const userMessageByTurn = new Map<string, MessageId>();
  const completedTextKeys = new Set<string>();
  const completedThinkingKeys = new Set<string>();

  for (const record of sortedEvents) {
    const evt = record.event;
    if (evt.kind === "user_message") {
      userMessageByTurn.set(evt.turn_id, MessageId.make(evt.message_id));
    } else if (evt.kind === "message_completed") {
      completedTextKeys.add(`${evt.turn_id}:${evt.message_id}:${evt.content_index}`);
    } else if (evt.kind === "thinking_completed") {
      completedThinkingKeys.add(`${evt.turn_id}:${evt.message_id}:${evt.content_index}`);
    }
  }

  const runs: OrchestrationV2Run[] = turns.map((turn, idx) => ({
    id: RunId.make(turn.id),
    threadId,
    ordinal: Math.max(1, turn.turnIndex + 1, idx + 1),
    providerInstanceId: instanceId,
    modelSelection,
    providerThreadId: appThread.activeProviderThreadId,
    userMessageId: userMessageByTurn.get(turn.id) ?? MessageId.make(`user-${turn.id}`),
    rootNodeId: NodeId.make(`root-${turn.id}`),
    activeAttemptId: null,
    status: mapTurnStatusToRunStatus(turn.status),
    requestedAt: utcFromMs(turn.startedAtMs),
    startedAt: utcFromMs(turn.startedAtMs),
    completedAt: turn.finishedAtMs !== null ? utcFromMs(turn.finishedAtMs) : null,
    checkpointId: null,
    contextHandoffId: null,
  }));

  const turnById = new Map<string, DaemonTurn>(turns.map((t) => [t.id, t]));
  const messages: OrchestrationV2ConversationMessage[] = [];
  const rawItems: Array<OrchestrationV2TurnItem> = [];
  const plansById = new Map<string, OrchestrationV2PlanArtifact>();
  const toolAccumulators = new Map<string, ToolAccumulator>();
  const runtimeRequestsById = new Map<string, OrchestrationV2RuntimeRequest>();
  const approvalItemIndexById = new Map<string, number>();

  const toRunId = (turnId: string | null): RunId | null =>
    turnId && turnById.has(turnId) ? RunId.make(turnId) : turnId ? RunId.make(turnId) : null;

  for (const record of sortedEvents) {
    const evt: DurableEvent = record.event;
    const evtTimestamp = utcFromMs(record.createdAtMs);

    switch (evt.kind) {
      case "user_message": {
        const messageId = MessageId.make(evt.message_id);
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-user-${evt.message_id}`);
        messages.push({
          createdBy: "user",
          creationSource: "user_ui",
          id: messageId,
          threadId,
          runId,
          nodeId,
          role: "user",
          text: evt.text,
          attachments: [],
          streaming: false,
          createdAt: evtTimestamp,
          updatedAt: evtTimestamp,
        });
        rawItems.push({
          createdBy: "user",
          creationSource: "user_ui",
          id: TurnItemId.make(`item-user-${evt.message_id}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: appThread.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: rawItems.length,
          status: "completed",
          title: null,
          startedAt: evtTimestamp,
          completedAt: evtTimestamp,
          updatedAt: evtTimestamp,
          type: "user_message",
          messageId,
          inputIntent: "turn_start",
          text: evt.text,
          attachments: [],
        });
        break;
      }

      case "message_completed": {
        const messageId = MessageId.make(
          evt.content_index === 0 ? evt.message_id : `${evt.message_id}-${evt.content_index}`,
        );
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-assistant-${messageId}`);
        messages.push({
          createdBy: "agent",
          creationSource: "user_ui",
          id: messageId,
          threadId,
          runId,
          nodeId,
          role: "assistant",
          text: evt.text,
          attachments: [],
          streaming: false,
          createdAt: evtTimestamp,
          updatedAt: evtTimestamp,
        });
        rawItems.push({
          id: TurnItemId.make(`item-assistant-${messageId}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: appThread.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: rawItems.length,
          status: "completed",
          title: null,
          startedAt: evtTimestamp,
          completedAt: evtTimestamp,
          updatedAt: evtTimestamp,
          type: "assistant_message",
          messageId,
          text: evt.text,
          attachments: [],
          streaming: false,
        });
        break;
      }

      case "thinking_completed": {
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-thinking-${evt.message_id}-${evt.content_index}`);
        rawItems.push({
          id: TurnItemId.make(`item-thinking-${evt.message_id}-${evt.content_index}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: appThread.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: rawItems.length,
          status: "completed",
          title: null,
          startedAt: evtTimestamp,
          completedAt: evtTimestamp,
          updatedAt: evtTimestamp,
          type: "reasoning",
          text: evt.text,
          streaming: false,
        });
        break;
      }

      case "tool_call_started": {
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-tool-${evt.call_id}`);
        const acc: ToolAccumulator = {
          callId: evt.call_id,
          turnId: evt.turn_id,
          runId,
          nodeId,
          title: evt.title,
          input: formatRawInputSummary(evt.title, evt.raw_input),
          rawOutput: "",
          status: "running",
          outputIndicatesFailure: false,
          startedAt: evtTimestamp,
          completedAt: null,
          updatedAt: evtTimestamp,
        };
        toolAccumulators.set(evt.call_id, acc);
        rawItems.push({
          id: TurnItemId.make(`item-tool-${evt.call_id}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: appThread.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: rawItems.length,
          status: "running",
          title: evt.title,
          startedAt: evtTimestamp,
          completedAt: null,
          updatedAt: evtTimestamp,
          type: "command_execution",
          input: acc.input,
        });
        break;
      }

      case "tool_call_updated":
      case "tool_call_finished": {
        const existing = toolAccumulators.get(evt.call_id);
        const nextOutput = extractRawOutputText(evt.output, evt.raw_output);
        const defaultStatus: OrchestrationV2TurnItemStatus =
          evt.kind === "tool_call_finished" ? "completed" : "running";
        const mappedStatus = mapToolStatus(evt.status, defaultStatus);
        const failed = mappedStatus === "failed";
        const itemId = TurnItemId.make(`item-tool-${evt.call_id}`);

        if (existing) {
          if (evt.kind === "tool_call_updated" && evt.title) {
            existing.title = evt.title;
          }
          if (nextOutput.length > 0) {
            existing.rawOutput = nextOutput;
          }
          existing.status = mappedStatus;
          existing.outputIndicatesFailure = failed;
          existing.updatedAt = evtTimestamp;
          if (evt.kind === "tool_call_finished") {
            existing.completedAt = evtTimestamp;
          }
          const idx = rawItems.findIndex((item) => item.id === itemId);
          if (idx !== -1) {
            const clipped = existing.rawOutput
              ? truncateToolOutput(existing.rawOutput).text
              : undefined;
            rawItems[idx] = {
              id: itemId,
              threadId,
              runId: existing.runId,
              nodeId: existing.nodeId,
              providerThreadId: appThread.activeProviderThreadId,
              providerTurnId: null,
              nativeItemRef: null,
              parentItemId: null,
              ordinal: idx,
              status: existing.status,
              title: existing.title,
              startedAt: existing.startedAt,
              completedAt: existing.completedAt,
              updatedAt: evtTimestamp,
              type: "command_execution",
              input: existing.input,
              ...(clipped !== undefined ? { output: clipped } : {}),
              outputIndicatesFailure: existing.outputIndicatesFailure,
            };
          }
        } else {
          const clipped = nextOutput.length > 0 ? truncateToolOutput(nextOutput).text : undefined;
          const runId = toRunId(evt.turn_id);
          const nodeId = NodeId.make(`node-tool-${evt.call_id}`);
          const acc: ToolAccumulator = {
            callId: evt.call_id,
            turnId: evt.turn_id,
            runId,
            nodeId,
            title: evt.kind === "tool_call_updated" && evt.title ? evt.title : evt.call_id,
            input: evt.kind === "tool_call_updated" && evt.title ? evt.title : evt.call_id,
            rawOutput: nextOutput,
            status: mappedStatus,
            outputIndicatesFailure: failed,
            startedAt: evtTimestamp,
            completedAt: evt.kind === "tool_call_finished" ? evtTimestamp : null,
            updatedAt: evtTimestamp,
          };
          toolAccumulators.set(evt.call_id, acc);
          rawItems.push({
            id: itemId,
            threadId,
            runId,
            nodeId,
            providerThreadId: appThread.activeProviderThreadId,
            providerTurnId: null,
            nativeItemRef: null,
            parentItemId: null,
            ordinal: rawItems.length,
            status: acc.status,
            title: acc.title,
            startedAt: evtTimestamp,
            completedAt: acc.completedAt,
            updatedAt: evtTimestamp,
            type: "command_execution",
            input: acc.input,
            ...(clipped !== undefined ? { output: clipped } : {}),
            outputIndicatesFailure: acc.outputIndicatesFailure,
          });
        }
        break;
      }

      case "plan_updated": {
        const planId = PlanId.make(`plan-${evt.turn_id}`);
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-plan-${evt.turn_id}`);
        const steps: OrchestrationV2PlanStep[] = evt.entries.map((entry, idx) => ({
          id: `${evt.turn_id}-step-${idx}`,
          text: entry.content.trim() || `Step ${idx + 1}`,
          status: mapPlanStepStatus(entry.status),
        }));
        const allDone = steps.length > 0 && steps.every((s) => s.status === "completed");
        plansById.set(planId, {
          id: planId,
          threadId,
          runId,
          nodeId,
          status: allDone ? "completed" : "active",
          kind: "todo_list",
          steps,
        });
        const itemId = TurnItemId.make(`item-plan-${evt.turn_id}`);
        const existingIdx = rawItems.findIndex((item) => item.id === itemId);
        const planItem: OrchestrationV2TurnItem = {
          id: itemId,
          threadId,
          runId,
          nodeId,
          providerThreadId: appThread.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: existingIdx === -1 ? rawItems.length : existingIdx,
          status: allDone ? "completed" : "running",
          title: "Plan",
          startedAt: evtTimestamp,
          completedAt: allDone ? evtTimestamp : null,
          updatedAt: evtTimestamp,
          type: "todo_list",
          planId,
          steps,
        };
        if (existingIdx === -1) {
          rawItems.push(planItem);
        } else {
          rawItems[existingIdx] = planItem;
        }
        break;
      }

      case "permission_requested": {
        const requestId = RuntimeRequestId.make(evt.approval_id);
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-approval-${evt.approval_id}`);
        runtimeRequestsById.set(evt.approval_id, {
          id: requestId,
          nodeId,
          providerTurnId: null,
          nativeRequestRef: null,
          kind: "permission",
          status: "pending",
          responseCapability: {
            type: "live",
            providerSessionId: ProviderSessionId.make(
              thread.providerSessionId || `session-${thread.id}`,
            ),
          },
          createdAt: evtTimestamp,
          resolvedAt: null,
        });
        const idx = rawItems.length;
        approvalItemIndexById.set(evt.approval_id, idx);
        rawItems.push({
          id: TurnItemId.make(`item-approval-${evt.approval_id}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: appThread.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: idx,
          status: "running",
          title: evt.tool_name,
          startedAt: evtTimestamp,
          completedAt: null,
          updatedAt: evtTimestamp,
          type: "approval_request",
          requestId,
          requestKind: "permission",
          prompt: evt.summary || `Approve ${evt.tool_name}?`,
        });
        break;
      }

      case "permission_resolved": {
        const existingReq = runtimeRequestsById.get(evt.approval_id);
        const nextReqStatus: OrchestrationV2RuntimeRequest["status"] =
          evt.status === "expired"
            ? "expired"
            : evt.status === "cancelled"
              ? "cancelled"
              : "resolved";
        const decision: ProviderApprovalDecision | undefined =
          evt.decision === "allow_once"
            ? "accept"
            : evt.decision === "allow_project"
              ? "acceptForSession"
              : evt.decision === "deny"
                ? "decline"
                : undefined;

        if (existingReq) {
          runtimeRequestsById.set(evt.approval_id, {
            ...existingReq,
            status: nextReqStatus,
            resolvedAt: evtTimestamp,
            ...(decision !== undefined ? { decision } : {}),
          });
        }
        const itemIdx = approvalItemIndexById.get(evt.approval_id);
        if (itemIdx !== undefined) {
          const prevItem = rawItems[itemIdx];
          if (prevItem && prevItem.type === "approval_request") {
            rawItems[itemIdx] = {
              ...prevItem,
              status: evt.status === "approved" ? "completed" : "cancelled",
              completedAt: evtTimestamp,
              updatedAt: evtTimestamp,
            };
          }
        }
        break;
      }

      case "turn_failed": {
        const runId = toRunId(evt.turn_id);
        rawItems.push({
          id: TurnItemId.make(`item-error-${evt.turn_id}-${record.seq}`),
          threadId,
          runId,
          nodeId: NodeId.make(`node-error-${evt.turn_id}`),
          providerThreadId: appThread.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: rawItems.length,
          status: "failed",
          title: "Turn failed",
          startedAt: utcFromMs(evt.finished_at_ms),
          completedAt: utcFromMs(evt.finished_at_ms),
          updatedAt: utcFromMs(evt.finished_at_ms),
          type: "error",
          failure: {
            class: "provider_error",
            message: evt.message.trim() || "Turn failed",
            code: evt.auth_required ? "auth_required" : null,
            retryable: false,
          },
        });
        break;
      }

      case "turn_started":
      case "mode_changed":
      case "context_usage":
      case "turn_completed":
      case "turn_interrupted":
      case "session_exited":
      case "thread_status_changed":
      case "project_updated":
      case "project_removed":
      case "thread_updated":
      case "thread_deleted":
        break;
    }
  }

  // Merge in-flight buffers and live deltas for unfinalized messages/thinking/tools.
  const inFlightBufferMap = new Map<
    string,
    {
      turnId: string;
      messageId: string;
      kind: "text" | "thinking";
      contentIndex: number;
      text: string;
    }
  >();

  for (const buf of inFlight?.messages ?? []) {
    const key = `${buf.turnId}:${buf.messageId}:${buf.contentIndex}`;
    const kind = buf.kind === "thinking" ? "thinking" : "text";
    if (
      (kind === "text" && completedTextKeys.has(key)) ||
      (kind === "thinking" && completedThinkingKeys.has(key))
    ) {
      continue;
    }
    inFlightBufferMap.set(`${kind}:${key}`, {
      turnId: buf.turnId,
      messageId: buf.messageId,
      kind,
      contentIndex: buf.contentIndex,
      text: buf.text,
    });
  }

  for (const delta of liveDeltas) {
    if (delta.kind === "text_delta" || delta.kind === "thinking_delta") {
      const kind = delta.kind === "thinking_delta" ? "thinking" : "text";
      const baseKey = `${delta.turn_id}:${delta.message_id}:${delta.content_index}`;
      if (
        (kind === "text" && completedTextKeys.has(baseKey)) ||
        (kind === "thinking" && completedThinkingKeys.has(baseKey))
      ) {
        continue;
      }
      const mapKey = `${kind}:${baseKey}`;
      const current = inFlightBufferMap.get(mapKey);
      if (current) {
        current.text += delta.text;
      } else {
        inFlightBufferMap.set(mapKey, {
          turnId: delta.turn_id,
          messageId: delta.message_id,
          kind,
          contentIndex: delta.content_index,
          text: delta.text,
        });
      }
    } else if (delta.kind === "tool_output_delta") {
      const acc = toolAccumulators.get(delta.call_id);
      if (acc && acc.status === "running") {
        acc.rawOutput += delta.chunk;
        const itemId = TurnItemId.make(`item-tool-${delta.call_id}`);
        const idx = rawItems.findIndex((item) => item.id === itemId);
        if (idx !== -1) {
          const prev = rawItems[idx];
          if (prev && prev.type === "command_execution") {
            rawItems[idx] = {
              ...prev,
              output: truncateToolOutput(acc.rawOutput).text,
            };
          }
        }
      }
    }
  }

  for (const buf of inFlightBufferMap.values()) {
    const runId = toRunId(buf.turnId);
    if (buf.kind === "text") {
      const messageId = MessageId.make(
        buf.contentIndex === 0 ? buf.messageId : `${buf.messageId}-${buf.contentIndex}`,
      );
      const nodeId = NodeId.make(`node-assistant-${messageId}`);
      messages.push({
        createdBy: "agent",
        creationSource: "user_ui",
        id: messageId,
        threadId,
        runId,
        nodeId,
        role: "assistant",
        text: buf.text,
        attachments: [],
        streaming: true,
        createdAt: updatedAt,
        updatedAt,
      });
      rawItems.push({
        id: TurnItemId.make(`item-assistant-${messageId}`),
        threadId,
        runId,
        nodeId,
        providerThreadId: appThread.activeProviderThreadId,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: rawItems.length,
        status: "running",
        title: null,
        startedAt: updatedAt,
        completedAt: null,
        updatedAt,
        type: "assistant_message",
        messageId,
        text: buf.text,
        attachments: [],
        streaming: true,
      });
    } else {
      rawItems.push({
        id: TurnItemId.make(`item-thinking-${buf.messageId}-${buf.contentIndex}`),
        threadId,
        runId,
        nodeId: NodeId.make(`node-thinking-${buf.messageId}-${buf.contentIndex}`),
        providerThreadId: appThread.activeProviderThreadId,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: rawItems.length,
        status: "running",
        title: null,
        startedAt: updatedAt,
        completedAt: null,
        updatedAt,
        type: "reasoning",
        text: buf.text,
        streaming: true,
      });
    }
  }

  // Ensure any unresolved pending approvals from InFlightSnapshot are also represented.
  for (const pending of inFlight?.pendingApprovals ?? []) {
    if (pending.status !== "pending" || runtimeRequestsById.has(pending.id)) {
      continue;
    }
    const requestId = RuntimeRequestId.make(pending.id);
    const runId = toRunId(pending.turnId);
    const nodeId = NodeId.make(`node-approval-${pending.id}`);
    const reqTs = utcFromMs(pending.createdAtMs);
    runtimeRequestsById.set(pending.id, {
      id: requestId,
      nodeId,
      providerTurnId: null,
      nativeRequestRef: null,
      kind: "permission",
      status: "pending",
      responseCapability: {
        type: "live",
        providerSessionId: ProviderSessionId.make(
          thread.providerSessionId || `session-${thread.id}`,
        ),
      },
      createdAt: reqTs,
      resolvedAt: null,
    });
    rawItems.push({
      id: TurnItemId.make(`item-approval-${pending.id}`),
      threadId,
      runId,
      nodeId,
      providerThreadId: appThread.activeProviderThreadId,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: rawItems.length,
      status: "running",
      title: pending.toolName,
      startedAt: reqTs,
      completedAt: null,
      updatedAt: reqTs,
      type: "approval_request",
      requestId,
      requestKind: "permission",
      prompt: pending.summary || `Approve ${pending.toolName}?`,
    });
  }

  const normalizedItems: OrchestrationV2TurnItem[] = rawItems.map((item, ordinal) => ({
    ...item,
    ordinal,
  }));

  const visibleTurnItems: OrchestrationV2ProjectedTurnItem[] = normalizedItems.map(
    (item, position) => ({
      position,
      visibility: "local",
      sourceThreadId: threadId,
      sourceItemId: item.id,
      item,
    }),
  );

  // The client labels a running run "Starting <provider>" until it has a running provider turn.
  // The daemon records none, so a run gets one once the agent has produced output.
  const answeringRunIds = new Set<RunId>(
    normalizedItems.flatMap((item) =>
      item.runId !== null && item.type !== "user_message" ? [item.runId] : [],
    ),
  );
  const providerTurns: Array<OrchestrationV2ThreadProjection["providerTurns"][number]> = [];
  const presentedRuns = runs.map((run) => {
    if (run.status !== "running" || !answeringRunIds.has(run.id)) return run;
    const activeAttemptId = RunAttemptId.make(`attempt-${run.id}`);
    providerTurns.push({
      id: ProviderTurnId.make(`provider-turn-${run.id}`),
      // This stream's thread record can predate the session id.
      providerThreadId:
        appThread.activeProviderThreadId ?? ProviderThreadId.make(`session-${thread.id}`),
      nodeId: NodeId.make(`root-${run.id}`),
      runAttemptId: activeAttemptId,
      nativeTurnRef: null,
      ordinal: run.ordinal,
      status: "running",
      startedAt: run.startedAt,
      completedAt: null,
    });
    return { ...run, activeAttemptId };
  });

  return {
    thread: appThread,
    runs: presentedRuns,
    attempts: [],
    nodes: [],
    subagents: [],
    providerSessions: [],
    providerThreads: [],
    providerTurns,
    runtimeRequests: Array.from(runtimeRequestsById.values()),
    messages,
    plans: Array.from(plansById.values()),
    turnItems: normalizedItems,
    checkpointScopes: [],
    checkpoints: [],
    contextHandoffs: [],
    contextTransfers: [],
    visibleTurnItems,
    updatedAt,
  };
}

/** ACP config values are strings, so boolean selections have no counterpart to send. */
function configValuesFromSelections(
  selections: ReadonlyArray<ProviderOptionSelection> | undefined,
): Array<AgentConfigValue> {
  return (selections ?? []).flatMap(({ id, value }) =>
    typeof value === "string" ? [{ configId: id, value }] : [],
  );
}

const SIGN_IN_POLL_INTERVAL = "500 millis";
// Limits from the `ProviderAuthState` contract.
const MAX_SIGN_IN_METHODS = 32;
const MAX_TERMINAL_OUTPUT_CHARS = 16_384;
const MAX_SIGN_IN_URL_CHARS = 16_384;

type TerminalInteraction = Extract<
  NonNullable<ProviderAuthState["interaction"]>,
  { readonly type: "terminal" }
>;

function signInMethodsFromProbe(probe: AgentProbe): Array<ProviderAuthMethod> {
  return probe.authMethods
    .filter((method) => method.id.trim())
    .slice(0, MAX_SIGN_IN_METHODS)
    .map((method) => ({
      id: method.id.trim(),
      name: method.name.trim() || method.id.trim(),
      description: method.description,
      type: method.kind === "agent" ? ("agent" as const) : ("terminal" as const),
    }));
}

/**
 * Builds the sign-in terminal's contents. The terminal appends however far `outputOffset` moved,
 * so the offset keeps counting after the daemon starts dropping old output from the front; the
 * output length alone would stop growing and freeze the terminal.
 */
function toTerminalInteraction(
  login: AgentLogin,
  previous: TerminalInteraction | null,
): TerminalInteraction {
  // The sign-in command writes to pipes, so nothing has turned its bare newlines into CR LF.
  const output = login.output.replace(/\r?\n/g, "\r\n").slice(-MAX_TERMINAL_OUTPUT_CHARS);
  const previousOutput = previous?.output ?? "";
  let overlapStart = 0;
  while (!output.startsWith(previousOutput.slice(overlapStart))) overlapStart += 1;
  const appendedLength = output.length - (previousOutput.length - overlapStart);
  return {
    type: "terminal",
    id: login.loginId,
    output,
    outputOffset: (previous?.outputOffset ?? 0) + appendedLength,
  };
}

/** The sign-in link, if it is a web address the contract accepts. */
function signInUrlFromLogin(login: AgentLogin): string | null {
  const url = login.authorizationUrl?.trim();
  return url && url.length <= MAX_SIGN_IN_URL_CHARS && /^https?:\/\//i.test(url) ? url : null;
}

function signInFailureMessage(login: AgentLogin): string {
  const lastOutputLine = login.output.trim().split(/[\r\n]+/).at(-1);
  return login.message?.trim() || lastOutputLine?.trim() || "Sign-in failed.";
}

interface ProviderSignInDependencies {
  readonly runDaemonRpc: <T>(method: string, params: unknown) => Effect.Effect<T, Error>;
  /** Owns the status polling, so it stops when the session closes. */
  readonly sessionScope: Scope.Scope;
  readonly probesByAgentId: ReadonlyMap<string, AgentProbe>;
  readonly driverForInstanceId: (instanceId: string) => ProviderDriverKind;
  /** Saves a newer probe and pushes the provider statuses it changes. */
  readonly applyProbe: (probe: AgentProbe) => void;
}

/**
 * Runs the T3 provider sign-in RPCs on the daemon's `agent.login.*` commands, keeping one
 * `ProviderAuthState` per provider instance and streaming its changes to subscribers.
 */
function createProviderSignInController({
  runDaemonRpc,
  sessionScope,
  probesByAgentId,
  driverForInstanceId,
  applyProbe,
}: ProviderSignInDependencies) {
  type InstanceId = ProviderSetupInput["instanceId"];
  const statesByInstanceId = new Map<string, ProviderAuthState>();
  const listenersByInstanceId = new Map<string, Set<(state: ProviderAuthState) => void>>();

  const idleState = (
    instanceId: InstanceId,
    phase: ProviderAuthState["phase"] = "idle",
    message: string | null = null,
  ): ProviderAuthState => ({
    instanceId,
    phase,
    flowId: null,
    // Cleared with the terminal: a link without an interaction shows a callback URL form.
    authorizationUrl: null,
    expiresAt: null,
    message,
    interaction: null,
  });

  const readState = (instanceId: InstanceId): ProviderAuthState => {
    const probe = probesByAgentId.get(agentIdForInstanceId(instanceId));
    return {
      ...(statesByInstanceId.get(instanceId) ?? idleState(instanceId)),
      // Left out until a probe arrives, which the UI shows as still discovering them.
      ...(probe ? { methods: signInMethodsFromProbe(probe) } : {}),
    };
  };

  const notifyListeners = (instanceId: InstanceId) => {
    const state = readState(instanceId);
    for (const listener of listenersByInstanceId.get(instanceId) ?? []) listener(state);
  };

  const setState = (state: ProviderAuthState) => {
    statesByInstanceId.set(state.instanceId, state);
    notifyListeners(state.instanceId);
  };

  const isActiveFlow = (instanceId: InstanceId, flowId: string): boolean => {
    const state = statesByInstanceId.get(instanceId);
    return (
      state?.flowId === flowId &&
      (state.phase === "starting" || state.phase === "waiting" || state.phase === "verifying")
    );
  };

  const isPasteCodeMethod = (instanceId: InstanceId, methodId: string): boolean =>
    driverForInstanceId(instanceId) === "antigravity" || methodId === "terminal-login";

  const isAgentMethod = (instanceId: InstanceId, methodId: string): boolean =>
    probesByAgentId
      .get(agentIdForInstanceId(instanceId))
      ?.authMethods.find((method) => method.id === methodId)?.kind === "agent";

  const toSetupError = (instanceId: InstanceId, operation: string, detail: string) =>
    new ProviderSetupError({ instanceId, operation, detail });

  const cancelDaemonLogin = (loginId: string) =>
    runDaemonRpc<AgentLoginResult>("agent.login.cancel", { loginId });

  const setWaitingState = (instanceId: InstanceId, login: AgentLogin) => {
    const current = statesByInstanceId.get(instanceId);
    const authorizationUrl = signInUrlFromLogin(login);

    if (isPasteCodeMethod(instanceId, login.methodId)) {
      if (authorizationUrl === null) {
        if (
          current?.phase === "starting" &&
          current.flowId === login.loginId &&
          current.authorizationUrl === null &&
          current.interaction === null
        ) {
          return;
        }
        setState({
          ...idleState(instanceId, "starting", "Starting sign-in…"),
          flowId: login.loginId,
        });
        return;
      }
      if (
        current?.phase === "waiting" &&
        current.flowId === login.loginId &&
        current.authorizationUrl === authorizationUrl &&
        current.interaction?.type === "credentials" &&
        current.interaction.id === login.loginId
      ) {
        return;
      }
      setState({
        ...idleState(instanceId, "waiting"),
        flowId: login.loginId,
        authorizationUrl,
        interaction: {
          type: "credentials",
          id: login.loginId,
          fields: [
            {
              name: "code",
              label: "Code from the Antigravity page",
              secret: false,
            },
          ],
        },
      });
      return;
    }

    if (isAgentMethod(instanceId, login.methodId)) {
      const userCode = login.userCode?.trim() || null;
      const nextInteraction: ProviderAuthState["interaction"] =
        authorizationUrl && userCode
          ? {
              type: "deviceCode",
              id: login.loginId,
              url: authorizationUrl,
              userCode,
            }
          : authorizationUrl
            ? {
                type: "browser",
                id: login.loginId,
                url: authorizationUrl,
                requiresConsent: false,
                acceptsCallback: false,
              }
            : null;
      if (
        current?.phase === "waiting" &&
        current.flowId === login.loginId &&
        current.authorizationUrl === authorizationUrl &&
        JSON.stringify(current.interaction) === JSON.stringify(nextInteraction)
      ) {
        return;
      }
      setState({
        ...idleState(instanceId, "waiting"),
        flowId: login.loginId,
        authorizationUrl,
        interaction: nextInteraction,
      });
      return;
    }

    const previous =
      current?.interaction?.type === "terminal" && current.interaction.id === login.loginId
        ? current.interaction
        : null;
    const interaction = toTerminalInteraction(login, previous);
    if (
      previous?.output === interaction.output &&
      current?.authorizationUrl === authorizationUrl
    ) {
      return;
    }
    setState({
      ...idleState(instanceId, "waiting"),
      flowId: login.loginId,
      authorizationUrl,
      interaction,
    });
  };

  const verifySignIn = (instanceId: InstanceId) =>
    Effect.gen(function* () {
      const verifyingState = idleState(instanceId, "verifying");
      setState(verifyingState);
      const { probe } = yield* runDaemonRpc<AgentProbeResult>("agent.probe", {
        agentId: agentIdForInstanceId(instanceId),
        refresh: true,
      });
      applyProbe(probe);
      // A sign-out while the probe ran replaces this state and wins.
      if (statesByInstanceId.get(instanceId) !== verifyingState) return;
      setState(
        probe.authState === "unauthenticated"
          ? idleState(
              instanceId,
              "failed",
              probe.error?.trim() || "Sign-in finished, but the agent is still signed out.",
            )
          : idleState(instanceId, "succeeded"),
      );
    });

  /** Polls a sign-in command until it finishes, mirroring its output into the state. */
  const followSignIn = (instanceId: InstanceId, startedLogin: AgentLogin) =>
    Effect.gen(function* () {
      const { loginId } = startedLogin;
      let login = startedLogin;
      while (login.phase === "running") {
        yield* Effect.sleep(SIGN_IN_POLL_INTERVAL);
        if (!isActiveFlow(instanceId, loginId)) return;
        login = (yield* runDaemonRpc<AgentLoginResult>("agent.login.status", { loginId })).login;
        if (!isActiveFlow(instanceId, loginId)) return;
        if (login.phase === "running" && statesByInstanceId.get(instanceId)?.phase !== "verifying") {
          setWaitingState(instanceId, login);
        }
      }
      if (login.phase === "succeeded") {
        yield* verifySignIn(instanceId);
      } else if (login.phase === "failed") {
        setState(idleState(instanceId, "failed", signInFailureMessage(login)));
      } else {
        setState(idleState(instanceId, "cancelled"));
      }
    }).pipe(
      Effect.catch((error) =>
        Effect.suspend(() => {
          const phase = statesByInstanceId.get(instanceId)?.phase;
          const isStillOurs = isActiveFlow(instanceId, startedLogin.loginId);
          if (!isStillOurs) return Effect.void;
          setState(idleState(instanceId, "failed", error.message));
          // Do not leave the sign-in command running once nothing watches it.
          return phase === "starting" || phase === "waiting" || phase === "verifying"
            ? cancelDaemonLogin(startedLogin.loginId).pipe(Effect.ignore)
            : Effect.void;
        }),
      ),
    );

  return {
    /** Re-sends an instance's state, for when its probed sign-in methods change. */
    notifyListeners,

    /** Drops an instance's state, cancelling any sign-in command it is still waiting on. */
    forget: (instanceId: InstanceId) =>
      Effect.suspend(() => {
        const state = statesByInstanceId.get(instanceId);
        statesByInstanceId.delete(instanceId);
        notifyListeners(instanceId);
        const active =
          state?.flowId !== null &&
          state?.flowId !== undefined &&
          (state.phase === "starting" || state.phase === "waiting" || state.phase === "verifying");
        return active && state.flowId
          ? cancelDaemonLogin(state.flowId).pipe(Effect.ignore)
          : Effect.void;
      }),

    subscribe: ({ instanceId }: ProviderSetupInput): Stream.Stream<ProviderAuthState> =>
      Stream.callback<ProviderAuthState>((queue) =>
        Effect.acquireRelease(
          Effect.sync(() => {
            Queue.offerUnsafe(queue, readState(instanceId));
            const listener = (state: ProviderAuthState) => {
              Queue.offerUnsafe(queue, state);
            };
            const listeners = listenersByInstanceId.get(instanceId) ?? new Set();
            listeners.add(listener);
            listenersByInstanceId.set(instanceId, listeners);
            return listener;
          }),
          (listener) =>
            Effect.sync(() => listenersByInstanceId.get(instanceId)?.delete(listener)),
        ),
      ),

    start: ({ instanceId, methodId }: ProviderAuthStartInput) =>
      Effect.suspend(() => {
        const phase = statesByInstanceId.get(instanceId)?.phase;
        if (phase === "starting" || phase === "waiting" || phase === "verifying") {
          return Effect.succeed(readState(instanceId));
        }
        const startingState = idleState(instanceId, "starting");
        setState(startingState);
        const agentId = agentIdForInstanceId(instanceId);
        const selectedMethodId = methodId ?? probesByAgentId.get(agentId)?.authMethods[0]?.id;
        return runDaemonRpc<AgentLoginResult>("agent.login.start", {
          agentId,
          ...(selectedMethodId ? { methodId: selectedMethodId } : {}),
        }).pipe(
          Effect.flatMap(({ login }) => {
            // Signed out or removed while the command was starting.
            if (statesByInstanceId.get(instanceId) !== startingState) {
              return cancelDaemonLogin(login.loginId).pipe(Effect.ignore);
            }
            setWaitingState(instanceId, login);
            return Effect.forkIn(followSignIn(instanceId, login), sessionScope);
          }),
          Effect.catch((error) =>
            Effect.sync(() => {
              if (statesByInstanceId.get(instanceId) === startingState) {
                setState(idleState(instanceId, "failed", error.message));
              }
            }),
          ),
          Effect.map(() => readState(instanceId)),
        );
      }),

    respond: ({ instanceId, flowId, interactionId, response }: ProviderAuthRespondInput) =>
      Effect.suspend(() => {
        if (!isActiveFlow(instanceId, flowId) || interactionId !== flowId) {
          return Effect.fail(
            toSetupError(instanceId, "respond", "This sign-in is no longer active."),
          );
        }
        if (response.type === "credentials") {
          const code = (response.values.code ?? "").trim();
          if (!code) {
            return Effect.fail(
              toSetupError(instanceId, "respond", "Paste the code from the Antigravity page."),
            );
          }
          return runDaemonRpc<AgentLoginResult>("agent.login.input", {
            loginId: flowId,
            data: `${code}\n`,
          }).pipe(
            Effect.map(() => {
              setState({
                ...idleState(instanceId, "verifying"),
                flowId,
              });
              return readState(instanceId);
            }),
            Effect.mapError((error) => toSetupError(instanceId, "respond", error.message)),
          );
        }
        if (response.type !== "terminal") {
          return Effect.fail(
            toSetupError(instanceId, "respond", "This sign-in only accepts terminal input."),
          );
        }
        // Resize reports carry no text, and binary mouse reports mean nothing to a pipe.
        if (response.binary || !response.data) return Effect.succeed(readState(instanceId));
        return runDaemonRpc<AgentLoginResult>("agent.login.input", {
          loginId: flowId,
          // Enter sends CR, but the command reads a pipe that only ends lines at LF.
          data: response.data.replace(/\r\n?/g, "\n"),
        }).pipe(
          Effect.map(() => readState(instanceId)),
          Effect.mapError((error) => toSetupError(instanceId, "respond", error.message)),
        );
      }),

    cancel: ({ instanceId, flowId }: ProviderAuthCancelInput) =>
      Effect.suspend(() => {
        if (!isActiveFlow(instanceId, flowId)) return Effect.succeed(readState(instanceId));
        return cancelDaemonLogin(flowId).pipe(
          Effect.map(() => {
            setState(idleState(instanceId, "cancelled"));
            return readState(instanceId);
          }),
          Effect.mapError((error) => toSetupError(instanceId, "cancel", error.message)),
        );
      }),

    logout: ({ instanceId }: ProviderSetupInput) =>
      runDaemonRpc<AgentProbeResult>("agent.logout", {
        agentId: agentIdForInstanceId(instanceId),
      }).pipe(
        Effect.map(({ probe }) => {
          statesByInstanceId.set(instanceId, idleState(instanceId));
          applyProbe(probe);
          notifyListeners(instanceId);
          return readState(instanceId);
        }),
        Effect.mapError((error) => toSetupError(instanceId, "logout", error.message)),
      ),
  };
}

const INSTALL_POLL_INTERVAL = "400 millis";

function isInstallPhaseRunning(phase: AgentInstall["phase"]): boolean {
  return phase === "downloading" || phase === "verifying" || phase === "extracting";
}

function trimInstallString(value: string | null | undefined): string | null {
  const trimmed = value?.trim();
  return trimmed ? trimmed : null;
}

interface ProviderInstallDependencies {
  readonly runDaemonRpc: <T>(method: string, params: unknown) => Effect.Effect<T, Error>;
  readonly sessionScope: Scope.Scope;
  readonly installsByAgentId: Map<string, AgentInstall>;
  readonly driverForInstanceId: (instanceId: string) => ProviderDriverKind;
  readonly findToolStatusForAgent: (
    agentId: string,
  ) => { readonly found: boolean; readonly path: string | null } | undefined;
  readonly onInstallChanged: (agentId: string, removed: boolean) => Effect.Effect<void>;
}

/**
 * Manages KingsCode-owned agent runtime installs over `agent.install.*`, streaming live
 * download/unpack progress to subscribers and refreshing environment health on completion.
 */
function createProviderInstallController({
  runDaemonRpc,
  sessionScope,
  installsByAgentId,
  driverForInstanceId,
  findToolStatusForAgent,
  onInstallChanged,
}: ProviderInstallDependencies) {
  type InstanceId = ProviderSetupInput["instanceId"];
  const listenersByInstanceId = new Map<string, Set<(state: ProviderInstallState) => void>>();
  const pollingInstances = new Set<string>();

  const toSetupError = (instanceId: InstanceId, operation: string, detail: string) =>
    new ProviderSetupError({ instanceId, operation, detail });

  const mapInstallState = (instanceId: InstanceId, install: AgentInstall): ProviderInstallState => {
    const installedVersion = trimInstallString(install.installedVersion);
    const tool = findToolStatusForAgent(install.agentId);
    const source: ProviderInstallState["source"] = installedVersion
      ? "managed"
      : tool?.found
        ? "local"
        : null;
    const executablePath = tool?.found ? trimInstallString(tool.path) : null;
    return {
      driver: driverForInstanceId(instanceId),
      operationId: trimInstallString(install.installId),
      phase: install.phase,
      downloadedBytes: install.downloadedBytes,
      totalBytes: install.totalBytes,
      version: trimInstallString(install.version),
      installedVersion,
      executablePath,
      source,
      canRemove: installedVersion !== null,
      message: install.message,
    };
  };

  const notifyListeners = (instanceId: InstanceId, install: AgentInstall) => {
    const mapped = mapInstallState(instanceId, install);
    for (const listener of listenersByInstanceId.get(instanceId) ?? []) listener(mapped);
    return mapped;
  };

  const recordInstall = (instanceId: InstanceId, install: AgentInstall): ProviderInstallState => {
    installsByAgentId.set(install.agentId, install);
    return notifyListeners(instanceId, install);
  };

  const followInstall = (instanceId: InstanceId, initial: AgentInstall) => {
    if (pollingInstances.has(instanceId)) return Effect.void;
    pollingInstances.add(instanceId);
    return Effect.gen(function* () {
      let current = initial;
      while (isInstallPhaseRunning(current.phase)) {
        yield* Effect.sleep(INSTALL_POLL_INTERVAL);
        const { install } = yield* runDaemonRpc<AgentInstallResult>("agent.install.status", {
          agentId: current.agentId,
        });
        current = install;
        recordInstall(instanceId, current);
      }
      if (current.phase === "succeeded") {
        yield* onInstallChanged(current.agentId, false);
        notifyListeners(instanceId, current);
      }
    }).pipe(
      Effect.catch((error) =>
        Effect.logWarning(`Could not poll install status for '${instanceId}': ${error.message}`),
      ),
      Effect.ensuring(
        Effect.sync(() => {
          pollingInstances.delete(instanceId);
        }),
      ),
      Effect.forkIn(sessionScope),
    );
  };

  return {
    notifyAllFromCache: () => {
      for (const instanceId of listenersByInstanceId.keys()) {
        const agentId = agentIdForInstanceId(instanceId);
        const cached = installsByAgentId.get(agentId);
        if (cached) notifyListeners(instanceId as InstanceId, cached);
      }
    },

    subscribe: ({ instanceId }: ProviderSetupInput): Stream.Stream<ProviderInstallState, Error> =>
      Stream.callback<ProviderInstallState, Error>((queue) =>
        Effect.acquireRelease(
          Effect.gen(function* () {
            const agentId = agentIdForInstanceId(instanceId);
            const listener = (state: ProviderInstallState) => {
              Queue.offerUnsafe(queue, state);
            };
            const listeners = listenersByInstanceId.get(instanceId) ?? new Set();
            listeners.add(listener);
            listenersByInstanceId.set(instanceId, listeners);

            const cached = installsByAgentId.get(agentId);
            if (cached) {
              Queue.offerUnsafe(queue, mapInstallState(instanceId, cached));
              if (isInstallPhaseRunning(cached.phase)) {
                yield* followInstall(instanceId, cached);
              }
            } else {
              yield* runDaemonRpc<AgentInstallResult>("agent.install.status", { agentId }).pipe(
                Effect.flatMap(({ install }) => {
                  const mapped = recordInstall(instanceId, install);
                  // `recordInstall` notifies registered listeners; if this listener was just
                  // added, it already received `mapped` through `notifyListeners`.
                  void mapped;
                  return isInstallPhaseRunning(install.phase)
                    ? followInstall(instanceId, install)
                    : Effect.void;
                }),
                Effect.catch((error) =>
                  Effect.sync(() => {
                    Queue.failCauseUnsafe(
                      queue,
                      Cause.fail(toSetupError(instanceId, "subscribe", error.message)),
                    );
                  }),
                ),
                Effect.forkIn(sessionScope),
              );
            }
            return listener;
          }),
          (listener) =>
            Effect.sync(() => listenersByInstanceId.get(instanceId)?.delete(listener)),
        ),
      ),

    start: ({ instanceId }: ProviderSetupInput) =>
      runDaemonRpc<AgentInstallResult>("agent.install.start", {
        agentId: agentIdForInstanceId(instanceId),
      }).pipe(
        Effect.flatMap(({ install }) => {
          const mapped = recordInstall(instanceId, install);
          return (
            isInstallPhaseRunning(install.phase)
              ? followInstall(instanceId, install)
              : Effect.void
          ).pipe(Effect.as(mapped));
        }),
        Effect.mapError((error) => toSetupError(instanceId, "install", error.message)),
      ),

    cancel: ({ instanceId }: ProviderInstallCancelInput) =>
      runDaemonRpc<AgentInstallResult>("agent.install.cancel", {
        agentId: agentIdForInstanceId(instanceId),
      }).pipe(
        Effect.map(({ install }) => recordInstall(instanceId, install)),
        Effect.mapError((error) => toSetupError(instanceId, "cancel", error.message)),
      ),

    remove: ({ instanceId }: ProviderSetupInput) =>
      Effect.gen(function* () {
        const agentId = agentIdForInstanceId(instanceId);
        const { install } = yield* runDaemonRpc<AgentInstallResult>("agent.install.remove", {
          agentId,
        });
        recordInstall(instanceId, install);
        yield* onInstallChanged(agentId, true);
        return notifyListeners(instanceId, install);
      }).pipe(Effect.mapError((error) => toSetupError(instanceId, "remove", error.message))),
  };
}

/**
 * Creates an Effect `Layer` providing `RpcSessionFactory` backed by the
 * `KingsCodeDaemonClient` WebSocket transport.
 */
export function createKingsCodeRpcSessionLayer(
  clientOverride?: KingsCodeDaemonClient,
): Layer.Layer<RpcSessionFactory> {
  return Layer.succeed(
    RpcSessionFactory,
    RpcSessionFactory.of({
      connect: Effect.fn("kingsCodeAdapter.connect")(function* (
        connection: PreparedConnection,
      ) {
        const daemonClient = clientOverride ?? getKingsCodeDaemonClient();

        const runDaemonRpc = <T>(
          method: string,
          params: unknown = {},
        ): Effect.Effect<T, Error> =>
          Effect.tryPromise({
            try: () => daemonClient.request<T>(method, params),
            catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
          });

        yield* Effect.tryPromise({
          try: () => daemonClient.ensureConnected(),
          catch: (cause) =>
            new ConnectionTransientError({
              reason: "transport",
              detail:
                cause instanceof Error
                  ? cause.message
                  : `Could not connect to KingsCode daemon for ${connection.label}.`,
              hop: "server",
              via: "direct",
            }),
        });

        let cachedInfo: SystemInfo;
        let cachedEnvHealth: EnvHealth;
        let cachedAppSettings: AppSettings;
        let cachedServerSettings: ServerSettings;
        const probesByAgentId = new Map<string, AgentProbe>();
        const installsByAgentId = new Map<string, AgentInstall>();
        const cachedProjectsById = new Map<string, DaemonProject>();

        const [info, envHealth, settingsRes, uiSettingsRes] = yield* Effect.all([
          runDaemonRpc<SystemInfo>("system.info"),
          runDaemonRpc<EnvHealth>("system.env_health", { refresh: false }),
          runDaemonRpc<SystemSettingsGetResult>("system.settings_get"),
          runDaemonRpc<SystemUiSettingsGetResult>("system.ui_settings_get"),
        ]).pipe(
          Effect.mapError(
            (cause) =>
              new ConnectionTransientError({
                reason: "remote-unavailable",
                detail: cause.message,
                hop: "server",
                via: "direct",
              }),
          ),
        );

        cachedInfo = info;
        cachedEnvHealth = envHealth;
        cachedAppSettings = settingsRes.settings;
        cachedServerSettings = yield* decodeStoredUiServerSettings(uiSettingsRes.settings);
        const buildServerConfig = () =>
          mapSystemToServerConfig(
            cachedInfo,
            cachedEnvHealth,
            cachedAppSettings,
            cachedServerSettings,
            probesByAgentId,
            installsByAgentId,
          );
        let latestServerConfig = buildServerConfig();
        // Every open server-config stream, so settings and provider changes reach the UI live.
        const serverConfigListeners = new Set<(event: ServerConfigStreamEvent) => void>();
        const publishServerConfig = () => {
          latestServerConfig = buildServerConfig();
          const events: ReadonlyArray<ServerConfigStreamEvent> = [
            {
              version: 1,
              type: "settingsUpdated",
              payload: { settings: latestServerConfig.settings },
            },
            {
              version: 1,
              type: "providerStatuses",
              payload: { providers: latestServerConfig.providers },
            },
          ];
          for (const listener of serverConfigListeners) {
            for (const event of events) listener(event);
          }
        };
        const refreshEnvHealth = runDaemonRpc<EnvHealth>("system.env_health", {
          refresh: true,
        }).pipe(
          Effect.map((refreshedHealth) => {
            cachedEnvHealth = refreshedHealth;
          }),
        );

        const closedDeferred = yield* Deferred.make<never, ConnectionTransientError>();
        const sessionScope = yield* Effect.scope;

        /** Saves a probe unless a newer one already arrived; returns whether it was saved. */
        const storeProbe = (probe: AgentProbe): boolean => {
          const stored = probesByAgentId.get(probe.agentId);
          if (stored && stored.probedAtMs > probe.probedAtMs) return false;
          probesByAgentId.set(probe.agentId, probe);
          signIn.notifyListeners(instanceIdForAgentId(probe.agentId));
          return true;
        };
        const driverForInstanceId = (instanceId: string): ProviderDriverKind => {
          const agentId = agentIdForInstanceId(instanceId);
          const configured = selectConfiguredAgents(cachedAppSettings, cachedEnvHealth).find(
            (agent) => agent.id === agentId,
          );
          if (configured) return driverForAgent(configured);
          const bundled = DRIVER_ACP_AGENTS.find(
            (entry) => defaultInstanceIdForDriver(entry.driver) === instanceId,
          );
          return bundled?.driver ?? ACP_REGISTRY_DRIVER;
        };
        const findToolStatusForAgent = (agentId: string) => {
          const agent = selectConfiguredAgents(cachedAppSettings, cachedEnvHealth).find(
            (candidate) => candidate.id === agentId,
          );
          if (!agent) return undefined;
          return cachedEnvHealth.acpAgents.find(
            (candidate) =>
              candidate.command === agent.command ||
              candidate.name === agent.displayName ||
              candidate.name === agent.id,
          );
        };
        const signIn = createProviderSignInController({
          runDaemonRpc,
          sessionScope,
          probesByAgentId,
          driverForInstanceId,
          applyProbe: (probe) => {
            if (storeProbe(probe)) publishServerConfig();
          },
        });
        // A failed probe is only logged, so the previous result stays in use.
        const probeAgent = (agentId: string, refresh: boolean): Effect.Effect<boolean> =>
          runDaemonRpc<AgentProbeResult>("agent.probe", { agentId, refresh }).pipe(
            Effect.map(({ probe }) => storeProbe(probe)),
            Effect.catch((error) =>
              Effect.logWarning(`Could not probe ACP agent '${agentId}': ${error.message}`).pipe(
                Effect.as(false),
              ),
            ),
          );
        const probeAgentInBackground = (agentId: string, refresh: boolean) =>
          Effect.forkIn(
            probeAgent(agentId, refresh).pipe(
              Effect.map((isStored) => {
                if (isStored) publishServerConfig();
              }),
            ),
            sessionScope,
          );
        const enabledAgentIds = () =>
          selectConfiguredAgents(cachedAppSettings, cachedEnvHealth)
            .filter((agent) => agent.enabled)
            .map((agent) => agent.id);
        const installs = createProviderInstallController({
          runDaemonRpc,
          sessionScope,
          installsByAgentId,
          driverForInstanceId,
          findToolStatusForAgent,
          onInstallChanged: (agentId, removed) =>
            refreshEnvHealth.pipe(
              Effect.andThen(() => {
                if (removed) {
                  probesByAgentId.delete(agentId);
                  signIn.notifyListeners(instanceIdForAgentId(agentId));
                  return findToolStatusForAgent(agentId)?.found
                    ? probeAgent(agentId, true)
                    : Effect.void;
                }
                return probeAgent(agentId, true);
              }),
              Effect.tap(() => Effect.sync(publishServerConfig)),
              Effect.asVoid,
            ),
        });

        // Probes start agent processes, so connecting does not wait for them.
        yield* Effect.forEach(enabledAgentIds(), (agentId) =>
          probeAgentInBackground(agentId, false),
        );

        const handleProjectMutation = async (input: ProjectMutation): Promise<ContractProject> => {
          switch (input.type) {
            case "project.create": {
              const res = await daemonClient.request<ProjectAddResult>("project.add", {
                id: input.projectId,
                rootPath: input.workspaceRoot,
                name: input.title,
              });
              cachedProjectsById.set(res.project.id, res.project);
              return mapProjectToContract(res.project);
            }
            case "project.update": {
              const res = await daemonClient.request<ProjectUpdateResult>("project.update", {
                projectId: input.projectId,
                ...(input.title !== undefined ? { name: input.title } : {}),
              });
              cachedProjectsById.set(res.project.id, res.project);
              return mapProjectToContract(res.project);
            }
            case "project.delete": {
              const previous = cachedProjectsById.get(input.projectId);
              await daemonClient.request("project.remove", {
                projectId: input.projectId,
              });
              cachedProjectsById.delete(input.projectId);
              const now = isoFromMs(Date.now());
              if (previous) {
                return {
                  ...mapProjectToContract(previous),
                  deletedAt: now,
                };
              }
              return {
                id: ProjectId.make(input.projectId),
                title: input.projectId,
                workspaceRoot: "/",
                defaultModelSelection: null,
                scripts: [],
                createdAt: now,
                updatedAt: now,
                deletedAt: now,
              };
            }
          }
        };

        const fetchThreadProjection = async (
          threadId: string,
        ): Promise<OrchestrationV2ThreadProjection> => {
          const res = await daemonClient.request<ThreadGetResult>("thread.get", { threadId });
          return buildThreadProjection({
            thread: res.thread,
            turns: res.turns,
            events: [],
            inFlight: { messages: [], pendingApprovals: res.pendingApprovals },
          });
        };

        /**
         * Starts a new thread (or reuses one) and sends its first message: the composer's path for
         * the first message of a new thread.
         *
         * @throws Error for worktree launches, which the daemon cannot prepare yet.
         */
        const launchThread = async (
          input: OrchestrationV2ThreadLaunchInput,
        ): Promise<OrchestrationV2ThreadLaunchResult> => {
          if (input.workspaceStrategy.type !== "root") {
            throw new Error(
              "Worktree threads aren't available in KingsCode yet. Start the thread in the project folder instead.",
            );
          }
          let threadId = input.threadId;
          let resumed = false;
          if (threadId !== undefined && input.reuseExistingThread === true) {
            resumed = await daemonClient.request("thread.get", { threadId }).then(
              () => true,
              () => false,
            );
          }
          if (!resumed) {
            const created = await daemonClient.request<ThreadCreateResult>("thread.create", {
              ...(threadId === undefined ? {} : { id: threadId }),
              projectId: input.projectId,
              title: input.title,
              providerAgentId: agentIdForInstanceId(input.modelSelection.instanceId),
              model: input.modelSelection.model,
              workspaceMode: "local",
            });
            threadId = ThreadId.make(created.thread.id);
          }
          if (threadId === undefined) {
            throw new Error("The KingsCode daemon did not return a thread id.");
          }
          if (input.initialMessage !== undefined) {
            const configValues = configValuesFromSelections(input.modelSelection.options);
            await daemonClient.request("turn.send", {
              threadId,
              text: input.initialMessage.text,
              ...(input.initialMessage.messageId === undefined
                ? {}
                : { messageId: input.initialMessage.messageId }),
              model: input.modelSelection.model,
              ...(configValues.length > 0 ? { configValues } : {}),
            });
          }
          return { threadId, projection: await fetchThreadProjection(threadId), resumed };
        };

        const dispatchCommand = async (cmd: OrchestrationV2Command): Promise<{ sequence: number }> => {
          switch (cmd.type) {
            case "thread.create": {
              const created = await daemonClient.request<ThreadCreateResult>("thread.create", {
                id: cmd.threadId,
                projectId: cmd.projectId,
                title: cmd.title,
                providerAgentId: agentIdForInstanceId(cmd.modelSelection.instanceId),
                model: cmd.modelSelection.model,
                workspaceMode: cmd.worktreePath ? "worktree" : "local",
              });
              return { sequence: created.thread.lastSeq };
            }
            case "thread.metadata.update": {
              if (cmd.title !== undefined) {
                await daemonClient.request("thread.rename", {
                  threadId: cmd.threadId,
                  title: cmd.title,
                });
              }
              return { sequence: 0 };
            }
            case "thread.archive":
            case "thread.unarchive": {
              await daemonClient.request("thread.archive", {
                threadId: cmd.threadId,
                archived: cmd.type === "thread.archive",
              });
              return { sequence: 0 };
            }
            case "thread.delete": {
              await daemonClient.request("thread.delete", {
                threadId: cmd.threadId,
              });
              return { sequence: 0 };
            }
            case "message.dispatch": {
              const configValues = configValuesFromSelections(cmd.modelSelection?.options);
              await daemonClient.request("turn.send", {
                threadId: cmd.threadId,
                text: cmd.text,
                // The UI shows its own copy under this id until the stored message replaces it.
                messageId: cmd.messageId,
                ...(cmd.modelSelection?.model ? { model: cmd.modelSelection.model } : {}),
                ...(configValues.length > 0 ? { configValues } : {}),
              });
              return { sequence: 0 };
            }
            case "run.interrupt":
            case "thread.stop": {
              await daemonClient.request("turn.interrupt", {
                threadId: cmd.threadId,
              });
              return { sequence: 0 };
            }
            case "runtime-request.respond": {
              await daemonClient.request("approval.respond", {
                approvalId: cmd.requestId,
                decision: mapApprovalDecisionToDaemon(cmd.decision),
              });
              return { sequence: 0 };
            }
            default:
              return { sequence: 0 };
          }
        };

        const createShellStream = (): Stream.Stream<OrchestrationV2ShellStreamItem, Error> =>
          Stream.callback<OrchestrationV2ShellStreamItem, Error>((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                let shellSeq = 0;
                return daemonClient.subscribeGlobalThreads({
                  onInitialSnapshot: (snapshot: ThreadsSubscribeResult) => {
                    for (const p of snapshot.projects) {
                      cachedProjectsById.set(p.id, p);
                    }
                    const activeThreads: OrchestrationV2ThreadShell[] = [];
                    const archivedThreads: OrchestrationV2ThreadShell[] = [];
                    for (const t of snapshot.threads) {
                      const mapped = mapThreadToShell(
                        t,
                        t.status === "waiting_approval" ? snapshot.pendingApprovalsCount : 0,
                      );
                      if (t.archived) {
                        archivedThreads.push(mapped);
                      } else {
                        activeThreads.push(mapped);
                      }
                    }
                    const nextSnapshot: OrchestrationV2ShellSnapshot = {
                      schemaVersion: 1,
                      snapshotSequence: ++shellSeq,
                      projects: snapshot.projects.map(mapProjectToShell),
                      threads: activeThreads,
                      archivedThreads,
                    };
                    Queue.offerUnsafe(queue, {
                      kind: "snapshot",
                      snapshot: nextSnapshot,
                    });
                    Queue.offerUnsafe(queue, { kind: "synchronized" });
                  },
                  onEvent: (seq: number, event: DurableEvent) => {
                    shellSeq = Math.max(shellSeq + 1, seq);
                    if (event.kind === "project_updated") {
                      cachedProjectsById.set(event.project.id, event.project);
                      Queue.offerUnsafe(queue, {
                        kind: "project.updated",
                        sequence: shellSeq,
                        project: mapProjectToShell(event.project),
                      });
                    } else if (event.kind === "project_removed") {
                      cachedProjectsById.delete(event.project_id);
                      Queue.offerUnsafe(queue, {
                        kind: "project.removed",
                        sequence: shellSeq,
                        projectId: ProjectId.make(event.project_id),
                      });
                    } else if (event.kind === "thread_updated") {
                      Queue.offerUnsafe(queue, {
                        kind: "thread.updated",
                        sequence: shellSeq,
                        location: event.thread.archived ? "archive" : "active",
                        thread: mapThreadToShell(event.thread),
                      });
                    } else if (event.kind === "thread_deleted") {
                      Queue.offerUnsafe(queue, {
                        kind: "thread.removed",
                        sequence: shellSeq,
                        location: "active",
                        threadId: ThreadId.make(event.thread_id),
                      });
                    } else if (event.kind === "permission_requested") {
                      void notifyIfUnfocused(
                        "Approval Requested",
                        event.summary || `Approve tool ${event.tool_name}`,
                      );
                    } else if (event.kind === "turn_failed") {
                      void notifyIfUnfocused("Turn Failed", event.message);
                    } else if (event.kind === "turn_completed") {
                      void notifyIfUnfocused("Turn Completed", "Agent finished its turn.");
                    }
                  },
                  onError: (err) => {
                    Queue.failCauseUnsafe(queue, Cause.fail(err));
                  },
                });
              }),
              (unsubscribe) => Effect.sync(unsubscribe),
            ),
          );

        const createThreadStream = (
          threadId: string,
        ): Stream.Stream<OrchestrationV2ThreadStreamItem, Error> =>
          Stream.callback<OrchestrationV2ThreadStreamItem, Error>((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                let currentThread: DaemonThread | null = null;
                let currentTurns: DaemonTurn[] = [];
                let currentEvents: ThreadEventRecord[] = [];
                let currentInFlight: InFlightSnapshot = { messages: [], pendingApprovals: [] };
                let currentLiveDeltas: EphemeralDelta[] = [];
                let streamSeq = 0;

                const emitProjectionSnapshot = (markSynchronized: boolean) => {
                  if (!currentThread) {
                    return;
                  }
                  const projection = buildThreadProjection({
                    thread: currentThread,
                    turns: currentTurns,
                    events: currentEvents,
                    inFlight: currentInFlight,
                    liveDeltas: currentLiveDeltas,
                  });
                  Queue.offerUnsafe(queue, {
                    kind: "snapshot",
                    snapshotSequence: ++streamSeq,
                    projection,
                  });
                  if (markSynchronized) {
                    Queue.offerUnsafe(queue, { kind: "synchronized" });
                  }
                };

                return daemonClient.subscribeThread(threadId, {
                  onInitialSnapshot: (snapshot: ThreadSubscribeResult) => {
                    currentThread = snapshot.thread;
                    currentTurns = [...snapshot.turns];
                    const bySeq = new Map<number, ThreadEventRecord>();
                    for (const prev of currentEvents) {
                      bySeq.set(prev.seq, prev);
                    }
                    for (const incoming of snapshot.events) {
                      bySeq.set(incoming.seq, incoming);
                    }
                    currentEvents = Array.from(bySeq.values()).sort((a, b) => a.seq - b.seq);
                    currentInFlight = snapshot.inFlight;
                    currentLiveDeltas = [];
                    emitProjectionSnapshot(true);
                  },
                  onEvent: (seq: number, event: DurableEvent) => {
                    const turnId = "turn_id" in event ? event.turn_id : null;
                    currentEvents.push({
                      threadId,
                      seq,
                      turnId,
                      event,
                      createdAtMs: Date.now(),
                    });
                    if (event.kind === "thread_updated") {
                      currentThread = event.thread;
                    } else if (event.kind === "turn_started") {
                      const existingTurn = currentTurns.find((t) => t.id === event.turn_id);
                      if (!existingTurn) {
                        currentTurns.push({
                          id: event.turn_id,
                          threadId: event.thread_id,
                          turnIndex: event.turn_index,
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
                          startedAtMs: event.started_at_ms,
                          finishedAtMs: null,
                        });
                      }
                    } else if (
                      event.kind === "turn_completed" ||
                      event.kind === "turn_interrupted" ||
                      event.kind === "turn_failed"
                    ) {
                      currentTurns = currentTurns.map((t) =>
                        t.id === event.turn_id
                          ? {
                              ...t,
                              status:
                                event.kind === "turn_completed"
                                  ? "completed"
                                  : event.kind === "turn_interrupted"
                                    ? "interrupted"
                                    : "failed",
                              finishedAtMs: event.finished_at_ms,
                            }
                          : t,
                      );
                      currentInFlight = { messages: [], pendingApprovals: currentInFlight.pendingApprovals };
                      currentLiveDeltas = [];
                    } else if (
                      event.kind === "message_completed" ||
                      event.kind === "thinking_completed"
                    ) {
                      currentLiveDeltas = currentLiveDeltas.filter(
                        (d) =>
                          d.kind === "tool_output_delta" ||
                          d.turn_id !== event.turn_id ||
                          d.message_id !== event.message_id ||
                          d.content_index !== event.content_index,
                      );
                    }
                    emitProjectionSnapshot(false);
                  },
                  onDeltas: (deltas: ReadonlyArray<EphemeralDelta>) => {
                    if (deltas.length === 0) {
                      return;
                    }
                    currentLiveDeltas.push(...deltas);
                    emitProjectionSnapshot(false);
                  },
                  onError: (err) => {
                    Queue.failCauseUnsafe(queue, Cause.fail(err));
                  },
                });
              }),
              (unsubscribe) => Effect.sync(unsubscribe),
            ),
          );

        const subscribeServerConfig = (): Stream.Stream<ServerConfigStreamEvent, Error> =>
          Stream.callback<ServerConfigStreamEvent, Error>((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                Queue.offerUnsafe(queue, {
                  version: 1,
                  type: "snapshot",
                  config: latestServerConfig,
                });
                const listener = (event: ServerConfigStreamEvent) => {
                  Queue.offerUnsafe(queue, event);
                };
                serverConfigListeners.add(listener);
                return listener;
              }),
              (listener) => Effect.sync(() => serverConfigListeners.delete(listener)),
            ),
          );

        const invokeRpcMethod = (method: string, payload: unknown): unknown => {
          if (method === WS_METHODS.subscribeServerConfig) {
            return subscribeServerConfig();
          }
          if (method === WS_METHODS.subscribeServerLifecycle) {
            return Stream.concat(
              Stream.fromIterable<ServerLifecycleStreamEvent>([
                {
                  version: 1,
                  sequence: 1,
                  type: "welcome",
                  payload: {
                    environment: latestServerConfig.environment,
                    cwd: latestServerConfig.cwd,
                    projectName: "KingsCode",
                    bootstrapStatus: "complete",
                  },
                },
                {
                  version: 1,
                  sequence: 2,
                  type: "ready",
                  payload: {
                    at: isoFromMs(Date.now()),
                    environment: latestServerConfig.environment,
                  },
                },
              ]),
              Stream.never,
            );
          }
          if (method === ORCHESTRATION_V2_WS_METHODS.subscribeShell) {
            return createShellStream();
          }
          if (method === ORCHESTRATION_V2_WS_METHODS.subscribeThread) {
            const { threadId } = payload as { readonly threadId: string };
            return createThreadStream(threadId);
          }
          if (method === WS_METHODS.providerAuthSubscribe) {
            return signIn.subscribe(payload as ProviderSetupInput);
          }
          if (method === WS_METHODS.providerInstallSubscribe) {
            return installs.subscribe(payload as ProviderSetupInput);
          }

          switch (method) {
            case WS_METHODS.serverGetConfig:
              return Effect.succeed(latestServerConfig);
            case WS_METHODS.serverProbe:
              return runDaemonRpc<SystemInfo>("system.info").pipe(
                Effect.map(() => ({ serverTime: isoFromMs(Date.now()) })),
              );
            case WS_METHODS.serverRefreshProviders: {
              const { cwd } = (payload ?? {}) as { readonly cwd?: string };
              return Effect.all([
                refreshEnvHealth,
                runDaemonRpc<SystemSettingsGetResult>("system.settings_get"),
              ]).pipe(
                Effect.tap(([, latestSettings]) => {
                  cachedAppSettings = latestSettings.settings;
                  // The composer repeats its per-folder (`cwd`) check on its own, and each
                  // forced probe starts every agent, so only other refreshes force one.
                  return cwd === undefined
                    ? Effect.forEach(enabledAgentIds(), (agentId) => probeAgent(agentId, true), {
                        concurrency: "unbounded",
                        discard: true,
                      })
                    : Effect.void;
                }),
                Effect.map(() => {
                  publishServerConfig();
                  return { providers: latestServerConfig.providers };
                }),
              );
            }
            case WS_METHODS.serverGetSettings:
              return Effect.succeed(latestServerConfig.settings);
            case WS_METHODS.serverUpdateSettings: {
              const { patch, providerInstanceMutation } = (payload ?? {}) as {
                readonly patch?: Partial<ServerSettings>;
                readonly providerInstanceMutation?: ProviderInstanceMutation;
              };
              // The daemon's ACP agent list owns provider instances; other settings stay local.
              const { providerInstances: _providerInstances, ...otherSettings } = patch ?? {};
              const saveAgents = providerInstanceMutation
                ? Effect.try({
                    try: () =>
                      applyProviderInstanceMutationToAgents(
                        cachedAppSettings.acpAgents,
                        providerInstanceMutation,
                      ),
                    catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
                  }).pipe(
                    Effect.flatMap((acpAgents) =>
                      runDaemonRpc<SystemSettingsSetResult>("system.settings_set", {
                        settings: { ...cachedAppSettings, acpAgents },
                      }),
                    ),
                    Effect.flatMap((saved) => {
                      const agentId = agentIdForInstanceId(providerInstanceMutation.instanceId);
                      const launchKey = (settings: AppSettings) => {
                        const agent = settings.acpAgents.find((entry) => entry.id === agentId);
                        return agent ? JSON.stringify([agent.command, agent.args]) : null;
                      };
                      // A probe of a removed or replaced command describes a different agent.
                      const isLaunchChanged =
                        launchKey(cachedAppSettings) !== launchKey(saved.settings);
                      if (isLaunchChanged) probesByAgentId.delete(agentId);
                      cachedAppSettings = saved.settings;
                      return (
                        isLaunchChanged
                          ? signIn.forget(providerInstanceMutation.instanceId)
                          : Effect.void
                      ).pipe(
                        Effect.andThen(refreshEnvHealth),
                        Effect.andThen(
                          enabledAgentIds().includes(agentId)
                            ? probeAgentInBackground(agentId, true)
                            : Effect.void,
                        ),
                      );
                    }),
                  )
                : Effect.void;
              // Saved before the cache changes, so a failed save leaves the UI on the old values.
              return saveAgents.pipe(
                Effect.andThen(() => {
                  const nextServerSettings: ServerSettings = {
                    ...cachedServerSettings,
                    ...otherSettings,
                  };
                  return Effect.try({
                    try: () => encodeUiServerSettings(nextServerSettings),
                    catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
                  }).pipe(
                    Effect.flatMap((settings) =>
                      runDaemonRpc<SystemUiSettingsSetResult>("system.ui_settings_set", {
                        settings,
                      }),
                    ),
                    Effect.as(nextServerSettings),
                  );
                }),
                Effect.map((nextServerSettings) => {
                  cachedServerSettings = nextServerSettings;
                  publishServerConfig();
                  return latestServerConfig.settings;
                }),
              );
            }
            case WS_METHODS.providerAuthStart:
              return signIn.start(payload as ProviderAuthStartInput);
            case WS_METHODS.providerAuthRespond:
              return signIn.respond(payload as ProviderAuthRespondInput);
            case WS_METHODS.providerAuthCancel:
              return signIn.cancel(payload as ProviderAuthCancelInput);
            case WS_METHODS.providerAuthLogout:
              return signIn.logout(payload as ProviderSetupInput);
            case WS_METHODS.providerInstallStart:
              return installs.start(payload as ProviderSetupInput);
            case WS_METHODS.providerInstallCancel:
              return installs.cancel(payload as ProviderInstallCancelInput);
            case WS_METHODS.providerInstallRemove:
              return installs.remove(payload as ProviderSetupInput);
            case WS_METHODS.projectsMutate:
              return Effect.tryPromise({
                try: () => handleProjectMutation(payload as ProjectMutation),
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            case WS_METHODS.shellOpenInEditor: {
              const { cwd, editor } = (payload ?? {}) as {
                readonly cwd: string;
                readonly editor: string;
              };
              const mappedEditor = editor === "file-manager" ? "finder" : editor;
              if (!isTauriEnvironment()) {
                return Effect.void;
              }
              return Effect.tryPromise({
                try: () => invoke<void>("open_in_editor", { editorId: mappedEditor, path: cwd }),
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            }
            case ORCHESTRATION_V2_WS_METHODS.dispatchCommand:
              return Effect.tryPromise({
                try: () => dispatchCommand(payload as OrchestrationV2Command),
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            case ORCHESTRATION_V2_WS_METHODS.getThreadProjection: {
              const { threadId } = payload as { readonly threadId: string };
              return Effect.tryPromise({
                try: () => fetchThreadProjection(threadId),
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            }
            case ORCHESTRATION_V2_WS_METHODS.launchThread:
              return Effect.tryPromise({
                try: () => launchThread(payload as OrchestrationV2ThreadLaunchInput),
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            case WS_METHODS.projectsListEntries:
              return Effect.tryPromise({
                try: () => {
                  const input = payload as { readonly cwd: string; readonly directoryPath?: string };
                  return invoke<ProjectListEntriesResult>("projects_list_entries", {
                    cwd: input.cwd,
                    directoryPath: input.directoryPath ?? "",
                  });
                },
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            case WS_METHODS.filesystemBrowse:
              return Effect.tryPromise({
                try: () => {
                  const input = payload as {
                    readonly partialPath: string;
                    readonly cwd?: string;
                  };
                  return invoke<FilesystemBrowseResult>("filesystem_browse", {
                    partialPath: input.partialPath,
                    cwd: input.cwd ?? null,
                  });
                },
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            case WS_METHODS.vcsListRefs:
              return Effect.tryPromise({
                try: () => {
                  const input = payload as {
                    readonly cwd: string;
                    readonly query?: string;
                    readonly cursor?: number;
                    readonly includeMatchingRemoteRefs?: boolean;
                    readonly refKind?: "all" | "local" | "remote";
                    readonly limit?: number;
                    readonly refresh?: boolean;
                  };
                  return invoke<VcsListRefsResult>("vcs_list_refs", {
                    input: {
                      cwd: input.cwd,
                      query: input.query ?? "",
                      cursor: input.cursor ?? 0,
                      includeMatchingRemoteRefs: input.includeMatchingRemoteRefs ?? false,
                      refKind: input.refKind ?? "all",
                      limit: input.limit ?? 100,
                      refresh: input.refresh ?? false,
                    },
                  });
                },
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            default:
              return answerUnsupportedRpc(method);
          }
        };

        const protocolClient = new Proxy(
          {} as Record<string, (...args: ReadonlyArray<unknown>) => unknown>,
          {
            get(_target, property) {
              if (typeof property !== "string") {
                return undefined;
              }
              return (payload: unknown) => invokeRpcMethod(property, payload);
            },
          },
        ) as unknown as WsRpcProtocolClient;

        const probe = Effect.tryPromise({
          try: () => daemonClient.request<SystemInfo>("system.info"),
          catch: (cause) =>
            new ConnectionTransientError({
              reason: "transport",
              detail: cause instanceof Error ? cause.message : String(cause),
              hop: "server",
              via: "direct",
            }),
        }).pipe(Effect.asVoid);

        return {
          client: protocolClient,
          // Read lazily: background probes replace the config after `connect` returns.
          initialConfig: Effect.sync(() => latestServerConfig),
          subscribeServerConfig,
          ready: Effect.void,
          probe,
          inboundFrames: Effect.sync(() => 1),
          closed: Deferred.await(closedDeferred),
        } satisfies RpcSession;
      }),
    }),
  );
}
