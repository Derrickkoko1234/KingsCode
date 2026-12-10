import assert from "node:assert/strict";
import { test } from "node:test";
import { makeUnsafe } from "effect/DateTime";

import { getThreadAlerts } from "./threadAlerts.ts";

type Connection = Parameters<typeof getThreadAlerts>[2];
type Thread = NonNullable<Connection["shell"]>["threads"][number];
type Request = NonNullable<Thread["pendingRuntimeRequest"]>;

const desktop = { id: "desktop", label: "Desktop" };
const laptop = { id: "laptop", label: "Laptop" };
const timestamp = makeUnsafe(0);
const running: Thread = {
  id: "shared-thread" as Thread["id"],
  title: "Fix the Inbox",
  status: "running",
  pendingRuntimeRequest: null,
  archivedAt: null,
  deletedAt: null,
};
const request = { id: "request" as Request["id"], createdAt: timestamp };
const approval: Thread = { ...running, pendingRuntimeRequest: { ...request, kind: "permission" } };
const completed: Thread = { ...running, status: "completed" };

function connected(...threads: Thread[]): Connection {
  return { status: "connected", shell: { threads } };
}

test("the first live shell after connect, reconnect or foregrounding is catch-up", () => {
  const latest = connected(approval, { ...completed, id: "finished" as Thread["id"] });
  const old = connected(running, { ...running, id: "finished" as Thread["id"] });
  assert.deepEqual(getThreadAlerts(desktop, undefined, latest), []);
  for (const status of ["connecting", "waiting", "offline", "paused", "auth rejected"] as const) {
    const disconnected = { ...old, status };
    assert.deepEqual(getThreadAlerts(desktop, old, disconnected), []);
    assert.deepEqual(getThreadAlerts(desktop, disconnected, latest), []);
  }
  assert.deepEqual(
    getThreadAlerts(desktop, latest, connected(...(latest.shell?.threads ?? []))),
    [],
  );
});

test("entering Needs Action alerts once until the thread leaves that section", () => {
  const question: Thread = {
    ...running,
    pendingRuntimeRequest: { ...request, kind: "user_input" },
  };
  const secret: Thread = {
    ...running,
    pendingRuntimeRequest: { ...request, kind: "user_input", userOnly: true },
  };
  const limited: Thread = { ...running, lastErrorClass: "usage_limit" };

  for (const [thread, reason] of [
    [approval, "Approval needed"],
    [question, "Input needed"],
    [secret, "Input needed"],
    [limited, "Usage limit"],
  ] as const) {
    const before = connected(running);
    const after = connected(thread);
    assert.deepEqual(getThreadAlerts(desktop, before, after), [
      {
        environmentId: desktop.id,
        environmentLabel: desktop.label,
        threadId: running.id,
        title: running.title,
        needsAction: true,
        reason,
      },
    ]);
    assert.deepEqual(getThreadAlerts(desktop, after, connected({ ...thread })), []);
    assert.deepEqual(getThreadAlerts(desktop, after, connected(approval)), []);
    assert.deepEqual(getThreadAlerts(desktop, after, before), []);
    assert.equal(getThreadAlerts(desktop, before, after).length, 1);
  }
  assert.equal(getThreadAlerts(desktop, connected(), connected(approval)).length, 1);
});

test("running to completed, failed or interrupted alerts once, using live activity status", () => {
  const active = connected({ ...completed, activityRunStatus: "running" });
  for (const [status, reason] of [
    ["completed", "Run completed"],
    ["failed", "Run failed"],
    ["interrupted", "Run interrupted"],
  ] as const) {
    const finished = { ...running, status, activityRunStatus: null };
    assert.deepEqual(
      getThreadAlerts(desktop, active, connected(finished)).map(({ needsAction, reason }) => ({
        needsAction,
        reason,
      })),
      [{ needsAction: false, reason }],
    );
    assert.deepEqual(getThreadAlerts(desktop, connected(finished), connected(finished)), []);
    assert.deepEqual(getThreadAlerts(desktop, connected(), connected(finished)), []);
  }
  assert.deepEqual(getThreadAlerts(desktop, active, connected({ ...running, status: "idle" })), []);
  assert.deepEqual(
    getThreadAlerts(desktop, active, connected({ ...running, status: "waiting" })),
    [],
  );
});

test("an action and a run outcome in the same snapshot share a banner", () => {
  const limited = { ...running, status: "failed", lastErrorClass: "usage_limit" } as const;
  assert.deepEqual(
    getThreadAlerts(desktop, connected(running), connected(limited)).map(({ reason }) => reason),
    ["Usage limit · Run failed"],
  );
});

test("archived, deleted, missing and currently viewed threads cannot alert", () => {
  const before = connected(running);
  const hidden = [
    connected({ ...approval, archivedAt: timestamp }),
    connected({ ...completed, deletedAt: timestamp }),
    connected(),
  ];
  for (const after of hidden) {
    assert.deepEqual(getThreadAlerts(desktop, before, after), []);
  }
  assert.deepEqual(getThreadAlerts(desktop, before, connected(approval), running.id), []);
  assert.deepEqual(getThreadAlerts(desktop, before, connected(completed), running.id), []);
  assert.equal(getThreadAlerts(laptop, before, connected(approval))[0]?.environmentId, laptop.id);
});
