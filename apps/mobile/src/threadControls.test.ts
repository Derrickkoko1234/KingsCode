import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CheckpointId,
  CheckpointRef,
  CheckpointScopeId,
  CommandId,
  MessageId,
  NodeId,
  ProjectId,
  ProviderInstanceId,
  RunId,
  ThreadId,
  TurnItemId,
  type OrchestrationMessageContext,
  type OrchestrationV2Checkpoint,
  type OrchestrationV2Run,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2TurnItem,
} from "@t3tools/contracts";
import { ATTACHMENT_ONLY_BOOTSTRAP_PROMPT } from "@t3tools/shared/composerContextReferences";
import { makeUnsafe } from "effect/DateTime";

import {
  buildForkCommand,
  buildQueuedRunEditCommand,
  buildRewindCommand,
  confirmedRollbackOverrides,
  deriveMessageControls,
  offeredPromptSuggestion,
  queuedRunMove,
} from "./threadControls.ts";
import { buildTimelineRows } from "./threadTimeline.ts";

const threadId = ThreadId.make("thread");
const otherThreadId = ThreadId.make("parent");
const timestamp = makeUnsafe(0);
const providerInstanceId = ProviderInstanceId.make("codex");
const scopeId = CheckpointScopeId.make("root-scope");

function makeRun(ordinal: number, status: OrchestrationV2Run["status"]): OrchestrationV2Run {
  return {
    id: RunId.make(`run-${ordinal}`),
    threadId,
    ordinal,
    providerInstanceId,
    modelSelection: { instanceId: providerInstanceId, model: "model" },
    providerThreadId: null,
    userMessageId: MessageId.make(`user-${ordinal}`),
    rootNodeId: null,
    activeAttemptId: null,
    status,
    requestedAt: timestamp,
    startedAt: status === "queued" ? null : timestamp,
    completedAt: status === "completed" ? timestamp : null,
    checkpointId: null,
    contextHandoffId: null,
  };
}

function makeCheckpoint(
  id: string,
  runId: RunId | null,
  ordinal: number,
  status: OrchestrationV2Checkpoint["status"] = "ready",
): OrchestrationV2Checkpoint {
  return {
    id: CheckpointId.make(id),
    threadId,
    scopeId,
    runId,
    nodeId: NodeId.make("root"),
    parentCheckpointId: null,
    ordinalWithinScope: ordinal,
    appRunOrdinal: runId === null ? null : ordinal,
    ref: CheckpointRef.make(id),
    status,
    files: [],
    capturedAt: timestamp,
  };
}

function baseItem(id: string, ordinal: number, runId: RunId, source = threadId) {
  return {
    id: TurnItemId.make(id),
    threadId: source,
    runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: "completed",
    title: null,
    startedAt: null,
    completedAt: null,
    updatedAt: timestamp,
  } as const;
}

function userMessage(id: string, ordinal: number, runId: RunId, source = threadId) {
  return {
    ...baseItem(id, ordinal, runId, source),
    type: "user_message",
    createdBy: "user",
    creationSource: "web",
    messageId: MessageId.make(id),
    inputIntent: "turn_start",
    text: `${id} text`,
    attachments: [],
  } as const;
}

function reply(id: string, ordinal: number, runId: RunId) {
  return {
    ...baseItem(id, ordinal, runId),
    type: "assistant_message",
    messageId: MessageId.make(id),
    text: id,
    streaming: false,
  } as const;
}

