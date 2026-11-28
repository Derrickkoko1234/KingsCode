/**
 * How the KingsCode adapter answers every T3 RPC method the Rust daemon does not implement. The
 * rule is that nothing reports success for work that was not done: a query gets an empty value only
 * when "there is nothing" is true, and everything else fails with a message the UI can show.
 * `docs/ui-parity.md` lists each method; `kingsCodeUnsupported.test.ts` keeps both complete.
 */
import {
  ORCHESTRATION_V2_WS_METHODS,
  WS_METHODS,
  WsRpcGroup,
  type AgentSessionScanResult,
  type AuthAccessStreamEvent,
  type DeviceServiceState,
  type DiscoveredLocalServerList,
  type IssueLinkedThreadsResult,
  type IssueListResult,
  type IssueTrackerConnectionList,
  type OrchestrationV2OlderSettledThreadsPage,
  type OrchestrationV2ThreadTitles,
  type PeerLinkName,
  type PeerLinkSummary,
  type PreviewListResult,
  type ProjectCloneListEvent,
  type ProjectListIgnoredFilesResult,
  type ProjectSearchContentsResult,
  type ProjectSearchEntriesResult,
  type ProviderRuntimeModeLimitsResult,
  type PullRequestFilterOptions,
  type PullRequestLinkedThreadsResult,
  type PullRequestListResult,
  type PullRequestListStatsResult,
  type ScheduledTaskListResult,
  type ScheduledTaskListWebhookDeliveriesResult,
  type SourceControlDiscoveryResult,
  type TerminalMetadataStreamEvent,
  type WorkflowCounts,
  type WorkflowRunsAbout,
  type WorkflowRunsSnapshot,
  type WorkspaceLayoutCommandsResult,
  type WorkspaceListFoldersResult,
  type WorkspaceTaskFolderResult,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as RpcSchema from "effect/rpc/RpcSchema";
import * as Stream from "effect/Stream";

/** A timestamp for "never": nothing was scanned to produce these empty answers. */
const NEVER_SCANNED_AT = "1970-01-01T00:00:00.000Z";

/**
 * Methods `invokeRpcMethod` in `kingsCodeAdapter.ts` answers itself. The contract test compares
 * this list with the adapter's source, so a new handler must be added here too.
 */
export const WIRED_RPC_METHODS: ReadonlySet<string> = new Set<string>([
  WS_METHODS.subscribeServerConfig,
  WS_METHODS.subscribeServerLifecycle,
  ORCHESTRATION_V2_WS_METHODS.subscribeShell,
  ORCHESTRATION_V2_WS_METHODS.subscribeThread,
  WS_METHODS.providerAuthSubscribe,
  WS_METHODS.serverGetConfig,
  WS_METHODS.serverProbe,
  WS_METHODS.serverRefreshProviders,
  WS_METHODS.serverGetSettings,
  WS_METHODS.serverUpdateSettings,
  WS_METHODS.providerAuthStart,
  WS_METHODS.providerAuthRespond,
  WS_METHODS.providerAuthCancel,
  WS_METHODS.providerAuthLogout,
  WS_METHODS.projectsMutate,
  WS_METHODS.shellOpenInEditor,
  ORCHESTRATION_V2_WS_METHODS.dispatchCommand,
  ORCHESTRATION_V2_WS_METHODS.getThreadProjection,
  ORCHESTRATION_V2_WS_METHODS.launchThread,
  WS_METHODS.projectsListEntries,
  WS_METHODS.filesystemBrowse,
  WS_METHODS.vcsListRefs,
]);

/**
 * Queries and subscriptions with a truthful empty answer, plus the reports KingsCode has nothing to
 * do with (`undefined`). For a subscription the value is its first item, after which it stays open.
 */
export const EMPTY_RPC_VALUES: ReadonlyMap<string, unknown> = new Map<string, unknown>([
  // Projects and files
  [
    WS_METHODS.projectsSearchEntries,
    { entries: [], truncated: false } satisfies ProjectSearchEntriesResult,
  ],
  [
    WS_METHODS.projectsSearchContents,
    { matches: [], truncated: false } satisfies ProjectSearchContentsResult,
  ],
  [
    WS_METHODS.projectsListIgnoredFiles,
    { files: [], truncated: false } satisfies ProjectListIgnoredFilesResult,
  ],
  [WS_METHODS.workspaceListFolders, { folders: [] } satisfies WorkspaceListFoldersResult],
  [WS_METHODS.workspaceTaskFolder, { taskFolder: null } satisfies WorkspaceTaskFolderResult],
  [WS_METHODS.workspaceLayoutCommands, { commands: [] } satisfies WorkspaceLayoutCommandsResult],
  [
    WS_METHODS.agentSessionsScan,
    { candidates: [], scannedAt: NEVER_SCANNED_AT } satisfies AgentSessionScanResult,
  ],

  // Threads
  [ORCHESTRATION_V2_WS_METHODS.getThreadTitles, {} satisfies typeof OrchestrationV2ThreadTitles.Type],
  [
    ORCHESTRATION_V2_WS_METHODS.getOlderSettledThreads,
    {
      snapshotSequence: 0,
      threads: [],
      counts: [],
    } satisfies OrchestrationV2OlderSettledThreadsPage,
  ],

  // Providers and server
  [
    WS_METHODS.serverGetProviderRuntimeModeLimits,
    { limits: [] } satisfies ProviderRuntimeModeLimitsResult,
  ],
  [WS_METHODS.serverGetNpmRelease, null],
  // The daemon has no activity-based scheduling, so there is nothing to do with a report.
  [WS_METHODS.serverReportClientActivity, undefined],
  [WS_METHODS.serverGetStorageCleanupReport, null],
  [WS_METHODS.serverGetDatabaseStorage, null],

  // Linked environments and remote access
  [
    WS_METHODS.peerLinksList,
    { links: [] } satisfies { readonly links: ReadonlyArray<PeerLinkSummary> },
  ],
  [
    WS_METHODS.peerLinksNames,
    { links: [] } satisfies { readonly links: ReadonlyArray<PeerLinkName> },
  ],
  [
    WS_METHODS.subscribeAuthAccess,
    {
      version: 1,
      revision: 1,
      type: "snapshot",
      payload: { pairingLinks: [], clientSessions: [] },
    } satisfies AuthAccessStreamEvent,
  ],

  // Source control, pull requests and issues
  [
    WS_METHODS.serverDiscoverSourceControl,
    // An empty result keeps publish and clone disabled.
    {
      versionControlSystems: [],
      sourceControlProviders: [],
    } satisfies SourceControlDiscoveryResult,
  ],
  [WS_METHODS.subscribeProjectClones, [] satisfies ProjectCloneListEvent],
  [
    WS_METHODS.pullRequestsList,
    {
      viewers: {},
      providers: [],
      entries: [],
      errors: [],
      truncated: false,
      nextCursors: {},
    } satisfies PullRequestListResult,
  ],
  [WS_METHODS.pullRequestsListStats, { stats: [] } satisfies PullRequestListStatsResult],
  [
    WS_METHODS.pullRequestsFilterOptions,
    { labels: [], authors: [], references: [], truncated: false } satisfies PullRequestFilterOptions,
  ],
  [WS_METHODS.pullRequestsLinkedThreads, { threads: [] } satisfies PullRequestLinkedThreadsResult],
  [WS_METHODS.pullRequestsStack, null],
  [WS_METHODS.pullRequestsChecks, null],
  // KingsCode caches no pull request data, so there is nothing left to invalidate.
  [WS_METHODS.pullRequestsInvalidate, undefined],
  [
    WS_METHODS.issuesList,
    {
      viewers: {},
      trackers: [],
      entries: [],
      errors: [],
      nextCursors: {},
    } satisfies IssueListResult,
  ],
  [WS_METHODS.issuesLinkedThreads, { threads: [] } satisfies IssueLinkedThreadsResult],
  [
    WS_METHODS.issueTrackersList,
    { trackers: [], bindings: {} } satisfies IssueTrackerConnectionList,
  ],

  // Terminals, previews and devices
  [
    WS_METHODS.subscribeTerminalMetadata,
    { type: "snapshot", terminals: [] } satisfies TerminalMetadataStreamEvent,
  ],
  [
    WS_METHODS.previewList,
    { sessions: [], serverEpoch: "kingscode", revision: 0 } satisfies PreviewListResult,
  ],
  // Sent on load; KingsCode keeps no preview browser profiles to record.
  [WS_METHODS.previewReportProfiles, undefined],
  [
    WS_METHODS.subscribeDiscoveredLocalServers,
    { servers: [], scannedAt: NEVER_SCANNED_AT } satisfies DiscoveredLocalServerList,
  ],
  [
    WS_METHODS.subscribeDeviceState,
    {
      hosts: [],
      hostStatus: "disabled",
      hostStatuses: {},
      devices: [],
      sessions: [],
      onboardingCompleted: false,
      agentAccessEnabled: false,
      hubBasePath: "/api/device-hub",
      revision: 0,
    } satisfies DeviceServiceState,
  ],

  // Workflows and scheduled tasks
  [
    WS_METHODS.workflowsSubscribe,
    { workflows: [], runs: [], questions: [] } satisfies WorkflowRunsSnapshot,
  ],
  [WS_METHODS.workflowsCounts, { needsYou: 0, active: 0, total: 0 } satisfies WorkflowCounts],
  [WS_METHODS.workflowsAbout, { runs: [], questions: [] } satisfies WorkflowRunsAbout],
  [WS_METHODS.scheduledTasksSubscribe, { tasks: [] } satisfies ScheduledTaskListResult],
  [
    WS_METHODS.scheduledTasksListWebhookDeliveries,
    { deliveries: [] } satisfies ScheduledTaskListWebhookDeliveriesResult,
  ],
]);

/**
 * Methods that fail with "<feature> isn't available in KingsCode yet." This covers every action, and
 * any read whose empty answer would be false, such as a diff, a search or a usage total.
 */
export const UNAVAILABLE_RPC_FEATURES: ReadonlyMap<string, string> = new Map<string, string>([
  // Projects and files
  [WS_METHODS.projectsReadFile, "Reading project files"],
  [WS_METHODS.projectsWriteFile, "Saving project files"],
  [WS_METHODS.projectsEnsureScratch, "Starting without a project"],
  [WS_METHODS.projectsCreateNew, "Creating a new project"],
  [WS_METHODS.projectsCreateFromThread, "Creating a project from a thread"],
  [WS_METHODS.workspaceScanFolders, "Scanning a workspace for repositories"],
  [WS_METHODS.workspaceAddTaskFolderRepository, "Adding a repository to a task folder"],
  [WS_METHODS.workspaceApproveLayoutCommands, "Approving worktree layout commands"],
  [WS_METHODS.filesystemGetMetadata, "Reading file details"],
  [WS_METHODS.agentSessionsImport, "Importing agent sessions"],
  [WS_METHODS.assetsCreateUrl, "Loading images and files from the project"],
  [WS_METHODS.assetsPersistChatAttachments, "Sending attachments"],
  [WS_METHODS.attachmentsCreateUploadUrl, "Uploading attachments"],
  [WS_METHODS.attachmentsDelete, "Deleting attachments"],

  // MCP apps
  [WS_METHODS.mcpAppsCallTool, "Running MCP app tools"],
  [WS_METHODS.mcpAppsToolInfo, "Loading MCP app tool details"],
  [WS_METHODS.mcpAppsReadResource, "Loading MCP app content"],
  [WS_METHODS.mcpAppsUpdateModelContext, "Sharing MCP app context with the agent"],

  // Threads
  [ORCHESTRATION_V2_WS_METHODS.getTurnDiff, "Viewing a turn's changes"],
  [ORCHESTRATION_V2_WS_METHODS.getFullThreadDiff, "Viewing a thread's changes"],
  [ORCHESTRATION_V2_WS_METHODS.searchThreads, "Searching thread messages"],
  [ORCHESTRATION_V2_WS_METHODS.searchThread, "Searching within a thread"],
  [ORCHESTRATION_V2_WS_METHODS.searchThreadStream, "Searching within a thread"],
  [ORCHESTRATION_V2_WS_METHODS.getArchivedShellSnapshot, "Listing archived threads"],
  [ORCHESTRATION_V2_WS_METHODS.getThreadFamily, "Loading related threads"],
  [ORCHESTRATION_V2_WS_METHODS.getThreadLinkMetadata, "Loading thread link details"],
  // An empty list would say no thread uses the worktree, which allows deleting it.
  [ORCHESTRATION_V2_WS_METHODS.getWorktreeThreadIds, "Checking which threads use a worktree"],
  [ORCHESTRATION_V2_WS_METHODS.getWorkflowScript, "Viewing workflow scripts"],
  [ORCHESTRATION_V2_WS_METHODS.getNativeChildWork, "Viewing subagent activity"],
  [ORCHESTRATION_V2_WS_METHODS.stopWorkflow, "Stopping workflows"],
  [ORCHESTRATION_V2_WS_METHODS.forceStopThread, "Force-stopping a thread"],
  [ORCHESTRATION_V2_WS_METHODS.getTurnItem, "Loading the full timeline entry"],
  [ORCHESTRATION_V2_WS_METHODS.subscribeCommandOutput, "Viewing live command output"],

  // Providers
  [WS_METHODS.providerUploadFeedback, "Sending feedback to the provider"],
  [WS_METHODS.providerMcpSignInStart, "Signing in to MCP servers"],
  [WS_METHODS.providerMcpSignInComplete, "Signing in to MCP servers"],
  [WS_METHODS.providerConsumeResetCredit, "Using usage reset credits"],
  [WS_METHODS.providerAuthComplete, "Finishing provider sign-in from a pasted code"],
  [WS_METHODS.chatGptReconnectProfile, "Reconnecting a ChatGPT profile"],
  [WS_METHODS.chatGptImportProfile, "Importing a ChatGPT profile"],
  [WS_METHODS.chatGptHandoffSubscribe, "ChatGPT sign-in handoff"],
  [WS_METHODS.providerAuthRemoveMethod, "Removing a sign-in method"],
  [WS_METHODS.providerInstallStart, "Installing providers"],
  [WS_METHODS.providerInstallCancel, "Cancelling a provider install"],
  [WS_METHODS.providerInstallRemove, "Removing a provider install"],
  [WS_METHODS.serverUpdateProvider, "Updating providers"],
  [WS_METHODS.serverSearchAcpRegistry, "Searching the ACP registry"],
  [WS_METHODS.serverPrepareAcpRegistryAgent, "Adding an ACP registry agent"],
  [WS_METHODS.serverUninstallAcpRegistryManagedBinary, "Uninstalling an ACP registry agent"],
  [WS_METHODS.serverAcceptAcpRegistryUrlAuth, "ACP registry sign-in"],
  [WS_METHODS.serverListAcpRegistrySessions, "Listing agent sessions"],
  [WS_METHODS.serverImportAcpRegistrySession, "Importing agent sessions"],
  [WS_METHODS.serverDeleteAcpRegistrySession, "Deleting agent sessions"],
  [WS_METHODS.serverListAcpRegistryProviders, "Listing an agent's model providers"],
  [WS_METHODS.serverSetAcpRegistryProvider, "Setting an agent's model provider"],
  [WS_METHODS.serverDisableAcpRegistryProvider, "Disabling an agent's model provider"],
  [WS_METHODS.serverLogoutAcpRegistry, "Signing out of an ACP agent"],
  [WS_METHODS.serverListTextGeneratorModels, "Custom text generation models"],

  // Server, settings and diagnostics
  [WS_METHODS.serverUpdateServer, "Updating the server"],
  [WS_METHODS.serverUpdateServerWithProgress, "Updating the server"],
  [WS_METHODS.serverCommitDesktopUpdate, "Installing desktop updates"],
  [WS_METHODS.serverUpsertKeybinding, "Saving keyboard shortcuts"],
  [WS_METHODS.serverRemoveKeybinding, "Removing keyboard shortcuts"],
  [WS_METHODS.serverRunStorageCleanup, "Storage cleanup"],
  [WS_METHODS.serverReclaimDatabaseSpace, "Reclaiming database space"],
  [WS_METHODS.serverCheckSecretSource, "Checking secret sources"],
  [WS_METHODS.serverCheckOtlpEndpoint, "Telemetry export"],
  [WS_METHODS.serverPrepareTriage, "Triage"],
  [WS_METHODS.serverGetTraceDiagnostics, "Trace diagnostics"],
  [WS_METHODS.serverGetProcessDiagnostics, "Process diagnostics"],
  [WS_METHODS.serverGetHostResources, "Host resource monitoring"],
  [WS_METHODS.serverGetProcessResourceHistory, "Process resource history"],
  [WS_METHODS.serverGetResourceTelemetryHistory, "Resource usage history"],
  [WS_METHODS.serverRetryResourceTelemetry, "Resource monitoring"],
  [WS_METHODS.subscribeResourceTelemetry, "Resource monitoring"],
  [WS_METHODS.serverSignalProcess, "Stopping processes"],

  // Usage
  [WS_METHODS.serverGetUsageSummary, "Usage tracking"],
  [WS_METHODS.serverRefreshUsageRates, "Refreshing usage prices"],

  // Linked environments, remote access and cloud
  [WS_METHODS.peerLinksLink, "Linking environments"],
  [WS_METHODS.peerLinksUnlink, "Unlinking environments"],
  [WS_METHODS.peerLinksAnswerRequest, "Answering environment link requests"],
  [WS_METHODS.peerLinksSubscribeThread, "Viewing threads from linked environments"],
  [WS_METHODS.peerLinksThreadHistoryPage, "Viewing threads from linked environments"],
  [WS_METHODS.peerLinksThreadItem, "Viewing threads from linked environments"],
  [WS_METHODS.peerLinksPairClient, "Pairing with a linked environment"],
  [WS_METHODS.peerLinksPairLink, "Pairing with a linked environment"],
  [WS_METHODS.guestShareCreate, "Guest sharing"],
  [WS_METHODS.cloudGetRelayClientStatus, "Remote access through the cloud relay"],
  [WS_METHODS.cloudInstallRelayClient, "Installing the cloud relay client"],

  // Source control
  [WS_METHODS.vcsPull, "Pulling changes"],
  [WS_METHODS.vcsRefreshStatus, "Git status"],
  [WS_METHODS.subscribeVcsStatus, "Git status"],
  [WS_METHODS.subscribeVcsBranch, "Git status"],
  [WS_METHODS.vcsRefreshBranch, "Git status"],
  [WS_METHODS.vcsCreateWorktree, "Creating worktrees"],
  [WS_METHODS.vcsRemoveWorktree, "Removing worktrees"],
  [WS_METHODS.vcsCreateRef, "Creating branches"],
  [WS_METHODS.vcsSwitchRef, "Switching branches"],
  [WS_METHODS.vcsInit, "Initializing Git"],
  [WS_METHODS.worktreeSetupCancel, "Cancelling worktree setup"],
  [WS_METHODS.gitRunStackedAction, "Committing, pushing and opening pull requests"],
  [WS_METHODS.gitResolvePullRequest, "Looking up pull requests"],
  [WS_METHODS.gitPreparePullRequestThread, "Starting a thread from a pull request"],
  [WS_METHODS.reviewGetBranchCommits, "Listing branch commits"],
  [WS_METHODS.reviewGetDiffPreview, "Viewing diffs"],
  [WS_METHODS.reviewGetDiffFileContents, "Viewing diffs"],
  [WS_METHODS.sourceControlLookupRepository, "Looking up repositories"],
  [WS_METHODS.sourceControlCloneRepository, "Cloning repositories"],
  [WS_METHODS.sourceControlPublishRepository, "Publishing repositories"],
  [WS_METHODS.sourceControlSignInStart, "Source control sign-in"],
  [WS_METHODS.sourceControlSignInWait, "Source control sign-in"],
  [WS_METHODS.sourceControlSignInCancel, "Source control sign-in"],
  [WS_METHODS.sourceControlAppAccess, "Checking source control app access"],
  [WS_METHODS.sourceControlStarred, "Checking repository stars"],
  [WS_METHODS.sourceControlStar, "Starring repositories"],
  [WS_METHODS.projectCloneStart, "Cloning repositories"],
  [WS_METHODS.projectCloneCancel, "Cancelling a clone"],
  [WS_METHODS.projectCloneRetry, "Retrying a clone"],

  // Pull requests
  [WS_METHODS.pullRequestsSummary, "Viewing pull requests"],
  [WS_METHODS.pullRequestsRouting, "Viewing pull requests"],
  [WS_METHODS.pullRequestsRoutingIdentity, "Viewing pull requests"],
  [WS_METHODS.pullRequestsDetail, "Viewing pull requests"],
  [WS_METHODS.pullRequestsPreview, "Viewing pull requests"],
  [WS_METHODS.pullRequestsActivity, "Viewing pull request activity"],
  [WS_METHODS.pullRequestsReviewGuide, "Pull request review guides"],
  [WS_METHODS.pullRequestsGenerateReviewGuide, "Pull request review guides"],
  [WS_METHODS.pullRequestsThreadComments, "Viewing pull request comments"],
  [WS_METHODS.pullRequestsDiffFileContents, "Viewing pull request diffs"],
  [WS_METHODS.pullRequestsFilesViewed, "Tracking viewed pull request files"],
  [WS_METHODS.pullRequestsSetFilesViewed, "Tracking viewed pull request files"],
  [WS_METHODS.pullRequestsChangeBreakdown, "Pull request change breakdowns"],
  [WS_METHODS.pullRequestsRunAction, "Pull request actions"],
  [WS_METHODS.pullRequestsUpdate, "Editing pull requests"],
  [WS_METHODS.pullRequestsComment, "Commenting on pull requests"],
  [WS_METHODS.pullRequestsUpdateComment, "Editing pull request comments"],
  [WS_METHODS.pullRequestsSubmitReview, "Submitting pull request reviews"],
  [WS_METHODS.pullRequestsReplyToThread, "Replying to pull request comments"],
  [WS_METHODS.pullRequestsSetThreadResolution, "Resolving pull request comments"],
  [WS_METHODS.pullRequestsSetReaction, "Reacting on pull requests"],
  [WS_METHODS.pullRequestsReportState, "Syncing pull request state"],
  [WS_METHODS.pullRequestsReviewerCandidates, "Listing pull request reviewers"],
  [WS_METHODS.pullRequestsRequestReviewers, "Requesting pull request reviewers"],
  [WS_METHODS.pullRequestsLabelCandidates, "Listing pull request labels"],
  [WS_METHODS.pullRequestsSetLabels, "Editing pull request labels"],

  // Issues
  [WS_METHODS.issuesDetail, "Viewing issues"],
  [WS_METHODS.issuesComments, "Viewing issue comments"],
  [WS_METHODS.issuesTemplates, "Loading issue templates"],
  [WS_METHODS.issuesCandidates, "Listing issue labels and assignees"],
  [WS_METHODS.issuesCreate, "Creating issues"],
  [WS_METHODS.issuesComment, "Commenting on issues"],
  [WS_METHODS.issuesUpdate, "Editing issues"],
  [WS_METHODS.issuesSetState, "Opening and closing issues"],
  [WS_METHODS.issuesReact, "Reacting on issues"],
  [WS_METHODS.issueTrackersConnect, "Connecting issue trackers"],
  [WS_METHODS.issueTrackersBindProject, "Connecting issue trackers"],

  // Terminals, previews and devices
  [WS_METHODS.terminalOpen, "The terminal"],
  [WS_METHODS.terminalAttach, "The terminal"],
  [WS_METHODS.terminalObserve, "The terminal"],
  [WS_METHODS.terminalWrite, "The terminal"],
  [WS_METHODS.terminalResize, "The terminal"],
  [WS_METHODS.terminalClear, "The terminal"],
  [WS_METHODS.terminalClose, "The terminal"],
  [WS_METHODS.previewOpen, "The browser preview"],
  [WS_METHODS.previewResize, "The browser preview"],
  [WS_METHODS.previewAdjust, "The browser preview"],
  [WS_METHODS.previewClose, "The browser preview"],
  [WS_METHODS.previewReportStatus, "The browser preview"],
  [WS_METHODS.previewClearProfile, "Clearing preview browser data"],
  [WS_METHODS.previewStopLocalServer, "Stopping local servers"],
  [WS_METHODS.deviceConfigure, "Device support"],
  [WS_METHODS.deviceList, "Device support"],
  [WS_METHODS.deviceTestHost, "Device support"],
  [WS_METHODS.deviceEasAccount, "Device support"],
  [WS_METHODS.deviceSimlockIdentity, "Device support"],
  [WS_METHODS.deviceOpen, "Device support"],
  [WS_METHODS.deviceClose, "Device support"],
  [WS_METHODS.deviceShutdown, "Device support"],
  [WS_METHODS.deviceDetail, "Device support"],
  [WS_METHODS.deviceAction, "Device support"],

  // Workflows, scheduled tasks and agent requests
  [WS_METHODS.workflowsGet, "Viewing workflow runs"],
  [WS_METHODS.workflowsAnswer, "Answering workflow questions"],
  [WS_METHODS.workflowsResume, "Resuming workflows"],
  [WS_METHODS.workflowsCancel, "Cancelling workflows"],
  [WS_METHODS.workflowsGetDefinition, "Viewing workflow definitions"],
  [WS_METHODS.workflowsSaveDefinition, "Saving workflows"],
  [WS_METHODS.workflowsDeleteDefinition, "Deleting workflows"],
  [WS_METHODS.scheduledTasksUpsert, "Saving scheduled tasks"],
  [WS_METHODS.scheduledTasksSetEnabled, "Turning scheduled tasks on or off"],
  [WS_METHODS.scheduledTasksDelete, "Deleting scheduled tasks"],
  [WS_METHODS.scheduledTasksRunNow, "Running scheduled tasks"],
  [WS_METHODS.scheduledTasksRotateWebhookToken, "Scheduled task webhooks"],
  [WS_METHODS.scheduledTasksGetWebhookDelivery, "Scheduled task webhooks"],
  [WS_METHODS.secretsAnswerRequest, "Answering secret requests"],
  [WS_METHODS.agentFeedbackAnswerRequest, "Answering agent feedback requests"],
]);

/** Event feeds with nothing to report: they stay open and never emit. */
export const IDLE_STREAM_RPC_METHODS: ReadonlySet<string> = new Set<string>([
  ORCHESTRATION_V2_WS_METHODS.subscribePromptSuggestion,
  WS_METHODS.providerInstallSubscribe,
  WS_METHODS.subscribeWorktreeSetup,
  WS_METHODS.subscribePreviewEvents,
  WS_METHODS.pullRequestsSubscribeRefreshes,
  WS_METHODS.pullRequestsSubscribeLinkedThreadRefreshes,
]);

function isStreamMethod(method: string): boolean {
  const rpc = WsRpcGroup.requests.get(method);
  return rpc !== undefined && RpcSchema.isStreamSchema(rpc.successSchema);
}

/**
 * Answers a method the adapter does not handle, as an Effect or a Stream to match the method.
 * A method missing from every table (one added upstream) fails, or stays silent if it streams.
 */
export function answerUnsupportedRpc(
  method: string,
): Effect.Effect<unknown, Error> | Stream.Stream<unknown, Error> {
  const isStream = isStreamMethod(method);
  if (EMPTY_RPC_VALUES.has(method)) {
    const value = EMPTY_RPC_VALUES.get(method);
    return isStream
      ? Stream.concat(Stream.succeed(value), Stream.never)
      : Effect.succeed(value);
  }
  const feature = UNAVAILABLE_RPC_FEATURES.get(method);
  if (isStream && feature === undefined) return Stream.never;
  const error = new Error(`${feature ?? method} isn't available in KingsCode yet.`);
  return isStream ? Stream.fail(error) : Effect.fail(error);
}
