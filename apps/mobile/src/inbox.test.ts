import assert from "node:assert/strict";
import { test } from "node:test";
import { makeUnsafe } from "effect/DateTime";

import {
  collectLiveThreadKeys,
  getNeedsActionBadge,
  getThreadStatus,
  groupInboxThreads,
  listEnvironmentThreads,
  type ThreadRowData,
} from "./inbox.ts";

type Shell = NonNullable<Parameters<typeof listEnvironmentThreads>[1]>;
type Thread = Shell["threads"][number];
type ThreadActivity = ThreadRowData["activity"];

const idle: ThreadActivity = { status: "idle", pendingRuntimeRequest: null };
const request = {
  id: "request" as NonNullable<ThreadActivity["pendingRuntimeRequest"]>["id"],
  createdAt: makeUnsafe(0),
};

test("pending approvals, questions, secret cards and usage limits take priority over running", () => {
  const running = { ...idle, status: "running" } as const;
  assert.deepEqual(
    getThreadStatus({ ...running, pendingRuntimeRequest: { ...request, kind: "permission" } }),
    { section: "Needs Action", label: "Approval needed" },
  );
  assert.deepEqual(
    getThreadStatus({
      ...running,
      pendingRuntimeRequest: { ...request, kind: "user_input", blocking: false },
    }),
    { section: "Needs Action", label: "Input needed" },
  );
  assert.equal(
    getThreadStatus({
      ...running,
      pendingRuntimeRequest: { ...request, kind: "user_input", userOnly: true },
    }).section,
    "Needs Action",
  );
  assert.equal(
    getThreadStatus({ ...running, lastErrorClass: "usage_limit" }).section,
    "Needs Action",
  );
  assert.equal(
    getThreadStatus({ ...idle, status: "completed", activityRunStatus: "running" }).section,
    "Active Now",
  );
  assert.equal(getThreadStatus({ ...idle, status: "waiting" }).section, "Recent");
});

test("matches desktop placement across machines and only groups by project on request", () => {
  function row(environmentId: string, updatedAtMs: number, activity = idle): ThreadRowData {
    return {
      id: "shared",
      title: "Shared",
      projectTitle: "Project",
      environmentId,
      environmentLabel: environmentId,
      updatedAtMs,
      activity,
    };
  }
  const newest = row("laptop", 600);
  const oldest = row("desktop", 50);
  const active = row("laptop", 500, { ...idle, status: "running" });
  const limited = row("desktop", 150, { ...idle, lastErrorClass: "usage_limit" });
  const settled = row("desktop", 800, {
    ...idle,
    settledOverride: "settled",
    settledAt: makeUnsafe(10),
  });
  const completed = row("laptop", 700, { ...idle, status: "completed" });
  const pinned = row("laptop", 100, { ...idle, pinnedAt: makeUnsafe(5) });
  const snoozed = row("desktop", 300, { ...idle, snoozedUntil: makeUnsafe(200) });
  const threads = [oldest, active, limited, newest, settled, completed, pinned, snoozed];
  assert.deepEqual(
    groupInboxThreads(threads, { nowMs: 100 }).map(({ title, data }) => [title, data]),
    [
      ["Pinned", [pinned]],
      ["Active", [completed, newest, limited, oldest]],
      ["Working", [active]],
      ["Snoozed", [snoozed]],
      ["Settled", [settled]],
    ],
  );
  assert.deepEqual(
    groupInboxThreads(threads, { nowMs: 201, query: "DESKtop" }).map(({ title, data }) => [
      title,
      data,
    ]),
    [
      ["Active", [snoozed, limited, oldest]],
      ["Settled", [settled]],
    ],
  );
  assert.deepEqual(
    groupInboxThreads([oldest, active, limited, newest], { byProject: true }).map(
      ({ title, data }) => [title, data],
    ),
    [
      ["Project · laptop", [newest, active]],
      ["Project · desktop", [limited, oldest]],
    ],
  );
  const question = row("laptop", 400, {
    ...idle,
    pendingRuntimeRequest: { ...request, kind: "user_input", createdAt: makeUnsafe(50) },
    snoozedAt: makeUnsafe(30),
    snoozedUntil: makeUnsafe(200),
  });
  assert.equal(groupInboxThreads([question], { nowMs: 100 })[0]?.tone, "active");
  assert.deepEqual(groupInboxThreads([]), []);
});

