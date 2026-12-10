import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CheckpointId,
  CheckpointRef,
  CheckpointScopeId,
  EventId,
  MessageId,
  NodeId,
  ProjectId,
  ProviderInstanceId,
  ProviderSessionId,
  RunId,
  RuntimeRequestId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2ThreadHistoryPage,
  type OrchestrationV2Run,
  type OrchestrationV2Checkpoint,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ThreadStreamItem,
  type OrchestrationV2TurnItem,
} from "@t3tools/contracts";
import { makeUnsafe } from "effect/DateTime";

import { selectCheckpointDiffRange } from "./threadChanges.ts";
import {
  buildTimelineRows,
  expandTimelineRows,
  getToolGroupStatus,
  isNearTimelineBottom,
  splitMessageText,
} from "./threadTimeline.ts";
import {
  initialThreadView,
  watchThread,
  type ThreadSession,
  type ThreadView,
} from "./watchThread.ts";

const threadId = ThreadId.make("thread");
const timestamp = makeUnsafe(0);
const providerInstanceId = ProviderInstanceId.make("codex");

function makeItem(id: string, ordinal: number) {
  return {
    id: TurnItemId.make(id),
    threadId,
    runId: null,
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

function makeAssistant(id: string, ordinal: number, text = id) {
  return {
    ...makeItem(id, ordinal),
    type: "assistant_message",
    messageId: MessageId.make(id),
    text,
    streaming: false,
  } as const;
}

function makeProjection(
  items: readonly OrchestrationV2TurnItem[],
): OrchestrationV2ThreadProjection {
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
    runs: [],
    attempts: [],
    nodes: [],
    subagents: [],
    providerSessions: [],
    providerThreads: [],
    providerTurns: [],
    runtimeRequests: [],
    messages: [],
    plans: [],
    turnItems: items,
    checkpointScopes: [],
    checkpoints: [],
    contextHandoffs: [],
    contextTransfers: [],
    visibleTurnItems: items.map((item, position) => ({
      position,
      sourceItemId: item.id,
      sourceThreadId: item.threadId,
      visibility: "local",
      item,
    })),
    updatedAt: timestamp,
  };
}

test("groups consecutive tools by run, with stable keys and virtualized children on expansion", () => {
  const runId = RunId.make("run");
  const firstTool = {
    ...makeItem("command", 1),
    runId,
    type: "command_execution",
    input: "pnpm test",
    status: "failed",
  } as const;
  const secondTool = {
    ...makeItem("read", 2),
    runId,
    type: "dynamic_tool",
    title: "Read settings.ts",
    toolName: "Read",
    input: { file_path: "settings.ts" },
    status: "running",
  } as const;
  const message = makeAssistant("answer", 4);
  const rows = buildTimelineRows(
    makeProjection([
      firstTool,
      secondTool,
      {
        ...firstTool,
        id: TurnItemId.make("other-run"),
        runId: RunId.make("other-run"),
        ordinal: 3,
      },
      message,
    ]),
  );
  assert.deepEqual(
    rows.map(({ key }) => key),
    ["tools:thread:command", "tools:thread:other-run", "thread:answer"],
  );
  const group = rows[0];
  assert.ok(group?.kind === "toolGroup");
  assert.equal(group.key, buildTimelineRows(makeProjection([firstTool]))[0]?.key);
  assert.equal(group.tools[0]?.summary, "pnpm test");
  assert.equal(group.tools[1]?.summary, "Read settings.ts");
  assert.equal(getToolGroupStatus(group.tools), "running");
  assert.deepEqual(
    expandTimelineRows(rows, new Set([group.key])).map(({ key }) => key),
    [group.key, "thread:command", "thread:read", "tools:thread:other-run", "thread:answer"],
  );
  assert.deepEqual(expandTimelineRows(rows, new Set()), rows);
});

test("links each visible completed turn to its checkpoint and ignores active and rolled back runs", () => {
  function makeRun(ordinal: number, status: OrchestrationV2Run["status"]): OrchestrationV2Run {
    return {
      id: RunId.make(`run-${ordinal}`),
      threadId,
      ordinal,
      providerInstanceId,
      modelSelection: { instanceId: providerInstanceId, model: "model" },
      providerThreadId: null,
      userMessageId: MessageId.make(`message-${ordinal}`),
      rootNodeId: null,
      activeAttemptId: null,
      status,
      requestedAt: timestamp,
      startedAt: timestamp,
      completedAt: status === "running" ? null : timestamp,
      checkpointId: CheckpointId.make(`checkpoint-${ordinal}`),
      contextHandoffId: null,
    };
  }
  const runs = [
    makeRun(1, "completed"),
    makeRun(2, "rolled_back"),
    makeRun(3, "completed"),
    makeRun(4, "running"),
  ];
  const checkpoints = runs.map((run): OrchestrationV2Checkpoint => ({
    id: CheckpointId.make(`checkpoint-${run.ordinal}`),
    threadId,
    scopeId: CheckpointScopeId.make("root-scope"),
    runId: run.id,
    nodeId: NodeId.make("root"),
    parentCheckpointId: null,
    ordinalWithinScope: run.ordinal,
    appRunOrdinal: run.ordinal,
    ref: CheckpointRef.make(`checkpoint-${run.ordinal}`),
    status: "ready",
    files: [],
    filesTotal: { count: run.ordinal === 3 ? 0 : 3, additions: 3, deletions: 0 },
    capturedAt: timestamp,
  }));
  const items = runs.map((run) => ({
    ...makeAssistant(`answer-${run.ordinal}`, run.ordinal * 2),
    runId: run.id,
  }));
  const projection = {
    ...makeProjection([{ ...makeAssistant("earlier-answer", 1), runId: runs[0].id }, ...items]),
    runs,
    checkpoints,
  };
  const rows = buildTimelineRows(projection);
  assert.deepEqual(rows[2], { kind: "changes", key: "changes:run-1", runId: runs[0].id, count: 3 });
  assert.equal(rows.filter((row) => row.kind === "changes").length, 1);
  assert.deepEqual(selectCheckpointDiffRange(projection, undefined), {
    fromTurnCount: 0,
    toTurnCount: 3,
  });
  assert.deepEqual(selectCheckpointDiffRange(projection, runs[0].id), {
    fromTurnCount: 0,
    toTurnCount: 1,
  });
  assert.deepEqual(selectCheckpointDiffRange(projection, runs[2].id), {
    fromTurnCount: 1,
    toTurnCount: 3,
  });
  assert.equal(selectCheckpointDiffRange(projection, runs[1].id), null);
});

test("shows outstanding approvals, questions and secrets even outside the visible window", () => {
  const approval = RuntimeRequestId.make("approval");
  const question = RuntimeRequestId.make("question");
  const resolved = RuntimeRequestId.make("resolved");
  const projection = makeProjection([
    {
      ...makeItem("approval", 0),
      type: "approval_request",
      requestId: approval,
      requestKind: "permission",
      prompt: "Allow writes?",
      options: [{ decision: "acceptAlways", label: "Allow writes to build" }],
    },
    {
      ...makeItem("question", 1),
      type: "user_input_request",
      requestId: question,
      questions: [{ id: "one", header: "Name", question: "Which project?", options: [] }],
    },
    {
      ...makeItem("secret", 2),
      type: "secret_request",
      secretStatus: "pending",
      label: "Deployment token",
      reason: "Connect the service.",
    },
    {
      ...makeItem("closed-secret", 3),
      type: "secret_request",
      secretStatus: "saved",
      label: "Saved",
      reason: "",
    },
  ]);
  const rows = buildTimelineRows({
    ...projection,
    visibleTurnItems: [],
    runtimeRequests: [approval, question, resolved].map((id) => ({
      id,
      nodeId: NodeId.make(id),
      providerTurnId: null,
      nativeRequestRef: null,
      createdAt: timestamp,
      resolvedAt: id === resolved ? timestamp : null,
      status: id === resolved ? "resolved" : "pending",
      kind: id === approval ? "permission" : "user_input",
      responseCapability:
        id === approval
          ? { type: "live", providerSessionId: ProviderSessionId.make("session") }
          : { type: "message" },
    })),
  });
  assert.deepEqual(
    rows.map((row) => row.kind === "response" && row.prompts),
    [["Allow writes?"], ["Which project?"], ["Connect the service."]],
  );
  const [approvalCard, questionCard, secretCard] = rows;
  assert.ok(approvalCard?.kind === "response" && approvalCard.type === "approval");
  assert.equal(approvalCard.canRespond, true);
  assert.deepEqual(approvalCard.options, [
    { decision: "acceptAlways", label: "Allow writes to build" },
  ]);
  assert.ok(questionCard?.kind === "response" && questionCard.type === "question");
  assert.equal(questionCard.questions[0]?.id, "one");
  assert.ok(secretCard?.kind === "response" && secretCard.type === "secret");
  assert.equal(secretCard.item.secretStatus, "pending");
});

test("shows fenced code while the reply is streaming and respects a longer fence", () => {
  assert.deepEqual(splitMessageText("Code follows\n````ts\n```\nconst value = 1;"), [
    { kind: "text", text: "Code follows\n" },
    { kind: "code", text: "```\nconst value = 1;" },
  ]);
  assert.deepEqual(splitMessageText("~~~sh\nls\n~~~\nDone"), [
    { kind: "code", text: "ls\n" },
    { kind: "text", text: "Done" },
  ]);
});

test("follows a short timeline or a reader near the bottom", () => {
  assert.equal(isNearTimelineBottom(0, 600, 300), true);
  assert.equal(isNearTimelineBottom(368, 600, 1_000), true);
  assert.equal(isNearTimelineBottom(367, 600, 1_000), false);
});

function makeSession(loadHistory: ThreadSession["loadHistory"]) {
  let onItems: Parameters<ThreadSession["subscribe"]>[1] | undefined;
  let onEnd: Parameters<ThreadSession["subscribe"]>[2] | undefined;
  let unsubscribed = false;
  const session: ThreadSession = {
    subscribe(id, receive, end) {
      assert.equal(id, threadId);
      onItems = receive;
      onEnd = end;
      return () => {
        unsubscribed = true;
      };
    },
    loadHistory,
    async dispatch() {},
    async answerSecret() {},
    async listEntries() {
      throw new Error("Unexpected project listing.");
    },
    async searchEntries() {
      throw new Error("Unexpected project search.");
    },
    async readFile() {
      throw new Error("Unexpected project file read.");
    },
    async getFullThreadDiff() {
      throw new Error("Unexpected diff request.");
    },
    async getTurnDiff() {
      throw new Error("Unexpected diff request.");
    },
    subscribeGitStatus() {
      throw new Error("Unexpected Git status subscription.");
    },
    async runGitAction() {
      throw new Error("Unexpected Git action.");
    },
    async pull() {
      throw new Error("Unexpected Git pull.");
    },
    async listRefs() {
      throw new Error("Unexpected Git ref listing.");
    },
    async switchRef() {
      throw new Error("Unexpected Git ref switch.");
    },
    async createRef() {
      throw new Error("Unexpected Git ref creation.");
    },
  };
  return {
    session,
    send: (...items: OrchestrationV2ThreadStreamItem[]) => onItems?.(items),
    reportMissing: () => onEnd?.("missing"),
    wasUnsubscribed: () => unsubscribed,
  };
}

function snapshot(ids: readonly string[], cursor: string | null): OrchestrationV2ThreadStreamItem {
  return {
    kind: "snapshot",
    snapshotSequence: 1,
    projection: makeProjection(ids.map((id, index) => makeAssistant(id, index))),
    historyCursor: cursor,
    hasMoreHistory: cursor !== null,
  };
}

function visibleIds(view: ThreadView) {
  return view.stream.projection?.visibleTurnItems.map(({ sourceItemId }) => sourceItemId);
}

test("restores the window across sessions and ignores a repeated event sequence", async () => {
  const original = makeSession(async () => null);
  let view = initialThreadView;
  const originalWatcher = watchThread(original.session, threadId, view.stream, (next) => {
    view = next;
  });
  original.send(snapshot(["old", "middle"], "old-cursor"));
  originalWatcher.stop();
  assert.equal(original.wasUnsubscribed(), true);

  const cursors: string[] = [];
  const replacement = makeSession(async (_id, cursor) => {
    cursors.push(cursor);
    const ids = cursor === "new-cursor" ? ["middle", "gap"] : ["old", "middle"];
    return {
      snapshotSequence: 1,
      items: makeProjection(ids.map((id, index) => makeAssistant(id, index))).visibleTurnItems,
      nextCursor: cursor === "new-cursor" ? "middle-cursor" : "old-cursor",
      hasMoreHistory: true,
    };
  });
  const rejoined = Promise.withResolvers<void>();
  const replacementWatcher = watchThread(replacement.session, threadId, view.stream, (next) => {
    view = next;
    if (next.status === "live") rejoined.resolve();
  });
  replacement.send(snapshot(["new"], "new-cursor"));
  assert.equal(view.status, "loading");
  assert.deepEqual(visibleIds(view), ["old", "middle"]);
  await rejoined.promise;
  assert.deepEqual(cursors, ["new-cursor", "middle-cursor"]);
  assert.deepEqual(visibleIds(view), ["old", "middle", "gap", "new"]);

  function update(text: string): OrchestrationV2ThreadStreamItem {
    return {
      kind: "event",
      sequence: 2,
      event: {
        type: "turn-item.updated",
        id: EventId.make("text-update"),
        threadId,
        occurredAt: timestamp,
        payload: { ...makeAssistant("new", 3, text), streaming: true },
      },
    };
  }
  replacement.send(update("Live reply"), update("Repeated frame"));
  assert.deepEqual(visibleIds(view), ["old", "middle", "gap", "new"]);
  const latest = view.stream.projection?.visibleTurnItems.at(-1)?.item;
  assert.equal(latest?.type === "assistant_message" && latest.text, "Live reply");
  replacementWatcher.stop();
});

test("cancels a pending page on unmount and clears a missing thread", async () => {
  const page = Promise.withResolvers<OrchestrationV2ThreadHistoryPage>();
  const source = makeSession(() => page.promise);
  let view = initialThreadView;
  const watcher = watchThread(source.session, threadId, view.stream, (next) => {
    view = next;
  });
  source.send(snapshot(["new"], "earlier"));
  const pending = watcher.loadEarlier();
  assert.equal(view.historyStatus, "loading");
  watcher.stop();
  page.resolve({ snapshotSequence: 1, items: [], nextCursor: null, hasMoreHistory: false });
  await pending;
  assert.equal(source.wasUnsubscribed(), true);
  assert.equal(view.stream.historyCursor, "earlier");

  const replacement = makeSession(async () => null);
  const replacementWatcher = watchThread(replacement.session, threadId, view.stream, (next) => {
    view = next;
  });
  replacement.reportMissing();
  assert.equal(view.status, "missing");
  assert.equal(view.stream.projection, null);
  replacementWatcher.stop();
});