function makeProjection(input: {
  readonly items: readonly OrchestrationV2TurnItem[];
  readonly runs: readonly OrchestrationV2Run[];
  readonly checkpoints: readonly OrchestrationV2Checkpoint[];
}) {
  return {
    thread: {
      id: threadId,
      projectId: ProjectId.make("project"),
      title: "Thread",
      createdBy: "user",
      creationSource: "web",
      providerInstanceId,
      modelSelection: { instanceId: providerInstanceId, model: "model" },
      runtimeMode: "full-access",
      interactionMode: "default",
      lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: threadId },
      branch: null,
      worktreePath: null,
      activeProviderThreadId: null,
      forkedFrom: null,
      createdAt: timestamp,
      updatedAt: timestamp,
      archivedAt: null,
      settledOverride: null,
      settledAt: null,
      lastVisitedAt: null,
      deletedAt: null,
    },
    runs: input.runs,
    messages: [],
    runtimeRequests: [],
    turnItems: input.items,
    checkpointScopes: [],
    checkpoints: input.checkpoints,
    visibleTurnItems: input.items.map((item, position) => ({
      position,
      sourceItemId: item.id,
      sourceThreadId: item.threadId,
      visibility: item.threadId === threadId ? ("local" as const) : ("inherited" as const),
      item,
    })),
  } satisfies Parameters<typeof deriveMessageControls>[0] &
    Pick<OrchestrationV2ThreadProjection, "runtimeRequests" | "turnItems">;
}

const runs = [makeRun(1, "completed"), makeRun(2, "completed")];
const [first, second] = runs.map(({ id }) => id) as [RunId, RunId];
const projection = makeProjection({
  runs,
  checkpoints: [
    makeCheckpoint("baseline", null, 0),
    makeCheckpoint("after-1", first, 1, "missing"),
    makeCheckpoint("after-2", second, 2),
  ],
  items: [
    userMessage("inherited", 0, RunId.make("parent-run"), otherThreadId),
    userMessage("ask-1", 1, first),
    reply("progress-1", 2, first),
    reply("answer-1", 3, first),
    userMessage("ask-2", 4, second),
    reply("answer-2", 5, second),
  ],
});

test("rewinds each turn to the checkpoint before it and forks from each run's last reply", () => {
  const controls = deriveMessageControls(projection, { running: false, hasMoreHistory: false });
  assert.deepEqual(controls.get("thread:ask-1"), {
    rewind: {
      messageId: MessageId.make("ask-1"),
      text: "ask-1 text",
      checkpointId: CheckpointId.make("baseline"),
      scopeId,
      canRestoreFiles: true,
    },
  });
  // A missing snapshot still pins the conversation, but cannot restore files.
  assert.equal(controls.get("thread:ask-2")?.rewind?.checkpointId, "after-1");
  assert.equal(controls.get("thread:ask-2")?.rewind?.canRestoreFiles, false);
  assert.equal(controls.get("thread:answer-1")?.forkRunId, first);
  assert.equal(controls.get("thread:answer-2")?.forkRunId, second);
  assert.equal(controls.has("thread:progress-1"), false);
  assert.equal(controls.has("parent:inherited"), false);

  // The keys are the timeline's message row keys.
  const rowKeys = new Set(buildTimelineRows(projection).map(({ key }) => key));
  for (const key of controls.keys()) assert.ok(rowKeys.has(key), key);
});

test("offers no rewind while running, and none to an unknown thread start", () => {
  const running = deriveMessageControls(projection, { running: true, hasMoreHistory: false });
  assert.equal(
    [...running.values()].some(({ rewind }) => rewind),
    false,
  );
  assert.equal(running.get("thread:answer-2")?.forkRunId, second);

  const paged = deriveMessageControls(projection, { running: false, hasMoreHistory: true });
  assert.equal(paged.has("thread:ask-1"), false);
  assert.equal(paged.get("thread:ask-2")?.rewind?.checkpointId, "after-1");
});