test("lists only live threads in the selected project, newest first", () => {
  const projectId = "project" as Thread["projectId"];
  const older: Thread = {
    ...idle,
    id: "older" as Thread["id"],
    title: "Older",
    projectId,
    updatedAt: request.createdAt,
    archivedAt: null,
    deletedAt: null,
    lineage: {
      parentThreadId: null,
      relationshipToParent: null,
      rootThreadId: "older" as Thread["id"],
    },
  };
  const newer = { ...older, id: "newer" as Thread["id"], updatedAt: makeUnsafe(100) };
  const shell = {
    projects: [{ id: projectId, title: "Project" }],
    threads: [
      older,
      newer,
      { ...newer, archivedAt: newer.updatedAt },
      { ...newer, deletedAt: newer.updatedAt },
      { ...newer, projectId: "other" as Thread["projectId"] },
    ],
  };
  const rows = listEnvironmentThreads({ id: "desktop", label: "Desktop" }, shell, projectId);
  assert.deepEqual(
    rows.map(({ id, projectTitle }) => [id, projectTitle]),
    [
      ["newer", "Project"],
      ["older", "Project"],
    ],
  );
  const needsAction = { ...newer, lastErrorClass: "usage_limit" } as const;
  assert.equal(getNeedsActionBadge().count, 0);
  assert.equal(
    getNeedsActionBadge({
      threads: [
        older,
        needsAction,
        { ...needsAction, archivedAt: newer.updatedAt },
        { ...needsAction, deletedAt: newer.updatedAt },
      ],
    }).count,
    1,
  );
});

test("nests subagents and tasks delegated from a listed thread under their parent, like desktop", () => {
  const projectId = "project" as Thread["projectId"];
  const parent: Thread = {
    ...idle,
    id: "parent" as Thread["id"],
    title: "Parent",
    projectId,
    updatedAt: makeUnsafe(0),
    archivedAt: null,
    deletedAt: null,
    lineage: {
      parentThreadId: null,
      relationshipToParent: null,
      rootThreadId: "parent" as Thread["id"],
    },
  };
  const subagent: Thread = {
    ...parent,
    id: "subagent" as Thread["id"],
    lineage: { ...parent.lineage, parentThreadId: parent.id, relationshipToParent: "subagent" },
    pendingRuntimeRequest: { ...request, kind: "permission" },
  };
  const delegated: Thread = {
    ...parent,
    id: "delegated" as Thread["id"],
    delegatedFrom: {
      environmentId: "desktop" as NonNullable<Thread["delegatedFrom"]>["environmentId"],
      threadId: parent.id,
      title: "Parent",
    },
  };
  const orphan: Thread = {
    ...delegated,
    id: "orphan" as Thread["id"],
    delegatedFrom: { ...delegated.delegatedFrom!, threadId: "gone" as Thread["id"] },
  };
  const shell = {
    projects: [{ id: projectId, title: "Project" }],
    threads: [parent, subagent, delegated, orphan],
  };
  const liveThreadKeys = collectLiveThreadKeys([{ id: "desktop", shell }]);
  const rows = listEnvironmentThreads(
    { id: "desktop", label: "Desktop" },
    shell,
    undefined,
    liveThreadKeys,
  );
  assert.deepEqual(rows.map(({ id }) => id).sort(), ["orphan", "parent"]);
  // The parent surfaces its waiting subagent, and the badge counts it once.
  assert.equal(rows.find(({ id }) => id === "parent")?.childNeedsAction, true);
  const badge = getNeedsActionBadge(shell, liveThreadKeys);
  assert.equal(badge.count, 1);
  assert.deepEqual([...badge.threadIds], ["parent", "subagent"]);
});
