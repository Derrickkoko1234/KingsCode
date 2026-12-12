import assert from "node:assert/strict";
import { test } from "node:test";

import {
  ComposerContextId,
  MessageId,
  ProjectId,
  RuntimeRequestId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2ProjectedTurnItem,
} from "@t3tools/contracts";
import { makeUnsafe } from "effect/DateTime";

import { getRowStatus, listEnvironmentThreads } from "./inbox.ts";
import {
  decodeOfflineShell,
  decodeOfflineThread,
  encodeOfflineShell,
  encodeOfflineThread,
  OFFLINE_ITEM_LIMIT,
  OFFLINE_SCHEMA_VERSION,
  OFFLINE_THREAD_LIMIT,
  offlineThreadEvictions,
  selectOfflineSnapshot,
  type OfflineShell,
} from "./offlineSnapshots.ts";

const threadId = ThreadId.make("thread");
const projectId = ProjectId.make("project");
const timestamp = makeUnsafe(12_345);

function stored(payload: string) {
  return { version: OFFLINE_SCHEMA_VERSION, payload, updatedAtMs: 23_456 };
}

function shellThread(): OfflineShell["threads"][number] {
  return {
    id: threadId,
    projectId,
    title: "Thread",
    archivedAt: null,
    deletedAt: null,
    updatedAt: timestamp,
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: threadId },
    status: "running",
    pendingRuntimeRequest: {
      id: RuntimeRequestId.make("request"),
      kind: "user_input",
      userOnly: true,
      createdAt: timestamp,
    },
  };
}

const thread = { id: threadId, projectId, title: "Thread", branch: "main" };

function message(index: number): OrchestrationV2ProjectedTurnItem & {
  item: Extract<OrchestrationV2ProjectedTurnItem["item"], { type: "assistant_message" }>;
} {
  const id = TurnItemId.make(`item-${index}`);
  return {
    position: index,
    visibility: "local",
    sourceThreadId: threadId,
    sourceItemId: id,
    item: {
      id,
      type: "assistant_message",
      messageId: MessageId.make(`message-${index}`),
      text: `Text ${index}`,
      streaming: true,
      threadId,
      runId: null,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: index,
      title: null,
      startedAt: null,
      completedAt: null,
      updatedAt: timestamp,
      status: "completed",
    },
  };
}

test("the cached shell restores project names, inbox priority and contract timestamps", () => {
  const project = { id: projectId, title: "Project", scripts: [{ command: "private-command" }] };
  const pending = {
    ...shellThread(),
    settledOverride: "settled" as const,
    settledAt: timestamp,
    latestVisibleMessage: { text: "private-message" },
  };
  const payload = encodeOfflineShell({ projects: [project], threads: [pending] });
  assert.doesNotMatch(payload, /private-command|private-message/);
  const cached = decodeOfflineShell(stored(payload));
  assert.equal(cached?.updatedAtMs, 23_456);
  const [row] = listEnvironmentThreads({ id: "machine", label: "Machine" }, cached?.data);
  assert.equal(row?.projectTitle, "Project");
  assert.equal(row?.activity.settledOverride, "settled");
  assert.equal(row?.activity.settledAt?.epochMilliseconds, 12_345);
  assert.equal(row?.updatedAtMs, 12_345);
  assert.equal(row && getRowStatus(row).section, "Needs Action");
});

test("corrupt, invalid, foreign and outdated snapshots are discarded", () => {
  const payload = encodeOfflineShell({ projects: [], threads: [shellThread()] });
  assert.equal(
    decodeOfflineShell({ ...stored(payload), version: OFFLINE_SCHEMA_VERSION + 1 }),
    undefined,
  );
  assert.equal(decodeOfflineShell({ ...stored(payload), updatedAtMs: -1 }), undefined);
  assert.equal(decodeOfflineShell(stored("{")), undefined);
  assert.equal(decodeOfflineShell(stored(payload.replace("running", "unknown-status"))), undefined);

  const timeline = encodeOfflineThread({ thread, visibleTurnItems: [message(0)] });
  assert.equal(decodeOfflineThread(stored(timeline), "another-thread"), undefined);
  assert.equal(
    decodeOfflineThread(stored(timeline.replace("assistant_message", "unknown-item")), threadId),
    undefined,
  );
});

