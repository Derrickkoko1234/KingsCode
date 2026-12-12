// Follows a thread projection for one session and restores its loaded window after reconnecting.
import type {
  GitDiffPreviewResult,
  GitStageHunkParams,
  PreviewOpenTunnelParams,
} from "@kingscode/protocol";
import {
  applyThreadHistoryPage,
  applyThreadStreamItem,
  initialThreadStreamState,
  type ThreadStreamState,
} from "@t3tools/client-runtime/state/thread-stream";
import type {
  AssetCreateUrlInput,
  DiscoveredLocalServer,
  GitActionProgressEvent,
  GitRunStackedActionInput,
  GitRunStackedActionResult,
  HostResourcesSnapshot,
  OrchestrationGetFullThreadDiffInput,
  OrchestrationGetFullThreadDiffResult,
  OrchestrationGetTurnDiffInput,
  OrchestrationGetTurnDiffResult,
  OrchestrationV2Command,
  OrchestrationV2ForceStopThreadInput,
  OrchestrationV2ForceStopThreadResult,
  OrchestrationV2PromptSuggestion,
  OrchestrationV2ThreadHistoryPage,
  OrchestrationV2ThreadLaunchInput,
  OrchestrationV2ThreadLaunchResult,
  OrchestrationV2ThreadStreamItem,
  OrchestrationV2ThreadTitles,
  ProjectListEntriesInput,
  ProjectListEntriesResult,
  ProjectReadFileInput,
  ProjectReadFileResult,
  ProjectSearchEntriesInput,
  ProjectSearchEntriesResult,
  ProviderInstanceId,
  SecretRequestAnswerInput,
  ServerConfig,
  TerminalAttachInput,
  TerminalAttachStreamEvent,
  TerminalCloseInput,
  TerminalOpenInput,
  TerminalResizeInput,
  TerminalSessionSnapshot,
  TerminalSummary,
  TerminalWriteInput,
  ThreadId,
  VcsCreateRefInput,
  VcsCreateRefResult,
  VcsListRefsInput,
  VcsListRefsResult,
  VcsPullResult,
  VcsStatusResult,
  VcsSwitchRefInput,
  VcsSwitchRefResult,
} from "@t3tools/contracts";
import type { PullRequestSession } from "./pullRequests.ts";
import type { PeerLinkSession } from "./watchPeerThread.ts";

import type { AttachmentUploadSession } from "./composerAttachments.ts";
import type { AuthorizedClientsSession } from "./authorizedClients.ts";
import type { AutomationSession } from "./automations.ts";
import type { BotSession } from "./bots.ts";
import type { NotificationSession } from "./notifications.ts";
import type { PreviewTunnel } from "./devServerPreview.ts";