test("builds rollback and fork commands in web's shapes", () => {
  const commandId = CommandId.make("command");
  const target = deriveMessageControls(projection, { running: false, hasMoreHistory: false }).get(
    "thread:ask-2",
  )?.rewind;
  assert.ok(target);
  assert.deepEqual(buildRewindCommand({ threadId, commandId, target, restoreFiles: false }), {
    type: "checkpoint.rollback",
    restoreFiles: false,
    commandId,
    threadId,
    scopeId,
    checkpointId: CheckpointId.make("after-1"),
  });
  const targetThreadId = ThreadId.make("fork");
  assert.deepEqual(
    buildForkCommand({
      commandId,
      sourceThreadId: threadId,
      targetThreadId,
      runId: first,
      title: " Thread ",
    }),
    {
      type: "thread.fork",
      commandId,
      createdBy: "user",
      creationSource: "mobile",
      sourceThreadId: threadId,
      targetThreadId,
      sourcePoint: { type: "run", runId: first },
      title: "Thread fork",
    },
  );
});

test("confirms only the rollback check the daemon asked about", () => {
  const details = { warning: null, affectedPaths: [] };
  assert.deepEqual(confirmedRollbackOverrides({ ...details, reason: "too_many_deletions" }, {}), {
    allowLargeDelete: true,
  });
  assert.deepEqual(
    confirmedRollbackOverrides(
      { ...details, reason: "safety_snapshot_aborted" },
      { allowLargeDelete: true },
    ),
    { allowLargeDelete: true, allowWithoutSafetySnapshot: true },
  );
  assert.deepEqual(confirmedRollbackOverrides({ ...details, reason: "other" }, {}), {});
});

test("edits queued text while keeping its attachments and context", () => {
  const commandId = CommandId.make("command");
  const runId = RunId.make("queued");
  const context: OrchestrationMessageContext = { version: 1, records: [] };
  const edit = buildQueuedRunEditCommand({
    threadId,
    commandId,
    runId,
    text: "  New text  ",
    hasAttachments: true,
    context,
  });
  assert.deepEqual(edit, {
    type: "queued-run.edit",
    commandId,
    threadId,
    runId,
    text: "New text",
    context,
  });
  // Leaving attachments out is what tells the server to keep them.
  assert.equal(Object.hasOwn(edit ?? {}, "attachments"), false);
  assert.equal(
    buildQueuedRunEditCommand({ threadId, commandId, runId, text: " ", hasAttachments: true })
      ?.text,
    ATTACHMENT_ONLY_BOOTSTRAP_PROMPT,
  );
  assert.equal(
    buildQueuedRunEditCommand({ threadId, commandId, runId, text: " ", hasAttachments: false }),
    null,
  );
});

test("moves a queued run one place, inserting before the run it passes", () => {
  const ids = ["a", "b", "c"].map((id) => RunId.make(id));
  assert.deepEqual(queuedRunMove(ids, 1, "up"), { runId: ids[1], beforeRunId: ids[0] });
  assert.deepEqual(queuedRunMove(ids, 0, "down"), { runId: ids[0], beforeRunId: ids[2] });
  assert.deepEqual(queuedRunMove(ids, 1, "down"), { runId: ids[1], beforeRunId: null });
  assert.equal(queuedRunMove(ids, 0, "up"), null);
  assert.equal(queuedRunMove(ids, 2, "down"), null);
  assert.equal(queuedRunMove(ids, 3, "up"), null);
});

test("offers a suggestion only for the latest run that ran and completed", () => {
  const suggestion = { runId: second, text: "Run the tests" };
  assert.equal(offeredPromptSuggestion(suggestion, runs), "Run the tests");
  assert.equal(offeredPromptSuggestion(null, runs), null);
  assert.equal(offeredPromptSuggestion({ ...suggestion, runId: first }, runs), null);
  // A queued follow-up has not run, so the suggestion still stands.
  assert.equal(
    offeredPromptSuggestion(suggestion, [...runs, makeRun(3, "queued")]),
    "Run the tests",
  );
  assert.equal(offeredPromptSuggestion(suggestion, [...runs, makeRun(3, "running")]), null);
  assert.equal(
    offeredPromptSuggestion(suggestion, [makeRun(1, "completed"), makeRun(2, "failed")]),
    null,
  );
});