test("a live shell replaces cached rows atomically, even when live data is empty", () => {
  const cached = { data: { projects: [], threads: [shellThread()] }, updatedAtMs: 10 };
  const empty = { projects: [], threads: [] };
  assert.deepEqual(selectOfflineSnapshot<OfflineShell>(undefined, cached), {
    data: cached.data,
    cachedAtMs: 10,
  });
  assert.deepEqual(selectOfflineSnapshot<OfflineShell>(empty, cached), {
    data: empty,
    cachedAtMs: undefined,
  });
});

test("keeps only the newest visible window in order and stops stale streaming indicators", () => {
  const visibleTurnItems = Array.from({ length: OFFLINE_ITEM_LIMIT + 5 }, (_, index) =>
    message(index),
  );
  const payload = encodeOfflineThread({ thread, visibleTurnItems });
  const cached = decodeOfflineThread(stored(payload), threadId);
  assert.deepEqual(
    cached?.data.items.map(({ position }) => position),
    visibleTurnItems.slice(5).map(({ position }) => position),
  );
  const item = cached?.data.items.at(-1)?.item;
  assert.equal(item?.type === "assistant_message" && item.streaming, false);
  assert.equal(item?.updatedAt.epochMilliseconds, 12_345);
  const parsed = JSON.parse(payload);
  parsed.items.push(parsed.items[0]);
  assert.equal(decodeOfflineThread(stored(JSON.stringify(parsed)), threadId), undefined);
});

test("removes credential-bearing fields and daemon capability URLs before encoding", () => {
  const row = message(0);
  const preview = "https://example.test/api/preview-proxy/private-preview/index.html";
  const bearer = "a".repeat(64);
  const safeMessage = {
    ...row,
    item: {
      ...row.item,
      text: `Read this ${preview} /api/attachments/upload/private-upload #token=private-pair ${bearer} ${"x".repeat(6_000)}`,
    },
  };
  const secret = {
    ...row,
    item: {
      ...row.item,
      type: "secret_request",
      delivery: "agent",
      label: "Private",
      reason: "private-reason",
      secretStatus: "saved",
      answer: "private-answer",
    },
  } as const;
  const command = {
    ...row,
    item: {
      ...row.item,
      type: "command_execution",
      input: "private-input",
      output: "private-output",
    },
  } as const;
  const payload = encodeOfflineThread({ thread, visibleTurnItems: [safeMessage, secret, command] });
  assert.doesNotMatch(payload, /private-|\/api\/preview-proxy|\/api\/attachments\/upload|a{64}/);
  const cached = decodeOfflineThread(stored(payload), threadId);
  assert.deepEqual(
    cached?.data.items.map(({ item }) => item.type),
    ["assistant_message", "command_execution"],
  );
  const item = cached?.data.items[0]?.item;
  assert.equal(item?.type === "assistant_message" && item.text.length, 4_097);
});

test("keeps a user message while dropping context and attachments", () => {
  const row = message(0);
  const visibleTurnItems = [
    {
      ...row,
      item: {
        ...row.item,
        type: "user_message",
        createdBy: "user",
        creationSource: "web",
        inputIntent: "turn_start",
        attachments: [
          {
            type: "file",
            id: "attachment",
            name: "private-attachment",
            mimeType: "text/plain",
            sizeBytes: 1,
          },
        ],
        context: {
          version: 1,
          records: [
            {
              version: 1,
              contextId: ComposerContextId.make("context"),
              label: "private-context",
              kind: "custom",
              payload: {},
            },
          ],
        },
        text: "User message",
      },
    },
  ] as const;
  const payload = encodeOfflineThread({ thread, visibleTurnItems });
  const item = decodeOfflineThread(stored(payload), threadId)?.data.items[0]?.item;
  assert.equal(item?.type === "user_message" && item.text, "User message");
  assert.doesNotMatch(payload, /private-context|private-attachment/);
});

test("evicts by last open across machines, with separate rows for duplicate thread ids", () => {
  const access = Array.from({ length: OFFLINE_THREAD_LIMIT + 2 }, (_, openedAtMs) => ({
    environmentId: openedAtMs % 2 ? "laptop" : "desktop",
    threadId: `thread-${Math.floor(openedAtMs / 2)}`,
    openedAtMs,
  })).reverse();
  assert.deepEqual(offlineThreadEvictions(access), [access.at(-2), access.at(-1)]);
  assert.deepEqual(offlineThreadEvictions(access.slice(0, OFFLINE_THREAD_LIMIT)), []);
});
