// Pure rules behind the thread's queue, rewind, fork, force stop and prompt suggestion controls.
// The command shapes match web's client-runtime commands, which the KingsCode adapter translates.
import type {
  RollbackConfirmationDetails,
  RollbackConfirmationOverrides,
} from "@kingscode/client/rollbackConfirmation";
import { repositoryCheckpointScopeIds } from "@t3tools/client-runtime/state/thread-repositories";
import type {
  CheckpointId,
  CheckpointScopeId,
  CommandId,
  MessageId,
  OrchestrationMessageContext,
  OrchestrationV2Command,
  OrchestrationV2ForceStopThreadResult,
  OrchestrationV2PromptSuggestion,
  OrchestrationV2ThreadProjection,
  RunId,
  ThreadId,
} from "@t3tools/contracts";
import { ATTACHMENT_ONLY_BOOTSTRAP_PROMPT } from "@t3tools/shared/composerContextReferences";
import { latestExecutedRun } from "@t3tools/shared/orchestrationV2ThreadError";

/** Where a user message's rewind returns the thread, and the text it puts back in the composer. */
export interface RewindTarget {
  readonly messageId: MessageId;
  readonly text: string;
  readonly checkpointId: CheckpointId;
  readonly scopeId: CheckpointScopeId;
  /** Only a ready snapshot can restore workspace files; the others rewind the conversation. */
  readonly canRestoreFiles: boolean;
}

export interface MessageControls {
  readonly rewind?: RewindTarget;
  readonly forkRunId?: RunId;
}

type ControlsProjection = Pick<
  OrchestrationV2ThreadProjection,
  "thread" | "runs" | "messages" | "checkpoints" | "checkpointScopes" | "visibleTurnItems"
>;

/**
 * Rewind and fork actions by timeline row key (`threadId:itemId`, as `buildTimelineRows` keys
 * message rows). A turn-starting user message rewinds to the checkpoint before its run, as web
 * does; inherited history belongs to the source thread and gets neither. Fork is offered on the
 * last reply of each completed run. While a run is active nothing rewinds, since the server
 * requires the turn to stop first, and a paged window cannot tell its first run is the start.
 */
export function deriveMessageControls(
  projection: ControlsProjection,
  input: { readonly running: boolean; readonly hasMoreHistory: boolean },
): ReadonlyMap<string, MessageControls> {
  // A tracked repository's baseline also sits at ordinal zero; it is never a rewind target.
  const repositoryScopeIds = repositoryCheckpointScopeIds(projection.checkpointScopes);
  const rewindable = projection.checkpoints.filter(
    (checkpoint) => checkpoint.status !== "stale" && !repositoryScopeIds.has(checkpoint.scopeId),
  );
  const turnCountByRunId = new Map<RunId, number>();
  for (const checkpoint of rewindable) {
    if (checkpoint.runId !== null && checkpoint.appRunOrdinal !== null) {
      turnCountByRunId.set(checkpoint.runId, checkpoint.appRunOrdinal);
    }
  }
  const completedRunIds = new Set(
    projection.runs.filter(({ status }) => status === "completed").map(({ id }) => id),
  );
  const controls = new Map<string, MessageControls>();
  const lastReplyKeyByRunId = new Map<RunId, string>();
  const targetTurnCountByRunId = new Map<RunId, number | undefined>();
  let previousRunId: RunId | null = null;
  for (const { item, visibility, sourceThreadId, sourceItemId } of projection.visibleTurnItems) {
    if (visibility === "inherited" || sourceThreadId !== projection.thread.id) continue;
    if (item.runId === null) continue;
    const key = `${sourceThreadId}:${sourceItemId}`;
    // Run ordinals keep increasing after a rewind; only visible runs define predecessors.
    if (!targetTurnCountByRunId.has(item.runId)) {
      targetTurnCountByRunId.set(
        item.runId,
        previousRunId === null
          ? input.hasMoreHistory
            ? undefined
            : 0
          : turnCountByRunId.get(previousRunId),
      );
      previousRunId = item.runId;
    }
    if (item.type === "assistant_message") {
      if (item.status === "completed" && completedRunIds.has(item.runId)) {
        lastReplyKeyByRunId.set(item.runId, key);
      }
      continue;
    }
    if (item.type !== "user_message" || input.running) continue;
    if (item.inputIntent !== "turn_start" && item.inputIntent !== "queued_turn") continue;
    const turnCount = targetTurnCountByRunId.get(item.runId);
    const checkpoint =
      turnCount === undefined
        ? undefined
        : rewindable.findLast((candidate) =>
            turnCount === 0
              ? candidate.ordinalWithinScope === 0 && candidate.appRunOrdinal === null
              : candidate.appRunOrdinal === turnCount,
          );
    if (!checkpoint) continue;
    controls.set(key, {
      rewind: {
        messageId: item.messageId,
        // A deduplicated item omits its text; the message record keeps it.
        text: projection.messages.find(({ id }) => id === item.messageId)?.text ?? item.text,
        checkpointId: checkpoint.id,
        scopeId: checkpoint.scopeId,
        canRestoreFiles: checkpoint.status === "ready",
      },
    });
  }
  for (const [runId, key] of lastReplyKeyByRunId) {
    controls.set(key, { ...controls.get(key), forkRunId: runId });
  }
  return controls;
}

