/**
 * Protocol adapter translating between the KingsCode Rust daemon's domain/RPC
 * types (`@kingscode/protocol`) and `@t3tools/client-runtime`'s Effect RPC
 * session interface (`RpcSessionFactory` / `@t3tools/contracts`).
 */
import type {
  AcpAgentConfig,
  AcpAgentEnvVar,
  AgentInstallLatest,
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
  ToolOutputImageRef,
  EnvHealth,
  EphemeralDelta,
  GitBranchCommitsResult as DaemonGitBranchCommitsResult,
  GitCloneActionResult as DaemonGitCloneActionResult,
  GitCloneJobSnapshot as DaemonGitCloneJobSnapshot,
  GitCloneListResult as DaemonGitCloneListResult,
  GitCloneResult as DaemonGitCloneResult,
  GitPublishRepositoryResult as DaemonGitPublishRepositoryResult,
  GitRepositoryInfo as DaemonGitRepositoryInfo,
  ProjectCreateNewResult as DaemonProjectCreateNewResult,
  SystemSourceControlDiscoveryResult as DaemonSourceControlDiscoveryResult,
  GitCreateRefResult as DaemonGitCreateRefResult,
  GitCreateWorktreeResult as DaemonGitCreateWorktreeResult,
  GitDiffFileContentsResult as DaemonGitDiffFileContentsResult,
  GitDiffPreviewResult as DaemonGitDiffPreviewResult,
  GitListRefsResult as DaemonGitListRefsResult,
  GitPrStatusResult as DaemonGitPrStatusResult,
  GitProjectIdentitiesResult,
  GitProjectIdentity,
  WorkspaceAppIconResult,
  ThreadRetrySetupParams,
  ThreadMergeBackParams,
  WorkspaceFindFaviconResult,
  WorkspaceListFoldersResult as DaemonWorkspaceListFoldersResult,
  WorkspaceScanFoldersResult as DaemonWorkspaceScanFoldersResult,
  GitPreparePullRequestThreadResult as DaemonGitPreparePullRequestThreadResult,
  GitPullRequestStatus as DaemonGitPullRequestStatus,
  GitPullResult as DaemonGitPullResult,
  GitResolvePullRequestResult as DaemonGitResolvePullRequestResult,
  GitRunStackedActionResult as DaemonGitRunStackedActionResult,
  GitStatusResult as DaemonGitStatusResult,
  GitSwitchRefResult as DaemonGitSwitchRefResult,
  GitTurnDiffResult as DaemonGitTurnDiffResult,
  InFlightSnapshot,
  JsonValue,
  LocalServersListResult,
  NativeChildWork,
  Project as DaemonProject,
  ProjectAddResult,
  ProjectEnsureScratchResult as DaemonProjectEnsureScratchResult,
  ProjectListResult,
  ProjectUpdateParams,
  ProjectUpdateResult,
  ProviderKind,
  PtyAttachResult,
  PtyLifecycleEvent,
  PtyListResult,
  PtyMetadataEvent,
  PtySessionSnapshot,
  PtySummary,
  SystemBackgroundStatus,
  AgentSkill,
  AgentListSkillsResult,
  CheckpointFileSummary as DaemonCheckpointFileSummary,
  SystemInfo,
  SystemHostResourcesResult as DaemonSystemHostResourcesResult,
  ComputerUseStatus as DaemonComputerUseStatus,
  LingoqlStatus as DaemonLingoqlStatus,
  SystemKeybindingsGetResult,
  SystemKeybindingsSetParams,
  SystemKeybindingsSetResult,
  SystemSettingsGetResult,
  SystemSettingsSetResult,
  SystemUiSettingsGetResult,
  SystemUiSettingsSetResult,
  Thread as DaemonThread,
  ThreadCreateResult,
  ThreadForkResult,
  ThreadGenerateBranchNameParams,
  ThreadGenerateTitleResult,
  ThreadSuggestPromptResult,
  ThreadLimitRecoveryParams,
  ThreadLimitRecoveryResult,
  ThreadOrganizeAction,
  ThreadOrganizeResult,
  ThreadUpdateWorkspaceParams,
  ThreadUpdateWorkspaceResult,
  TurnForceStopResult,
  ThreadEventRecord,
  ThreadGetResult,
  ThreadHistoryPageResult,
  ThreadListResult,
  ThreadNativeChildWorkParams,
  ThreadNativeChildWorkResult,
  ThreadSearchMessagesParams,
  ThreadSearchMessagesResult,
  ThreadSubscribeResult,
  ThreadToolOutputResult,
  ThreadWorktreeOccupantsResult,
  ThreadsSubscribeResult,
  Turn as DaemonTurn,
  ContextBreakdown as DaemonContextBreakdown,
  UserInputRespondParams,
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
  AuthAccessReadScope,
  AuthAccessWriteScope,
  AuthEnvironmentScope,
  AuthMcpClientAccess,
  AuthOrchestrationReadScope,
  authScopeRequiredResponse,
  EnvironmentAuthorizationError,
  OrchestrationV2LinkRequestStatus,
  PeerLink,
  PeerLinkClientPairingResult,
  PeerLinkError,
  PeerLinkRequestError,
  PeerLinkSummary,
  PeerLinkThreadReadError,
  type PeerLinkThreadInput,
  type PeerLinkThreadItemInput,
  AuthAccessStreamError,
  AuthAccessStreamEvent,
  AuthComputerOperateScope,
  AuthStandardClientScopes,
  CheckpointId,
  CheckpointRef,
  CheckpointScopeId,
  DEFAULT_SERVER_SETTINGS,
  DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER,
  defaultInstanceIdForDriver,
  ServerProviderUpdateError,
  type ServerProviderUpdateInput,
  EnvironmentId,
  KeybindingRule,
  MAX_KEYBINDINGS_COUNT,
  MessageId,
  ContextHandoffId,
  NodeId,
  ORCHESTRATION_PROTOCOL_VERSION,
  ORCHESTRATION_V2_WS_METHODS,
  ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE,
  OrchestrationMessageContext,
  type OrchestrationV2IdleCompaction,
  PlanId,
  PROVIDER_DISPLAY_NAMES,
  PROVIDER_SEND_TURN_MAX_FILE_BYTES,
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
  ServerSettingsPatch,
  ThreadId,
  TurnItemId,
  WS_METHODS,
  type AgentSessionImportInput,
  type AssetCreateUrlInput,
  type AssetCreateUrlResult,
  type AttachmentCreateUploadUrlInput,
  type AttachmentCreateUploadUrlResult,
  type AttachmentDeleteInput,
  type AuthSessionState,
  type ChatAttachment,
  type ChatFileAttachment,
  type ChatImageAttachment,
  type DiscoveredLocalServerList,
  type EditorId,
  type ExecutionEnvironmentDescriptor,
  type FilesystemBrowseResult,
  type FilesystemGetMetadataInput,
  type FilesystemGetMetadataResult,
  type GitActionProgressEvent,
  PROJECT_CLONE_DETAIL_MAX_LENGTH,
  PROJECT_CLONE_ERROR_MAX_LENGTH,
  SourceControlProviderKind,
  type ProjectCloneActionInput,
  type ProjectCloneActionResult,
  type ProjectCloneListEvent,
  type ProjectCloneSnapshot,
  type ProjectCloneStartInput,
  type ProjectCloneStartResult,
  type ProjectCreateNewInput,
  type ProjectCreateNewResult,
  type SourceControlCloneRepositoryInput,
  type SourceControlCloneRepositoryResult,
  type SourceControlDiscoveryResult,
  type SourceControlPublishRepositoryInput,
  type SourceControlPublishRepositoryResult,
  type SourceControlRepositoryInfo,
  type SourceControlRepositoryLookupInput,
  type GitActionProgressPhase,
  type GitPreparePullRequestThreadInput,
  type GitPreparePullRequestThreadResult,
  type GitPullRequestRefInput,
  type GitResolvePullRequestResult,
  type GitRunStackedActionInput,
  type GitRunStackedActionResult,
  type ComputerUseRequestPermissionInput,
  type ComputerUseRevokeParams,
  type LingoqlConnectInput,
  LingoqlConnectionError,
  type HostResourcesSnapshot,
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
  type OrchestrationV2ForceStopThreadInput,
  type OrchestrationV2ForceStopThreadResult,
  type OrchestrationV2Checkpoint,
  type OrchestrationV2CheckpointFileSummary,
  type OrchestrationV2CheckpointScope,
  type OrchestrationV2Command,
  type OrchestrationV2CommandOutputFrame,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2GetNativeChildWorkInput,
  type OrchestrationV2GetNativeChildWorkResult,
  type OrchestrationV2GetTurnItemInput,
  type OrchestrationV2GetTurnItemResult,
  type OrchestrationV2GetWorktreeThreadIdsInput,
  type OrchestrationV2PlanArtifact,
  type OrchestrationV2PlanStep,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2ProviderSession,
  type RepositoryIdentity,
  type ServerProviderSkill,
  type StorageCleanupReport,
  type ServerProviderWorkspaceSnapshot,
  type ProjectIconOverride,
  ReceivedProjectIcon,
  type WorkspaceListFoldersInput,
  type WorkspaceListFoldersResult,
  type WorkspaceScanFoldersInput,
  type WorkspaceScanFoldersResult,
  type ContextWindowBreakdown,
  type OrchestrationV2ProviderThread,
  type OrchestrationV2ProviderTurnTokenUsage,
  type OrchestrationV2Run,
  type OrchestrationV2RuntimeRequest,
  type OrchestrationV2SearchThreadInput,
  type OrchestrationV2SearchThreadResult,
  type OrchestrationV2SearchThreadsInput,
  type OrchestrationV2SearchThreadsResult,
  type OrchestrationV2ShellSnapshot,
  type OrchestrationV2ShellStreamItem,
  type OrchestrationV2ShellThreadStatus,
  type OrchestrationV2Subagent,
  type OrchestrationV2SubscribeCommandOutputInput,
  type OrchestrationV2ThreadFamily,
  type OrchestrationV2ThreadLaunchInput,
  type OrchestrationV2ThreadLaunchResult,
  type OrchestrationV2ThreadHistoryPage,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ThreadShell,
  type OrchestrationV2ThreadStreamItem,
  type OrchestrationV2TurnItem,
  type OrchestrationV2TurnItemStatus,
  type OrchestrationV2UserInputQuestion,
  type OrchestrationV2WorktreeThreadIds,
  type PersistChatAttachmentsInput,
  type PersistChatAttachmentsResult,
  type PreviewAdjustInput,
  type PreviewClearProfileInput,
  type PreviewCloseInput,
  type PreviewEvent,
  type PreviewListInput,
  type PreviewListResult,
  type PreviewOpenInput,
  type PreviewReportProfilesInput,
  type PreviewReportStatusInput,
  type PreviewResizeInput,
  type PreviewSessionSnapshot,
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
  type AcpRegistryLogoutInput,
  type AcpRegistryLogoutResult,
  type AcpRegistryPrepareInput,
  type AcpRegistryPrepareResult,
  type AcpRegistrySearchInput,
  type AcpRegistrySearchResult,
  type ProviderApprovalDecision,
  type ProviderApprovalOption,
  type ProviderAuthCancelInput,
  type ProviderAuthMethod,
  type ProviderAuthRespondInput,
  type ProviderAuthStartInput,
  type ProviderAuthState,
  type ProviderInstallCancelInput,
  type ProviderInstallState,
  ProviderInstanceConfig,
  type ProviderInstanceEnvironmentVariable,
  type ProviderInstanceMutation,
  type ProviderOptionDescriptor,
  type ProviderOptionSelection,
  type ProviderSetupInput,
  type ProviderUserInputAnswers,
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
  ConnectionBlockedError,
  ConnectionTransientError,
  type ConnectionAttemptError,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import {
  applyAuthAccessStreamEvent,
  EMPTY_AUTH_ACCESS_SNAPSHOT,
} from "@t3tools/client-runtime/state/auth";
import {
  RpcSessionFactory,
  type RpcSession,
  type WsRpcProtocolClient,
} from "@t3tools/client-runtime/rpc";
import { deriveThreadTitleSeed } from "@t3tools/client-runtime/operations";
import {
  type ComposerContextInlineContent,
  type ComposerContextThreadReadTool,
  projectComposerContextForProvider,
} from "@t3tools/shared/composerContextReferences";
import { resolveComposerContextInline } from "./kingsCodeContextInline.ts";
import {
  patchTouchesProjectScripts,
  projectSetupScriptUpdates,
  projectWaitsForSetup,
  settleActionsForProject,
  settleActionTerminalId,
} from "./kingsCodeProjectSetup.ts";
import { threadsDueForAutoSettle } from "./kingsCodeAutoSettle.ts";
import {
  replaceToolOutputText,
  resolveToolOutputImage,
  toDynamicToolItemWithImages,
  toolCallIdFromItemId,
} from "./kingsCodeToolImages.ts";
import {
  acpToolCallInputSummary,
  extractPlanStepsFromToolCall,
  isWebFetchAgentCall,
  presentAcpToolItem,
  stripClaudeAgentReportMarkup,
  webFetchAgentToolCall,
} from "./kingsCodeToolPresentation.ts";
import {
  agentSessionImportParams,
  type DaemonAgentSessionImportResult,
  type DaemonAgentSessionScanResult,
  mapAgentSessionImportError,
  mapAgentSessionImportResult,
  mapAgentSessionScanResult,
} from "./kingsCodeAgentSessions.ts";
import {
  buildSecretRequestItem,
  presentKingsCodeToolItem,
  readSecretCard,
  resolveSecretRequestItem,
  secretAnswerToDaemonParams,
  secretRequestErrorFrom,
  secretRequestItemId,
  type SecretAnswerPayload,
} from "./kingsCodeAgentTools.ts";
import {
  buildAppOwnedSubagentProjection,
  buildNativeSubagentChildShell,
  buildProviderNativeSubagentRecord,
  buildTurnItemsFromNativeChildWork,
  cleanNativeSubagentResult,
  extractNativeConversationId,
  makeNativeSubagentThreadId,
  parseNativeSubagentThreadId,
  readNativeSubagentCall,
  type NativeSubagentCallInfo,
} from "./kingsCodeSubagents.ts";
import { pendingBackgroundTasksFromAgent } from "./kingsCodeBackgroundTasks.ts";
import {
  KINGSCODE_PULL_REQUEST_METHODS,
  PULL_REQUEST_SYNC_INTERVAL_MS,
  createKingsCodePullRequests,
  hasOpenPullRequestLink,
  setActiveKingsCodePullRequests,
  threadLinkShellFields,
} from "./kingsCodePullRequests.ts";
import { tokenizeCliArgs } from "@t3tools/shared/cliArgs";
import { projectScriptTerminalInput } from "@t3tools/shared/projectScripts";
import { parseGitRemoteRepository } from "@t3tools/shared/git";
import { PROJECT_FAVICON_FALLBACK_MARKER } from "@t3tools/shared/projectFavicon";
import { resolveBackgroundActivitySettings } from "@t3tools/shared/backgroundActivitySettings";
import { compileResolvedKeybindingRule } from "@t3tools/shared/keybindings";
import { resolveProjectSettings } from "@t3tools/shared/projectSettings";
import { applyServerSettingsPatch } from "@t3tools/shared/serverSettings";
import { searchableMessageSegments, searchablePlanSegments } from "@t3tools/shared/threadFindText";
import { findThreadSearchOccurrences } from "@t3tools/shared/threadSearch";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Duration from "effect/Duration";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";

import {
  getKingsCodeBrowserDaemonMode,
  getKingsCodeDaemonBootstrap,
  getKingsCodeLocalEnvironmentId,
} from "./daemonBootstrap.ts";
import type { KingsCodePlatformHooks } from "./kingsCodePlatformHooks.ts";
import {
  DaemonAuthError,
  DaemonRpcError,
  type KingsCodeDaemonClient,
  registerKingsCodeDaemonClient,
} from "./daemonClient.ts";
import {
  answersFromElicitationContent,
  parseElicitationForm,
  type ElicitationForm,
} from "./elicitationForm.ts";
import { answerUnsupportedRpc } from "./kingsCodeUnsupported.ts";
import {
  AUTOMATION_RPC_METHODS,
  invokeAutomationRpc,
  type AutomationDaemonClient,
} from "./kingsCodeAutomation.ts";
import {
  RollbackConfirmationRequiredError,
  consumeRollbackConfirmationOverride,
} from "./rollbackConfirmation.ts";
import { deltaCoalesceKey, mergeDeltaPair } from "./deltaBatcher.ts";
import { truncateToolOutput } from "./toolOutputTruncate.ts";

const cachedKingsCodeEnvHealthByEnvironment = new Map<EnvironmentId, EnvHealth>();
let latestKingsCodeEnvHealthEnvironmentId: EnvironmentId | null = null;
const kingsCodeEnvHealthListeners = new Set<() => void>();

function setCachedKingsCodeEnvHealth(environmentId: EnvironmentId, next: EnvHealth | null): void {
  if (next === null) {
    if (!cachedKingsCodeEnvHealthByEnvironment.delete(environmentId)) {
      return;
    }
    if (latestKingsCodeEnvHealthEnvironmentId === environmentId) {
      latestKingsCodeEnvHealthEnvironmentId =
        cachedKingsCodeEnvHealthByEnvironment.keys().next().value ?? null;
    }
  } else {
    cachedKingsCodeEnvHealthByEnvironment.set(environmentId, next);
    latestKingsCodeEnvHealthEnvironmentId = environmentId;
  }
  for (const listener of kingsCodeEnvHealthListeners) {
    listener();
  }
}

/** Latest `EnvHealth` snapshot observed by a KingsCode daemon session, scoped by environment. */
export function getCachedKingsCodeEnvHealth(
  environmentId?: EnvironmentId | null,
): EnvHealth | null {
  if (environmentId !== undefined && environmentId !== null) {
    return cachedKingsCodeEnvHealthByEnvironment.get(environmentId) ?? null;
  }
  const localEnvironmentId = getKingsCodeLocalEnvironmentId();
  if (localEnvironmentId !== null) {
    const localHealth = cachedKingsCodeEnvHealthByEnvironment.get(localEnvironmentId);
    if (localHealth !== undefined) return localHealth;
  }
  if (latestKingsCodeEnvHealthEnvironmentId !== null) {
    return cachedKingsCodeEnvHealthByEnvironment.get(latestKingsCodeEnvHealthEnvironmentId) ?? null;
  }
  return null;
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

function sameEditorList(previous: ReadonlyArray<EditorId>, next: ReadonlyArray<EditorId>): boolean {
  return (
    previous.length === next.length && previous.every((editor, index) => editor === next[index])
  );
}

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

const FALLBACK_USER_INPUT_QUESTION_ID = "response";

interface UserInputPromptSpec {
  readonly questions: ReadonlyArray<OrchestrationV2UserInputQuestion>;
  readonly toContent: (answers: ProviderUserInputAnswers) => Record<string, unknown> | undefined;
  readonly toAnswers: (content: unknown) => ProviderUserInputAnswers | undefined;
}

/**
 * Parses a daemon user-input prompt schema into UI questions and round-trip answer mappers.
 * Falls back to a single free-text `response` question when the schema cannot be parsed.
 */
function buildUserInputPromptSpec(requestedSchema: unknown, message: string): UserInputPromptSpec {
  const form: ElicitationForm | undefined = parseElicitationForm(requestedSchema, message);
  if (form !== undefined && form.questions.length > 0) {
    return {
      questions: form.questions,
      toContent: (answers) => form.content(answers),
      toAnswers: (content) => answersFromElicitationContent(requestedSchema, message, content),
    };
  }
  const promptText = message.trim() || "Input requested";
  return {
    questions: [
      {
        id: FALLBACK_USER_INPUT_QUESTION_ID,
        header: "Question",
        question: promptText,
        options: [],
      },
    ],
    toContent: (answers) => {
      const raw = Object.hasOwn(answers, FALLBACK_USER_INPUT_QUESTION_ID)
        ? answers[FALLBACK_USER_INPUT_QUESTION_ID]
        : undefined;
      return typeof raw === "string" ? { [FALLBACK_USER_INPUT_QUESTION_ID]: raw } : undefined;
    },
    toAnswers: (content) => {
      if (typeof content !== "object" || content === null || Array.isArray(content)) {
        return undefined;
      }
      return content as ProviderUserInputAnswers;
    },
  };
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

/** What the composer's Resume sends: it asks to continue a run and has no text of its own. */
export const MANUAL_CONTINUATION_PROMPT = "Continue where you left off.";

/**
 * The text a dispatch sends the agent. A continuation (Resume after an interrupt or a usage
 * limit) carries no text, but the agent needs a prompt to continue from.
 */
export function continuationDispatchText(cmd: {
  readonly text: string;
  readonly manualContinuationOfRunId?: unknown;
  readonly usageLimitContinuationOfRunId?: unknown;
}): string {
  const isContinuation =
    cmd.manualContinuationOfRunId !== undefined || cmd.usageLimitContinuationOfRunId !== undefined;
  return isContinuation && cmd.text.trim() === "" ? MANUAL_CONTINUATION_PROMPT : cmd.text;
}

function mapPlanStepStatus(status: string): OrchestrationV2PlanStep["status"] {
  const normalized = status.toLowerCase();
  if (normalized === "completed" || normalized === "done" || normalized === "skipped") {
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

const SPILLED_TEXT_MARKER = "\n...[truncated; full output in blob ";
const MAX_FULL_TURN_ITEM_OUTPUT_BYTES = 4 * 1024 * 1024;
const COMMAND_OUTPUT_TAIL_MAX_BYTES = 1024 * 1024;
/** Live thread projections wait this many times their last build time before rebuilding again… */
const PROJECTION_REBUILD_GAP_PER_BUILD_MS = 3;
/** …but never longer than this per active stream, so updates keep flowing on very long threads. */
const MAX_PROJECTION_REBUILD_GAP_MS = 250;
/** Cap concurrency scaling so simultaneous streaming threads share the main thread fairly. */
const MAX_CONCURRENT_STREAM_SCALE = 4;
/** Ceiling when the document is hidden in a background tab. */
const HIDDEN_PROJECTION_REBUILD_GAP_MS = 1_000;

/**
 * Computes the adaptive rebuild gap for live local and peer thread projections.
 * Scales linearly with concurrently streaming threads (capped at `MAX_CONCURRENT_STREAM_SCALE`)
 * and slows cadence when the tab is hidden.
 */
export function computeProjectionRebuildGapMs(
  lastBuildDurationMs: number,
  activeStreamingCount: number,
): number {
  const isHidden = typeof document !== "undefined" && document.visibilityState === "hidden";
  const concurrencyScale = Math.max(1, Math.min(MAX_CONCURRENT_STREAM_SCALE, activeStreamingCount));
  const maxGapMs = isHidden
    ? HIDDEN_PROJECTION_REBUILD_GAP_MS
    : MAX_PROJECTION_REBUILD_GAP_MS * concurrencyScale;
  const scaledGap = lastBuildDurationMs * PROJECTION_REBUILD_GAP_PER_BUILD_MS * concurrencyScale;
  return isHidden
    ? Math.max(MAX_PROJECTION_REBUILD_GAP_MS, Math.min(maxGapMs, scaledGap))
    : Math.min(maxGapMs, scaledGap);
}
/**
 * Slow fallback poll interval for native subagent streams only when no push source covers the
 * transcript (e.g. Antigravity on-disk child work via `thread.native_child_work`).
 */
const NATIVE_SUBAGENT_FALLBACK_POLL_MS = 15_000;
const DIRECT_PARENT_TOOL_DELTA_THROTTLE_MS = 100;

function indexCoalescedLiveDeltas(
  indexByKey: Map<string, number>,
  deltas: ReadonlyArray<EphemeralDelta>,
): void {
  indexByKey.clear();
  deltas.forEach((delta, index) => {
    indexByKey.set(deltaCoalesceKey(delta), index);
  });
}

function appendCoalescedLiveDelta(
  target: EphemeralDelta[],
  indexByKey: Map<string, number>,
  delta: EphemeralDelta,
): void {
  const key = deltaCoalesceKey(delta);
  const index = indexByKey.get(key);
  const existing = index === undefined ? undefined : target[index];
  const merged = existing === undefined ? null : mergeDeltaPair(existing, delta);
  if (index !== undefined && merged !== null) {
    target[index] = merged;
  } else {
    indexByKey.set(key, target.length);
    target.push(delta);
  }
}

/**
 * Turns a thread opens with and loads per "load earlier" page, for clients that page history
 * (`acceptBoundedSnapshot`). Opening a long thread then replays and projects only its recent
 * turns instead of its whole history.
 */
const THREAD_HISTORY_PAGE_TURNS = 20;
const THREAD_HISTORY_CURSOR_PREFIX = "turns-before:";

function threadHistoryCursor(startTurnIndex: number | null): string | null {
  return startTurnIndex === null ? null : `${THREAD_HISTORY_CURSOR_PREFIX}${startTurnIndex}`;
}

function parseThreadHistoryCursor(cursor: string): number | null {
  if (!cursor.startsWith(THREAD_HISTORY_CURSOR_PREFIX)) return null;
  const value = Number(cursor.slice(THREAD_HISTORY_CURSOR_PREFIX.length));
  return Number.isSafeInteger(value) ? value : null;
}

type ThreadHistoryLoader = (
  cursor: string,
  loadAll: boolean,
) => Promise<OrchestrationV2ThreadHistoryPage>;

interface RegisteredThreadHistoryLoader {
  readonly httpOrigin: string | null;
  readonly loader: ThreadHistoryLoader;
}

function normalizeHttpOrigin(httpBaseUrl: string | undefined): string | null {
  if (!httpBaseUrl) return null;
  try {
    return new URL(httpBaseUrl).origin;
  } catch {
    return httpBaseUrl.replace(/\/+$/, "");
  }
}

/** History page loaders of the open thread streams, scoped by daemon origin + thread id. */
const threadHistoryLoaders = new Map<string, Set<RegisteredThreadHistoryLoader>>();

function registerThreadHistoryLoader(
  threadId: string,
  loader: ThreadHistoryLoader,
  httpBaseUrl?: string,
): () => void {
  const entry: RegisteredThreadHistoryLoader = {
    httpOrigin: normalizeHttpOrigin(httpBaseUrl),
    loader,
  };
  let loaders = threadHistoryLoaders.get(threadId);
  if (!loaders) {
    loaders = new Set();
    threadHistoryLoaders.set(threadId, loaders);
  }
  loaders.add(entry);
  return () => {
    const current = threadHistoryLoaders.get(threadId);
    current?.delete(entry);
    if (current?.size === 0) threadHistoryLoaders.delete(threadId);
  };
}

/**
 * Answers the client runtime's "load earlier" request (`threadHistoryPage`) for a KingsCode
 * thread from its open streams, which then keep the loaded turns in their snapshots. With
 * `throughEntryId` (jumping to an older entry) every remaining turn is loaded.
 */
export async function loadKingsCodeThreadHistoryPage(input: {
  readonly threadId: string;
  readonly cursor: string;
  readonly throughEntryId?: string | undefined;
  readonly httpBaseUrl?: string | undefined;
}): Promise<OrchestrationV2ThreadHistoryPage | null> {
  const targetOrigin = normalizeHttpOrigin(input.httpBaseUrl);
  const allEntries = [...(threadHistoryLoaders.get(input.threadId) ?? [])];
  const entries =
    targetOrigin === null
      ? allEntries
      : allEntries.filter(
          (entry) => entry.httpOrigin === null || entry.httpOrigin === targetOrigin,
        );
  if (entries.length === 0) return null;
  const pages = await Promise.all(
    entries.map((entry) => entry.loader(input.cursor, input.throughEntryId !== undefined)),
  );
  return pages.find((page) => page.items.length > 0) ?? pages[0] ?? null;
}
const TOOL_OUTPUT_UTF8_ENCODER = new TextEncoder();
const TOOL_OUTPUT_UTF8_DECODER = new TextDecoder("utf-8", { fatal: false });

function isSpilledBlobPayload(output: string | null, rawOutput: unknown): boolean {
  if (output !== null && output.includes(SPILLED_TEXT_MARKER)) {
    return true;
  }
  if (output === null && rawOutput !== null && typeof rawOutput === "object") {
    const obj = rawOutput as Record<string, unknown>;
    return obj.truncated === true && typeof obj.blobId === "string";
  }
  return false;
}

function capFullTurnItemOutput(text: string): string {
  const bytes = TOOL_OUTPUT_UTF8_ENCODER.encode(text);
  if (bytes.byteLength <= MAX_FULL_TURN_ITEM_OUTPUT_BYTES) {
    return text;
  }
  let end = MAX_FULL_TURN_ITEM_OUTPUT_BYTES;
  // Back off from any split multi-byte UTF-8 character so slicing never emits U+FFFD.
  while (end > 0 && ((bytes[end] ?? 0) & 0xc0) === 0x80) {
    end -= 1;
  }
  const clipped = TOOL_OUTPUT_UTF8_DECODER.decode(bytes.subarray(0, end));
  return `${clipped}\n\n… [output capped at 4 MiB]`;
}

function boundCommandOutputTail(
  text: string,
  maxBytes: number = COMMAND_OUTPUT_TAIL_MAX_BYTES,
): { readonly text: string; readonly truncated: boolean } {
  const bytes = TOOL_OUTPUT_UTF8_ENCODER.encode(text);
  if (bytes.byteLength <= maxBytes) {
    return { text, truncated: false };
  }
  let start = bytes.byteLength - maxBytes;
  while (start < bytes.byteLength && ((bytes[start] ?? 0) & 0xc0) === 0x80) {
    start += 1;
  }
  return {
    text: TOOL_OUTPUT_UTF8_DECODER.decode(bytes.subarray(start)),
    truncated: true,
  };
}

type ToolItemOutputFields = { readonly output?: string; readonly outputOmitted?: boolean };

/**
 * Formatted tool output per source event. A projection is rebuilt from every event of the thread
 * on each streamed frame, and formatting (line split, UTF-8 encode, JSON pretty-print) every tool
 * call's output each time dominated that cost. Event objects keep their identity across rebuilds,
 * so the result is cached per event and checked against the exact input it was made from.
 */
const toolOutputFieldsByEvent = new WeakMap<
  object,
  {
    readonly rawOutput: string;
    readonly spilledToBlob: boolean;
    readonly clipToolOutputs: boolean;
    readonly fields: ToolItemOutputFields;
  }
>();
const rawOutputTextByEvent = new WeakMap<object, string>();

function cachedExtractRawOutputText(
  event: object,
  output: string | null,
  rawOutput: unknown,
): string {
  const cached = rawOutputTextByEvent.get(event);
  if (cached !== undefined) {
    return cached;
  }
  const text = extractRawOutputText(output, rawOutput);
  rawOutputTextByEvent.set(event, text);
  return text;
}

function formatToolItemOutputForSource(
  sourceEvent: object | null,
  rawOutput: string,
  spilledToBlob: boolean,
  clipToolOutputs: boolean,
): ToolItemOutputFields {
  if (sourceEvent === null) {
    return formatToolItemOutput(rawOutput, spilledToBlob, clipToolOutputs);
  }
  const cached = toolOutputFieldsByEvent.get(sourceEvent);
  if (
    cached !== undefined &&
    cached.spilledToBlob === spilledToBlob &&
    cached.clipToolOutputs === clipToolOutputs &&
    cached.rawOutput === rawOutput
  ) {
    return cached.fields;
  }
  const fields = formatToolItemOutput(rawOutput, spilledToBlob, clipToolOutputs);
  toolOutputFieldsByEvent.set(sourceEvent, { rawOutput, spilledToBlob, clipToolOutputs, fields });
  return fields;
}

function formatToolItemOutput(
  rawOutput: string,
  spilledToBlob: boolean,
  clipToolOutputs: boolean,
): ToolItemOutputFields {
  if (rawOutput.length === 0) {
    return spilledToBlob && clipToolOutputs ? { outputOmitted: true } : {};
  }
  if (!clipToolOutputs) {
    return { output: capFullTurnItemOutput(rawOutput) };
  }
  const truncated = truncateToolOutput(rawOutput);
  return {
    output: truncated.text,
    ...(truncated.truncated || spilledToBlob ? { outputOmitted: true } : {}),
  };
}

function nonNegativeIntOrUndefined(value: number | null | undefined): number | undefined {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return undefined;
  }
  return Math.max(0, Math.trunc(value));
}

/** A turn's newest `context_usage` event. */
interface DaemonContextUsage {
  readonly used: number;
  readonly size: number;
  readonly autoCompactThreshold: number | null;
  readonly breakdown: DaemonContextBreakdown | null;
  readonly updatedAt: DateTime.Utc;
}

/** The daemon's context split, in the contract's shape. */
function contextWindowBreakdown(
  breakdown: DaemonContextBreakdown | null,
): ContextWindowBreakdown | undefined {
  if (breakdown === null) return undefined;
  const instructionsTokens = nonNegativeIntOrUndefined(breakdown.instructions);
  const conversationTokens = nonNegativeIntOrUndefined(breakdown.conversation);
  if (instructionsTokens === undefined || conversationTokens === undefined) return undefined;
  return {
    instructionsTokens,
    conversationTokens,
    reservedTokens: nonNegativeIntOrUndefined(breakdown.reserved) ?? 0,
    estimated: breakdown.estimated,
  };
}

function buildProviderTurnTokenUsage(
  usageEvt: DaemonContextUsage | undefined,
  turn: DaemonTurn | undefined,
): OrchestrationV2ProviderTurnTokenUsage | undefined {
  const inputTokens = nonNegativeIntOrUndefined(turn?.inputTokens);
  const outputTokens = nonNegativeIntOrUndefined(turn?.outputTokens);
  if (usageEvt !== undefined) {
    const usedTokens = Math.max(0, Math.trunc(usageEvt.used));
    const maxTokens =
      Number.isFinite(usageEvt.size) && usageEvt.size > 0 ? Math.trunc(usageEvt.size) : null;
    const autoCompactThreshold = nonNegativeIntOrUndefined(usageEvt.autoCompactThreshold);
    const breakdown = contextWindowBreakdown(usageEvt.breakdown);
    return {
      usedTokens,
      maxTokens,
      ...(autoCompactThreshold ? { autoCompactThreshold } : {}),
      ...(breakdown !== undefined ? { breakdown } : {}),
      ...(inputTokens !== undefined ? { inputTokens } : {}),
      ...(outputTokens !== undefined ? { outputTokens } : {}),
      updatedAt: DateTime.formatIso(usageEvt.updatedAt),
    };
  }
  if (!turn) {
    return undefined;
  }
  const usedTokens = nonNegativeIntOrUndefined(turn.contextUsedTokens) ?? inputTokens;
  if (usedTokens === undefined) {
    return undefined;
  }
  const maxTokens =
    turn.contextWindowTokens !== null &&
    Number.isFinite(turn.contextWindowTokens) &&
    turn.contextWindowTokens > 0
      ? Math.trunc(turn.contextWindowTokens)
      : null;
  return {
    usedTokens,
    maxTokens,
    ...(inputTokens !== undefined ? { inputTokens } : {}),
    ...(outputTokens !== undefined ? { outputTokens } : {}),
    updatedAt: isoFromMs(turn.finishedAtMs ?? turn.startedAtMs),
  };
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

/**
 * Returns a synthesized `AuthSessionState` granting standard client scopes for the
 * local Tauri-authenticated daemon connection.
 */
export function kingsCodeAuthenticatedSessionState(): AuthSessionState {
  const scopes = [...AuthStandardClientScopes, AuthComputerOperateScope];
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
 * `antigravity`, ...) maps to one. Entries marked `isDaemonDefault` are in
 * `AppSettings::default` in crates/protocol; the rest exist once added from Add provider. Keep
 * the commands in sync with `BUILTIN_INSTALLS` in crates/agents/src/install.rs.
 */
const DRIVER_ACP_AGENTS: ReadonlyArray<{
  readonly driver: ProviderDriverKind;
  readonly defaults: AcpAgentConfig;
  readonly isDaemonDefault?: true;
}> = [
  {
    // Native Claude Code over the CLI's stream-json protocol, the way Claude Code is meant to be embedded.
    driver: ProviderDriverKind.make("claudeAgent"),
    defaults: {
      id: "claude-code",
      displayName: "Claude Code",
      command: "claude",
      args: [],
      defaultModel: "default",
      enabled: true,
      provider: "claude_code",
      env: [],
    },
    isDaemonDefault: true,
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
      env: [],
    },
    isDaemonDefault: true,
  },
  {
    // Native Codex CLI over `codex app-server`; falls back to `codex-acp` when only the ACP adapter is installed.
    driver: ProviderDriverKind.make("codex"),
    defaults: {
      id: "codex-acp",
      displayName: "Codex",
      command: "codex",
      args: [],
      defaultModel: null,
      enabled: true,
      provider: "acp",
      env: [],
    },
    isDaemonDefault: true,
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
      env: [],
    },
    isDaemonDefault: true,
  },
  {
    // `cursor-agent acp`, installed from the ACP registry's `cursor` entry.
    driver: ProviderDriverKind.make("cursor"),
    defaults: {
      id: "cursor-acp",
      displayName: "Cursor (ACP)",
      command: "cursor-agent",
      args: ["acp"],
      defaultModel: null,
      enabled: true,
      provider: "acp",
      env: [],
    },
  },
  {
    // `grok agent stdio`, installed from the ACP registry's `grok-build` entry.
    driver: ProviderDriverKind.make("grok"),
    defaults: {
      id: "grok-acp",
      displayName: "Grok (ACP)",
      command: "grok",
      args: ["agent", "stdio"],
      defaultModel: null,
      enabled: true,
      provider: "acp",
      env: [],
    },
  },
  {
    // Kiro's default engine is a v2 server; V3 speaks ACP. `--auth-method=cli` keeps tokens in
    // Kiro. Installed from the registry's `kiro` entry.
    driver: ProviderDriverKind.make("kiro"),
    defaults: {
      id: "kiro-acp",
      displayName: "Kiro (ACP)",
      command: "kiro-cli",
      args: ["acp", "--agent-engine=v3", "--auth-method=cli"],
      defaultModel: null,
      enabled: true,
      provider: "acp",
      env: [],
    },
  },
  {
    // Muse Code's ACP server (`muse acp`) is behind an experiment flag, set as the ACP
    // registry's `muse-code` entry does.
    driver: ProviderDriverKind.make("muse"),
    defaults: {
      id: "muse-acp",
      displayName: "Muse Code (ACP)",
      command: "muse",
      args: ["acp"],
      defaultModel: null,
      enabled: true,
      provider: "acp",
      env: [{ name: "MUSE_EXPERIMENTAL_ACP", value: "on" }],
    },
  },
  {
    // Pi speaks its own `--mode rpc` protocol; the registry's `pi-acp` adapter bridges it to
    // ACP and runs the `pi` CLI, which must be installed separately.
    driver: ProviderDriverKind.make("pi"),
    defaults: {
      id: "pi-acp",
      displayName: "Pi (ACP)",
      command: "pi-acp",
      args: [],
      defaultModel: null,
      enabled: true,
      provider: "acp",
      env: [],
    },
  },
  {
    // SubQ has no CLI: the daemon calls SubQ's API itself. `command` is only a label; the
    // daemon never runs it. The API key comes from the agent's SUBQ_API_KEY variable.
    driver: ProviderDriverKind.make("subq"),
    defaults: {
      id: "subq",
      displayName: "SubQ",
      command: "subq",
      args: [],
      defaultModel: "subq-savant-latest",
      enabled: true,
      provider: "subq",
      env: [],
    },
  },
  {
    // `fx acp`; fx is not in the ACP registry, so it must already be installed.
    driver: ProviderDriverKind.make("fx"),
    defaults: {
      id: "fx-acp",
      displayName: "fx (ACP)",
      command: "fx",
      args: ["acp"],
      defaultModel: null,
      enabled: true,
      provider: "acp",
      env: [],
    },
  },
];

const ACP_REGISTRY_DRIVER = ProviderDriverKind.make("acpRegistry");
const CLAUDE_AGENT_DRIVER = ProviderDriverKind.make("claudeAgent");
const CODEX_DRIVER = ProviderDriverKind.make("codex");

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
 * Whether `instance` is the default slot of an agent the daemon always keeps (Claude, OpenCode,
 * Codex, Antigravity) with nothing changed except, possibly, its on/off state. Settings →
 * Providers treats such a slot as unconfigured: turned off, it leaves the list
 * and Add provider can bring it back.
 */
export function isUntouchedDaemonDefaultInstance(
  instanceId: string,
  instance: ProviderInstanceConfig,
): boolean {
  const entry = DRIVER_ACP_AGENTS.find(
    (candidate) =>
      candidate.isDaemonDefault && defaultInstanceIdForDriver(candidate.driver) === instanceId,
  );
  if (!entry || instance.driver !== entry.driver) return false;
  const isLegacyCodexName = entry.driver === CODEX_DRIVER && instance.displayName === "Codex (ACP)";
  if (
    instance.displayName !== undefined &&
    instance.displayName !== entry.defaults.displayName &&
    !isLegacyCodexName
  ) {
    return false;
  }
  if (instance.accentColor || (instance.environment?.length ?? 0) > 0) return false;
  // The projection always fills `binaryPath`; any other non-empty field is a user change.
  return Object.entries(asConfigRecord(instance.config)).every(([key, value]) =>
    key === "binaryPath"
      ? value === entry.defaults.command || (entry.driver === CODEX_DRIVER && value === "codex-acp")
      : value === undefined || value === "",
  );
}

/**
 * The daemon agent and model that write commit messages: the Settings text generation model
 * when its provider is enabled and installed, otherwise the first such provider with its cheap
 * generation default, as the Settings page shows. Null when no provider can run.
 */
export function resolveTextGenerationAgent(
  selection: ModelSelection | undefined,
  providers: ReadonlyArray<ServerProvider>,
): {
  readonly agentId: string;
  readonly model: string | null;
  /** The selection's options (effort and other traits); kept only for the selected provider. */
  readonly configValues: ReadonlyArray<AgentConfigValue>;
} | null {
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
  const model = preferred.find(offers) ?? null;
  return {
    agentId: agentIdForInstanceId(provider.instanceId),
    model,
    configValues:
      selected && model !== null && model === selection?.model
        ? configValuesFromSelections(selection.options)
        : [],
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
  readonly configValues: ReadonlyArray<AgentConfigValue>;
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
/**
 * Whether `agent` runs Claude through the `claude-agent-acp` adapter, the daemon's Claude
 * default before native Claude Code replaced it. Saved settings may still hold one.
 */
function isClaudeAcpAdapterAgent(agent: Pick<AcpAgentConfig, "id" | "command">): boolean {
  return agent.id === "claude-agent-acp" || commandBaseName(agent.command) === "claude-agent-acp";
}

function driverForAgent(agent: AcpAgentConfig): ProviderDriverKind {
  if (isNativeClaudeCodeAgent(agent) || isClaudeAcpAdapterAgent(agent)) {
    return CLAUDE_AGENT_DRIVER;
  }
  // The id outlives a changed binary path, so a bundled id or a `<driver>_<label>` instance id
  // decides before the command does.
  const byId = DRIVER_ACP_AGENTS.find(
    (entry) => entry.defaults.id === agent.id || agent.id.startsWith(`${entry.driver}_`),
  );
  if (byId) return byId.driver;
  const baseName = commandBaseName(agent.command);
  if (baseName === "codex" || baseName === "codex-acp") {
    return CODEX_DRIVER;
  }
  const bundled = DRIVER_ACP_AGENTS.find(
    (entry) => commandBaseName(entry.defaults.command) === baseName,
  );
  return bundled ? bundled.driver : ACP_REGISTRY_DRIVER;
}

/**
 * The agent's name when the user chose it, or undefined when it is still the daemon's bundled
 * default (`Claude Code (ACP)`, ...), so the UI shows the driver's own label ("Claude") as T3
 * Code does.
 */
function customDisplayName(agent: AcpAgentConfig, driver: ProviderDriverKind): string | undefined {
  const name = agent.displayName.trim();
  const isBundledName =
    (driver === CODEX_DRIVER && name === "Codex (ACP)") ||
    DRIVER_ACP_AGENTS.some(
      (entry) => entry.driver === driver && entry.defaults.displayName === name,
    );
  return name && !isBundledName ? name : undefined;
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
 * milliseconds, which is why the schema encoder is needed. `providerInstances` holds only each
 * instance's UI overlay (see `providerInstanceOverlay`); the daemon's ACP agent list owns the
 * rest. Throws if a value fails the schema.
 */
function encodeUiServerSettings(settings: ServerSettings) {
  const { outboundNotifications: _outboundNotifications, ...encoded } =
    Schema.encodeSync(ServerSettings)(settings);
  return encoded;
}

const decodeProviderInstanceOverlay = Schema.decodeUnknownOption(ProviderInstanceConfig);

/**
 * Decodes the stored UI settings blob, filling missing fields with defaults. A blob that no
 * longer decodes is logged and replaced by defaults so the server still connects.
 */
function decodeStoredUiServerSettings(stored: unknown): Effect.Effect<ServerSettings> {
  // Null until the first save, so there is nothing to decode and nothing to log.
  if (stored === null || stored === undefined) return Effect.succeed(DEFAULT_SERVER_SETTINGS);
  // Provider overlays decode one by one, so a stale entry is dropped instead of failing the
  // whole decode.
  const storedRecord = stored as Record<string, unknown>;
  const { providerInstances: storedOverlays, ...uiSettings } = storedRecord;
  const overlays: Record<string, ProviderInstanceConfig> = {};
  for (const [instanceId, overlay] of Object.entries(asConfigRecord(storedOverlays))) {
    const decoded = decodeProviderInstanceOverlay(overlay);
    if (decoded._tag === "Some") overlays[instanceId] = decoded.value;
  }
  return Schema.decodeEffect(ServerSettings)(uiSettings).pipe(
    Effect.map((settings): ServerSettings => ({
      ...settings,
      providerInstances: overlays as ServerSettings["providerInstances"],
    })),
    Effect.catch((cause) =>
      Effect.logWarning(
        `Ignoring stored UI server settings that no longer decode: ${String(cause)}`,
      ).pipe(Effect.as(DEFAULT_SERVER_SETTINGS)),
    ),
  );
}

/**
 * Agent variable naming the ACP auth method the daemon sends `authenticate` with after
 * `initialize`, before any session opens (`ACP_AUTH_METHOD_ENV` in crates/agents/src/acp.rs).
 */
const ACP_AUTH_METHOD_ENV = "KINGSCODE_ACP_AUTH_METHOD";

/** Launch command prefix of agents installed from the ACP registry (`REGISTRY_COMMAND_PREFIX`). */
const REGISTRY_COMMAND_PREFIX = "kingscode-acp-";
const REGISTRY_AGENT_ID_PATTERN = /^[a-z0-9][a-z0-9._-]*$/;

/**
 * Settings fields that only set an environment variable on the agent process. The daemon's
 * per-agent env holds their values, and the settings form shows them as these fields.
 */
function envBackedConfigFields(
  driver: ProviderDriverKind,
  config: Readonly<Record<string, unknown>>,
): ReadonlyArray<{ readonly key: string; readonly name: string }> {
  switch (driver) {
    case "codex":
      return [{ key: "homePath", name: "CODEX_HOME" }];
    case "claudeAgent":
      return [
        { key: "homePath", name: "CLAUDE_CONFIG_DIR" },
        // Claude Code compacts once the context nears this many tokens.
        { key: "autoCompactWindow", name: "CLAUDE_CODE_AUTO_COMPACT_WINDOW" },
      ];
    case "antigravity":
      // The key's variable depends on the sign-in method,
      // and the daemon authenticates with the method before each session (agy picks its
      // credential source from it).
      return [
        { key: "authMethod", name: ACP_AUTH_METHOD_ENV },
        {
          key: "apiKey",
          name: config.authMethod === "agent-platform" ? "GOOGLE_API_KEY" : "GEMINI_API_KEY",
        },
        { key: "gcpProject", name: "GOOGLE_CLOUD_PROJECT" },
        { key: "gcpLocation", name: "GOOGLE_CLOUD_LOCATION" },
      ];
    default:
      return [];
  }
}

/** Drivers whose settings form has a "Launch arguments" field. */
const LAUNCH_ARGS_DRIVERS: ReadonlySet<string> = new Set(["codex", "claudeAgent"]);

/** The command and arguments an agent of this kind runs before the user changes anything. */
function defaultLaunchForAgent(
  agentId: string,
  driver: ProviderDriverKind,
  provider: ProviderKind,
): { readonly command: string; readonly args: ReadonlyArray<string> } | null {
  if (provider === "claude_code") return { command: "claude", args: [] };
  if (driver === CLAUDE_AGENT_DRIVER) return { command: "claude-agent-acp", args: [] };
  const bundled =
    DRIVER_ACP_AGENTS.find((entry) => entry.defaults.id === agentId) ??
    DRIVER_ACP_AGENTS.find((entry) => entry.driver === driver);
  return bundled ? { command: bundled.defaults.command, args: bundled.defaults.args } : null;
}

/** Joins arguments so `tokenizeCliArgs` reads them back unchanged. */
export function formatLaunchArgs(args: ReadonlyArray<string>): string {
  return args
    .map((arg) =>
      /^[A-Za-z0-9_@%+=:,./-]+$/.test(arg) ? arg : `'${arg.replaceAll("'", `'\\''`)}'`,
    )
    .join(" ");
}

function asConfigRecord(config: unknown): Record<string, unknown> {
  return config !== null && typeof config === "object" && !Array.isArray(config)
    ? (config as Record<string, unknown>)
    : {};
}

/** Config keys the daemon's agent record owns, so the stored UI overlay leaves them out. */
function daemonOwnedConfigKeys(
  driver: ProviderDriverKind,
  config: Readonly<Record<string, unknown>>,
): ReadonlySet<string> {
  return new Set([
    "binaryPath",
    "launchArgs",
    "source",
    "agentId",
    "commandPath",
    "commandArgs",
    ...envBackedConfigFields(driver, config).map((field) => field.key),
  ]);
}

/** The ACP registry id a `kingscode-acp-<id>` launch command installs, if it is one. */
function registryAgentIdForCommand(command: string): string | null {
  const trimmed = command.trim();
  if (!trimmed.startsWith(REGISTRY_COMMAND_PREFIX)) return null;
  const agentId = trimmed.slice(REGISTRY_COMMAND_PREFIX.length);
  return REGISTRY_AGENT_ID_PATTERN.test(agentId) ? agentId : null;
}

/**
 * Projects the daemon's ACP agents into the `providerInstances` settings map the UI edits.
 * The daemon supplies the name, on/off state, command, arguments and environment; `overlays`
 * (the UI settings blob's `providerInstances`) supplies the accent color, which variables are
 * sensitive, and every other config field.
 */
export function providerInstancesFromAgents(
  agents: ReadonlyArray<AcpAgentConfig>,
  overlays: ServerSettings["providerInstances"] = {},
): ServerSettings["providerInstances"] {
  const instances: Record<string, ProviderInstanceConfig> = {};
  for (const agent of agents) {
    const driver = driverForAgent(agent);
    const instanceId = instanceIdForAgentId(agent.id);
    const overlay = overlays[instanceId];
    const usableOverlay = overlay?.driver === driver ? overlay : undefined;
    // The sign-in method lives in the agent's environment and decides which variable holds
    // Antigravity's API key, so it is read back first.
    const authMethod = agent.env?.find((variable) => variable.name === ACP_AUTH_METHOD_ENV)?.value;
    const overlayConfig = {
      ...asConfigRecord(usableOverlay?.config),
      ...(authMethod ? { authMethod } : {}),
    };
    const bundledEnv = DRIVER_ACP_AGENTS.find((entry) => entry.driver === driver)?.defaults.env;
    const sensitiveNames = new Set(
      (usableOverlay?.environment ?? [])
        .filter((variable) => variable.sensitive)
        .map((variable) => variable.name),
    );
    const keyByEnvName = new Map(
      envBackedConfigFields(driver, overlayConfig).map((field) => [field.name, field.key]),
    );
    const envBackedConfig: Record<string, string> = {};
    const environment: Array<ProviderInstanceEnvironmentVariable> = [];
    for (const variable of agent.env ?? []) {
      const configKey = keyByEnvName.get(variable.name);
      const isBundledDefault = bundledEnv?.some(
        (preset) => preset.name === variable.name && preset.value === variable.value,
      );
      if (configKey !== undefined) {
        envBackedConfig[configKey] = variable.value;
      } else if (!isBundledDefault) {
        environment.push({
          name: variable.name,
          value: variable.value,
          sensitive: sensitiveNames.has(variable.name),
        });
      }
    }

    let config: Record<string, unknown>;
    const registryAgentId =
      driver === ACP_REGISTRY_DRIVER ? registryAgentIdForCommand(agent.command) : null;
    if (registryAgentId) {
      config = { ...overlayConfig, source: "registry", agentId: registryAgentId };
    } else if (driver === ACP_REGISTRY_DRIVER) {
      config = {
        ...overlayConfig,
        source: "local",
        commandPath: agent.command,
        commandArgs: agent.args,
      };
    } else {
      const defaults = defaultLaunchForAgent(agent.id, driver, agent.provider);
      const defaultArgs = defaults?.args ?? [];
      const hasDefaultPrefix = defaultArgs.every((arg, index) => agent.args[index] === arg);
      const extraArgs = hasDefaultPrefix ? agent.args.slice(defaultArgs.length) : agent.args;
      config = {
        ...overlayConfig,
        ...envBackedConfig,
        binaryPath: agent.command,
        ...(LAUNCH_ARGS_DRIVERS.has(driver) && extraArgs.length > 0
          ? { launchArgs: formatLaunchArgs(extraArgs) }
          : {}),
      };
    }

    instances[instanceId] = {
      driver,
      ...(customDisplayName(agent, driver)
        ? { displayName: customDisplayName(agent, driver) }
        : {}),
      ...(usableOverlay?.accentColor ? { accentColor: usableOverlay.accentColor } : {}),
      ...(environment.length > 0 ? { environment } : {}),
      enabled: agent.enabled,
      config,
    };
  }
  return instances as ServerSettings["providerInstances"];
}

/**
 * The part of a provider instance the daemon's agent record cannot hold, kept in the UI
 * settings blob: accent color, sensitive variable names (never their values), and config
 * fields other than the command, arguments and environment-backed ones.
 */
export function providerInstanceOverlay(instance: ProviderInstanceConfig): ProviderInstanceConfig {
  const config = asConfigRecord(instance.config);
  const ownedKeys = daemonOwnedConfigKeys(instance.driver, config);
  const overlayConfig = Object.fromEntries(
    Object.entries(config).filter(([key]) => !ownedKeys.has(key)),
  );
  const sensitive = (instance.environment ?? [])
    .filter((variable) => variable.sensitive)
    .map((variable) => ({ name: variable.name, value: "", sensitive: true }));
  return {
    driver: instance.driver,
    ...(instance.accentColor ? { accentColor: instance.accentColor } : {}),
    ...(sensitive.length > 0 ? { environment: sensitive } : {}),
    ...(Object.keys(overlayConfig).length > 0 ? { config: overlayConfig } : {}),
  };
}

/**
 * The launch an `acpRegistry` instance asks for: its local command, or for a registry agent
 * (`source` "registry", the default) the `kingscode-acp-<agentId>` launcher the daemon installs,
 * unless an executable override is set. Null when the agent or command is missing or invalid.
 */
export function readAcpRegistryLaunch(
  config: unknown,
): { readonly command: string; readonly args: Array<string> } | null {
  const { source, agentId, commandPath, commandArgs } = asConfigRecord(config);
  const override = typeof commandPath === "string" ? commandPath.trim() : "";
  const args = Array.isArray(commandArgs)
    ? commandArgs.filter((arg): arg is string => typeof arg === "string")
    : [];
  if (source === "local") return override ? { command: override, args } : null;
  const registryId = typeof agentId === "string" ? agentId.trim() : "";
  if (!REGISTRY_AGENT_ID_PATTERN.test(registryId) || registryId.length > 128) return null;
  return override
    ? { command: override, args }
    : { command: `${REGISTRY_COMMAND_PREFIX}${registryId}`, args: [] };
}

/**
 * The agent environment an instance asks for: its variables plus the environment-backed
 * config fields, which win over a variable of the same name. A redacted value keeps what the
 * daemon already stores.
 *
 * @throws Error for a secret reference, which KingsCode cannot resolve.
 */
function agentEnvForInstance(
  instance: ProviderInstanceConfig,
  existing: AcpAgentConfig | undefined,
): Array<AcpAgentEnvVar> {
  const storedValues = new Map(
    (existing?.env ?? []).map((variable) => [variable.name, variable.value]),
  );
  const valuesByName = new Map<string, string>();
  for (const variable of instance.environment ?? []) {
    if (typeof variable.value !== "string") {
      throw new Error(
        `KingsCode can't read secret references yet. Paste the value of ${variable.name} instead.`,
      );
    }
    const keepsStored = variable.valueRedacted === true && variable.value === "";
    valuesByName.set(
      variable.name,
      keepsStored ? (storedValues.get(variable.name) ?? "") : variable.value,
    );
  }
  const config = asConfigRecord(instance.config);
  for (const field of envBackedConfigFields(instance.driver, config)) {
    const value = config[field.key];
    if (value === undefined || value === "") continue;
    if (typeof value !== "string") {
      throw new Error(
        "KingsCode can't read secret references yet. Paste the value into the field instead.",
      );
    }
    if (value.trim()) valuesByName.set(field.name, value.trim());
  }
  return [...valuesByName].map(([name, value]) => ({ name, value }));
}

/**
 * Applies a settings-panel provider instance change to the daemon's ACP agent list.
 * Removing a bundled driver's default instance resets it to its defaults instead. An instance
 * sent without `config` and `environment` keeps the agent's stored launch and environment.
 *
 * @throws Error when the driver cannot run on the daemon, `create` reuses an existing id, or a
 *   variable is a secret reference.
 */
export function applyProviderInstanceMutationToAgents(
  agents: ReadonlyArray<AcpAgentConfig>,
  mutation: ProviderInstanceMutation,
): Array<AcpAgentConfig> {
  const agentId = agentIdForInstanceId(mutation.instanceId);
  const existing = agents.find((agent) => agent.id === agentId);
  const bundledEntry = DRIVER_ACP_AGENTS.find((entry) => entry.defaults.id === agentId);
  const bundledDefault = bundledEntry?.defaults;

  if (mutation.operation === "remove") {
    // The daemon's own defaults always exist; other drivers' agents come and go.
    if (bundledEntry?.isDaemonDefault) {
      return agents.map((agent) => (agent.id === agentId ? { ...bundledEntry.defaults } : agent));
    }
    return agents.filter((agent) => agent.id !== agentId);
  }

  // A turned-off daemon default is hidden from Settings, so Add provider re-enables it in place.
  const isHiddenDaemonDefault = bundledEntry?.isDaemonDefault === true && !existing?.enabled;
  if (mutation.operation === "create" && existing && !isHiddenDaemonDefault) {
    throw new Error(`A provider named '${mutation.instanceId}' already exists.`);
  }

  const { instance } = mutation;
  const bundledDriver = DRIVER_ACP_AGENTS.find((entry) => entry.driver === instance.driver);
  const localCommand =
    instance.driver === ACP_REGISTRY_DRIVER ? readAcpRegistryLaunch(instance.config) : null;
  if (!bundledDriver && !localCommand) {
    const driverName = PROVIDER_DISPLAY_NAMES[instance.driver] ?? instance.driver;
    throw new Error(
      instance.driver !== ACP_REGISTRY_DRIVER
        ? `KingsCode can't run ${driverName} yet: it has no ACP server KingsCode can launch.`
        : asConfigRecord(instance.config).source === "local"
          ? "Enter the command that starts the ACP agent."
          : "Enter the ACP registry agent ID (lowercase letters, digits, '.', '_' or '-').",
    );
  }

  const provider: ProviderKind = localCommand
    ? "acp"
    : (existing?.provider ??
      (mutation.instanceId === "claude-code"
        ? "claude_code"
        : (bundledDriver?.defaults.provider ?? "acp")));
  const defaults = localCommand ?? defaultLaunchForAgent(agentId, instance.driver, provider);
  const keepsExistingLaunch =
    existing !== undefined &&
    !localCommand &&
    instance.config === undefined &&
    driverForAgent(existing) === instance.driver;
  let launch: { readonly command: string; readonly args: ReadonlyArray<string> };
  if (localCommand) {
    launch = localCommand;
  } else if (keepsExistingLaunch) {
    launch = { command: existing.command, args: existing.args };
  } else {
    // An emptied field is omitted from config, which means "use the default".
    const config = asConfigRecord(instance.config);
    const binaryPath = typeof config.binaryPath === "string" ? config.binaryPath.trim() : "";
    const defaultArgs = defaults?.args ?? [];
    const launchArgs = typeof config.launchArgs === "string" ? config.launchArgs : "";
    launch = {
      command: binaryPath || defaults?.command || mutation.instanceId,
      args: LAUNCH_ARGS_DRIVERS.has(instance.driver)
        ? [...defaultArgs, ...tokenizeCliArgs(launchArgs)]
        : existing && driverForAgent(existing) === instance.driver
          ? existing.args
          : defaultArgs,
    };
  }
  const keepsExistingEnv = instance.config === undefined && instance.environment === undefined;
  const next: AcpAgentConfig = {
    id: agentId,
    // The form omits a cleared name, which means "use the default".
    displayName:
      instance.displayName ??
      bundledDefault?.displayName ??
      (provider === "claude_code" ? "Claude Code" : undefined) ??
      bundledDriver?.defaults.displayName ??
      existing?.displayName ??
      mutation.instanceId,
    command: launch.command,
    args: [...launch.args],
    defaultModel: existing?.defaultModel ?? bundledDriver?.defaults.defaultModel ?? null,
    enabled: resolveProviderInstanceEnabled(instance),
    provider,
    env: keepsExistingEnv
      ? (existing?.env ?? bundledDriver?.defaults.env ?? [])
      : withBundledEnv(agentEnvForInstance(instance, existing), bundledDriver?.defaults.env),
  };
  return existing
    ? agents.map((agent) => (agent.id === agentId ? next : agent))
    : [...agents, next];
}

/**
 * Gives a Codex account added with "Continue with ChatGPT" (`setupMode: "managed"`) its own
 * `CODEX_HOME` under KingsCode's data directory, so its sign-in never replaces another Codex
 * account's. The daemon creates the folder before Codex starts. Other mutations are returned
 * unchanged.
 */
export function withManagedCodexHome(
  mutation: ProviderInstanceMutation,
  dataDir: string,
): ProviderInstanceMutation {
  if (mutation.operation !== "create" || mutation.instance.driver !== "codex") return mutation;
  const config = asConfigRecord(mutation.instance.config);
  const homePath = typeof config.homePath === "string" ? config.homePath.trim() : "";
  if (config.setupMode !== "managed" || homePath) return mutation;
  const root = dataDir.trim().replace(/\/+$/, "");
  if (!root.startsWith("/")) return mutation;
  return {
    ...mutation,
    instance: {
      ...mutation.instance,
      config: { ...config, homePath: `${root}/codex-accounts/${mutation.instanceId}` },
    },
  };
}

/**
 * Adds a driver's required variables (such as Muse's ACP flag) that `env` does not set. The
 * settings form hides them, so a save would otherwise drop them.
 */
function withBundledEnv(
  env: Array<AcpAgentEnvVar>,
  bundled: ReadonlyArray<AcpAgentEnvVar> | undefined,
): Array<AcpAgentEnvVar> {
  const missing = (bundled ?? []).filter(
    (preset) => !env.some((variable) => variable.name === preset.name),
  );
  return [...missing, ...env];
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
function optionDescriptorsFromOptions(
  options: ReadonlyArray<AgentConfigOption>,
): Array<ProviderOptionDescriptor> {
  return options.flatMap((option): Array<ProviderOptionDescriptor> => {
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

function capabilitiesFromOptions(
  options: ReadonlyArray<AgentConfigOption>,
): ServerProviderModel["capabilities"] {
  const optionDescriptors = optionDescriptorsFromOptions(options);
  return optionDescriptors.length > 0 ? { optionDescriptors } : null;
}

/**
 * The picker's models for an agent. Until a probe reports a model option, the agent's default
 * model stands in so threads can still be started.
 */
export function modelsForAgent(
  agent: AcpAgentConfig,
  probe: AgentProbe | undefined,
  customModels: unknown = [],
): Array<ServerProviderModel> {
  const fallbackCapabilities = probe ? capabilitiesFromOptions(probe.configOptions) : null;
  const modelConfigOptions = probe?.modelConfigOptions;
  const modelOption = probe?.configOptions.find((option) => option.category === "model");
  const models = (modelOption ? usableChoices(modelOption) : []).map((choice) => {
    const modelSpecificOptions = modelConfigOptions?.[choice.value];
    return {
      slug: choice.value,
      name: choice.name,
      isCustom: false,
      isDefault: choice.value === modelOption?.currentValue?.trim(),
      capabilities:
        modelSpecificOptions !== undefined
          ? capabilitiesFromOptions(modelSpecificOptions)
          : fallbackCapabilities,
    };
  });
  const listedModels: Array<ServerProviderModel> =
    models.length > 0
      ? models
      : [
          {
            slug: agent.defaultModel?.trim() || agent.id,
            name: agent.defaultModel?.trim() || agent.id,
            isCustom: false,
            isDefault: true,
            capabilities: fallbackCapabilities,
          },
        ];
  // Models added under Settings → Providers, after the agent's own, without repeats.
  const seenSlugs = new Set(listedModels.map((model) => model.slug));
  const customEntries = Array.isArray(customModels) ? customModels : [];
  for (const entry of customEntries) {
    const slug = (typeof entry === "string" ? entry : asConfigRecord(entry).slug) ?? "";
    if (typeof slug !== "string" || !slug.trim() || seenSlugs.has(slug.trim())) continue;
    const name = typeof entry === "string" ? undefined : asConfigRecord(entry).name;
    seenSlugs.add(slug.trim());
    listedModels.push({
      slug: slug.trim(),
      name: typeof name === "string" && name.trim() ? name.trim() : slug.trim(),
      isCustom: true,
      isDefault: false,
      // A custom model keeps the options the user set for it; the agent's own apply otherwise.
      capabilities: (asConfigRecord(entry).capabilities ??
        fallbackCapabilities) as ServerProviderModel["capabilities"],
    });
  }
  return listedModels;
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
  codex: "Codex isn't installed yet. Install it from Settings → Providers.",
  "codex-acp": "Codex isn't installed yet. Install it from Settings → Providers.",
  agy: "Antigravity isn't installed yet. Install it from Settings → Providers.",
  "cursor-agent": "Cursor isn't installed yet. Install it from Settings → Providers.",
  grok: "Grok isn't installed yet. Install it from Settings → Providers.",
  "kiro-cli": "Kiro isn't installed yet. Install it from Settings → Providers.",
  muse: "Muse Code isn't installed yet. Install it from Settings → Providers.",
  "pi-acp":
    "The pi ACP adapter isn't installed yet. Install it from Settings → Providers; it also needs the pi CLI (npm install -g @earendil-works/pi-coding-agent).",
  fx: "fx isn't installed. Install the fx CLI, then refresh.",
};

/** Launch commands the daemon can install (`BUILTIN_INSTALLS` in crates/agents/src/install.rs). */
const MANAGED_INSTALL_COMMANDS = new Set([
  "claude-agent-acp",
  "codex",
  "codex-acp",
  "opencode",
  "agy",
  "cursor-agent",
  "grok",
  "kiro-cli",
  "muse",
  "pi-acp",
]);

/** Whether the daemon can install `command`: a built-in driver's, or a registry agent's. */
function hasManagedInstall(command: string): boolean {
  return (
    MANAGED_INSTALL_COMMANDS.has(command.trim()) || registryAgentIdForCommand(command) !== null
  );
}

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
  return Schema.decodeEffect(UsageSummary)({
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
/** Skills per agent: user skills, and per project folder the user and project skills together. */
export interface KingsCodeSkillCatalog {
  readonly global: ReadonlyMap<string, ReadonlyArray<AgentSkill>>;
  readonly workspaces: ReadonlyMap<
    string,
    { readonly checkedAt: number; readonly byAgent: ReadonlyMap<string, ReadonlyArray<AgentSkill>> }
  >;
}

const EMPTY_SKILL_CATALOG: KingsCodeSkillCatalog = { global: new Map(), workspaces: new Map() };

export function mapAgentSkill(skill: AgentSkill): ServerProviderSkill {
  return {
    name: skill.name,
    path: skill.path,
    enabled: true,
    scope: skill.scope,
    ...(skill.description?.trim() ? { description: skill.description.trim() } : {}),
    ...(skill.disableModelInvocation ? { userInvocationOnly: true } : {}),
    ...(skill.userInvocable ? {} : { userInvocable: false }),
  };
}

function workspaceSnapshotsFor(
  agentId: string,
  slashCommands: ServerProvider["slashCommands"],
  skills: KingsCodeSkillCatalog,
): Pick<ServerProvider, "workspaceSnapshots"> {
  const snapshots: ServerProviderWorkspaceSnapshot[] = [];
  for (const [cwd, entry] of skills.workspaces) {
    const agentSkills = entry.byAgent.get(agentId);
    if (agentSkills === undefined) continue;
    snapshots.push({
      cwd,
      checkedAt: isoFromMs(entry.checkedAt),
      slashCommands,
      skills: agentSkills.map(mapAgentSkill),
    });
  }
  return snapshots.length > 0 ? { workspaceSnapshots: snapshots } : {};
}

/**
 * Tells the agent where each `$skill` the user picked is defined, so agents that do not load
 * skill folders themselves can read and follow it.
 */
export function appendSkillLocations(
  providerText: string,
  context: OrchestrationMessageContext | undefined,
  skillPaths: ReadonlyMap<string, string>,
): string {
  const lines = (context?.records ?? []).flatMap((record) => {
    if (record.kind !== "skill") return [];
    const name = (record as { readonly name?: unknown }).name;
    if (typeof name !== "string") return [];
    const path = skillPaths.get(name);
    return path ? [`- Skill "${name}" is defined in ${path}. Read it and follow it.`] : [];
  });
  return lines.length === 0 ? providerText : `${providerText}\n\n${[...new Set(lines)].join("\n")}`;
}

export function mapSystemToServerConfig(
  info: SystemInfo,
  envHealth: EnvHealth,
  appSettings: AppSettings,
  serverSettings: ServerSettings = DEFAULT_SERVER_SETTINGS,
  probesByAgentId: ReadonlyMap<string, AgentProbe> = new Map(),
  installsByAgentId: ReadonlyMap<string, AgentInstall> = new Map(),
  keybindings: ResolvedKeybindingsConfig = [],
  issues: ReadonlyArray<ServerConfigIssue> = [],
  latestVersionsByAgentId: ReadonlyMap<string, string> = new Map(),
  skills: KingsCodeSkillCatalog = EMPTY_SKILL_CATALOG,
  availableEditors: ReadonlyArray<EditorId> = [],
  environmentOverride?: {
    readonly environmentId?: EnvironmentId;
    readonly label?: string;
    readonly machine?: ExecutionEnvironmentDescriptor["platform"]["machine"];
    readonly capabilities?: ExecutionEnvironmentDescriptor["capabilities"];
  },
): ServerConfig {
  const rawEnvironmentId = environmentOverride?.environmentId ?? info.environmentId.trim();
  if (rawEnvironmentId.length === 0) {
    throw new Error("KingsCode daemon did not report an environmentId.");
  }
  const environmentId = EnvironmentId.make(rawEnvironmentId);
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
    // Surfaced only when `found` is false (see the `installed` branch below). Only point to
    // Settings → Providers install when managed install is actually supported on this platform.
    const installGuidance =
      canInstall || !MANAGED_INSTALL_COMMANDS.has(agent.command.trim())
        ? MISSING_AGENT_INSTALL_GUIDANCE[agent.command]
        : undefined;
    const unavailableReason =
      (isNativeClaude ? toolStatus?.error : undefined) ??
      installGuidance ??
      toolStatus?.error ??
      `${agent.command} not found on PATH`;
    const probeError = probe?.error?.trim() || toolError;

    const managedVersion = trimInstallString(install?.installedVersion);
    const latestVersion = latestVersionsByAgentId.get(agent.id) ?? null;
    // The accent color lives only in the UI overlay; the picker and composer read it from here.
    const accentColor =
      serverSettings.providerInstances[instanceIdForAgentId(agent.id)]?.accentColor;
    return {
      instanceId: instanceIdForAgentId(agent.id),
      driver,
      displayName:
        customDisplayName(agent, driver) ?? PROVIDER_DISPLAY_NAMES[driver] ?? agent.displayName,
      ...(accentColor ? { accentColor } : {}),
      enabled: agent.enabled,
      installed: found,
      version,
      // Only KingsCode's own installs can be updated from here; a copy the user installed
      // is theirs to update.
      ...(managedVersion
        ? {
            versionAdvisory: {
              status:
                latestVersion === null
                  ? ("unknown" as const)
                  : latestVersion === managedVersion
                    ? ("current" as const)
                    : ("behind_latest" as const),
              currentVersion: managedVersion,
              latestVersion,
              updateCommand: null,
              canUpdate: true,
              checkedAt,
              message: null,
            },
          }
        : {}),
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
      models: modelsForAgent(
        agent,
        probe,
        asConfigRecord(serverSettings.providerInstances[instanceIdForAgentId(agent.id)]?.config)
          .customModels,
      ),
      slashCommands: slashCommandsFromProbe(probe),
      skills: (skills.global.get(agent.id) ?? []).map(mapAgentSkill),
      ...workspaceSnapshotsFor(agent.id, slashCommandsFromProbe(probe), skills),
      ...(probe?.usageLimits ? { usageLimits: usageLimitsFromProbe(probe.usageLimits) } : {}),
    };
  });

  const descriptor: ExecutionEnvironmentDescriptor = {
    environmentId,
    label: environmentOverride?.label?.trim() || "KingsCode Local",
    platform: {
      os: mapPlatformOs(info.os),
      arch: mapPlatformArch(info.arch),
      machine: environmentOverride?.machine ?? "desktop",
    },
    serverVersion: info.version || "0.1.0",
    orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
    capabilities: {
      ...(environmentOverride?.capabilities?.kingsCodePeerLinkProtocol === 1
        ? {
            kingsCodePeerLinkProtocol: 1,
            peerLinks: true,
            ...(environmentOverride.capabilities.peerLinkPairingCodes === true
              ? { peerLinkPairingCodes: true }
              : {}),
          }
        : {}),
      repositoryIdentity: true,
      storageCleanup: true,
      storageCleanupRun: true,
      projectWorktreeCleanup: true,
      settledWorktreeCleanup: true,
      worktreesDirectory: true,
      threadRestartContinuation: true,
      connectionProbe: true,
      threadStop: true,
      threadForceStop: true,
      threadSettlement: true,
      threadSnooze: true,
      threadPinning: true,
      threadPinReorder: true,
      commandOutputStreaming: true,
      // Without this the composer rejects non-image files; the daemon accepts them up to
      // `MAX_FILE_ATTACHMENT_BYTES` (crates/daemon/src/http.rs), which matches this limit.
      fileAttachments: { maxUploadBytes: PROVIDER_SEND_TURN_MAX_FILE_BYTES },
      // Served through the GitHub CLI by `kingsCodePullRequests.ts`.
      pullRequests: true,
      pullRequestChecks: true,
      issues: true,
      serverBrowser: true,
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
    availableEditors: [...availableEditors],
    threadFind: true,
    threadFindProgressive: true,
    shellThreadFamilies: true,
    scratchWorkspaceRoot: `${dataDir}/scratch`,
    ...(info.newProjectsRoot ? { newProjectsRoot: info.newProjectsRoot } : {}),
    observability: {
      logsDirectoryPath: `${dataDir}/logs`,
      localTracingEnabled: false,
      otlpTracesEnabled: false,
      otlpMetricsEnabled: false,
      otlpLogsEnabled: false,
    },
    settings: {
      ...serverSettings,
      outboundNotifications:
        appSettings.outboundNotifications ?? DEFAULT_SERVER_SETTINGS.outboundNotifications,
      providerInstances: providerInstancesFromAgents(
        configuredAgents,
        serverSettings.providerInstances,
      ),
    },
  };
}

/** Converts a KingsCode `Project` record into an `OrchestrationProjectShell`. */
const decodeReceivedProjectIcon = Schema.decodeUnknownOption(ReceivedProjectIcon);

/** The stored icon override, or null when it is missing or one this build cannot read. */
export function decodeProjectIcon(raw: unknown): ProjectIconOverride | null {
  if (raw === null || raw === undefined) return null;
  return Option.getOrNull(decodeReceivedProjectIcon(raw));
}

const REPOSITORY_PROVIDER_BY_HOST: ReadonlyArray<readonly [RegExp, string]> = [
  [/^github\.com$/, "github"],
  [/^gitlab\./, "gitlab"],
  [/^bitbucket\.org$/, "bitbucket"],
  [/^(?:dev\.azure\.com|[^.]+\.visualstudio\.com)$/, "azure-devops"],
  [/^codeberg\.org$/, "forgejo"],
];

/**
 * A project's `RepositoryIdentity` from its repository's primary remote (`git.project_identities`),
 * which sidebar grouping keys on (`host/owner/name`). A repository without a remote has none.
 */
export function repositoryIdentityFromGit(
  identity: Pick<GitProjectIdentity, "rootPath" | "remoteName" | "remoteUrl">,
): RepositoryIdentity | null {
  const remoteUrl = identity.remoteUrl?.trim();
  const remoteName = identity.remoteName?.trim();
  if (!remoteUrl || !remoteName) return null;
  const parsed = parseGitRemoteRepository(remoteUrl);
  if (parsed === null) return null;
  const segments = parsed.path.split("/");
  const name = segments.at(-1);
  const owner = segments.slice(0, -1).join("/");
  const provider = REPOSITORY_PROVIDER_BY_HOST.find(([pattern]) => pattern.test(parsed.host))?.[1];
  return {
    canonicalKey: `${parsed.host}/${parsed.path}`,
    locator: { source: "git-remote", remoteName, remoteUrl },
    webUrl: `https://${parsed.host}/${parsed.path}`,
    rootPath: identity.rootPath,
    displayName: parsed.path,
    ...(provider ? { provider: SourceControlProviderKind.make(provider) } : {}),
    ...(owner ? { owner } : {}),
    ...(name ? { name } : {}),
  };
}

export function mapProjectToShell(
  project: DaemonProject,
  repositoryIdentity?: RepositoryIdentity | null,
): OrchestrationProjectShell {
  const setupCommand = project.setupScript?.trim();
  const projectIcon = decodeProjectIcon(project.projectIcon);
  return {
    ...(repositoryIdentity ? { repositoryIdentity } : {}),
    ...(project.faviconPath ? { faviconPath: project.faviconPath } : {}),
    ...(projectIcon ? { projectIcon } : {}),
    ...(project.trackedFolders && project.trackedFolders.length > 0
      ? {
          trackedFolders: project.trackedFolders.map((folder) => ({
            path: folder.path,
            name: folder.name,
          })),
        }
      : {}),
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

/**
 * A thread's model and the session options the daemon stored for it, such as a delegated
 * subagent's reasoning effort, so the composer shows what the thread runs with.
 */
function threadModelSelection(
  thread: DaemonThread,
  instanceId: ProviderInstanceId,
): ModelSelection {
  const options = (thread.configValues ?? []).map(({ configId, value }) => ({
    id: configId,
    value,
  }));
  return {
    instanceId,
    model: thread.model?.trim() || thread.providerAgentId || "default",
    ...(options.length > 0 ? { options } : {}),
  };
}

/** Converts a KingsCode `Thread` record into an `OrchestrationV2ThreadShell`. */
export function mapThreadToShell(
  thread: DaemonThread,
  pendingApprovalsCount: number = 0,
  autoResumeLimitedThreads: boolean = false,
): OrchestrationV2ThreadShell {
  const threadId = ThreadId.make(thread.id);
  const instanceId = instanceIdForAgentId(thread.providerAgentId || "opencode");
  const modelSelection = threadModelSelection(thread, instanceId);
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
          kind: thread.pendingRequestKind === "user_input" ? "user_input" : "permission",
          createdAt: updatedAt,
          blocking: true,
        }
      : null;

  const isDelegatedSubagent = Boolean(thread.subagent);
  return {
    createdBy: isDelegatedSubagent ? "agent" : "user",
    creationSource: isDelegatedSubagent ? "mcp" : "web",
    id: threadId,
    projectId: ProjectId.make(thread.projectId),
    title: thread.title.trim() || "New Thread",
    providerInstanceId: instanceId,
    modelSelection,
    runtimeMode: thread.runtimeMode,
    interactionMode: thread.interactionMode,
    branch: thread.branch?.trim() ? thread.branch : null,
    worktreePath: thread.worktreePath?.trim() ? thread.worktreePath : null,
    ...threadLinkShellFields(thread),
    lineage: mapThreadForkLineage(thread, threadId),
    forkedFrom: mapThreadForkedFrom(thread),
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
    ...mapThreadOrganization(thread),
    ...mapThreadUsageLimit(thread, autoResumeLimitedThreads),
    deletedAt: null,
  };
}

/**
 * A thread's usage limit as shell fields: the sidebar reads `lastErrorClass` to show "limited",
 * and the recovery banner reads `limitRecovery` (with `snoozedUntil`, which the thread's
 * organization supplies). With no choice of its own, a thread follows the global
 * "Resume after usage limits" setting, as the daemon's auto-resume does.
 */
export function mapThreadUsageLimit(
  thread: Pick<DaemonThread, "usageLimit">,
  autoResumeLimitedThreads: boolean,
): Pick<
  OrchestrationV2ThreadShell,
  "lastErrorClass" | "lastErrorCode" | "usageLimitResetAt" | "limitRecovery"
> {
  const limit = thread.usageLimit;
  if (limit === undefined || limit === null) return {};
  const resetAt = limit.resetAtMs === null ? null : isoFromMs(limit.resetAtMs);
  return {
    lastErrorClass: "usage_limit",
    lastErrorCode: null,
    usageLimitResetAt: resetAt,
    limitRecovery:
      resetAt === null
        ? null
        : {
            runId: RunId.make(limit.turnId),
            resetAt,
            autoResume: limit.autoResume ?? autoResumeLimitedThreads,
            ...(limit.snooze ? { snooze: true } : {}),
          },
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

/**
 * A daemon pull request as T3's resolved pull request. Throws when gh reported a state T3 has
 * no name for, which `parse_gh_pr_json` already rules out.
 */
function mapDaemonResolvedPullRequest(
  pullRequest: DaemonGitPullRequestStatus,
): GitResolvePullRequestResult["pullRequest"] {
  const state = pullRequest.state;
  if (state !== "open" && state !== "closed" && state !== "merged") {
    throw new Error(`Unknown pull request state '${state}'.`);
  }
  return {
    number: pullRequest.number,
    title: pullRequest.title.trim() || `#${pullRequest.number}`,
    url: pullRequest.url,
    baseBranch: pullRequest.baseRef,
    headBranch: pullRequest.headRef,
    state,
  };
}

function mapDaemonGitRunStackedResult(
  res: DaemonGitRunStackedActionResult,
): GitRunStackedActionResult {
  const action = res.action as GitRunStackedActionInput["action"];
  const pullRequest = res.pullRequest ?? null;
  if (pullRequest !== null && res.prStatus !== "skipped_not_requested") {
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
        status: res.prStatus as GitRunStackedActionResult["pr"]["status"],
        url: pullRequest.url,
        number: pullRequest.number,
        baseBranch: pullRequest.baseRef,
        headBranch: pullRequest.headRef,
        ...(pullRequest.title.trim() ? { title: pullRequest.title.trim() } : {}),
      },
      toast: {
        title:
          res.prStatus === "created"
            ? `Opened pull request #${pullRequest.number}`
            : `Pull request #${pullRequest.number} is already open`,
        ...(pullRequest.title.trim() ? { description: pullRequest.title.trim() } : {}),
        cta: { kind: "open_pr", label: "View pull request", url: pullRequest.url },
      },
    };
  }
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

function mapDaemonPtySnapshot(
  s: PtySessionSnapshot,
  binaryOutput = false,
): TerminalSessionSnapshot {
  const history = binaryOutput
    ? ""
    : new TextDecoder("utf-8", { ignoreBOM: true }).decode(decodeBase64Bytes(s.historyBase64));
  return {
    threadId: ThreadId.make(s.threadId),
    terminalId: s.terminalId,
    cwd: s.cwd,
    worktreePath: s.worktreePath,
    status: s.status as TerminalSessionSnapshot["status"],
    pid: s.pid,
    supportsConditionalWrites: false,
    history,
    ...(binaryOutput ? { historyBase64: s.historyBase64 } : {}),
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
  readonly projectRootPath?: string | null | undefined;
  readonly subagentChildren?: ReadonlyArray<DaemonThread>;
  /** First `turnIndex` whose content events are loaded; turns before it are outside the window. */
  readonly historyStartTurnIndex?: number | null;
}

/**
 * Finds where an `app_owned` subagent card belongs in `workingRawItems`: right after its
 * matching `delegate_task` tool item when present, otherwise at the end of its owning turn (or
 * before the first later turn) so it never jumps to the tail of the timeline.
 */
function findSubagentTimelineInsertIndex(
  items: ReadonlyArray<OrchestrationV2TurnItem>,
  taskId: string,
  runId: RunId | null,
  turnById: ReadonlyMap<string, DaemonTurn>,
): number {
  for (let i = items.length - 1; i >= 0; i -= 1) {
    const candidate = items[i];
    if (
      candidate?.type === "dynamic_tool" &&
      typeof candidate.output === "string" &&
      candidate.output.includes(taskId)
    ) {
      return i + 1;
    }
  }
  if (runId === null) {
    return -1;
  }
  for (let i = items.length - 1; i >= 0; i -= 1) {
    if (items[i]?.runId === runId) {
      return i + 1;
    }
  }
  const targetTurn = turnById.get(runId);
  if (targetTurn !== undefined) {
    for (let i = 0; i < items.length; i += 1) {
      const candidateRunId = items[i]?.runId;
      if (candidateRunId === null || candidateRunId === undefined) continue;
      const candidateTurn = turnById.get(candidateRunId);
      if (candidateTurn !== undefined && candidateTurn.turnIndex > targetTurn.turnIndex) {
        return i;
      }
    }
  }
  return -1;
}

const decodeMessageContextOption = Schema.decodeUnknownOption(OrchestrationMessageContext);

/** The synthetic run id a thread's failed worktree setup is shown under. */
export function setupRetryRunId(threadId: string): RunId {
  return RunId.make(`setup-${threadId}`);
}

/**
 * The daemon marks the `/compact` its idle compaction timer sends with
 * `{ idleCompaction: "beforeCacheExpires" }` in the message context, so the UI labels it.
 */
export function idleCompactionFieldOf(contextJson: unknown): {
  readonly idleCompaction?: OrchestrationV2IdleCompaction;
} {
  if (typeof contextJson !== "object" || contextJson === null) return {};
  const mode = (contextJson as { readonly idleCompaction?: unknown }).idleCompaction;
  return mode === "beforeCacheExpires" || mode === "onReturn" ? { idleCompaction: mode } : {};
}

/**
 * The KingsCode MCP server's thread reader (`crates/daemon/src/mcp/tools/threads.rs`), named
 * for a referenced thread or response whose text could not be inlined.
 */
const KINGSCODE_THREAD_READ_TOOL: ComposerContextThreadReadTool = {
  name: "thread_read",
  paging: "beforeSeq=nextBeforeSeq",
};

function buildSendContextPayload(
  text: string,
  context: OrchestrationMessageContext | undefined,
  inline?: ComposerContextInlineContent,
  skillPaths: ReadonlyMap<string, string> = new Map(),
): { readonly providerText?: string; readonly contextJson?: JsonValue } {
  if (!context || context.records.length === 0) {
    return {};
  }
  return {
    providerText: appendSkillLocations(
      projectComposerContextForProvider({
        text,
        records: context.records,
        ...(inline ? { inline } : {}),
        readTool: KINGSCODE_THREAD_READ_TOOL,
      }),
      context,
      skillPaths,
    ),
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

/**
 * A thread's lineage: delegated subagent child (`thread.subagent`) or forked thread
 * (`forkedFromThreadId`). Kept even if the parent/source has since been deleted.
 */
function mapThreadForkLineage(
  thread: DaemonThread,
  threadId: ThreadId,
): OrchestrationV2AppThread["lineage"] {
  const subagentParent = thread.subagent?.parentThreadId?.trim();
  if (subagentParent) {
    return {
      parentThreadId: ThreadId.make(subagentParent),
      relationshipToParent: "subagent",
      rootThreadId: ThreadId.make(subagentParent),
      ...(thread.botId ? { botId: thread.botId } : {}),
    };
  }
  const parent = thread.forkedFromThreadId?.trim();
  return parent
    ? {
        parentThreadId: ThreadId.make(parent),
        relationshipToParent: "fork",
        rootThreadId: ThreadId.make(parent),
        // A side chat lives inside its source's view, not in thread lists.
        ...(thread.sideChat === true ? { sideChat: true } : {}),
        ...(thread.botId ? { botId: thread.botId } : {}),
      }
    : {
        parentThreadId: null,
        relationshipToParent: null,
        rootThreadId: threadId,
        ...(thread.botId ? { botId: thread.botId } : {}),
      };
}

/** Where a forked thread branched off, when the fork copied at least one turn. */
function mapThreadForkedFrom(thread: DaemonThread): OrchestrationV2AppThread["forkedFrom"] {
  const parent = thread.forkedFromThreadId?.trim();
  const turnId = thread.forkedFromTurnId?.trim();
  return parent && turnId
    ? { type: "run", threadId: ThreadId.make(parent), runId: RunId.make(turnId) }
    : null;
}

/**
 * The thread's sidebar filing (pin, settle, Active order, snooze, auto-settle) in T3's shape.
 * Unset values are null, matching a thread the user never filed.
 */
function mapThreadOrganization(thread: DaemonThread): {
  readonly settledOverride: "settled" | "active" | null;
  readonly settledAt: DateTime.Utc | null;
  readonly unsettledAt: DateTime.Utc | null;
  readonly snoozedUntil: DateTime.Utc | null;
  readonly snoozedAt: DateTime.Utc | null;
  readonly pinnedAt: DateTime.Utc | null;
  readonly pinOrderKey: string | null;
  readonly activeOrderKey: string | null;
  readonly autoSettleDisabledAt: DateTime.Utc | null;
} {
  const organization = thread.organization ?? null;
  const timeOf = (ms: number | null | undefined) =>
    ms === null || ms === undefined ? null : utcFromMs(ms);
  const override = organization?.settledOverride;
  return {
    settledOverride: override === "settled" || override === "active" ? override : null,
    settledAt: timeOf(organization?.settledAtMs),
    unsettledAt: timeOf(organization?.unsettledAtMs),
    snoozedUntil: timeOf(organization?.snoozedUntilMs),
    snoozedAt: timeOf(organization?.snoozedAtMs),
    pinnedAt: timeOf(organization?.pinnedAtMs),
    pinOrderKey: organization?.pinOrderKey?.trim() || null,
    activeOrderKey: organization?.activeOrderKey?.trim() || null,
    autoSettleDisabledAt: timeOf(organization?.autoSettleDisabledAtMs),
  };
}

/** Epoch milliseconds of an ISO timestamp or a DateTime value from a T3 command. */
function epochMsOf(value: DateTime.Utc | string): number {
  return typeof value === "string" ? Date.parse(value) : DateTime.toEpochMillis(value);
}

/** The daemon's `thread.organize` action for one of T3's sidebar filing commands. */
function mapThreadOrganizeAction(
  cmd: Extract<
    OrchestrationV2Command,
    {
      type:
        | "thread.settle"
        | "thread.auto-settle"
        | "thread.unsettle"
        | "thread.auto-settle.set"
        | "thread.snooze"
        | "thread.unsnooze"
        | "thread.pin"
        | "thread.unpin"
        | "thread.pin.reorder"
        | "thread.active.reorder";
    }
  >,
): ThreadOrganizeAction {
  // Variant fields are snake_case on the wire: the daemon enum renames variants, not fields.
  switch (cmd.type) {
    case "thread.pin":
      return { action: "pin", ...(cmd.orderKey !== undefined ? { order_key: cmd.orderKey } : {}) };
    case "thread.unpin":
      return { action: "unpin" };
    case "thread.pin.reorder":
      return { action: "pin_reorder", order_key: cmd.orderKey };
    case "thread.active.reorder":
      return { action: "active_reorder", order_key: cmd.orderKey };
    case "thread.settle":
      return {
        action: "settle",
        ...(cmd.expectedLatestRunId !== undefined
          ? { expected_latest_turn_id: cmd.expectedLatestRunId }
          : {}),
        ...(cmd.settledAt !== undefined ? { settled_at_ms: epochMsOf(cmd.settledAt) } : {}),
      };
    case "thread.auto-settle":
      return {
        action: "auto_settle",
        snapshot_at_ms: epochMsOf(cmd.snapshotAt),
        ...(cmd.settledAt !== undefined ? { settled_at_ms: epochMsOf(cmd.settledAt) } : {}),
      };
    case "thread.unsettle":
      return {
        action: "unsettle",
        ...(cmd.restoreUnsettledAt !== undefined && cmd.restoreUnsettledAt !== null
          ? { restore_unsettled_at_ms: epochMsOf(cmd.restoreUnsettledAt) }
          : {}),
      };
    case "thread.auto-settle.set":
      return { action: "set_auto_settle", enabled: cmd.enabled };
    case "thread.snooze":
      return { action: "snooze", snoozed_until_ms: epochMsOf(cmd.snoozedUntil) };
    case "thread.unsnooze":
      return { action: "unsnooze" };
  }
}

const GITHUB_PROVIDER = SourceControlProviderKind.make("github");

/** The only source control host KingsCode drives (through the GitHub CLI). */
function requireGithubProvider(provider: string | undefined): void {
  if (provider !== undefined && provider !== "github") {
    throw new Error(`${provider} repositories aren't available in KingsCode yet.`);
  }
}

/** Git and the GitHub CLI as T3's source control discovery result. */
function mapDaemonSourceControlDiscovery(
  discovery: DaemonSourceControlDiscoveryResult,
): SourceControlDiscoveryResult {
  const optionOf = (value: string | null) =>
    value !== null && value.trim() ? Option.some(value.trim()) : Option.none();
  return {
    versionControlSystems: [
      {
        kind: "git",
        implemented: true,
        label: "Git",
        executable: "git",
        status: discovery.gitAvailable ? "available" : "missing",
        version: optionOf(discovery.gitVersion),
        installHint: "Install Git (xcode-select --install on macOS).",
        detail: optionOf(discovery.gitDetail),
      },
    ],
    sourceControlProviders: [
      {
        kind: GITHUB_PROVIDER,
        label: "GitHub",
        executable: "gh",
        status: discovery.ghAvailable ? "available" : "missing",
        version: optionOf(discovery.ghVersion),
        installHint: "Install the GitHub CLI (brew install gh), then run `gh auth login`.",
        detail: optionOf(discovery.ghDetail),
        auth: {
          status: discovery.ghAuthenticated ? "authenticated" : "unauthenticated",
          account: optionOf(discovery.ghAccount?.login ?? null),
          host: optionOf(discovery.ghAccount?.host ?? null),
          detail: optionOf(discovery.ghAuthDetail),
        },
      },
    ],
  };
}

function mapDaemonRepositoryInfo(repository: DaemonGitRepositoryInfo): SourceControlRepositoryInfo {
  return {
    provider: GITHUB_PROVIDER,
    nameWithOwner: repository.fullName,
    url: repository.htmlUrl,
    sshUrl: repository.sshCloneUrl,
  };
}

const PROJECT_CLONE_STAGES = [
  "connecting",
  "counting",
  "receiving",
  "resolving",
  "checkout",
] as const;

/**
 * A daemon clone job as T3's clone snapshot. The daemon's `stage` is the job's lifecycle
 * (`completed`, `failed`, `cancelled`, or still working) and its `phase` is git's progress step.
 */
function mapDaemonCloneSnapshot(snapshot: DaemonGitCloneJobSnapshot): ProjectCloneSnapshot {
  const phase: ProjectCloneSnapshot["phase"] =
    snapshot.stage === "completed"
      ? "done"
      : snapshot.stage === "failed"
        ? "failed"
        : snapshot.stage === "cancelled"
          ? "cancelled"
          : "running";
  const stage =
    PROJECT_CLONE_STAGES.find((candidate) => candidate === snapshot.phase) ?? "connecting";
  return {
    projectId: ProjectId.make(snapshot.projectId),
    remoteUrl: snapshot.url,
    destinationPath: snapshot.workspaceRoot,
    repository: null,
    phase,
    stage,
    percent: snapshot.percent,
    detail: snapshot.detail?.slice(0, PROJECT_CLONE_DETAIL_MAX_LENGTH) ?? null,
    error: snapshot.error?.slice(0, PROJECT_CLONE_ERROR_MAX_LENGTH) ?? null,
    startedAt: isoFromMs(snapshot.startedAtMs),
    endedAt: snapshot.endedAtMs === null ? null : isoFromMs(snapshot.endedAtMs),
    sequence: snapshot.sequence,
  };
}

/**
 * Splits a clone destination into the folder to clone into and the new directory's name, as
 * the daemon takes them. Throws for a destination without a parent folder.
 */
function splitCloneDestination(destinationPath: string): {
  parentPath: string;
  directoryName: string;
} {
  const trimmed = destinationPath.trim().replace(/\/+$/, "");
  const slash = trimmed.lastIndexOf("/");
  if (slash <= 0 || slash === trimmed.length - 1) {
    throw new Error(`Choose a folder to clone into, not '${destinationPath}'.`);
  }
  return { parentPath: trimmed.slice(0, slash), directoryName: trimmed.slice(slash + 1) };
}

/** What `git.clone` clones: the remote URL, else the `owner/repo` reference. */
function resolveCloneSource(input: {
  remoteUrl?: string | undefined;
  repository?: string | undefined;
}): string {
  const source = input.remoteUrl?.trim() || input.repository?.trim();
  if (!source) throw new Error("Enter a repository or URL to clone.");
  return source;
}

/**
 * Shows provider-native subagents (Claude Task/Agent, Antigravity `invoke_subagent`, Codex
 * `spawn_agent`) as T3 subagent cards and builds matching `OrchestrationV2Subagent` records with
 * deterministic synthetic child thread IDs so they appear in Lineage and open read-only in the
 * side panel. Calls a `web-fetch` agent made are dropped: its own row already shows the fetch.
 */
function presentSubagentWork(
  items: Array<OrchestrationV2TurnItem>,
  nativeSubagentInfoByCallId: ReadonlyMap<string, NativeSubagentCallInfo>,
  nativeConversationIdByCallId: ReadonlyMap<string, string>,
  parentCallIdByCallId: ReadonlyMap<string, string>,
  webFetchAgentCallIds: ReadonlySet<string>,
  provider: {
    readonly threadId: ThreadId;
    readonly driver: ProviderDriverKind;
    readonly providerInstanceId: OrchestrationV2AppThread["providerInstanceId"];
  },
): OrchestrationV2Subagent[] {
  const projectedSubagents: OrchestrationV2Subagent[] = [];
  if (nativeSubagentInfoByCallId.size === 0 && parentCallIdByCallId.size === 0) {
    return projectedSubagents;
  }
  const toolItemId = (callId: string) => TurnItemId.make(`item-tool-${callId}`);
  const latestStepByParent = new Map<string, string>();
  const droppedItemIds = new Set<string>();
  for (const [callId, parentCallId] of parentCallIdByCallId) {
    if (webFetchAgentCallIds.has(parentCallId)) {
      droppedItemIds.add(toolItemId(callId));
      continue;
    }
    const index = items.findIndex((item) => item.id === toolItemId(callId));
    const child = items[index];
    if (child === undefined) continue;
    items[index] = { ...child, parentItemId: toolItemId(parentCallId) };
    if (child.title) latestStepByParent.set(parentCallId, child.title);
  }
  for (const [callId, info] of nativeSubagentInfoByCallId) {
    const index = items.findIndex((item) => item.id === toolItemId(callId));
    const call = items[index];
    if (call === undefined || call.type !== "command_execution" || call.nodeId === null) continue;
    const latestStep = latestStepByParent.get(callId);
    const isRunning = call.status === "running" || call.status === "waiting";
    const nativeConversationId =
      nativeConversationIdByCallId.get(callId) ??
      extractNativeConversationId(call.output, undefined);
    const childThreadId = makeNativeSubagentThreadId(provider.threadId, callId);
    const subagentItem: Extract<OrchestrationV2TurnItem, { readonly type: "subagent" }> = {
      id: call.id,
      threadId: call.threadId,
      runId: call.runId,
      nodeId: call.nodeId,
      providerThreadId:
        nativeConversationId !== null
          ? ProviderThreadId.make(nativeConversationId)
          : call.providerThreadId,
      providerTurnId: call.providerTurnId,
      nativeItemRef: call.nativeItemRef,
      parentItemId: call.parentItemId,
      ordinal: call.ordinal,
      status: call.status,
      title: info.title || call.title,
      startedAt: call.startedAt,
      completedAt: call.completedAt,
      updatedAt: call.updatedAt,
      type: "subagent",
      subagentId: call.nodeId,
      origin: "provider_native",
      driver: provider.driver,
      providerInstanceId: provider.providerInstanceId,
      childThreadId,
      prompt: info.prompt,
      ...(isRunning && latestStep !== undefined ? { progress: latestStep } : {}),
      result: cleanNativeSubagentResult(call.output, info.isAntigravity),
    };
    items[index] = subagentItem;
    projectedSubagents.push(
      buildProviderNativeSubagentRecord({
        item: subagentItem,
        info,
        nativeConversationId,
      }),
    );
  }
  if (droppedItemIds.size > 0) {
    // Ordinals are renumbered from item positions once every item is in place.
    let kept = 0;
    for (const item of items) {
      if (!droppedItemIds.has(item.id)) items[kept++] = item;
    }
    items.length = kept;
  }
  return projectedSubagents;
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
  spilledToBlob: boolean;
  /** The event `rawOutput` came from, keying the formatted-output cache; null when built from deltas. */
  rawOutputSource: object | null;
  /** The daemon's tool kind and raw input, to present the call once it returns images. */
  toolKind: string;
  rawInput: unknown;
  /** The images from the latest event that carried any, in daemon order. */
  images: ReadonlyArray<ToolOutputImageRef>;
  status: OrchestrationV2TurnItemStatus;
  outputIndicatesFailure: boolean;
  startedAt: DateTime.Utc;
  completedAt: DateTime.Utc | null;
  updatedAt: DateTime.Utc;
}

/** Input for finalizing a projection snapshot from an `IncrementalThreadProjection` accumulator. */
export type IncrementalThreadProjectionInput = Omit<BuildThreadProjectionInput, "events">;

/** Counters exposing incremental folding vs. full rebuilds for diagnostics and tests. */
export interface IncrementalThreadProjectionStats {
  readonly fullRebuildCount: number;
  readonly incrementalFoldCount: number;
}

interface ThreadProjectionFoldContext {
  readonly threadId: ThreadId;
  readonly rawThreadId: string;
  readonly activeProviderThreadId: ProviderThreadId | null;
  readonly providerSessionId: string | null;
  readonly imageWorkspaceRoot: string | undefined;
}

function buildThreadProjectionFoldContext(
  thread: DaemonThread,
  turns: ReadonlyArray<DaemonTurn>,
  projectRootPath: string | null | undefined,
): ThreadProjectionFoldContext {
  const activeProviderThreadId =
    turns.length > 0 || thread.providerSessionId
      ? ProviderThreadId.make(thread.providerSessionId || `session-${thread.id}`)
      : null;
  return {
    threadId: ThreadId.make(thread.id),
    rawThreadId: thread.id,
    activeProviderThreadId,
    providerSessionId: thread.providerSessionId ?? null,
    imageWorkspaceRoot: thread.worktreePath?.trim() || projectRootPath?.trim() || undefined,
  };
}

function sameThreadProjectionFoldContext(
  left: ThreadProjectionFoldContext,
  right: ThreadProjectionFoldContext,
): boolean {
  return (
    left.rawThreadId === right.rawThreadId &&
    left.activeProviderThreadId === right.activeProviderThreadId &&
    left.providerSessionId === right.providerSessionId &&
    left.imageWorkspaceRoot === right.imageWorkspaceRoot
  );
}

function isStrictlyIncreasingBySeq(records: ReadonlyArray<ThreadEventRecord>): boolean {
  for (let index = 1; index < records.length; index += 1) {
    if (records[index]!.seq <= records[index - 1]!.seq) {
      return false;
    }
  }
  return true;
}

function isNonDecreasingBySeq(records: ReadonlyArray<ThreadEventRecord>): boolean {
  for (let index = 1; index < records.length; index += 1) {
    if (records[index]!.seq < records[index - 1]!.seq) {
      return false;
    }
  }
  return true;
}

function mergeEventsBySeq(
  existing: ReadonlyArray<ThreadEventRecord>,
  incoming: ReadonlyArray<ThreadEventRecord>,
): ThreadEventRecord[] {
  const bySeq = new Map<number, ThreadEventRecord>();
  for (const record of existing) {
    bySeq.set(record.seq, record);
  }
  for (const record of incoming) {
    bySeq.set(record.seq, record);
  }
  return Array.from(bySeq.values()).sort((left, right) => left.seq - right.seq);
}

const EMPTY_ATTEMPTS: ReadonlyArray<OrchestrationV2ThreadProjection["attempts"][number]> =
  Object.freeze([]);
const EMPTY_NODES: ReadonlyArray<OrchestrationV2ThreadProjection["nodes"][number]> = Object.freeze(
  [],
);
const EMPTY_CONTEXT_HANDOFFS: ReadonlyArray<
  OrchestrationV2ThreadProjection["contextHandoffs"][number]
> = Object.freeze([]);
const EMPTY_CONTEXT_TRANSFERS: ReadonlyArray<
  OrchestrationV2ThreadProjection["contextTransfers"][number]
> = Object.freeze([]);
const EMPTY_SUBAGENTS: ReadonlyArray<OrchestrationV2Subagent> = Object.freeze([]);
const EMPTY_PROVIDER_SESSIONS: ReadonlyArray<OrchestrationV2ProviderSession> = Object.freeze([]);
const EMPTY_PROVIDER_THREADS: ReadonlyArray<OrchestrationV2ProviderThread> = Object.freeze([]);
const EMPTY_PROVIDER_TURNS: ReadonlyArray<
  OrchestrationV2ThreadProjection["providerTurns"][number]
> = Object.freeze([]);
const EMPTY_RUNTIME_REQUESTS: ReadonlyArray<OrchestrationV2RuntimeRequest> = Object.freeze([]);
const EMPTY_PLANS: ReadonlyArray<OrchestrationV2PlanArtifact> = Object.freeze([]);
const EMPTY_CHECKPOINT_SCOPES: ReadonlyArray<OrchestrationV2CheckpointScope> = Object.freeze([]);
const EMPTY_CHECKPOINTS: ReadonlyArray<OrchestrationV2Checkpoint> = Object.freeze([]);
const EMPTY_CHECKPOINT_FILES: ReadonlyArray<OrchestrationV2CheckpointFileSummary> = Object.freeze(
  [],
);
const EMPTY_RUNS: ReadonlyArray<OrchestrationV2Run> = Object.freeze([]);
const EMPTY_VISIBLE_TURN_ITEMS: ReadonlyArray<OrchestrationV2ProjectedTurnItem> = Object.freeze([]);
const EMPTY_BACKGROUND_TASKS: NonNullable<OrchestrationV2ProviderThread["pendingBackgroundTasks"]> =
  Object.freeze([]);
const EMPTY_DAEMON_THREADS: ReadonlyArray<DaemonThread> = Object.freeze([]);
const EMPTY_STRING_SET: ReadonlySet<string> = new Set();

function sameProjectionValue(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (typeof left !== "object" || left === null || typeof right !== "object" || right === null) {
    return false;
  }
  if (DateTime.isDateTime(left) && DateTime.isDateTime(right)) {
    return DateTime.toEpochMillis(left) === DateTime.toEpochMillis(right);
  }
  if (Array.isArray(left) && Array.isArray(right)) {
    if (left.length !== right.length) return false;
    for (let i = 0; i < left.length; i += 1) {
      if (!sameProjectionValue(left[i], right[i])) return false;
    }
    return true;
  }
  if (Array.isArray(left) !== Array.isArray(right)) return false;
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) return false;
  const leftRecord = left as Record<string, unknown>;
  const rightRecord = right as Record<string, unknown>;
  for (let i = 0; i < leftKeys.length; i += 1) {
    const key = leftKeys[i]!;
    if (!Object.prototype.hasOwnProperty.call(rightRecord, key)) return false;
    if (!sameProjectionValue(leftRecord[key], rightRecord[key])) return false;
  }
  return true;
}

function reuseArrayIfUnchanged<T>(
  previous: ReadonlyArray<T>,
  next: ReadonlyArray<T>,
  empty: ReadonlyArray<T>,
): ReadonlyArray<T> {
  if (next.length === 0) return empty;
  if (previous.length !== next.length) return next;
  for (let i = 0; i < next.length; i += 1) {
    if (!sameProjectionValue(previous[i], next[i])) return next;
  }
  return previous;
}

function sameStringSet(left: ReadonlySet<string>, right: ReadonlySet<string>): boolean {
  if (left === right) return true;
  if (left.size !== right.size) return false;
  for (const value of left) {
    if (!right.has(value)) return false;
  }
  return true;
}

function sameTurnsForCheckpoints(
  left: ReadonlyArray<DaemonTurn>,
  right: ReadonlyArray<DaemonTurn>,
): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    const a = left[i]!;
    const b = right[i]!;
    if (a === b) continue;
    if (
      a.id !== b.id ||
      a.turnIndex !== b.turnIndex ||
      a.status !== b.status ||
      a.preTurnRef !== b.preTurnRef ||
      a.preTurnCommitSha !== b.preTurnCommitSha ||
      a.postTurnRef !== b.postTurnRef ||
      a.postTurnCommitSha !== b.postTurnCommitSha ||
      a.checkpointStatus !== b.checkpointStatus ||
      a.checkpointFiles !== b.checkpointFiles ||
      a.startedAtMs !== b.startedAtMs ||
      a.finishedAtMs !== b.finishedAtMs
    ) {
      return false;
    }
  }
  return true;
}

function sameTurnsForRuns(
  left: ReadonlyArray<DaemonTurn>,
  right: ReadonlyArray<DaemonTurn>,
): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    const a = left[i]!;
    const b = right[i]!;
    if (a === b) continue;
    if (
      a.id !== b.id ||
      a.turnIndex !== b.turnIndex ||
      a.status !== b.status ||
      a.startedAtMs !== b.startedAtMs ||
      a.finishedAtMs !== b.finishedAtMs ||
      a.inputTokens !== b.inputTokens ||
      a.outputTokens !== b.outputTokens ||
      a.contextUsedTokens !== b.contextUsedTokens ||
      a.contextWindowTokens !== b.contextWindowTokens ||
      a.costUsd !== b.costUsd
    ) {
      return false;
    }
  }
  return true;
}

function sameStringArray(left: ReadonlyArray<string>, right: ReadonlyArray<string>): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}

function isTerminalDurableEvent(event: DurableEvent): boolean {
  return (
    event.kind === "turn_completed" ||
    event.kind === "turn_interrupted" ||
    event.kind === "turn_failed"
  );
}

/**
 * Incrementally folds durable `ThreadEventRecord`s into per-thread projection state so live
 * event appends and streaming delta updates avoid O(events) sorting and full event-log replays.
 * Falls back to a full rebuild automatically on out-of-order `seq`, history prepend, explicit
 * `reset`, or when thread-level fold context (session id / workspace root) changes.
 */
export class IncrementalThreadProjection {
  private readonly clipToolOutputs: boolean;
  private events: ThreadEventRecord[] = [];
  private foldContext: ThreadProjectionFoldContext | null = null;
  private lastAppliedSeq: number | null = null;
  private needsFullRebuild = true;
  private fullRebuildCount = 0;
  private incrementalFoldCount = 0;

  private readonly userMessageByTurn = new Map<string, MessageId>();
  private readonly completedTextKeys = new Set<string>();
  private readonly completedThinkingKeys = new Set<string>();
  private readonly messages: OrchestrationV2ConversationMessage[] = [];
  private readonly rawItems: Array<OrchestrationV2TurnItem> = [];
  private readonly rawItemIndexById = new Map<string, number>();
  private rawItemsIndexedCount = 0;
  private readonly plansById = new Map<string, OrchestrationV2PlanArtifact>();
  private readonly toolAccumulators = new Map<string, ToolAccumulator>();
  private readonly nativeSubagentInfoByCallId = new Map<string, NativeSubagentCallInfo>();
  private readonly nativeConversationIdByCallId = new Map<string, string>();
  private readonly parentCallIdByCallId = new Map<string, string>();
  private readonly webFetchAgentCallIds = new Set<string>();
  private readonly planToolCallIds = new Set<string>();
  private readonly runtimeRequestsById = new Map<string, OrchestrationV2RuntimeRequest>();
  private readonly approvalItemIndexById = new Map<string, number>();
  private readonly userInputItemIndexById = new Map<string, number>();
  private readonly providerRetryItemIndexByTurnId = new Map<string, number>();
  private readonly userInputSpecsById = new Map<string, UserInputPromptSpec>();
  private readonly contextUsageByTurnId = new Map<string, DaemonContextUsage>();
  private latestQueue: ReadonlyArray<DaemonQueuedMessage> = [];
  private setupFailure: { readonly message: string; readonly atMs: number } | null = null;

  // Structural sharing caches so streaming deltas reuse unchanged array/object references.
  private readonly checkpointFilesCache = new WeakMap<
    ReadonlyArray<DaemonCheckpointFileSummary>,
    ReadonlyArray<OrchestrationV2CheckpointFileSummary>
  >();
  private plansCache: ReadonlyArray<OrchestrationV2PlanArtifact> = EMPTY_PLANS;
  private plansCacheDirty = true;
  private userMessageByTurnVersion = 0;
  private contextUsageVersion = 0;
  private runtimeRequestsVersion = 0;
  private baseRuntimeRequestsVersion = -1;
  private baseRuntimeRequestsCache: ReadonlyArray<OrchestrationV2RuntimeRequest> =
    EMPTY_RUNTIME_REQUESTS;
  private lastRuntimeRequests: ReadonlyArray<OrchestrationV2RuntimeRequest> =
    EMPTY_RUNTIME_REQUESTS;
  private lastSubagents: ReadonlyArray<OrchestrationV2Subagent> = EMPTY_SUBAGENTS;
  private lastVisibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem> =
    EMPTY_VISIBLE_TURN_ITEMS;
  private lastCheckpointCache: {
    readonly threadId: string;
    readonly scopeCwd: string;
    readonly hasWorkspacePath: boolean;
    readonly resolvedProviderThreadId: ProviderThreadId | null;
    readonly createdAtMs: number;
    readonly turns: ReadonlyArray<DaemonTurn>;
    readonly checkpointScopes: ReadonlyArray<OrchestrationV2CheckpointScope>;
    readonly checkpoints: ReadonlyArray<OrchestrationV2Checkpoint>;
    readonly checkpointIdByRunId: Map<RunId, CheckpointId>;
  } | null = null;
  private lastBaseRunsCache: {
    readonly threadId: ThreadId;
    readonly instanceId: ProviderInstanceId;
    readonly model: string;
    readonly resolvedProviderThreadId: ProviderThreadId | null;
    readonly userMessageByTurnVersion: number;
    readonly checkpointIdByRunId: Map<RunId, CheckpointId>;
    readonly turns: ReadonlyArray<DaemonTurn>;
    readonly runs: ReadonlyArray<OrchestrationV2Run>;
  } | null = null;
  private lastPresentedRunsCache: {
    readonly threadId: ThreadId;
    readonly threadStatus: DaemonThread["status"];
    readonly worktreePath: string | null;
    readonly instanceId: ProviderInstanceId;
    readonly model: string;
    readonly resolvedProviderThreadId: ProviderThreadId | null;
    readonly userMessageByTurnVersion: number;
    readonly contextUsageVersion: number;
    readonly checkpointIdByRunId: Map<RunId, CheckpointId>;
    readonly setupFailure: { readonly message: string; readonly atMs: number } | null;
    readonly latestQueue: ReadonlyArray<DaemonQueuedMessage>;
    readonly queuedStartedIds: ReadonlyArray<string>;
    readonly turns: ReadonlyArray<DaemonTurn>;
    readonly answeringRunIds: ReadonlySet<string>;
    readonly runs: ReadonlyArray<OrchestrationV2Run>;
    readonly providerTurns: ReadonlyArray<OrchestrationV2ThreadProjection["providerTurns"][number]>;
    readonly isConnecting: boolean;
  } | null = null;
  private lastProviderThreadsCache: {
    readonly resolvedProviderThreadId: ProviderThreadId | null;
    readonly driver: ProviderDriverKind;
    readonly instanceId: ProviderInstanceId;
    readonly providerSessionId: string;
    readonly threadId: ThreadId;
    readonly status: OrchestrationV2ProviderThread["status"];
    readonly firstRunOrdinal: number | null;
    readonly lastRunOrdinal: number | null;
    readonly createdAtMs: number;
    readonly updatedAtMs: number;
    readonly rawBackgroundTasks: InFlightSnapshot["backgroundTasks"];
    readonly pendingBackgroundTasks: NonNullable<
      OrchestrationV2ProviderThread["pendingBackgroundTasks"]
    >;
    readonly providerThreads: ReadonlyArray<OrchestrationV2ProviderThread>;
  } | null = null;
  private lastProviderSessionsCache: {
    readonly sessionId: string;
    readonly driver: ProviderDriverKind;
    readonly instanceId: ProviderInstanceId;
    readonly status: OrchestrationV2ProviderSession["status"];
    readonly cwd: string;
    readonly model: string;
    readonly isConnecting: boolean;
    readonly createdAtMs: number;
    readonly updatedAtMs: number;
    readonly providerSessions: ReadonlyArray<OrchestrationV2ProviderSession>;
  } | null = null;

  constructor(clipToolOutputs = true) {
    this.clipToolOutputs = clipToolOutputs;
  }

  /** Returns the current ordered durable events retained for fallback rebuilds and live inspection. */
  getEvents(): ReadonlyArray<ThreadEventRecord> {
    return this.events;
  }

  /** Highest `seq` folded into the incremental state, or `null` before any event is folded. */
  getLastAppliedSeq(): number | null {
    return this.lastAppliedSeq;
  }

  /** Returns rebuild vs. incremental fold counters for diagnostics and unit tests. */
  getStats(): IncrementalThreadProjectionStats {
    return {
      fullRebuildCount: this.fullRebuildCount,
      incrementalFoldCount: this.incrementalFoldCount,
    };
  }

  /**
   * Appends a single durable event. In-order appends (`seq > lastSeq`) fold incrementally in O(1);
   * out-of-order or duplicate `seq` values merge into the event log and schedule a full rebuild.
   */
  appendEvent(record: ThreadEventRecord): void {
    const tail = this.events.at(-1);
    if (tail === undefined || record.seq > tail.seq) {
      this.events.push(record);
      if (!this.needsFullRebuild && this.foldContext !== null) {
        this.foldSingleEvent(record, this.foldContext);
        this.lastAppliedSeq = record.seq;
        this.incrementalFoldCount += 1;
      } else {
        this.needsFullRebuild = true;
      }
      return;
    }
    this.events = mergeEventsBySeq(this.events, [record]);
    this.needsFullRebuild = true;
  }

  /**
   * Appends a batch of durable events (e.g. a resumed snapshot). Strictly increasing events past
   * the current tail fold incrementally; overlapping or unsorted batches fall back to full rebuild.
   */
  appendEvents(records: ReadonlyArray<ThreadEventRecord>): void {
    if (records.length === 0) {
      return;
    }
    const tail = this.events.at(-1);
    if (isStrictlyIncreasingBySeq(records) && (tail === undefined || records[0]!.seq > tail.seq)) {
      for (const record of records) {
        this.appendEvent(record);
      }
      return;
    }
    this.events = mergeEventsBySeq(this.events, records);
    this.needsFullRebuild = true;
  }

  /** Merges older history page events before the current window and marks for a full rebuild. */
  prependHistoryEvents(records: ReadonlyArray<ThreadEventRecord>): void {
    if (records.length === 0) {
      return;
    }
    this.events = mergeEventsBySeq(this.events, records);
    this.needsFullRebuild = true;
  }

  /** Clears all folded state and replaces the event log, triggering a full rebuild on next `build`. */
  reset(
    records: ReadonlyArray<ThreadEventRecord> = [],
    options: { readonly deduplicateBySeq?: boolean } = {},
  ): void {
    this.clearFoldedState();
    const deduplicateBySeq = options.deduplicateBySeq ?? true;
    if (deduplicateBySeq) {
      this.events = isStrictlyIncreasingBySeq(records)
        ? [...records]
        : mergeEventsBySeq([], records);
    } else {
      this.events = isNonDecreasingBySeq(records)
        ? [...records]
        : [...records].sort((left, right) => left.seq - right.seq);
    }
    this.foldContext = null;
    this.lastAppliedSeq = null;
    this.needsFullRebuild = true;
    this.lastRuntimeRequests = EMPTY_RUNTIME_REQUESTS;
    this.lastSubagents = EMPTY_SUBAGENTS;
    this.lastVisibleTurnItems = EMPTY_VISIBLE_TURN_ITEMS;
    this.lastCheckpointCache = null;
    this.lastBaseRunsCache = null;
    this.lastPresentedRunsCache = null;
    this.lastProviderThreadsCache = null;
    this.lastProviderSessionsCache = null;
  }

  private mapCheckpointFilesCached(
    files: ReadonlyArray<DaemonCheckpointFileSummary> | undefined,
  ): ReadonlyArray<OrchestrationV2CheckpointFileSummary> {
    if (!files || files.length === 0) return EMPTY_CHECKPOINT_FILES;
    const cached = this.checkpointFilesCache.get(files);
    if (cached !== undefined) return cached;
    const mapped = mapCheckpointFiles(files);
    this.checkpointFilesCache.set(files, mapped);
    return mapped;
  }

  private clearFoldedState(): void {
    this.userMessageByTurn.clear();
    this.userMessageByTurnVersion += 1;
    this.completedTextKeys.clear();
    this.completedThinkingKeys.clear();
    this.messages.length = 0;
    this.rawItems.length = 0;
    this.rawItemIndexById.clear();
    this.rawItemsIndexedCount = 0;
    this.plansById.clear();
    this.plansCacheDirty = true;
    this.toolAccumulators.clear();
    this.nativeSubagentInfoByCallId.clear();
    this.nativeConversationIdByCallId.clear();
    this.parentCallIdByCallId.clear();
    this.webFetchAgentCallIds.clear();
    this.planToolCallIds.clear();
    this.runtimeRequestsById.clear();
    this.runtimeRequestsVersion += 1;
    this.approvalItemIndexById.clear();
    this.userInputItemIndexById.clear();
    this.providerRetryItemIndexByTurnId.clear();
    this.userInputSpecsById.clear();
    this.contextUsageByTurnId.clear();
    this.contextUsageVersion += 1;
    this.latestQueue = [];
    this.setupFailure = null;
  }

  private findRawItemIndex(itemId: string): number {
    for (; this.rawItemsIndexedCount < this.rawItems.length; this.rawItemsIndexedCount += 1) {
      const indexedId = this.rawItems[this.rawItemsIndexedCount]?.id;
      if (indexedId !== undefined && !this.rawItemIndexById.has(indexedId)) {
        this.rawItemIndexById.set(indexedId, this.rawItemsIndexedCount);
      }
    }
    const known = this.rawItemIndexById.get(itemId);
    if (known === undefined) {
      return -1;
    }
    if (this.rawItems[known]?.id === itemId) {
      return known;
    }
    return this.rawItems.findIndex((item) => item.id === itemId);
  }

  private presentToolItem(
    item: OrchestrationV2TurnItem,
    acc: ToolAccumulator,
    imageWorkspaceRoot: string | undefined,
  ): OrchestrationV2TurnItem {
    if (item.type === "command_execution" && this.webFetchAgentCallIds.has(acc.callId)) {
      const report = stripClaudeAgentReportMarkup(item.output ?? "");
      const { output: _output, ...rest } = item;
      return presentAcpToolItem(
        report ? { ...rest, output: report } : rest,
        webFetchAgentToolCall({ title: acc.title, toolKind: acc.toolKind, rawInput: acc.rawInput }),
        imageWorkspaceRoot,
      );
    }
    const presented = presentKingsCodeToolItem(item, acc.rawInput);
    // Subagent cards are built from the native subagent call's command row.
    if (
      presented !== item ||
      item.type !== "command_execution" ||
      this.nativeSubagentInfoByCallId.has(acc.callId)
    ) {
      return presented;
    }
    return presentAcpToolItem(
      item,
      { title: acc.title, toolKind: acc.toolKind, rawInput: acc.rawInput },
      imageWorkspaceRoot,
    );
  }

  private presentToolItemWithImages(
    item: OrchestrationV2TurnItem,
    acc: ToolAccumulator,
    imageWorkspaceRoot: string | undefined,
  ): OrchestrationV2TurnItem {
    return item.type === "command_execution" &&
      acc.images.length > 0 &&
      !this.nativeSubagentInfoByCallId.has(acc.callId)
      ? toDynamicToolItemWithImages(item, {
          toolKind: acc.toolKind,
          rawInput: acc.rawInput,
          images: acc.images,
          workspaceRoot: imageWorkspaceRoot,
        })
      : this.presentToolItem(item, acc, imageWorkspaceRoot);
  }

  private upsertTodoListPlan(
    ctx: ThreadProjectionFoldContext,
    turnId: string,
    evtTimestamp: DateTime.Utc,
    entries: ReadonlyArray<{ readonly text: string; readonly status: string }>,
  ): void {
    const planId = PlanId.make(`plan-${turnId}`);
    const runId = turnId ? RunId.make(turnId) : null;
    const nodeId = NodeId.make(`node-plan-${turnId}`);
    const steps: OrchestrationV2PlanStep[] = entries.map((entry, idx) => ({
      id: `${turnId}-step-${idx}`,
      text: entry.text.trim() || `Step ${idx + 1}`,
      status: mapPlanStepStatus(entry.status),
    }));
    if (steps.length === 0) {
      if (this.plansById.delete(planId)) {
        this.plansCacheDirty = true;
      }
      return;
    }
    const allDone = steps.every((s) => s.status === "completed");
    this.plansById.set(planId, {
      id: planId,
      threadId: ctx.threadId,
      runId,
      nodeId,
      status: allDone ? "completed" : "active",
      kind: "todo_list",
      steps,
    });
    this.plansCacheDirty = true;
    const itemId = TurnItemId.make(`item-plan-${turnId}`);
    const existingIdx = this.findRawItemIndex(itemId);
    const existingItem = existingIdx === -1 ? undefined : this.rawItems[existingIdx];
    const planItem: OrchestrationV2TurnItem = {
      id: itemId,
      threadId: ctx.threadId,
      runId,
      nodeId,
      providerThreadId: ctx.activeProviderThreadId,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: existingIdx === -1 ? this.rawItems.length : existingIdx,
      status: allDone ? "completed" : "running",
      title: "Plan",
      startedAt: existingItem?.startedAt ?? evtTimestamp,
      completedAt: allDone ? evtTimestamp : null,
      updatedAt: evtTimestamp,
      type: "todo_list",
      planId,
      steps,
    };
    if (existingIdx === -1) {
      this.rawItems.push(planItem);
    } else {
      this.rawItems[existingIdx] = planItem;
    }
  }

  private foldSingleEvent(record: ThreadEventRecord, ctx: ThreadProjectionFoldContext): void {
    const evt: DurableEvent = record.event;
    const evtTimestamp = utcFromMs(record.createdAtMs);
    const threadId = ctx.threadId;
    const toRunId = (turnId: string | null): RunId | null => (turnId ? RunId.make(turnId) : null);

    switch (evt.kind) {
      case "user_message": {
        const messageId = MessageId.make(evt.message_id);
        this.userMessageByTurn.set(evt.turn_id, messageId);
        this.userMessageByTurnVersion += 1;
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-user-${evt.message_id}`);
        const mappedAttachments = mapDaemonAttachmentsToChat(evt.attachments);
        const decodedContext =
          evt.context_json !== undefined && evt.context_json !== null
            ? decodeMessageContextOption(evt.context_json)
            : Option.none();
        const contextField = Option.isSome(decodedContext) ? { context: decodedContext.value } : {};
        const idleCompactionField = idleCompactionFieldOf(evt.context_json);
        this.messages.push({
          createdBy: "user",
          creationSource: "web",
          ...idleCompactionField,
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
        this.rawItems.push({
          createdBy: "user",
          creationSource: "web",
          id: TurnItemId.make(`item-user-${evt.message_id}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: ctx.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: this.rawItems.length,
          status: "completed",
          title: null,
          startedAt: evtTimestamp,
          completedAt: evtTimestamp,
          updatedAt: evtTimestamp,
          type: "user_message",
          ...idleCompactionField,
          messageId,
          inputIntent: "turn_start",
          text: evt.text,
          ...contextField,
          attachments: mappedAttachments,
        });
        break;
      }

      case "message_completed": {
        this.completedTextKeys.add(`${evt.turn_id}:${evt.message_id}:${evt.content_index}`);
        const messageId = MessageId.make(
          evt.content_index === 0 ? evt.message_id : `${evt.message_id}-${evt.content_index}`,
        );
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-assistant-${messageId}`);
        this.messages.push({
          createdBy: "agent",
          creationSource: "web",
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
        this.rawItems.push({
          id: TurnItemId.make(`item-assistant-${messageId}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: ctx.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: this.rawItems.length,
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

      case "agent_handed_off": {
        // The thread moved to another agent at the start of this turn; shown as T3's handoff row.
        const fromInstanceId = instanceIdForAgentId(evt.from_agent_id);
        const toInstanceId = instanceIdForAgentId(evt.to_agent_id);
        const fromModel = evt.from_model?.trim() || evt.from_agent_id;
        const toModel = evt.to_model?.trim();
        this.rawItems.push({
          id: TurnItemId.make(`item-handoff-${evt.turn_id}`),
          threadId,
          runId: toRunId(evt.turn_id),
          nodeId: NodeId.make(`node-handoff-${evt.turn_id}`),
          providerThreadId: ctx.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: this.rawItems.length,
          status: "completed",
          title: null,
          startedAt: evtTimestamp,
          completedAt: evtTimestamp,
          updatedAt: evtTimestamp,
          type: "handoff",
          contextHandoffId: ContextHandoffId.make(`handoff-${evt.turn_id}`),
          fromProviderThreadIds: [],
          toProviderThreadId: ProviderThreadId.make(`session-${ctx.rawThreadId}`),
          fromProviderInstanceIds: [fromInstanceId],
          toProviderInstanceId: toInstanceId,
          fromModelSelections: [{ instanceId: fromInstanceId, model: fromModel }],
          ...(toModel ? { toModel } : {}),
          strategy: "full_thread_summary",
        });
        break;
      }

      case "thinking_completed": {
        this.completedThinkingKeys.add(`${evt.turn_id}:${evt.message_id}:${evt.content_index}`);
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-thinking-${evt.message_id}-${evt.content_index}`);
        this.rawItems.push({
          id: TurnItemId.make(`item-thinking-${evt.message_id}-${evt.content_index}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: ctx.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: this.rawItems.length,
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
        if (!evt.parent_call_id) {
          const planSteps = extractPlanStepsFromToolCall({
            title: evt.title,
            toolKind: evt.tool_kind,
            rawInput: evt.raw_input,
          });
          if (planSteps !== null) {
            this.planToolCallIds.add(evt.call_id);
            this.upsertTodoListPlan(ctx, evt.turn_id, evtTimestamp, planSteps);
            break;
          }
        }
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-tool-${evt.call_id}`);
        const input = acpToolCallInputSummary({
          title: evt.title,
          toolKind: evt.tool_kind,
          rawInput: evt.raw_input,
        });
        const nativeSubagentInfo = readNativeSubagentCall(evt.title, evt.raw_input);
        if (nativeSubagentInfo !== null) {
          this.nativeSubagentInfoByCallId.set(evt.call_id, nativeSubagentInfo);
        }
        if (isWebFetchAgentCall(evt.raw_input)) this.webFetchAgentCallIds.add(evt.call_id);
        if (evt.parent_call_id) this.parentCallIdByCallId.set(evt.call_id, evt.parent_call_id);
        const acc: ToolAccumulator = {
          callId: evt.call_id,
          turnId: evt.turn_id,
          runId,
          nodeId,
          title: evt.title,
          input,
          inputIsTitle: input === (evt.title || "tool_call"),
          rawOutput: "",
          spilledToBlob: false,
          rawOutputSource: null,
          toolKind: evt.tool_kind,
          rawInput: evt.raw_input,
          images: [],
          status: "running",
          outputIndicatesFailure: false,
          startedAt: evtTimestamp,
          completedAt: null,
          updatedAt: evtTimestamp,
        };
        this.toolAccumulators.set(evt.call_id, acc);
        this.rawItems.push({
          id: TurnItemId.make(`item-tool-${evt.call_id}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: ctx.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: this.rawItems.length,
          status: "running",
          title: evt.title,
          startedAt: evtTimestamp,
          completedAt: null,
          updatedAt: evtTimestamp,
          type: "command_execution",
          input: acc.input,
        });
        // Calls to KingsCode's own tools are shown as the `dynamic_tool` items T3's UI presents.
        const startedItem = this.rawItems.at(-1);
        if (startedItem !== undefined) {
          this.rawItems[this.rawItems.length - 1] = this.presentToolItem(
            startedItem,
            acc,
            ctx.imageWorkspaceRoot,
          );
        }
        break;
      }

      case "tool_call_updated":
      case "tool_call_finished": {
        if (this.planToolCallIds.has(evt.call_id)) break;
        const existing = this.toolAccumulators.get(evt.call_id);
        const eventImages = evt.images ?? [];
        // An image result's text is only its output text: its raw output holds image stubs.
        const nextOutput =
          eventImages.length > 0 || (existing?.images.length ?? 0) > 0
            ? (evt.output ?? "")
            : cachedExtractRawOutputText(evt, evt.output, evt.raw_output);
        const defaultStatus: OrchestrationV2TurnItemStatus =
          evt.kind === "tool_call_finished" ? "completed" : "running";
        const mappedStatus = mapToolStatus(evt.status, defaultStatus);
        const failed = mappedStatus === "failed";
        const itemId = TurnItemId.make(`item-tool-${evt.call_id}`);
        if (this.nativeSubagentInfoByCallId.has(evt.call_id)) {
          const detectedConvId = extractNativeConversationId(evt.output, evt.raw_output);
          if (detectedConvId !== null) {
            this.nativeConversationIdByCallId.set(evt.call_id, detectedConvId);
          }
        }

        if (existing) {
          if (evt.kind === "tool_call_updated" && evt.title) {
            existing.title = evt.title;
            if (existing.inputIsTitle) existing.input = evt.title;
          }
          if (nextOutput.length > 0) {
            existing.rawOutput = nextOutput;
            existing.spilledToBlob = isSpilledBlobPayload(evt.output, evt.raw_output);
            existing.rawOutputSource = evt;
          }
          if (eventImages.length > 0) existing.images = eventImages;
          existing.status = mappedStatus;
          existing.outputIndicatesFailure = failed;
          existing.updatedAt = evtTimestamp;
          if (evt.kind === "tool_call_finished") {
            existing.completedAt = evtTimestamp;
          }
          const idx = this.findRawItemIndex(itemId);
          if (idx !== -1) {
            const outputFields = formatToolItemOutputForSource(
              existing.rawOutputSource,
              existing.rawOutput,
              existing.spilledToBlob,
              this.clipToolOutputs,
            );
            const toolItem: OrchestrationV2TurnItem = {
              id: itemId,
              threadId,
              runId: existing.runId,
              nodeId: existing.nodeId,
              providerThreadId: ctx.activeProviderThreadId,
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
              ...outputFields,
              outputIndicatesFailure: existing.outputIndicatesFailure,
            };
            this.rawItems[idx] = this.presentToolItemWithImages(
              toolItem,
              existing,
              ctx.imageWorkspaceRoot,
            );
          }
        } else {
          const spilledToBlob = isSpilledBlobPayload(evt.output, evt.raw_output);
          const outputFields = formatToolItemOutputForSource(
            evt,
            nextOutput,
            spilledToBlob,
            this.clipToolOutputs,
          );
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
            spilledToBlob,
            rawOutputSource: evt,
            toolKind: "other",
            rawInput: undefined,
            images: eventImages,
            status: mappedStatus,
            outputIndicatesFailure: failed,
            startedAt: evtTimestamp,
            completedAt: evt.kind === "tool_call_finished" ? evtTimestamp : null,
            updatedAt: evtTimestamp,
          };
          this.toolAccumulators.set(evt.call_id, acc);
          const orphanToolItem: OrchestrationV2TurnItem = {
            id: itemId,
            threadId,
            runId,
            nodeId,
            providerThreadId: ctx.activeProviderThreadId,
            providerTurnId: null,
            nativeItemRef: null,
            parentItemId: null,
            ordinal: this.rawItems.length,
            status: acc.status,
            title: acc.title,
            startedAt: evtTimestamp,
            completedAt: acc.completedAt,
            updatedAt: evtTimestamp,
            type: "command_execution",
            input: acc.input,
            ...outputFields,
            outputIndicatesFailure: acc.outputIndicatesFailure,
          };
          this.rawItems.push(
            this.presentToolItemWithImages(orphanToolItem, acc, ctx.imageWorkspaceRoot),
          );
        }
        break;
      }

      case "plan_updated": {
        this.upsertTodoListPlan(
          ctx,
          evt.turn_id,
          evtTimestamp,
          evt.entries.map((entry) => ({ text: entry.content, status: entry.status })),
        );
        break;
      }

      case "proposed_plan": {
        const planId = PlanId.make(evt.plan_id);
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-proposed-plan-${evt.plan_id}`);
        for (const [existingId, existingPlan] of this.plansById.entries()) {
          if (existingPlan.kind === "proposed_plan" && existingPlan.status !== "superseded") {
            this.plansById.set(existingId, { ...existingPlan, status: "superseded" });
          }
        }
        this.plansById.set(planId, {
          id: planId,
          threadId,
          runId,
          nodeId,
          status: "active",
          kind: "proposed_plan",
          markdown: evt.markdown,
        });
        this.plansCacheDirty = true;
        this.rawItems.push({
          id: TurnItemId.make(`item-proposed-plan-${evt.plan_id}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: ctx.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: this.rawItems.length,
          status: "completed",
          title: "Plan",
          startedAt: evtTimestamp,
          completedAt: evtTimestamp,
          updatedAt: evtTimestamp,
          type: "proposed_plan",
          planId,
          markdown: evt.markdown,
          streaming: false,
        });
        break;
      }

      case "permission_requested": {
        const requestId = RuntimeRequestId.make(evt.approval_id);
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-approval-${evt.approval_id}`);
        this.runtimeRequestsById.set(evt.approval_id, {
          id: requestId,
          nodeId,
          providerTurnId: null,
          nativeRequestRef: null,
          kind: "permission",
          status: "pending",
          responseCapability: {
            type: "live",
            providerSessionId: ProviderSessionId.make(
              ctx.providerSessionId || `session-${ctx.rawThreadId}`,
            ),
          },
          createdAt: evtTimestamp,
          resolvedAt: null,
        });
        this.runtimeRequestsVersion += 1;
        const idx = this.rawItems.length;
        this.approvalItemIndexById.set(evt.approval_id, idx);
        const rawInput = extractUnredactedRawInput(evt.payload);
        this.rawItems.push({
          id: TurnItemId.make(`item-approval-${evt.approval_id}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: ctx.activeProviderThreadId,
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
        const existingReq = this.runtimeRequestsById.get(evt.approval_id);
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
          this.runtimeRequestsById.set(evt.approval_id, {
            ...existingReq,
            status: nextReqStatus,
            resolvedAt: evtTimestamp,
            ...(decision !== undefined ? { decision } : {}),
          });
          this.runtimeRequestsVersion += 1;
        }
        const itemIdx = this.approvalItemIndexById.get(evt.approval_id);
        if (itemIdx !== undefined) {
          const prevItem = this.rawItems[itemIdx];
          if (prevItem && prevItem.type === "approval_request") {
            this.rawItems[itemIdx] = {
              ...prevItem,
              status: evt.status === "approved" ? "completed" : "cancelled",
              completedAt: evtTimestamp,
              updatedAt: evtTimestamp,
            };
          }
        }
        break;
      }

      case "user_input_requested": {
        const request = asConfigRecord(evt.requested_schema);
        if (request.kind === "kingscode.peer-link") {
          const idx = this.rawItems.length;
          this.userInputItemIndexById.set(evt.request_id, idx);
          this.rawItems.push({
            id: TurnItemId.make(`item-peer-link-${evt.request_id}`),
            threadId,
            runId: toRunId(evt.turn_id),
            nodeId: NodeId.make(`node-peer-link-${evt.request_id}`),
            providerThreadId: ctx.activeProviderThreadId,
            providerTurnId: null,
            nativeItemRef: null,
            parentItemId: null,
            ordinal: idx,
            status: "running",
            title: null,
            startedAt: evtTimestamp,
            completedAt: null,
            updatedAt: evtTimestamp,
            type: "link_request",
            reason: typeof request.reason === "string" ? request.reason : evt.message,
            ...(typeof request.url === "string" && request.url.trim() ? { url: request.url } : {}),
            ...(typeof request.environmentId === "string" && request.environmentId.trim()
              ? { environmentId: EnvironmentId.make(request.environmentId) }
              : {}),
            ...(typeof request.label === "string" ? { label: request.label } : {}),
            ...(typeof request.hint === "string" ? { hint: request.hint } : {}),
            ...(Schema.is(AuthMcpClientAccess)(request.requestedAccess)
              ? { requestedAccess: request.requestedAccess }
              : {}),
            linkStatus: "pending",
          });
          break;
        }
        // A secret card (from the `request_secret` tool) is a `secret_request` item, not a question.
        const secretCard = readSecretCard(evt.requested_schema);
        if (secretCard !== null) {
          const secretIdx = this.rawItems.length;
          this.userInputItemIndexById.set(evt.request_id, secretIdx);
          this.rawItems.push(
            buildSecretRequestItem(
              {
                id: TurnItemId.make(secretRequestItemId(evt.request_id)),
                threadId,
                runId: toRunId(evt.turn_id),
                nodeId: NodeId.make(`node-secret-${evt.request_id}`),
                providerThreadId: ctx.activeProviderThreadId,
                providerTurnId: null,
                nativeItemRef: null,
                parentItemId: null,
                ordinal: secretIdx,
                title: null,
                startedAt: evtTimestamp,
                completedAt: null,
                updatedAt: evtTimestamp,
              },
              secretCard,
            ),
          );
          break;
        }
        const requestId = RuntimeRequestId.make(evt.request_id);
        const runId = toRunId(evt.turn_id);
        const nodeId = NodeId.make(`node-user-input-${evt.request_id}`);
        const spec = buildUserInputPromptSpec(evt.requested_schema, evt.message);
        this.userInputSpecsById.set(evt.request_id, spec);
        this.runtimeRequestsById.set(evt.request_id, {
          id: requestId,
          nodeId,
          providerTurnId: null,
          nativeRequestRef: null,
          kind: "user_input",
          status: "pending",
          responseCapability: {
            type: "live",
            providerSessionId: ProviderSessionId.make(
              ctx.providerSessionId || `session-${ctx.rawThreadId}`,
            ),
          },
          createdAt: evtTimestamp,
          resolvedAt: null,
        });
        this.runtimeRequestsVersion += 1;
        const idx = this.rawItems.length;
        this.userInputItemIndexById.set(evt.request_id, idx);
        this.rawItems.push({
          id: TurnItemId.make(`item-user-input-${evt.request_id}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: ctx.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: idx,
          status: "running",
          title: null,
          startedAt: evtTimestamp,
          completedAt: null,
          updatedAt: evtTimestamp,
          type: "user_input_request",
          requestId,
          questions: [...spec.questions],
        });
        break;
      }

      case "user_input_resolved": {
        const requestIndex = this.userInputItemIndexById.get(evt.request_id);
        const linkItem = requestIndex === undefined ? undefined : this.rawItems[requestIndex];
        if (requestIndex !== undefined && linkItem?.type === "link_request") {
          const outcome = asConfigRecord(evt.content);
          const linkStatus =
            Schema.is(OrchestrationV2LinkRequestStatus)(outcome.linkStatus) &&
            outcome.linkStatus !== "pending"
              ? outcome.linkStatus
              : "cancelled";
          this.rawItems[requestIndex] = {
            ...linkItem,
            linkStatus,
            status:
              linkStatus === "failed"
                ? "failed"
                : linkStatus === "cancelled"
                  ? "cancelled"
                  : "completed",
            completedAt: evtTimestamp,
            updatedAt: evtTimestamp,
            ...(typeof outcome.linkedEnvironmentId === "string" &&
            outcome.linkedEnvironmentId.trim()
              ? { linkedEnvironmentId: EnvironmentId.make(outcome.linkedEnvironmentId) }
              : {}),
            ...(typeof outcome.linkedLabel === "string"
              ? { linkedLabel: outcome.linkedLabel }
              : {}),
            ...(Schema.is(AuthMcpClientAccess)(outcome.linkedAccess)
              ? { linkedAccess: outcome.linkedAccess }
              : {}),
            ...(typeof outcome.failure === "string" ? { failure: outcome.failure } : {}),
          };
          break;
        }
        const secretIdx = requestIndex;
        const secretItem = secretIdx === undefined ? undefined : this.rawItems[secretIdx];
        if (secretIdx !== undefined && secretItem?.type === "secret_request") {
          this.rawItems[secretIdx] = resolveSecretRequestItem(secretItem, evt.status, evtTimestamp);
          break;
        }
        const existingReq = this.runtimeRequestsById.get(evt.request_id);
        const nextReqStatus: OrchestrationV2RuntimeRequest["status"] =
          evt.status === "expired"
            ? "expired"
            : evt.status === "cancelled"
              ? "cancelled"
              : "resolved";
        const resolvedAnswers =
          evt.status === "answered" && evt.content !== null && evt.content !== undefined
            ? (this.userInputSpecsById.get(evt.request_id)?.toAnswers(evt.content) ??
              (typeof evt.content === "object" && !Array.isArray(evt.content)
                ? (evt.content as ProviderUserInputAnswers)
                : undefined))
            : undefined;
        if (existingReq) {
          this.runtimeRequestsById.set(evt.request_id, {
            ...existingReq,
            status: nextReqStatus,
            resolvedAt: evtTimestamp,
            ...(resolvedAnswers !== undefined ? { answers: resolvedAnswers } : {}),
          });
          this.runtimeRequestsVersion += 1;
        }
        const itemIdx = this.userInputItemIndexById.get(evt.request_id);
        if (itemIdx !== undefined) {
          const prevItem = this.rawItems[itemIdx];
          if (prevItem && prevItem.type === "user_input_request") {
            this.rawItems[itemIdx] = {
              ...prevItem,
              status: evt.status === "answered" ? "completed" : "cancelled",
              completedAt: evtTimestamp,
              updatedAt: evtTimestamp,
            };
          }
        }
        break;
      }

      case "provider_retry_updated": {
        const runId = toRunId(evt.turn_id);
        const updatedAt = utcFromMs(evt.updated_at_ms);
        const itemStatus: OrchestrationV2TurnItem["status"] =
          evt.status === "completed"
            ? "completed"
            : evt.status === "failed"
              ? "failed"
              : evt.status === "interrupted"
                ? "interrupted"
                : "running";
        const itemTitle =
          evt.status === "completed"
            ? "Provider recovered"
            : evt.status === "failed"
              ? "Provider error"
              : evt.status === "interrupted"
                ? "Provider retry stopped"
                : "Provider retry";
        const failureMessage =
          evt.message.trim().slice(0, 4_096).trim() || "Network connection lost.";
        const retry = {
          attempt: Math.max(1, Math.trunc(evt.attempt)),
          maxAttempts:
            typeof evt.max_attempts === "number" && evt.max_attempts >= 1
              ? Math.trunc(evt.max_attempts)
              : null,
          retryDelayMs:
            evt.status === "running" && typeof evt.retry_delay_ms === "number"
              ? Math.max(0, Math.trunc(evt.retry_delay_ms))
              : null,
        };
        const failure = {
          class: "transport_error" as const,
          message: failureMessage,
          code: null,
          retryable: evt.status === "running",
        };
        const existingIdx = this.providerRetryItemIndexByTurnId.get(evt.turn_id);
        const prevItem = existingIdx !== undefined ? this.rawItems[existingIdx] : undefined;
        if (existingIdx !== undefined && prevItem && prevItem.type === "error") {
          this.rawItems[existingIdx] = {
            ...prevItem,
            status: itemStatus,
            title: itemTitle,
            completedAt: evt.status === "running" ? null : updatedAt,
            updatedAt,
            failure,
            retry,
          };
        } else {
          this.providerRetryItemIndexByTurnId.set(evt.turn_id, this.rawItems.length);
          this.rawItems.push({
            id: TurnItemId.make(`item-error-${evt.turn_id}`),
            threadId,
            runId,
            nodeId: NodeId.make(`node-error-${evt.turn_id}`),
            providerThreadId: ctx.activeProviderThreadId,
            providerTurnId: ProviderTurnId.make(`provider-turn-${evt.turn_id}`),
            nativeItemRef: null,
            parentItemId: null,
            ordinal: this.rawItems.length,
            status: itemStatus,
            title: itemTitle,
            startedAt: updatedAt,
            completedAt: evt.status === "running" ? null : updatedAt,
            updatedAt,
            type: "error",
            failure,
            retry,
          });
        }
        break;
      }

      case "turn_failed": {
        const runId = toRunId(evt.turn_id);
        const finishedAt = utcFromMs(evt.finished_at_ms);
        const failure =
          evt.failure_class === "usage_limit"
            ? {
                class: "usage_limit" as const,
                message: evt.message.trim().slice(0, 4_096).trim() || "Usage limit reached",
                code: null,
                retryable: true,
                ...(typeof evt.usage_limit_reset_at_ms === "number"
                  ? { resetAt: isoFromMs(evt.usage_limit_reset_at_ms) }
                  : {}),
              }
            : {
                class: "provider_error" as const,
                message: evt.message.trim().slice(0, 4_096).trim() || "Turn failed",
                code: evt.auth_required ? "auth_required" : null,
                retryable: false,
              };
        const existingIdx = this.providerRetryItemIndexByTurnId.get(evt.turn_id);
        const prevItem = existingIdx !== undefined ? this.rawItems[existingIdx] : undefined;
        if (existingIdx !== undefined && prevItem && prevItem.type === "error") {
          this.rawItems[existingIdx] = {
            ...prevItem,
            // The recovery banner and the sidebar's "limited" read the run's root failure.
            nodeId: NodeId.make(
              evt.failure_class === "usage_limit"
                ? `root-${evt.turn_id}`
                : `node-error-${evt.turn_id}`,
            ),
            status: "failed",
            title: prevItem.retry !== undefined ? "Provider error" : "Turn failed",
            completedAt: finishedAt,
            updatedAt: finishedAt,
            failure,
            ...(prevItem.retry !== undefined
              ? { retry: { ...prevItem.retry, retryDelayMs: null } }
              : {}),
          };
        } else {
          this.rawItems.push({
            id: TurnItemId.make(`item-error-${evt.turn_id}-${record.seq}`),
            threadId,
            runId,
            // The recovery banner and the sidebar's "limited" read the run's root failure.
            nodeId: NodeId.make(
              evt.failure_class === "usage_limit"
                ? `root-${evt.turn_id}`
                : `node-error-${evt.turn_id}`,
            ),
            providerThreadId: ctx.activeProviderThreadId,
            providerTurnId: null,
            nativeItemRef: null,
            parentItemId: null,
            ordinal: this.rawItems.length,
            status: "failed",
            title: "Turn failed",
            startedAt: finishedAt,
            completedAt: finishedAt,
            updatedAt: finishedAt,
            type: "error",
            failure,
          });
        }
        break;
      }

      case "queue_updated":
        this.latestQueue = evt.queued;
        break;

      case "context_usage": {
        this.contextUsageByTurnId.set(evt.turn_id, {
          used: evt.used,
          size: evt.size,
          autoCompactThreshold: evt.auto_compact_threshold ?? null,
          breakdown: evt.breakdown ?? null,
          updatedAt: evtTimestamp,
        });
        this.contextUsageVersion += 1;
        break;
      }

      case "turn_completed":
      case "turn_interrupted": {
        const existingIdx = this.providerRetryItemIndexByTurnId.get(evt.turn_id);
        const prevItem = existingIdx !== undefined ? this.rawItems[existingIdx] : undefined;
        if (
          existingIdx !== undefined &&
          prevItem &&
          prevItem.type === "error" &&
          prevItem.status === "running"
        ) {
          const finishedAt = utcFromMs(evt.finished_at_ms);
          this.rawItems[existingIdx] = {
            ...prevItem,
            status: evt.kind === "turn_completed" ? "completed" : "interrupted",
            title: evt.kind === "turn_completed" ? "Provider recovered" : "Provider retry stopped",
            completedAt: finishedAt,
            updatedAt: finishedAt,
            ...(prevItem.retry !== undefined
              ? { retry: { ...prevItem.retry, retryDelayMs: null } }
              : {}),
          };
        }
        this.setupFailure = null;
        break;
      }

      case "turn_started":
      case "mode_changed":
      case "session_exited":
        this.setupFailure = null;
        break;
      case "thread_status_changed":
        this.setupFailure =
          evt.status === "setup_failed"
            ? { message: evt.message?.trim() || "Worktree setup failed.", atMs: record.createdAtMs }
            : null;
        break;
      case "project_updated":
      case "project_removed":
      case "thread_updated":
      case "thread_deleted":
      case "checkpoint_captured":
      case "thread_rolled_back":
        break;
    }
  }

  /**
   * Produces a complete `OrchestrationV2ThreadProjection` from the folded durable state plus
   * live thread metadata, `inFlight`, `liveDeltas`, and subagent children. Never mutates folded
   * durable state so repeated calls during streaming remain pure and incremental.
   */
  build(input: IncrementalThreadProjectionInput): OrchestrationV2ThreadProjection {
    const {
      thread,
      turns,
      inFlight,
      liveDeltas = [],
      projectRootPath,
      subagentChildren = [],
      historyStartTurnIndex = null,
    } = input;

    const nextContext = buildThreadProjectionFoldContext(thread, turns, projectRootPath);
    if (
      this.needsFullRebuild ||
      this.foldContext === null ||
      !sameThreadProjectionFoldContext(this.foldContext, nextContext)
    ) {
      this.clearFoldedState();
      this.foldContext = nextContext;
      for (const record of this.events) {
        this.foldSingleEvent(record, nextContext);
      }
      this.lastAppliedSeq = this.events.at(-1)?.seq ?? null;
      this.needsFullRebuild = false;
      this.fullRebuildCount += 1;
    }

    const threadId = nextContext.threadId;
    const instanceId = instanceIdForAgentId(thread.providerAgentId || "opencode");
    const modelSelection = threadModelSelection(thread, instanceId);
    const createdAt = utcFromMs(thread.createdAtMs);
    const updatedAt = utcFromMs(thread.updatedAtMs);
    const resolvedProviderThreadId = nextContext.activeProviderThreadId;

    const isDelegatedSubagent = Boolean(thread.subagent);
    const appThread: OrchestrationV2AppThread = {
      createdBy: isDelegatedSubagent ? "agent" : "user",
      creationSource: isDelegatedSubagent ? "mcp" : "web",
      id: threadId,
      projectId: ProjectId.make(thread.projectId),
      title: thread.title.trim() || "New Thread",
      providerInstanceId: instanceId,
      modelSelection,
      runtimeMode: thread.runtimeMode,
      interactionMode: thread.interactionMode,
      branch: thread.branch?.trim() ? thread.branch : null,
      worktreePath: thread.worktreePath?.trim() ? thread.worktreePath : null,
      ...threadLinkShellFields(thread),
      activeProviderThreadId: resolvedProviderThreadId,
      lineage: mapThreadForkLineage(thread, threadId),
      forkedFrom: mapThreadForkedFrom(thread),
      createdAt,
      updatedAt,
      archivedAt: thread.archived ? updatedAt : null,
      ...mapThreadOrganization(thread),
      lastVisitedAt: null,
      deletedAt: null,
    };

    const hasZeroBasedTurns = turns.some((t) => t.turnIndex === 0);
    const turnOrdinalFor = (turn: DaemonTurn, idx: number): number =>
      hasZeroBasedTurns
        ? Math.max(1, turn.turnIndex + 1, idx + 1)
        : Math.max(1, turn.turnIndex, idx + 1);

    const scopeCwd = thread.worktreePath?.trim() || projectRootPath?.trim() || "/";
    const hasWorkspacePath = Boolean(thread.worktreePath?.trim() || projectRootPath?.trim());
    let checkpointScopes: ReadonlyArray<OrchestrationV2CheckpointScope>;
    let checkpoints: ReadonlyArray<OrchestrationV2Checkpoint>;
    let checkpointIdByRunId: Map<RunId, CheckpointId>;
    const prevCheckpoints = this.lastCheckpointCache;
    if (
      prevCheckpoints !== null &&
      prevCheckpoints.threadId === thread.id &&
      prevCheckpoints.scopeCwd === scopeCwd &&
      prevCheckpoints.hasWorkspacePath === hasWorkspacePath &&
      prevCheckpoints.resolvedProviderThreadId === resolvedProviderThreadId &&
      prevCheckpoints.createdAtMs === thread.createdAtMs &&
      sameTurnsForCheckpoints(prevCheckpoints.turns, turns)
    ) {
      checkpointScopes = prevCheckpoints.checkpointScopes;
      checkpoints = prevCheckpoints.checkpoints;
      checkpointIdByRunId = prevCheckpoints.checkpointIdByRunId;
    } else {
      const nextCheckpointScopes: Array<OrchestrationV2CheckpointScope> = [];
      const nextCheckpoints: Array<OrchestrationV2Checkpoint> = [];
      checkpointIdByRunId = new Map<RunId, CheckpointId>();

      if (turns.length > 0 || hasWorkspacePath) {
        const rootScopeId = CheckpointScopeId.make(`scope:${thread.id}`);
        nextCheckpointScopes.push({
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
          nextCheckpoints.push({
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
            files: EMPTY_CHECKPOINT_FILES,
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
            nextCheckpoints.push({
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
              files: this.mapCheckpointFilesCached(turn.checkpointFiles),
              capturedAt: utcFromMs(turn.finishedAtMs ?? turn.startedAtMs),
            });
            previousCheckpointId = cpId;
            checkpointIdByRunId.set(runId, cpId);
          }
        }
      }

      checkpointScopes =
        nextCheckpointScopes.length === 0 ? EMPTY_CHECKPOINT_SCOPES : nextCheckpointScopes;
      checkpoints = nextCheckpoints.length === 0 ? EMPTY_CHECKPOINTS : nextCheckpoints;
      this.lastCheckpointCache = {
        threadId: thread.id,
        scopeCwd,
        hasWorkspacePath,
        resolvedProviderThreadId,
        createdAtMs: thread.createdAtMs,
        turns,
        checkpointScopes,
        checkpoints,
        checkpointIdByRunId,
      };
    }

    let baseRuns: ReadonlyArray<OrchestrationV2Run>;
    const prevBaseRuns = this.lastBaseRunsCache;
    if (
      prevBaseRuns !== null &&
      prevBaseRuns.threadId === threadId &&
      prevBaseRuns.instanceId === instanceId &&
      prevBaseRuns.model === modelSelection.model &&
      prevBaseRuns.resolvedProviderThreadId === resolvedProviderThreadId &&
      prevBaseRuns.userMessageByTurnVersion === this.userMessageByTurnVersion &&
      prevBaseRuns.checkpointIdByRunId === checkpointIdByRunId &&
      sameTurnsForRuns(prevBaseRuns.turns, turns)
    ) {
      baseRuns = prevBaseRuns.runs;
    } else {
      baseRuns =
        turns.length === 0
          ? EMPTY_RUNS
          : turns.map((turn, idx) => {
              const runId = RunId.make(turn.id);
              return {
                id: runId,
                threadId,
                ordinal: turnOrdinalFor(turn, idx),
                providerInstanceId: instanceId,
                modelSelection,
                providerThreadId: appThread.activeProviderThreadId,
                userMessageId:
                  this.userMessageByTurn.get(turn.id) ?? MessageId.make(`user-${turn.id}`),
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
      this.lastBaseRunsCache = {
        threadId,
        instanceId,
        model: modelSelection.model,
        resolvedProviderThreadId,
        userMessageByTurnVersion: this.userMessageByTurnVersion,
        checkpointIdByRunId,
        turns,
        runs: baseRuns,
      };
    }

    const extraRuns: OrchestrationV2Run[] = [];
    const needsTurnById = subagentChildren.length > 0;
    const turnByIdForSubagents = needsTurnById
      ? new Map<string, DaemonTurn>(turns.map((t) => [t.id, t]))
      : undefined;
    const toRunId = (turnId: string | null): RunId | null => (turnId ? RunId.make(turnId) : null);

    // Clone the folded arrays before applying ephemeral/presentation transforms so durable state
    // stays untouched across repeated builds during streaming.
    const workingMessages: OrchestrationV2ConversationMessage[] = [...this.messages];
    const workingRawItems: Array<OrchestrationV2TurnItem> = [...this.rawItems];

    const projectedSubagents = presentSubagentWork(
      workingRawItems,
      this.nativeSubagentInfoByCallId,
      this.nativeConversationIdByCallId,
      this.parentCallIdByCallId,
      this.webFetchAgentCallIds,
      {
        threadId,
        driver: driverForAgentId(thread.providerAgentId),
        providerInstanceId: appThread.providerInstanceId,
      },
    );

    // Project persisted `app_owned` delegated subagent children into both `projection.subagents`
    // and durable `subagent` timeline items (which `withoutSubagentDelegationRows` pairs with the
    // `delegate_task` tool row in the same run).
    if (subagentChildren.length > 0) {
      const fallbackRunId = baseRuns.at(-1)?.id ?? null;
      const earliestLoadedTurnStartedAtMs =
        historyStartTurnIndex !== null
          ? turns.reduce<number | null>(
              (min, turn) =>
                turn.turnIndex >= historyStartTurnIndex && (min === null || turn.startedAtMs < min)
                  ? turn.startedAtMs
                  : min,
              null,
            )
          : null;
      for (const child of subagentChildren) {
        if (child.subagent?.parentThreadId !== thread.id) continue;
        const built = buildAppOwnedSubagentProjection({
          parentThreadId: threadId,
          fallbackRunId,
          child,
          driver: driverForAgentId(child.providerAgentId),
          providerInstanceId: instanceIdForAgentId(child.providerAgentId || "opencode"),
          ordinal: workingRawItems.length,
          utcFromMs,
        });
        if (built === null) continue;
        projectedSubagents.push(built.subagent);
        // Keep unloaded-turn subagents in `projection.subagents` for lineage, but defer their
        // timeline cards until earlier history pages bring their owning turn into the window.
        if (historyStartTurnIndex !== null) {
          const parentTurn = child.subagent.parentTurnId
            ? turnByIdForSubagents?.get(child.subagent.parentTurnId)
            : undefined;
          const isBeforeLoadedHistory =
            parentTurn !== undefined
              ? parentTurn.turnIndex < historyStartTurnIndex
              : earliestLoadedTurnStartedAtMs !== null &&
                child.createdAtMs < earliestLoadedTurnStartedAtMs;
          if (isBeforeLoadedHistory) {
            continue;
          }
        }
        const insertAt = findSubagentTimelineInsertIndex(
          workingRawItems,
          child.subagent.taskId,
          built.item.runId,
          turnByIdForSubagents!,
        );
        if (insertAt !== -1) {
          workingRawItems.splice(insertAt, 0, built.item);
        } else {
          workingRawItems.push(built.item);
        }
      }
    }

    const subagents = reuseArrayIfUnchanged(
      this.lastSubagents,
      projectedSubagents,
      EMPTY_SUBAGENTS,
    );
    this.lastSubagents = subagents;

    // The daemon records a failed setup on the thread, not a run; the UI offers "Retry" on a
    // failed run that prepared a workspace, which `prepared-run.retry` maps to `thread.retry_setup`.
    let nextExtraOrdinal = baseRuns.reduce((max, run) => Math.max(max, run.ordinal), 0);
    if (thread.status === "setup_failed" && this.setupFailure !== null && thread.worktreePath) {
      const runId = setupRetryRunId(thread.id);
      const failedAt = utcFromMs(this.setupFailure.atMs);
      nextExtraOrdinal += 1;
      extraRuns.push({
        id: runId,
        threadId,
        ordinal: nextExtraOrdinal,
        providerInstanceId: instanceId,
        modelSelection,
        providerThreadId: appThread.activeProviderThreadId,
        userMessageId: MessageId.make(`setup-${thread.id}`),
        rootNodeId: null,
        activeAttemptId: null,
        status: "failed",
        requestedAt: failedAt,
        startedAt: failedAt,
        completedAt: failedAt,
        checkpointId: null,
        contextHandoffId: null,
        workspacePreparation: { type: "existing_worktree", worktreePath: thread.worktreePath },
      });
      workingRawItems.push({
        id: TurnItemId.make(`item-setup-failed-${thread.id}-${this.setupFailure.atMs}`),
        threadId,
        runId,
        nodeId: NodeId.make(`node-setup-${thread.id}`),
        providerThreadId: appThread.activeProviderThreadId,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: workingRawItems.length,
        status: "failed",
        title: "Worktree setup failed",
        startedAt: failedAt,
        completedAt: failedAt,
        updatedAt: failedAt,
        type: "error",
        failure: {
          class: "provider_error",
          message: this.setupFailure.message.slice(0, 4_096),
          code: ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE,
          retryable: true,
        },
      });
    }

    // Queued follow-ups become queued runs, which the composer's queue panel lists and acts on.
    // The queue only waits on its own while a turn runs; otherwise it is paused (held) until the
    // user resumes it. A message whose turn already started is skipped until the queue update
    // that removes it arrives.
    const queuedStartedIds: string[] = [];
    if (this.latestQueue.length > 0) {
      const isTurnActive = thread.status === "running" || thread.status === "waiting_approval";
      const startedMessageIds = new Set<string>(workingMessages.map((message) => message.id));
      let queuePosition = 0;
      for (const queued of this.latestQueue) {
        const messageId = MessageId.make(queued.messageId ?? `queued-${queued.id}`);
        if (startedMessageIds.has(messageId)) {
          queuedStartedIds.push(queued.id);
          continue;
        }
        const runId = RunId.make(queued.id);
        const queuedAt = utcFromMs(queued.createdAtMs);
        nextExtraOrdinal += 1;
        queuePosition += 1;
        extraRuns.push({
          id: runId,
          threadId,
          ordinal: nextExtraOrdinal,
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
        workingMessages.push({
          createdBy: "user",
          creationSource: "web",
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
    }

    const runs: ReadonlyArray<OrchestrationV2Run> =
      extraRuns.length === 0 ? baseRuns : [...baseRuns, ...extraRuns];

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
        (kind === "text" && this.completedTextKeys.has(key)) ||
        (kind === "thinking" && this.completedThinkingKeys.has(key))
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

    // Keep delta-appended tool output in a per-build map so `toolAccumulators` stays immutable.
    const deltaToolOutputByCallId = new Map<string, string>();
    for (const delta of liveDeltas) {
      if (delta.kind === "text_delta" || delta.kind === "thinking_delta") {
        const kind = delta.kind === "thinking_delta" ? "thinking" : "text";
        const baseKey = `${delta.turn_id}:${delta.message_id}:${delta.content_index}`;
        if (
          (kind === "text" && this.completedTextKeys.has(baseKey)) ||
          (kind === "thinking" && this.completedThinkingKeys.has(baseKey))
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
        const acc = this.toolAccumulators.get(delta.call_id);
        if (acc && acc.status === "running") {
          const nextOutput =
            (deltaToolOutputByCallId.get(delta.call_id) ?? acc.rawOutput) + delta.chunk;
          deltaToolOutputByCallId.set(delta.call_id, nextOutput);
          const itemId = TurnItemId.make(`item-tool-${delta.call_id}`);
          const hintedIdx = this.findRawItemIndex(itemId);
          const idx =
            hintedIdx !== -1 && workingRawItems[hintedIdx]?.id === itemId
              ? hintedIdx
              : workingRawItems.findIndex((item) => item.id === itemId);
          if (idx !== -1) {
            const prev = workingRawItems[idx];
            if (prev && prev.type === "command_execution") {
              const outputFields = formatToolItemOutput(nextOutput, false, this.clipToolOutputs);
              workingRawItems[idx] = {
                ...prev,
                ...outputFields,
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
        workingMessages.push({
          createdBy: "agent",
          creationSource: "web",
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
        workingRawItems.push({
          id: TurnItemId.make(`item-assistant-${messageId}`),
          threadId,
          runId,
          nodeId,
          providerThreadId: appThread.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: workingRawItems.length,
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
        workingRawItems.push({
          id: TurnItemId.make(`item-thinking-${buf.messageId}-${buf.contentIndex}`),
          threadId,
          runId,
          nodeId: NodeId.make(`node-thinking-${buf.messageId}-${buf.contentIndex}`),
          providerThreadId: appThread.activeProviderThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: workingRawItems.length,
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

    if (this.baseRuntimeRequestsVersion !== this.runtimeRequestsVersion) {
      this.baseRuntimeRequestsCache =
        this.runtimeRequestsById.size === 0
          ? EMPTY_RUNTIME_REQUESTS
          : Array.from(this.runtimeRequestsById.values());
      this.baseRuntimeRequestsVersion = this.runtimeRequestsVersion;
    }
    const extraRuntimeRequests: OrchestrationV2RuntimeRequest[] = [];
    const extraRuntimeRequestIds = new Set<string>();

    // Ensure any unresolved pending approvals from InFlightSnapshot are also represented.
    for (const pending of inFlight?.pendingApprovals ?? []) {
      if (
        pending.status !== "pending" ||
        this.runtimeRequestsById.has(pending.id) ||
        extraRuntimeRequestIds.has(pending.id)
      ) {
        continue;
      }
      extraRuntimeRequestIds.add(pending.id);
      const requestId = RuntimeRequestId.make(pending.id);
      const runId = toRunId(pending.turnId);
      const nodeId = NodeId.make(`node-approval-${pending.id}`);
      const reqTs = utcFromMs(pending.createdAtMs);
      extraRuntimeRequests.push({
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
      workingRawItems.push({
        id: TurnItemId.make(`item-approval-${pending.id}`),
        threadId,
        runId,
        nodeId,
        providerThreadId: appThread.activeProviderThreadId,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: workingRawItems.length,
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

    for (const pending of inFlight?.pendingUserInputs ?? []) {
      if (
        pending.status !== "pending" ||
        this.runtimeRequestsById.has(pending.id) ||
        extraRuntimeRequestIds.has(pending.id) ||
        this.userInputItemIndexById.has(pending.id)
      ) {
        continue;
      }
      extraRuntimeRequestIds.add(pending.id);
      const requestId = RuntimeRequestId.make(pending.id);
      const runId = toRunId(pending.turnId);
      const nodeId = NodeId.make(`node-user-input-${pending.id}`);
      const reqTs = utcFromMs(pending.createdAtMs);
      const itemBase = {
        threadId,
        runId,
        nodeId,
        providerThreadId: appThread.activeProviderThreadId,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: workingRawItems.length,
        title: null,
        startedAt: reqTs,
        completedAt: null,
        updatedAt: reqTs,
      };
      const secretCard = readSecretCard(pending.requestedSchema);
      if (secretCard !== null) {
        // A bounded replay can omit the request event. Keep the answer on the secret RPC path.
        workingRawItems.push(
          buildSecretRequestItem(
            { ...itemBase, id: TurnItemId.make(secretRequestItemId(pending.id)) },
            secretCard,
          ),
        );
        continue;
      }
      const spec = buildUserInputPromptSpec(pending.requestedSchema, pending.message);
      extraRuntimeRequests.push({
        id: requestId,
        nodeId,
        providerTurnId: null,
        nativeRequestRef: null,
        kind: "user_input",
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
      workingRawItems.push({
        ...itemBase,
        id: TurnItemId.make(`item-user-input-${pending.id}`),
        status: "running",
        type: "user_input_request",
        requestId,
        questions: [...spec.questions],
      });
    }

    const runtimeRequests: ReadonlyArray<OrchestrationV2RuntimeRequest> =
      extraRuntimeRequests.length === 0
        ? this.baseRuntimeRequestsCache
        : reuseArrayIfUnchanged(
            this.lastRuntimeRequests,
            [...this.baseRuntimeRequestsCache, ...extraRuntimeRequests],
            EMPTY_RUNTIME_REQUESTS,
          );
    this.lastRuntimeRequests = runtimeRequests;

    const normalizedItems: OrchestrationV2TurnItem[] = workingRawItems.map((item, ordinal) =>
      item.ordinal === ordinal ? item : { ...item, ordinal },
    );

    const prevVisible = this.lastVisibleTurnItems;
    let allVisibleWrappersReused = prevVisible.length === normalizedItems.length;
    const nextVisibleTurnItems: OrchestrationV2ProjectedTurnItem[] = normalizedItems.map(
      (item, position) => {
        const prev = prevVisible[position];
        if (
          prev !== undefined &&
          prev.position === position &&
          prev.visibility === "local" &&
          prev.sourceThreadId === threadId &&
          prev.sourceItemId === item.id &&
          prev.item === item
        ) {
          return prev;
        }
        allVisibleWrappersReused = false;
        return {
          position,
          visibility: "local",
          sourceThreadId: threadId,
          sourceItemId: item.id,
          item,
        };
      },
    );
    const visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem> =
      nextVisibleTurnItems.length === 0
        ? EMPTY_VISIBLE_TURN_ITEMS
        : allVisibleWrappersReused
          ? prevVisible
          : nextVisibleTurnItems;
    this.lastVisibleTurnItems = visibleTurnItems;

    // The client labels a running run "Starting <provider>" until it has a running provider turn.
    // The daemon records none, so a run gets one once the agent has produced output.
    // Settled runs also receive a providerTurn + activeAttemptId so `deriveAvailableRevertTurnCounts`
    // allows rewinding to any completed/interrupted/failed turn.
    let answeringRunIds: ReadonlySet<RunId> = EMPTY_STRING_SET as ReadonlySet<RunId>;
    let mutableAnsweringRunIds: Set<RunId> | null = null;
    for (let i = 0; i < normalizedItems.length; i += 1) {
      const item = normalizedItems[i]!;
      if (item.runId !== null && item.type !== "user_message") {
        if (mutableAnsweringRunIds === null) {
          mutableAnsweringRunIds = new Set<RunId>();
          answeringRunIds = mutableAnsweringRunIds;
        }
        mutableAnsweringRunIds.add(item.runId);
      }
    }

    let presentedRuns: ReadonlyArray<OrchestrationV2Run>;
    let providerTurns: ReadonlyArray<OrchestrationV2ThreadProjection["providerTurns"][number]>;
    let isConnecting: boolean;
    const prevPresented = this.lastPresentedRunsCache;
    if (
      prevPresented !== null &&
      prevPresented.threadId === threadId &&
      prevPresented.threadStatus === thread.status &&
      prevPresented.worktreePath === (thread.worktreePath ?? null) &&
      prevPresented.instanceId === instanceId &&
      prevPresented.model === modelSelection.model &&
      prevPresented.resolvedProviderThreadId === resolvedProviderThreadId &&
      prevPresented.userMessageByTurnVersion === this.userMessageByTurnVersion &&
      prevPresented.contextUsageVersion === this.contextUsageVersion &&
      prevPresented.checkpointIdByRunId === checkpointIdByRunId &&
      prevPresented.setupFailure === this.setupFailure &&
      prevPresented.latestQueue === this.latestQueue &&
      sameStringArray(prevPresented.queuedStartedIds, queuedStartedIds) &&
      sameTurnsForRuns(prevPresented.turns, turns) &&
      sameStringSet(prevPresented.answeringRunIds, answeringRunIds)
    ) {
      presentedRuns = prevPresented.runs;
      providerTurns = prevPresented.providerTurns;
      isConnecting = prevPresented.isConnecting;
    } else {
      const turnById =
        turnByIdForSubagents ?? new Map<string, DaemonTurn>(turns.map((t) => [t.id, t]));
      const nextProviderTurns: Array<OrchestrationV2ThreadProjection["providerTurns"][number]> = [];
      const providerThreadIdForTurns =
        resolvedProviderThreadId ?? ProviderThreadId.make(`session-${thread.id}`);
      let runsModified = false;
      const nextPresentedRuns = runs.map((run) => {
        const isAnsweredRunning =
          run.status === "running" &&
          (answeringRunIds.has(run.id) || this.contextUsageByTurnId.has(run.id));
        const isSettled =
          run.status === "completed" || run.status === "interrupted" || run.status === "failed";
        if (!isAnsweredRunning && !isSettled) return run;
        runsModified = true;
        const activeAttemptId = RunAttemptId.make(`attempt-${run.id}`);
        const tokenUsage = buildProviderTurnTokenUsage(
          this.contextUsageByTurnId.get(run.id),
          turnById.get(run.id),
        );
        nextProviderTurns.push({
          id: ProviderTurnId.make(`provider-turn-${run.id}`),
          providerThreadId: providerThreadIdForTurns,
          nodeId: NodeId.make(`root-${run.id}`),
          runAttemptId: activeAttemptId,
          nativeTurnRef: null,
          ordinal: run.ordinal,
          status: run.status,
          startedAt: run.startedAt,
          completedAt: run.completedAt,
          ...(tokenUsage !== undefined ? { tokenUsage } : {}),
        });
        return { ...run, activeAttemptId };
      });
      presentedRuns =
        nextPresentedRuns.length === 0 ? EMPTY_RUNS : runsModified ? nextPresentedRuns : runs;
      providerTurns = nextProviderTurns.length === 0 ? EMPTY_PROVIDER_TURNS : nextProviderTurns;
      isConnecting =
        thread.status === "running" &&
        runs.some(
          (run) =>
            run.status === "running" &&
            !answeringRunIds.has(run.id) &&
            !this.contextUsageByTurnId.has(run.id),
        );
      this.lastPresentedRunsCache = {
        threadId,
        threadStatus: thread.status,
        worktreePath: thread.worktreePath ?? null,
        instanceId,
        model: modelSelection.model,
        resolvedProviderThreadId,
        userMessageByTurnVersion: this.userMessageByTurnVersion,
        contextUsageVersion: this.contextUsageVersion,
        checkpointIdByRunId,
        setupFailure: this.setupFailure,
        latestQueue: this.latestQueue,
        queuedStartedIds,
        turns,
        answeringRunIds,
        runs: presentedRuns,
        providerTurns,
        isConnecting,
      };
    }

    let firstRunOrdinal: number | null = null;
    let lastRunOrdinal: number | null = null;
    for (let i = 0; i < turns.length; i += 1) {
      const turn = turns[i]!;
      if (turn.status === "superseded") continue;
      const ordinal = turnOrdinalFor(turn, i);
      if (firstRunOrdinal === null || ordinal < firstRunOrdinal) firstRunOrdinal = ordinal;
      if (lastRunOrdinal === null || ordinal > lastRunOrdinal) lastRunOrdinal = ordinal;
    }

    const driver = driverForAgentId(thread.providerAgentId);
    const providerThreadSessionId = thread.providerSessionId || `session-${thread.id}`;
    const providerThreadStatus: OrchestrationV2ProviderThread["status"] =
      thread.status === "running" || thread.status === "waiting_approval"
        ? "active"
        : thread.status === "error"
          ? "error"
          : "idle";
    const rawBackgroundTasks = inFlight?.backgroundTasks;
    const prevProviderThreads = this.lastProviderThreadsCache;
    let pendingBackgroundTasks: NonNullable<
      OrchestrationV2ProviderThread["pendingBackgroundTasks"]
    >;
    if (!rawBackgroundTasks || rawBackgroundTasks.length === 0) {
      pendingBackgroundTasks = EMPTY_BACKGROUND_TASKS;
    } else if (
      prevProviderThreads !== null &&
      (prevProviderThreads.rawBackgroundTasks === rawBackgroundTasks ||
        sameProjectionValue(prevProviderThreads.rawBackgroundTasks, rawBackgroundTasks))
    ) {
      pendingBackgroundTasks = prevProviderThreads.pendingBackgroundTasks;
    } else {
      const mapped = pendingBackgroundTasksFromAgent(rawBackgroundTasks);
      pendingBackgroundTasks = mapped.length === 0 ? EMPTY_BACKGROUND_TASKS : mapped;
    }

    let providerThreads: ReadonlyArray<OrchestrationV2ProviderThread>;
    if (resolvedProviderThreadId === null) {
      providerThreads = EMPTY_PROVIDER_THREADS;
    } else if (
      prevProviderThreads !== null &&
      prevProviderThreads.resolvedProviderThreadId === resolvedProviderThreadId &&
      prevProviderThreads.driver === driver &&
      prevProviderThreads.instanceId === instanceId &&
      prevProviderThreads.providerSessionId === providerThreadSessionId &&
      prevProviderThreads.threadId === threadId &&
      prevProviderThreads.status === providerThreadStatus &&
      prevProviderThreads.firstRunOrdinal === firstRunOrdinal &&
      prevProviderThreads.lastRunOrdinal === lastRunOrdinal &&
      prevProviderThreads.createdAtMs === thread.createdAtMs &&
      prevProviderThreads.updatedAtMs === thread.updatedAtMs &&
      prevProviderThreads.pendingBackgroundTasks === pendingBackgroundTasks
    ) {
      providerThreads = prevProviderThreads.providerThreads;
    } else {
      providerThreads = [
        {
          id: resolvedProviderThreadId,
          driver,
          providerInstanceId: instanceId,
          providerSessionId: ProviderSessionId.make(providerThreadSessionId),
          appThreadId: threadId,
          ownerNodeId: null,
          nativeThreadRef: null,
          nativeConversationHeadRef: null,
          status: providerThreadStatus,
          firstRunOrdinal,
          lastRunOrdinal,
          handoffIds: [],
          forkedFrom: null,
          createdAt,
          updatedAt,
          pendingBackgroundTasks,
        },
      ];
      this.lastProviderThreadsCache = {
        resolvedProviderThreadId,
        driver,
        instanceId,
        providerSessionId: providerThreadSessionId,
        threadId,
        status: providerThreadStatus,
        firstRunOrdinal,
        lastRunOrdinal,
        createdAtMs: thread.createdAtMs,
        updatedAtMs: thread.updatedAtMs,
        rawBackgroundTasks,
        pendingBackgroundTasks,
        providerThreads,
      };
    }

    const sessionId = thread.providerSessionId?.trim() ?? "";
    const providerSessionStatus: OrchestrationV2ProviderSession["status"] =
      thread.status === "running"
        ? "running"
        : thread.status === "waiting_approval"
          ? "waiting"
          : "ready";
    const prevProviderSessions = this.lastProviderSessionsCache;
    let providerSessions: ReadonlyArray<OrchestrationV2ProviderSession>;
    if (!sessionId) {
      providerSessions = EMPTY_PROVIDER_SESSIONS;
    } else if (
      prevProviderSessions !== null &&
      prevProviderSessions.sessionId === sessionId &&
      prevProviderSessions.driver === driver &&
      prevProviderSessions.instanceId === instanceId &&
      prevProviderSessions.status === providerSessionStatus &&
      prevProviderSessions.cwd === scopeCwd &&
      prevProviderSessions.model === modelSelection.model &&
      prevProviderSessions.isConnecting === isConnecting &&
      prevProviderSessions.createdAtMs === thread.createdAtMs &&
      prevProviderSessions.updatedAtMs === thread.updatedAtMs
    ) {
      providerSessions = prevProviderSessions.providerSessions;
    } else {
      providerSessions = kingsCodeProviderSessions(
        thread,
        instanceId,
        scopeCwd,
        modelSelection.model,
        createdAt,
        updatedAt,
        isConnecting,
      );
      this.lastProviderSessionsCache = {
        sessionId,
        driver,
        instanceId,
        status: providerSessionStatus,
        cwd: scopeCwd,
        model: modelSelection.model,
        isConnecting,
        createdAtMs: thread.createdAtMs,
        updatedAtMs: thread.updatedAtMs,
        providerSessions,
      };
    }

    if (this.plansCacheDirty) {
      this.plansCache =
        this.plansById.size === 0 ? EMPTY_PLANS : Array.from(this.plansById.values());
      this.plansCacheDirty = false;
    }

    return {
      thread: appThread,
      runs: presentedRuns,
      attempts: EMPTY_ATTEMPTS,
      nodes: EMPTY_NODES,
      subagents,
      providerSessions,
      providerThreads,
      providerTurns,
      runtimeRequests,
      messages: workingMessages,
      plans: this.plansCache,
      turnItems: normalizedItems,
      checkpointScopes,
      checkpoints,
      contextHandoffs: EMPTY_CONTEXT_HANDOFFS,
      contextTransfers: EMPTY_CONTEXT_TRANSFERS,
      visibleTurnItems,
      updatedAt,
    };
  }
}

/** Creates an `IncrementalThreadProjection` accumulator with standard tool output clipping. */
export function createIncrementalThreadProjection(
  clipToolOutputs = true,
): IncrementalThreadProjection {
  return new IncrementalThreadProjection(clipToolOutputs);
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
  return buildThreadProjectionWithClipping(input, true);
}

function buildThreadProjectionWithClipping(
  input: BuildThreadProjectionInput,
  clipToolOutputs: boolean,
): OrchestrationV2ThreadProjection {
  const incremental = new IncrementalThreadProjection(clipToolOutputs);
  incremental.reset(input.events, { deduplicateBySeq: false });
  return incremental.build(input);
}

/**
 * Builds a read-only `OrchestrationV2ThreadProjection` for a synthetic provider-native subagent
 * child thread (`native-subagent--<parentThreadId>--call--<callId>`) from its parent projection
 * and optional Antigravity `NativeChildWork` transcript.
 */
export function buildNativeSubagentChildProjection(input: {
  readonly parentProjection: OrchestrationV2ThreadProjection;
  readonly callId: string;
  readonly nativeWork?: NativeChildWork | null;
}): OrchestrationV2ThreadProjection | null {
  const { parentProjection, callId, nativeWork } = input;
  const parentItemId = TurnItemId.make(`item-tool-${callId}`);
  const subagentItem = parentProjection.turnItems.find(
    (item): item is Extract<OrchestrationV2TurnItem, { readonly type: "subagent" }> =>
      item.id === parentItemId && item.type === "subagent",
  );
  if (!subagentItem) {
    return null;
  }
  const subagentRecord = parentProjection.subagents.find(
    (entry) => entry.id === subagentItem.subagentId,
  );
  if (!subagentRecord) {
    return null;
  }

  const childThreadId = makeNativeSubagentThreadId(parentProjection.thread.id, callId);
  const childRunId = RunId.make(`run-native-${callId}`);
  const userMessageId = MessageId.make(`user-native-${callId}`);
  const startedAt = subagentRecord.startedAt ?? subagentRecord.updatedAt;
  const updatedAt = subagentRecord.updatedAt;
  const model =
    nativeWork?.model?.trim() ||
    subagentRecord.model?.trim() ||
    parentProjection.thread.modelSelection.model;
  const childModelSelection: ModelSelection = {
    ...parentProjection.thread.modelSelection,
    model,
  };
  const providerThreadId = subagentRecord.providerThreadId;
  const runStatus: OrchestrationV2Run["status"] =
    subagentRecord.status === "running" || subagentRecord.status === "pending"
      ? "running"
      : subagentRecord.status === "waiting"
        ? "waiting"
        : subagentRecord.status === "failed"
          ? "failed"
          : subagentRecord.status === "interrupted" || subagentRecord.status === "cancelled"
            ? "interrupted"
            : "completed";

  const childAppThread: OrchestrationV2AppThread = {
    createdBy: "agent",
    creationSource: "provider",
    id: childThreadId,
    projectId: parentProjection.thread.projectId,
    title: subagentRecord.title?.trim() || "Subagent",
    providerInstanceId: subagentRecord.providerInstanceId,
    modelSelection: childModelSelection,
    runtimeMode: parentProjection.thread.runtimeMode,
    interactionMode: parentProjection.thread.interactionMode,
    branch: parentProjection.thread.branch,
    worktreePath: parentProjection.thread.worktreePath,
    activeProviderThreadId: providerThreadId,
    lineage: {
      parentThreadId: parentProjection.thread.id,
      relationshipToParent: "subagent",
      rootThreadId: parentProjection.thread.lineage.rootThreadId,
    },
    forkedFrom: null,
    createdAt: startedAt,
    updatedAt,
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    unsettledAt: null,
    snoozedUntil: null,
    snoozedAt: null,
    pinnedAt: null,
    pinOrderKey: null,
    activeOrderKey: null,
    autoSettleDisabledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
  };

  const messages: OrchestrationV2ConversationMessage[] = [];
  const rawItems: OrchestrationV2TurnItem[] = [];
  const promptText = (nativeWork?.prompt?.trim() || subagentRecord.prompt || "").trim();
  if (promptText.length > 0) {
    messages.push({
      createdBy: "agent",
      creationSource: "provider",
      id: userMessageId,
      threadId: childThreadId,
      runId: childRunId,
      nodeId: NodeId.make(`node-user-native-${callId}`),
      role: "user",
      text: promptText,
      attachments: [],
      streaming: false,
      createdAt: startedAt,
      updatedAt: startedAt,
    });
    rawItems.push({
      createdBy: "agent",
      creationSource: "provider",
      id: TurnItemId.make(`item-user-native-${callId}`),
      threadId: childThreadId,
      runId: childRunId,
      nodeId: NodeId.make(`node-user-native-${callId}`),
      providerThreadId,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: rawItems.length,
      status: "completed",
      title: null,
      startedAt,
      completedAt: startedAt,
      updatedAt: startedAt,
      type: "user_message",
      messageId: userMessageId,
      inputIntent: "turn_start",
      text: promptText,
      attachments: [],
    });
  }

  // Promote Claude subagent child tool calls (`parentItemId === item-tool-${callId}`).
  for (const item of parentProjection.turnItems) {
    if (item.parentItemId !== parentItemId) continue;
    rawItems.push({
      ...item,
      threadId: childThreadId,
      runId: childRunId,
      parentItemId: null,
      ordinal: rawItems.length,
    });
  }

  let finalAssistantText: string | null = null;
  if (nativeWork) {
    const built = buildTurnItemsFromNativeChildWork({
      work: nativeWork,
      childThreadId,
      runId: childRunId,
      providerThreadId,
      startedAt,
      updatedAt,
    });
    for (const item of built.items) {
      rawItems.push({ ...item, ordinal: rawItems.length });
    }
    finalAssistantText = built.finalAssistantText;
  }

  const answerText = (finalAssistantText ?? subagentRecord.result ?? "").trim();
  if (answerText.length > 0) {
    const assistantMessageId = MessageId.make(`assistant-native-${callId}`);
    const answerTime = subagentRecord.completedAt ?? updatedAt;
    messages.push({
      createdBy: "agent",
      creationSource: "provider",
      id: assistantMessageId,
      threadId: childThreadId,
      runId: childRunId,
      nodeId: NodeId.make(`node-assistant-native-${callId}`),
      role: "assistant",
      text: answerText,
      attachments: [],
      streaming: false,
      createdAt: answerTime,
      updatedAt: answerTime,
    });
    rawItems.push({
      id: TurnItemId.make(`item-assistant-native-${callId}`),
      threadId: childThreadId,
      runId: childRunId,
      nodeId: NodeId.make(`node-assistant-native-${callId}`),
      providerThreadId,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: rawItems.length,
      status: "completed",
      title: null,
      startedAt: answerTime,
      completedAt: answerTime,
      updatedAt: answerTime,
      type: "assistant_message",
      messageId: assistantMessageId,
      text: answerText,
      attachments: [],
      streaming: false,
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
      sourceThreadId: childThreadId,
      sourceItemId: item.id,
      item,
    }),
  );

  const childRun: OrchestrationV2Run = {
    id: childRunId,
    threadId: childThreadId,
    ordinal: 1,
    providerInstanceId: subagentRecord.providerInstanceId,
    modelSelection: childModelSelection,
    providerThreadId,
    userMessageId,
    rootNodeId: subagentRecord.id,
    activeAttemptId: null,
    status: runStatus,
    requestedAt: startedAt,
    startedAt,
    completedAt: subagentRecord.completedAt,
    checkpointId: null,
    contextHandoffId: null,
  };

  return {
    thread: childAppThread,
    runs: [childRun],
    attempts: [],
    nodes: [],
    subagents: [],
    providerSessions: [],
    providerThreads: [],
    providerTurns: [],
    runtimeRequests: [],
    messages,
    plans: [],
    turnItems: normalizedItems,
    checkpointScopes: [],
    checkpoints: [],
    contextHandoffs: [],
    contextTransfers: [],
    visibleTurnItems,
    updatedAt,
  };
}

/**
 * What the client may assume of a daemon-run agent session. Chosen to keep the behavior the UI had
 * when the adapter projected no session: steering interrupts and re-prompts (`turn.steer`), forking
 * replays the transcript (`thread.fork`), and switching agents hands the history over.
 */
export const KINGSCODE_SESSION_CAPABILITIES: OrchestrationV2ProviderSession["capabilities"] = {
  sessions: {
    supportsMultipleProviderThreadsPerSession: false,
    supportsModelSwitchInSession: true,
    supportsProviderSwitchingViaHandoff: true,
    supportsRuntimeModeSwitchInSession: true,
    pendingRequestsSurviveRestart: false,
  },
  threads: {
    canCreateEmptyThread: true,
    canReadThreadSnapshot: true,
    canRollbackThread: true,
    canForkThread: true,
    canForkFromTurn: true,
    canForkFromSubagentThread: false,
    exposesNativeThreadId: true,
  },
  turns: {
    exposesNativeTurnId: false,
    emitsTurnStarted: true,
    emitsTurnCompleted: true,
    supportsInterrupt: true,
    supportsActiveSteering: false,
    supportsSteeringByInterruptRestart: true,
    supportsQueuedMessages: true,
    terminalStatusQuality: "strong",
  },
  streaming: {
    streamsAssistantText: true,
    streamsReasoning: true,
    streamsToolOutput: true,
    streamsPlanText: true,
    emitsMessageCompleted: true,
  },
  tools: {
    exposesToolItemIds: true,
    emitsToolStarted: true,
    emitsToolCompleted: true,
    emitsToolOutput: true,
    supportsMcpTools: true,
    supportsDynamicToolCallbacks: false,
  },
  approvals: {
    supportsCommandApproval: true,
    supportsFileReadApproval: true,
    supportsFileChangeApproval: true,
    supportsApplyPatchApproval: true,
    approvalsHaveNativeRequestIds: true,
    approvalCallbacksAreLiveOnly: true,
    approvalsCanOriginateFromSubagents: true,
  },
  planning: {
    emitsPlanUpdated: true,
    emitsTodoList: true,
    emitsProposedPlan: true,
    supportsStructuredQuestions: true,
    planDeltasHaveItemIds: false,
  },
  subagents: {
    supportsSubagents: true,
    exposesSubagentThreadIds: true,
    emitsSubagentLifecycle: true,
    canWaitForSubagents: true,
    canCloseSubagents: true,
    canForkSubagentThread: false,
  },
  context: {
    acceptsSystemContext: false,
    acceptsDeveloperContext: false,
    acceptsSyntheticUserContext: true,
    canGenerateSummaries: false,
    canConsumeHandoffSummaries: true,
    supportsDeltaHandoff: false,
    supportsFullThreadHandoff: true,
    maxRecommendedHandoffChars: null,
  },
  checkpointing: {
    appCanCheckpointFilesystem: true,
    supportsNestedCheckpointScopes: false,
    providerCanRollbackConversation: false,
    providerRollbackReturnsSnapshot: false,
    providerCanReadConversationSnapshot: false,
  },
  identity: {
    nativeThreadIds: "strong",
    nativeTurnIds: "none",
    nativeItemIds: "weak",
    nativeRequestIds: "strong",
  },
  runtimePolicy: { enforcement: "native" },
};

/**
 * The thread's agent session, once the daemon has one (`providerSessionId`). Restart agent session
 * and Thread details detach it with `provider-session.detach` (`turn.force_stop`); the next message
 * resumes the same conversation in a fresh process. `lastError` stays null: failures already show
 * as run failures, and a session error would be presented twice.
 */
export function kingsCodeProviderSessions(
  thread: Pick<DaemonThread, "providerAgentId" | "providerSessionId" | "status">,
  instanceId: ProviderInstanceId,
  cwd: string,
  model: string | null,
  createdAt: DateTime.Utc,
  updatedAt: DateTime.Utc,
  isConnecting = false,
): Array<OrchestrationV2ProviderSession> {
  const sessionId = thread.providerSessionId?.trim();
  if (!sessionId) return [];
  return [
    {
      id: ProviderSessionId.make(sessionId),
      driver: driverForAgentId(thread.providerAgentId),
      providerInstanceId: instanceId,
      status:
        thread.status === "running"
          ? "running"
          : thread.status === "waiting_approval"
            ? "waiting"
            : "ready",
      cwd,
      model,
      capabilities: KINGSCODE_SESSION_CAPABILITIES,
      extensionStatuses: [],
      ...(isConnecting ? { startupPhase: "connecting" } : {}),
      createdAt,
      updatedAt,
      lastError: null,
    },
  ];
}

/**
 * Merges a newly received `AgentProbe` onto the previous cached probe so transient offline or
 * timeout probe failures preserve already-known models, config options, and sign-in state
 * unless the provider explicitly reports `"unauthenticated"`.
 */
export function mergeAgentProbe(
  previous: AgentProbe | undefined,
  incoming: AgentProbe,
): AgentProbe {
  if (!previous || !incoming.error?.trim() || incoming.authState === "unauthenticated") {
    return incoming;
  }
  const hasIncomingConfig = incoming.configOptions.length > 0;
  const mergedModelConfigOptions = hasIncomingConfig
    ? incoming.modelConfigOptions
    : previous.modelConfigOptions;
  return {
    ...incoming,
    agentName: incoming.agentName ?? previous.agentName,
    agentVersion: incoming.agentVersion ?? previous.agentVersion,
    configOptions: hasIncomingConfig ? incoming.configOptions : previous.configOptions,
    ...(mergedModelConfigOptions !== undefined
      ? { modelConfigOptions: mergedModelConfigOptions }
      : {}),
    slashCommands:
      incoming.slashCommands.length > 0 ? incoming.slashCommands : previous.slashCommands,
    authState: incoming.authState === "unknown" ? previous.authState : incoming.authState,
    account: incoming.account ?? previous.account,
    authMethods: incoming.authMethods.length > 0 ? incoming.authMethods : previous.authMethods,
    canLogout: incoming.canLogout || previous.canLogout,
    usageLimits: incoming.usageLimits ?? previous.usageLimits,
  };
}

/** The provider health check interval in milliseconds; 0 turns the checks off. */
export function providerHealthIntervalMs(
  settings: Pick<ServerSettings, "backgroundActivity">,
): number {
  return Duration.toMillis(
    resolveBackgroundActivitySettings(settings.backgroundActivity).providerHealthRefreshInterval,
  );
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

  const verifySignIn = Effect.fn("KingsCode.verifySignIn")(function* (instanceId: InstanceId) {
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
/** Auto-settle thresholds are whole days, so an hourly sweep is plenty. */
const AUTO_SETTLE_SWEEP_INTERVAL = "1 hour";
const AUTO_SETTLE_FIRST_SWEEP_DELAY = "30 seconds";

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
  readonly onInstallChanged: (agentId: string, removed: boolean) => Effect.Effect<void, Error>;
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

    /**
     * Installs the latest release over KingsCode's managed install and waits for it to finish,
     * so the caller's progress state lasts as long as the download.
     */
    update: ({ instanceId }: ProviderSetupInput) =>
      Effect.gen(function* () {
        const agentId = agentIdForInstanceId(instanceId);
        // Claims the poll so an opened Setup section does not start a second one.
        pollingInstances.add(instanceId);
        let { install } = yield* runDaemonRpc<AgentInstallResult>("agent.install.start", {
          agentId,
        });
        recordInstall(instanceId, install);
        while (isInstallPhaseRunning(install.phase)) {
          yield* Effect.sleep(INSTALL_POLL_INTERVAL);
          ({ install } = yield* runDaemonRpc<AgentInstallResult>("agent.install.status", {
            agentId,
          }));
          recordInstall(instanceId, install);
        }
        if (install.phase !== "succeeded") {
          return yield* Effect.fail(
            new Error(trimInstallString(install.message) ?? "The update did not finish."),
          );
        }
        yield* onInstallChanged(agentId, false);
        notifyListeners(instanceId, install);
        return install;
      }).pipe(
        Effect.ensuring(
          Effect.sync(() => {
            pollingInstances.delete(instanceId);
          }),
        ),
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

const isAuthAccessStreamEvent = Schema.is(AuthAccessStreamEvent);
const decodeAuthAccessStreamEventOption = Schema.decodeUnknownOption(
  Schema.toCodecJson(AuthAccessStreamEvent),
);

function decodeAuthAccessStreamEvent(raw: unknown): AuthAccessStreamEvent | null {
  const decoded = decodeAuthAccessStreamEventOption(raw);
  if (Option.isSome(decoded)) {
    return decoded.value;
  }
  return isAuthAccessStreamEvent(raw) ? raw : null;
}

function mapAuthAccessSubscribeError(error: unknown): AuthAccessStreamError {
  if (error instanceof DaemonRpcError && error.code === "forbidden") {
    return new AuthAccessStreamError({
      message: error.message || "Permission denied for auth access stream.",
    });
  }
  return new AuthAccessStreamError({
    message: error instanceof Error ? error.message : String(error),
  });
}

// The peer envelopes are daemon-specific. The embedded thread types already have generated types.
type PeerThreadHistoryReply = ThreadHistoryPageResult & {
  thread: DaemonThread;
  turns: DaemonTurn[];
  snapshotSequence: number;
};
type PeerThreadItemReply = {
  snapshot: ThreadSubscribeResult;
  toolOutput: ThreadToolOutputResult | null;
};
type PeerThreadTopicEvent =
  | { kind: "durable"; record: ThreadEventRecord }
  | { kind: "delta"; delta: EphemeralDelta }
  | { kind: "snapshot"; snapshot: ThreadSubscribeResult }
  | { kind: "error"; error: unknown };

const decodePeerLinks = Schema.decodeUnknownSync(
  Schema.toCodecJson(Schema.Struct({ links: Schema.Array(PeerLinkSummary) })),
);
const decodePeerLink = Schema.decodeUnknownSync(Schema.toCodecJson(PeerLink));
const decodePeerPairing = Schema.decodeUnknownSync(Schema.toCodecJson(PeerLinkClientPairingResult));
const decodePeerLinkError = Schema.decodeUnknownOption(PeerLinkError);
const decodePeerThreadError = Schema.decodeUnknownOption(PeerLinkThreadReadError);
const decodePeerRequestError = Schema.decodeUnknownOption(PeerLinkRequestError);

const peerThreadUnavailable = () =>
  new PeerLinkThreadReadError({
    reason: "unreachable",
    label: null,
    message: "Could not reach the linked thread.",
  });

function mapPeerRpcError(method: string, error: unknown): Error {
  if (error instanceof DaemonRpcError) {
    if (error.code === "forbidden") {
      const reportedScope = /^This client lacks the (\S+) permission$/.exec(error.message)?.[1];
      const requiredScope = Schema.is(AuthEnvironmentScope)(reportedScope)
        ? reportedScope
        : method === WS_METHODS.peerLinksList
          ? AuthAccessReadScope
          : method === WS_METHODS.peerLinksNames ||
              method.startsWith("peerLinks.thread") ||
              method === WS_METHODS.peerLinksSubscribeThread
            ? AuthOrchestrationReadScope
            : AuthAccessWriteScope;
      return new EnvironmentAuthorizationError({
        ...authScopeRequiredResponse(requiredScope),
        message: "This session lacks the permissions for this peer link operation.",
      });
    }
    const [family, reason] = error.code.split(":");
    try {
      const fields = asConfigRecord(JSON.parse(error.message));
      if (family === "peer_link") {
        const decoded = decodePeerLinkError({
          _tag: "PeerLinkError",
          reason,
          message: fields.message,
          answeredAs: fields.answeredAs,
        });
        if (Option.isSome(decoded)) return decoded.value;
      }
      if (family === "peer_thread") {
        const decoded = decodePeerThreadError({
          _tag: "PeerLinkThreadReadError",
          reason,
          message: fields.message,
          label: fields.label,
        });
        if (Option.isSome(decoded)) return decoded.value;
      }
      if (family === "peer_request") {
        const decoded = decodePeerRequestError({ _tag: "PeerLinkRequestError", reason });
        if (Option.isSome(decoded)) return decoded.value;
      }
    } catch {
      // A malformed daemon reply may contain sensitive input. Only surface decoded errors.
    }
  }
  if (method === WS_METHODS.peerLinksSubscribeThread || method.startsWith("peerLinks.thread")) {
    return peerThreadUnavailable();
  }
  if (method === WS_METHODS.peerLinksAnswerRequest) {
    return new PeerLinkRequestError({ reason: "record_failed" });
  }
  return new PeerLinkError({
    reason: "unreachable",
    message: "Could not complete the peer link operation.",
  });
}

function normalizeComparableUrl(rawUrl: string, defaultPath = ""): string | null {
  try {
    const parsed = new URL(rawUrl);
    const trimmedPath = parsed.pathname.replace(/\/+$/, "");
    const pathname = trimmedPath.length === 0 ? defaultPath : trimmedPath;
    return `${parsed.protocol}//${parsed.host}${pathname}`;
  } catch {
    return null;
  }
}

function matchesLocalDaemonBootstrap(
  connection: PreparedConnection,
  bootstrap: { readonly httpUrl: string; readonly wsUrl: string } | null,
): boolean {
  if (bootstrap === null) return false;
  const connHttp = normalizeComparableUrl(connection.httpBaseUrl);
  const bootHttp = normalizeComparableUrl(bootstrap.httpUrl);
  const connWs = normalizeComparableUrl(connection.socketUrl, "/ws");
  const bootWs = normalizeComparableUrl(bootstrap.wsUrl, "/ws");
  return connHttp !== null && connHttp === bootHttp && connWs !== null && connWs === bootWs;
}

/**
 * Creates an Effect `Layer` providing `RpcSessionFactory` backed by the
 * `KingsCodeDaemonClient` WebSocket transport.
 */
export function createKingsCodeRpcSessionLayer(
  platform: KingsCodePlatformHooks,
  clientOverride?: KingsCodeDaemonClient,
): Layer.Layer<RpcSessionFactory> {
  return Layer.succeed(
    RpcSessionFactory,
    RpcSessionFactory.of({
      connect: Effect.fn("kingsCodeAdapter.connect")(function* (connection: PreparedConnection) {
        const localBootstrap = getKingsCodeDaemonBootstrap();
        const browserDaemon = getKingsCodeBrowserDaemonMode();
        const matchesLocalBootstrap = matchesLocalDaemonBootstrap(connection, localBootstrap);
        const matchesBrowserDaemon =
          !matchesLocalBootstrap &&
          connection.target._tag === "PrimaryConnectionTarget" &&
          matchesLocalDaemonBootstrap(connection, browserDaemon);
        // Browser mode connects to a daemon served over HTTP(S), never a Tauri local desktop.
        const isLocalConnection =
          !matchesBrowserDaemon &&
          (clientOverride !== undefined
            ? localBootstrap !== null
              ? matchesLocalBootstrap
              : connection.target._tag === "PrimaryConnectionTarget"
            : matchesLocalBootstrap);

        let daemonClient: KingsCodeDaemonClient;
        let ownsDaemonClient = false;
        if (clientOverride !== undefined) {
          daemonClient = clientOverride;
        } else if (matchesLocalBootstrap || matchesBrowserDaemon) {
          daemonClient = platform.getDaemonClient();
        } else {
          const auth = connection.httpAuthorization;
          if (auth?._tag === "Dpop") {
            return yield* new ConnectionBlockedError({
              reason: "authentication",
              detail: "DPoP authentication is not yet supported for KingsCode daemon connections.",
              hop: "server",
              via: "direct",
            });
          }
          if (auth === null || auth.token.trim().length === 0) {
            return yield* new ConnectionBlockedError({
              reason: "authentication",
              detail: "Bearer authentication is required to connect to a remote KingsCode daemon.",
              hop: "server",
              via: "direct",
            });
          }
          const remoteBootstrap = {
            httpUrl: connection.httpBaseUrl,
            wsUrl: connection.socketUrl,
            token: auth.token,
          };
          daemonClient = platform.getDaemonClient(() => remoteBootstrap);
          ownsDaemonClient = true;
        }

        const runDaemonRpc = <T>(method: string, params: unknown = {}): Effect.Effect<T, Error> =>
          Effect.tryPromise({
            try: () => daemonClient.request<T>(method, params),
            catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
          });
        const sessionContext = yield* Effect.context();
        const runSessionFork = Effect.runForkWith(sessionContext);
        const runSessionPromise = Effect.runPromiseWith(sessionContext);

        const closedDeferred = yield* Deferred.make<never, ConnectionAttemptError>();
        let sessionActive = true;
        let unlistenConnectionState: () => void = () => undefined;
        let unlistenAuthError: () => void = () => undefined;
        // Registered before connect, bootstrap, and subscription finalizers so LIFO teardown
        // disposes owned per-connection clients (or resets the local singleton) even if connect fails.
        yield* Effect.addFinalizer(() =>
          Effect.sync(() => {
            sessionActive = false;
            unlistenAuthError();
            unlistenConnectionState();
            if (ownsDaemonClient) {
              daemonClient.dispose();
            } else if (typeof daemonClient.resetConnection === "function") {
              daemonClient.resetConnection("KingsCode session closed");
            }
          }),
        );

        yield* Effect.tryPromise({
          try: () => daemonClient.ensureConnected(),
          catch: (cause) => {
            if (cause instanceof DaemonAuthError) {
              if (matchesBrowserDaemon) {
                platform.onBrowserSessionLost?.();
              }
              return new ConnectionBlockedError({
                reason: "authentication",
                detail: cause.message,
                hop: "server",
                via: "direct",
              });
            }
            return new ConnectionTransientError({
              reason: "transport",
              detail:
                cause instanceof Error
                  ? cause.message
                  : `Could not connect to KingsCode daemon for ${connection.label}.`,
              hop: "server",
              via: "direct",
            });
          },
        });

        const unregisterDaemonClient = registerKingsCodeDaemonClient(
          connection.environmentId,
          daemonClient,
        );
        yield* Effect.addFinalizer(() => Effect.sync(unregisterDaemonClient));

        // Listen for mid-session revocation (`auth_err`) before socket disconnect so the
        // supervisor enters the blocked auth-error state instead of retrying forever.
        unlistenAuthError =
          typeof daemonClient.onAuthError === "function"
            ? daemonClient.onAuthError((authError) => {
                if (matchesBrowserDaemon) {
                  platform.onBrowserSessionLost?.();
                }
                if (sessionActive) {
                  Deferred.doneUnsafe(
                    closedDeferred,
                    Exit.fail(
                      new ConnectionBlockedError({
                        reason: "authentication",
                        detail: authError.message,
                        hop: "server",
                        via: "direct",
                      }),
                    ),
                  );
                }
              })
            : () => undefined;

        unlistenConnectionState =
          typeof daemonClient.onConnectionStateChange === "function"
            ? daemonClient.onConnectionStateChange((nextState) => {
                if (sessionActive && nextState === "disconnected") {
                  Deferred.doneUnsafe(
                    closedDeferred,
                    Exit.fail(
                      new ConnectionTransientError({
                        reason: "transport",
                        detail: "KingsCode daemon socket disconnected.",
                        hop: "server",
                        via: "direct",
                      }),
                    ),
                  );
                }
              })
            : () => undefined;

        let cachedInfo: SystemInfo;
        let cachedEnvHealth: EnvHealth;
        let cachedAppSettings: AppSettings;
        let cachedServerSettings: ServerSettings;
        let cachedKeybindingRules: KeybindingRule[] = [];
        let cachedKeybindings: ResolvedKeybindingsConfig = [];
        let cachedKeybindingIssues: ServerConfigIssue[] = [];
        let cachedAvailableEditors: ReadonlyArray<EditorId> = [];
        const probesByAgentId = new Map<string, AgentProbe>();
        const installsByAgentId = new Map<string, AgentInstall>();
        // Newest registry release per agent with a managed install, for the update advisory.
        const latestVersionsByAgentId = new Map<string, string>();
        const cachedProjectsById = new Map<string, DaemonProject>();
        const repositoryIdentityByProjectId = new Map<string, RepositoryIdentity | null>();
        const shellProject = (project: DaemonProject) =>
          mapProjectToShell(project, repositoryIdentityByProjectId.get(project.id));
        const cachedThreadsById = new Map<
          string,
          {
            projectId: string;
            title: string;
            hasTurn: boolean;
            userRenamed: boolean;
          }
        >();
        const cachedDaemonThreadsById = new Map<string, DaemonThread>();
        const childrenByParentId = new Map<string, Map<string, DaemonThread>>();
        const sortedChildrenByParentId = new Map<string, ReadonlyArray<DaemonThread>>();
        // Parent thread streams watching updates to their persisted `app_owned` subagent children.
        const childSubagentWatchers = new Map<string, Set<() => void>>();
        // Synthetic `provider_native` child streams watching snapshots from their parent thread.
        const nativeChildWatchers = new Map<string, Set<() => void>>();

        const indexDaemonThreadChild = (
          previous: DaemonThread | undefined,
          next: DaemonThread | undefined,
        ) => {
          if (previous === next) return;
          const prevParentId = previous?.subagent?.parentThreadId;
          const nextParentId = next?.subagent?.parentThreadId;
          if (prevParentId && (prevParentId !== nextParentId || next === undefined)) {
            const bucket = childrenByParentId.get(prevParentId);
            if (bucket && previous) {
              bucket.delete(previous.id);
              if (bucket.size === 0) {
                childrenByParentId.delete(prevParentId);
              }
              sortedChildrenByParentId.delete(prevParentId);
            }
          }
          if (nextParentId && next) {
            let bucket = childrenByParentId.get(nextParentId);
            if (!bucket) {
              bucket = new Map();
              childrenByParentId.set(nextParentId, bucket);
            }
            bucket.set(next.id, next);
            sortedChildrenByParentId.delete(nextParentId);
          }
        };

        const subagentChildrenFor = (parentThreadId: string): ReadonlyArray<DaemonThread> => {
          const cached = sortedChildrenByParentId.get(parentThreadId);
          if (cached) return cached;
          const bucket = childrenByParentId.get(parentThreadId);
          if (!bucket || bucket.size === 0) return EMPTY_DAEMON_THREADS;
          const children = Array.from(bucket.values()).sort(
            (a, b) => a.createdAtMs - b.createdAtMs,
          );
          sortedChildrenByParentId.set(parentThreadId, children);
          return children;
        };

        const notifyParentOfChildSubagent = (parentThreadId: string | undefined | null) => {
          if (!parentThreadId) return;
          const watchers = childSubagentWatchers.get(parentThreadId);
          if (!watchers) return;
          for (const refresh of watchers) {
            refresh();
          }
        };

        const notifyNativeChildrenOfParent = (parentThreadId: string) => {
          const watchers = nativeChildWatchers.get(parentThreadId);
          if (!watchers) return;
          for (const refresh of watchers) {
            refresh();
          }
        };

        const recordCachedThread = (
          thread: Pick<DaemonThread, "id" | "projectId" | "title" | "latestTurnId"> &
            Partial<DaemonThread>,
          options?: { readonly hasTurn?: boolean; readonly userRenamed?: boolean },
        ) => {
          const existing = cachedThreadsById.get(thread.id);
          cachedThreadsById.set(thread.id, {
            projectId: thread.projectId,
            title: thread.title,
            hasTurn:
              (options?.hasTurn ?? false) ||
              (existing?.hasTurn ?? false) ||
              thread.latestTurnId !== null,
            userRenamed: options?.userRenamed ?? existing?.userRenamed ?? false,
          });
          if ("createdAtMs" in thread && typeof thread.createdAtMs === "number") {
            const fullThread = thread as DaemonThread;
            const previousThread = cachedDaemonThreadsById.get(thread.id);
            cachedDaemonThreadsById.set(thread.id, fullThread);
            indexDaemonThreadChild(previousThread, fullThread);
            notifyParentOfChildSubagent(thread.subagent?.parentThreadId);
            notifyPromptSuggestionListeners(fullThread);
          }
        };

        const MAX_PROMPT_SUGGESTION_CACHE = 64;
        const promptSuggestionCache = new Map<
          string,
          { readonly runId: RunId; readonly text: string } | null
        >();
        const promptSuggestionInFlight = new Set<string>();
        const promptSuggestionListeners = new Map<
          string,
          Set<(suggestion: { readonly runId: RunId; readonly text: string } | null) => void>
        >();

        const emitPromptSuggestion = (
          threadId: string,
          suggestion: { readonly runId: RunId; readonly text: string } | null,
        ) => {
          const listeners = promptSuggestionListeners.get(threadId);
          if (!listeners) return;
          for (const listener of listeners) {
            listener(suggestion);
          }
        };

        const evaluatePromptSuggestionForThread = (thread: DaemonThread) => {
          const listeners = promptSuggestionListeners.get(thread.id);
          if (!listeners || listeners.size === 0) return;

          if (
            cachedServerSettings.promptSuggestionsEnabled !== true ||
            thread.latestTurnId === null ||
            thread.latestTurnStatus !== "completed" ||
            thread.status === "running" ||
            thread.status === "waiting_approval" ||
            thread.sideChat ||
            thread.botId !== null
          ) {
            emitPromptSuggestion(thread.id, null);
            return;
          }

          const turnId = thread.latestTurnId;
          const runId = RunId.make(turnId);
          const cacheKey = `${thread.id}:${turnId}`;
          if (promptSuggestionCache.has(cacheKey)) {
            emitPromptSuggestion(thread.id, promptSuggestionCache.get(cacheKey) ?? null);
            return;
          }
          if (promptSuggestionInFlight.has(cacheKey)) {
            return;
          }

          const generator =
            resolveThreadTitleGenerator(thread.projectId) ??
            (thread.providerAgentId.trim().length > 0
              ? {
                  agentId: thread.providerAgentId,
                  model: thread.model ?? null,
                  configValues: [] as ReadonlyArray<AgentConfigValue>,
                }
              : null);
          if (!generator) {
            emitPromptSuggestion(thread.id, null);
            return;
          }

          promptSuggestionInFlight.add(cacheKey);
          void daemonClient
            .request<ThreadSuggestPromptResult>("thread.suggest_prompt", {
              threadId: thread.id,
              textGenerationAgentId: generator.agentId,
              ...(generator.model !== null ? { textGenerationModel: generator.model } : {}),
              ...(generator.configValues.length > 0
                ? { textGenerationConfigValues: [...generator.configValues] }
                : {}),
            })
            .then((result) => {
              const text = result.suggestion?.trim() ?? "";
              const value = text.length > 0 ? { runId, text } : null;
              if (promptSuggestionCache.size >= MAX_PROMPT_SUGGESTION_CACHE) {
                const oldestKey = promptSuggestionCache.keys().next().value;
                if (oldestKey !== undefined) promptSuggestionCache.delete(oldestKey);
              }
              promptSuggestionCache.set(cacheKey, value);
              const latest = cachedDaemonThreadsById.get(thread.id);
              if (!latest || latest.latestTurnId === turnId) {
                emitPromptSuggestion(thread.id, value);
              }
            })
            .catch(() => {
              // Best-effort: omit suggestion silently on provider/timeout errors.
            })
            .finally(() => {
              promptSuggestionInFlight.delete(cacheKey);
            });
        };

        const notifyPromptSuggestionListeners = (thread: DaemonThread) => {
          evaluatePromptSuggestionForThread(thread);
        };

        const createPromptSuggestionStream = (
          threadId: string,
        ): Stream.Stream<{ readonly runId: RunId; readonly text: string } | null, Error> =>
          Stream.callback<{ readonly runId: RunId; readonly text: string } | null, Error>((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                let closed = false;
                const listener = (
                  suggestion: { readonly runId: RunId; readonly text: string } | null,
                ) => {
                  if (!closed) {
                    Queue.offerUnsafe(queue, suggestion);
                  }
                };
                let set = promptSuggestionListeners.get(threadId);
                if (!set) {
                  set = new Set();
                  promptSuggestionListeners.set(threadId, set);
                }
                set.add(listener);
                Queue.offerUnsafe(queue, null);

                const cached = cachedDaemonThreadsById.get(threadId);
                if (cached) {
                  evaluatePromptSuggestionForThread(cached);
                } else {
                  void daemonClient
                    .request<ThreadGetResult>("thread.get", { threadId })
                    .then((res) => {
                      if (closed) return;
                      recordCachedThread(res.thread);
                    })
                    .catch(() => {
                      // Thread may be a local draft not yet persisted on the daemon.
                    });
                }

                return () => {
                  closed = true;
                  const current = promptSuggestionListeners.get(threadId);
                  if (current) {
                    current.delete(listener);
                    if (current.size === 0) promptSuggestionListeners.delete(threadId);
                  }
                };
              }),
              (cleanup) => Effect.sync(cleanup),
            ),
          );

        const shellThreadListeners = new Set<(thread: DaemonThread) => void>();
        /**
         * Puts a thread this client just created or renamed into the shell without waiting for the
         * daemon's `threads` broadcast. A new thread's page subscribes to its detail only once the
         * shell lists it, so a missed broadcast would otherwise hide the whole run.
         */
        const emitShellThreadUpdated = (thread: DaemonThread) => {
          recordCachedThread(thread);
          for (const listener of shellThreadListeners) {
            listener(thread);
          }
        };

        const isAutoGeneratedThreadTitle = (
          currentTitle: string,
          firstMessage: {
            readonly text: string;
            readonly attachments?: ReadonlyArray<Pick<ChatAttachment, "type" | "name">>;
            readonly titleSeed?: string;
          },
        ): boolean => {
          const trimmed = currentTitle.trim();
          if (trimmed === "" || trimmed === "New thread" || trimmed === "New Thread") {
            return true;
          }
          const derived = deriveThreadTitleSeed({
            text: firstMessage.text,
            attachments: firstMessage.attachments ?? [],
          });
          if (trimmed === derived) {
            return true;
          }
          if (firstMessage.titleSeed !== undefined && trimmed === firstMessage.titleSeed.trim()) {
            return true;
          }
          return false;
        };

        const resolveThreadTitleGenerator = (projectId: string | null) => {
          const projectSettings = resolveProjectSettings(
            cachedServerSettings,
            projectId === null ? null : ProjectId.make(projectId),
          ).settings;
          const agent = resolveTextGenerationAgent(
            projectSettings.textGenerationModelSelection,
            latestServerConfig.providers,
          );
          if (!agent) return null;
          const instructions = projectSettings.threadTitleInstructions.trim();
          return {
            ...agent,
            ...(instructions ? { instructions } : {}),
          };
        };

        const requestThreadTitleGeneration = (
          threadId: string,
          projectId: string | null,
          onlyIfTitleIs?: string,
        ): Promise<unknown> => {
          const generator = resolveThreadTitleGenerator(projectId);
          if (!generator) {
            return Promise.reject(
              new Error(
                "No provider is available to generate a thread title. Configure a provider in Settings.",
              ),
            );
          }
          return daemonClient
            .request<ThreadGenerateTitleResult>("thread.generate_title", {
              threadId,
              textGenerationAgentId: generator.agentId,
              ...(generator.model !== null ? { textGenerationModel: generator.model } : {}),
              ...(generator.configValues.length > 0
                ? { textGenerationConfigValues: [...generator.configValues] }
                : {}),
              ...(generator.instructions !== undefined
                ? { instructions: generator.instructions }
                : {}),
              ...(onlyIfTitleIs !== undefined ? { onlyIfTitleIs } : {}),
            })
            .then((result) => {
              // Listing the new title is a courtesy; a reply without the thread is still a rename.
              if (result?.thread) emitShellThreadUpdated(result.thread);
              return result;
            });
        };

        const triggerBackgroundThreadTitleGeneration = (
          threadId: string,
          projectId: string | null,
        ) => {
          if (!resolveThreadTitleGenerator(projectId)) return;
          // The daemon renames only if the title is unchanged when generation finishes.
          const currentTitle = cachedThreadsById.get(threadId)?.title;
          void requestThreadTitleGeneration(threadId, projectId, currentTitle).catch((err) => {
            runSessionFork(Effect.logWarning("Background thread title generation failed:", err));
          });
        };

        /**
         * Names a worktree thread's temporary branch from its first message (Settings → Worktrees →
         * Branch naming). The daemon leaves local threads and renamed or pushed branches alone.
         */
        const triggerBackgroundBranchNaming = (threadId: string, projectId: string | null) => {
          const generator = resolveThreadTitleGenerator(projectId);
          if (!generator) return;
          const projectSettings = resolveProjectSettings(
            cachedServerSettings,
            projectId === null ? null : ProjectId.make(projectId),
          ).settings;
          const params: ThreadGenerateBranchNameParams = {
            threadId,
            textGenerationAgentId: generator.agentId,
            ...(generator.model !== null ? { textGenerationModel: generator.model } : {}),
            ...(generator.configValues.length > 0
              ? { textGenerationConfigValues: [...generator.configValues] }
              : {}),
            mode: projectSettings.branchNamingMode,
            prefix: projectSettings.branchNamePrefix,
            ...(projectSettings.branchNameInstructions.trim()
              ? { instructions: projectSettings.branchNameInstructions.trim() }
              : {}),
          };
          void daemonClient.request("thread.generate_branch_name", params).catch((err) => {
            runSessionFork(Effect.logWarning("Background branch naming failed:", err));
          });
        };

        const listLocalEditors = Effect.promise(
          () =>
            (isLocalConnection ? platform.listLocalEditors?.() : undefined) ?? Promise.resolve([]),
        );
        const [info, envHealth, settingsRes, uiSettingsRes, keybindingsRes, detectedEditors] =
          yield* Effect.all([
            runDaemonRpc<SystemInfo>("system.info"),
            runDaemonRpc<EnvHealth>("system.env_health", { refresh: false }),
            runDaemonRpc<SystemSettingsGetResult>("system.settings_get"),
            runDaemonRpc<SystemUiSettingsGetResult>("system.ui_settings_get"),
            runDaemonRpc<SystemKeybindingsGetResult>("system.keybindings_get").pipe(
              Effect.orElseSucceed((): SystemKeybindingsGetResult => ({ rules: [] })),
            ),
            listLocalEditors,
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
        setCachedKingsCodeEnvHealth(connection.environmentId, envHealth);
        cachedAppSettings = settingsRes.settings;
        cachedServerSettings = yield* decodeStoredUiServerSettings(uiSettingsRes.settings);
        const compiledInitialKeybindings = compileKeybindingsWithIssues(keybindingsRes.rules);
        cachedKeybindingRules = compiledInitialKeybindings.rules;
        cachedKeybindings = compiledInitialKeybindings.keybindings;
        cachedKeybindingIssues = compiledInitialKeybindings.issues;
        cachedAvailableEditors = detectedEditors;
        const skillCatalog = {
          global: new Map<string, ReadonlyArray<AgentSkill>>(),
          workspaces: new Map<
            string,
            { checkedAt: number; byAgent: Map<string, ReadonlyArray<AgentSkill>> }
          >(),
        };
        /** Reads skills for the enabled agents, globally or for a project folder. */
        const refreshSkills = (cwd?: string) =>
          runDaemonRpc<AgentListSkillsResult>("agent.list_skills", {
            agentIds: selectConfiguredAgents(cachedAppSettings, cachedEnvHealth)
              .filter((agent) => agent.enabled)
              .map((agent) => agent.id),
            ...(cwd ? { cwd } : {}),
          }).pipe(
            Effect.map(({ agents }) => {
              const byAgent = new Map(agents.map((entry) => [entry.agentId, entry.skills]));
              const hasSkills = agents.some((entry) => entry.skills.length > 0);
              if (cwd) {
                const had = skillCatalog.workspaces.has(cwd);
                skillCatalog.workspaces.delete(cwd);
                if (!hasSkills) return had;
                skillCatalog.workspaces.set(cwd, { checkedAt: Date.now(), byAgent });
                // Keep the newest few folders.
                while (skillCatalog.workspaces.size > 16) {
                  const oldest = skillCatalog.workspaces.keys().next().value;
                  if (oldest === undefined) break;
                  skillCatalog.workspaces.delete(oldest);
                }
                return true;
              }
              const had = skillCatalog.global.size > 0;
              skillCatalog.global.clear();
              for (const [agentId, skills] of byAgent) skillCatalog.global.set(agentId, skills);
              return had || hasSkills;
            }),
            Effect.catch((error) =>
              Effect.logWarning(`Could not list agent skills: ${error.message}`).pipe(
                Effect.as(false),
              ),
            ),
          );
        /** Every known skill's file, by name, for the agent the message goes to. */
        const skillPathsFor = (agentId: string | null): ReadonlyMap<string, string> => {
          const paths = new Map<string, string>();
          const add = (byAgent: ReadonlyMap<string, ReadonlyArray<AgentSkill>>) => {
            const lists = agentId === null ? [...byAgent.values()] : [byAgent.get(agentId) ?? []];
            for (const skill of lists.flat()) {
              if (!paths.has(skill.name)) paths.set(skill.name, skill.path);
            }
          };
          for (const entry of skillCatalog.workspaces.values()) add(entry.byAgent);
          add(skillCatalog.global);
          return paths;
        };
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
            latestVersionsByAgentId,
            skillCatalog,
            cachedAvailableEditors,
            {
              environmentId: connection.environmentId,
              label: connection.descriptor?.label || connection.label,
              ...(connection.descriptor
                ? { capabilities: connection.descriptor.capabilities }
                : {}),
              ...(connection.descriptor?.platform.machine
                ? { machine: connection.descriptor.platform.machine }
                : {}),
            },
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
        const updateAvailableEditors = (nextEditors: ReadonlyArray<EditorId>) => {
          if (sameEditorList(cachedAvailableEditors, nextEditors)) return;
          cachedAvailableEditors = nextEditors;
          latestServerConfig = buildServerConfig();
          const event: ServerConfigStreamEvent = {
            version: 1,
            type: "snapshot",
            config: latestServerConfig,
          };
          for (const listener of serverConfigListeners) {
            listener(event);
          }
        };
        const refreshAvailableEditors = () => {
          if (!isLocalConnection) return;
          void platform
            .listLocalEditors?.()
            .then(updateAvailableEditors)
            .catch(() => {});
        };
        const refreshEnvHealth = runDaemonRpc<EnvHealth>("system.env_health", {
          refresh: true,
        }).pipe(
          Effect.andThen((refreshedHealth) =>
            listLocalEditors.pipe(
              Effect.map((nextEditors) => {
                cachedEnvHealth = refreshedHealth;
                setCachedKingsCodeEnvHealth(connection.environmentId, refreshedHealth);
                updateAvailableEditors(nextEditors);
              }),
            ),
          ),
        );

        const sessionScope = yield* Effect.scope;

        // "Open keybindings.json" edits the daemon's file in an editor; reading the keybindings
        // when the app returns to the foreground imports those edits.
        const refreshOnForeground = () => {
          refreshAvailableEditors();
          void daemonClient
            .request<SystemKeybindingsGetResult>("system.keybindings_get", {})
            .then((res) => {
              const compiled = compileKeybindingsWithIssues(res.rules);
              if (JSON.stringify(compiled.rules) === JSON.stringify(cachedKeybindingRules)) return;
              cachedKeybindingRules = compiled.rules;
              cachedKeybindings = compiled.keybindings;
              cachedKeybindingIssues = compiled.issues;
              emitKeybindingsUpdated();
            })
            .catch(() => {});
        };
        yield* Effect.acquireRelease(
          Effect.sync(() => platform.subscribeLifecycle("foreground", refreshOnForeground)),
          (unsubscribe) => Effect.sync(unsubscribe),
        );

        /** Saves a probe unless a newer one already arrived; returns whether it was saved. */
        const storeProbe = (probe: AgentProbe): boolean => {
          const stored = probesByAgentId.get(probe.agentId);
          if (stored && stored.probedAtMs > probe.probedAtMs) return false;
          probesByAgentId.set(probe.agentId, mergeAgentProbe(stored, probe));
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
        if (!platform.skipHostMaintenance) {
          const reprobeErroredAgentsOnOnline = () => {
            for (const agentId of enabledAgentIds()) {
              if (probesByAgentId.get(agentId)?.error?.trim()) {
                runSessionFork(probeAgentInBackground(agentId, true));
              }
            }
          };
          yield* Effect.acquireRelease(
            Effect.sync(() => platform.subscribeLifecycle("online", reprobeErroredAgentsOnOnline)),
            (unsubscribe) => Effect.sync(unsubscribe),
          );
        }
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

        // Each client needs provider data. Prefer the daemon's cached probes and let connecting
        // proceed in case a cache miss has to start an agent process.
        yield* Effect.forEach(enabledAgentIds(), (agentId) =>
          probeAgentInBackground(agentId, false),
        );
        yield* Effect.forkIn(
          refreshSkills().pipe(
            Effect.tap((changed) => (changed ? Effect.sync(publishServerConfig) : Effect.void)),
          ),
          sessionScope,
        );

        if (!platform.skipHostMaintenance) {
          // Provider health checks (Settings → Maintenance → Background activity): re-probe the
          // enabled agents every interval, unless the daemon reports a power policy pause.
          yield* Effect.forkIn(
            Effect.gen(function* () {
              while (true) {
                const intervalMs = providerHealthIntervalMs(cachedServerSettings);
                yield* Effect.sleep(Duration.millis(Math.max(intervalMs, 60_000)));
                if (intervalMs <= 0) continue;
                const status = yield* runDaemonRpc<SystemBackgroundStatus>(
                  "system.background_status",
                ).pipe(Effect.orElseSucceed(() => null));
                if (status?.paused) continue;
                const stored = yield* Effect.forEach(enabledAgentIds(), (agentId) =>
                  probeAgent(agentId, true),
                );
                if (stored.some(Boolean)) publishServerConfig();
              }
            }),
            sessionScope,
          );
        }

        /**
         * Reads each managed install and, for installed ones, the registry's newest release, so
         * Settings → Providers can offer an update. The daemon caches the registry for an hour.
         */
        const managedVersionsSnapshot = () =>
          JSON.stringify([[...installsByAgentId], [...latestVersionsByAgentId]]);
        const refreshManagedVersions = Effect.suspend(() => {
          // Checking asks the registry about every managed install, so it follows the setting.
          if (!cachedServerSettings.enableProviderUpdateChecks) return Effect.void;
          const before = managedVersionsSnapshot();
          return Effect.forEach(
            selectConfiguredAgents(cachedAppSettings, cachedEnvHealth).filter((agent) =>
              MANAGED_INSTALL_COMMANDS.has(agent.command.trim()),
            ),
            (agent) =>
              runDaemonRpc<AgentInstallResult>("agent.install.status", { agentId: agent.id }).pipe(
                Effect.flatMap(({ install }) => {
                  installsByAgentId.set(agent.id, install);
                  if (!trimInstallString(install.installedVersion)) return Effect.void;
                  return runDaemonRpc<AgentInstallLatest>("agent.install.latest", {
                    agentId: agent.id,
                  }).pipe(
                    Effect.map(({ latestVersion }) => {
                      const latest = trimInstallString(latestVersion);
                      if (latest) latestVersionsByAgentId.set(agent.id, latest);
                      else latestVersionsByAgentId.delete(agent.id);
                    }),
                  );
                }),
                Effect.catch((error) =>
                  Effect.logWarning(
                    `Could not check for a newer ${agent.displayName}: ${error.message}`,
                  ),
                ),
              ),
            { concurrency: "unbounded", discard: true },
          ).pipe(
            Effect.tap(() =>
              Effect.sync(() => {
                if (managedVersionsSnapshot() !== before) publishServerConfig();
              }),
            ),
          );
        });
        yield* Effect.forkIn(refreshManagedVersions, sessionScope);

        // Pull requests and issues through the GitHub CLI; linked open pull requests are
        // re-read on a timer so merged threads settle ("Auto-settle merged threads").
        const pullRequests = createKingsCodePullRequests({
          request: (method, params) => daemonClient.request(method, params),
          projects: () => cachedProjectsById.values(),
          repositoryIdentity: (projectId) => repositoryIdentityByProjectId.get(projectId),
          settleOnMerge: (projectId) =>
            resolveProjectSettings(cachedServerSettings, ProjectId.make(projectId)).settings
              .sidebarAutoSettleOnMerge !== false,
          settleThread: async (threadId) => {
            const organized = await daemonClient.request<ThreadOrganizeResult>("thread.organize", {
              threadId,
              action: { action: "settle" },
            });
            if (organized.thread.organization?.settledAtMs != null) {
              await runSettleActions(threadId);
            }
          },
        });
        setActiveKingsCodePullRequests(pullRequests, connection.environmentId);
        yield* Effect.addFinalizer(() =>
          Effect.sync(() =>
            setActiveKingsCodePullRequests(null, connection.environmentId, pullRequests),
          ),
        );
        const localPreview = platform.createLocalPreview?.({
          connection,
          isLocalConnection,
          isBrowserDaemonActive: browserDaemon !== null,
          runDaemonRpc,
        });
        const previewRegistry = localPreview?.registry;
        if (previewRegistry) {
          // Revoke tunnel leases while the daemon client is still available.
          yield* Effect.addFinalizer(() => previewRegistry.dispose);
        }
        const previewEventSubscribers = new Set<(event: PreviewEvent) => void>();
        let previewTopicUnlisten: (() => void) | null = null;
        const isBrowserUnavailableError = (cause: unknown): boolean => {
          if (typeof cause === "object" && cause !== null && "code" in cause) {
            if ((cause as { readonly code?: unknown }).code === "UNAVAILABLE") return true;
          }
          if (cause instanceof Error) {
            return (
              cause.message.includes("UNAVAILABLE") ||
              cause.message.includes("No preview browser is available")
            );
          }
          return false;
        };
        const localServerSubscribers = new Set<(list: DiscoveredLocalServerList) => void>();
        let latestLocalServers: DiscoveredLocalServerList | null = null;
        let localServerTopicUnlisten: (() => void) | null = null;
        const authAccessSubscribers = new Set<{
          readonly onEvent: (event: AuthAccessStreamEvent) => void;
          readonly onError: (error: AuthAccessStreamError) => void;
        }>();
        let latestAuthAccessSnapshotEvent: AuthAccessStreamEvent | null = null;
        let authAccessTopicUnlisten: (() => void) | null = null;
        const mapDaemonLocalServers = (
          result: LocalServersListResult,
        ): DiscoveredLocalServerList => ({
          servers: result.servers.map((server) => ({
            host: server.host,
            port: server.port,
            url: server.url,
            processName: server.processName,
            pid: server.pid,
            terminal: server.terminal
              ? {
                  threadId: ThreadId.make(server.terminal.threadId),
                  terminalId: server.terminal.terminalId,
                }
              : null,
            agent: server.agent ? { threadId: ThreadId.make(server.agent.threadId) } : null,
          })),
          scannedAt: new Date(
            Number.isFinite(result.scannedAtMs) ? result.scannedAtMs : Date.now(),
          ).toISOString(),
        });
        yield* Effect.addFinalizer(() =>
          Effect.sync(() => {
            localServerSubscribers.clear();
            latestLocalServers = null;
            if (localServerTopicUnlisten) {
              localServerTopicUnlisten();
              localServerTopicUnlisten = null;
            }
            authAccessSubscribers.clear();
            latestAuthAccessSnapshotEvent = null;
            if (authAccessTopicUnlisten) {
              authAccessTopicUnlisten();
              authAccessTopicUnlisten = null;
            }
          }),
        );
        if (!platform.skipHostMaintenance) {
          yield* Effect.forkIn(
            Effect.sleep(AUTO_SETTLE_FIRST_SWEEP_DELAY).pipe(
              Effect.andThen(
                Effect.forever(
                  Effect.tryPromise({
                    try: () => pullRequests.syncLinkedPullRequests(),
                    catch: (cause) =>
                      new Cause.UnknownError(cause, "An error occurred in Effect.tryPromise"),
                  }).pipe(
                    Effect.catch((error) =>
                      Effect.logWarning(`Could not sync linked pull requests: ${String(error)}`),
                    ),
                    Effect.andThen(Effect.sleep(PULL_REQUEST_SYNC_INTERVAL_MS)),
                  ),
                ),
              ),
            ),
            sessionScope,
          );
        }

        // T3's server settles idle threads on its own timer; the daemon only applies
        // `auto_settle` (re-checking that no turn started after the snapshot), so the
        // "Auto-settle inactive threads" sweep runs here.
        const sweepAutoSettle = Effect.tryPromise({
          try: async () => {
            const { threads } = await daemonClient.request<ThreadListResult>("thread.list", {});
            const nowMs = Date.now();
            const due = threadsDueForAutoSettle(
              threads,
              (projectId) =>
                resolveProjectSettings(cachedServerSettings, ProjectId.make(projectId)).settings
                  .sidebarAutoSettleAfterDays ?? null,
              nowMs,
              (thread) =>
                resolveProjectSettings(cachedServerSettings, ProjectId.make(thread.projectId))
                  .settings.sidebarAutoSettleKeepPullRequests === true &&
                hasOpenPullRequestLink(thread),
            );
            for (const thread of due) {
              const organized = await daemonClient.request<ThreadOrganizeResult>(
                "thread.organize",
                {
                  threadId: thread.id,
                  action: { action: "auto_settle", snapshot_at_ms: nowMs },
                },
              );
              if (organized.thread.organization?.settledAtMs != null) {
                await runSettleActions(thread.id).catch(() => undefined);
              }
            }
          },
          catch: (cause) => new Cause.UnknownError(cause, "An error occurred in Effect.tryPromise"),
        }).pipe(
          Effect.catch((error) =>
            Effect.logWarning(`Could not auto-settle inactive threads: ${String(error)}`),
          ),
        );
        if (!platform.skipHostMaintenance) {
          // The first sweep waits a little so it stays out of the way of connecting.
          yield* Effect.forkIn(
            Effect.sleep(AUTO_SETTLE_FIRST_SWEEP_DELAY).pipe(
              Effect.andThen(
                Effect.forever(
                  sweepAutoSettle.pipe(Effect.andThen(Effect.sleep(AUTO_SETTLE_SWEEP_INTERVAL))),
                ),
              ),
            ),
            sessionScope,
          );
        }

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
                const attachInput = input as TerminalAttachInput;
                const binaryOutput = mode === "attach" && attachInput.binaryOutput === true;
                const utf8Decoder = binaryOutput
                  ? null
                  : new TextDecoder("utf-8", { ignoreBOM: true });

                const flushDecoderTail = () => {
                  const tail = utf8Decoder?.decode() ?? "";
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
                                threadId: ev.threadId,
                                terminalId: ev.terminalId,
                                snapshot: mapDaemonPtySnapshot(ev.snapshot, binaryOutput),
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
                      const decoded = utf8Decoder?.decode(chunk, { stream: true }) ?? "";
                      if (binaryOutput || decoded.length > 0) {
                        Queue.offerUnsafe(queue, {
                          type: "output",
                          threadId: input.threadId,
                          terminalId: input.terminalId,
                          data: decoded,
                          ...(binaryOutput ? { dataBase64: encodeBytesToBase64(chunk) } : {}),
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
                      snapshot: mapDaemonPtySnapshot(res.snapshot, binaryOutput),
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

        /** Best effort: the settings are saved either way, and the next change retries. */
        const syncProjectSetupScripts = async (settings: ServerSettings): Promise<void> => {
          const updates = projectSetupScriptUpdates(
            settings,
            Array.from(cachedProjectsById.values(), (project) => ({
              id: ProjectId.make(project.id),
              scripts: mapProjectToShell(project).scripts,
              setupScript: project.setupScript,
            })),
          );
          await Promise.all(
            updates.map(async ({ projectId, setupScript }) => {
              try {
                const res = await daemonClient.request<ProjectUpdateResult>("project.update", {
                  projectId,
                  setupScript,
                } satisfies ProjectUpdateParams);
                cachedProjectsById.set(res.project.id, res.project);
              } catch (error) {
                await runSessionPromise(
                  Effect.logWarning("Could not sync the project's worktree setup script.", error),
                );
              }
            }),
          );
        };

        /** Terminals opened with "Stop this action when the thread settles", per thread. */
        const stopOnSettleTerminals = new Map<string, Set<string>>();
        const projectScriptsTarget = (project: DaemonProject) => ({
          id: ProjectId.make(project.id),
          scripts: mapProjectToShell(project).scripts,
        });

        /**
         * Settle actions: stops the thread's terminals marked "stop when the thread settles" and
         * runs the project's "run when the thread settles" actions in the thread's folder.
         */
        const runSettleActions = async (threadId: string): Promise<void> => {
          const stopIds = stopOnSettleTerminals.get(threadId);
          stopOnSettleTerminals.delete(threadId);
          for (const terminalId of stopIds ?? []) {
            await daemonClient
              .request("pty.close", { threadId, terminalId })
              .then(() => ptyIdByTerminalKey.delete(terminalKey(threadId, terminalId)))
              .catch(() => undefined);
          }
          const { thread } = await daemonClient.request<ThreadGetResult>("thread.get", {
            threadId,
          });
          const project = cachedProjectsById.get(thread.projectId);
          if (!project) return;
          const cwd = thread.worktreePath?.trim() || project.rootPath;
          for (const script of settleActionsForProject(
            cachedServerSettings,
            projectScriptsTarget(project),
          )) {
            const terminalId = settleActionTerminalId(script.id);
            try {
              const snap = await daemonClient.request<PtySessionSnapshot>("pty.open", {
                threadId,
                terminalId,
                cwd,
                ...(thread.worktreePath ? { worktreePath: thread.worktreePath } : {}),
              });
              ptyIdByTerminalKey.set(terminalKey(threadId, terminalId), snap.ptyId);
              const bytes = new TextEncoder().encode(projectScriptTerminalInput(script.command));
              if (!daemonClient.sendPtyBinary(snap.ptyId, bytes)) {
                await daemonClient.request("pty.write", {
                  ptyId: snap.ptyId,
                  dataBase64: encodeBytesToBase64(bytes),
                });
              }
            } catch (error) {
              await runSessionPromise(
                Effect.logWarning(`Could not run the settle action "${script.name}".`, error),
              );
            }
          }
        };

        /**
         * Holds a new worktree thread's first message until its setup script ends, when an action
         * asks for that. A failed setup keeps the message from being sent.
         */
        const waitForWorktreeSetup = async (thread: DaemonThread): Promise<void> => {
          const project = cachedProjectsById.get(thread.projectId);
          if (
            !project ||
            !projectWaitsForSetup(cachedServerSettings, projectScriptsTarget(project))
          )
            return;
          const deadline = Date.now() + 30 * 60_000;
          let current = thread;
          while (current.status === "setup_running" && Date.now() < deadline) {
            await new Promise((resolve) => setTimeout(resolve, 1_000));
            current = (
              await daemonClient.request<ThreadGetResult>("thread.get", { threadId: thread.id })
            ).thread;
          }
          if (current.status === "setup_failed") {
            throw new Error(
              "The worktree setup script failed, so the agent was not started. Fix it and send the message again.",
            );
          }
        };

        const handleProjectMutation = async (input: ProjectMutation): Promise<ContractProject> => {
          switch (input.type) {
            case "project.create": {
              const res = await daemonClient.request<ProjectAddResult>("project.add", {
                id: input.projectId,
                rootPath: input.workspaceRoot,
                name: input.title,
              });
              let project = res.project;
              if (input.trackedFolders !== undefined && input.trackedFolders.length > 0) {
                project = (
                  await daemonClient.request<ProjectUpdateResult>("project.update", {
                    projectId: project.id,
                    trackedFolders: input.trackedFolders.map(({ path, name }) => ({ path, name })),
                  } satisfies ProjectUpdateParams)
                ).project;
              }
              cachedProjectsById.set(project.id, project);
              return mapProjectToContract(project);
            }
            case "project.update": {
              const res = await daemonClient.request<ProjectUpdateResult>("project.update", {
                projectId: input.projectId,
                ...(input.title !== undefined ? { name: input.title } : {}),
                ...(input.faviconPath === undefined
                  ? {}
                  : input.faviconPath === null
                    ? { clearFaviconPath: true }
                    : { faviconPath: input.faviconPath }),
                ...(input.projectIcon === undefined
                  ? {}
                  : input.projectIcon === null
                    ? { clearProjectIcon: true }
                    : { projectIcon: input.projectIcon }),
                ...(input.trackedFolders !== undefined
                  ? {
                      trackedFolders: input.trackedFolders.map(({ path, name }) => ({
                        path,
                        name,
                      })),
                    }
                  : {}),
                ...(input.trackFolders !== undefined
                  ? { trackFolders: input.trackFolders.map(({ path, name }) => ({ path, name })) }
                  : {}),
                ...(input.untrackFolders !== undefined
                  ? { untrackFolders: [...input.untrackFolders] }
                  : {}),
              } satisfies ProjectUpdateParams);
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

        const MAX_PR_STATUS_CACHE = 128;
        const prCacheByCwdBranch = new Map<string, VcsStatusRemoteResult["pr"]>();
        const setCachedPrStatus = (key: string, value: VcsStatusRemoteResult["pr"]) => {
          prCacheByCwdBranch.delete(key);
          if (prCacheByCwdBranch.size >= MAX_PR_STATUS_CACHE) {
            const oldestKey = prCacheByCwdBranch.keys().next().value;
            if (oldestKey !== undefined) prCacheByCwdBranch.delete(oldestKey);
          }
          prCacheByCwdBranch.set(key, value);
        };
        const fetchPrStatus = async (
          cwd: string,
          branch: string | null,
          forceRefresh: boolean,
        ): Promise<VcsStatusRemoteResult["pr"]> => {
          if (!branch) {
            setCachedPrStatus(`${cwd}\0`, null);
            return null;
          }
          try {
            const res = await daemonClient.request<DaemonGitPrStatusResult>("git.pr_status", {
              cwd,
              forceRefresh,
            });
            const mapped = mapDaemonPrStatus(res.pr);
            setCachedPrStatus(`${cwd}\0${branch}`, mapped);
            return mapped;
          } catch {
            return null;
          }
        };

        /**
         * KingsCode agents have no `t3_thread_read`, so @-mentioned threads and replied-to
         * responses are inlined into the provider text from the referenced thread's messages.
         */
        const resolveInlineContext = async (
          context: OrchestrationMessageContext | undefined,
        ): Promise<ComposerContextInlineContent | undefined> => {
          if (!context || context.records.length === 0) return undefined;
          return resolveComposerContextInline(context.records, async (threadId) => {
            const { projection } = await loadThreadProjectionForSearch(threadId);
            return projection.messages;
          });
        };

        const resolveParentProjectionForNative = async (
          parentThreadId: string,
        ): Promise<OrchestrationV2ThreadProjection | null> => {
          const live = liveThreadProjections.get(parentThreadId)?.projection;
          if (live) {
            return live;
          }
          const parentState = await loadThreadDataForItem(parentThreadId);
          if (!parentState) {
            return null;
          }
          return buildThreadProjection({
            thread: parentState.thread,
            turns: parentState.turns,
            events: parentState.events,
            inFlight: parentState.inFlight,
            liveDeltas: parentState.liveDeltas,
            projectRootPath: cachedProjectsById.get(parentState.thread.projectId)?.rootPath,
            subagentChildren: subagentChildrenFor(parentState.thread.id),
          });
        };

        const fetchNativeSubagentChildProjection = async (
          parentThreadId: string,
          callId: string,
          parentProjection: OrchestrationV2ThreadProjection,
        ): Promise<{
          readonly projection: OrchestrationV2ThreadProjection;
          readonly hasExternalTranscript: boolean;
        }> => {
          const subagentItem = parentProjection.turnItems.find(
            (item) =>
              item.id === TurnItemId.make(`item-tool-${callId}`) && item.type === "subagent",
          );
          const subagentRecord =
            subagentItem?.type === "subagent"
              ? parentProjection.subagents.find((s) => s.id === subagentItem.subagentId)
              : undefined;
          let nativeWork: NativeChildWork | null = null;
          const convId = subagentRecord?.nativeTaskRef?.nativeId ?? null;
          if (convId !== null) {
            const workRes = await daemonClient
              .request<ThreadNativeChildWorkResult>("thread.native_child_work", {
                threadId: parentThreadId,
                conversationIds: [convId],
              } satisfies ThreadNativeChildWorkParams)
              .catch(() => null);
            nativeWork = workRes?.children[0] ?? null;
          }
          const childProjection = buildNativeSubagentChildProjection({
            parentProjection,
            callId,
            nativeWork,
          });
          if (!childProjection) {
            throw new Error(`Subagent '${callId}' was not found.`);
          }
          return {
            projection: childProjection,
            hasExternalTranscript: convId !== null,
          };
        };

        const fetchThreadProjection = async (
          threadId: string,
        ): Promise<OrchestrationV2ThreadProjection> => {
          const parsedNative = parseNativeSubagentThreadId(threadId);
          if (parsedNative !== null) {
            const parentProjection = await resolveParentProjectionForNative(
              parsedNative.parentThreadId,
            );
            if (!parentProjection) {
              throw new Error(`Parent thread '${parsedNative.parentThreadId}' was not found.`);
            }
            const { projection } = await fetchNativeSubagentChildProjection(
              parsedNative.parentThreadId,
              parsedNative.callId,
              parentProjection,
            );
            return projection;
          }
          const res = await daemonClient.request<ThreadGetResult>("thread.get", { threadId });
          recordCachedThread(res.thread, { hasTurn: res.turns.length > 0 });
          return buildThreadProjection({
            thread: res.thread,
            turns: res.turns,
            events: [],
            inFlight: {
              messages: [],
              pendingApprovals: res.pendingApprovals,
              ...(res.pendingUserInputs !== undefined
                ? { pendingUserInputs: res.pendingUserInputs }
                : {}),
            },
            projectRootPath: cachedProjectsById.get(res.thread.projectId)?.rootPath,
            subagentChildren: subagentChildrenFor(res.thread.id),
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
          let existingThreadRes: ThreadGetResult | null = null;
          let existingThread: DaemonThread | null = null;
          let createdThread: DaemonThread | null = null;
          if (threadId !== undefined && input.reuseExistingThread === true) {
            existingThreadRes = await daemonClient
              .request<ThreadGetResult>("thread.get", { threadId })
              .catch(() => null);
            existingThread = existingThreadRes?.thread ?? null;
            if (existingThread !== null && existingThreadRes !== null) {
              recordCachedThread(existingThread, {
                hasTurn: existingThreadRes.turns.length > 0,
              });
            }
            resumed = existingThread !== null;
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
              runtimeMode: input.runtimeMode,
              interactionMode: input.interactionMode,
              ...(strategy.branch ? { branch: strategy.branch } : {}),
              // Names the thread's own folder when it starts in "No project".
              ...(input.initialMessage?.text ? { initialMessage: input.initialMessage.text } : {}),
            };
            if (strategy.type === "worktree") {
              createParams.baseRef = strategy.baseRef;
              if (strategy.startFromOrigin !== undefined) {
                createParams.startFromOrigin = strategy.startFromOrigin;
              }
              // Unset means recursive.
              createParams.worktreeSubmodules =
                resolveProjectSettings(cachedServerSettings, ProjectId.make(input.projectId))
                  .settings.worktreeSubmodules ?? "recursive";
            } else if (strategy.type === "existing_worktree") {
              createParams.worktreePath = strategy.worktreePath;
            }
            const created = await daemonClient.request<ThreadCreateResult>(
              "thread.create",
              createParams,
            );
            createdThread = created.thread;
            emitShellThreadUpdated(created.thread);
            threadId = ThreadId.make(created.thread.id);
          } else if (threadId !== undefined && existingThread !== null) {
            if (existingThread.runtimeMode !== input.runtimeMode) {
              await daemonClient.request("thread.set_runtime_mode", {
                threadId,
                runtimeMode: input.runtimeMode,
              });
            }
            if (existingThread.interactionMode !== input.interactionMode) {
              await daemonClient.request("thread.set_interaction_mode", {
                threadId,
                interactionMode: input.interactionMode,
              });
            }
          }
          if (threadId === undefined) {
            throw new Error("The KingsCode daemon did not return a thread id.");
          }
          let shouldAutoGenerateTitle = false;
          let titleProjectId: string | null = input.projectId;
          if (input.initialMessage !== undefined) {
            if (createdThread?.worktreePath) await waitForWorktreeSetup(createdThread);
            const configValues = configValuesFromSelections(input.modelSelection.options);
            const daemonAttachments = mapChatAttachmentsToDaemon(input.initialMessage.attachments);
            const contextPayload = buildSendContextPayload(
              input.initialMessage.text,
              input.initialMessage.context,
              await resolveInlineContext(input.initialMessage.context),
              skillPathsFor(agentIdForInstanceId(input.modelSelection.instanceId)),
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
            const tracked = cachedThreadsById.get(threadId);
            const wasFirstTurn =
              createdThread !== null ||
              (existingThread !== null &&
                existingThreadRes !== null &&
                existingThreadRes.turns.length === 0 &&
                existingThread.latestTurnId === null);
            const currentTitle =
              createdThread?.title ?? existingThread?.title ?? tracked?.title ?? "";
            titleProjectId =
              createdThread?.projectId ??
              existingThread?.projectId ??
              tracked?.projectId ??
              input.projectId;
            if (
              wasFirstTurn &&
              tracked?.userRenamed !== true &&
              isAutoGeneratedThreadTitle(currentTitle, input.initialMessage)
            ) {
              shouldAutoGenerateTitle = true;
            }
            if (tracked) {
              tracked.hasTurn = true;
            }
          }
          const projection = await fetchThreadProjection(threadId);
          if (shouldAutoGenerateTitle) {
            triggerBackgroundThreadTitleGeneration(threadId, titleProjectId);
          }
          if (input.initialMessage !== undefined && createdThread?.worktreePath) {
            triggerBackgroundBranchNaming(threadId, titleProjectId);
          }
          return { threadId, projection, resumed };
        };

        const liveThreadStreamCounts = new Map<string, number>();
        // Unique keys for streams whose thread is actively running, used to scale rebuild gaps.
        const activeStreamingStreams = new Set<string>();
        const liveUserInputPrompts = new Map<
          string,
          Map<string, { readonly message: string; readonly requestedSchema: JsonValue }>
        >();

        const recordUserInputPrompt = (
          threadId: string,
          requestId: string,
          message: string,
          requestedSchema: JsonValue,
        ) => {
          let threadMap = liveUserInputPrompts.get(threadId);
          if (!threadMap) {
            threadMap = new Map();
            liveUserInputPrompts.set(threadId, threadMap);
          }
          threadMap.set(requestId, { message, requestedSchema });
        };

        const resolveUserInputPrompt = async (
          threadId: string,
          requestId: string,
        ): Promise<{ readonly message: string; readonly requestedSchema: JsonValue } | null> => {
          const cached = liveUserInputPrompts.get(threadId)?.get(requestId);
          if (cached) {
            return cached;
          }
          const threadRes = await daemonClient
            .request<ThreadGetResult>("thread.get", { threadId })
            .catch(() => null);
          const pendingMatch = threadRes?.pendingUserInputs?.find((item) => item.id === requestId);
          if (pendingMatch) {
            return {
              message: pendingMatch.message,
              requestedSchema: pendingMatch.requestedSchema,
            };
          }
          let subRes: ThreadSubscribeResult | null = null;
          try {
            subRes = await daemonClient.request<ThreadSubscribeResult>("thread.subscribe", {
              threadId,
              afterSeq: 0,
            });
          } catch {
            subRes = null;
          } finally {
            if (
              subRes !== null &&
              !liveThreadStreamCounts.has(threadId) &&
              !liveCommandOutputCounts.has(threadId)
            ) {
              await daemonClient.request("thread.unsubscribe", { threadId }).catch(() => undefined);
            }
          }
          for (const rec of subRes?.events ?? []) {
            if (rec.event.kind === "user_input_requested" && rec.event.request_id === requestId) {
              return {
                message: rec.event.message,
                requestedSchema: rec.event.requested_schema,
              };
            }
          }
          return null;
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
                runtimeMode: cmd.runtimeMode,
                interactionMode: cmd.interactionMode,
                ...(cmd.branch ? { branch: cmd.branch } : {}),
                ...(cmd.worktreePath ? { worktreePath: cmd.worktreePath } : {}),
              });
              recordCachedThread(created.thread, {
                userRenamed: cmd.titleRenamed === true,
              });
              emitShellThreadUpdated(created.thread);
              return { sequence: created.thread.lastSeq };
            }
            case "thread.metadata.update": {
              // The recovery banner's "resume at reset" and "snooze until reset" (and Wake now)
              // are the daemon's: it keeps the choice, snoozes the thread and resumes it.
              if (cmd.limitRecovery !== undefined && cmd.limitRecovery !== null) {
                await daemonClient.request<ThreadLimitRecoveryResult>("thread.limit_recovery", {
                  threadId: cmd.threadId,
                  turnId: cmd.limitRecovery.runId,
                  resetAtMs: Date.parse(cmd.limitRecovery.resetAt),
                  ...(cmd.limitRecovery.autoResume !== undefined
                    ? { autoResume: cmd.limitRecovery.autoResume }
                    : {}),
                  ...(cmd.limitRecovery.snooze !== undefined
                    ? { snooze: cmd.limitRecovery.snooze }
                    : {}),
                } satisfies ThreadLimitRecoveryParams);
              }
              if (cmd.title !== undefined) {
                await daemonClient.request("thread.rename", {
                  threadId: cmd.threadId,
                  title: cmd.title,
                });
                const tracked = cachedThreadsById.get(cmd.threadId);
                if (tracked) {
                  tracked.title = cmd.title;
                  tracked.userRenamed = true;
                }
              }
              // The checkout already happened on disk; this records it on the thread.
              if (cmd.branch !== undefined || cmd.worktreePath !== undefined) {
                const moved = await daemonClient.request<ThreadUpdateWorkspaceResult>(
                  "thread.update_workspace",
                  {
                    threadId: cmd.threadId,
                    ...(cmd.branch === null
                      ? { clearBranch: true }
                      : cmd.branch !== undefined
                        ? { branch: cmd.branch }
                        : {}),
                    ...(cmd.worktreePath === null
                      ? { clearWorktreePath: true }
                      : cmd.worktreePath !== undefined
                        ? { worktreePath: cmd.worktreePath }
                        : {}),
                  } satisfies ThreadUpdateWorkspaceParams,
                );
                recordCachedThread(moved.thread);
              }
              if (cmd.regenerateTitle === true) {
                const tracked = cachedThreadsById.get(cmd.threadId);
                await requestThreadTitleGeneration(cmd.threadId, tracked?.projectId ?? null);
                return { sequence: 0 };
              }
              const changedSomething =
                cmd.title !== undefined ||
                cmd.branch !== undefined ||
                cmd.worktreePath !== undefined;
              if (
                !changedSomething &&
                (cmd.linkedPullRequest !== undefined ||
                  cmd.regenerateTitle !== undefined ||
                  cmd.limitRecovery === null)
              ) {
                throw new Error("Updating that thread metadata isn't available in KingsCode yet.");
              }
              return { sequence: 0 };
            }
            // Picking another provider's model hands the thread to that agent: the daemon stops
            // the old session and gives the new agent the conversation so far.
            case "provider.switch":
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
              if (previewRegistry) {
                await runSessionPromise(previewRegistry.close({ threadId: cmd.threadId }));
              }
              return { sequence: 0 };
            }
            case "message.dispatch": {
              const configValues = configValuesFromSelections(cmd.modelSelection?.options);
              const daemonAttachments = mapChatAttachmentsToDaemon(cmd.attachments);
              const contextPayload = buildSendContextPayload(
                cmd.text,
                cmd.context,
                await resolveInlineContext(cmd.context),
                skillPathsFor(
                  cmd.modelSelection ? agentIdForInstanceId(cmd.modelSelection.instanceId) : null,
                ),
              );
              const dispatchMethod = daemonMethodForDispatch(cmd);
              await daemonClient.request(dispatchMethod, {
                threadId: cmd.threadId,
                text: continuationDispatchText(cmd),
                ...(daemonAttachments.length > 0 ? { attachments: daemonAttachments } : {}),
                // The UI shows its own copy under this id until the stored message replaces it.
                messageId: cmd.messageId,
                ...(cmd.modelSelection?.model ? { model: cmd.modelSelection.model } : {}),
                // A pick from another provider moves the thread to that agent: the daemon hands
                // it the conversation before this message starts (after the running turn, when
                // there is one).
                ...(cmd.modelSelection
                  ? { providerAgentId: agentIdForInstanceId(cmd.modelSelection.instanceId) }
                  : {}),
                ...(configValues.length > 0 ? { configValues } : {}),
                ...contextPayload,
              } satisfies TurnSendParams);
              const tracked = cachedThreadsById.get(cmd.threadId);
              if (dispatchMethod === "turn.send" && tracked !== undefined && !tracked.hasTurn) {
                tracked.hasTurn = true;
                triggerBackgroundBranchNaming(cmd.threadId, tracked.projectId);
                if (
                  !tracked.userRenamed &&
                  isAutoGeneratedThreadTitle(tracked.title, {
                    text: cmd.text,
                    attachments: cmd.attachments,
                    ...(cmd.titleSeed !== undefined ? { titleSeed: cmd.titleSeed } : {}),
                  })
                ) {
                  triggerBackgroundThreadTitleGeneration(cmd.threadId, tracked.projectId);
                }
              }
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
              if (cmd.decision !== undefined) {
                await daemonClient.request("approval.respond", {
                  approvalId: cmd.requestId,
                  decision: mapApprovalDecisionToDaemon(cmd.decision),
                });
                return { sequence: 0 };
              }
              const prompt = await resolveUserInputPrompt(cmd.threadId, cmd.requestId);
              if (prompt !== null || cmd.answers !== undefined) {
                if (prompt === null) {
                  throw new Error(`User input request ${cmd.requestId} was not found.`);
                }
                const spec = buildUserInputPromptSpec(prompt.requestedSchema, prompt.message);
                const content = spec.toContent(cmd.answers ?? {});
                if (content === undefined) {
                  throw new Error("Missing or invalid answer for required user input question.");
                }
                await daemonClient.request("user_input.respond", {
                  threadId: cmd.threadId,
                  requestId: cmd.requestId,
                  action: "accept",
                  content: content as JsonValue,
                } satisfies UserInputRespondParams);
                return { sequence: 0 };
              }
              await daemonClient.request("approval.respond", {
                approvalId: cmd.requestId,
                decision: mapApprovalDecisionToDaemon(cmd.decision),
              });
              return { sequence: 0 };
            }
            case "thread.runtime-mode.set": {
              await daemonClient.request("thread.set_runtime_mode", {
                threadId: cmd.threadId,
                runtimeMode: cmd.runtimeMode,
              });
              return { sequence: 0 };
            }
            case "thread.interaction-mode.set": {
              await daemonClient.request("thread.set_interaction_mode", {
                threadId: cmd.threadId,
                interactionMode: cmd.interactionMode,
              });
              return { sequence: 0 };
            }
            // UI-local read watermarks have no server store yet; keep quiet.
            case "thread.visit":
            case "thread.mark-unread":
              return { sequence: 0 };
            case "thread.settle":
            case "thread.auto-settle":
            case "thread.unsettle":
            case "thread.auto-settle.set":
            case "thread.snooze":
            case "thread.unsnooze":
            case "thread.pin":
            case "thread.unpin":
            case "thread.pin.reorder":
            case "thread.active.reorder": {
              const organized = await daemonClient.request<ThreadOrganizeResult>(
                "thread.organize",
                {
                  threadId: cmd.threadId,
                  action: mapThreadOrganizeAction(cmd),
                },
              );
              if (
                (cmd.type === "thread.settle" || cmd.type === "thread.auto-settle") &&
                organized.thread.organization?.settledAtMs != null
              ) {
                void runSettleActions(cmd.threadId).catch(() => undefined);
              }
              return { sequence: 0 };
            }
            case "thread.tag.set":
              throw new Error("Thread tags aren't available in KingsCode yet.");
            case "thread.fork": {
              // Run ids are daemon turn ids; checkpoint ids carry the turn index they follow.
              const sourcePoint = cmd.sourcePoint;
              let forkPoint: { upToTurnId?: string; upToTurnIndex?: number } = {};
              if (sourcePoint.type === "run") {
                forkPoint = { upToTurnId: sourcePoint.runId };
              } else if (sourcePoint.type === "checkpoint") {
                const turnIndex = parseCheckpointTurnIndex(sourcePoint.checkpointId);
                if (turnIndex === null) {
                  throw new Error(`Checkpoint ${sourcePoint.checkpointId} can't be forked.`);
                }
                forkPoint = { upToTurnIndex: turnIndex };
              }
              await daemonClient.request<ThreadForkResult>("thread.fork", {
                sourceThreadId: cmd.sourceThreadId,
                targetThreadId: cmd.targetThreadId,
                ...forkPoint,
                ...(cmd.title !== undefined ? { title: cmd.title } : {}),
                ...(cmd.sideChat === true ? { sideChat: true } : {}),
              });
              return { sequence: 0 };
            }
            case "thread.merge_back":
              // The daemon sends the side chat's own conversation to the target as a message,
              // queued behind a running turn.
              await daemonClient.request("thread.merge_back", {
                sourceThreadId: cmd.sourceThreadId,
                targetThreadId: cmd.targetThreadId,
              } satisfies ThreadMergeBackParams);
              return { sequence: 0 };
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
                await runSessionPromise(
                  Effect.logWarning(
                    `[kingsCodeAdapter] Rollback completed with HEAD drift warning: ${result.warning}`,
                  ),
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
              const contextPayload = buildSendContextPayload(
                cmd.text,
                cmd.context,
                await resolveInlineContext(cmd.context),
                skillPathsFor(null),
              );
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
            case "thread.issue.link":
            case "thread.issue.unlink":
              await pullRequests.dispatchThreadCommand(cmd);
              return { sequence: 0 };
            // A thread has one agent session; dropping it makes the next message start a new one.
            case "prepared-run.retry": {
              await daemonClient.request("thread.retry_setup", {
                threadId: cmd.threadId,
                worktreeSubmodules:
                  resolveProjectSettings(
                    cachedServerSettings,
                    ProjectId.make(
                      (
                        await daemonClient.request<ThreadGetResult>("thread.get", {
                          threadId: cmd.threadId,
                        })
                      ).thread.projectId,
                    ),
                  ).settings.worktreeSubmodules ?? "recursive",
              } satisfies ThreadRetrySetupParams);
              return { sequence: 0 };
            }
            case "provider-session.detach": {
              await daemonClient.request("turn.force_stop", { threadId: cmd.threadId });
              return { sequence: 0 };
            }
            case "thread.user-input.dismiss": {
              await daemonClient.request("user_input.respond", {
                threadId: cmd.threadId,
                requestId: cmd.requestId,
                action: "decline",
              } satisfies UserInputRespondParams);
              return { sequence: 0 };
            }
            case "subagent.stop": {
              let childThreadId: string | null = null;
              for (const candidate of cachedDaemonThreadsById.values()) {
                if (candidate.subagent?.taskId === cmd.subagentId) {
                  childThreadId = candidate.id;
                  break;
                }
              }
              if (childThreadId === null) {
                const liveSub = liveThreadProjections
                  .get(cmd.threadId)
                  ?.projection.subagents.find((s) => s.id === cmd.subagentId);
                if (liveSub?.origin === "app_owned" && liveSub.childThreadId !== null) {
                  childThreadId = liveSub.childThreadId;
                }
              }
              if (childThreadId === null) {
                throw new Error(
                  "Stopping provider-native subagents isn't available in KingsCode yet.",
                );
              }
              await daemonClient.request("turn.interrupt", { threadId: childThreadId });
              return { sequence: 0 };
            }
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
        const storageReportListeners = new Set<(report: StorageCleanupReport) => void>();
        const emitShellProjectUpdated = (project: DaemonProject) => {
          for (const listener of shellProjectListeners) {
            listener(project);
          }
        };
        /** Reads repository identities for grouping, re-announcing projects whose identity changed. */
        const refreshRepositoryIdentities = (projectIds?: ReadonlyArray<string>) => {
          void daemonClient
            .request<GitProjectIdentitiesResult>(
              "git.project_identities",
              projectIds ? { projectIds: [...projectIds] } : {},
            )
            .then(({ identities }) => {
              const byProject = new Map(identities.map((entry) => [entry.projectId, entry]));
              const checked = projectIds ?? [...cachedProjectsById.keys()];
              for (const projectId of checked) {
                const entry = byProject.get(projectId);
                const next = entry ? repositoryIdentityFromGit(entry) : null;
                const previous = repositoryIdentityByProjectId.get(projectId) ?? null;
                if (JSON.stringify(previous) === JSON.stringify(next)) continue;
                repositoryIdentityByProjectId.set(projectId, next);
                const project = cachedProjectsById.get(projectId);
                if (project) emitShellProjectUpdated(project);
              }
            })
            .catch(() => undefined);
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
                    project: shellProject(project),
                  });
                };
                shellProjectListeners.add(projectListener);
                const offerThreadUpdated = (thread: DaemonThread) => {
                  Queue.offerUnsafe(queue, {
                    kind: "thread.updated",
                    sequence: shellSeq,
                    location: thread.archived ? "archive" : "active",
                    thread: mapThreadToShell(
                      thread,
                      0,
                      cachedServerSettings.autoResumeLimitedThreads,
                    ),
                  });
                };
                const threadListener = (thread: DaemonThread) => {
                  shellSeq += 1;
                  offerThreadUpdated(thread);
                };
                shellThreadListeners.add(threadListener);
                const unsubscribeGlobal = daemonClient.subscribeGlobalThreads({
                  onInitialSnapshot: (snapshot: ThreadsSubscribeResult) => {
                    for (const p of snapshot.projects) {
                      cachedProjectsById.set(p.id, p);
                    }
                    const activeThreads: OrchestrationV2ThreadShell[] = [];
                    const archivedThreads: OrchestrationV2ThreadShell[] = [];
                    for (const t of snapshot.threads) {
                      recordCachedThread(t);
                      const mapped = mapThreadToShell(
                        t,
                        t.status === "waiting_approval" ? snapshot.pendingApprovalsCount : 0,
                        cachedServerSettings.autoResumeLimitedThreads,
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
                      projects: snapshot.projects.map(shellProject),
                      threads: activeThreads,
                      archivedThreads,
                    };
                    Queue.offerUnsafe(queue, {
                      kind: "snapshot",
                      snapshot: nextSnapshot,
                    });
                    Queue.offerUnsafe(queue, { kind: "synchronized" });
                    refreshRepositoryIdentities();
                  },
                  onEvent: (seq: number, event: DurableEvent) => {
                    shellSeq = Math.max(shellSeq + 1, seq);
                    if (event.kind === "project_updated") {
                      const previousRoot = cachedProjectsById.get(event.project.id)?.rootPath;
                      cachedProjectsById.set(event.project.id, event.project);
                      Queue.offerUnsafe(queue, {
                        kind: "project.updated",
                        sequence: shellSeq,
                        project: shellProject(event.project),
                      });
                      if (previousRoot !== event.project.rootPath) {
                        refreshRepositoryIdentities([event.project.id]);
                      }
                    } else if (event.kind === "project_removed") {
                      cachedProjectsById.delete(event.project_id);
                      repositoryIdentityByProjectId.delete(event.project_id);
                      Queue.offerUnsafe(queue, {
                        kind: "project.removed",
                        sequence: shellSeq,
                        projectId: ProjectId.make(event.project_id),
                      });
                    } else if (event.kind === "thread_updated") {
                      recordCachedThread(event.thread);
                      offerThreadUpdated(event.thread);
                    } else if (event.kind === "thread_deleted") {
                      const deletedThread = cachedDaemonThreadsById.get(event.thread_id);
                      cachedThreadsById.delete(event.thread_id);
                      cachedDaemonThreadsById.delete(event.thread_id);
                      indexDaemonThreadChild(deletedThread, undefined);
                      notifyParentOfChildSubagent(deletedThread?.subagent?.parentThreadId);
                      Queue.offerUnsafe(queue, {
                        kind: "thread.removed",
                        sequence: shellSeq,
                        location: "active",
                        threadId: ThreadId.make(event.thread_id),
                      });
                    }
                    // Thread notifications are owned by ThreadNotificationCoordinator, which honours
                    // the Settings "Thread notifications" mode; do not notify from here.
                  },
                  onError: (err) => {
                    Queue.failCauseUnsafe(queue, Cause.fail(err));
                  },
                });
                return () => {
                  shellProjectListeners.delete(projectListener);
                  shellThreadListeners.delete(threadListener);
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

        interface LiveThreadState {
          thread: DaemonThread;
          turns: DaemonTurn[];
          events: ReadonlyArray<ThreadEventRecord>;
          inFlight: InFlightSnapshot;
          liveDeltas: EphemeralDelta[];
          lastSeq: number;
        }
        const liveThreadStates = new Map<string, LiveThreadState>();
        const liveCommandOutputCounts = new Map<string, number>();

        const applyDurableEventToLiveMetadata = (
          event: DurableEvent,
          state: {
            currentThread: DaemonThread | null;
            currentTurns: DaemonTurn[];
            currentInFlight: InFlightSnapshot;
            currentLiveDeltas: EphemeralDelta[];
            setLiveDeltas: (next: EphemeralDelta[]) => void;
          },
        ): void => {
          if (event.kind === "thread_updated") {
            state.currentThread = event.thread;
          } else if (event.kind === "thread_status_changed" && state.currentThread !== null) {
            // The daemon publishes ThreadUpdated on the global stream, not this thread stream.
            // Keep currentThread.status in sync so queued runs (queueHeld) and provider session
            // status immediately reflect idle/running/waiting transitions.
            state.currentThread = {
              ...state.currentThread,
              status: event.status,
            };
          } else if (event.kind === "agent_handed_off" && state.currentThread !== null) {
            // The daemon announces the agent switch as a global ThreadUpdated, which
            // this thread stream never sees. Without this the open thread keeps the
            // old agent and its "Context handoff pending" footer never clears.
            state.currentThread = {
              ...state.currentThread,
              providerAgentId: event.to_agent_id,
              model: event.to_model,
            };
          } else if (event.kind === "turn_started") {
            const existingTurn = state.currentTurns.find((t) => t.id === event.turn_id);
            if (!existingTurn) {
              // Replace rather than push: the projection caches compare `turns` by identity,
              // so an in-place push would hide the new turn from the next build.
              state.currentTurns = [
                ...state.currentTurns,
                {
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
                },
              ];
            }
            if (state.currentThread !== null) {
              state.currentThread = {
                ...state.currentThread,
                status:
                  state.currentThread.status === "waiting_approval"
                    ? "waiting_approval"
                    : "running",
                latestTurnId: event.turn_id,
                latestTurnStatus: "running",
                latestTurnStartedAtMs: event.started_at_ms,
                latestTurnFinishedAtMs: null,
              };
            }
          } else if (event.kind === "checkpoint_captured") {
            state.currentTurns = state.currentTurns.map((t) => {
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
            state.currentTurns = state.currentTurns.map((t) =>
              supersededSet.has(t.id) || t.turnIndex > event.target_turn_index
                ? { ...t, status: "superseded" }
                : t,
            );
          } else if (
            event.kind === "turn_completed" ||
            event.kind === "turn_interrupted" ||
            event.kind === "turn_failed"
          ) {
            const terminalTurnStatus =
              event.kind === "turn_completed"
                ? "completed"
                : event.kind === "turn_interrupted"
                  ? "interrupted"
                  : "failed";
            state.currentTurns = state.currentTurns.map((t) =>
              t.id === event.turn_id
                ? {
                    ...t,
                    status: terminalTurnStatus,
                    finishedAtMs: event.finished_at_ms,
                  }
                : t,
            );
            if (
              state.currentThread !== null &&
              !state.currentTurns.some((t) => t.status === "running")
            ) {
              state.currentThread = {
                ...state.currentThread,
                status: event.kind === "turn_failed" ? "error" : "idle",
                latestTurnId: event.turn_id,
                latestTurnStatus: terminalTurnStatus,
                latestTurnFinishedAtMs: event.finished_at_ms,
              };
            }
            // Background tasks outlive the turn that started them, so they stay.
            state.currentInFlight = { ...state.currentInFlight, messages: [] };
            state.setLiveDeltas([]);
          } else if (event.kind === "context_usage") {
            state.currentTurns = state.currentTurns.map((t) =>
              t.id === event.turn_id
                ? {
                    ...t,
                    contextUsedTokens: event.used,
                    contextWindowTokens: event.size > 0 ? event.size : t.contextWindowTokens,
                    costUsd: event.cost_usd ?? t.costUsd,
                  }
                : t,
            );
          } else if (event.kind === "provider_retry_updated" && event.status === "running") {
            state.currentInFlight = {
              ...state.currentInFlight,
              messages: state.currentInFlight.messages.filter((m) => m.turnId !== event.turn_id),
            };
            state.setLiveDeltas(
              state.currentLiveDeltas.filter(
                (d) =>
                  (d.kind !== "text_delta" && d.kind !== "thinking_delta") ||
                  d.turn_id !== event.turn_id,
              ),
            );
          } else if (event.kind === "message_completed" || event.kind === "thinking_completed") {
            state.setLiveDeltas(
              state.currentLiveDeltas.filter(
                (d) =>
                  (d.kind !== "text_delta" && d.kind !== "thinking_delta") ||
                  d.turn_id !== event.turn_id ||
                  d.message_id !== event.message_id ||
                  d.content_index !== event.content_index,
              ),
            );
          }
        };

        const createThreadStream = (
          threadId: string,
          acceptBoundedSnapshot: boolean,
        ): Stream.Stream<OrchestrationV2ThreadStreamItem, Error> => {
          const parsedNative = parseNativeSubagentThreadId(threadId);
          if (parsedNative !== null) {
            return Stream.callback<OrchestrationV2ThreadStreamItem, Error>((queue) =>
              Effect.acquireRelease(
                Effect.sync(() => {
                  const parentThreadId = parsedNative.parentThreadId;
                  const callId = parsedNative.callId;
                  let closed = false;
                  let seq = 0;
                  let sentSynchronized = false;
                  let pollTimer: ReturnType<typeof setTimeout> | null = null;
                  let emitting = false;
                  let pendingParentProjection: OrchestrationV2ThreadProjection | null = null;
                  let latestParentProjection: OrchestrationV2ThreadProjection | null = null;
                  let unsubscribeParentPush: (() => void) | null = null;
                  let directParentPushReady = false;

                  const cancelPollTimer = () => {
                    if (pollTimer !== null) {
                      clearTimeout(pollTimer);
                      pollTimer = null;
                    }
                  };

                  const hasParentPush = () =>
                    directParentPushReady || (liveThreadStreamCounts.get(parentThreadId) ?? 0) > 0;

                  const scheduleFallbackPoll = () => {
                    if (closed || pollTimer !== null) return;
                    pollTimer = setTimeout(() => {
                      pollTimer = null;
                      if (closed) return;
                      const parentProjection =
                        liveThreadProjections.get(parentThreadId)?.projection ??
                        latestParentProjection;
                      if (parentProjection) {
                        void emitFromParentProjection(parentProjection);
                      } else {
                        void emitFromFetch();
                      }
                    }, NATIVE_SUBAGENT_FALLBACK_POLL_MS);
                  };

                  const emitFromParentProjection = async (
                    parentProjection: OrchestrationV2ThreadProjection,
                  ): Promise<void> => {
                    if (closed) return;
                    latestParentProjection = parentProjection;
                    if (emitting) {
                      pendingParentProjection = parentProjection;
                      return;
                    }
                    emitting = true;
                    try {
                      let nextParent: OrchestrationV2ThreadProjection | null = parentProjection;
                      while (nextParent !== null && !closed) {
                        pendingParentProjection = null;
                        const { projection, hasExternalTranscript } =
                          await fetchNativeSubagentChildProjection(
                            parentThreadId,
                            callId,
                            nextParent,
                          );
                        if (closed) return;
                        seq += 1;
                        Queue.offerUnsafe(queue, {
                          kind: "snapshot",
                          snapshotSequence: seq,
                          projection,
                        });
                        if (!sentSynchronized) {
                          sentSynchronized = true;
                          Queue.offerUnsafe(queue, { kind: "synchronized" });
                        }
                        const runStatus = projection.runs[0]?.status;
                        const isActive = runStatus === "running" || runStatus === "waiting";
                        // Only poll slowly when an on-disk transcript (Antigravity) or absent
                        // parent push cannot push updates; Claude/Codex subagents are fully push.
                        if (isActive && (hasExternalTranscript || !hasParentPush())) {
                          scheduleFallbackPoll();
                        } else {
                          cancelPollTimer();
                        }
                        nextParent = pendingParentProjection;
                      }
                    } catch (err) {
                      if (!closed) {
                        Queue.failCauseUnsafe(
                          queue,
                          Cause.fail(err instanceof Error ? err : new Error(String(err))),
                        );
                      }
                    } finally {
                      emitting = false;
                    }
                  };

                  const emitFromFetch = async (): Promise<void> => {
                    if (closed) return;
                    try {
                      const parentProjection =
                        await resolveParentProjectionForNative(parentThreadId);
                      if (closed) return;
                      if (!parentProjection) {
                        throw new Error(`Parent thread '${parentThreadId}' was not found.`);
                      }
                      await emitFromParentProjection(parentProjection);
                    } catch (err) {
                      if (!closed) {
                        Queue.failCauseUnsafe(
                          queue,
                          Cause.fail(err instanceof Error ? err : new Error(String(err))),
                        );
                      }
                    }
                  };

                  let cancelDirectToolDeltaTimer: (() => void) | null = null;
                  const detachDirectParentPush = () => {
                    cancelDirectToolDeltaTimer?.();
                    cancelDirectToolDeltaTimer = null;
                    if (unsubscribeParentPush !== null) {
                      unsubscribeParentPush();
                      unsubscribeParentPush = null;
                    }
                    directParentPushReady = false;
                  };

                  const attachDirectParentPush = () => {
                    if (closed || unsubscribeParentPush !== null) return;
                    const parentProjectionBuilder = createIncrementalThreadProjection(true);
                    const directLiveDeltaIndexByKey = new Map<string, number>();
                    const liveMeta = {
                      currentThread: null as DaemonThread | null,
                      currentTurns: [] as DaemonTurn[],
                      currentInFlight: {
                        messages: [],
                        pendingApprovals: [],
                      } as InFlightSnapshot,
                      currentLiveDeltas: [] as EphemeralDelta[],
                      setLiveDeltas: (next: EphemeralDelta[]) => {
                        liveMeta.currentLiveDeltas = next;
                        indexCoalescedLiveDeltas(directLiveDeltaIndexByKey, next);
                      },
                    };
                    let initializedDirect = false;
                    let pendingToolDeltaTimer: ReturnType<typeof setTimeout> | null = null;
                    const cancelPendingToolDeltaRebuild = () => {
                      if (pendingToolDeltaTimer !== null) {
                        clearTimeout(pendingToolDeltaTimer);
                        pendingToolDeltaTimer = null;
                      }
                    };
                    cancelDirectToolDeltaTimer = cancelPendingToolDeltaRebuild;
                    const rebuildAndEmit = () => {
                      cancelPendingToolDeltaRebuild();
                      if (closed || !liveMeta.currentThread) return;
                      const parentProjection = parentProjectionBuilder.build({
                        thread: liveMeta.currentThread,
                        turns: liveMeta.currentTurns,
                        inFlight: liveMeta.currentInFlight,
                        liveDeltas: liveMeta.currentLiveDeltas,
                        projectRootPath: cachedProjectsById.get(liveMeta.currentThread.projectId)
                          ?.rootPath,
                        subagentChildren: subagentChildrenFor(liveMeta.currentThread.id),
                      });
                      void emitFromParentProjection(parentProjection);
                    };
                    const scheduleToolDeltaRebuild = () => {
                      if (closed || !liveMeta.currentThread || pendingToolDeltaTimer !== null) {
                        return;
                      }
                      pendingToolDeltaTimer = setTimeout(() => {
                        pendingToolDeltaTimer = null;
                        rebuildAndEmit();
                      }, DIRECT_PARENT_TOOL_DELTA_THROTTLE_MS);
                    };
                    unsubscribeParentPush = daemonClient.subscribeThread(parentThreadId, {
                      onInitialSnapshot: (snapshot: ThreadSubscribeResult) => {
                        if (closed) return;
                        directParentPushReady = true;
                        liveMeta.currentThread = snapshot.thread;
                        liveMeta.currentTurns = [...snapshot.turns];
                        liveMeta.currentInFlight = snapshot.inFlight;
                        liveMeta.setLiveDeltas([]);
                        if (!initializedDirect) {
                          initializedDirect = true;
                          parentProjectionBuilder.reset(snapshot.events);
                        } else {
                          parentProjectionBuilder.appendEvents(snapshot.events);
                        }
                        rebuildAndEmit();
                      },
                      onEvent: (eventSeq: number, event: DurableEvent) => {
                        if (closed) return;
                        const turnId = "turn_id" in event ? event.turn_id : null;
                        parentProjectionBuilder.appendEvent({
                          threadId: parentThreadId,
                          seq: eventSeq,
                          turnId,
                          event,
                          createdAtMs: Date.now(),
                        });
                        applyDurableEventToLiveMetadata(event, liveMeta);
                        rebuildAndEmit();
                      },
                      onDeltas: (deltas: ReadonlyArray<EphemeralDelta>) => {
                        if (closed || deltas.length === 0) return;
                        let sawToolOutputDelta = false;
                        for (const delta of deltas) {
                          if (delta.kind === "tool_output_delta") {
                            sawToolOutputDelta = true;
                            appendCoalescedLiveDelta(
                              liveMeta.currentLiveDeltas,
                              directLiveDeltaIndexByKey,
                              delta,
                            );
                          }
                        }
                        if (sawToolOutputDelta) {
                          scheduleToolDeltaRebuild();
                        }
                      },
                      onError: (err) => {
                        if (!closed) {
                          Queue.failCauseUnsafe(queue, Cause.fail(err));
                        }
                      },
                    });
                  };

                  const refresh = () => {
                    if (closed) return;
                    const liveParent = liveThreadProjections.get(parentThreadId)?.projection;
                    if (liveParent) {
                      // Parent thread has an active stream pushing projections; avoid duplicate
                      // subscriptions while the parent stream drives updates.
                      detachDirectParentPush();
                      void emitFromParentProjection(liveParent);
                    } else if ((liveThreadStreamCounts.get(parentThreadId) ?? 0) === 0) {
                      // Parent stream closed while this native child pane stayed open; take over
                      // push subscription directly on the parent thread.
                      attachDirectParentPush();
                    }
                  };
                  let watchers = nativeChildWatchers.get(parentThreadId);
                  if (!watchers) {
                    watchers = new Set();
                    nativeChildWatchers.set(parentThreadId, watchers);
                  }
                  watchers.add(refresh);

                  const existingLiveParent = liveThreadProjections.get(parentThreadId)?.projection;
                  if (existingLiveParent) {
                    void emitFromParentProjection(existingLiveParent);
                  } else if ((liveThreadStreamCounts.get(parentThreadId) ?? 0) === 0) {
                    attachDirectParentPush();
                  }

                  return () => {
                    closed = true;
                    cancelPollTimer();
                    detachDirectParentPush();
                    const existing = nativeChildWatchers.get(parentThreadId);
                    existing?.delete(refresh);
                    if (existing && existing.size === 0) {
                      nativeChildWatchers.delete(parentThreadId);
                    }
                  };
                }),
                (cleanup) => Effect.sync(cleanup),
              ),
            );
          }
          return Stream.callback<OrchestrationV2ThreadStreamItem, Error>((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                const incrementalProjection = createIncrementalThreadProjection(true);
                const liveMeta = {
                  currentThread: null as DaemonThread | null,
                  currentTurns: [] as DaemonTurn[],
                  currentInFlight: { messages: [], pendingApprovals: [] } as InFlightSnapshot,
                  currentLiveDeltas: [] as EphemeralDelta[],
                  setLiveDeltas: (next: EphemeralDelta[]) => {
                    liveMeta.currentLiveDeltas = next;
                    indexCoalescedLiveDeltas(liveDeltaIndexByKey, next);
                  },
                };
                // For a client that pages history: the oldest turn index whose content is
                // loaded, or null once the whole thread is. Set by the first replay, then moved
                // back only by history pages; later replays are resumes and keep it.
                let historyStartTurnIndex: number | null = null;
                let historyWindowInitialized = false;
                let initializedEvents = false;
                let lastProjection: OrchestrationV2ThreadProjection | null = null;
                // One merged entry per streamed message, thinking block or tool call, so a
                // build merges one delta per stream instead of one per animation frame.
                const liveDeltaIndexByKey = new Map<string, number>();
                const appendLiveDeltas = (deltas: ReadonlyArray<EphemeralDelta>) => {
                  for (const delta of deltas) {
                    appendCoalescedLiveDelta(
                      liveMeta.currentLiveDeltas,
                      liveDeltaIndexByKey,
                      delta,
                    );
                  }
                };
                let currentLastSeq = 0;
                let streamSeq = 0;
                liveThreadStreamCounts.set(
                  threadId,
                  (liveThreadStreamCounts.get(threadId) ?? 0) + 1,
                );

                const recordLiveState = () => {
                  if (!liveMeta.currentThread) {
                    return;
                  }
                  liveThreadStates.set(threadId, {
                    thread: liveMeta.currentThread,
                    turns: liveMeta.currentTurns,
                    events: incrementalProjection.getEvents(),
                    inFlight: liveMeta.currentInFlight,
                    liveDeltas: liveMeta.currentLiveDeltas,
                    lastSeq: currentLastSeq,
                  });
                };

                // Coalesce bursts of events and streamed frames, spaced by a multiple of the last
                // build time (scaled by concurrent active streams) so long threads stay responsive.
                const localStreamKey = `local:${platform.createSubscriptionId()}`;
                const syncLocalStreamingState = () => {
                  if (liveMeta.currentThread?.status === "running") {
                    activeStreamingStreams.add(localStreamKey);
                  } else {
                    activeStreamingStreams.delete(localStreamKey);
                  }
                };
                let pendingSnapshotTimer: ReturnType<typeof setTimeout> | null = null;
                let lastBuildFinishedAtMs = 0;
                let lastBuildDurationMs = 0;
                const scheduleProjectionSnapshot = () => {
                  recordLiveState();
                  syncLocalStreamingState();
                  if (pendingSnapshotTimer !== null) {
                    return;
                  }
                  const minGapMs = computeProjectionRebuildGapMs(
                    lastBuildDurationMs,
                    activeStreamingStreams.size,
                  );
                  const delayMs = Math.max(0, lastBuildFinishedAtMs + minGapMs - performance.now());
                  pendingSnapshotTimer = setTimeout(() => {
                    pendingSnapshotTimer = null;
                    emitProjectionSnapshot(false);
                  }, delayMs);
                };
                const cancelScheduledSnapshot = () => {
                  if (pendingSnapshotTimer !== null) {
                    clearTimeout(pendingSnapshotTimer);
                    pendingSnapshotTimer = null;
                  }
                };

                const emitProjectionSnapshot = (markSynchronized: boolean) => {
                  if (!liveMeta.currentThread) {
                    return;
                  }
                  cancelScheduledSnapshot();
                  syncLocalStreamingState();
                  recordLiveState();
                  const buildStartedAtMs = performance.now();
                  const projection = incrementalProjection.build({
                    thread: liveMeta.currentThread,
                    turns: liveMeta.currentTurns,
                    inFlight: liveMeta.currentInFlight,
                    liveDeltas: liveMeta.currentLiveDeltas,
                    projectRootPath: cachedProjectsById.get(liveMeta.currentThread.projectId)
                      ?.rootPath,
                    subagentChildren: subagentChildrenFor(liveMeta.currentThread.id),
                    historyStartTurnIndex,
                  });
                  const snapshotSequence = ++streamSeq;
                  liveThreadProjections.set(threadId, {
                    projection,
                    snapshotSequence: Math.max(
                      0,
                      Math.trunc(liveMeta.currentThread.lastSeq),
                      snapshotSequence,
                    ),
                  });
                  lastBuildFinishedAtMs = performance.now();
                  lastBuildDurationMs = lastBuildFinishedAtMs - buildStartedAtMs;
                  lastProjection = projection;
                  // Notify any open synthetic provider-native child panes watching this parent.
                  notifyNativeChildrenOfParent(threadId);
                  Queue.offerUnsafe(queue, {
                    kind: "snapshot",
                    snapshotSequence,
                    projection,
                    ...(acceptBoundedSnapshot
                      ? {
                          historyCursor: threadHistoryCursor(historyStartTurnIndex),
                          hasMoreHistory: historyStartTurnIndex !== null,
                        }
                      : {}),
                  });
                  if (markSynchronized) {
                    Queue.offerUnsafe(queue, { kind: "synchronized" });
                  }
                };

                // Loads the turns before the loaded window and returns their timeline rows, which
                // every later snapshot of this stream also carries.
                const loadEarlierHistory = async (
                  cursor: string,
                  loadAll: boolean,
                ): Promise<OrchestrationV2ThreadHistoryPage> => {
                  const requestedStart = parseThreadHistoryCursor(cursor);
                  const before = historyStartTurnIndex;
                  if (requestedStart === null || before === null || requestedStart !== before) {
                    return {
                      snapshotSequence: streamSeq,
                      items: [],
                      nextCursor: threadHistoryCursor(before),
                      hasMoreHistory: before !== null,
                    };
                  }
                  const page = await daemonClient.request<ThreadHistoryPageResult>(
                    "thread.history_page",
                    {
                      threadId,
                      beforeTurnIndex: before,
                      ...(loadAll ? {} : { turnCount: THREAD_HISTORY_PAGE_TURNS }),
                    },
                  );
                  // Another page may have landed while this one loaded.
                  if (historyStartTurnIndex !== before || !liveMeta.currentThread) {
                    return {
                      snapshotSequence: streamSeq,
                      items: [],
                      nextCursor: threadHistoryCursor(historyStartTurnIndex),
                      hasMoreHistory: historyStartTurnIndex !== null,
                    };
                  }
                  incrementalProjection.prependHistoryEvents(page.events);
                  historyStartTurnIndex = page.historyStartTurnIndex ?? null;
                  recordLiveState();
                  const shownItemIds = new Set(
                    (lastProjection?.visibleTurnItems ?? []).map((row) => String(row.sourceItemId)),
                  );
                  const projection = incrementalProjection.build({
                    thread: liveMeta.currentThread,
                    turns: liveMeta.currentTurns,
                    inFlight: liveMeta.currentInFlight,
                    liveDeltas: liveMeta.currentLiveDeltas,
                    projectRootPath:
                      cachedProjectsById.get(liveMeta.currentThread.projectId)?.rootPath ?? null,
                    subagentChildren: subagentChildrenFor(liveMeta.currentThread.id),
                    historyStartTurnIndex,
                  });
                  lastProjection = projection;
                  return {
                    snapshotSequence: streamSeq,
                    items: projection.visibleTurnItems.filter(
                      (row) => !shownItemIds.has(String(row.sourceItemId)),
                    ),
                    nextCursor: threadHistoryCursor(historyStartTurnIndex),
                    hasMoreHistory: historyStartTurnIndex !== null,
                    ...(projection.subagents.length > 0 ? { subagents: projection.subagents } : {}),
                  };
                };
                const unregisterHistoryLoader = acceptBoundedSnapshot
                  ? registerThreadHistoryLoader(
                      threadId,
                      loadEarlierHistory,
                      connection.httpBaseUrl,
                    )
                  : () => undefined;

                // Refresh this parent stream whenever one of its `app_owned` subagent children updates.
                const onChildSubagentChanged = () => {
                  if (liveMeta.currentThread) {
                    scheduleProjectionSnapshot();
                  }
                };
                let watchers = childSubagentWatchers.get(threadId);
                if (!watchers) {
                  watchers = new Set();
                  childSubagentWatchers.set(threadId, watchers);
                }
                watchers.add(onChildSubagentChanged);

                const unsubscribeThread = daemonClient.subscribeThread(
                  threadId,
                  {
                    onInitialSnapshot: (snapshot: ThreadSubscribeResult) => {
                      if (!historyWindowInitialized) {
                        historyWindowInitialized = true;
                        historyStartTurnIndex = snapshot.historyStartTurnIndex ?? null;
                      }
                      liveMeta.currentThread = snapshot.thread;
                      liveMeta.currentTurns = [...snapshot.turns];
                      if (!initializedEvents) {
                        initializedEvents = true;
                        incrementalProjection.reset(snapshot.events);
                      } else {
                        incrementalProjection.appendEvents(snapshot.events);
                      }
                      for (const rec of snapshot.events) {
                        if (rec.event.kind === "user_input_requested") {
                          recordUserInputPrompt(
                            threadId,
                            rec.event.request_id,
                            rec.event.message,
                            rec.event.requested_schema,
                          );
                        }
                      }
                      for (const pending of snapshot.inFlight.pendingUserInputs ?? []) {
                        recordUserInputPrompt(
                          threadId,
                          pending.id,
                          pending.message,
                          pending.requestedSchema,
                        );
                      }
                      liveMeta.currentInFlight = snapshot.inFlight;
                      liveMeta.setLiveDeltas([]);
                      currentLastSeq = Math.max(currentLastSeq, snapshot.lastReplayedSeq);
                      emitProjectionSnapshot(true);
                    },
                    onEvent: (seq: number, event: DurableEvent) => {
                      if (seq > currentLastSeq) {
                        currentLastSeq = seq;
                      }
                      const turnId = "turn_id" in event ? event.turn_id : null;
                      if (event.kind === "user_input_requested") {
                        recordUserInputPrompt(
                          threadId,
                          event.request_id,
                          event.message,
                          event.requested_schema,
                        );
                      }
                      incrementalProjection.appendEvent({
                        threadId,
                        seq,
                        turnId,
                        event,
                        createdAtMs: Date.now(),
                      });
                      applyDurableEventToLiveMetadata(event, liveMeta);
                      // Don't let the throttle delay a turn's completed/failed state; emitting
                      // also folds in anything still waiting on the scheduled snapshot.
                      if (isTerminalDurableEvent(event)) {
                        emitProjectionSnapshot(false);
                      } else {
                        scheduleProjectionSnapshot();
                      }
                    },
                    onDeltas: (deltas: ReadonlyArray<EphemeralDelta>) => {
                      if (deltas.length === 0) {
                        return;
                      }
                      // A background task set replaces the last one; it is state, not a stream.
                      const streamed: EphemeralDelta[] = [];
                      for (const delta of deltas) {
                        if (delta.kind === "background_tasks_changed") {
                          const { backgroundTasks: _previous, ...rest } = liveMeta.currentInFlight;
                          liveMeta.currentInFlight =
                            delta.tasks.length > 0
                              ? { ...rest, backgroundTasks: delta.tasks }
                              : rest;
                        } else {
                          streamed.push(delta);
                        }
                      }
                      appendLiveDeltas(streamed);
                      scheduleProjectionSnapshot();
                    },
                    onError: (err) => {
                      Queue.failCauseUnsafe(queue, Cause.fail(err));
                    },
                  },
                  acceptBoundedSnapshot ? { tailTurns: THREAD_HISTORY_PAGE_TURNS } : {},
                );
                return () => {
                  cancelScheduledSnapshot();
                  activeStreamingStreams.delete(localStreamKey);
                  unregisterHistoryLoader();
                  const existingWatchers = childSubagentWatchers.get(threadId);
                  existingWatchers?.delete(onChildSubagentChanged);
                  if (existingWatchers && existingWatchers.size === 0) {
                    childSubagentWatchers.delete(threadId);
                  }
                  const remaining = (liveThreadStreamCounts.get(threadId) ?? 1) - 1;
                  if (remaining <= 0) {
                    liveThreadStreamCounts.delete(threadId);
                    liveThreadProjections.delete(threadId);
                    liveThreadStates.delete(threadId);
                    liveUserInputPrompts.delete(threadId);
                    // Let any open native child panes switch to a direct parent push subscription.
                    notifyNativeChildrenOfParent(threadId);
                  } else {
                    liveThreadStreamCounts.set(threadId, remaining);
                  }
                  unsubscribeThread();
                };
              }),
              (cleanup) => Effect.sync(cleanup),
            ),
          );
        };

        const loadThreadDataForItem = async (threadId: string): Promise<LiveThreadState | null> => {
          const live = liveThreadStates.get(threadId);
          if (live) {
            return live;
          }
          let threadRes: ThreadGetResult;
          try {
            threadRes = await daemonClient.request<ThreadGetResult>("thread.get", {
              threadId,
            });
          } catch (error) {
            if (error instanceof DaemonRpcError && error.code === "not_found") {
              return null;
            }
            throw error;
          }
          let subRes: ThreadSubscribeResult | null = null;
          try {
            subRes = await daemonClient.request<ThreadSubscribeResult>("thread.subscribe", {
              threadId,
              afterSeq: 0,
            });
          } catch {
            subRes = null;
          } finally {
            if (
              subRes !== null &&
              !liveThreadStreamCounts.has(threadId) &&
              !liveCommandOutputCounts.has(threadId)
            ) {
              await daemonClient.request("thread.unsubscribe", { threadId }).catch(() => undefined);
            }
          }
          const sourceThread = subRes?.thread ?? threadRes.thread;
          return {
            thread: sourceThread,
            turns: subRes?.turns ?? threadRes.turns,
            events: subRes?.events ?? [],
            inFlight: subRes?.inFlight ?? {
              messages: [],
              pendingApprovals: threadRes.pendingApprovals,
              ...(threadRes.pendingUserInputs !== undefined
                ? { pendingUserInputs: threadRes.pendingUserInputs }
                : {}),
            },
            liveDeltas: [],
            lastSeq: subRes?.lastReplayedSeq ?? sourceThread.lastSeq,
          };
        };

        const getTurnItem = async (
          input: OrchestrationV2GetTurnItemInput,
        ): Promise<OrchestrationV2GetTurnItemResult> => {
          const state = await loadThreadDataForItem(input.threadId);
          if (!state) {
            return { item: null };
          }
          const projection = buildThreadProjectionWithClipping(
            {
              thread: state.thread,
              turns: state.turns,
              events: state.events,
              inFlight: state.inFlight,
              liveDeltas: state.liveDeltas,
              projectRootPath: cachedProjectsById.get(state.thread.projectId)?.rootPath,
              subagentChildren: subagentChildrenFor(state.thread.id),
            },
            false,
          );
          const item = projection.turnItems.find((entry) => entry.id === input.itemId) ?? null;
          if (!item) {
            return { item: null };
          }
          // An image-bearing call is a `dynamic_tool` item whose text can still be spilled.
          if (
            (item.type === "command_execution" || item.type === "dynamic_tool") &&
            input.itemId.startsWith("item-tool-")
          ) {
            const callId = input.itemId.slice("item-tool-".length);
            const hasSpilled = state.events.some(
              (record) =>
                (record.event.kind === "tool_call_updated" ||
                  record.event.kind === "tool_call_finished") &&
                record.event.call_id === callId &&
                isSpilledBlobPayload(record.event.output, record.event.raw_output),
            );
            if (hasSpilled) {
              const resolved = await daemonClient.request<ThreadToolOutputResult>(
                "thread.tool_output",
                { threadId: input.threadId, callId },
              );
              if (resolved.found) {
                const fullText = extractRawOutputText(resolved.output, resolved.rawOutput);
                if (fullText.length > 0) {
                  const cappedText = capFullTurnItemOutput(fullText);
                  return {
                    item:
                      item.type === "dynamic_tool"
                        ? { ...item, output: replaceToolOutputText(item.output, cappedText) }
                        : { ...item, output: cappedText },
                  };
                }
              }
            }
          }
          return { item };
        };

        const supportsPeerLinks =
          connection.descriptor?.capabilities.kingsCodePeerLinkProtocol === 1;
        const runPeerRpc = <A>(
          method: string,
          payload: unknown,
          convert: (reply: A) => unknown = (reply) => reply,
        ) =>
          Effect.tryPromise({
            try: async () => convert(await daemonClient.request<A>(method, payload)),
            catch: (error) => mapPeerRpcError(method, error),
          });

        const subscribePeerThread = (input: PeerLinkThreadInput) =>
          Stream.callback<OrchestrationV2ThreadStreamItem, Error>((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                const method = WS_METHODS.peerLinksSubscribeThread;
                const subscriptionId = platform.createSubscriptionId();
                const params = { subscriptionId };
                const fold = createIncrementalThreadProjection();
                let live: Parameters<typeof applyDurableEventToLiveMetadata>[1] | null = null;
                let historyStartTurnIndex: number | null = null;
                let snapshotSequence = 0;
                let lastSeenSequence = 0;
                const deltaIndex = new Map<string, number>();
                const peerStreamKey = `peer:${subscriptionId}`;
                let timer: ReturnType<typeof setTimeout> | undefined;
                let lastBuildFinishedAtMs = 0;
                let lastBuildDurationMs = 0;
                let closed = false;
                let disconnected = false;
                const cancelTimer = () => {
                  if (timer !== undefined) {
                    clearTimeout(timer);
                    timer = undefined;
                  }
                };
                const syncPeerStreamingState = () => {
                  if (!closed && live?.currentThread?.status === "running") {
                    activeStreamingStreams.add(peerStreamKey);
                  } else {
                    activeStreamingStreams.delete(peerStreamKey);
                  }
                };
                const emit = () => {
                  cancelTimer();
                  if (closed || !live?.currentThread) return;
                  const buildStartedAtMs = performance.now();
                  const projection = fold.build({
                    thread: live.currentThread,
                    turns: live.currentTurns,
                    inFlight: live.currentInFlight,
                    liveDeltas: live.currentLiveDeltas,
                    historyStartTurnIndex,
                  });
                  lastBuildFinishedAtMs = performance.now();
                  lastBuildDurationMs = lastBuildFinishedAtMs - buildStartedAtMs;
                  syncPeerStreamingState();
                  Queue.offerUnsafe(queue, {
                    kind: "snapshot",
                    // A bounded window keeps the same revision while its live contents change.
                    // This lets the linked-thread reducer retain older pages it already loaded.
                    snapshotSequence,
                    historyCursor: threadHistoryCursor(historyStartTurnIndex),
                    hasMoreHistory: historyStartTurnIndex !== null,
                    projection,
                  });
                };
                const scheduleEmit = () => {
                  syncPeerStreamingState();
                  if (timer !== undefined) return;
                  const minGapMs = computeProjectionRebuildGapMs(
                    lastBuildDurationMs,
                    activeStreamingStreams.size,
                  );
                  const delayMs = Math.max(0, lastBuildFinishedAtMs + minGapMs - performance.now());
                  timer = setTimeout(() => {
                    timer = undefined;
                    emit();
                  }, delayMs);
                };
                const seed = (snapshot: ThreadSubscribeResult) => {
                  const isInitial = live === null;
                  const nextBoundary = snapshot.historyStartTurnIndex ?? null;
                  if (isInitial || nextBoundary !== historyStartTurnIndex) {
                    snapshotSequence = snapshot.lastReplayedSeq;
                  }
                  historyStartTurnIndex = nextBoundary;
                  lastSeenSequence = snapshot.lastReplayedSeq;
                  fold.reset(snapshot.events);
                  live = {
                    currentThread: snapshot.thread,
                    currentTurns: [...snapshot.turns],
                    currentInFlight: snapshot.inFlight,
                    currentLiveDeltas: [],
                    setLiveDeltas(next) {
                      this.currentLiveDeltas = next;
                      indexCoalescedLiveDeltas(deltaIndex, next);
                    },
                  };
                  deltaIndex.clear();
                  emit();
                  if (isInitial) Queue.offerUnsafe(queue, { kind: "synchronized" });
                };
                const fail = (error: Error) => {
                  if (closed) return;
                  closed = true;
                  cancelTimer();
                  activeStreamingStreams.delete(peerStreamKey);
                  Queue.failCauseUnsafe(queue, Cause.fail(error));
                };
                const apply = (event: PeerThreadTopicEvent) => {
                  if (closed) return;
                  if (event.kind === "error") {
                    const { reason, label, message } = asConfigRecord(event.error);
                    const decoded = decodePeerThreadError({
                      _tag: "PeerLinkThreadReadError",
                      reason,
                      label,
                      message,
                    });
                    fail(Option.getOrElse(decoded, peerThreadUnavailable));
                    return;
                  }
                  if (event.kind === "snapshot") {
                    seed(event.snapshot);
                    return;
                  }
                  if (!live) return;
                  let flushImmediately = false;
                  if (event.kind === "durable") {
                    if (event.record.seq <= lastSeenSequence) return;
                    lastSeenSequence = event.record.seq;
                    const previousStatus = live.currentThread?.status;
                    fold.appendEvent(event.record);
                    applyDurableEventToLiveMetadata(event.record.event, live);
                    flushImmediately =
                      isTerminalDurableEvent(event.record.event) ||
                      (previousStatus === "running" && live.currentThread?.status !== "running");
                  } else if (event.kind === "delta") {
                    if (event.delta.kind === "background_tasks_changed") {
                      live.currentInFlight = {
                        ...live.currentInFlight,
                        backgroundTasks: event.delta.tasks,
                      };
                    } else {
                      appendCoalescedLiveDelta(live.currentLiveDeltas, deltaIndex, event.delta);
                    }
                  }
                  if (flushImmediately) {
                    emit();
                  } else {
                    scheduleEmit();
                  }
                };
                // Topic pushes can land in the same socket tick as the response.
                const buffered: PeerThreadTopicEvent[] = [];
                const unlisten = daemonClient.subscribeTopic(
                  `peer-thread:${subscriptionId}`,
                  (raw) => {
                    if (closed || disconnected) return;
                    const event = raw as PeerThreadTopicEvent;
                    if (live === null) buffered.push(event);
                    else apply(event);
                  },
                );
                let wasConnected = false;
                const unlistenState = daemonClient.onConnectionStateChange?.((state) => {
                  if (state === "connected") wasConnected = true;
                  else if (wasConnected) {
                    disconnected = true;
                    fail(peerThreadUnavailable());
                  }
                });
                const opening = daemonClient.request<{ snapshot: ThreadSubscribeResult }>(method, {
                  ...input,
                  ...params,
                });
                void opening
                  .then(({ snapshot }) => {
                    if (closed || disconnected) return;
                    seed(snapshot);
                    for (const event of buffered.splice(0)) apply(event);
                  })
                  .catch((error) => {
                    if (!closed) fail(mapPeerRpcError(method, error));
                  });
                return () => {
                  closed = true;
                  cancelTimer();
                  activeStreamingStreams.delete(peerStreamKey);
                  buffered.length = 0;
                  unlisten();
                  unlistenState?.();
                  const unsubscribe = () =>
                    disconnected
                      ? undefined
                      : daemonClient.request("peerLinks.unsubscribeThread", params);
                  // A connected daemon can cancel an opening topic immediately. If the socket
                  // was still opening, wait for the reply so cancel cannot overtake subscribe.
                  const cleanup = wasConnected
                    ? unsubscribe()
                    : opening.then(unsubscribe, () => undefined);
                  void cleanup?.catch(() => undefined);
                };
              }),
              (cleanup) => Effect.sync(cleanup),
            ),
          );

        const createCommandOutputStream = (
          input: OrchestrationV2SubscribeCommandOutputInput,
        ): Stream.Stream<OrchestrationV2CommandOutputFrame, Error> =>
          Stream.callback<OrchestrationV2CommandOutputFrame, Error>((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                const { threadId, itemId } = input;
                const callId = itemId.startsWith("item-tool-")
                  ? itemId.slice("item-tool-".length)
                  : itemId;
                liveCommandOutputCounts.set(
                  threadId,
                  (liveCommandOutputCounts.get(threadId) ?? 0) + 1,
                );

                let closed = false;
                let initialized = false;
                let settled = false;
                let lastSeenSeq = 0;
                let currentFullOutput = "";
                let currentBoundedOutput = "";
                let currentTruncated = false;
                let toolFound = false;
                let toolTurnId: string | null = null;
                let lastSpilled = false;
                let resolvingGeneration = 0;

                const finishStream = () => {
                  if (closed) {
                    return;
                  }
                  closed = true;
                  Queue.endUnsafe(queue);
                };

                const emitFrame = (frame: OrchestrationV2CommandOutputFrame) => {
                  if (closed) {
                    return;
                  }
                  Queue.offerUnsafe(queue, frame);
                  if (!frame.running) {
                    finishStream();
                  }
                };

                const applyDurableRecord = (rec: ThreadEventRecord): boolean | null => {
                  if (rec.seq <= lastSeenSeq) {
                    return null;
                  }
                  lastSeenSeq = rec.seq;
                  const evt = rec.event;
                  if (evt.kind === "tool_call_started" && evt.call_id === callId) {
                    toolFound = true;
                    toolTurnId = evt.turn_id;
                    return true;
                  }
                  if (
                    (evt.kind === "tool_call_updated" || evt.kind === "tool_call_finished") &&
                    evt.call_id === callId
                  ) {
                    toolFound = true;
                    toolTurnId = evt.turn_id;
                    const nextText = extractRawOutputText(evt.output, evt.raw_output);
                    if (nextText.length > 0) {
                      currentFullOutput = nextText;
                      lastSpilled = isSpilledBlobPayload(evt.output, evt.raw_output);
                    }
                    return evt.kind !== "tool_call_finished";
                  }
                  if (
                    toolTurnId !== null &&
                    (evt.kind === "turn_completed" ||
                      evt.kind === "turn_interrupted" ||
                      evt.kind === "turn_failed") &&
                    evt.turn_id === toolTurnId
                  ) {
                    return false;
                  }
                  return null;
                };

                const foldInitialState = (
                  events: ReadonlyArray<ThreadEventRecord>,
                  liveDeltas: ReadonlyArray<EphemeralDelta>,
                  threadStatus: DaemonThread["status"] | undefined,
                ): boolean => {
                  let isRunning = true;
                  const sorted = isNonDecreasingBySeq(events)
                    ? events
                    : [...events].sort((a, b) => a.seq - b.seq);
                  for (const rec of sorted) {
                    const nextRunning = applyDurableRecord(rec);
                    if (nextRunning !== null) {
                      isRunning = nextRunning;
                    }
                  }
                  if (isRunning) {
                    for (const delta of liveDeltas) {
                      if (delta.kind === "tool_output_delta" && delta.call_id === callId) {
                        currentFullOutput += delta.chunk;
                        lastSpilled = false;
                      }
                    }
                  }
                  if (
                    !toolFound &&
                    threadStatus !== "running" &&
                    threadStatus !== "waiting_approval"
                  ) {
                    isRunning = false;
                  }
                  return isRunning;
                };

                const emitInitial = async (initialRunning: boolean) => {
                  let pendingRunning = initialRunning;
                  if (lastSpilled) {
                    const gen = ++resolvingGeneration;
                    try {
                      const resolved = await daemonClient.request<ThreadToolOutputResult>(
                        "thread.tool_output",
                        { threadId, callId },
                      );
                      if (closed || gen !== resolvingGeneration) {
                        return;
                      }
                      if (resolved.found) {
                        const resolvedText = extractRawOutputText(
                          resolved.output,
                          resolved.rawOutput,
                        );
                        if (resolvedText.length > 0 && !settled) {
                          currentFullOutput = resolvedText;
                          lastSpilled = false;
                        }
                      }
                    } catch {
                      if (closed || gen !== resolvingGeneration) {
                        return;
                      }
                    }
                    pendingRunning = !settled;
                  }
                  if (closed || initialized) {
                    return;
                  }
                  initialized = true;
                  settled = !pendingRunning;
                  const bounded = boundCommandOutputTail(currentFullOutput);
                  currentBoundedOutput = bounded.text;
                  currentTruncated = bounded.truncated;
                  if (bounded.truncated) {
                    currentFullOutput = bounded.text;
                  }
                  emitFrame({
                    kind: "replace",
                    text: bounded.text,
                    truncated: bounded.truncated,
                    running: pendingRunning,
                  });
                };

                const applyTextUpdate = (nextText: string, nextRunning: boolean) => {
                  if (closed || settled) {
                    return;
                  }
                  const canAppend =
                    !currentTruncated &&
                    nextText.length >= currentFullOutput.length &&
                    nextText.startsWith(currentFullOutput);
                  const deltaText = canAppend ? nextText.slice(currentFullOutput.length) : "";
                  const bounded = boundCommandOutputTail(nextText);
                  const becameSettled = !nextRunning;
                  if (becameSettled) {
                    settled = true;
                  }
                  if (canAppend && !bounded.truncated && deltaText.length > 0) {
                    currentFullOutput = nextText;
                    currentBoundedOutput = bounded.text;
                    emitFrame({
                      kind: "append",
                      text: deltaText,
                      truncated: false,
                      running: nextRunning,
                    });
                    return;
                  }
                  if (
                    nextText === currentFullOutput &&
                    bounded.text === currentBoundedOutput &&
                    !becameSettled
                  ) {
                    return;
                  }
                  currentFullOutput = bounded.truncated ? bounded.text : nextText;
                  currentBoundedOutput = bounded.text;
                  currentTruncated = currentTruncated || bounded.truncated;
                  if (deltaText.length === 0 && canAppend && !bounded.truncated && becameSettled) {
                    emitFrame({
                      kind: "append",
                      text: "",
                      truncated: false,
                      running: false,
                    });
                    return;
                  }
                  emitFrame({
                    kind: "replace",
                    text: bounded.text,
                    truncated: currentTruncated,
                    running: nextRunning,
                  });
                };

                // Seed from live thread state if already subscribed so recent events/deltas aren't missed.
                const existingLiveState = liveThreadStates.get(threadId);
                let seededFromLiveState = false;
                if (existingLiveState) {
                  seededFromLiveState = true;
                  const initialRunning = foldInitialState(
                    existingLiveState.events,
                    existingLiveState.liveDeltas,
                    existingLiveState.thread.status,
                  );
                  if (!initialRunning) {
                    settled = true;
                  }
                  void emitInitial(initialRunning);
                }

                const unsubscribeThread = daemonClient.subscribeThread(
                  threadId,
                  {
                    onInitialSnapshot: (snapshot: ThreadSubscribeResult) => {
                      if (closed) {
                        return;
                      }
                      if (!seededFromLiveState && !initialized) {
                        const initialRunning = foldInitialState(
                          snapshot.events,
                          [],
                          snapshot.thread.status,
                        );
                        if (!initialRunning) {
                          settled = true;
                        }
                        void emitInitial(initialRunning);
                        return;
                      }
                      const sorted = isNonDecreasingBySeq(snapshot.events)
                        ? snapshot.events
                        : [...snapshot.events].sort((a, b) => a.seq - b.seq);
                      let nextRunning = !settled;
                      let sawRelevant = false;
                      const prevText = currentFullOutput;
                      for (const rec of sorted) {
                        const res = applyDurableRecord(rec);
                        if (res !== null) {
                          sawRelevant = true;
                          nextRunning = res;
                        }
                      }
                      if (
                        sawRelevant ||
                        currentFullOutput !== prevText ||
                        !nextRunning !== settled
                      ) {
                        if (initialized) {
                          applyTextUpdate(currentFullOutput, nextRunning);
                        } else if (!nextRunning) {
                          settled = true;
                        }
                      }
                    },
                    onEvent: (seq: number, event: DurableEvent) => {
                      if (closed || seq <= lastSeenSeq) {
                        return;
                      }
                      lastSeenSeq = seq;
                      if (
                        (event.kind === "tool_call_updated" ||
                          event.kind === "tool_call_finished") &&
                        event.call_id === callId
                      ) {
                        toolFound = true;
                        toolTurnId = event.turn_id;
                        const nextRunning = event.kind !== "tool_call_finished";
                        if (isSpilledBlobPayload(event.output, event.raw_output)) {
                          lastSpilled = true;
                          const gen = ++resolvingGeneration;
                          void daemonClient
                            .request<ThreadToolOutputResult>("thread.tool_output", {
                              threadId,
                              callId,
                            })
                            .then((resolved) => {
                              if (closed || gen !== resolvingGeneration) {
                                return;
                              }
                              const resolvedText = resolved.found
                                ? extractRawOutputText(resolved.output, resolved.rawOutput)
                                : "";
                              const finalText =
                                resolvedText.length > 0
                                  ? resolvedText
                                  : extractRawOutputText(event.output, event.raw_output) ||
                                    currentFullOutput;
                              lastSpilled = false;
                              if (initialized) {
                                applyTextUpdate(finalText, nextRunning);
                              } else {
                                currentFullOutput = finalText;
                                if (!nextRunning) {
                                  settled = true;
                                }
                              }
                            })
                            .catch(() => {
                              if (closed || gen !== resolvingGeneration) {
                                return;
                              }
                              const fallback =
                                extractRawOutputText(event.output, event.raw_output) ||
                                currentFullOutput;
                              if (initialized) {
                                applyTextUpdate(fallback, nextRunning);
                              } else if (!nextRunning) {
                                settled = true;
                              }
                            });
                          return;
                        }
                        const nextText = extractRawOutputText(event.output, event.raw_output);
                        const targetText = nextText.length > 0 ? nextText : currentFullOutput;
                        lastSpilled = false;
                        if (initialized) {
                          applyTextUpdate(targetText, nextRunning);
                        } else {
                          currentFullOutput = targetText;
                          if (!nextRunning) {
                            settled = true;
                          }
                        }
                      } else if (event.kind === "tool_call_started" && event.call_id === callId) {
                        toolFound = true;
                        toolTurnId = event.turn_id;
                      } else if (
                        toolTurnId !== null &&
                        (event.kind === "turn_completed" ||
                          event.kind === "turn_interrupted" ||
                          event.kind === "turn_failed") &&
                        event.turn_id === toolTurnId
                      ) {
                        if (initialized && !settled) {
                          applyTextUpdate(currentFullOutput, false);
                        } else {
                          settled = true;
                        }
                      }
                    },
                    onDeltas: (deltas: ReadonlyArray<EphemeralDelta>) => {
                      if (closed || settled) {
                        return;
                      }
                      for (const delta of deltas) {
                        if (
                          delta.kind === "tool_output_delta" &&
                          delta.call_id === callId &&
                          delta.chunk.length > 0
                        ) {
                          lastSpilled = false;
                          const nextText = currentFullOutput + delta.chunk;
                          if (initialized) {
                            applyTextUpdate(nextText, true);
                          } else {
                            currentFullOutput = nextText;
                          }
                        }
                      }
                    },
                    onError: (err) => {
                      if (!closed) {
                        closed = true;
                        Queue.failCauseUnsafe(queue, Cause.fail(err));
                      }
                    },
                  },
                  { liveOnlyIfInitialized: seededFromLiveState },
                );

                return () => {
                  closed = true;
                  const remaining = (liveCommandOutputCounts.get(threadId) ?? 1) - 1;
                  if (remaining <= 0) {
                    liveCommandOutputCounts.delete(threadId);
                  } else {
                    liveCommandOutputCounts.set(threadId, remaining);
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
            if (
              subRes !== null &&
              !liveThreadStreamCounts.has(threadId) &&
              !liveCommandOutputCounts.has(threadId)
            ) {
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

        const subscribeServerConfig = (): Stream.Stream<ServerConfigStreamEvent> =>
          Stream.callback<ServerConfigStreamEvent>((queue) =>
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

        const automationClient: AutomationDaemonClient = {
          request: (method, params) => daemonClient.request(method, params),
          subscribeTopic: (topic, listener) => daemonClient.subscribeTopic(topic, listener),
          ...(typeof daemonClient.onConnectionStateChange === "function"
            ? {
                onConnectionStateChange: (
                  listener: (state: "connected" | "connecting" | "disconnected") => void,
                ) => daemonClient.onConnectionStateChange(listener),
              }
            : {}),
        };

        const invokeRpcMethod = (method: string, payload: unknown): unknown => {
          if (KINGSCODE_PULL_REQUEST_METHODS.has(method)) {
            return Effect.tryPromise({
              try: () => pullRequests.invoke(method, payload),
              catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
            });
          }
          if (AUTOMATION_RPC_METHODS.includes(method)) {
            return invokeAutomationRpc(automationClient, method, payload);
          }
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
            const { threadId, acceptBoundedSnapshot } = payload as {
              readonly threadId: string;
              readonly acceptBoundedSnapshot?: boolean;
            };
            return createThreadStream(threadId, acceptBoundedSnapshot === true);
          }
          if (method === ORCHESTRATION_V2_WS_METHODS.subscribeCommandOutput) {
            return createCommandOutputStream(payload as OrchestrationV2SubscribeCommandOutputInput);
          }
          if (method === ORCHESTRATION_V2_WS_METHODS.subscribePromptSuggestion) {
            const { threadId } = payload as { readonly threadId: string };
            return createPromptSuggestionStream(threadId);
          }
          if (method === WS_METHODS.providerAuthSubscribe) {
            return signIn.subscribe(payload as ProviderSetupInput);
          }
          if (method === WS_METHODS.providerInstallSubscribe) {
            return installs.subscribe(payload as ProviderSetupInput);
          }

          switch (method) {
            case WS_METHODS.peerLinksList:
              return supportsPeerLinks
                ? runPeerRpc(method, payload ?? {}, decodePeerLinks)
                : Effect.succeed({ links: [] });
            case WS_METHODS.peerLinksNames:
              return supportsPeerLinks
                ? runPeerRpc(method, payload ?? {})
                : Effect.succeed({ links: [] });
            case WS_METHODS.peerLinksLink:
              return supportsPeerLinks
                ? runPeerRpc(method, payload, decodePeerLink)
                : answerUnsupportedRpc(method);
            case WS_METHODS.peerLinksUnlink:
              return supportsPeerLinks ? runPeerRpc(method, payload) : answerUnsupportedRpc(method);
            case WS_METHODS.peerLinksPairClient:
            case WS_METHODS.peerLinksPairLink:
              return supportsPeerLinks
                ? runPeerRpc(method, payload, decodePeerPairing)
                : answerUnsupportedRpc(method);
            case WS_METHODS.peerLinksAnswerRequest:
              return supportsPeerLinks
                ? runPeerRpc(method, payload, () => undefined)
                : answerUnsupportedRpc(method);
            case WS_METHODS.peerLinksSubscribeThread:
              return supportsPeerLinks
                ? subscribePeerThread(payload as PeerLinkThreadInput)
                : Stream.fail(
                    new PeerLinkThreadReadError({
                      reason: "disabled",
                      label: null,
                      message: "Linked threads are unavailable on this daemon.",
                    }),
                  );
            case WS_METHODS.peerLinksThreadHistoryPage:
              return supportsPeerLinks
                ? runPeerRpc(
                    method,
                    payload,
                    (page: PeerThreadHistoryReply): OrchestrationV2ThreadHistoryPage => {
                      const projection = buildThreadProjection(page);
                      const nextCursor = threadHistoryCursor(page.historyStartTurnIndex ?? null);
                      return {
                        snapshotSequence: page.snapshotSequence,
                        items: projection.visibleTurnItems,
                        nextCursor,
                        hasMoreHistory: nextCursor !== null,
                        ...(projection.subagents.length > 0
                          ? { subagents: projection.subagents }
                          : {}),
                      };
                    },
                  )
                : answerUnsupportedRpc(method);
            case WS_METHODS.peerLinksThreadItem:
              return supportsPeerLinks
                ? runPeerRpc(
                    method,
                    payload,
                    ({
                      snapshot,
                      toolOutput,
                    }: PeerThreadItemReply): OrchestrationV2GetTurnItemResult => {
                      const { itemId } = payload as PeerLinkThreadItemInput;
                      const projection = buildThreadProjectionWithClipping(snapshot, false);
                      const item =
                        projection.turnItems.find((entry) => entry.id === itemId) ?? null;
                      if (
                        toolOutput?.found &&
                        item &&
                        (item.type === "command_execution" || item.type === "dynamic_tool")
                      ) {
                        const fullText = extractRawOutputText(
                          toolOutput.output,
                          toolOutput.rawOutput,
                        );
                        if (fullText.length > 0) {
                          const text = capFullTurnItemOutput(fullText);
                          return {
                            item:
                              item.type === "dynamic_tool"
                                ? { ...item, output: replaceToolOutputText(item.output, text) }
                                : { ...item, output: text },
                          };
                        }
                      }
                      return { item };
                    },
                  )
                : answerUnsupportedRpc(method);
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
                      }).pipe(
                        Effect.andThen(refreshManagedVersions),
                        Effect.andThen(() => refreshSkills()),
                      )
                    : refreshSkills(cwd);
                }),
                Effect.map(() => {
                  publishServerConfig();
                  return { providers: latestServerConfig.providers };
                }),
              );
            }
            case WS_METHODS.serverRunStorageCleanup:
              return runDaemonRpc<StorageCleanupReport>("storage.cleanup_run", {}).pipe(
                Effect.tap((report) =>
                  Effect.sync(() => {
                    for (const listener of storageReportListeners) listener(report);
                  }),
                ),
              );
            case WS_METHODS.serverGetStorageCleanupReport:
              return Stream.callback<StorageCleanupReport | null, Error>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    const listener = (report: StorageCleanupReport) =>
                      Queue.offerUnsafe(queue, report);
                    storageReportListeners.add(listener);
                    void daemonClient
                      .request<StorageCleanupReport | null>("storage.cleanup_report", {})
                      .then((report) => Queue.offerUnsafe(queue, report))
                      .catch(() => Queue.offerUnsafe(queue, null));
                    return listener;
                  }),
                  (listener) => Effect.sync(() => storageReportListeners.delete(listener)),
                ),
              );
            case WS_METHODS.serverGetHostResources:
              return runDaemonRpc<DaemonSystemHostResourcesResult>("system.host_resources").pipe(
                Effect.map((res): HostResourcesSnapshot => ({
                  sampledAt: res.sampledAtMs,
                  cpuUtilization: res.cpuUtilization,
                  cpuCount: res.cpuCount,
                  availableMemoryBytes: res.availableMemoryBytes,
                  totalMemoryBytes: res.totalMemoryBytes,
                  disk: res.disk,
                })),
              );
            case WS_METHODS.serverGetComputerUseStatus:
              return runDaemonRpc<DaemonComputerUseStatus>("computer.status");
            case WS_METHODS.serverRequestComputerUsePermission:
              return runDaemonRpc<DaemonComputerUseStatus>(
                "computer.request_permission",
                payload as ComputerUseRequestPermissionInput,
              );
            case WS_METHODS.serverRevokeComputerUseApproval:
              return runDaemonRpc<DaemonComputerUseStatus>(
                "computer.revoke",
                payload as ComputerUseRevokeParams,
              );
            case WS_METHODS.serverStopComputerUse:
              return runDaemonRpc<DaemonComputerUseStatus>("computer.stop", {});
            case WS_METHODS.serverGetLingoqlStatus:
              return runDaemonRpc<DaemonLingoqlStatus>("lingoql.status");
            case WS_METHODS.serverConnectLingoql:
              return runDaemonRpc<DaemonLingoqlStatus>(
                "lingoql.connect",
                payload as LingoqlConnectInput,
              ).pipe(
                Effect.mapError((error) => new LingoqlConnectionError({ message: error.message })),
              );
            case WS_METHODS.serverDisconnectLingoql:
              return runDaemonRpc<DaemonLingoqlStatus>("lingoql.disconnect").pipe(
                Effect.mapError((error) => new LingoqlConnectionError({ message: error.message })),
              );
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
              const { patch, providerInstanceMutation: requestedMutation } = (payload ?? {}) as {
                readonly patch?: ServerSettingsPatch;
                readonly providerInstanceMutation?: ProviderInstanceMutation;
              };
              // A managed ChatGPT account gets its own CODEX_HOME under the data directory.
              const providerInstanceMutation = requestedMutation
                ? withManagedCodexHome(requestedMutation, cachedInfo.dataDir)
                : undefined;
              // The daemon's ACP agent list owns provider instances, apart from the UI overlay
              // kept with the other local settings.
              const {
                providerInstances: _providerInstances,
                outboundNotifications: requestedOutboundNotifications,
                ...otherSettings
              } = patch ?? {};
              const providerOverlays = (() => {
                if (!providerInstanceMutation) return cachedServerSettings.providerInstances;
                const { [providerInstanceMutation.instanceId]: _replaced, ...others } =
                  cachedServerSettings.providerInstances;
                return (
                  providerInstanceMutation.operation === "remove"
                    ? others
                    : {
                        ...others,
                        [providerInstanceMutation.instanceId]: providerInstanceOverlay(
                          providerInstanceMutation.instance,
                        ),
                      }
                ) as ServerSettings["providerInstances"];
              })();
              const saveAgents = providerInstanceMutation
                ? Effect.try({
                    try: () =>
                      applyProviderInstanceMutationToAgents(
                        selectConfiguredAgents(cachedAppSettings, cachedEnvHealth),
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
                        return agent
                          ? JSON.stringify([agent.command, agent.args, agent.env])
                          : null;
                      };
                      // A probe of a removed or replaced command, or one run with other
                      // variables (such as another CODEX_HOME), describes a different agent.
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
              // The daemon creates worktrees under its own `worktreesDir`; "Worktree location"
              // in Settings → Worktrees sets it.
              const nextWorktreesDir =
                typeof otherSettings.worktreesDirectory === "string"
                  ? otherSettings.worktreesDirectory.trim() || null
                  : undefined;
              const saveAppSettings = Effect.suspend(() => {
                const updatesWorktrees =
                  nextWorktreesDir !== undefined &&
                  nextWorktreesDir !== (cachedAppSettings.worktreesDir ?? null);
                if (!updatesWorktrees && requestedOutboundNotifications === undefined) {
                  return Effect.void;
                }
                return runDaemonRpc<SystemSettingsSetResult>("system.settings_set", {
                  settings: {
                    ...cachedAppSettings,
                    ...(updatesWorktrees ? { worktreesDir: nextWorktreesDir } : {}),
                    ...(requestedOutboundNotifications === undefined
                      ? {}
                      : { outboundNotifications: requestedOutboundNotifications }),
                  },
                }).pipe(
                  Effect.tap((saved) =>
                    Effect.sync(() => {
                      cachedAppSettings = saved.settings;
                    }),
                  ),
                );
              });
              // Saved before the cache changes, so a failed save leaves the UI on the old values.
              return saveAgents.pipe(
                Effect.andThen(saveAppSettings),
                Effect.andThen(() => {
                  // Merged like the T3 server does, so per-project overrides, `null` removals and
                  // model favorites / hidden / order changes are applied rather than overwritten.
                  const nextServerSettings: ServerSettings = {
                    ...applyServerSettingsPatch(
                      cachedServerSettings,
                      otherSettings as ServerSettingsPatch,
                    ),
                    providerInstances: providerOverlays,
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
                    // The daemon runs one setup script per project, so actions marked "run on
                    // worktree creation" are folded into it.
                    Effect.tap(() =>
                      patchTouchesProjectScripts(patch)
                        ? Effect.promise(() => syncProjectSetupScripts(nextServerSettings))
                        : Effect.void,
                    ),
                    Effect.as(nextServerSettings),
                  );
                }),
                Effect.flatMap((nextServerSettings) => {
                  const checksTurnedOn =
                    nextServerSettings.enableProviderUpdateChecks &&
                    !cachedServerSettings.enableProviderUpdateChecks;
                  cachedServerSettings = nextServerSettings;
                  publishServerConfig();
                  // Turning checks back on looks for updates now rather than at the next connect.
                  return (
                    checksTurnedOn
                      ? Effect.forkIn(refreshManagedVersions, sessionScope)
                      : Effect.void
                  ).pipe(Effect.as(latestServerConfig.settings));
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
            case WS_METHODS.serverSearchAcpRegistry:
              // The daemon also returns each agent's launch `command`, which the UI never reads.
              return runDaemonRpc<AcpRegistrySearchResult>(
                "agent.registry.search",
                payload as AcpRegistrySearchInput,
              );
            case WS_METHODS.serverPrepareAcpRegistryAgent: {
              const { agentId } = payload as AcpRegistryPrepareInput;
              // Preparing only confirms the agent has a release for this computer, which is
              // what the dialog needs to show; the install itself runs from the provider card.
              return runDaemonRpc<AcpRegistrySearchResult>("agent.registry.search", {
                query: agentId,
              }).pipe(
                Effect.flatMap(({ agents }) => {
                  const agent = agents.find((candidate) => candidate.id === agentId);
                  return agent
                    ? Effect.succeed<AcpRegistryPrepareResult>({
                        agentId,
                        version: agent.version,
                        distribution: agent.distribution,
                        prepared: true,
                      })
                    : Effect.fail(
                        new Error(
                          `The ACP registry has no agent '${agentId}' that KingsCode can install on this computer.`,
                        ),
                      );
                }),
              );
            }
            case WS_METHODS.serverLogoutAcpRegistry:
              return signIn
                .logout(payload as ProviderSetupInput)
                .pipe(Effect.as<AcpRegistryLogoutResult>({ loggedOut: true }));
            case WS_METHODS.providerInstallStart:
              return installs.start(payload as ProviderSetupInput);
            case WS_METHODS.providerInstallCancel:
              return installs.cancel(payload as ProviderInstallCancelInput);
            case WS_METHODS.providerInstallRemove:
              return installs.remove(payload as ProviderSetupInput);
            case WS_METHODS.serverUpdateProvider: {
              const input = payload as ServerProviderUpdateInput;
              const instanceId = input.instanceId ?? defaultInstanceIdForDriver(input.provider);
              const agentId = agentIdForInstanceId(instanceId);
              const updateFailure = (reason: string) =>
                new ServerProviderUpdateError({ provider: input.provider, reason });
              if (input.targetVersion !== undefined) {
                return Effect.fail(
                  updateFailure("KingsCode installs the newest release; it can't pick a version."),
                );
              }
              if (!trimInstallString(installsByAgentId.get(agentId)?.installedVersion)) {
                return Effect.fail(
                  updateFailure(
                    "KingsCode didn't install this provider, so update it the way you installed it.",
                  ),
                );
              }
              return installs.update({ instanceId } as ProviderSetupInput).pipe(
                Effect.tap(({ installedVersion }) =>
                  Effect.sync(() => {
                    const installed = trimInstallString(installedVersion);
                    if (installed) latestVersionsByAgentId.set(agentId, installed);
                    publishServerConfig();
                  }),
                ),
                Effect.map(() => ({ providers: latestServerConfig.providers })),
                Effect.mapError((error) => updateFailure(error.message)),
              );
            }
            case WS_METHODS.secretsAnswerRequest:
              // The value goes to the daemon and the waiting agent tool only, never the log.
              return Effect.tryPromise({
                try: async () => {
                  await daemonClient.request(
                    "secret_request.respond",
                    secretAnswerToDaemonParams(payload as SecretAnswerPayload),
                  );
                },
                catch: secretRequestErrorFrom,
              });
            case WS_METHODS.projectsMutate:
              return Effect.tryPromise({
                try: () => handleProjectMutation(payload as ProjectMutation),
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            case WS_METHODS.serverDiscoverSourceControl:
              return runDaemonRpc<DaemonSourceControlDiscoveryResult>(
                "server.discover_source_control",
                {},
              ).pipe(Effect.map(mapDaemonSourceControlDiscovery));
            case WS_METHODS.sourceControlLookupRepository: {
              const input = payload as SourceControlRepositoryLookupInput;
              return Effect.try({
                try: () => requireGithubProvider(input.provider),
                catch: (error) => (error instanceof Error ? error : new Error(String(error))),
              }).pipe(
                Effect.flatMap(() =>
                  runDaemonRpc<DaemonGitRepositoryInfo>("git.lookup_repository", {
                    reference: input.repository,
                  }),
                ),
                Effect.map(mapDaemonRepositoryInfo),
              );
            }
            case WS_METHODS.sourceControlCloneRepository: {
              const input = payload as SourceControlCloneRepositoryInput;
              return Effect.tryPromise({
                try: async (): Promise<SourceControlCloneRepositoryResult> => {
                  requireGithubProvider(input.provider);
                  const destination = splitCloneDestination(input.destinationPath);
                  const res = await daemonClient.request<DaemonGitCloneResult>("git.clone", {
                    url: resolveCloneSource(input),
                    ...destination,
                    ...(input.protocol !== undefined ? { protocol: input.protocol } : {}),
                    wait: true,
                    registerProject: false,
                  });
                  return { cwd: res.workspaceRoot, remoteUrl: res.snapshot.url, repository: null };
                },
                catch: (error) => (error instanceof Error ? error : new Error(String(error))),
              });
            }
            case WS_METHODS.projectCloneStart: {
              const input = payload as ProjectCloneStartInput;
              return Effect.tryPromise({
                try: async (): Promise<ProjectCloneStartResult> => {
                  requireGithubProvider(input.provider);
                  const destination = splitCloneDestination(input.destinationPath);
                  // The project appears at once and the clone continues in the background.
                  const res = await daemonClient.request<DaemonGitCloneResult>("git.clone", {
                    url: resolveCloneSource(input),
                    ...destination,
                    projectId: input.projectId,
                    title: input.title,
                    ...(input.protocol !== undefined ? { protocol: input.protocol } : {}),
                    wait: false,
                    registerProject: true,
                  });
                  return {
                    projectId: input.projectId,
                    cwd: res.workspaceRoot,
                    remoteUrl: res.snapshot.url,
                    repository: null,
                  };
                },
                catch: (error) => (error instanceof Error ? error : new Error(String(error))),
              });
            }
            case WS_METHODS.projectCloneCancel: {
              const input = payload as ProjectCloneActionInput;
              return runDaemonRpc<DaemonGitCloneActionResult>("git.clone_cancel", {
                projectId: input.projectId,
              }).pipe(Effect.map((res): ProjectCloneActionResult => ({ applied: res.accepted })));
            }
            case WS_METHODS.projectCloneRetry: {
              const input = payload as ProjectCloneActionInput;
              return runDaemonRpc<DaemonGitCloneActionResult>("git.clone_retry", {
                projectId: input.projectId,
              }).pipe(Effect.map((res): ProjectCloneActionResult => ({ applied: res.accepted })));
            }
            case WS_METHODS.subscribeProjectClones: {
              return Stream.callback<ProjectCloneListEvent, Error>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    let active = true;
                    const unlisten = daemonClient.subscribeTopic("git:clones", (raw) => {
                      if (!active) return;
                      const list = raw as DaemonGitCloneListResult;
                      Queue.offerUnsafe(queue, list.clones.map(mapDaemonCloneSnapshot));
                    });
                    void daemonClient
                      .request<DaemonGitCloneListResult>("git.clone_subscribe", {})
                      .then((res) => {
                        if (active)
                          Queue.offerUnsafe(queue, res.clones.map(mapDaemonCloneSnapshot));
                      })
                      .catch((err) => {
                        if (!active) return;
                        Queue.failCauseUnsafe(
                          queue,
                          Cause.fail(err instanceof Error ? err : new Error(String(err))),
                        );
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
            case WS_METHODS.sourceControlPublishRepository: {
              const input = payload as SourceControlPublishRepositoryInput;
              return Effect.tryPromise({
                try: async (): Promise<SourceControlPublishRepositoryResult> => {
                  requireGithubProvider(input.provider);
                  const res = await daemonClient.request<DaemonGitPublishRepositoryResult>(
                    "git.publish_repository",
                    {
                      cwd: input.cwd,
                      name: input.repository,
                      visibility: input.visibility,
                      ...(input.remoteName !== undefined ? { remoteName: input.remoteName } : {}),
                      ...(input.protocol !== undefined ? { protocol: input.protocol } : {}),
                    },
                  );
                  if (res.branch === null || !res.branch.trim()) {
                    throw new Error("The repository was published, but no branch was pushed.");
                  }
                  return {
                    repository: mapDaemonRepositoryInfo(res.repository),
                    remoteName: res.remoteName,
                    remoteUrl: res.remoteUrl,
                    branch: res.branch,
                    status: res.status === "pushed" ? "pushed" : "remote_added",
                  };
                },
                catch: (error) => (error instanceof Error ? error : new Error(String(error))),
              });
            }
            case WS_METHODS.projectsCreateNew: {
              const input = payload as ProjectCreateNewInput;
              return runDaemonRpc<DaemonProjectCreateNewResult>("project.create_new", {
                name: input.name,
                initGit: true,
              }).pipe(
                Effect.map((res): ProjectCreateNewResult => ({
                  projectId: ProjectId.make(res.project.id),
                  workspaceRoot: res.project.rootPath,
                })),
              );
            }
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
              if (!isLocalConnection) {
                return Effect.fail(
                  new Error("Open in editor is only available for this computer."),
                );
              }
              const { cwd, editor } = (payload ?? {}) as {
                readonly cwd: string;
                readonly editor: string;
              };
              return Effect.tryPromise({
                try: async () => {
                  await platform.openLocalEditor?.({ cwd, editor });
                },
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
            case ORCHESTRATION_V2_WS_METHODS.getNativeChildWork: {
              const input = payload as OrchestrationV2GetNativeChildWorkInput;
              return Effect.tryPromise({
                try: async (): Promise<OrchestrationV2GetNativeChildWorkResult> => {
                  const parsedNative = parseNativeSubagentThreadId(input.threadId);
                  let targetThreadId: string = input.threadId;
                  let conversationIds: string[] | undefined;
                  if (parsedNative !== null) {
                    targetThreadId = parsedNative.parentThreadId;
                    const parentProjection = await resolveParentProjectionForNative(
                      parsedNative.parentThreadId,
                    );
                    if (parentProjection) {
                      const subItem = parentProjection.turnItems.find(
                        (item) =>
                          item.id === TurnItemId.make(`item-tool-${parsedNative.callId}`) &&
                          item.type === "subagent",
                      );
                      const subRecord =
                        subItem?.type === "subagent"
                          ? parentProjection.subagents.find((s) => s.id === subItem.subagentId)
                          : undefined;
                      const convId = subRecord?.nativeTaskRef?.nativeId ?? null;
                      if (convId !== null) {
                        conversationIds = [convId];
                      }
                    }
                  }
                  const res = await daemonClient.request<ThreadNativeChildWorkResult>(
                    "thread.native_child_work",
                    {
                      threadId: targetThreadId,
                      ...(conversationIds !== undefined ? { conversationIds } : {}),
                    } satisfies ThreadNativeChildWorkParams,
                  );
                  return {
                    children: res.children.map((child) => ({
                      conversationId: child.conversationId,
                      role: child.role,
                      prompt: child.prompt,
                      steps:
                        child.steps === null
                          ? null
                          : child.steps.map((step) => ({
                              index: step.index,
                              type: step.type,
                              status: step.status,
                              text: step.text,
                              toolCalls: step.toolCalls.map((call) => ({
                                name: call.name,
                                input: call.input,
                              })),
                            })),
                      truncated: child.truncated,
                    })),
                  };
                },
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            }
            case ORCHESTRATION_V2_WS_METHODS.getThreadFamily: {
              const { threadId } = payload as { readonly threadId: string };
              return Effect.tryPromise({
                try: async (): Promise<OrchestrationV2ThreadFamily> => {
                  const parsedNative = parseNativeSubagentThreadId(threadId);
                  if (parsedNative !== null) {
                    const parentState = await loadThreadDataForItem(parsedNative.parentThreadId);
                    if (!parentState) {
                      return { snapshotSequence: 0, threads: [] };
                    }
                    const parentShell = mapThreadToShell(
                      parentState.thread,
                      parentState.inFlight.pendingApprovals.length,
                      cachedServerSettings.autoResumeLimitedThreads,
                    );
                    const parentProjection =
                      liveThreadProjections.get(parsedNative.parentThreadId)?.projection ??
                      buildThreadProjection({
                        thread: parentState.thread,
                        turns: parentState.turns,
                        events: parentState.events,
                        inFlight: parentState.inFlight,
                        liveDeltas: parentState.liveDeltas,
                        projectRootPath: cachedProjectsById.get(parentState.thread.projectId)
                          ?.rootPath,
                        subagentChildren: subagentChildrenFor(parentState.thread.id),
                      });
                    const subItem = parentProjection.turnItems.find(
                      (item) =>
                        item.id === TurnItemId.make(`item-tool-${parsedNative.callId}`) &&
                        item.type === "subagent",
                    );
                    const subRecord =
                      subItem?.type === "subagent"
                        ? parentProjection.subagents.find((s) => s.id === subItem.subagentId)
                        : undefined;
                    const shells: OrchestrationV2ThreadShell[] = [parentShell];
                    if (subRecord) {
                      shells.push(
                        buildNativeSubagentChildShell({
                          parentThread: parentProjection.thread,
                          subagent: subRecord,
                          childThreadId: ThreadId.make(threadId),
                        }),
                      );
                    }
                    return { snapshotSequence: 0, threads: shells };
                  }
                  const target =
                    cachedDaemonThreadsById.get(threadId) ??
                    (
                      await daemonClient
                        .request<ThreadGetResult>("thread.get", { threadId })
                        .catch(() => null)
                    )?.thread ??
                    null;
                  if (!target) {
                    return { snapshotSequence: 0, threads: [] };
                  }
                  const rootId =
                    target.subagent?.parentThreadId ?? target.forkedFromThreadId ?? target.id;
                  const shells: OrchestrationV2ThreadShell[] = [];
                  const seen = new Set<string>();
                  const pushShell = (daemonThread: DaemonThread) => {
                    if (seen.has(daemonThread.id)) return;
                    seen.add(daemonThread.id);
                    shells.push(
                      mapThreadToShell(
                        daemonThread,
                        0,
                        cachedServerSettings.autoResumeLimitedThreads,
                      ),
                    );
                  };
                  pushShell(target);
                  for (const candidate of cachedDaemonThreadsById.values()) {
                    const candidateRoot =
                      candidate.subagent?.parentThreadId ??
                      candidate.forkedFromThreadId ??
                      candidate.id;
                    if (candidateRoot === rootId || candidate.id === rootId) {
                      pushShell(candidate);
                    }
                  }
                  const liveParent = liveThreadProjections.get(rootId)?.projection;
                  if (liveParent) {
                    for (const subagent of liveParent.subagents) {
                      if (
                        subagent.origin === "provider_native" &&
                        subagent.childThreadId !== null &&
                        !seen.has(subagent.childThreadId)
                      ) {
                        seen.add(subagent.childThreadId);
                        shells.push(
                          buildNativeSubagentChildShell({
                            parentThread: liveParent.thread,
                            subagent,
                            childThreadId: subagent.childThreadId,
                          }),
                        );
                      }
                    }
                  }
                  return { snapshotSequence: 0, threads: shells };
                },
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            }
            case ORCHESTRATION_V2_WS_METHODS.forceStopThread: {
              const input = payload as OrchestrationV2ForceStopThreadInput;
              return runDaemonRpc<TurnForceStopResult>("turn.force_stop", {
                threadId: input.threadId,
                ...(input.runId !== undefined ? { turnId: input.runId } : {}),
              }).pipe(
                Effect.map((res): OrchestrationV2ForceStopThreadResult => ({
                  // Without a live process to kill, only the session was torn down.
                  outcome: res.killed ? "killed" : "released",
                  sharedWithThreadIds: [],
                })),
              );
            }
            case ORCHESTRATION_V2_WS_METHODS.getTurnItem: {
              return Effect.tryPromise({
                try: () => getTurnItem(payload as OrchestrationV2GetTurnItemInput),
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
                    projects: projectList.projects.map(shellProject),
                    threads: threadList.threads
                      .filter((thread) => thread.archived)
                      .map((thread) =>
                        mapThreadToShell(
                          thread,
                          thread.status === "waiting_approval" ? 1 : 0,
                          cachedServerSettings.autoResumeLimitedThreads,
                        ),
                      ),
                  };
                }),
              );
            case ORCHESTRATION_V2_WS_METHODS.getThreadTitles: {
              const { threadIds } = payload as { readonly threadIds: ReadonlyArray<string> };
              return Effect.tryPromise({
                try: async () => {
                  const titles: Record<string, string> = {};
                  await Promise.all(
                    threadIds.map(async (threadId) => {
                      const cached = cachedThreadsById.get(threadId);
                      if (cached) {
                        titles[threadId] = cached.title;
                        return;
                      }
                      const res = await daemonClient
                        .request<ThreadGetResult>("thread.get", { threadId })
                        .catch(() => null);
                      if (res) {
                        recordCachedThread(res.thread, { hasTurn: res.turns.length > 0 });
                        titles[threadId] = res.thread.title;
                      }
                    }),
                  );
                  return titles;
                },
                catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
              });
            }
            case ORCHESTRATION_V2_WS_METHODS.getWorktreeThreadIds: {
              const input = payload as OrchestrationV2GetWorktreeThreadIdsInput;
              return runDaemonRpc<ThreadWorktreeOccupantsResult>("thread.worktree_occupants", {
                worktreePath: input.worktreePath,
              }).pipe(
                Effect.map((res): OrchestrationV2WorktreeThreadIds => ({
                  threadIds: res.threadIds.map((threadId) => ThreadId.make(threadId)),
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
                    mapThreadToShell(
                      thread,
                      thread.status === "waiting_approval" ? 1 : 0,
                      cachedServerSettings.autoResumeLimitedThreads,
                    ),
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
            case WS_METHODS.workspaceListFolders: {
              const input = payload as WorkspaceListFoldersInput;
              return runDaemonRpc<DaemonWorkspaceListFoldersResult>("workspace.list_folders", {
                projectId: input.projectId,
              }).pipe(
                Effect.map((res): WorkspaceListFoldersResult => ({
                  folders: res.folders.map((folder) => ({
                    name: folder.name,
                    path: folder.path,
                    state:
                      folder.state === "git" || folder.state === "missing" ? folder.state : "plain",
                    ...(folder.discovered ? { discovered: true } : {}),
                  })),
                })),
              );
            }
            case WS_METHODS.workspaceScanFolders: {
              const input = payload as WorkspaceScanFoldersInput;
              return runDaemonRpc<DaemonWorkspaceScanFoldersResult>("workspace.scan_folders", {
                workspaceRoot: input.workspaceRoot,
              }).pipe(
                Effect.map((res): WorkspaceScanFoldersResult => ({
                  workspaceRoot: res.workspaceRoot,
                  isGitRepository: res.isGitRepository,
                  codeWorkspaceFile: res.codeWorkspaceFile,
                  folders: res.folders.map((folder) => ({
                    path: folder.path,
                    name: folder.name,
                    isGitRepository: folder.isGitRepository,
                    source: folder.source === "code-workspace" ? "code-workspace" : "child",
                  })),
                })),
              );
            }
            case WS_METHODS.filesystemBrowse: {
              const input = payload as {
                readonly partialPath: string;
                readonly cwd?: string;
              };
              return runDaemonRpc<FilesystemBrowseResult>("filesystem.browse", {
                partialPath: input.partialPath,
                ...(input.cwd !== undefined ? { cwd: input.cwd } : {}),
              });
            }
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
            case WS_METHODS.gitResolvePullRequest: {
              const input = payload as GitPullRequestRefInput;
              return runDaemonRpc<DaemonGitResolvePullRequestResult>("git.resolve_pull_request", {
                cwd: input.cwd,
                reference: input.reference,
              }).pipe(
                Effect.map((res): GitResolvePullRequestResult => ({
                  pullRequest: mapDaemonResolvedPullRequest(res.pullRequest),
                })),
              );
            }
            case WS_METHODS.gitPreparePullRequestThread: {
              const input = payload as GitPreparePullRequestThreadInput;
              return runDaemonRpc<DaemonGitPreparePullRequestThreadResult>(
                "git.prepare_pull_request_thread",
                {
                  cwd: input.cwd,
                  reference: input.reference,
                  mode: input.mode,
                  ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
                },
              ).pipe(
                Effect.map((res): GitPreparePullRequestThreadResult => ({
                  pullRequest: mapDaemonResolvedPullRequest(res.pullRequest),
                  branch: res.branch,
                  worktreePath: res.worktreePath,
                  isOnPullRequestHead: res.isOnPullRequestHead,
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

                    // A blank message is written with the project's Source Control settings.
                    const projectId =
                      input.projectId ??
                      [...cachedProjectsById.values()].find(
                        (project) => project.rootPath === input.cwd,
                      )?.id;
                    // The same writer drafts the pull request title and description.
                    const textGenerator =
                      (phases.includes("commit") && input.commitMessage === undefined) ||
                      phases.includes("pr")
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
                              : firstPhase === "pr"
                                ? "Opening pull request"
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
                              ...(textGenerator.configValues.length > 0
                                ? { textGenerationConfigValues: [...textGenerator.configValues] }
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
                          // The daemon runs every phase in one RPC and does not say which one
                          // failed, so only a single-phase action can name it.
                          phase: phases.length === 1 ? (firstPhase ?? null) : null,
                          message: err instanceof Error ? err.message : String(err),
                          ...(err instanceof DaemonRpcError && err.code === "timeout"
                            ? { reason: "timeout" as const }
                            : {}),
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
                    ...(s.mergeBase ? { mergeBase: s.mergeBase } : {}),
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
              if (input.stopOnSettle) {
                const ids = stopOnSettleTerminals.get(input.threadId) ?? new Set<string>();
                ids.add(input.terminalId);
                stopOnSettleTerminals.set(input.threadId, ids);
              }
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
            case WS_METHODS.agentSessionsScan: {
              return runDaemonRpc<DaemonAgentSessionScanResult>("agent_sessions.scan").pipe(
                Effect.map((res) => mapAgentSessionScanResult(res)),
              );
            }
            case WS_METHODS.agentSessionsImport: {
              const input = payload as AgentSessionImportInput;
              return runDaemonRpc<DaemonAgentSessionImportResult>(
                "agent_sessions.import",
                agentSessionImportParams(input),
              ).pipe(
                Effect.map(mapAgentSessionImportResult),
                Effect.mapError((error) => mapAgentSessionImportError(error, input)),
              );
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

              if (resource._tag === "tool-output-image") {
                return Effect.gen(function* () {
                  const callId = toolCallIdFromItemId(resource.itemId);
                  if (callId === null) {
                    return yield* Effect.fail(
                      new Error(`Item '${resource.itemId}' is not a tool call.`),
                    );
                  }
                  const output = yield* runDaemonRpc<ThreadToolOutputResult>("thread.tool_output", {
                    threadId: resource.threadId,
                    callId,
                  });
                  if (!output.found) {
                    return yield* Effect.fail(new Error(`Tool call '${callId}' was not found.`));
                  }
                  const image = yield* Effect.try({
                    try: () => resolveToolOutputImage(output.images, resource.index),
                    catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
                  });
                  // The blob itself is served by the daemon's authenticated asset route.
                  const res = yield* runDaemonRpc<DaemonAttachmentCreateAssetUrlResult>(
                    "attachment.create_asset_url",
                    { attachmentId: image.blobId, disposition: "inline" },
                  );
                  return mapAssetUrlResult(res);
                });
              }

              if (resource._tag === "project-favicon") {
                return Effect.gen(function* () {
                  const path =
                    resource.path ??
                    (yield* runDaemonRpc<WorkspaceFindFaviconResult>("workspace.find_favicon", {
                      cwd: resource.cwd,
                    }).pipe(
                      Effect.map((res) => res.path),
                      Effect.orElseSucceed(() => null),
                    ));
                  const missing: AssetCreateUrlResult = {
                    relativeUrl:
                      `/api/assets/kingscode/${PROJECT_FAVICON_FALLBACK_MARKER}` as AssetCreateUrlResult["relativeUrl"],
                    expiresAt: Date.now() + 5 * 60_000,
                  };
                  if (!path) return missing;
                  return yield* runDaemonRpc<DaemonAttachmentCreateAssetUrlResult>(
                    "attachment.create_asset_url",
                    { cwd: resource.cwd, path },
                  ).pipe(
                    Effect.map(mapAssetUrlResult),
                    Effect.orElseSucceed(() => missing),
                  );
                });
              }

              if (resource._tag === "native-app-icon") {
                const { app } = resource;
                return runDaemonRpc<WorkspaceAppIconResult>("workspace.app_icon", {
                  ...(app._tag === "app-path" ? { appPath: app.path } : {}),
                  ...(app._tag === "app-id" ? { appId: app.appId } : {}),
                  ...(app._tag === "display-name" ? { displayName: app.displayName } : {}),
                }).pipe(
                  Effect.flatMap((icon) =>
                    icon.cwd && icon.path
                      ? runDaemonRpc<DaemonAttachmentCreateAssetUrlResult>(
                          "attachment.create_asset_url",
                          { cwd: icon.cwd, path: icon.path },
                        ).pipe(Effect.map(mapAssetUrlResult))
                      : Effect.fail(new Error("This app's icon was not found.")),
                  ),
                );
              }

              return Effect.fail(
                new Error("Loading external assets isn't available in KingsCode yet."),
              );
            }
            case WS_METHODS.previewOpen: {
              const input = payload as PreviewOpenInput;
              if (!localPreview) {
                return runDaemonRpc<PreviewSessionSnapshot>("preview.open", input);
              }
              // Only an explicit `server` request uses the daemon's Chromium; others keep the
              // desktop registry's forwarding. Browser mode authenticates with a session cookie,
              // which the Chromium stream does not accept, so it keeps the preview-proxy flow.
              if (input.runtime !== "server" || getKingsCodeBrowserDaemonMode() !== null) {
                return localPreview.registry.open(input);
              }
              return runDaemonRpc<PreviewSessionSnapshot>("preview.open", input).pipe(
                Effect.catchIf(
                  (err) => isBrowserUnavailableError(err) && localPreview.canFallbackToDesktop(),
                  () => localPreview.registry.open({ ...input, runtime: "desktop" }),
                ),
              );
            }
            case WS_METHODS.previewResize: {
              const input = payload as PreviewResizeInput;
              if (previewRegistry?.hasTab(input.threadId, input.tabId)) {
                return previewRegistry.resize(input);
              }
              return runDaemonRpc<PreviewSessionSnapshot>("preview.resize", input);
            }
            case WS_METHODS.previewAdjust: {
              const input = payload as PreviewAdjustInput;
              if (previewRegistry?.hasTab(input.threadId, input.tabId)) {
                return previewRegistry.adjust(input);
              }
              return runDaemonRpc<PreviewSessionSnapshot>("preview.adjust", input);
            }
            case WS_METHODS.previewClose: {
              const input = payload as PreviewCloseInput;
              if (input.tabId && previewRegistry?.hasTab(input.threadId, input.tabId)) {
                return previewRegistry.close(input);
              }
              return runDaemonRpc("preview.close", input).pipe(
                Effect.tap(() =>
                  !input.tabId && previewRegistry ? previewRegistry.close(input) : Effect.void,
                ),
                Effect.asVoid,
              );
            }
            case WS_METHODS.previewList: {
              const input = payload as PreviewListInput;
              const serverList = runDaemonRpc<PreviewListResult>("preview.list", input);
              if (!previewRegistry) return serverList;
              return Effect.all([
                serverList.pipe(Effect.catch(() => previewRegistry.list(input))),
                previewRegistry.list(input),
              ]).pipe(
                Effect.map(([serverList, desktopList]) => {
                  if (desktopList.sessions.length === 0) return serverList;
                  const seen = new Set(serverList.sessions.map((s) => s.tabId));
                  const merged = [
                    ...serverList.sessions,
                    ...desktopList.sessions.filter((s) => !seen.has(s.tabId)),
                  ];
                  return {
                    ...serverList,
                    sessions: merged,
                  };
                }),
              );
            }
            case WS_METHODS.previewClearProfile: {
              const input = payload as PreviewClearProfileInput;
              return runDaemonRpc("preview.clear_profile", input).pipe(
                Effect.ignore,
                Effect.flatMap(
                  () => previewRegistry?.clearProfile(input).pipe(Effect.ignore) ?? Effect.void,
                ),
              );
            }
            case WS_METHODS.previewReportProfiles: {
              const input = payload as PreviewReportProfilesInput;
              return runDaemonRpc("preview.report_profiles", input).pipe(
                Effect.catch(() => Effect.void),
                Effect.flatMap(() => previewRegistry?.reportProfiles(input) ?? Effect.void),
              );
            }
            case WS_METHODS.previewReportStatus: {
              const input = payload as PreviewReportStatusInput;
              if (previewRegistry?.hasTab(input.threadId, input.tabId)) {
                return previewRegistry.reportStatus(input);
              }
              return Effect.void;
            }
            case WS_METHODS.subscribePreviewEvents: {
              const daemonStream = Stream.callback<PreviewEvent, Error>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    let active = true;
                    const listener = (event: PreviewEvent) => {
                      if (!active) return;
                      Queue.offerUnsafe(queue, event);
                    };
                    const wasEmpty = previewEventSubscribers.size === 0;
                    previewEventSubscribers.add(listener);
                    if (wasEmpty) {
                      previewTopicUnlisten = daemonClient.subscribeTopic(
                        "preview_events",
                        (raw) => {
                          const event = raw as PreviewEvent;
                          for (const sub of previewEventSubscribers) {
                            sub(event);
                          }
                        },
                      );
                      void daemonClient.request("preview.subscribe", {}).catch((err) => {
                        if (active) {
                          Queue.failCauseUnsafe(
                            queue,
                            Cause.fail(err instanceof Error ? err : new Error(String(err))),
                          );
                        }
                      });
                    }
                    return () => {
                      active = false;
                      previewEventSubscribers.delete(listener);
                      if (previewEventSubscribers.size === 0) {
                        if (previewTopicUnlisten) {
                          previewTopicUnlisten();
                          previewTopicUnlisten = null;
                        }
                        void daemonClient.request("preview.unsubscribe", {}).catch(() => undefined);
                      }
                    };
                  }),
                  (cleanup) => Effect.sync(cleanup),
                ),
              );
              return previewRegistry
                ? Stream.merge(daemonStream, previewRegistry.subscribeEvents())
                : daemonStream;
            }
            case WS_METHODS.subscribeDiscoveredLocalServers: {
              return Stream.callback<DiscoveredLocalServerList, Error>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    let active = true;
                    const listener = (list: DiscoveredLocalServerList) => {
                      if (!active) return;
                      Queue.offerUnsafe(queue, list);
                    };
                    const wasEmpty = localServerSubscribers.size === 0;
                    localServerSubscribers.add(listener);
                    if (latestLocalServers !== null) {
                      Queue.offerUnsafe(queue, latestLocalServers);
                    }
                    if (wasEmpty) {
                      localServerTopicUnlisten = daemonClient.subscribeTopic(
                        "local_servers",
                        (raw) => {
                          const mapped = mapDaemonLocalServers(raw as LocalServersListResult);
                          latestLocalServers = mapped;
                          for (const sub of localServerSubscribers) {
                            sub(mapped);
                          }
                        },
                      );
                      void daemonClient
                        .request<LocalServersListResult>("local_servers.subscribe", {})
                        .then((res) => {
                          if (localServerSubscribers.size === 0) return;
                          const mapped = mapDaemonLocalServers(res);
                          latestLocalServers = mapped;
                          for (const sub of localServerSubscribers) {
                            sub(mapped);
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
                    }
                    return () => {
                      active = false;
                      localServerSubscribers.delete(listener);
                      if (localServerSubscribers.size === 0) {
                        latestLocalServers = null;
                        if (localServerTopicUnlisten) {
                          localServerTopicUnlisten();
                          localServerTopicUnlisten = null;
                        }
                        void daemonClient
                          .request("local_servers.unsubscribe", {})
                          .catch(() => undefined);
                      }
                    };
                  }),
                  (cleanup) => Effect.sync(cleanup),
                ),
              );
            }
            case WS_METHODS.subscribeAuthAccess: {
              return Stream.callback<AuthAccessStreamEvent, AuthAccessStreamError>((queue) =>
                Effect.acquireRelease(
                  Effect.sync(() => {
                    let active = true;
                    const subscriber = {
                      onEvent: (event: AuthAccessStreamEvent) => {
                        if (!active) return;
                        Queue.offerUnsafe(queue, event);
                      },
                      onError: (error: AuthAccessStreamError) => {
                        if (!active) return;
                        Queue.failCauseUnsafe(queue, Cause.fail(error));
                      },
                    };
                    const wasEmpty = authAccessSubscribers.size === 0;
                    authAccessSubscribers.add(subscriber);
                    if (latestAuthAccessSnapshotEvent !== null) {
                      Queue.offerUnsafe(queue, latestAuthAccessSnapshotEvent);
                    }
                    if (wasEmpty) {
                      // Register topic listener before sending the subscribe RPC so the initial
                      // snapshot frame cannot race ahead of listener attachment.
                      authAccessTopicUnlisten = daemonClient.subscribeTopic(
                        "auth.access",
                        (raw) => {
                          const decoded = decodeAuthAccessStreamEvent(raw);
                          if (decoded === null) {
                            runSessionFork(
                              Effect.logWarning(
                                "[KingsCode] Ignored malformed auth.access event:",
                                raw,
                              ),
                            );
                            return;
                          }
                          const previousSnapshot =
                            latestAuthAccessSnapshotEvent?.type === "snapshot"
                              ? latestAuthAccessSnapshotEvent.payload
                              : EMPTY_AUTH_ACCESS_SNAPSHOT;
                          latestAuthAccessSnapshotEvent = {
                            version: 1,
                            revision: decoded.revision,
                            type: "snapshot",
                            payload: applyAuthAccessStreamEvent(previousSnapshot, decoded),
                          };
                          for (const sub of authAccessSubscribers) {
                            sub.onEvent(decoded);
                          }
                        },
                      );
                      void daemonClient
                        .request<{ readonly subscribed?: boolean }>("auth.access_subscribe", {})
                        .catch((err) => {
                          const mapped = mapAuthAccessSubscribeError(err);
                          latestAuthAccessSnapshotEvent = null;
                          if (authAccessTopicUnlisten) {
                            authAccessTopicUnlisten();
                            authAccessTopicUnlisten = null;
                          }
                          const pending = [...authAccessSubscribers];
                          authAccessSubscribers.clear();
                          for (const sub of pending) {
                            sub.onError(mapped);
                          }
                        });
                    }
                    return () => {
                      active = false;
                      const hadSubscriber = authAccessSubscribers.delete(subscriber);
                      if (hadSubscriber && authAccessSubscribers.size === 0) {
                        latestAuthAccessSnapshotEvent = null;
                        if (authAccessTopicUnlisten) {
                          authAccessTopicUnlisten();
                          authAccessTopicUnlisten = null;
                        }
                        void daemonClient
                          .request("auth.access_unsubscribe", {})
                          .catch(() => undefined);
                      }
                    };
                  }),
                  (cleanup) => Effect.sync(cleanup),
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
            cause instanceof DaemonAuthError
              ? new ConnectionBlockedError({
                  reason: "authentication",
                  detail: cause.message,
                  hop: "server",
                  via: "direct",
                })
              : new ConnectionTransientError({
                  reason: "transport",
                  detail: cause instanceof Error ? cause.message : String(cause),
                  hop: "server",
                  via: "direct",
                }),
        }).pipe(Effect.asVoid);

        platform.onPreviewTunnelAvailable?.({
          open: (input) => daemonClient.request("preview.open_tunnel", input),
          close: (input) => daemonClient.request("preview.close_tunnel", input),
        });
        return {
          client: protocolClient,
          // Read lazily: background probes replace the config after `connect` returns.
          initialConfig: Effect.sync(() => latestServerConfig),
          subscribeServerConfig,
          ready: Effect.void,
          probe,
          inboundFrames: Effect.sync(() =>
            typeof daemonClient.getInboundFrameCount === "function"
              ? daemonClient.getInboundFrameCount()
              : 1,
          ),
          closed: Deferred.await(closedDeferred),
        } satisfies RpcSession;
      }),
    }),
  );
}