export interface ThreadSession extends AttachmentUploadSession {
  /** Reads and operates automations over the machine's existing socket. */
  readonly automations: AutomationSession;
  /** Reads the machine’s bots and opens their chats. */
  readonly bots: BotSession;
  /** Reads and acts on the machine’s notification inbox. */
  readonly notifications: NotificationSession;
  readonly authorizedClients: AuthorizedClientsSession;
  readonly pullRequests: PullRequestSession;
  readonly peerLinks: PeerLinkSession;
  readonly getThreadTitles: (
    threadIds: readonly ThreadId[],
    signal: AbortSignal,
  ) => Promise<typeof OrchestrationV2ThreadTitles.Type>;
  readonly subscribe: (
    threadId: ThreadId,
    onItems: (items: readonly OrchestrationV2ThreadStreamItem[]) => void,
    onEnd: (reason: "missing" | "error") => void,
  ) => () => void;
  readonly loadHistory: (
    threadId: ThreadId,
    cursor: string,
  ) => Promise<OrchestrationV2ThreadHistoryPage | null>;
  readonly dispatch: (command: OrchestrationV2Command) => Promise<void>;
  /** Kills the agent of a turn that ignored Stop. `runId` keeps it from hitting a newer run. */
  readonly forceStopThread: (
    input: OrchestrationV2ForceStopThreadInput,
  ) => Promise<OrchestrationV2ForceStopThreadResult>;
  /** Follows the provider's predicted next prompt for the thread; null while there is none. */
  readonly subscribePromptSuggestion: (
    threadId: ThreadId,
    onSuggestion: (suggestion: OrchestrationV2PromptSuggestion) => void,
  ) => () => void;
  /** Observes the live provider catalog, quota readings and settings on this socket. */
  readonly subscribeServerConfig: (
    onConfig: (config: ServerConfig) => void,
    onEnd?: () => void,
  ) => () => void;
  /** Refreshes provider readings for the Usage screen, as web's Limits view does. */
  readonly refreshUsageProviders: () => Promise<void>;
  /** Samples CPU, memory and disk. A missing endpoint or scope returns null. */
  readonly getHostResources: (signal: AbortSignal) => Promise<HostResourcesSnapshot | null>;
  readonly refreshComposerProviders: (input: {
    readonly instanceId: ProviderInstanceId;
    readonly cwd: string;
  }) => Promise<void>;
  /** Creates a thread and sends its first message in one request, as desktop's composer does. */
  readonly launchThread: (
    input: OrchestrationV2ThreadLaunchInput,
  ) => Promise<OrchestrationV2ThreadLaunchResult>;
  readonly answerSecret: (input: SecretRequestAnswerInput) => Promise<void>;
  readonly listEntries: (
    input: ProjectListEntriesInput,
    signal: AbortSignal,
  ) => Promise<ProjectListEntriesResult>;
  readonly searchEntries: (
    input: ProjectSearchEntriesInput,
    signal: AbortSignal,
  ) => Promise<ProjectSearchEntriesResult>;
  readonly readFile: (
    input: ProjectReadFileInput,
    signal: AbortSignal,
  ) => Promise<ProjectReadFileResult>;
  readonly getFullThreadDiff: (
    input: OrchestrationGetFullThreadDiffInput,
    signal: AbortSignal,
  ) => Promise<OrchestrationGetFullThreadDiffResult>;
  /** Signs a short-lived daemon URL for an attachment, such as an agent's HTML render. */
  readonly createAssetUrl: (input: AssetCreateUrlInput, signal: AbortSignal) => Promise<string>;
  readonly getTurnDiff: (
    input: OrchestrationGetTurnDiffInput,
    signal: AbortSignal,
  ) => Promise<OrchestrationGetTurnDiffResult>;
  readonly subscribeGitStatus: (
    cwd: string,
    onStatus: (status: VcsStatusResult) => void,
    onError: () => void,
  ) => () => void;
  readonly runGitAction: (
    input: GitRunStackedActionInput,
    onProgress: (event: GitActionProgressEvent) => void,
  ) => Promise<GitRunStackedActionResult>;
  readonly pull: (cwd: string) => Promise<VcsPullResult>;
  readonly listRefs: (input: VcsListRefsInput) => Promise<VcsListRefsResult>;
  readonly switchRef: (input: VcsSwitchRefInput) => Promise<VcsSwitchRefResult>;
  readonly createRef: (input: VcsCreateRefInput) => Promise<VcsCreateRefResult>;
  /** Reads one file's working-tree patch against HEAD, including an untracked file's. */
  readonly readWorkingTreeFileDiff: (
    cwd: string,
    path: string,
    signal?: AbortSignal,
  ) => Promise<GitDiffPreviewResult>;
  /** Applies a patch to the index only (`git apply --cached`). The working tree is untouched. */
  readonly stageGitHunk: (input: GitStageHunkParams) => Promise<void>;
  readonly listTerminals: (
    threadId: ThreadId,
    onList: (terminals: readonly TerminalSummary[]) => void,
    onError: () => void,
  ) => () => void;
  readonly openTerminal: (input: TerminalOpenInput) => Promise<TerminalSessionSnapshot>;
  readonly attachTerminal: (
    input: TerminalAttachInput,
    onEvent: (event: TerminalAttachStreamEvent) => void,
    onError: () => void,
  ) => () => void;
  readonly writeTerminal: (input: TerminalWriteInput) => Promise<void>;
  readonly resizeTerminal: (input: TerminalResizeInput) => Promise<void>;
  readonly closeTerminal: (input: TerminalCloseInput) => Promise<void>;
  readonly subscribeDevServers: (
    onServers: (servers: readonly DiscoveredLocalServer[]) => void,
    onError: () => void,
  ) => () => void;
  readonly openPreviewTunnel: (
    input: PreviewOpenTunnelParams,
    useNativeRelay?: boolean,
  ) => Promise<PreviewTunnel>;
}