/** The rollback web dispatches for a rewind; overrides travel separately by command id. */
export function buildRewindCommand(input: {
  readonly threadId: ThreadId;
  readonly commandId: CommandId;
  readonly target: RewindTarget;
  readonly restoreFiles: boolean;
}): Extract<OrchestrationV2Command, { type: "checkpoint.rollback" }> {
  return {
    type: "checkpoint.rollback",
    restoreFiles: input.restoreFiles,
    commandId: input.commandId,
    threadId: input.threadId,
    scopeId: input.target.scopeId,
    checkpointId: input.target.checkpointId,
  };
}

/** Lifts only the check the daemon asked to confirm, as web's force-confirm dialog does. */
export function confirmedRollbackOverrides(
  details: RollbackConfirmationDetails,
  current: RollbackConfirmationOverrides,
): RollbackConfirmationOverrides {
  return {
    ...current,
    ...(details.reason === "too_many_deletions"
      ? { allowLargeDelete: true }
      : details.reason === "safety_snapshot_aborted"
        ? { allowWithoutSafetySnapshot: true }
        : {}),
  };
}

/** Forks a new thread from the end of `runId`, as web's "Fork from here" does. */
export function buildForkCommand(input: {
  readonly commandId: CommandId;
  readonly sourceThreadId: ThreadId;
  readonly targetThreadId: ThreadId;
  readonly runId: RunId;
  readonly title: string;
}): Extract<OrchestrationV2Command, { type: "thread.fork" }> {
  const title = input.title.trim();
  return {
    type: "thread.fork",
    commandId: input.commandId,
    createdBy: "user",
    creationSource: "mobile",
    sourceThreadId: input.sourceThreadId,
    targetThreadId: input.targetThreadId,
    sourcePoint: { type: "run", runId: input.runId },
    ...(title === "" ? {} : { title: `${title} fork` }),
  };
}

/**
 * Replaces a queued message's text. Attachments are left out so the server keeps them, and the
 * message's context records are sent back unchanged so its references survive the edit.
 * Returns null when nothing would remain to send; remove the message instead.
 */
export function buildQueuedRunEditCommand(input: {
  readonly threadId: ThreadId;
  readonly commandId: CommandId;
  readonly runId: RunId;
  readonly text: string;
  readonly hasAttachments: boolean;
  readonly context?: OrchestrationMessageContext;
}): Extract<OrchestrationV2Command, { type: "queued-run.edit" }> | null {
  const text = input.text.trim();
  if (!text && !input.hasAttachments) return null;
  return {
    type: "queued-run.edit",
    commandId: input.commandId,
    threadId: input.threadId,
    runId: input.runId,
    text: text || ATTACHMENT_ONLY_BOOTSTRAP_PROMPT,
    ...(input.context === undefined ? {} : { context: input.context }),
  };
}

/**
 * The reorder that moves the queued run at `index` one place up or down, or null at the edge.
 * The daemon inserts before `beforeRunId`, or at the end when it is null.
 */
export function queuedRunMove(
  runIds: readonly RunId[],
  index: number,
  direction: "up" | "down",
): { readonly runId: RunId; readonly beforeRunId: RunId | null } | null {
  const runId = runIds[index];
  if (runId === undefined) return null;
  if (direction === "up") {
    const before = runIds[index - 1];
    return before === undefined ? null : { runId, beforeRunId: before };
  }
  if (index >= runIds.length - 1) return null;
  return { runId, beforeRunId: runIds[index + 2] ?? null };
}

/**
 * The suggestion while the run that produced it is the thread's latest run that ran, and it
 * completed. A queued message cancelled before it started does not count as that run.
 */
export function offeredPromptSuggestion(
  suggestion: OrchestrationV2PromptSuggestion | undefined,
  runs: OrchestrationV2ThreadProjection["runs"],
): string | null {
  if (!suggestion) return null;
  const run = latestExecutedRun(runs);
  return run?.id === suggestion.runId && run.status === "completed" ? suggestion.text : null;
}

/** What to tell the user after a force stop that did not simply kill the agent. */
export function forceStopOutcomeNotice(result: OrchestrationV2ForceStopThreadResult) {
  switch (result.outcome) {
    case "releasing":
      return "Turn stopped. The agent is still shutting down.";
    case "shared":
      return "Turn stopped. The agent process kept running because other threads use it.";
    case "killed":
    case "released":
      return undefined;
  }
}
