//! TypeScript binding exporter using `ts-rs` to keep `packages/protocol/src`
//! mechanically synchronized with `crates/protocol`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use ts_rs::TS;

use crate::{
    AcpAgentConfig, AcpAgentEnvVar, AgentAccount, AgentAuthMethod, AgentAuthMethodKind,
    AgentAuthState, AgentBackgroundTask, AgentConfigChoice, AgentConfigOption, AgentConfigValue,
    AgentInstall, AgentInstallLatest, AgentInstallParams, AgentInstallPhase, AgentInstallResult,
    AgentListSkillsParams, AgentListSkillsResult, AgentLogin, AgentLoginIdParams,
    AgentLoginInputParams, AgentLoginPhase, AgentLoginResult, AgentLoginStartParams,
    AgentLogoutParams, AgentProbe, AgentProbeParams, AgentProbeResult, AgentRegistryAgent,
    AgentRegistrySearchParams, AgentRegistrySearchResult, AgentSkill, AgentSkillList,
    AgentSlashCommand, AgentUsageLimits, AppSettings, ApprovalDecision, ApprovalRespondParams,
    ApprovalRespondResult, ApprovalRuleCandidate, ApprovalRuleDecision, ApprovalRuleRecord,
    ApprovalRulesDeleteParams, ApprovalRulesDeleteResult, ApprovalRulesListParams,
    ApprovalRulesListResult, ApprovalRulesUpsertParams, ApprovalRulesUpsertResult, ApprovalStatus,
    AttachmentCreateAssetUrlParams, AttachmentCreateAssetUrlResult, AttachmentCreateUploadParams,
    AttachmentCreateUploadResult, AttachmentDeleteParams, AttachmentDeleteResult,
    AttachmentInlineInput, AttachmentPersistInlineParams, AttachmentPersistInlineResult,
    AttachmentRef, BlobReadParams, BlobReadResult, BranchNamingModeParam, CheckpointFileSummary,
    ClaudeSettingsSource, ClientFrame, DaemonBootstrap, DiscoveredLocalServerInfo, DurableEvent,
    EnvHealth, EphemeralDelta, GhAuthAccount, GhRunParams, GhRunResult, GitBranchCommit,
    GitBranchCommitsParams, GitBranchCommitsResult, GitBranchMergedParams, GitBranchMergedResult,
    GitCloneActionParams, GitCloneActionResult, GitCloneJobSnapshot, GitCloneListResult,
    GitCloneParams, GitCloneResult, GitCommitStyle, GitCreateRefParams, GitCreateRefResult,
    GitCreateWorktreeParams, GitCreateWorktreeResult, GitCwdParams, GitDiffFileContentsParams,
    GitDiffFileContentsResult, GitDiffFileFilter, GitDiffFileStat, GitDiffPreviewParams,
    GitDiffPreviewResult, GitDiffSource, GitDiscardFileParams, GitListRefsParams,
    GitListRefsResult, GitLookupRepositoryParams, GitPrStatusParams, GitPrStatusResult,
    GitPreparePullRequestThreadParams, GitPreparePullRequestThreadResult,
    GitProjectIdentitiesParams, GitProjectIdentitiesResult, GitProjectIdentity,
    GitPublishRepositoryParams, GitPublishRepositoryResult, GitPullRequestStatus, GitPullResult,
    GitRefItem, GitRemoveWorktreeParams, GitRemoveWorktreeResult, GitRepositoryInfo,
    GitResolvePullRequestParams, GitResolvePullRequestResult, GitRunStackedActionParams,
    GitRunStackedActionResult, GitStageHunkParams, GitStatusFileStat, GitStatusResult,
    GitSwitchRefParams, GitSwitchRefResult, GitTurnDiffParams, GitTurnDiffResult, InFlightMessage,
    InFlightSnapshot, InteractionMode, LocalServerAgentAttribution, LocalServerTerminalAttribution,
    LocalServersListResult, NativeChildStep, NativeChildToolCall, NativeChildWork,
    PROTOCOL_VERSION, PendingApproval, PendingRequestKind,
    PendingUserInput, PlanEntry, Project, ProjectAddParams, ProjectAddResult,
    ProjectCreateNewParams, ProjectCreateNewResult, ProjectEnsureScratchResult, ProjectListResult,
    ProjectRemoveParams, ProjectRemoveResult, ProjectTrackedFolder, ProjectUpdateParams,
    ProjectUpdateResult, ProviderKind, ProviderRetryStatus, PtyAttachParams, PtyAttachResult,
    PtyClearParams,
    PtyCloseParams, PtyCreditParams, PtyDetachParams, PtyLifecycleEvent, PtyListResult,
    PtyMetadataEvent, PtyObserveParams, PtyOpenParams, PtyResizeParams, PtySessionSnapshot,
    PtySummary, PtyWriteParams, QueuedMessage, RpcError, RuntimeMode, ServerFrame,
    SystemBackgroundStatus, SystemEnvHealthParams, SystemInfo, SystemKeybindingsGetResult,
    SystemKeybindingsSetParams, SystemKeybindingsSetResult, SystemSettingsGetResult,
    SystemSettingsSetParams, SystemSettingsSetResult, SystemSourceControlDiscoveryResult,
    SystemUiSettingsGetResult, SystemUiSettingsSetParams, SystemUiSettingsSetResult, Thread,
    ThreadArchiveParams, ThreadArchiveResult, ThreadCreateParams, ThreadCreateResult,
    ThreadDeleteParams, ThreadDeleteResult, ThreadEventRecord, ThreadForkParams, ThreadForkResult,
    ThreadGenerateBranchNameParams, ThreadGenerateBranchNameResult, ThreadGenerateTitleParams,
    ThreadGenerateTitleResult, ThreadGetParams, ThreadGetResult, ThreadHistoryPageParams,
    ThreadHistoryPageResult, ThreadLimitRecoveryParams, ThreadLimitRecoveryResult, ThreadLinks,
    ThreadListParams, ThreadListResult, ThreadMergeBackParams, ThreadNativeChildWorkParams,
    ThreadNativeChildWorkResult, ThreadOrganization,
    ThreadOrganizeAction, ThreadOrganizeParams, ThreadOrganizeResult, ThreadRenameParams,
    ThreadRenameResult, ThreadRetrySetupParams, ThreadRetrySetupResult, ThreadSearchMatch,
    ThreadSearchMessagesParams, ThreadSearchMessagesResult, ThreadSetInteractionModeParams,
    ThreadSetInteractionModeResult, ThreadSetLinksParams, ThreadSetLinksResult,
    ThreadSetRuntimeModeParams, ThreadSetRuntimeModeResult, ThreadStatus, ThreadSubagentMeta,
    ThreadSubscribeParams,
    ThreadSubscribeResult, ThreadToolOutputParams, ThreadToolOutputResult, ThreadUnsubscribeParams,
    ThreadUnsubscribeResult, ThreadUpdateModelParams, ThreadUpdateModelResult,
    ThreadUpdateWorkspaceParams, ThreadUpdateWorkspaceResult, ThreadUsageLimit,
    ThreadWorktreeOccupantsParams, ThreadWorktreeOccupantsResult, ThreadsSubscribeResult,
    TelemetryConsent, TelemetryDisabledReason, TelemetrySetConsentParams,
    TelemetrySetConsentResult, TelemetryStatusResult, TelemetryTrackParams, TelemetryTrackResult,
    TelemetryUiEventKind, ToolProbeStatus, Turn, TurnFailureClass, TurnFollowUpResult,
    TurnForceStopParams,
    TurnForceStopResult, TurnInterruptParams, TurnInterruptResult, TurnQueueCancelParams,
    TurnQueueCancelResult, TurnQueueEditParams, TurnQueueReorderParams, TurnQueueResult,
    TurnQueueStartParams, TurnRollbackParams, TurnRollbackResult, TurnSendParams, TurnSendResult,
    TurnStatus, UsagePricing, UsageSummary, UsageSummaryParams, UserInputAction,
    UserInputRespondParams, UserInputRespondResult, UserInputStatus, WorkspaceAppIconParams,
    WorkspaceAppIconResult, WorkspaceContentMatch, WorkspaceContentMatchRange, WorkspaceEntryItem,
    WorkspaceFindFaviconParams, WorkspaceFindFaviconResult, WorkspaceFolderInfo,
    WorkspaceGetMetadataParams, WorkspaceGetMetadataResult, WorkspaceIgnoredFile,
    WorkspaceListEntriesParams, WorkspaceListEntriesResult, WorkspaceListFoldersParams,
    WorkspaceListFoldersResult, WorkspaceListIgnoredParams, WorkspaceListIgnoredResult,
    WorkspaceMode, WorkspacePathMetadata, WorkspaceReadFileParams, WorkspaceReadFileResult,
    WorkspaceScanFoldersParams, WorkspaceScanFoldersResult, WorkspaceScannedFolderInfo,
    WorkspaceSearchContentsParams, WorkspaceSearchContentsResult, WorkspaceSearchEntriesParams,
    WorkspaceSearchEntriesResult, WorkspaceWriteFileParams, WorkspaceWriteFileResult,
    WorktreeSetupCancelResult, WorktreeSetupSnapshot, WorktreeSetupStage,
    WorktreeSetupThreadParams, WorktreeSubmodulesMode, TaskThreadMode, TaskModelSelection,
    ScheduledTaskSchedule, ScheduledTaskRunStatus, ScheduledTaskWebhookEndpoint, ScheduledTask,
    ScheduledTaskListInput, ScheduledTaskListResult, ScheduledTaskUpsertSchedule,
    ScheduledTaskUpsertInput, ScheduledTaskSetEnabledInput, ScheduledTaskDeleteInput,
    ScheduledTaskRunNowInput, ScheduledTaskMutationResult, ScheduledTaskDeleteResult,
    ScheduledTaskRunNowResult, ScheduledTaskRotateWebhookTokenInput,
    ScheduledTaskWebhookDeliverySummary, ScheduledTaskListWebhookDeliveriesInput,
    ScheduledTaskListWebhookDeliveriesResult, ScheduledTaskGetWebhookDeliveryInput,
    ScheduledTaskWebhookDelivery, ScheduledTaskGetWebhookDeliveryResult, AutomationTrigger,
    AutomationCondition, AutomationAction, Automation, AutomationRunStatus, AutomationRun,
    AutomationListInput, AutomationListResult, AutomationUpsertInput, AutomationMutationResult,
    AutomationSetEnabledInput, AutomationDeleteInput, AutomationDeleteResult, AutomationRunNowInput,
    AutomationRunNowResult, AutomationListRunsInput, AutomationListRunsResult, WorkflowDefinition,
    WorkflowStepDefinition, WorkflowDefinitionProblem, WorkflowDefinitionFile,
    WorkflowDefinitionFiles, WorkflowDefinitionGetInput, WorkflowDefinitionSaveInput,
    WorkflowDefinitionDeleteInput, WorkflowDefinitionChangeResult, WorkflowRunStatus,
    WorkflowRunSubject, WorkflowRun, WorkflowStep, WorkflowQuestion, WorkflowQuestionThread,
    WorkflowSummary, WorkflowSummaryAsk, WorkflowRunsSnapshot, WorkflowDefinitionState,
    WorkflowCounts, WorkflowRunGetInput, WorkflowRunDetail, WorkflowRunReference,
    WorkflowRunsAboutInput, WorkflowRunsAbout, WorkflowAnswerInput, WorkflowRunResumeInput,
    WorkflowRunCancelInput, WorkflowRunsSubscribeInput,
};