export interface ThreadView {
  readonly stream: ThreadStreamState;
  readonly status: "loading" | "live" | "missing" | "error";
  readonly historyStatus: "idle" | "loading" | "error";
}

export const initialThreadView: ThreadView = {
  stream: initialThreadStreamState,
  status: "loading",
  historyStatus: "idle",
};

function needsHistoryRestore(current: ThreadStreamState, previous: ThreadStreamState) {
  if (current.historyCursor === null || current.historyCursor === previous.historyCursor)
    return false;
  if (previous.historyCursor === null) return true;
  const oldest = previous.projection?.visibleTurnItems[0];
  return (
    oldest !== undefined &&
    !current.projection?.visibleTurnItems.some(
      (row) =>
        row.sourceItemId === oldest.sourceItemId && row.sourceThreadId === oldest.sourceThreadId,
    )
  );
}

/** Uses the new session's snapshot and pages to the previously visible history before replacing it. */
export function watchThread(
  session: Pick<ThreadSession, "subscribe" | "loadHistory">,
  threadId: ThreadId,
  previous: ThreadStreamState,
  publish: (view: ThreadView) => void,
) {
  let stream = initialThreadStreamState;
  let isRestoring = previous.projection !== null;
  let historyStatus: ThreadView["historyStatus"] = "idle";
  let hasEnded = false;
  publish({ ...initialThreadView, stream: previous });

  function end(reason: "missing" | "error") {
    hasEnded = true;
    publish({
      status: reason,
      stream: reason === "missing" ? initialThreadStreamState : isRestoring ? previous : stream,
      historyStatus: "idle",
    });
  }

  function publishProjection() {
    publish({ status: "live", stream, historyStatus });
  }

  async function loadEarlier() {
    if (hasEnded || historyStatus === "loading" || stream.historyCursor === null) return;
    historyStatus = "loading";
    if (isRestoring) publish({ ...initialThreadView, stream: previous });
    else publishProjection();
    try {
      do {
        const cursor: string | null = stream.historyCursor;
        if (cursor === null) break;
        const page = await session.loadHistory(threadId, cursor);
        if (hasEnded) return;
        // A newer snapshot can already include the page and its updated cursor.
        if (cursor !== stream.historyCursor) continue;
        if (!page || (page.hasMoreHistory && (!page.nextCursor || page.nextCursor === cursor))) {
          throw new Error("History did not advance.");
        }
        stream = applyThreadHistoryPage(stream, cursor, page);
      } while (isRestoring && needsHistoryRestore(stream, previous));
      isRestoring = false;
      historyStatus = "idle";
      publishProjection();
    } catch {
      if (hasEnded) return;
      historyStatus = "error";
      if (isRestoring) {
        publish({ status: "error", stream: previous, historyStatus: "idle" });
      } else {
        publishProjection();
      }
    }
  }

  const unsubscribe = session.subscribe(
    threadId,
    (items) => {
      if (hasEnded) return;
      const before = stream;
      for (const item of items) {
        if (
          (item.kind === "event" &&
            item.sequence > stream.sequence &&
            item.event.type === "thread.deleted") ||
          (item.kind === "snapshot" && item.projection.thread.deletedAt !== null)
        ) {
          end("missing");
          return;
        }
        stream = applyThreadStreamItem(stream, item);
      }
      if (stream.projection === null || stream === before) return;
      if (isRestoring) {
        if (historyStatus === "loading") return;
        if (needsHistoryRestore(stream, previous)) {
          if (historyStatus === "idle") void loadEarlier();
          return;
        }
        isRestoring = false;
      }
      publishProjection();
    },
    (reason) => {
      if (!hasEnded) end(reason);
    },
  );

  return {
    loadEarlier,
    stop() {
      hasEnded = true;
      unsubscribe();
    },
  };
}
