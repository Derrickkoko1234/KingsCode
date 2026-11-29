/**
 * Protocol adapter translating between the KingsCode Rust daemon's domain/RPC
 * types (`@kingscode/protocol`) and `@t3tools/client-runtime`'s Effect RPC
 * session interface (`RpcSessionFactory` / `@t3tools/contracts`).
 */
import type {
  AcpAgentConfig,
  AgentUsageLimits,
  UsageSummary as DaemonUsageSummary,
  UsagePricing as DaemonUsagePricing,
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
  ApprovalRuleCandidate,
  QueuedMessage as DaemonQueuedMessage,
  TurnQueueCancelParams,
  TurnQueueEditParams,
  TurnQueueReorderParams,
  TurnQueueStartParams,
  TurnRollbackParams,
  TurnRollbackResult,
  TurnSendParams,
  AttachmentCreateAssetUrlResult as DaemonAttachmentCreateAssetUrlResult,
  AttachmentCreateUploadResult as DaemonAttachmentCreateUploadResult,
  AttachmentPersistInlineResult as DaemonAttachmentPersistInlineResult,
  AttachmentRef as DaemonAttachmentRef,
  DurableEvent,
  EnvHealth,
  EphemeralDelta,
  GitBranchCommitsResult as DaemonGitBranchCommitsResult,
  GitCreateRefResult as DaemonGitCreateRefResult,
  GitCreateWorktreeResult as DaemonGitCreateWorktreeResult,
  GitDiffFileContentsResult as DaemonGitDiffFileContentsResult,
  GitDiffPreviewResult as DaemonGitDiffPreviewResult,
  GitListRefsResult as DaemonGitListRefsResult,
  GitPrStatusResult as DaemonGitPrStatusResult,
  GitPullRequestStatus as DaemonGitPullRequestStatus,
  GitPullResult as DaemonGitPullResult,
  GitRunStackedActionResult as DaemonGitRunStackedActionResult,
  GitStatusResult as DaemonGitStatusResult,
  GitSwitchRefResult as DaemonGitSwitchRefResult,
  GitTurnDiffResult as DaemonGitTurnDiffResult,
  InFlightSnapshot,
  JsonValue,
  Project as DaemonProject,
  ProjectAddResult,
  ProjectEnsureScratchResult as DaemonProjectEnsureScratchResult,
  ProjectListResult,
  ProjectUpdateResult,
  ProviderKind,
  PtyAttachResult,
  PtyLifecycleEvent,
  PtyListResult,
  PtyMetadataEvent,
  PtySessionSnapshot,
  PtySummary,
  SystemInfo,
  SystemKeybindingsGetResult,
  SystemKeybindingsSetParams,
  SystemKeybindingsSetResult,
  SystemSettingsGetResult,
  SystemSettingsSetResult,
  SystemUiSettingsGetResult,
  SystemUiSettingsSetResult,
  Thread as DaemonThread,
  ThreadCreateResult,
  ThreadEventRecord,
  ThreadGetResult,
  ThreadListResult,
  ThreadSearchMessagesParams,
  ThreadSearchMessagesResult,
  ThreadSubscribeResult,
  ThreadWorktreeOccupantsResult,
  ThreadsSubscribeResult,
  Turn as DaemonTurn,
  WorkspaceGetMetadataResult as DaemonWorkspaceGetMetadataResult,
  WorkspaceListEntriesResult as DaemonWorkspaceListEntriesResult,
  WorkspaceListIgnoredResult as DaemonWorkspaceListIgnoredResult,
  WorkspaceReadFileResult as DaemonWorkspaceReadFileResult,
  WorkspaceSearchContentsResult as DaemonWorkspaceSearchContentsResult,
  WorkspaceSearchEntriesResult as DaemonWorkspaceSearchEntriesResult,
  WorkspaceWriteFileResult as DaemonWorkspaceWriteFileResult,
  WorktreeSetupCancelResult as DaemonWorktreeSetupCancelResult,
  WorktreeSetupSnapshot as DaemonWorktreeSetupSnapshot,
} from "@kingscode/protocol";
import {
  UsageSummary,
  type ServerProviderUsageLimits,
  type UsagePricing,
  type UsageSummaryInput,
  AuthStandardClientScopes,
  CheckpointId,
  CheckpointRef,
  CheckpointScopeId,
  DEFAULT_SERVER_SETTINGS,
  DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER,
  defaultInstanceIdForDriver,
  EnvironmentId,
  KeybindingRule,
  MAX_KEYBINDINGS_COUNT,
  MessageId,
  NodeId,
  ORCHESTRATION_PROTOCOL_VERSION,
  ORCHESTRATION_V2_WS_METHODS,
  OrchestrationMessageContext,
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
  type AssetCreateUrlInput,
  type AssetCreateUrlResult,
  type AttachmentCreateUploadUrlInput,
  type AttachmentCreateUploadUrlResult,
  type AttachmentDeleteInput,
  type AuthSessionState,
  type ChatAttachment,
  type ChatFileAttachment,
  type ChatImageAttachment,
  type EditorId,
  type ExecutionEnvironmentDescriptor,
  type FilesystemBrowseResult,
  type FilesystemGetMetadataInput,
  type FilesystemGetMetadataResult,
  type GitActionProgressEvent,
  type GitActionProgressPhase,
  type GitRunStackedActionInput,
  type GitRunStackedActionResult,
  type IsoDateTime,
  type ModelSelection,
  type OrchestrationGetFullThreadDiffInput,
  type OrchestrationGetFullThreadDiffResult,
  type OrchestrationGetTurnDiffInput,
  type OrchestrationGetTurnDiffResult,
  type OrchestrationProjectShell,
  type OrchestrationThreadSearchMatch,
  type OrchestrationV2AppThread,
  type OrchestrationV2ArchivedShellSnapshot,
  type OrchestrationV2Checkpoint,
  type OrchestrationV2CheckpointFileSummary,
  type OrchestrationV2CheckpointScope,
  type OrchestrationV2Command,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2GetWorktreeThreadIdsInput,
  type OrchestrationV2PlanArtifact,
  type OrchestrationV2PlanStep,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2ProviderThread,
  type OrchestrationV2Run,
  type OrchestrationV2RuntimeRequest,
  type OrchestrationV2SearchThreadInput,
  type OrchestrationV2SearchThreadResult,
  type OrchestrationV2SearchThreadsInput,
  type OrchestrationV2SearchThreadsResult,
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
  type OrchestrationV2WorktreeThreadIds,
  type PersistChatAttachmentsInput,
  type PersistChatAttachmentsResult,
  type Project as ContractProject,
  type ProjectEnsureScratchResult,
  type ProjectListEntriesInput,
  type ProjectListEntriesResult,
  type ProjectListIgnoredFilesInput,
  type ProjectListIgnoredFilesResult,
  type ProjectMutation,
  type ProjectReadFileInput,
  type ProjectReadFileResult,
  type ProjectSearchContentsInput,
  type ProjectSearchContentsResult,
  type ProjectSearchEntriesInput,
  type ProjectSearchEntriesResult,
  type ProjectWriteFileInput,
  type ProjectWriteFileResult,
  type ProviderApprovalDecision,
  type ProviderApprovalOption,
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
  type ResolvedKeybindingRule,
  type ResolvedKeybindingsConfig,
  type ReviewBranchCommitsInput,
  type ReviewBranchCommitsResult,
  type ReviewDiffChangeType,
  type ReviewDiffFileContentsInput,
  type ReviewDiffFileContentsResult,
  type ReviewDiffPreviewInput,
  type ReviewDiffPreviewResult,
  type ReviewDiffPreviewSource,
  type ReviewDiffPreviewSourceKind,
  type ServerAuthDescriptor,
  type ServerConfig,
  type ServerConfigIssue,
  type ServerConfigStreamEvent,
  type ServerLifecycleStreamEvent,
  type ServerProvider,
  type ServerProviderAuth,
  type ServerProviderModel,
  type ServerProviderSlashCommand,
  type ServerRemoveKeybindingInput,
  type ServerRemoveKeybindingResult,
  type ServerUpsertKeybindingInput,
  type ServerUpsertKeybindingResult,
  type TerminalAttachInput,
  type TerminalAttachStreamEvent,
  type TerminalClearInput,
  type TerminalCloseInput,
  type TerminalMetadataStreamEvent,
  type TerminalObserveInput,
  type TerminalOpenInput,
  type TerminalResizeInput,
  type TerminalSessionSnapshot,
  type TerminalSummary,
  type TerminalWriteInput,
  type VcsBranchStatus,
  type VcsCreateRefInput,
  type VcsCreateRefResult,
  type VcsCreateWorktreeInput,
  type VcsCreateWorktreeResult,
  type VcsInitInput,
  type VcsListRefsInput,
  type VcsListRefsResult,
  type VcsPullInput,
  type VcsPullResult,
  type VcsRefreshStatusResult,
  type VcsRemoveWorktreeInput,
  type VcsStatusInput,
  type VcsStatusLocalResult,
  type VcsStatusRemoteResult,
  type VcsStatusStreamEvent,
  type VcsStatusSubscriptionInput,
  type VcsSwitchRefInput,
  type VcsSwitchRefResult,
  type WorktreeSetupCancelInput,
  type WorktreeSetupCancelResult,
  type WorktreeSetupPhase,
  type WorktreeSetupSnapshot,
  type WorktreeSetupStageId,
  type WorktreeSetupStageStatus,
  type WorktreeSetupStreamEvent,
  type WorktreeSetupSubscribeInput,
} from "@t3tools/contracts";
import {
  ConnectionTransientError,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import {
  RpcSessionFactory,
  type RpcSession,
  type WsRpcProtocolClient,
} from "@t3tools/client-runtime/rpc";
import { projectComposerContextForProvider } from "@t3tools/shared/composerContextReferences";
import { compileResolvedKeybindingRule } from "@t3tools/shared/keybindings";
import { resolveProjectSettings } from "@t3tools/shared/projectSettings";
import { searchableMessageSegments, searchablePlanSegments } from "@t3tools/shared/threadFindText";
import { findThreadSearchOccurrences } from "@t3tools/shared/threadSearch";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { invoke } from "@tauri-apps/api/core";

import { notifyIfUnfocused } from "../bridge/installTauriDesktopBridge";
import { getKingsCodeDaemonClient, type KingsCodeDaemonClient } from "./daemonClient";
import { answerUnsupportedRpc } from "./kingsCodeUnsupported";
import {
  RollbackConfirmationRequiredError,
  consumeRollbackConfirmationOverride,
} from "./rollbackConfirmation";
import { truncateToolOutput } from "./toolOutputTruncate";

/** Stable local environment identifier reported by the embedded KingsCode daemon. */
export const KINGSCODE_ENVIRONMENT_ID = EnvironmentId.make("kingscode-local");

let cachedKingsCodeEnvHealth: EnvHealth | null = null;
const kingsCodeEnvHealthListeners = new Set<() => void>();

function setCachedKingsCodeEnvHealth(next: EnvHealth | null): void {
  cachedKingsCodeEnvHealth = next;
  for (const listener of kingsCodeEnvHealthListeners) {
    listener();
  }
}

/** Latest `EnvHealth` snapshot observed by the active KingsCode daemon session. */
export function getCachedKingsCodeEnvHealth(): EnvHealth | null {
  return cachedKingsCodeEnvHealth;
}

/** Subscribes to updates to `getCachedKingsCodeEnvHealth()` for `useSyncExternalStore`. */
export function subscribeKingsCodeEnvHealth(listener: () => void): () => void {
  kingsCodeEnvHealthListeners.add(listener);
  return () => {
    kingsCodeEnvHealthListeners.delete(listener);
  };
}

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

function mapPlatformOs(os: string): ExecutionEnvironmentDescriptor["platform"]["os"] {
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

function mapPlatformArch(arch: string): ExecutionEnvironmentDescriptor["platform"]["arch"] {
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
      return "rolled_back";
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

/**
 * Buttons for a daemon approval card. "Always allow" is offered only when the daemon can store
 * an exact project rule for the request, and its label names that rule, so the user sees what
 * future requests it will approve. Without a candidate (compound shell commands, paths outside
 * the workspace or in `.git`) only one-off answers are possible.
 */
function approvalOptionsFor(
  ruleCandidate: ApprovalRuleCandidate | null | undefined,
): ProviderApprovalOption[] {
  const alwaysAllow: ProviderApprovalOption[] = ruleCandidate
    ? [
        {
          decision: "acceptAlways",
          label:
            ruleCandidate.toolKind === "execute"
              ? `Always allow commands starting with "${ruleCandidate.pattern}" in this project`
              : `Always allow ${ruleCandidate.toolKind} on "${ruleCandidate.pattern}" in this project`,
        },
      ]
    : [];
  return [
    { decision: "decline", label: "Decline" },
    ...alwaysAllow,
    { decision: "accept", label: "Approve" },
  ];
}

/**
 * Which daemon request delivers a composer send. While a turn runs, the composer asks either to
 * queue the message or to steer the turn; a restart is a steer too, since ACP agents can only be
 * steered by interrupting the turn and prompting again.
 */
function daemonMethodForDispatch(cmd: {
  readonly dispatchMode: { readonly type: string };
  readonly deliveryIntent?: string | undefined;
}): "turn.send" | "turn.queue_add" | "turn.steer" {
  switch (cmd.dispatchMode.type) {
    case "queue_after_active":
      return "turn.queue_add";
    case "steer_active":
    case "restart_active":
      return "turn.steer";
    default:
      return cmd.deliveryIntent === "steer" || cmd.deliveryIntent === "restart"
        ? "turn.steer"
        : "turn.send";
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

function mapToolStatus(
  status: string,
  fallback: OrchestrationV2TurnItemStatus,
): OrchestrationV2TurnItemStatus {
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

/**
 * Extracts full, unredacted tool-call input from either ACP (`payload.toolCall.rawInput`)
 * or native Claude Code (`payload.input` / `payload.toolInput`) approval payloads.
 */
function extractUnredactedRawInput(payload: unknown): string | undefined {
  if (payload === null || typeof payload !== "object") {
    return undefined;
  }
  const obj = payload as {
    readonly toolCall?: { readonly rawInput?: unknown } | null;
    readonly input?: unknown;
    readonly toolInput?: unknown;
  };
  const rawInput = obj.toolCall?.rawInput ?? obj.input ?? obj.toolInput;
  if (rawInput === undefined || rawInput === null) {
    return undefined;
  }
  if (typeof rawInput === "string") {
    return rawInput;
  }
  try {
    return JSON.stringify(rawInput, null, 2);
  } catch {
    return String(rawInput);
  }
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
      provider: "acp",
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
      provider: "acp",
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
      provider: "acp",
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
      provider: "acp",
    },
  },
];

const ACP_REGISTRY_DRIVER = ProviderDriverKind.make("acpRegistry");
const CLAUDE_AGENT_DRIVER = ProviderDriverKind.make("claudeAgent");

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

/**
 * The daemon agent and model that write commit messages: the Settings text generation model
 * when its provider is enabled and installed, otherwise the first such provider with its cheap
 * generation default, as the Settings page shows. Null when no provider can run.
 */
export function resolveTextGenerationAgent(
  selection: ModelSelection | undefined,
  providers: ReadonlyArray<ServerProvider>,
): { readonly agentId: string; readonly model: string | null } | null {
  const usable = providers.filter(
    (provider) => provider.enabled && provider.availability !== "unavailable",
  );
  const selected = usable.find((provider) => provider.instanceId === selection?.instanceId);
  const provider = selected ?? usable[0];
  if (!provider) return null;
  const offers = (slug: string | undefined): slug is string =>
    slug !== undefined && slug !== "" && provider.models.some((model) => model.slug === slug);
  const preferred = [
    selected ? selection?.model : undefined,
    DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER[provider.driver],
    provider.models.find((model) => model.isDefault)?.slug,
  ];
  return {
    agentId: agentIdForInstanceId(provider.instanceId),
    model: preferred.find(offers) ?? null,
  };
}

/**
 * What writes a blank commit message, following T3: the Source Control writer model when one is
 * set and its provider can run, otherwise the text generation model (see
 * `resolveTextGenerationAgent`), plus the Source Control writing style. Pass settings with the
 * project's overrides already applied. Null when no provider can run.
 */
export function resolveCommitMessageWriter(
  settings: Pick<
    ServerSettings,
    | "sourceControlWriterModelSelection"
    | "textGenerationModelSelection"
    | "sourceControlWritingStyle"
  >,
  providers: ReadonlyArray<ServerProvider>,
): {
  readonly agentId: string;
  readonly model: string | null;
  readonly style: { readonly mode: string; readonly customInstructions?: string };
} | null {
  const writer = settings.sourceControlWriterModelSelection;
  const isWriterUsable =
    writer !== null &&
    providers.some(
      (provider) =>
        provider.instanceId === writer.instanceId &&
        provider.enabled &&
        provider.availability !== "unavailable",
    );
  const agent = resolveTextGenerationAgent(
    isWriterUsable ? writer : settings.textGenerationModelSelection,
    providers,
  );
  if (!agent) return null;
  const { mode, customInstructions } = settings.sourceControlWritingStyle;
  return {
    ...agent,
    style: mode === "custom" && customInstructions ? { mode, customInstructions } : { mode },
  };
}

function commandBaseName(command: string): string {
  const segments = command.trim().split(/[\\/]/);
  return segments[segments.length - 1] ?? "";
}

function isNativeClaudeCodeAgent(
  agent: Pick<AcpAgentConfig, "id" | "command" | "provider">,
): boolean {
  if (agent.provider === "acp") {
    return false;
  }
  return (
    agent.provider === "claude_code" ||
    agent.id === "claude-code" ||
    commandBaseName(agent.command) === "claude"
  );
}

/** Infers the provider driver from the configured agent's provider kind and launch command. */
function driverForAgent(agent: AcpAgentConfig): ProviderDriverKind {
  if (isNativeClaudeCodeAgent(agent)) {
    return CLAUDE_AGENT_DRIVER;
  }
  const baseName = commandBaseName(agent.command);
  const bundled = DRIVER_ACP_AGENTS.find(
    (entry) => commandBaseName(entry.defaults.command) === baseName,
  );
  return bundled ? bundled.driver : ACP_REGISTRY_DRIVER;
}

function driverForAgentId(agentId: string): ProviderDriverKind {
  if (agentId === "claude-code" || agentId === "claude-agent-acp") {
    return CLAUDE_AGENT_DRIVER;
  }
  const bundled = DRIVER_ACP_AGENTS.find((entry) => entry.defaults.id === agentId);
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
  const launch =
    localCommand ??
    (keepsExistingLaunch
      ? { command: existing.command, args: existing.args }
      : { command: bundledDriver!.defaults.command, args: bundledDriver!.defaults.args });
  const provider: ProviderKind = localCommand
    ? "acp"
    : (existing?.provider ??
      (mutation.instanceId === "claude-code"
        ? "claude_code"
        : (bundledDriver?.defaults.provider ?? "acp")));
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
    provider,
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

function slashCommandsFromProbe(probe: AgentProbe | undefined): Array<ServerProviderSlashCommand> {
  if (!probe) return [];
  const seenNames = new Set<string>();
  return probe.slashCommands.flatMap((cmd): Array<ServerProviderSlashCommand> => {
    const name = cmd.name.trim().replace(/^\/+/, "");
    if (!name || seenNames.has(name)) return [];
    seenNames.add(name);
    const description = cmd.description?.trim();
    const inputHint = cmd.inputHint?.trim();
    return [
      {
        name,
        ...(description ? { description } : {}),
        ...(inputHint ? { input: { hint: inputHint } } : {}),
      },
    ];
  });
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

const decodeKeybindingRuleOption = Schema.decodeUnknownOption(KeybindingRule);

function compileKeybindingsWithIssues(rawRules: unknown): {
  readonly rules: KeybindingRule[];
  readonly keybindings: ResolvedKeybindingsConfig;
  readonly issues: ServerConfigIssue[];
} {
  const entries = Array.isArray(rawRules) ? rawRules : [];
  const validRules: KeybindingRule[] = [];
  const compiled: ResolvedKeybindingRule[] = [];
  const issues: ServerConfigIssue[] = [];
  for (let index = 0; index < entries.length; index += 1) {
    const decoded = decodeKeybindingRuleOption(entries[index]);
    if (Option.isNone(decoded)) {
      issues.push({
        kind: "keybindings.invalid-entry",
        message: `Invalid keybinding entry at index ${index}.`,
        index,
      });
      continue;
    }
    const resolved = compileResolvedKeybindingRule(decoded.value);
    if (!resolved) {
      issues.push({
        kind: "keybindings.invalid-entry",
        message: `Invalid keybinding shortcut or condition at index ${index}.`,
        index,
      });
      continue;
    }
    validRules.push(decoded.value);
    compiled.push(resolved);
  }
  return {
    rules: validRules.slice(-MAX_KEYBINDINGS_COUNT),
    keybindings: compiled.slice(-MAX_KEYBINDINGS_COUNT),
    issues,
  };
}

function matchesKeybindingTarget(
  rule: KeybindingRule,
  target: Pick<KeybindingRule, "key" | "command" | "when">,
): boolean {
  return (
    rule.command === target.command &&
    rule.key === target.key &&
    (rule.when ?? undefined) === (target.when ?? undefined)
  );
}

function sameCommandAndWhen(
  rule: KeybindingRule,
  target: Pick<KeybindingRule, "command" | "when">,
): boolean {
  return rule.command === target.command && (rule.when ?? undefined) === (target.when ?? undefined);
}

/** Probe-reported account limits in the shape the Usage page and thread details read. */
export function usageLimitsFromProbe(limits: AgentUsageLimits): ServerProviderUsageLimits {
  return {
    checkedAt: isoFromMs(limits.checkedAtMs),
    windows: limits.windows.map((window) => {
      const resetsAtMs = window.resetsAt === null ? Number.NaN : Date.parse(window.resetsAt);
      return {
        id: window.id,
        kind: window.kind,
        label: window.label,
        usedPercent: Math.min(100, Math.max(0, window.usedPercent)),
        ...(Number.isFinite(resetsAtMs) ? { resetsAt: isoFromMs(resetsAtMs) } : {}),
        ...(window.windowDurationMins !== null
          ? { windowDurationMins: window.windowDurationMins }
          : {}),
      };
    }),
    ...(limits.zeroSpendCap ? { zeroSpendCap: true } : {}),
    ...(limits.unavailable !== null ? { unavailable: { reason: limits.unavailable } } : {}),
  };
}

/** The daemon's `usage.summary` params: the Usage page's window plus its saved price settings. */
export function usageSummaryParams(input: UsageSummaryInput, settings: ServerSettings) {
  return {
    sinceDay: input.sinceDay,
    untilDay: input.untilDay,
    timeZone: input.timeZone,
    resolution: input.resolution,
    sinceTime: input.sinceTime,
    untilTime: input.untilTime,
    modelFilter: input.modelFilter,
    priceOverrides: settings.usagePriceOverrides,
    modelAliases: settings.usageModelAliases,
    retentionDays:
      settings.usageHistoryRetentionDays === "unlimited"
        ? undefined
        : settings.usageHistoryRetentionDays,
  };
}

/**
 * Decodes daemon usage totals as T3's `UsageSummary`, which leaves absent bucket fields out
 * where the daemon sends null. The applied filter is the one the page asked for.
 */
export function decodeUsageSummary(
  summary: DaemonUsageSummary,
  input: UsageSummaryInput,
): Effect.Effect<UsageSummary, Error> {
  const present = <K extends string, V>(key: K, value: V | null) =>
    (value === null ? {} : { [key]: value }) as { [P in K]?: V };
  return Schema.decodeUnknownEffect(UsageSummary)({
    contractVersion: summary.contractVersion,
    readAt: summary.readAt,
    timeZone: summary.timeZone,
    sinceDay: summary.sinceDay,
    untilDay: summary.untilDay,
    buckets: summary.buckets.map(
      ({
        hourStart,
        sourcePath,
        categoryCostUsd,
        fastCostUsd,
        ultrafastCostUsd,
        speedPremiumUsd,
        ...bucket
      }) => ({
        ...bucket,
        ...present("hourStart", hourStart),
        ...present("sourcePath", sourcePath),
        ...present("categoryCostUsd", categoryCostUsd),
        ...present("fastCostUsd", fastCostUsd),
        ...present("ultrafastCostUsd", ultrafastCostUsd),
        ...present("speedPremiumUsd", speedPremiumUsd),
      }),
    ),
    sources: summary.sources,
    pricing: summary.pricing,
    scanDurationMs: summary.scanDurationMs,
    ...(input.modelFilter === undefined ? {} : { modelFilter: input.modelFilter }),
  }).pipe(Effect.mapError((cause) => new Error(`Usage totals were malformed: ${String(cause)}`)));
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
  keybindings: ResolvedKeybindingsConfig = [],
  issues: ReadonlyArray<ServerConfigIssue> = [],
): ServerConfig {
  const environmentId = EnvironmentId.make(info.environmentId || KINGSCODE_ENVIRONMENT_ID);
  const dataDir = info.dataDir.trim() || "/";
  const checkedAt = isoFromMs(envHealth.refreshedAtMs ?? Date.now());
  const configuredAgents = selectConfiguredAgents(appSettings, envHealth);

  const providers: ServerProvider[] = configuredAgents.map((agent) => {
    const isNativeClaude = isNativeClaudeCodeAgent(agent);
    const toolStatus = isNativeClaude
      ? envHealth.claude
      : envHealth.acpAgents.find(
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
      (!isNativeClaude &&
        MANAGED_INSTALL_COMMANDS.has(agent.command.trim()) &&
        isSupportedInstallPlatform(info));
    const found = toolStatus?.found ?? false;
    const meetsMinimum = toolStatus?.meetsMinimum ?? true;
    const version = probe?.agentVersion?.trim() || toolStatus?.version?.trim() || null;
    const toolError = found && !meetsMinimum ? toolStatus?.error?.trim() : undefined;
    // Surfaced only when `found` is false (see the `installed` branch below).
    const unavailableReason =
      (isNativeClaude ? toolStatus?.error : undefined) ??
      MISSING_AGENT_INSTALL_GUIDANCE[agent.command] ??
      toolStatus?.error ??
      `${agent.command} not found on PATH`;
    const probeError = probe?.error?.trim() || toolError;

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
      slashCommands: slashCommandsFromProbe(probe),
      skills: [],
      ...(probe?.usageLimits ? { usageLimits: usageLimitsFromProbe(probe.usageLimits) } : {}),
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
    keybindings: [...keybindings],
    issues: [...issues],
    providers,
    availableEditors: [...VALID_AVAILABLE_EDITORS],
    threadFind: true,
    threadFindProgressive: true,
    scratchWorkspaceRoot: `${dataDir}/scratch`,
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

export function mapChatAttachmentsToDaemon(
  attachments: ReadonlyArray<ChatAttachment> | undefined,
): Array<DaemonAttachmentRef> {
  if (!attachments || attachments.length === 0) return [];
  return attachments.map((att) => ({
    id: att.id,
    name: att.name,
    mimeType: att.mimeType,
    sizeBytes: att.sizeBytes,
    path: null,
  }));
}

export function mapDaemonAttachmentsToChat(
  attachments: ReadonlyArray<DaemonAttachmentRef> | undefined,
): Array<ChatAttachment> {
  if (!attachments || attachments.length === 0) return [];
  return attachments.map((att): ChatAttachment => {
    const id = att.id as ChatImageAttachment["id"];
    if (/^image\//i.test(att.mimeType)) {
      return {
        type: "image",
        id,
        name: att.name,
        mimeType: att.mimeType,
        sizeBytes: att.sizeBytes,
      } satisfies ChatImageAttachment;
    }
    return {
      type: "file",
      id,
      name: att.name,
      mimeType: att.mimeType,
      sizeBytes: Math.max(1, att.sizeBytes),
    } satisfies ChatFileAttachment;
  });
}

function mapDaemonGitStatusToLocal(st: DaemonGitStatusResult): VcsStatusLocalResult {
  const hasBranchChanges =
    st.defaultBaseRef !== null || st.branchInsertions > 0 || st.branchDeletions > 0;
  return {
    isRepo: st.isRepo,
    hasPrimaryRemote: st.hasPrimaryRemote,
    isDefaultRef: st.isDefaultRef,
    refName: st.refName,
    hasWorkingTreeChanges: st.hasWorkingTreeChanges,
    workingTree: {
      ...(st.rootPath ? { rootPath: st.rootPath } : {}),
      files: st.files,
      insertions: st.insertions,
      deletions: st.deletions,
    },
    ...(hasBranchChanges
      ? {
          branchChanges: {
            baseRef: st.defaultBaseRef,
            insertions: st.branchInsertions,
            deletions: st.branchDeletions,
          },
        }
      : {}),
  };
}

function mapDaemonGitStatusToRemote(st: DaemonGitStatusResult): VcsStatusRemoteResult {
  return {
    hasUpstream: st.hasUpstream,
    aheadCount: st.aheadCount,
    behindCount: st.behindCount,
    ...(st.hasUpstream || st.aheadOfDefaultCount > 0
      ? { aheadOfDefaultCount: st.aheadOfDefaultCount }
      : {}),
    pr: null,
  };
}

function mapDaemonGitStatusToRefreshResult(st: DaemonGitStatusResult): VcsRefreshStatusResult {
  return {
    ...mapDaemonGitStatusToLocal(st),
    ...mapDaemonGitStatusToRemote(st),
    ...(st.refsDigest ? { refsDigest: st.refsDigest } : {}),
  };
}

function mapDaemonGitListRefs(res: DaemonGitListRefsResult): VcsListRefsResult {
  return {
    isAtRepositoryRoot: res.isAtRepositoryRoot,
    refs: res.refs.map((r) => ({
      name: r.name,
      isRemote: r.isRemote,
      ...(r.remoteName ? { remoteName: r.remoteName } : {}),
      ...(r.upstreamRef ? { upstreamRef: r.upstreamRef } : {}),
      current: r.current,
      isDefault: r.isDefault,
      worktreePath: r.worktreePath,
    })),
    isRepo: res.isRepo,
    hasPrimaryRemote: res.hasPrimaryRemote,
    nextCursor: res.nextCursor,
    totalCount: res.totalCount,
  };
}

function mapDaemonWorktreeSetupSnapshot(snap: DaemonWorktreeSetupSnapshot): WorktreeSetupSnapshot {
  return {
    threadId: ThreadId.make(snap.threadId),
    phase: snap.phase as WorktreeSetupPhase,
    startedAt: isoFromMs(snap.startedAtMs),
    endedAt: snap.endedAtMs === null ? null : isoFromMs(snap.endedAtMs),
    branch: snap.branch,
    baseRef: snap.baseRef,
    worktreePath: snap.worktreePath,
    setupScript: snap.setupScriptCommand
      ? {
          name: "Setup script",
          command: snap.setupScriptCommand,
          terminalId: `setup-${snap.threadId}`,
        }
      : null,
    stages: snap.stages.map((s) => ({
      id: s.id as WorktreeSetupStageId,
      status: s.status as WorktreeSetupStageStatus,
      startedAt: s.startedAtMs === null ? null : isoFromMs(s.startedAtMs),
      endedAt: s.endedAtMs === null ? null : isoFromMs(s.endedAtMs),
      percent: s.percent,
      detail: s.detail,
      tail: [...s.tail],
    })),
    error: snap.error,
    sequence: snap.sequence,
  };
}

function mapDaemonGitRunStackedResult(
  res: DaemonGitRunStackedActionResult,
): GitRunStackedActionResult {
  const action = res.action as GitRunStackedActionInput["action"];
  const title =
    res.commitStatus === "created" && res.pushStatus === "pushed"
      ? "Committed and pushed changes"
      : res.commitStatus === "created"
        ? "Committed changes"
        : res.pushStatus === "pushed"
          ? "Pushed changes"
          : res.pushStatus === "skipped_up_to_date"
            ? "Already up to date"
            : "No changes to commit";

  return {
    action,
    branch: {
      status: res.branchCreated ? "created" : "skipped_not_requested",
      ...(res.branchCreated ? { name: res.branchCreated } : {}),
    },
    commit: {
      status: res.commitStatus as GitRunStackedActionResult["commit"]["status"],
      ...(res.commitSha ? { commitSha: res.commitSha } : {}),
      ...(res.commitSubject ? { subject: res.commitSubject } : {}),
    },
    push: {
      status: res.pushStatus as GitRunStackedActionResult["push"]["status"],
      ...(res.pushedBranch ? { branch: res.pushedBranch } : {}),
      ...(res.upstreamBranch ? { upstreamBranch: res.upstreamBranch } : {}),
      ...(res.setUpstream ? { setUpstream: true } : {}),
    },
    pr: {
      status: "skipped_not_requested",
    },
    toast: {
      title,
      cta: { kind: "none" },
    },
  };
}

const PTY_CREDIT_HIGH_WATER_BYTES = 64 * 1024;

function decodeBase64Bytes(b64: string): Uint8Array {
  if (!b64) return new Uint8Array(0);
  const raw = globalThis.atob(b64);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i += 1) {
    out[i] = raw.charCodeAt(i);
  }
  return out;
}

function encodeBytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.byteLength; i += chunk) {
    const slice = bytes.subarray(i, i + chunk);
    binary += String.fromCharCode(...slice);
  }
  return globalThis.btoa(binary);
}

function mapDaemonPtySummary(s: PtySummary): TerminalSummary {
  return {
    threadId: ThreadId.make(s.threadId),
    terminalId: s.terminalId,
    cwd: s.cwd,
    worktreePath: s.worktreePath,
    status: s.status as TerminalSummary["status"],
    pid: s.pid,
    exitCode: s.exitCode,
    exitSignal: s.exitSignal,
    hasRunningSubprocess: s.hasRunningSubprocess,
    label: s.label,
    updatedAt: isoFromMs(s.updatedAtMs),
  };
}

function mapDaemonPtySnapshot(s: PtySessionSnapshot): TerminalSessionSnapshot {
  const historyBytes = decodeBase64Bytes(s.historyBase64);
  const history = new TextDecoder("utf-8", { ignoreBOM: true }).decode(historyBytes);
  return {
    threadId: ThreadId.make(s.threadId),
    terminalId: s.terminalId,
    cwd: s.cwd,
    worktreePath: s.worktreePath,
    status: s.status as TerminalSessionSnapshot["status"],
    pid: s.pid,
    supportsConditionalWrites: false,
    history,
    exitCode: s.exitCode,
    exitSignal: s.exitSignal,
    label: s.label,
    updatedAt: isoFromMs(s.updatedAtMs),
    sequence: s.sequence,
    cols: s.cols,
    rows: s.rows,
    ...(s.error ? { error: s.error } : {}),
  };
}

export interface BuildThreadProjectionInput {
  readonly thread: DaemonThread;
  readonly turns: ReadonlyArray<DaemonTurn>;
  readonly events: ReadonlyArray<ThreadEventRecord>;
  readonly inFlight?: InFlightSnapshot;
  readonly liveDeltas?: ReadonlyArray<EphemeralDelta>;
  readonly projectRootPath?: string | null;
}

const decodeMessageContextOption = Schema.decodeUnknownOption(OrchestrationMessageContext);

function buildSendContextPayload(
  text: string,
  context: OrchestrationMessageContext | undefined,
): { readonly providerText?: string; readonly contextJson?: JsonValue } {
  if (!context || context.records.length === 0) {
    return {};
  }
  return {
    providerText: projectComposerContextForProvider({
      text,
      records: context.records,
    }),
    contextJson: context as unknown as JsonValue,
  };
}

function normalizeCheckpointFileKind(kind: string): "added" | "modified" | "deleted" | "renamed" {
  switch (kind.trim().toLowerCase()) {
    case "added":
    case "add":
    case "a":
      return "added";
    case "deleted":
    case "delete":
    case "d":
      return "deleted";
    case "renamed":
    case "rename":
    case "r":
      return "renamed";
    case "modified":
    case "modify":
    case "m":
    case "type_changed":
    default:
      return "modified";
  }
}

function mapCheckpointFiles(
  files: ReadonlyArray<DaemonCheckpointFileSummary> | undefined,
): Array<OrchestrationV2CheckpointFileSummary> {
  if (!files || files.length === 0) return [];
  return files
    .filter((file) => file.path.length > 0)
    .map((file) => ({
      path: file.path,
      kind: normalizeCheckpointFileKind(file.kind),
      additions: Math.max(0, Math.trunc(file.additions)),
      deletions: Math.max(0, Math.trunc(file.deletions)),
    }));
}

function parseCheckpointTurnIndex(checkpointId: string): number | null {
  const match = /^cp:.+:(\d+)$/.exec(checkpointId);
  if (!match) return null;
  const parsed = Number.parseInt(match[1]!, 10);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : null;
}

function mapDaemonPrStatus(
  pr: DaemonGitPullRequestStatus | null | undefined,
): VcsStatusRemoteResult["pr"] {
  if (!pr) return null;
  const title = pr.title.trim();
  const baseRef = pr.baseRef.trim();
  const headRef = pr.headRef.trim();
  if (!title || !baseRef || !headRef || pr.number <= 0) return null;
  const normalizedState = pr.state.trim().toLowerCase();
  const state: NonNullable<VcsStatusRemoteResult["pr"]>["state"] =
    normalizedState === "closed" || normalizedState === "merged" ? normalizedState : "open";
  return {
    number: Math.trunc(pr.number),
    title,
    url: pr.url,
    baseRef,
    headRef,
    state,
    isDraft: pr.isDraft,
    updatedAt: pr.updatedAt,
  };
}

interface ToolAccumulator {
  readonly callId: string;
  readonly turnId: string;
  readonly runId: RunId | null;
  readonly nodeId: NodeId;
  title: string;
  input: string;
  /**
   * True while `input` is only the title, because the agent sent no raw input yet. ACP agents
   * such as claude-agent-acp start a command as "Terminal" and send the command in a later
   * title update, which then replaces the placeholder.
   */
  inputIsTitle: boolean;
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
  const { thread, turns, events, inFlight, liveDeltas = [], projectRootPath } = input;
  const threadId = ThreadId.make(thread.id);
  const instanceId = instanceIdForAgentId(thread.providerAgentId || "opencode");
  const modelSelection: ModelSelection = {
    instanceId,
    model: thread.model?.trim() || thread.providerAgentId || "default",
  };
  const createdAt = utcFromMs(thread.createdAtMs);
  const updatedAt = utcFromMs(thread.updatedAtMs);
  const resolvedProviderThreadId =
    turns.length > 0 || thread.providerSessionId
      ? ProviderThreadId.make(thread.providerSessionId || `session-${thread.id}`)
      : null;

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
    activeProviderThreadId: resolvedProviderThreadId,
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

  const hasZeroBasedTurns = turns.some((t) => t.turnIndex === 0);
  const turnOrdinalFor = (turn: DaemonTurn, idx: number): number =>
    hasZeroBasedTurns
      ? Math.max(1, turn.turnIndex + 1, idx + 1)
      : Math.max(1, turn.turnIndex, idx + 1);

  const checkpointScopes: Array<OrchestrationV2CheckpointScope> = [];
  const checkpoints: Array<OrchestrationV2Checkpoint> = [];
  const checkpointIdByRunId = new Map<RunId, CheckpointId>();
  const hasWorkspacePath = Boolean(thread.worktreePath?.trim() || projectRootPath?.trim());

  if (turns.length > 0 || hasWorkspacePath) {
    const rootScopeId = CheckpointScopeId.make(`scope:${thread.id}`);
    const scopeCwd = thread.worktreePath?.trim() || projectRootPath?.trim() || "/";
    checkpointScopes.push({
      id: rootScopeId,
      threadId,
      runId: null,
      nodeId: NodeId.make(`scope-node-${thread.id}`),
      parentScopeId: null,
      providerThreadId: resolvedProviderThreadId,
      kind: "root_run",
      ordinalWithinParent: 0,
      advancesAppRunCount: true,
      cwd: scopeCwd,
      createdAt,
    });

    if (turns.length > 0) {
      const firstTurn = turns[0]!;
      const baselineCheckpointId = CheckpointId.make(`cp:${thread.id}:0`);
      checkpoints.push({
        id: baselineCheckpointId,
        threadId,
        scopeId: rootScopeId,
        runId: null,
        nodeId: NodeId.make(`cp-node-${thread.id}-0`),
        parentCheckpointId: null,
        ordinalWithinScope: 0,
        appRunOrdinal: null,
        ref: CheckpointRef.make(
          firstTurn.preTurnRef?.trim() || `refs/kingscode/checkpoints/${thread.id}/baseline`,
        ),
        status: firstTurn.preTurnCommitSha ? "ready" : "missing",
        files: [],
        capturedAt: utcFromMs(firstTurn.startedAtMs),
      });

      let previousCheckpointId: CheckpointId = baselineCheckpointId;
      for (const turn of turns) {
        if (turn.status === "superseded" || turn.turnIndex < 1) continue;
        const cpId = CheckpointId.make(`cp:${thread.id}:${turn.turnIndex}`);
        const runId = RunId.make(turn.id);
        const cpStatus: OrchestrationV2Checkpoint["status"] =
          turn.postTurnCommitSha || turn.preTurnCommitSha
            ? "ready"
            : turn.checkpointStatus === "error" ||
                turn.checkpointStatus === "aborted" ||
                turn.checkpointStatus === "failed"
              ? "error"
              : "missing";
        checkpoints.push({
          id: cpId,
          threadId,
          scopeId: rootScopeId,
          runId,
          nodeId: NodeId.make(`root-${turn.id}`),
          parentCheckpointId: previousCheckpointId,
          ordinalWithinScope: turn.turnIndex,
          appRunOrdinal: turn.turnIndex,
          ref: CheckpointRef.make(
            turn.postTurnRef?.trim() ||
              turn.preTurnRef?.trim() ||
              `refs/kingscode/checkpoints/${thread.id}/${turn.id}`,
          ),
          status: cpStatus,
          files: mapCheckpointFiles(turn.checkpointFiles),
          capturedAt: utcFromMs(turn.finishedAtMs ?? turn.startedAtMs),
        });
        previousCheckpointId = cpId;
        checkpointIdByRunId.set(runId, cpId);
      }
    }
  }

  const runs: OrchestrationV2Run[] = turns.map((turn, idx) => {
    const runId = RunId.make(turn.id);
    return {
      id: runId,
      threadId,
      ordinal: turnOrdinalFor(turn, idx),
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
      checkpointId: checkpointIdByRunId.get(runId) ?? null,
      contextHandoffId: null,
    };
  });

  const turnById = new Map<string, DaemonTurn>(turns.map((t) => [t.id, t]));
  const messages: OrchestrationV2ConversationMessage[] = [];
  const rawItems: Array<OrchestrationV2TurnItem> = [];
  const plansById = new Map<string, OrchestrationV2PlanArtifact>();
  const toolAccumulators = new Map<string, ToolAccumulator>();
  const runtimeRequestsById = new Map<string, OrchestrationV2RuntimeRequest>();
  const approvalItemIndexById = new Map<string, number>();

  const toRunId = (turnId: string | null): RunId | null =>
    turnId && turnById.has(turnId) ? RunId.make(turnId) : turnId ? RunId.make(turnId) : null;

  // Each queue change stores the whole queue, so the latest one is the current queue.
  let latestQueue: ReadonlyArray<DaemonQueuedMessage> = [];

  for (const record of sortedEvents) {
    const evt: DurableEvent = record.event;
    const evtTimestamp = utcFromMs(record.createdAtMs);

    switch (evt.kind) {
      case "user_message": {
        const messageId = MessageId.make(evt.message_id);
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-user-${evt.message_id}`);
        const mappedAttachments = mapDaemonAttachmentsToChat(evt.attachments);
        const decodedContext =
          evt.context_json !== undefined && evt.context_json !== null
            ? decodeMessageContextOption(evt.context_json)
            : Option.none();
        const contextField = Option.isSome(decodedContext) ? { context: decodedContext.value } : {};
        messages.push({
          createdBy: "user",
          creationSource: "user_ui",
          id: messageId,
          threadId,
          runId,
          nodeId,
          role: "user",
          text: evt.text,
          ...contextField,
          attachments: mappedAttachments,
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
          ...contextField,
          attachments: mappedAttachments,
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
        const input = formatRawInputSummary(evt.title, evt.raw_input);
        const acc: ToolAccumulator = {
          callId: evt.call_id,
          turnId: evt.turn_id,
          runId,
          nodeId,
          title: evt.title,
          input,
          inputIsTitle: input === (evt.title || "tool_call"),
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
            if (existing.inputIsTitle) existing.input = evt.title;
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
            inputIsTitle: true,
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
        const rawInput = extractUnredactedRawInput(evt.payload);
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
          ...(rawInput !== undefined ? { rawInput } : {}),
          ...(evt.rule_candidate
            ? {
                ruleCandidate: {
                  toolKind: evt.rule_candidate.toolKind,
                  pattern: evt.rule_candidate.pattern,
                },
              }
            : {}),
          options: approvalOptionsFor(evt.rule_candidate),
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
              ? "acceptAlways"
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

      case "queue_updated":
        latestQueue = evt.queued;
        break;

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
      case "checkpoint_captured":
      case "thread_rolled_back":
        break;
    }
  }

  // Queued follow-ups become queued runs, which the composer's queue panel lists and acts on.
  // The queue only waits on its own while a turn runs; otherwise it is paused (held) until the
  // user resumes it. A message whose turn already started is skipped until the queue update
  // that removes it arrives.
  const isTurnActive = thread.status === "running" || thread.status === "waiting_approval";
  const startedMessageIds = new Set<string>(messages.map((message) => message.id));
  let queuedOrdinal = runs.reduce((max, run) => Math.max(max, run.ordinal), 0);
  let queuePosition = 0;
  for (const queued of latestQueue) {
    const messageId = MessageId.make(queued.messageId ?? `queued-${queued.id}`);
    if (startedMessageIds.has(messageId)) continue;
    const runId = RunId.make(queued.id);
    const queuedAt = utcFromMs(queued.createdAtMs);
    queuedOrdinal += 1;
    queuePosition += 1;
    runs.push({
      id: runId,
      threadId,
      ordinal: queuedOrdinal,
      providerInstanceId: instanceId,
      modelSelection,
      providerThreadId: appThread.activeProviderThreadId,
      userMessageId: messageId,
      rootNodeId: null,
      activeAttemptId: null,
      status: "queued",
      queuePosition,
      queueHeld: !isTurnActive,
      requestedAt: queuedAt,
      startedAt: null,
      completedAt: null,
      checkpointId: null,
      contextHandoffId: null,
    });
    messages.push({
      createdBy: "user",
      creationSource: "user_ui",
      id: messageId,
      threadId,
      runId,
      nodeId: NodeId.make(`node-queued-${queued.id}`),
      role: "user",
      text: queued.text,
      attachments: mapDaemonAttachmentsToChat(queued.attachments),
      streaming: false,
      createdAt: queuedAt,
      updatedAt: queuedAt,
    });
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
    const rawInput = extractUnredactedRawInput(pending.payload);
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
      ...(rawInput !== undefined ? { rawInput } : {}),
      ...(pending.ruleCandidate
        ? {
            ruleCandidate: {
              toolKind: pending.ruleCandidate.toolKind,
              pattern: pending.ruleCandidate.pattern,
            },
          }
        : {}),
      options: approvalOptionsFor(pending.ruleCandidate),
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
  // Settled runs also receive a providerTurn + activeAttemptId so `deriveAvailableRevertTurnCounts`
  // allows rewinding to any completed/interrupted/failed turn.
  const answeringRunIds = new Set<RunId>(
    normalizedItems.flatMap((item) =>
      item.runId !== null && item.type !== "user_message" ? [item.runId] : [],
    ),
  );
  const providerTurns: Array<OrchestrationV2ThreadProjection["providerTurns"][number]> = [];
  const providerThreadIdForTurns =
    resolvedProviderThreadId ?? ProviderThreadId.make(`session-${thread.id}`);
  const presentedRuns = runs.map((run) => {
    const isAnsweredRunning = run.status === "running" && answeringRunIds.has(run.id);
    const isSettled =
      run.status === "completed" || run.status === "interrupted" || run.status === "failed";
    if (!isAnsweredRunning && !isSettled) return run;
    const activeAttemptId = RunAttemptId.make(`attempt-${run.id}`);
    providerTurns.push({
      id: ProviderTurnId.make(`provider-turn-${run.id}`),
      providerThreadId: providerThreadIdForTurns,
      nodeId: NodeId.make(`root-${run.id}`),
      runAttemptId: activeAttemptId,
      nativeTurnRef: null,
      ordinal: run.ordinal,
      status: run.status,
      startedAt: run.startedAt,
      completedAt: run.completedAt,
    });
    return { ...run, activeAttemptId };
  });

  const activeTurnOrdinals = turns.flatMap((turn, idx) =>
    turn.status === "superseded" ? [] : [turnOrdinalFor(turn, idx)],
  );
  const providerThreads: Array<OrchestrationV2ProviderThread> =
    resolvedProviderThreadId === null
      ? []
      : [
          {
            id: resolvedProviderThreadId,
            driver: driverForAgentId(thread.providerAgentId),
            providerInstanceId: instanceId,
            providerSessionId: ProviderSessionId.make(
              thread.providerSessionId || `session-${thread.id}`,
            ),
            appThreadId: threadId,
            ownerNodeId: null,
            nativeThreadRef: null,
            nativeConversationHeadRef: null,
            status:
              thread.status === "running" || thread.status === "waiting_approval"
                ? "active"
                : thread.status === "error"
                  ? "error"
                  : "idle",
            firstRunOrdinal: activeTurnOrdinals.length > 0 ? Math.min(...activeTurnOrdinals) : null,
            lastRunOrdinal: activeTurnOrdinals.length > 0 ? Math.max(...activeTurnOrdinals) : null,
            handoffIds: [],
            forkedFrom: null,
            createdAt,
            updatedAt,
          },
        ];

  return {
    thread: appThread,
    runs: presentedRuns,
    attempts: [],
    nodes: [],
    subagents: [],
    providerSessions: [],
    providerThreads,
    providerTurns,
    runtimeRequests: Array.from(runtimeRequestsById.values()),
    messages,
    plans: Array.from(plansById.values()),
    turnItems: normalizedItems,
    checkpointScopes,
    checkpoints,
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
  const lastOutputLine = login.output
    .trim()
    .split(/[\r\n]+/)
    .at(-1);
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
    if (previous?.output === interaction.output && current?.authorizationUrl === authorizationUrl) {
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
        if (
          login.phase === "running" &&
          statesByInstanceId.get(instanceId)?.phase !== "verifying"
        ) {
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
          (listener) => Effect.sync(() => listenersByInstanceId.get(instanceId)?.delete(listener)),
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
          (listener) => Effect.sync(() => listenersByInstanceId.get(instanceId)?.delete(listener)),
        ),
      ),

    start: ({ instanceId }: ProviderSetupInput) =>
      runDaemonRpc<AgentInstallResult>("agent.install.start", {
        agentId: agentIdForInstanceId(instanceId),
      }).pipe(
        Effect.flatMap(({ install }) => {
          const mapped = recordInstall(instanceId, install);
          return (
            isInstallPhaseRunning(install.phase) ? followInstall(instanceId, install) : Effect.void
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
      connect: Effect.fn("kingsCodeAdapter.connect")(function* (connection: PreparedConnection) {
        const daemonClient = clientOverride ?? getKingsCodeDaemonClient();

        const runDaemonRpc = <T>(method: string, params: unknown = {}): Effect.Effect<T, Error> =>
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
        let cachedKeybindingRules: KeybindingRule[] = [];
        let cachedKeybindings: ResolvedKeybindingsConfig = [];
        let cachedKeybindingIssues: ServerConfigIssue[] = [];
        const probesByAgentId = new Map<string, AgentProbe>();
        const installsByAgentId = new Map<string, AgentInstall>();
        const cachedProjectsById = new Map<string, DaemonProject>();

        const [info, envHealth, settingsRes, uiSettingsRes, keybindingsRes] = yield* Effect.all([
          runDaemonRpc<SystemInfo>("system.info"),
          runDaemonRpc<EnvHealth>("system.env_health", { refresh: false }),
          runDaemonRpc<SystemSettingsGetResult>("system.settings_get"),
          runDaemonRpc<SystemUiSettingsGetResult>("system.ui_settings_get"),
          runDaemonRpc<SystemKeybindingsGetResult>("system.keybindings_get").pipe(
            Effect.catch(() => Effect.succeed<SystemKeybindingsGetResult>({ rules: [] })),
          ),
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
        setCachedKingsCodeEnvHealth(envHealth);
        cachedAppSettings = settingsRes.settings;
        cachedServerSettings = yield* decodeStoredUiServerSettings(uiSettingsRes.settings);
        const compiledInitialKeybindings = compileKeybindingsWithIssues(keybindingsRes.rules);
        cachedKeybindingRules = compiledInitialKeybindings.rules;
        cachedKeybindings = compiledInitialKeybindings.keybindings;
        cachedKeybindingIssues = compiledInitialKeybindings.issues;
        const buildServerConfig = () =>
          mapSystemToServerConfig(
            cachedInfo,
            cachedEnvHealth,
            cachedAppSettings,
            cachedServerSettings,
            probesByAgentId,
            installsByAgentId,
            cachedKeybindings,
            cachedKeybindingIssues,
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
        const emitKeybindingsUpdated = () => {
          latestServerConfig = buildServerConfig();
          const event: ServerConfigStreamEvent = {
            version: 1,
            type: "keybindingsUpdated",
            payload: {
              keybindings: latestServerConfig.keybindings,
              issues: latestServerConfig.issues,
            },
          };
          for (const listener of serverConfigListeners) {
            listener(event);
          }
        };
        const refreshEnvHealth = runDaemonRpc<EnvHealth>("system.env_health", {
          refresh: true,
        }).pipe(
          Effect.map((refreshedHealth) => {
            cachedEnvHealth = refreshedHealth;
            setCachedKingsCodeEnvHealth(refreshedHealth);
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
          if (instanceId === "claude-code") return CLAUDE_AGENT_DRIVER;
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
          if (isNativeClaudeCodeAgent(agent)) {
            return cachedEnvHealth.claude;
          }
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

        // Ref-counts active git watcher subscriptions per workspace directory so
        // `subscribeVcsStatus` and `subscribeVcsBranch` can share one daemon watcher.
        const gitWatcherRefCounts = new Map<string, number>();
        const subscribeGitStatusTopic = (
          cwd: string,
          onStatus: (st: DaemonGitStatusResult) => void,
          onError: (err: Error) => void,
        ): (() => void) => {
          const prevCount = gitWatcherRefCounts.get(cwd) ?? 0;
          gitWatcherRefCounts.set(cwd, prevCount + 1);
          const unlistenTopic = daemonClient.subscribeTopic(`git:${cwd}`, (payload) => {
            onStatus(payload as DaemonGitStatusResult);
          });
          let active = true;
          void daemonClient
            .request<DaemonGitStatusResult>("git.subscribe_status", { cwd })
            .then((initial) => {
              if (active) {
                onStatus(initial);
              }
            })
            .catch((err) => {
              if (active) {
                onError(err instanceof Error ? err : new Error(String(err)));
              }
            });

          return () => {
            active = false;
            unlistenTopic();
            const count = gitWatcherRefCounts.get(cwd) ?? 1;
            if (count <= 1) {
              gitWatcherRefCounts.delete(cwd);
              void daemonClient.request("git.unsubscribe_status", { cwd }).catch(() => undefined);
            } else {
              gitWatcherRefCounts.set(cwd, count - 1);
            }
          };
        };

        const ptyIdByTerminalKey = new Map<string, string>();
        const terminalKey = (threadId: string, terminalId: string) => `${threadId}\0${terminalId}`;
        const createTerminalAttachOrObserveStream = (
          mode: "attach" | "observe",
          input: TerminalAttachInput | TerminalObserveInput,
        ): Stream.Stream<TerminalAttachStreamEvent, Error> =>
          Stream.callback<TerminalAttachStreamEvent, Error>((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                let active = true;
                let activePtyId: string | null = null;
                let activeSubId: number | null = null;
                let unlistenBinary: (() => void) | null = null;
                let unlistenTopic: (() => void) | null = null;
                let creditAccum = 0;
                const utf8Decoder = new TextDecoder("utf-8", { ignoreBOM: true });

                const flushDecoderTail = () => {
                  const tail = utf8Decoder.decode();
                  if (tail.length > 0) {
                    Queue.offerUnsafe(queue, {
                      type: "output",
                      threadId: input.threadId,
                      terminalId: input.terminalId,
                      data: tail,
                    });
                  }
                };

                const rpcMethod = mode === "attach" ? "pty.attach" : "pty.observe";
                const attachInput = input as TerminalAttachInput;
                const rpcParams =
                  mode === "attach"
                    ? {
                        threadId: attachInput.threadId,
                        terminalId: attachInput.terminalId,
                        ...(attachInput.cwd !== undefined ? { cwd: attachInput.cwd } : {}),
                        ...(attachInput.worktreePath !== undefined
                          ? { worktreePath: attachInput.worktreePath }
                          : {}),
                        ...(attachInput.cols !== undefined ? { cols: attachInput.cols } : {}),
                        ...(attachInput.rows !== undefined ? { rows: attachInput.rows } : {}),
                        ...(attachInput.env !== undefined ? { env: attachInput.env } : {}),
                        ...(attachInput.restartIfNotRunning !== undefined
                          ? { restartIfNotRunning: attachInput.restartIfNotRunning }
                          : {}),
                        ...(attachInput.maxHistoryBytes !== undefined
                          ? { maxHistoryBytes: attachInput.maxHistoryBytes }
                          : {}),
                      }
                    : {
                        threadId: input.threadId,
                        terminalId: input.terminalId,
                      };

                void daemonClient
                  .request<PtyAttachResult>(rpcMethod, rpcParams)
                  .then((res) => {
                    if (!active) {
                      void daemonClient
                        .request("pty.detach", {
                          ptyId: res.snapshot.ptyId,
                          subscriberId: res.subscriberId,
                          isAttached: mode === "attach",
                        })
                        .catch(() => undefined);
                      return;
                    }
                    activePtyId = res.snapshot.ptyId;
                    activeSubId = res.subscriberId;
                    ptyIdByTerminalKey.set(
                      terminalKey(input.threadId, input.terminalId),
                      activePtyId,
                    );

                    unlistenTopic = daemonClient.subscribeTopic(
                      `pty_event:${activePtyId}`,
                      (rawEv) => {
                        if (!active) return;
                        const ev = rawEv as PtyLifecycleEvent;
                        switch (ev.kind) {
                          case "restarted":
                            if (ev.snapshot) {
                              Queue.offerUnsafe(queue, {
                                type: "restarted",
                                snapshot: mapDaemonPtySnapshot(ev.snapshot),
                              });
                            }
                            return;
                          case "cleared":
                            Queue.offerUnsafe(queue, {
                              type: "cleared",
                              threadId: ev.threadId,
                              terminalId: ev.terminalId,
                              sequence: ev.sequence,
                            });
                            return;
                          case "exited":
                            flushDecoderTail();
                            Queue.offerUnsafe(queue, {
                              type: "exited",
                              threadId: ev.threadId,
                              terminalId: ev.terminalId,
                              sequence: ev.sequence,
                              exitCode: ev.exitCode ?? null,
                              exitSignal: ev.exitSignal ?? null,
                            });
                            return;
                          case "closed":
                            flushDecoderTail();
                            Queue.offerUnsafe(queue, {
                              type: "closed",
                              threadId: ev.threadId,
                              terminalId: ev.terminalId,
                              sequence: ev.sequence,
                            });
                            return;
                          case "error":
                            Queue.offerUnsafe(queue, {
                              type: "error",
                              threadId: ev.threadId,
                              terminalId: ev.terminalId,
                              sequence: ev.sequence,
                              message: ev.message ?? "Terminal error",
                            });
                            return;
                          case "activity":
                            Queue.offerUnsafe(queue, {
                              type: "activity",
                              threadId: ev.threadId,
                              terminalId: ev.terminalId,
                              sequence: ev.sequence,
                              hasRunningSubprocess: ev.hasRunningSubprocess ?? false,
                              label: ev.label ?? "shell",
                              ...(ev.cols !== undefined ? { cols: ev.cols } : {}),
                              ...(ev.rows !== undefined ? { rows: ev.rows } : {}),
                            });
                            return;
                        }
                      },
                    );

                    unlistenBinary = daemonClient.subscribePtyBinary(activePtyId, (chunk) => {
                      if (!active) return;
                      const decoded = utf8Decoder.decode(chunk, { stream: true });
                      if (decoded.length > 0) {
                        Queue.offerUnsafe(queue, {
                          type: "output",
                          threadId: input.threadId,
                          terminalId: input.terminalId,
                          data: decoded,
                        });
                      }
                      if (mode === "attach") {
                        creditAccum += chunk.byteLength;
                        if (creditAccum >= PTY_CREDIT_HIGH_WATER_BYTES) {
                          const grant = creditAccum;
                          creditAccum = 0;
                          void daemonClient
                            .request("pty.credit", {
                              ptyId: activePtyId,
                              bytes: grant,
                            })
                            .catch(() => undefined);
                        }
                      }
                    });

                    Queue.offerUnsafe(queue, {
                      type: "snapshot",
                      snapshot: mapDaemonPtySnapshot(res.snapshot),
                    });
                  })
                  .catch((err) => {
                    if (active) {
                      Queue.failCauseUnsafe(
                        queue,
                        Cause.fail(err instanceof Error ? err : new Error(String(err))),
                      );
                    }
                  });

                return () => {
                  active = false;
                  unlistenBinary?.();
                  unlistenTopic?.();
                  if (activePtyId !== null && activeSubId !== null) {
                    void daemonClient
                      .request("pty.detach", {
                        ptyId: activePtyId,
                        subscriberId: activeSubId,
                        isAttached: mode === "attach",
                      })
                      .catch(() => undefined);
                  }
                };
              }),
              (cleanup) => Effect.sync(cleanup),
            ),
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

        const prCacheByCwdBranch = new Map<string, VcsStatusRemoteResult["pr"]>();
        const fetchPrStatus = async (
          cwd: string,
          branch: string | null,
          forceRefresh: boolean,
        ): Promise<VcsStatusRemoteResult["pr"]> => {
          if (!branch) {
            prCacheByCwdBranch.set(`${cwd}\0`, null);
            return null;
          }
          try {
            const res = await daemonClient.request<DaemonGitPrStatusResult>("git.pr_status", {
              cwd,
              forceRefresh,
            });
            const mapped = mapDaemonPrStatus(res.pr);
            prCacheByCwdBranch.set(`${cwd}\0${branch}`, mapped);
            return mapped;
          } catch {
            return null;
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
            projectRootPath: cachedProjectsById.get(res.thread.projectId)?.rootPath,
          });
        };

        /**
         * Starts a new thread (or reuses one) and sends its first message: the composer's path for
         * the first message of a new thread. Supports local root, managed worktree, and existing worktree.
         */
        const launchThread = async (
          input: OrchestrationV2ThreadLaunchInput,
        ): Promise<OrchestrationV2ThreadLaunchResult> => {
          let threadId = input.threadId;
          let resumed = false;
          if (threadId !== undefined && input.reuseExistingThread === true) {
            resumed = await daemonClient.request("thread.get", { threadId }).then(
              () => true,
              () => false,
            );
          }
          if (!resumed) {
            const strategy = input.workspaceStrategy;
            const createParams: Record<string, unknown> = {
              ...(threadId === undefined ? {} : { id: threadId }),
              projectId: input.projectId,
              title: input.title,
              providerAgentId: agentIdForInstanceId(input.modelSelection.instanceId),
              model: input.modelSelection.model,
              workspaceMode: strategy.type === "root" ? "local" : "worktree",
              ...(strategy.branch ? { branch: strategy.branch } : {}),
              // Names the thread's own folder when it starts in "No project".
              ...(input.initialMessage?.text ? { initialMessage: input.initialMessage.text } : {}),
            };
            if (strategy.type === "worktree") {
              createParams.baseRef = strategy.baseRef;
              if (strategy.startFromOrigin !== undefined) {
                createParams.startFromOrigin = strategy.startFromOrigin;
              }
            } else if (strategy.type === "existing_worktree") {
              createParams.worktreePath = strategy.worktreePath;
            }
            const created = await daemonClient.request<ThreadCreateResult>(
              "thread.create",
              createParams,
            );
            threadId = ThreadId.make(created.thread.id);
          }
          if (threadId === undefined) {
            throw new Error("The KingsCode daemon did not return a thread id.");
          }
          if (input.initialMessage !== undefined) {
            const configValues = configValuesFromSelections(input.modelSelection.options);
            const daemonAttachments = mapChatAttachmentsToDaemon(input.initialMessage.attachments);
            const contextPayload = buildSendContextPayload(
              input.initialMessage.text,
              input.initialMessage.context,
            );
            await daemonClient.request("turn.send", {
              threadId,
              text: input.initialMessage.text,
              ...(daemonAttachments.length > 0 ? { attachments: daemonAttachments } : {}),
              ...(input.initialMessage.messageId === undefined
                ? {}
                : { messageId: input.initialMessage.messageId }),
              model: input.modelSelection.model,
              ...(configValues.length > 0 ? { configValues } : {}),
              ...contextPayload,
            } satisfies TurnSendParams);
          }
          return { threadId, projection: await fetchThreadProjection(threadId), resumed };
        };

        const dispatchCommand = async (
          cmd: OrchestrationV2Command,
        ): Promise<{ sequence: number }> => {
          switch (cmd.type) {
            case "thread.create": {
              const created = await daemonClient.request<ThreadCreateResult>("thread.create", {
                id: cmd.threadId,
                projectId: cmd.projectId,
                title: cmd.title,
                providerAgentId: agentIdForInstanceId(cmd.modelSelection.instanceId),
                model: cmd.modelSelection.model,
                workspaceMode: cmd.worktreePath ? "worktree" : "local",
                ...(cmd.branch ? { branch: cmd.branch } : {}),
                ...(cmd.worktreePath ? { worktreePath: cmd.worktreePath } : {}),
              });
              return { sequence: created.thread.lastSeq };
            }
            case "thread.metadata.update": {
              if (cmd.title !== undefined) {
                await daemonClient.request("thread.rename", {
                  threadId: cmd.threadId,
                  title: cmd.title,
                });
                return { sequence: 0 };
              }
              if (
                cmd.branch !== undefined ||
                cmd.worktreePath !== undefined ||
                cmd.linkedPullRequest !== undefined ||
                cmd.regenerateTitle !== undefined ||
                cmd.limitRecovery !== undefined
              ) {
                throw new Error("Updating that thread metadata isn't available in KingsCode yet.");
              }
              return { sequence: 0 };
            }
            case "thread.model-selection.set": {
              await daemonClient.request("thread.update_model", {
                threadId: cmd.threadId,
                model: cmd.modelSelection.model,
                providerAgentId: agentIdForInstanceId(cmd.modelSelection.instanceId),
              });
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
              const daemonAttachments = mapChatAttachmentsToDaemon(cmd.attachments);
              const contextPayload = buildSendContextPayload(cmd.text, cmd.context);
              await daemonClient.request(daemonMethodForDispatch(cmd), {
                threadId: cmd.threadId,
                text: cmd.text,
                ...(daemonAttachments.length > 0 ? { attachments: daemonAttachments } : {}),
                // The UI shows its own copy under this id until the stored message replaces it.
                messageId: cmd.messageId,
                ...(cmd.modelSelection?.model ? { model: cmd.modelSelection.model } : {}),
                ...(configValues.length > 0 ? { configValues } : {}),
                ...contextPayload,
              } satisfies TurnSendParams);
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
            // UI-local read watermarks and mode toggles have no server store yet; keep quiet.
            case "thread.visit":
            case "thread.mark-unread":
            case "thread.runtime-mode.set":
            case "thread.interaction-mode.set":
              return { sequence: 0 };
            case "thread.settle":
            case "thread.auto-settle":
            case "thread.unsettle":
            case "thread.auto-settle.set":
              throw new Error("Settling threads isn't available in KingsCode yet.");
            case "thread.snooze":
            case "thread.unsnooze":
              throw new Error("Snoozing threads isn't available in KingsCode yet.");
            case "thread.pin":
            case "thread.unpin":
            case "thread.pin.reorder":
            case "thread.active.reorder":
              throw new Error("Pinning and reordering threads isn't available in KingsCode yet.");
            case "thread.tag.set":
              throw new Error("Thread tags aren't available in KingsCode yet.");
            case "thread.fork":
            case "thread.merge_back":
              throw new Error("Forking threads isn't available in KingsCode yet.");
            case "checkpoint.rollback": {
              let targetTurnIndex = parseCheckpointTurnIndex(cmd.checkpointId);
              if (targetTurnIndex === null) {
                const projection = await fetchThreadProjection(cmd.threadId);
                const matched = projection.checkpoints.find((cp) => cp.id === cmd.checkpointId);
                if (!matched) {
                  throw new Error(`Checkpoint ${cmd.checkpointId} is unavailable for rollback.`);
                }
                targetTurnIndex = matched.appRunOrdinal ?? matched.ordinalWithinScope;
              }
              const restoreFiles = cmd.restoreFiles !== false;
              const overrides = consumeRollbackConfirmationOverride(cmd.commandId);
              const result = await daemonClient.request<TurnRollbackResult>("turn.rollback", {
                threadId: cmd.threadId,
                targetTurnIndex,
                restoreFiles,
                restoreIndex: restoreFiles,
                ...(overrides?.allowLargeDelete ? { allowLargeDelete: true } : {}),
                ...(overrides?.allowWithoutSafetySnapshot
                  ? { allowWithoutSafetySnapshot: true }
                  : {}),
              } satisfies TurnRollbackParams);
              if (result.status === "needs_confirmation") {
                const reason = result.confirmationReason?.trim() || "confirmation required";
                const detail = result.warning?.trim();
                const affectedCount = result.affectedPaths.length;
                const pathsSuffix =
                  affectedCount > 0
                    ? ` (${affectedCount} affected path${affectedCount === 1 ? "" : "s"})`
                    : "";
                const message = detail
                  ? `Rollback requires confirmation (${reason}): ${detail}${pathsSuffix}`
                  : `Rollback requires confirmation (${reason})${pathsSuffix}.`;
                throw new RollbackConfirmationRequiredError(message, {
                  reason: result.confirmationReason ?? "unknown",
                  warning: result.warning,
                  affectedPaths: result.affectedPaths,
                });
              }
              if (result.headDrifted && result.warning) {
                console.warn(
                  `[kingsCodeAdapter] Rollback completed with HEAD drift warning: ${result.warning}`,
                );
              }
              return { sequence: 0 };
            }
            // On an idle thread these start the message; during a turn they steer it.
            case "queue.resume": {
              await daemonClient.request("turn.queue_start", {
                threadId: cmd.threadId,
              } satisfies TurnQueueStartParams);
              return { sequence: 0 };
            }
            case "queued-run.start": {
              await daemonClient.request("turn.queue_start", {
                threadId: cmd.threadId,
                queuedMessageId: cmd.runId,
              } satisfies TurnQueueStartParams);
              return { sequence: 0 };
            }
            case "queued-message.promote-to-steer": {
              await daemonClient.request("turn.queue_start", {
                threadId: cmd.threadId,
                queuedMessageId: cmd.queuedRunId,
              } satisfies TurnQueueStartParams);
              return { sequence: 0 };
            }
            case "queued-run.reorder": {
              await daemonClient.request("turn.queue_reorder", {
                threadId: cmd.threadId,
                queuedMessageId: cmd.runId,
                ...(cmd.beforeRunId !== null ? { beforeQueuedMessageId: cmd.beforeRunId } : {}),
              } satisfies TurnQueueReorderParams);
              return { sequence: 0 };
            }
            case "queued-run.cancel": {
              await daemonClient.request("turn.queue_cancel", {
                threadId: cmd.threadId,
                queuedMessageId: cmd.runId,
              } satisfies TurnQueueCancelParams);
              return { sequence: 0 };
            }
            case "queued-run.edit": {
              const contextPayload = buildSendContextPayload(cmd.text, cmd.context);
              await daemonClient.request("turn.queue_edit", {
                threadId: cmd.threadId,
                queuedMessageId: cmd.runId,
                text: cmd.text,
                ...(cmd.attachments !== undefined
                  ? { attachments: mapChatAttachmentsToDaemon(cmd.attachments) }
                  : {}),
                ...contextPayload,
              } satisfies TurnQueueEditParams);
              return { sequence: 0 };
            }
            case "thread.pull-request.link":
            case "thread.pull-request.unlink":
            case "thread.pull-request-link.sync":
            case "thread.pull-request.watch":
            case "thread.pull-request.sync":
              throw new Error("Pull request linking isn't available in KingsCode yet.");
            case "thread.issue.link":
            case "thread.issue.unlink":
              throw new Error("Issue linking isn't available in KingsCode yet.");
            case "provider.switch":
            case "provider-session.detach":
              throw new Error("Switching provider sessions isn't available in KingsCode yet.");
            case "thread.user-input.dismiss":
              throw new Error("Dismissing user input prompts isn't available in KingsCode yet.");
            case "subagent.stop":
            case "delegated_task.request":
            case "delegated_task.wake-policy":
            case "delegated_task.completion-delivery.acknowledge":
            case "delegated_task.completion-delivery.dispose":
            case "thread.created.record":
              throw new Error("Subagent task management isn't available in KingsCode yet.");
            case "thread.guest-share.close":
            case "thread.guest-message.dismiss":
              throw new Error("Guest sharing isn't available in KingsCode yet.");
            default:
              throw new Error(
                `${(cmd as { readonly type?: string }).type ?? "Command"} isn't available in KingsCode yet.`,
              );
          }
        };

        const shellProjectListeners = new Set<(project: DaemonProject) => void>();
        const emitShellProjectUpdated = (project: DaemonProject) => {
          for (const listener of shellProjectListeners) {
            listener(project);
          }
        };

        const createShellStream = (): Stream.Stream<OrchestrationV2ShellStreamItem, Error> =>
          Stream.callback<OrchestrationV2ShellStreamItem, Error>((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                let shellSeq = 0;
                const projectListener = (project: DaemonProject) => {
                  shellSeq += 1;
                  Queue.offerUnsafe(queue, {
                    kind: "project.updated",
                    sequence: shellSeq,
                    project: mapProjectToShell(project),
                  });
                };
                shellProjectListeners.add(projectListener);
                const unsubscribeGlobal = daemonClient.subscribeGlobalThreads({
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
                return () => {
                  shellProjectListeners.delete(projectListener);
                  unsubscribeGlobal();
                };
              }),
              (cleanup) => Effect.sync(cleanup),
            ),
          );

        const liveThreadProjections = new Map<
          string,
          {
            readonly projection: OrchestrationV2ThreadProjection;
            readonly snapshotSequence: number;
          }
        >();
        const liveThreadStreamCounts = new Map<string, number>();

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
                liveThreadStreamCounts.set(
                  threadId,
                  (liveThreadStreamCounts.get(threadId) ?? 0) + 1,
                );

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
                    projectRootPath: cachedProjectsById.get(currentThread.projectId)?.rootPath,
                  });
                  const snapshotSequence = ++streamSeq;
                  liveThreadProjections.set(threadId, {
                    projection,
                    snapshotSequence: Math.max(
                      0,
                      Math.trunc(currentThread.lastSeq),
                      snapshotSequence,
                    ),
                  });
                  Queue.offerUnsafe(queue, {
                    kind: "snapshot",
                    snapshotSequence,
                    projection,
                  });
                  if (markSynchronized) {
                    Queue.offerUnsafe(queue, { kind: "synchronized" });
                  }
                };

                const unsubscribeThread = daemonClient.subscribeThread(threadId, {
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
                          checkpointStatus: null,
                          checkpointWarning: null,
                          checkpointFiles: [],
                        });
                      }
                    } else if (event.kind === "checkpoint_captured") {
                      currentTurns = currentTurns.map((t) => {
                        if (t.id !== event.turn_id) return t;
                        if (event.stage === "pre") {
                          return {
                            ...t,
                            preTurnCommitSha: event.commit_sha ?? t.preTurnCommitSha,
                            preTurnRef: event.ref_name ?? t.preTurnRef,
                            checkpointStatus:
                              event.warning && !event.commit_sha ? "error" : t.checkpointStatus,
                            checkpointWarning: event.warning ?? t.checkpointWarning,
                          };
                        }
                        return {
                          ...t,
                          postTurnCommitSha: event.commit_sha ?? t.postTurnCommitSha,
                          postTurnRef: event.ref_name ?? t.postTurnRef,
                          checkpointFiles: event.files,
                          checkpointStatus: event.commit_sha
                            ? "captured"
                            : event.warning
                              ? "error"
                              : t.checkpointStatus,
                          checkpointWarning: event.warning ?? t.checkpointWarning,
                        };
                      });
                    } else if (event.kind === "thread_rolled_back") {
                      const supersededSet = new Set(event.superseded_turn_ids);
                      currentTurns = currentTurns.map((t) =>
                        supersededSet.has(t.id) || t.turnIndex > event.target_turn_index
                          ? { ...t, status: "superseded" }
                          : t,
                      );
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
                      currentInFlight = {
                        messages: [],
                        pendingApprovals: currentInFlight.pendingApprovals,
                      };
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
                return () => {
                  const remaining = (liveThreadStreamCounts.get(threadId) ?? 1) - 1;
                  if (remaining <= 0) {
                    liveThreadStreamCounts.delete(threadId);
                    liveThreadProjections.delete(threadId);
                  } else {
                    liveThreadStreamCounts.set(threadId, remaining);
                  }
                  unsubscribeThread();
                };
              }),
              (cleanup) => Effect.sync(cleanup),
            ),
          );

        const loadThreadProjectionForSearch = async (
          threadId: string,
        ): Promise<{
          readonly projection: OrchestrationV2ThreadProjection;
          readonly snapshotSequence: number;
        }> => {
          const cached = liveThreadProjections.get(threadId);
          if (cached) {
            return cached;
          }
          const threadRes = await daemonClient.request<ThreadGetResult>("thread.get", {
            threadId,
          });
          let subRes: ThreadSubscribeResult | null = null;
          try {
            subRes = await daemonClient.request<ThreadSubscribeResult>("thread.subscribe", {
              threadId,
              afterSeq: 0,
            });
          } catch {
            subRes = null;
          } finally {
            if (subRes !== null && !liveThreadStreamCounts.has(threadId)) {
              await daemonClient.request("thread.unsubscribe", { threadId }).catch(() => undefined);
            }
          }
          const sourceThread = subRes?.thread ?? threadRes.thread;
          const projection = buildThreadProjection({
            thread: sourceThread,
            turns: subRes?.turns ?? threadRes.turns,
            events: subRes?.events ?? [],
            inFlight: subRes?.inFlight ?? {
              messages: [],
              pendingApprovals: threadRes.pendingApprovals,
            },
            projectRootPath: cachedProjectsById.get(sourceThread.projectId)?.rootPath,
          });
          return {
            projection,
            snapshotSequence: Math.max(0, Math.trunc(sourceThread.lastSeq)),
          };
        };

        const searchSingleThread = async (
          input: OrchestrationV2SearchThreadInput,
        ): Promise<OrchestrationV2SearchThreadResult> => {
          const query = input.query.trim();
          const { projection, snapshotSequence } = await loadThreadProjectionForSearch(
            input.threadId,
          );
          const cwd =
            projection.thread.worktreePath ??
            cachedProjectsById.get(projection.thread.projectId)?.rootPath ??
            undefined;
          const skills = input.skills ?? [];
          const allMatches: Array<{
            readonly entryId: string;
            readonly runId: RunId | null;
            readonly occurrence: number;
          }> = [];
          const allNavigation: Array<{
            readonly entryId: string;
            readonly runId: RunId | null;
            readonly startIndex: number;
            readonly count: number;
          }> = [];

          if (query.length > 0) {
            for (const projected of projection.visibleTurnItems) {
              const { item } = projected;
              let entryId: string | null = null;
              let segments: readonly string[] | null = null;
              if (item.type === "user_message") {
                entryId = item.messageId;
                segments = searchableMessageSegments(
                  {
                    role: "user",
                    text: item.text,
                    streaming: false,
                    ...(item.context ? { context: item.context } : {}),
                  },
                  cwd,
                  skills,
                  input.theme,
                );
              } else if (item.type === "assistant_message") {
                entryId = item.messageId;
                segments = searchableMessageSegments(
                  {
                    role: "assistant",
                    text: item.text,
                    streaming: item.streaming,
                  },
                  cwd,
                  skills,
                  input.theme,
                );
              } else if (item.type === "proposed_plan") {
                entryId = item.id;
                segments = searchablePlanSegments(item.markdown, cwd, input.theme);
              }

              if (!entryId || !segments || segments.length === 0) {
                continue;
              }

              const startIndex = allMatches.length;
              let occurrence = 0;
              for (const segment of segments) {
                for (const _offset of findThreadSearchOccurrences(segment, query)) {
                  allMatches.push({
                    entryId,
                    runId: item.runId,
                    occurrence,
                  });
                  occurrence += 1;
                }
              }
              if (occurrence > 0) {
                allNavigation.push({
                  entryId,
                  runId: item.runId,
                  startIndex,
                  count: occurrence,
                });
              }
            }
          }

          const totalMatches = allMatches.length;
          let activeIndex = 0;
          if (totalMatches > 0) {
            let baseIndex = 0;
            if (input.start !== undefined) {
              const exactIdx = allMatches.findIndex(
                (m) =>
                  m.entryId === input.start!.entryId && m.occurrence === input.start!.occurrence,
              );
              if (exactIdx !== -1) {
                baseIndex = exactIdx;
              } else {
                const entryIdx = allMatches.findIndex((m) => m.entryId === input.start!.entryId);
                baseIndex = entryIdx !== -1 ? entryIdx : 0;
              }
            } else if (input.index !== undefined) {
              baseIndex = Math.trunc(input.index);
            }
            const offset = input.offset !== undefined ? Math.trunc(input.offset) : 0;
            activeIndex = (((baseIndex + offset) % totalMatches) + totalMatches) % totalMatches;
          }

          let navigation = allNavigation;
          if (allNavigation.length > 17) {
            let activeNavIdx = allNavigation.findIndex(
              (nav) => activeIndex >= nav.startIndex && activeIndex < nav.startIndex + nav.count,
            );
            if (activeNavIdx === -1) activeNavIdx = 0;
            let startNav = Math.max(0, activeNavIdx - 8);
            if (startNav + 17 > allNavigation.length) {
              startNav = Math.max(0, allNavigation.length - 17);
            }
            navigation = allNavigation.slice(startNav, startNav + 17);
          }

          return {
            complete: true,
            snapshotSequence,
            totalMatches,
            activeIndex,
            match: allMatches[activeIndex] ?? null,
            navigation,
          };
        };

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
            case WS_METHODS.serverGetUsageSummary: {
              const input = payload as UsageSummaryInput;
              return runDaemonRpc<DaemonUsageSummary>(
                "usage.summary",
                usageSummaryParams(input, cachedServerSettings),
              ).pipe(Effect.flatMap((summary) => decodeUsageSummary(summary, input)));
            }
            case WS_METHODS.serverRefreshUsageRates:
              return runDaemonRpc<DaemonUsagePricing>("usage.refresh_rates").pipe(
                Effect.map((pricing): UsagePricing => pricing as UsagePricing),
              );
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
            case WS_METHODS.serverUpsertKeybinding: {
              const input = payload as ServerUpsertKeybindingInput;
              const nextRule: KeybindingRule = {
                key: input.key,
                command: input.command,
                ...(input.when !== undefined ? { when: input.when } : {}),
              };
              if (!compileResolvedKeybindingRule(nextRule)) {
                return Effect.fail(new Error("Invalid keybinding shortcut or when condition."));
              }
              const replaceTarget = input.replace;
              const nextRules = [
                ...cachedKeybindingRules.filter((rule) => {
                  if (replaceTarget && matchesKeybindingTarget(rule, replaceTarget)) {
                    return false;
                  }
                  if (
                    matchesKeybindingTarget(rule, nextRule) ||
                    sameCommandAndWhen(rule, nextRule)
                  ) {
                    return false;
                  }
                  return true;
                }),
                nextRule,
              ].slice(-MAX_KEYBINDINGS_COUNT);
              return runDaemonRpc<SystemKeybindingsSetResult>("system.keybindings_set", {
                rules: nextRules as unknown as Array<JsonValue>,
              } satisfies SystemKeybindingsSetParams).pipe(
                Effect.map((saved): ServerUpsertKeybindingResult => {
                  const compiled = compileKeybindingsWithIssues(saved.rules);
                  cachedKeybindingRules = compiled.rules;
                  cachedKeybindings = compiled.keybindings;
                  cachedKeybindingIssues = compiled.issues;
                  emitKeybindingsUpdated();
                  return {
                    keybindings: compiled.keybindings,
                    issues: compiled.issues,
                  };
                }),
              );
            }
            case WS_METHODS.serverRemoveKeybinding: {
              const input = payload as ServerRemoveKeybindingInput;
              const nextRules = cachedKeybindingRules.filter(
                (rule) => !matchesKeybindingTarget(rule, input),
              );
              return runDaemonRpc<SystemKeybindingsSetResult>("system.keybindings_set", {
                rules: nextRules as unknown as Array<JsonValue>,
              } satisfies SystemKeybindingsSetParams).pipe(
                Effect.map((saved): ServerRemoveKeybindingResult => {
                  const compiled = compileKeybindingsWithIssues(saved.rules);
                  cachedKeybindingRules = compiled.rules;
                  cachedKeybindings = compiled.keybindings;
                  cachedKeybindingIssues = compiled.issues;
                  emitKeybindingsUpdated();
                  return {
                    keybindings: compiled.keybindings,
                    issues: compiled.issues,
                  };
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
            case WS_METHODS.projectsEnsureScratch:
              return runDaemonRpc<DaemonProjectEnsureScratchResult>(
                "project.ensure_scratch",
                {},
              ).pipe(
                Effect.map((res): ProjectEnsureScratchResult => {
                  cachedProjectsById.set(res.project.id, res.project);
                  emitShellProjectUpdated(res.project);
                  return { projectId: ProjectId.make(res.project.id) };
                }),
              );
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
            case ORCHESTRATION_V2_WS_METHODS.getTurnDiff: {
              const input = payload as OrchestrationGetTurnDiffInput;
              return runDaemonRpc<DaemonGitTurnDiffResult>("git.turn_diff", {
                threadId: input.threadId,
                fromTurnIndex: input.fromTurnCount,
                toTurnIndex: input.toTurnCount,
                ...(input.ignoreWhitespace !== undefined
                  ? { ignoreWhitespace: input.ignoreWhitespace }
                  : {}),
              }).pipe(
                Effect.map((res): OrchestrationGetTurnDiffResult => ({
                  threadId: ThreadId.make(res.threadId),
                  fromTurnCount: res.fromTurnIndex,
                  toTurnCount: res.toTurnIndex,
                  diff: res.diff,
                })),
              );
            }
            case ORCHESTRATION_V2_WS_METHODS.getFullThreadDiff: {
              const input = payload as OrchestrationGetFullThreadDiffInput;
              return runDaemonRpc<DaemonGitTurnDiffResult>("git.turn_diff", {
                threadId: input.threadId,
                fromTurnIndex: 0,
                toTurnIndex: input.toTurnCount,
                ...(input.ignoreWhitespace !== undefined
                  ? { ignoreWhitespace: input.ignoreWhitespace }
                  : {}),
              }).pipe(
                Effect.map((res): OrchestrationGetFullThreadDiffResult => ({
                  threadId: ThreadId.make(res.threadId),
                  fromTurnCount: 0,
                  toTurnCount: res.toTurnIndex,
                  diff: res.diff,
                })),
              );
            }
            case ORCHESTRATION_V2_WS_METHODS.getArchivedShellSnapshot:
              return Effect.all([
                runDaemonRpc<ProjectListResult>("project.list"),
                runDaemonRpc<ThreadListResult>("thread.list", { includeArchived: true }),
              ]).pipe(
                Effect.map(([projectList, threadList]): OrchestrationV2ArchivedShellSnapshot => {
                  for (const project of projectList.projects) {
                    cachedProjectsById.set(project.id, project);
                  }
                  return {
                    schemaVersion: 1,
                    snapshotSequence: Date.now(),
                    projects: projectList.projects.map(mapProjectToShell),
                    threads: threadList.threads
                      .filter((thread) => thread.archived)
                      .map((thread) =>
                        mapThreadToShell(thread, thread.status === "waiting_approval" ? 1 : 0),
                      ),
                  };
                }),
              );
            case ORCHESTRATION_V2_WS_METHODS.getWorktreeThreadIds: {
              const input = payload as OrchestrationV2GetWorktreeThreadIdsInput;
              return runDaemonRpc<ThreadWorktreeOccupantsResult>("thread.worktree_occupants", {
                worktreePath: input.worktreePath,
              }).pipe(
                Effect.map((res): OrchestrationV2WorktreeThreadIds => ({
                  threadIds: res.threadIds.map(ThreadId.make),
                })),
              );
            }
            case ORCHESTRATION_V2_WS_METHODS.launchThread:
              return Effect.tryPromise({
                try: () => launchThread(payload as OrchestrationV2ThreadLaunchInput),
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            case ORCHESTRATION_V2_WS_METHODS.searchThreads: {
              const input = payload as OrchestrationV2SearchThreadsInput;
              return runDaemonRpc<ThreadSearchMessagesResult>("thread.search_messages", {
                query: input.query,
                projectIds: input.projectIds ? [...input.projectIds] : null,
                limit: input.limit ?? null,
                titlesOnly: input.titlesOnly ?? null,
              } satisfies ThreadSearchMessagesParams).pipe(
                Effect.map((res): OrchestrationV2SearchThreadsResult => {
                  const matches: OrchestrationThreadSearchMatch[] = res.matches.map((match) => ({
                    threadId: ThreadId.make(match.threadId),
                    projectId: ProjectId.make(match.projectId),
                    source: match.source === "assistant" ? "assistant" : "user",
                    snippet: match.snippet.slice(0, 240),
                    messageCreatedAt: isoFromMs(match.createdAtMs),
                    hits: match.hits,
                    ...(match.messageId ? { messageId: MessageId.make(match.messageId) } : {}),
                  }));
                  const threads = res.threads.map((thread) =>
                    mapThreadToShell(thread, thread.status === "waiting_approval" ? 1 : 0),
                  );
                  return { matches, threads };
                }),
              );
            }
            case ORCHESTRATION_V2_WS_METHODS.searchThread:
              return Effect.tryPromise({
                try: () => searchSingleThread(payload as OrchestrationV2SearchThreadInput),
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            case ORCHESTRATION_V2_WS_METHODS.searchThreadStream:
              return Stream.fromEffect(
                Effect.tryPromise({
                  try: () => searchSingleThread(payload as OrchestrationV2SearchThreadInput),
                  catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
                }),
              );
            case WS_METHODS.projectsListEntries: {
              const input = payload as ProjectListEntriesInput;
              return runDaemonRpc<DaemonWorkspaceListEntriesResult>("workspace.list_entries", {
                cwd: input.cwd,
                ...(input.directoryPath !== undefined
                  ? { directoryPath: input.directoryPath }
                  : {}),
              }).pipe(
                Effect.map((res): ProjectListEntriesResult => ({
                  entries: res.entries.map((e) => ({
                    path: e.path,
                    kind: e.kind as "file" | "directory",
                    ignored: e.ignored,
                  })),
                  truncated: res.truncated,
                })),
              );
            }
            case WS_METHODS.projectsReadFile: {
              const input = payload as ProjectReadFileInput;
              return runDaemonRpc<DaemonWorkspaceReadFileResult>("workspace.read_file", {
                cwd: input.cwd,
                relativePath: input.relativePath,
                ...(input.allowMissing !== undefined ? { allowMissing: input.allowMissing } : {}),
              }).pipe(
                Effect.map((res): ProjectReadFileResult => ({
                  relativePath: res.relativePath,
                  contents: res.contents,
                  byteLength: res.byteLength,
                  truncated: res.truncated,
                  exists: res.exists,
                })),
              );
            }
            case WS_METHODS.projectsWriteFile: {
              const input = payload as ProjectWriteFileInput;
              return runDaemonRpc<DaemonWorkspaceWriteFileResult>("workspace.write_file", {
                cwd: input.cwd,
                relativePath: input.relativePath,
                contents: input.contents,
              }).pipe(
                Effect.map((res): ProjectWriteFileResult => ({
                  relativePath: res.relativePath,
                })),
              );
            }
            case WS_METHODS.projectsSearchEntries: {
              const input = payload as ProjectSearchEntriesInput;
              return runDaemonRpc<DaemonWorkspaceSearchEntriesResult>("workspace.search_entries", {
                cwd: input.cwd,
                query: input.query,
                limit: input.limit,
                ...(input.kind !== undefined ? { kind: input.kind } : {}),
                ...(input.imageOnly !== undefined ? { imageOnly: input.imageOnly } : {}),
              }).pipe(
                Effect.map((res): ProjectSearchEntriesResult => ({
                  entries: res.entries.map((e) => ({
                    path: e.path,
                    kind: e.kind as "file" | "directory",
                    ignored: e.ignored,
                  })),
                  truncated: res.truncated,
                })),
              );
            }
            case WS_METHODS.projectsSearchContents: {
              const input = payload as ProjectSearchContentsInput;
              return runDaemonRpc<DaemonWorkspaceSearchContentsResult>(
                "workspace.search_contents",
                {
                  cwd: input.cwd,
                  query: input.query,
                  limit: input.limit,
                  caseSensitive: input.caseSensitive,
                  wholeWord: input.wholeWord,
                  useRegex: input.useRegex,
                },
              ).pipe(
                Effect.map((res): ProjectSearchContentsResult => ({
                  matches: res.matches.map((m) => ({
                    path: m.path,
                    lineNumber: m.lineNumber,
                    lineContent: m.lineContent,
                    matchRanges: m.matchRanges.map((r) => ({ start: r.start, end: r.end })),
                  })),
                  truncated: res.truncated,
                  ...(res.regexFallbackError !== undefined && res.regexFallbackError !== null
                    ? { regexFallbackError: res.regexFallbackError }
                    : {}),
                })),
              );
            }
            case WS_METHODS.projectsListIgnoredFiles: {
              const input = payload as ProjectListIgnoredFilesInput;
              return runDaemonRpc<DaemonWorkspaceListIgnoredResult>(
                "workspace.list_ignored_files",
                {
                  cwd: input.cwd,
                  ...(input.query !== undefined ? { query: input.query } : {}),
                },
              ).pipe(
                Effect.map((res): ProjectListIgnoredFilesResult => ({
                  files: res.files.map((f) => ({ path: f.path, byteLength: f.byteLength })),
                  truncated: res.truncated,
                })),
              );
            }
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
            case WS_METHODS.filesystemGetMetadata: {
              const input = payload as FilesystemGetMetadataInput;
              return runDaemonRpc<DaemonWorkspaceGetMetadataResult>("workspace.get_metadata", {
                paths: [...input.paths],
              }).pipe(
                Effect.map((res): FilesystemGetMetadataResult => ({
                  entries: res.entries.map((entry) =>
                    entry === null
                      ? null
                      : {
                          kind: entry.kind as "file" | "directory" | "other",
                          ...(entry.byteLength !== undefined && entry.byteLength !== null
                            ? { byteLength: entry.byteLength }
                            : {}),
                          ...(entry.mimeType !== undefined && entry.mimeType !== null
                            ? { mimeType: entry.mimeType }
                            : {}),
                        },
                  ),
                })),
              );
            }
            case WS_METHODS.vcsListRefs: {
              const input = payload as VcsListRefsInput;
              return runDaemonRpc<DaemonGitListRefsResult>("git.list_refs", {
                cwd: input.cwd,
                ...(input.query !== undefined ? { query: input.query } : {}),
                ...(input.cursor !== undefined ? { cursor: input.cursor } : {}),
                ...(input.includeMatchingRemoteRefs !== undefined
                  ? { includeMatchingRemoteRefs: input.includeMatchingRemoteRefs }
                  : {}),
                ...(input.refKind !== undefined ? { refKind: input.refKind } : {}),
                ...(input.limit !== undefined ? { limit: input.limit } : {}),
              }).pipe(Effect.map(mapDaemonGitListRefs));
            }
            case WS_METHODS.vcsRefreshStatus: {
              const input = payload as VcsStatusInput & { readonly localOnly?: boolean };
              return Effect.tryPromise({
                try: async () => {
                  const st = await daemonClient.request<DaemonGitStatusResult>("git.status", {
                    cwd: input.cwd,
                  });
                  const cachedPr =
                    prCacheByCwdBranch.get(`${input.cwd}\0${st.refName ?? ""}`) ?? null;
                  const pr =
                    !input.localOnly && st.isRepo && st.refName
                      ? await fetchPrStatus(input.cwd, st.refName, true)
                      : cachedPr;
                  return {
                    ...mapDaemonGitStatusToRefreshResult(st),
                    pr,
                  };
                },
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            }
            case WS_METHODS.subscribeVcsStatus: {
              const input = payload as VcsStatusSubscriptionInput;
              return Stream.callback<VcsStatusStreamEvent, Error>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    let active = true;
                    let latestStatus: DaemonGitStatusResult | null = null;
                    let lastQueriedBranch: string | null | undefined = undefined;
                    const unsubscribeTopic = subscribeGitStatusTopic(
                      input.cwd,
                      (st) => {
                        latestStatus = st;
                        const branch = st.isRepo ? st.refName : null;
                        const cachedPr =
                          branch !== null
                            ? (prCacheByCwdBranch.get(`${input.cwd}\0${branch}`) ?? null)
                            : null;
                        Queue.offerUnsafe(queue, {
                          _tag: "snapshot",
                          local: mapDaemonGitStatusToLocal(st),
                          remote: {
                            ...mapDaemonGitStatusToRemote(st),
                            pr: cachedPr,
                          },
                        });
                        if (input.includeRemote !== false && branch !== lastQueriedBranch) {
                          lastQueriedBranch = branch;
                          if (branch !== null) {
                            void fetchPrStatus(input.cwd, branch, false).then((pr) => {
                              if (!active || !latestStatus || latestStatus.refName !== branch) {
                                return;
                              }
                              Queue.offerUnsafe(queue, {
                                _tag: "remoteUpdated",
                                remote: {
                                  ...mapDaemonGitStatusToRemote(latestStatus),
                                  pr,
                                },
                              });
                            });
                          }
                        }
                      },
                      (err) => {
                        Queue.failCauseUnsafe(queue, Cause.fail(err));
                      },
                    );
                    return () => {
                      active = false;
                      unsubscribeTopic();
                    };
                  }),
                  (cleanup) => Effect.sync(cleanup),
                ),
              );
            }
            case WS_METHODS.subscribeVcsBranch: {
              const input = payload as VcsStatusInput;
              return Stream.callback<VcsBranchStatus, Error>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    let prevKey: string | null = null;
                    return subscribeGitStatusTopic(
                      input.cwd,
                      (st) => {
                        const nextKey = `${st.isRepo}:${st.refName ?? ""}`;
                        if (prevKey === nextKey) return;
                        prevKey = nextKey;
                        Queue.offerUnsafe(queue, {
                          refName: st.refName,
                          isRepo: st.isRepo,
                        });
                      },
                      (err) => {
                        Queue.failCauseUnsafe(queue, Cause.fail(err));
                      },
                    );
                  }),
                  (unsubscribe) => Effect.sync(unsubscribe),
                ),
              );
            }
            case WS_METHODS.vcsRefreshBranch: {
              const input = payload as VcsStatusInput;
              return runDaemonRpc<DaemonGitStatusResult>("git.status", { cwd: input.cwd }).pipe(
                Effect.asVoid,
              );
            }
            case WS_METHODS.vcsPull: {
              const input = payload as VcsPullInput;
              return runDaemonRpc<DaemonGitPullResult>("git.pull", { cwd: input.cwd }).pipe(
                Effect.map((res): VcsPullResult => ({
                  status: res.status as VcsPullResult["status"],
                  refName: res.refName,
                  upstreamRef: res.upstreamRef,
                })),
              );
            }
            case WS_METHODS.vcsCreateRef: {
              const input = payload as VcsCreateRefInput;
              return runDaemonRpc<DaemonGitCreateRefResult>("git.create_ref", {
                cwd: input.cwd,
                refName: input.refName,
                ...(input.switchRef !== undefined ? { switchRef: input.switchRef } : {}),
              }).pipe(
                Effect.map((res): VcsCreateRefResult => ({
                  refName: res.refName,
                })),
              );
            }
            case WS_METHODS.vcsSwitchRef: {
              const input = payload as VcsSwitchRefInput;
              return runDaemonRpc<DaemonGitSwitchRefResult>("git.switch_ref", {
                cwd: input.cwd,
                refName: input.refName,
              }).pipe(
                Effect.map((res): VcsSwitchRefResult => ({
                  refName: res.refName,
                })),
              );
            }
            case WS_METHODS.vcsInit: {
              const input = payload as VcsInitInput;
              if (input.kind && input.kind !== "git") {
                return Effect.fail(new Error(`Unsupported VCS kind: ${input.kind}`));
              }
              return runDaemonRpc("git.init", { cwd: input.cwd }).pipe(Effect.asVoid);
            }
            case WS_METHODS.vcsCreateWorktree: {
              const input = payload as VcsCreateWorktreeInput;
              return runDaemonRpc<DaemonGitCreateWorktreeResult>("git.worktree_create", {
                cwd: input.cwd,
                refName: input.refName,
                ...(input.newRefName !== undefined ? { newRefName: input.newRefName } : {}),
                ...(input.baseRefName !== undefined ? { baseRefName: input.baseRefName } : {}),
                ...(input.path !== null && input.path !== undefined ? { path: input.path } : {}),
              }).pipe(
                Effect.map((res): VcsCreateWorktreeResult => ({
                  worktree: {
                    path: res.path,
                    refName: res.refName,
                  },
                })),
              );
            }
            case WS_METHODS.vcsRemoveWorktree: {
              const input = payload as VcsRemoveWorktreeInput;
              return runDaemonRpc("git.worktree_remove", {
                cwd: input.cwd,
                path: input.path,
                ...(input.force !== undefined ? { force: input.force } : {}),
              }).pipe(Effect.asVoid);
            }
            case WS_METHODS.worktreeSetupCancel: {
              const input = payload as WorktreeSetupCancelInput;
              return runDaemonRpc<DaemonWorktreeSetupCancelResult>("worktree.setup_cancel", {
                threadId: input.threadId,
              }).pipe(
                Effect.map((res): WorktreeSetupCancelResult => ({
                  cancelled: res.cancelled,
                })),
              );
            }
            case WS_METHODS.subscribeWorktreeSetup: {
              const input = payload as WorktreeSetupSubscribeInput;
              return Stream.callback<WorktreeSetupStreamEvent, Error>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    let active = true;
                    const unlisten = daemonClient.subscribeTopic(
                      `worktree_setup:${input.threadId}`,
                      (ev) => {
                        if (active) {
                          Queue.offerUnsafe(
                            queue,
                            ev === null
                              ? null
                              : mapDaemonWorktreeSetupSnapshot(ev as DaemonWorktreeSetupSnapshot),
                          );
                        }
                      },
                    );
                    void daemonClient
                      .request<DaemonWorktreeSetupSnapshot | null>("worktree.setup_subscribe", {
                        threadId: input.threadId,
                      })
                      .then((snap) => {
                        if (active) {
                          Queue.offerUnsafe(
                            queue,
                            snap === null ? null : mapDaemonWorktreeSetupSnapshot(snap),
                          );
                        }
                      })
                      .catch((err) => {
                        if (active) {
                          Queue.failCauseUnsafe(
                            queue,
                            Cause.fail(err instanceof Error ? err : new Error(String(err))),
                          );
                        }
                      });
                    return () => {
                      active = false;
                      unlisten();
                    };
                  }),
                  (cleanup) => Effect.sync(cleanup),
                ),
              );
            }
            case WS_METHODS.gitRunStackedAction: {
              const input = payload as GitRunStackedActionInput;
              return Stream.callback<GitActionProgressEvent, Error>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    let cancelled = false;
                    const phases: Array<GitActionProgressPhase> = [];
                    if (input.featureBranch) phases.push("branch");
                    if (
                      input.action === "commit" ||
                      input.action === "commit_push" ||
                      input.action === "commit_push_pr"
                    ) {
                      phases.push("commit");
                    }
                    if (
                      input.action === "push" ||
                      input.action === "commit_push" ||
                      input.action === "commit_push_pr"
                    ) {
                      phases.push("push");
                    }
                    if (input.action === "create_pr" || input.action === "commit_push_pr") {
                      phases.push("pr");
                    }

                    Queue.offerUnsafe(queue, {
                      kind: "action_started",
                      actionId: input.actionId,
                      cwd: input.cwd,
                      action: input.action,
                      phases,
                    });

                    if (input.action === "create_pr" || input.action === "commit_push_pr") {
                      Queue.offerUnsafe(queue, {
                        kind: "action_failed",
                        actionId: input.actionId,
                        cwd: input.cwd,
                        action: input.action,
                        phase: "pr",
                        message: "Opening pull requests isn't available in KingsCode yet.",
                      });
                      Queue.endUnsafe(queue);
                      return () => {
                        cancelled = true;
                      };
                    }

                    // A blank message is written with the project's Source Control settings.
                    const projectId =
                      input.projectId ??
                      [...cachedProjectsById.values()].find(
                        (project) => project.rootPath === input.cwd,
                      )?.id;
                    const textGenerator =
                      phases.includes("commit") && input.commitMessage === undefined
                        ? resolveCommitMessageWriter(
                            resolveProjectSettings(
                              cachedServerSettings,
                              projectId === undefined ? null : ProjectId.make(projectId),
                            ).settings,
                            latestServerConfig.providers,
                          )
                        : null;
                    const firstPhase = phases[0];
                    if (firstPhase) {
                      Queue.offerUnsafe(queue, {
                        kind: "phase_started",
                        actionId: input.actionId,
                        cwd: input.cwd,
                        action: input.action,
                        phase: firstPhase,
                        label:
                          firstPhase === "branch"
                            ? "Creating feature branch"
                            : firstPhase === "commit"
                              ? textGenerator
                                ? "Generating commit message..."
                                : "Committing changes"
                              : "Pushing changes",
                      });
                    }

                    void daemonClient
                      .request<DaemonGitRunStackedActionResult>("git.run_stacked_action", {
                        actionId: input.actionId,
                        cwd: input.cwd,
                        action: input.action,
                        ...(input.commitMessage !== undefined
                          ? { commitMessage: input.commitMessage }
                          : {}),
                        ...(input.featureBranch !== undefined
                          ? { featureBranch: input.featureBranch }
                          : {}),
                        ...(input.filePaths !== undefined
                          ? { filePaths: [...input.filePaths] }
                          : {}),
                        ...(textGenerator
                          ? {
                              textGenerationAgentId: textGenerator.agentId,
                              ...(textGenerator.model !== null
                                ? { textGenerationModel: textGenerator.model }
                                : {}),
                              commitStyle: textGenerator.style,
                            }
                          : {}),
                      })
                      .then((res) => {
                        if (cancelled) return;
                        Queue.offerUnsafe(queue, {
                          kind: "action_finished",
                          actionId: input.actionId,
                          cwd: input.cwd,
                          action: input.action,
                          result: mapDaemonGitRunStackedResult(res),
                        });
                        Queue.endUnsafe(queue);
                      })
                      .catch((err) => {
                        if (cancelled) return;
                        Queue.offerUnsafe(queue, {
                          kind: "action_failed",
                          actionId: input.actionId,
                          cwd: input.cwd,
                          action: input.action,
                          phase: firstPhase ?? null,
                          message: err instanceof Error ? err.message : String(err),
                        });
                        Queue.endUnsafe(queue);
                      });

                    return () => {
                      cancelled = true;
                    };
                  }),
                  (cleanup) => Effect.sync(cleanup),
                ),
              );
            }
            case WS_METHODS.reviewGetDiffPreview: {
              const input = payload as ReviewDiffPreviewInput;
              return runDaemonRpc<DaemonGitDiffPreviewResult>("git.diff_preview", {
                cwd: input.cwd,
                ...(input.baseRef !== undefined ? { baseRef: input.baseRef } : {}),
                ...(input.mergeBase !== undefined ? { mergeBase: input.mergeBase } : {}),
                ...(input.commitSha !== undefined ? { commitSha: input.commitSha } : {}),
                ...(input.ignoreWhitespace !== undefined
                  ? { ignoreWhitespace: input.ignoreWhitespace }
                  : {}),
                ...(input.sourceKind !== undefined ? { sourceKind: input.sourceKind } : {}),
                ...(input.metadataOnly !== undefined ? { metadataOnly: input.metadataOnly } : {}),
                ...(input.file !== undefined
                  ? {
                      file: {
                        path: input.file.path,
                        previousPath: input.file.previousPath,
                        sourceKind: input.file.sourceKind,
                        ...(input.file.changeType !== undefined
                          ? { changeType: input.file.changeType }
                          : {}),
                      },
                    }
                  : {}),
              }).pipe(
                Effect.map((res): ReviewDiffPreviewResult => ({
                  cwd: res.cwd,
                  generatedAt: utcFromMs(res.generatedAtMs),
                  sources: res.sources.map((s): ReviewDiffPreviewSource => ({
                    id: s.id,
                    kind: s.kind as ReviewDiffPreviewSourceKind,
                    title: s.title,
                    ...(s.commitSubject ? { commitSubject: s.commitSubject } : {}),
                    baseRef: s.baseRef,
                    headRef: s.headRef,
                    ...(s.mergeBase
                      ? { mergeBase: s.mergeBase as ReviewDiffPreviewSource["mergeBase"] }
                      : {}),
                    diff: s.diff,
                    diffHash: s.diffHash,
                    truncated: s.truncated,
                    ...(s.patchesDeferred ? { patchesDeferred: true } : {}),
                    files: s.files.map((f) => ({
                      path: f.path,
                      previousPath: f.previousPath,
                      changeType: f.changeType as ReviewDiffChangeType,
                      additions: f.additions,
                      deletions: f.deletions,
                    })),
                  })),
                })),
              );
            }
            case WS_METHODS.reviewGetDiffFileContents: {
              const input = payload as ReviewDiffFileContentsInput;
              return runDaemonRpc<DaemonGitDiffFileContentsResult>("git.diff_file_contents", {
                cwd: input.cwd,
                sourceKind: input.sourceKind,
                changeType: input.changeType,
                baseRef: input.baseRef,
                headRef: input.headRef,
                oldPath: input.oldPath,
                newPath: input.newPath,
              }).pipe(
                Effect.map((res): ReviewDiffFileContentsResult => ({
                  oldContents: res.oldContents,
                  newContents: res.newContents,
                })),
              );
            }
            case WS_METHODS.reviewGetBranchCommits: {
              const input = payload as ReviewBranchCommitsInput;
              return runDaemonRpc<DaemonGitBranchCommitsResult>("git.branch_commits", {
                cwd: input.cwd,
                ...(input.baseRef !== undefined ? { baseRef: input.baseRef } : {}),
              }).pipe(
                Effect.map((res): ReviewBranchCommitsResult => ({
                  commits: res.commits,
                  truncated: res.truncated,
                })),
              );
            }
            case WS_METHODS.subscribeTerminalMetadata: {
              return Stream.callback<TerminalMetadataStreamEvent, Error>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    let active = true;
                    const unlisten = daemonClient.subscribeTopic("pty_metadata", (raw) => {
                      if (!active) return;
                      const ev = raw as PtyMetadataEvent;
                      if (ev.kind === "upsert" && ev.terminal) {
                        ptyIdByTerminalKey.set(
                          terminalKey(ev.terminal.threadId, ev.terminal.terminalId),
                          ev.terminal.ptyId,
                        );
                        Queue.offerUnsafe(queue, {
                          type: "upsert",
                          terminal: mapDaemonPtySummary(ev.terminal),
                        });
                      } else if (ev.kind === "remove" && ev.threadId && ev.terminalId) {
                        ptyIdByTerminalKey.delete(terminalKey(ev.threadId, ev.terminalId));
                        Queue.offerUnsafe(queue, {
                          type: "remove",
                          threadId: ev.threadId,
                          terminalId: ev.terminalId,
                        });
                      }
                    });
                    void daemonClient
                      .request<PtyListResult>("pty.subscribe_metadata", {})
                      .then((res) => {
                        if (!active) return;
                        for (const t of res.terminals) {
                          ptyIdByTerminalKey.set(terminalKey(t.threadId, t.terminalId), t.ptyId);
                        }
                        Queue.offerUnsafe(queue, {
                          type: "snapshot",
                          terminals: res.terminals.map(mapDaemonPtySummary),
                          managerId: "kingscode",
                        });
                      })
                      .catch((err) => {
                        if (active) {
                          Queue.failCauseUnsafe(
                            queue,
                            Cause.fail(err instanceof Error ? err : new Error(String(err))),
                          );
                        }
                      });
                    return () => {
                      active = false;
                      unlisten();
                      void daemonClient
                        .request("pty.unsubscribe_metadata", {})
                        .catch(() => undefined);
                    };
                  }),
                  (cleanup) => Effect.sync(cleanup),
                ),
              );
            }
            case WS_METHODS.terminalOpen: {
              const input = payload as TerminalOpenInput;
              return runDaemonRpc<PtySessionSnapshot>("pty.open", {
                threadId: input.threadId,
                terminalId: input.terminalId,
                cwd: input.cwd,
                ...(input.worktreePath !== undefined ? { worktreePath: input.worktreePath } : {}),
                ...(input.cols !== undefined ? { cols: input.cols } : {}),
                ...(input.rows !== undefined ? { rows: input.rows } : {}),
                ...(input.env !== undefined ? { env: input.env } : {}),
              }).pipe(
                Effect.tap((snap) =>
                  Effect.sync(() => {
                    ptyIdByTerminalKey.set(terminalKey(snap.threadId, snap.terminalId), snap.ptyId);
                  }),
                ),
                Effect.map(mapDaemonPtySnapshot),
              );
            }
            case WS_METHODS.terminalAttach: {
              return createTerminalAttachOrObserveStream("attach", payload as TerminalAttachInput);
            }
            case WS_METHODS.terminalObserve: {
              return createTerminalAttachOrObserveStream(
                "observe",
                payload as TerminalObserveInput,
              );
            }
            case WS_METHODS.terminalWrite: {
              const input = payload as TerminalWriteInput;
              return Effect.gen(function* () {
                let ptyId = ptyIdByTerminalKey.get(terminalKey(input.threadId, input.terminalId));
                if (!ptyId) {
                  const list = yield* runDaemonRpc<PtyListResult>("pty.list", {});
                  const found = list.terminals.find(
                    (t) => t.threadId === input.threadId && t.terminalId === input.terminalId,
                  );
                  if (!found) {
                    return yield* Effect.fail(
                      new Error(
                        `Terminal is not running for thread: ${input.threadId}, terminal: ${input.terminalId}`,
                      ),
                    );
                  }
                  ptyId = found.ptyId;
                  ptyIdByTerminalKey.set(terminalKey(input.threadId, input.terminalId), ptyId);
                }

                let bytes: Uint8Array;
                if (input.binary) {
                  bytes = new Uint8Array(input.data.length);
                  for (let i = 0; i < input.data.length; i += 1) {
                    bytes[i] = input.data.charCodeAt(i) & 0xff;
                  }
                } else {
                  bytes = new TextEncoder().encode(input.data);
                }

                if (daemonClient.sendPtyBinary(ptyId, bytes)) {
                  return;
                }
                yield* runDaemonRpc("pty.write", {
                  ptyId,
                  dataBase64: encodeBytesToBase64(bytes),
                });
              });
            }
            case WS_METHODS.terminalResize: {
              const input = payload as TerminalResizeInput;
              return Effect.gen(function* () {
                let ptyId = ptyIdByTerminalKey.get(terminalKey(input.threadId, input.terminalId));
                if (!ptyId) {
                  const list = yield* runDaemonRpc<PtyListResult>("pty.list", {});
                  const found = list.terminals.find(
                    (t) => t.threadId === input.threadId && t.terminalId === input.terminalId,
                  );
                  if (!found) {
                    return yield* Effect.fail(
                      new Error(
                        `Terminal is not running for thread: ${input.threadId}, terminal: ${input.terminalId}`,
                      ),
                    );
                  }
                  ptyId = found.ptyId;
                  ptyIdByTerminalKey.set(terminalKey(input.threadId, input.terminalId), ptyId);
                }
                yield* runDaemonRpc("pty.resize", {
                  ptyId,
                  cols: input.cols,
                  rows: input.rows,
                });
              });
            }
            case WS_METHODS.terminalClear: {
              const input = payload as TerminalClearInput;
              return Effect.gen(function* () {
                let ptyId = ptyIdByTerminalKey.get(terminalKey(input.threadId, input.terminalId));
                if (!ptyId) {
                  const list = yield* runDaemonRpc<PtyListResult>("pty.list", {});
                  const found = list.terminals.find(
                    (t) => t.threadId === input.threadId && t.terminalId === input.terminalId,
                  );
                  if (!found) {
                    return yield* Effect.fail(
                      new Error(
                        `Terminal is not running for thread: ${input.threadId}, terminal: ${input.terminalId}`,
                      ),
                    );
                  }
                  ptyId = found.ptyId;
                  ptyIdByTerminalKey.set(terminalKey(input.threadId, input.terminalId), ptyId);
                }
                yield* runDaemonRpc("pty.clear", { ptyId });
              });
            }
            case WS_METHODS.terminalClose: {
              const input = payload as TerminalCloseInput;
              return runDaemonRpc("pty.close", {
                threadId: input.threadId,
                ...(input.terminalId !== undefined ? { terminalId: input.terminalId } : {}),
              }).pipe(
                Effect.tap(() =>
                  Effect.sync(() => {
                    if (input.terminalId !== undefined) {
                      ptyIdByTerminalKey.delete(terminalKey(input.threadId, input.terminalId));
                    } else {
                      const prefix = `${input.threadId}\0`;
                      for (const key of [...ptyIdByTerminalKey.keys()]) {
                        if (key.startsWith(prefix)) ptyIdByTerminalKey.delete(key);
                      }
                    }
                  }),
                ),
                Effect.asVoid,
              );
            }
            case WS_METHODS.attachmentsCreateUploadUrl: {
              const input = payload as AttachmentCreateUploadUrlInput;
              return runDaemonRpc<DaemonAttachmentCreateUploadResult>("attachment.create_upload", {
                attachmentType: input.type ?? "image",
                name: input.name,
                mimeType: input.mimeType,
                sizeBytes: input.sizeBytes,
              }).pipe(
                Effect.map((res): AttachmentCreateUploadUrlResult => ({
                  attachmentId: res.attachmentId,
                  relativeUrl: res.relativeUrl as AttachmentCreateUploadUrlResult["relativeUrl"],
                  expiresAt: res.expiresAtMs,
                })),
              );
            }
            case WS_METHODS.attachmentsDelete: {
              const input = payload as AttachmentDeleteInput;
              return runDaemonRpc("attachment.delete", {
                attachmentId: input.attachmentId,
              }).pipe(Effect.asVoid);
            }
            case WS_METHODS.assetsPersistChatAttachments: {
              const input = payload as PersistChatAttachmentsInput;
              return runDaemonRpc<DaemonAttachmentPersistInlineResult>(
                "attachment.persist_inline",
                {
                  threadId: input.threadId,
                  attachments: input.attachments.map((att) => ({
                    ...(att.id === undefined ? {} : { id: att.id }),
                    attachmentType: att.type,
                    name: att.name,
                    mimeType: att.mimeType,
                    dataBase64: att.dataUrl,
                  })),
                },
              ).pipe(
                Effect.map((res): PersistChatAttachmentsResult => {
                  const mapped = mapDaemonAttachmentsToChat(res.attachments).map((att, idx) => {
                    const source = input.attachments[idx]?.source;
                    return source && att.type === "image" ? { ...att, source } : att;
                  });
                  return { attachments: mapped };
                }),
              );
            }
            case WS_METHODS.assetsCreateUrl: {
              const input = payload as AssetCreateUrlInput;
              const resource = input.resource;
              const mapAssetUrlResult = (
                res: DaemonAttachmentCreateAssetUrlResult,
              ): AssetCreateUrlResult => ({
                relativeUrl: res.relativeUrl as AssetCreateUrlResult["relativeUrl"],
                expiresAt: res.expiresAtMs,
                ...(res.sourcePath ? { sourcePath: res.sourcePath } : {}),
              });

              if (resource._tag === "attachment") {
                return runDaemonRpc<DaemonAttachmentCreateAssetUrlResult>(
                  "attachment.create_asset_url",
                  {
                    attachmentId: resource.attachmentId,
                    ...(resource.fileName ? { fileName: resource.fileName } : {}),
                    ...(resource.mimeType ? { mimeType: resource.mimeType } : {}),
                    ...(resource.disposition ? { disposition: resource.disposition } : {}),
                  },
                ).pipe(Effect.map(mapAssetUrlResult));
              }

              if (resource._tag === "draft-workspace-file") {
                return runDaemonRpc<DaemonAttachmentCreateAssetUrlResult>(
                  "attachment.create_asset_url",
                  {
                    cwd: resource.cwd,
                    path: resource.path,
                    ...(resource.disposition ? { disposition: resource.disposition } : {}),
                  },
                ).pipe(Effect.map(mapAssetUrlResult));
              }

              if (resource._tag === "workspace-file" || resource._tag === "media-file") {
                return Effect.gen(function* () {
                  const threadRes = yield* runDaemonRpc<ThreadGetResult>("thread.get", {
                    threadId: resource.threadId,
                  });
                  let cwd = threadRes.thread.worktreePath?.trim() || "";
                  if (!cwd) {
                    const cachedProject = cachedProjectsById.get(threadRes.thread.projectId);
                    if (cachedProject) {
                      cwd = cachedProject.rootPath;
                    } else {
                      const list = yield* runDaemonRpc<ProjectListResult>("project.list");
                      for (const proj of list.projects) {
                        cachedProjectsById.set(proj.id, proj);
                      }
                      cwd =
                        list.projects.find((p) => p.id === threadRes.thread.projectId)?.rootPath ??
                        "";
                    }
                  }
                  if (!cwd) {
                    return yield* Effect.fail(new Error("Workspace context was not found."));
                  }
                  const res = yield* runDaemonRpc<DaemonAttachmentCreateAssetUrlResult>(
                    "attachment.create_asset_url",
                    {
                      cwd,
                      path: resource.path,
                      ...(resource._tag === "media-file" && resource.disposition
                        ? { disposition: resource.disposition }
                        : {}),
                    },
                  );
                  return mapAssetUrlResult(res);
                });
              }

              return Effect.fail(
                new Error(
                  "Loading external or tool-output assets isn't available in KingsCode yet.",
                ),
              );
            }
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
