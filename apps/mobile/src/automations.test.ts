import assert from "node:assert/strict";
import { test } from "node:test";
import {
  scheduleLabel,
  scheduledTaskRunStatusLabel,
} from "@t3tools/client-runtime/scheduled-task-presentation";
import { ThreadId } from "@t3tools/contracts";

import {
  canRunScheduledTaskNow,
  describeNextScheduledRun,
  getScheduledTaskThread,
} from "./automations.ts";

const nowMs = Date.parse("2026-12-11T12:00:00Z");
const task = {
  schedule: { type: "interval", everyMs: 900_000 },
  enabled: true,
  nextRunAt: "2026-12-11T12:12:00Z",
  lastRunStatus: "failed",
} as const;
const webhook = { type: "webhook", signature: null } as const;

test("native uses the shared schedule and status labels without a web i18n provider", () => {
  assert.equal(scheduleLabel(task.schedule), "Every 15 min");
  assert.equal(scheduledTaskRunStatusLabel(task.lastRunStatus), "Failed");
});

test("schedule rows honor the server's next run and the current enabled and policy states", () => {
  assert.equal(describeNextScheduledRun(task, nowMs), "Next run in 12m");
  assert.equal(describeNextScheduledRun(task, nowMs + 720_000), "Next run due");
  assert.equal(describeNextScheduledRun({ ...task, enabled: false }, nowMs), "Schedule paused");
  assert.equal(describeNextScheduledRun({ ...task, nextRunAt: null }, nowMs), "No upcoming run");
  assert.equal(
    describeNextScheduledRun({ ...task, schedule: webhook }, nowMs),
    "Listening for requests",
  );
  assert.equal(describeNextScheduledRun({ ...task, blockedByPolicy: "Blocked" }, nowMs), "Blocked");
});

test("manual runs are allowed on paused clock schedules, except while running or policy-blocked", () => {
  const paused = { ...task, enabled: false };
  assert.equal(canRunScheduledTaskNow(paused), true);
  assert.equal(canRunScheduledTaskNow({ ...task, lastRunStatus: "running" }), false);
  assert.equal(canRunScheduledTaskNow({ ...task, blockedByPolicy: "Blocked" }), false);
  assert.equal(canRunScheduledTaskNow({ ...task, schedule: webhook }), false);
});

test("a scheduled task links its bound thread, including a legacy binding", () => {
  const threadId = ThreadId.make("bound-thread");
  assert.equal(getScheduledTaskThread({ threadId }), threadId);
  assert.equal(getScheduledTaskThread({ threadId, threadMode: "fresh_session" }), threadId);
  assert.equal(getScheduledTaskThread({ threadId, threadMode: "new_thread" }), null);
  assert.equal(getScheduledTaskThread({ threadId: null }), null);
});