fn export_one<T: TS + 'static>(dir: &Path) -> Result<(), String> {
    match T::export_all_to(dir) {
        Ok(()) => Ok(()),
        Err(err) => Err(format!("failed to export TypeScript binding: {err}")),
    }
}

fn collect_ts_files(
    root: &Path,
    current: &Path,
    out: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    let entries = match fs::read_dir(current) {
        Ok(entries) => entries,
        Err(err) => {
            return Err(format!(
                "failed to read directory {}: {err}",
                current.display()
            ));
        }
    };
    for entry_result in entries {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(err) => return Err(format!("failed to read directory entry: {err}")),
        };
        let path = entry.path();
        if path.is_dir() {
            if let Err(err) = collect_ts_files(root, &path, out) {
                return Err(err);
            }
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("ts") {
            let rel = match path.strip_prefix(root) {
                Ok(rel) => rel.to_path_buf(),
                Err(err) => return Err(format!("failed to compute relative path: {err}")),
            };
            out.insert(rel);
        }
    }
    Ok(())
}

/// Exports all protocol TypeScript bindings and `index.ts` into `package_src_dir`.
///
/// Clears any stale generated `.ts` files under `package_src_dir/generated` first so
/// deleted or renamed Rust types never linger.
pub fn export_typescript_bindings(package_src_dir: &Path) -> Result<(), String> {
    let generated_dir = package_src_dir.join("generated");
    if generated_dir.exists()
        && let Err(err) = fs::remove_dir_all(&generated_dir)
    {
        return Err(format!(
            "failed to clear {}: {err}",
            generated_dir.display()
        ));
    }
    if let Err(err) = fs::create_dir_all(&generated_dir) {
        return Err(format!(
            "failed to create {}: {err}",
            generated_dir.display()
        ));
    }

    type ExporterFn = fn(&Path) -> Result<(), String>;
    let exporters: &[ExporterFn] = &[
        export_one::<DaemonBootstrap>,
        export_one::<RpcError>,
        export_one::<ClientFrame>,
        export_one::<ServerFrame>,
        export_one::<WorkspaceMode>,
        export_one::<RuntimeMode>,
        export_one::<InteractionMode>,
        export_one::<ProviderKind>,
        export_one::<ThreadStatus>,
        export_one::<TurnStatus>,
        export_one::<ApprovalStatus>,
        export_one::<ApprovalDecision>,
        export_one::<UserInputStatus>,
        export_one::<UserInputAction>,
        export_one::<PendingRequestKind>,
        export_one::<Project>,
        export_one::<Thread>,
        export_one::<Turn>,
        export_one::<PendingApproval>,
        export_one::<PendingUserInput>,
        export_one::<AttachmentRef>,
        export_one::<PlanEntry>,
        export_one::<InFlightMessage>,
        export_one::<AgentBackgroundTask>,
        export_one::<InFlightSnapshot>,
        export_one::<ThreadEventRecord>,
        export_one::<SystemInfo>,
        export_one::<ToolProbeStatus>,
        export_one::<AcpAgentEnvVar>,
        export_one::<AcpAgentConfig>,
        export_one::<EnvHealth>,
        export_one::<AppSettings>,
        export_one::<DurableEvent>,
        export_one::<EphemeralDelta>,
        export_one::<SystemSettingsGetResult>,
        export_one::<SystemSettingsSetParams>,
        export_one::<SystemSettingsSetResult>,
        export_one::<SystemUiSettingsGetResult>,
        export_one::<SystemUiSettingsSetParams>,
        export_one::<SystemUiSettingsSetResult>,
        export_one::<ProjectListResult>,
        export_one::<ProjectAddParams>,
        export_one::<ProjectAddResult>,
        export_one::<ProjectUpdateParams>,
        export_one::<ProjectUpdateResult>,
        export_one::<ProjectRemoveParams>,
        export_one::<ProjectRemoveResult>,
        export_one::<ThreadListParams>,
        export_one::<ThreadListResult>,
        export_one::<ThreadCreateParams>,
        export_one::<ThreadCreateResult>,
        export_one::<ThreadOrganization>,
        export_one::<ThreadOrganizeAction>,
        export_one::<ThreadOrganizeParams>,
        export_one::<ThreadOrganizeResult>,
        export_one::<ThreadLimitRecoveryParams>,
        export_one::<ThreadLimitRecoveryResult>,
        export_one::<ThreadUsageLimit>,
        export_one::<ThreadSubagentMeta>,
        export_one::<TurnFailureClass>,
        export_one::<ProviderRetryStatus>,
        export_one::<ThreadLinks>,
        export_one::<ThreadSetLinksParams>,
        export_one::<ThreadSetLinksResult>,
        export_one::<GhRunParams>,
        export_one::<GhRunResult>,
        export_one::<ThreadForkParams>,
        export_one::<ThreadForkResult>,
        export_one::<ThreadGenerateTitleParams>,
        export_one::<ThreadGenerateTitleResult>,
        export_one::<ThreadGetParams>,
        export_one::<ThreadMergeBackParams>,
        export_one::<ThreadRetrySetupParams>,
        export_one::<ThreadRetrySetupResult>,
        export_one::<ThreadGetResult>,
        export_one::<ThreadNativeChildWorkParams>,
        export_one::<NativeChildToolCall>,
        export_one::<NativeChildStep>,
        export_one::<NativeChildWork>,
        export_one::<ThreadNativeChildWorkResult>,
        export_one::<ThreadRenameParams>,
        export_one::<ThreadRenameResult>,
        export_one::<ThreadUpdateModelParams>,
        export_one::<ThreadUpdateWorkspaceParams>,
        export_one::<ThreadUpdateWorkspaceResult>,
        export_one::<ThreadUpdateModelResult>,
        export_one::<ThreadSetRuntimeModeParams>,
        export_one::<ThreadSetRuntimeModeResult>,
        export_one::<ThreadSetInteractionModeParams>,
        export_one::<ThreadSetInteractionModeResult>,
        export_one::<ThreadArchiveParams>,
        export_one::<ThreadArchiveResult>,
        export_one::<ThreadDeleteParams>,
        export_one::<ThreadDeleteResult>,
        export_one::<ThreadSubscribeParams>,
        export_one::<ThreadSubscribeResult>,
        export_one::<ThreadHistoryPageParams>,
        export_one::<ThreadHistoryPageResult>,
        export_one::<ThreadUnsubscribeParams>,
        export_one::<ThreadUnsubscribeResult>,
        export_one::<ThreadsSubscribeResult>,
        export_one::<TurnSendParams>,
        export_one::<TurnSendResult>,
        export_one::<TurnInterruptParams>,
        export_one::<TurnInterruptResult>,
        export_one::<TurnForceStopParams>,
        export_one::<TurnForceStopResult>,
        export_one::<TurnFollowUpResult>,
        export_one::<TurnQueueStartParams>,
        export_one::<TurnQueueCancelParams>,
        export_one::<TurnQueueCancelResult>,
        export_one::<TurnQueueReorderParams>,
        export_one::<TurnQueueEditParams>,
        export_one::<TurnQueueResult>,
        export_one::<QueuedMessage>,
        export_one::<ApprovalRespondParams>,
        export_one::<ApprovalRespondResult>,
        export_one::<UserInputRespondParams>,
        export_one::<UserInputRespondResult>,
        export_one::<AgentConfigValue>,
        export_one::<AgentConfigChoice>,
        export_one::<AgentConfigOption>,
        export_one::<AgentSlashCommand>,
        export_one::<AgentAuthState>,
        export_one::<AgentAccount>,
        export_one::<AgentAuthMethodKind>,
        export_one::<AgentAuthMethod>,
        export_one::<AgentProbe>,
        export_one::<AgentProbeParams>,
        export_one::<AgentProbeResult>,
        export_one::<AgentLoginPhase>,
        export_one::<AgentLogin>,
        export_one::<AgentLoginStartParams>,
        export_one::<AgentLoginIdParams>,
        export_one::<AgentLoginInputParams>,
        export_one::<AgentLoginResult>,
        export_one::<AgentLogoutParams>,
        export_one::<AgentInstallPhase>,
        export_one::<AgentInstall>,
        export_one::<AgentInstallParams>,
        export_one::<AgentInstallResult>,
        export_one::<AgentInstallLatest>,
        export_one::<AgentRegistrySearchParams>,
        export_one::<AgentRegistryAgent>,
        export_one::<AgentRegistrySearchResult>,
        export_one::<BlobReadParams>,
        export_one::<BlobReadResult>,
        export_one::<AttachmentCreateUploadParams>,
        export_one::<AttachmentCreateUploadResult>,
        export_one::<AttachmentDeleteParams>,
        export_one::<AttachmentDeleteResult>,
        export_one::<AttachmentInlineInput>,
        export_one::<AttachmentPersistInlineParams>,
        export_one::<AttachmentPersistInlineResult>,
        export_one::<AttachmentCreateAssetUrlParams>,
        export_one::<AttachmentCreateAssetUrlResult>,
        export_one::<ThreadWorktreeOccupantsParams>,
        export_one::<ThreadWorktreeOccupantsResult>,
        export_one::<WorkspaceListEntriesParams>,
        export_one::<WorkspaceEntryItem>,
        export_one::<WorkspaceListEntriesResult>,
        export_one::<WorkspaceReadFileParams>,
        export_one::<WorkspaceReadFileResult>,
        export_one::<WorkspaceWriteFileParams>,
        export_one::<WorkspaceWriteFileResult>,
        export_one::<WorkspaceSearchEntriesParams>,
        export_one::<WorkspaceSearchEntriesResult>,
        export_one::<WorkspaceSearchContentsParams>,
        export_one::<WorkspaceContentMatchRange>,
        export_one::<WorkspaceContentMatch>,
        export_one::<WorkspaceSearchContentsResult>,
        export_one::<WorkspaceListIgnoredParams>,
        export_one::<WorkspaceIgnoredFile>,
        export_one::<WorkspaceListIgnoredResult>,
        export_one::<WorkspaceGetMetadataParams>,
        export_one::<WorkspacePathMetadata>,
        export_one::<WorkspaceGetMetadataResult>,
        export_one::<GitCwdParams>,
        export_one::<GitStatusFileStat>,
        export_one::<GitStatusResult>,
        export_one::<GitListRefsParams>,
        export_one::<GitRefItem>,
        export_one::<GitListRefsResult>,
        export_one::<GitCreateRefParams>,
        export_one::<GitCreateRefResult>,
        export_one::<GitSwitchRefParams>,
        export_one::<GitSwitchRefResult>,
        export_one::<GitPullResult>,
        export_one::<GitCreateWorktreeParams>,
        export_one::<GitCreateWorktreeResult>,
        export_one::<GitRemoveWorktreeParams>,
        export_one::<GitRemoveWorktreeResult>,
        export_one::<GitBranchMergedParams>,
        export_one::<GitBranchMergedResult>,
        export_one::<GitDiffFileFilter>,
        export_one::<GitDiffPreviewParams>,
        export_one::<GitDiffFileStat>,
        export_one::<GitDiffSource>,
        export_one::<GitDiffPreviewResult>,
        export_one::<GitDiffFileContentsParams>,
        export_one::<GitDiffFileContentsResult>,
        export_one::<GitBranchCommitsParams>,
        export_one::<GitBranchCommit>,
        export_one::<GitBranchCommitsResult>,
        export_one::<GitStageHunkParams>,
        export_one::<GitDiscardFileParams>,
        export_one::<GitCommitStyle>,
        export_one::<GitRunStackedActionParams>,
        export_one::<GitRunStackedActionResult>,
        export_one::<GitResolvePullRequestParams>,
        export_one::<GitResolvePullRequestResult>,
        export_one::<GitPreparePullRequestThreadParams>,
        export_one::<GitPreparePullRequestThreadResult>,
        export_one::<WorktreeSetupStage>,
        export_one::<WorktreeSetupSnapshot>,
        export_one::<WorktreeSetupThreadParams>,
        export_one::<WorktreeSetupCancelResult>,
        export_one::<PtyOpenParams>,
        export_one::<PtyAttachParams>,
        export_one::<PtyObserveParams>,
        export_one::<PtyDetachParams>,
        export_one::<PtyWriteParams>,
        export_one::<PtyResizeParams>,
        export_one::<PtyClearParams>,
        export_one::<PtyCloseParams>,
        export_one::<PtyCreditParams>,
        export_one::<PtySessionSnapshot>,
        export_one::<PtyAttachResult>,
        export_one::<PtySummary>,
        export_one::<PtyListResult>,
        export_one::<PtyLifecycleEvent>,
        export_one::<PtyMetadataEvent>,
        export_one::<ApprovalRuleCandidate>,
        export_one::<ApprovalRuleDecision>,
        export_one::<ApprovalRuleRecord>,
        export_one::<ApprovalRulesListParams>,
        export_one::<ApprovalRulesListResult>,
        export_one::<ApprovalRulesUpsertParams>,
        export_one::<ApprovalRulesUpsertResult>,
        export_one::<ApprovalRulesDeleteParams>,
        export_one::<ApprovalRulesDeleteResult>,
        export_one::<CheckpointFileSummary>,
        export_one::<TurnRollbackParams>,
        export_one::<TurnRollbackResult>,
        export_one::<GitTurnDiffParams>,
        export_one::<GitTurnDiffResult>,
        export_one::<GitPullRequestStatus>,
        export_one::<GitPrStatusParams>,
        export_one::<GitPrStatusResult>,
        export_one::<ClaudeSettingsSource>,
        export_one::<SystemEnvHealthParams>,
        export_one::<ThreadSearchMessagesParams>,
        export_one::<ThreadSearchMatch>,
        export_one::<ThreadSearchMessagesResult>,
        export_one::<ThreadToolOutputParams>,
        export_one::<ThreadToolOutputResult>,
        export_one::<SystemKeybindingsGetResult>,
        export_one::<SystemKeybindingsSetParams>,
        export_one::<SystemKeybindingsSetResult>,
        export_one::<ProjectEnsureScratchResult>,
        export_one::<UsageSummaryParams>,
        export_one::<UsageSummary>,
        export_one::<UsagePricing>,
        export_one::<AgentUsageLimits>,
        export_one::<ProjectCreateNewParams>,
        export_one::<ProjectCreateNewResult>,
        export_one::<GitCloneParams>,
        export_one::<GitCloneJobSnapshot>,
        export_one::<GitCloneResult>,
        export_one::<GitCloneActionParams>,
        export_one::<GitCloneActionResult>,
        export_one::<GitCloneListResult>,
        export_one::<GitLookupRepositoryParams>,
        export_one::<GitProjectIdentitiesParams>,
        export_one::<BranchNamingModeParam>,
        export_one::<AgentSkill>,
        export_one::<AgentListSkillsParams>,
        export_one::<AgentSkillList>,
        export_one::<AgentListSkillsResult>,
        export_one::<ProjectTrackedFolder>,
        export_one::<WorkspaceListFoldersParams>,
        export_one::<WorkspaceFolderInfo>,
        export_one::<WorkspaceListFoldersResult>,
        export_one::<WorkspaceScanFoldersParams>,
        export_one::<WorkspaceScannedFolderInfo>,
        export_one::<WorkspaceScanFoldersResult>,
        export_one::<WorkspaceFindFaviconParams>,
        export_one::<WorkspaceFindFaviconResult>,
        export_one::<WorkspaceAppIconParams>,
        export_one::<WorkspaceAppIconResult>,
        export_one::<SystemBackgroundStatus>,
        export_one::<WorktreeSubmodulesMode>,
        export_one::<ThreadGenerateBranchNameParams>,
        export_one::<ThreadGenerateBranchNameResult>,
        export_one::<GitProjectIdentity>,
        export_one::<GitProjectIdentitiesResult>,
        export_one::<GitRepositoryInfo>,
        export_one::<GitPublishRepositoryParams>,
        export_one::<GitPublishRepositoryResult>,
        export_one::<GhAuthAccount>,
        export_one::<SystemSourceControlDiscoveryResult>,
        export_one::<LocalServerTerminalAttribution>,
        export_one::<LocalServerAgentAttribution>,
        export_one::<DiscoveredLocalServerInfo>,
        export_one::<LocalServersListResult>,
        export_one::<TelemetryConsent>,
        export_one::<TelemetryDisabledReason>,
        export_one::<TelemetryStatusResult>,
        export_one::<TelemetrySetConsentParams>,
        export_one::<TelemetrySetConsentResult>,
        export_one::<TelemetryUiEventKind>,
        export_one::<TelemetryTrackParams>,
        export_one::<TelemetryTrackResult>,
        export_one::<TaskThreadMode>,
        export_one::<TaskModelSelection>,
        export_one::<ScheduledTaskSchedule>,
        export_one::<ScheduledTaskRunStatus>,
        export_one::<ScheduledTaskWebhookEndpoint>,
        export_one::<ScheduledTask>,
        export_one::<ScheduledTaskListInput>,
        export_one::<ScheduledTaskListResult>,
        export_one::<ScheduledTaskUpsertSchedule>,
        export_one::<ScheduledTaskUpsertInput>,
        export_one::<ScheduledTaskSetEnabledInput>,
        export_one::<ScheduledTaskDeleteInput>,
        export_one::<ScheduledTaskRunNowInput>,
        export_one::<ScheduledTaskMutationResult>,
        export_one::<ScheduledTaskDeleteResult>,
        export_one::<ScheduledTaskRunNowResult>,
        export_one::<ScheduledTaskRotateWebhookTokenInput>,
        export_one::<ScheduledTaskWebhookDeliverySummary>,
        export_one::<ScheduledTaskListWebhookDeliveriesInput>,
        export_one::<ScheduledTaskListWebhookDeliveriesResult>,
        export_one::<ScheduledTaskGetWebhookDeliveryInput>,
        export_one::<ScheduledTaskWebhookDelivery>,
        export_one::<ScheduledTaskGetWebhookDeliveryResult>,
        export_one::<AutomationTrigger>,
        export_one::<AutomationCondition>,
        export_one::<AutomationAction>,
        export_one::<Automation>,
        export_one::<AutomationRunStatus>,
        export_one::<AutomationRun>,
        export_one::<AutomationListInput>,
        export_one::<AutomationListResult>,
        export_one::<AutomationUpsertInput>,
        export_one::<AutomationMutationResult>,
        export_one::<AutomationSetEnabledInput>,
        export_one::<AutomationDeleteInput>,
        export_one::<AutomationDeleteResult>,
        export_one::<AutomationRunNowInput>,
        export_one::<AutomationRunNowResult>,
        export_one::<AutomationListRunsInput>,
        export_one::<AutomationListRunsResult>,
        export_one::<WorkflowDefinition>,
        export_one::<WorkflowStepDefinition>,
        export_one::<WorkflowDefinitionProblem>,
        export_one::<WorkflowDefinitionFile>,
        export_one::<WorkflowDefinitionFiles>,
        export_one::<WorkflowDefinitionGetInput>,
        export_one::<WorkflowDefinitionSaveInput>,
        export_one::<WorkflowDefinitionDeleteInput>,
        export_one::<WorkflowDefinitionChangeResult>,
        export_one::<WorkflowRunStatus>,
        export_one::<WorkflowRunSubject>,
        export_one::<WorkflowRun>,
        export_one::<WorkflowStep>,
        export_one::<WorkflowQuestion>,
        export_one::<WorkflowQuestionThread>,
        export_one::<WorkflowSummary>,
        export_one::<WorkflowSummaryAsk>,
        export_one::<WorkflowRunsSnapshot>,
        export_one::<WorkflowDefinitionState>,
        export_one::<WorkflowCounts>,
        export_one::<WorkflowRunGetInput>,
        export_one::<WorkflowRunDetail>,
        export_one::<WorkflowRunReference>,
        export_one::<WorkflowRunsAboutInput>,
        export_one::<WorkflowRunsAbout>,
        export_one::<WorkflowAnswerInput>,
        export_one::<WorkflowRunResumeInput>,
        export_one::<WorkflowRunCancelInput>,
        export_one::<WorkflowRunsSubscribeInput>,
    ];
    for exporter in exporters {
        if let Err(err) = exporter(&generated_dir) {
            return Err(err);
        }
    }

    let mut generated_files = BTreeSet::new();
    if let Err(err) = collect_ts_files(&generated_dir, &generated_dir, &mut generated_files) {
        return Err(err);
    }

    let mut index_lines = vec![
        "// Auto-generated by `cargo run -p kingscode-protocol --bin export_ts`. Do not edit manually."
            .to_string(),
        format!("export const PROTOCOL_VERSION = {PROTOCOL_VERSION} as const;"),
    ];

    for rel in generated_files {
        let Some(stem) = rel.with_extension("").to_str().map(str::to_string) else {
            return Err(format!(
                "non-UTF-8 generated binding path: {}",
                rel.display()
            ));
        };
        let import_path = stem.replace('\\', "/");
        if import_path == "serde_json/JsonValue" {
            index_lines.push(
                "export type { JsonValue } from \"./generated/serde_json/JsonValue\";".to_string(),
            );
        } else {
            let Some(type_name) = rel
                .file_stem()
                .and_then(|name| name.to_str())
                .map(str::to_string)
            else {
                return Err(format!("invalid generated filename: {}", rel.display()));
            };
            index_lines.push(format!(
                "export type {{ {type_name} }} from \"./generated/{import_path}\";"
            ));
        }
    }
    index_lines.push(String::new());

    let index_path = package_src_dir.join("index.ts");
    if let Err(err) = fs::write(&index_path, index_lines.join("\n")) {
        return Err(format!("failed to write {}: {err}", index_path.display()));
    }

    Ok(())
}

/// Collects every `.ts` file under `package_src_dir` recursively mapped to its contents.
pub fn snapshot_ts_tree(package_src_dir: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let mut files = BTreeSet::new();
    if let Err(err) = collect_ts_files(package_src_dir, package_src_dir, &mut files) {
        return Err(err);
    }
    let mut result = Vec::with_capacity(files.len());
    for rel in files {
        let abs = package_src_dir.join(&rel);
        let content = match fs::read_to_string(&abs) {
            Ok(content) => content,
            Err(err) => return Err(format!("failed to read {}: {err}", abs.display())),
        };
        result.push((rel, content));
    }
    Ok(result)
}
