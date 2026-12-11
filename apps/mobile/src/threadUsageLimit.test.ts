import assert from "node:assert/strict";
import { test } from "node:test";
import { CommandId, RunId, ThreadId } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";

import {
  buildLimitRecoveryCommand,
  threadLimitCountdown,
  threadLimitState,
} from "./threadUsageLimit.ts";

const runId = RunId.make("limited-run");
const commandId = CommandId.make("update-recovery");
const resetAt = "2026-12-11T14:05:00.000Z";
const now = Date.parse("2026-12-11T12:00:00.000Z");
const thread = {
  id: ThreadId.make("thread"),
  status: "failed",
  activeRunId: null,
  lastErrorClass: "usage_limit",
  latestRunId: runId,
  latestRunCompletedAt: DateTime.makeUnsafe("2026-12-11T11:59:00.000Z"),
  updatedAt: DateTime.makeUnsafe("2026-12-11T11:59:00.000Z"),
  usageLimitResetAt: resetAt,
  settledOverride: null,
  pendingRuntimeRequest: null,
} as const;

test("plans and cancels against the current run and reset only", () => {
  const armed = { ...thread, limitRecovery: { runId, resetAt, autoResume: true } };
  assert.deepEqual(buildLimitRecoveryCommand(thread, commandId, "resume", now, false), {
    type: "thread.metadata.update",
    commandId,
    threadId: thread.id,
    limitRecovery: { runId, resetAt, autoResume: true },
  });
  assert.deepEqual(
    buildLimitRecoveryCommand(armed, commandId, "resume", now, false)?.limitRecovery,
    {
      runId,
      resetAt,
      autoResume: false,
    },
  );
  assert.equal(threadLimitState(armed, now, false)?.countdown, "Resumes in 2h 5m");
  assert.equal(
    threadLimitState(
      {
        ...armed,
        snoozedUntil: DateTime.makeUnsafe("2026-12-11T15:00:00.000Z"),
      },
      now,
      false,
    )?.countdown,
    "Resumes in 3h 0m",
  );
});

test("snoozes and wakes only the recovery-owned snooze", () => {
  assert.deepEqual(
    buildLimitRecoveryCommand(thread, commandId, "snooze", now, false)?.limitRecovery,
    {
      runId,
      resetAt,
      snooze: true,
    },
  );
  const snoozed = {
    ...thread,
    limitRecovery: { runId, resetAt, autoResume: false, snooze: true },
    snoozedUntil: DateTime.makeUnsafe(resetAt),
  };
  assert.deepEqual(
    buildLimitRecoveryCommand(snoozed, commandId, "snooze", now, false)?.limitRecovery,
    {
      runId,
      resetAt,
      snooze: false,
    },
  );
  const reset = Date.parse(resetAt);
  assert.equal(buildLimitRecoveryCommand(snoozed, commandId, "snooze", reset, false), null);
  assert.equal(threadLimitState(snoozed, reset, false)?.snoozed, false);
  assert.equal(
    buildLimitRecoveryCommand(thread, commandId, "resume", reset, false)?.limitRecovery?.autoResume,
    true,
  );
});

test("guards actions for missing or invalid resets, active turns, pending requests and settled threads", () => {
  for (const changes of [
    { usageLimitResetAt: null },
    { usageLimitResetAt: "invalid" },
    { usageLimitResetAt: "2026-12-11T11:00:00.000Z" },
    { latestRunId: null },
    { activityRunStatus: "running" },
    { settledOverride: "settled" },
  ] as const) {
    assert.equal(
      buildLimitRecoveryCommand({ ...thread, ...changes }, commandId, "resume", now, false),
      null,
    );
  }
  assert.equal(buildLimitRecoveryCommand(thread, commandId, "resume", now, true), null);
  assert.equal(threadLimitState({ ...thread, status: "running" }, now, false), null);
  assert.equal(
    threadLimitState({ ...thread, usageLimitResetAt: null }, now, false)?.countdown,
    "Reset time unavailable. Retry manually.",
  );
});

test("updates the reset clock up to and after the reset instant", () => {
  const reset = Date.parse(resetAt);
  assert.equal(threadLimitCountdown(resetAt, reset - 1), "Resets in less than 1m");
  assert.equal(threadLimitCountdown(resetAt, reset), "Reset just now");
  assert.equal(threadLimitCountdown(resetAt, reset + 120_000), "Reset 2m ago");
});
