import assert from "node:assert/strict";
import { test } from "node:test";
import { makeUnsafe } from "effect/DateTime";

import {
  countNeedsActionThreads,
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

test("merges machines with duplicate thread IDs, placing urgent groups first and sorting by recency", () => {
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
  assert.deepEqual(groupInboxThreads([oldest, active, limited, newest]), [
    { title: "Needs Action", data: [limited] },
    { title: "Active Now", data: [active] },
    { title: "Recent", data: [newest, oldest] },
  ]);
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
  assert.equal(countNeedsActionThreads(), 0);
  assert.equal(
    countNeedsActionThreads({
      threads: [
        older,
        needsAction,
        { ...needsAction, archivedAt: newer.updatedAt },
        { ...needsAction, deletedAt: newer.updatedAt },
      ],
    }),
    1,
  );
});
