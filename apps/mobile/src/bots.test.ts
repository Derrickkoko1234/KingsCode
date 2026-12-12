import { kingsBotActivity, kingsBotGesture, kingsBotPoses } from "@kingscode/client/kingsBot";
import { EMPTY_BOT_SUMMARY } from "@kingscode/client/botStatus";
import type { Bot, BotSchedule } from "@kingscode/protocol";
import assert from "node:assert/strict";
import test from "node:test";

import { botStatus, inboxBots } from "./bots.ts";

const bot = { paused: false, disabledReason: null, consecutiveFailures: 0 } as Bot;
const now = Date.parse("2026-12-11T10:00:00Z");

function schedule(enabled: boolean, nextRunAt: string): BotSchedule {
  return { task: { enabled, nextRunAt } } as BotSchedule;
}

test("idle bots render without Array.prototype.toSorted and preserve schedule order", () => {
  const later = schedule(true, "2026-12-11T10:40:00Z");
  const earlier = schedule(true, "2026-12-11T10:15:00Z");
  const schedules = Object.freeze([later, earlier]);
  const original = Object.getOwnPropertyDescriptor(Array.prototype, "toSorted");
  try {
    Reflect.deleteProperty(Array.prototype, "toSorted");
    assert.equal(botStatus(bot, EMPTY_BOT_SUMMARY, now).label, "Runs when you ask it to");
    assert.equal(botStatus(bot, { ...EMPTY_BOT_SUMMARY, schedules }, now).label, "Next run in 15m");
  } finally {
    if (original) Object.defineProperty(Array.prototype, "toSorted", original);
  }
});

test("bot status uses the next enabled schedule and distinguishes overdue and on-demand bots", () => {
  const summary = {
    ...EMPTY_BOT_SUMMARY,
    schedules: [
      schedule(false, "2026-12-11T10:01:00Z"),
      schedule(true, "2026-12-11T10:40:00Z"),
      schedule(true, "2026-12-11T10:15:00Z"),
    ],
  };
  assert.equal(botStatus(bot, summary, now).label, "Next run in 15m");
  assert.equal(botStatus(bot, summary, now + 20 * 60_000).label, "Next run due");
  assert.equal(botStatus(bot, EMPTY_BOT_SUMMARY, now).label, "Runs when you ask it to");
  assert.deepEqual(botStatus({ ...bot, paused: true }, summary, now), {
    label: "Paused",
    tone: "quiet",
  });
});

test("the inbox uses a single row of at most three real bots across machines", () => {
  for (const count of [0, 1, 2, 3, 4]) {
    const bots = Array.from({ length: count }, (_, i) => ({ ...bot, id: String(i) }));
    assert.deepEqual(
      inboxBots([{ id: "a", bots }]).map((entry) => entry.bot),
      bots.slice(0, 3),
    );
  }
  const machines = [
    { id: "a", bots: [bot] },
    { id: "b", bots: [bot, bot, bot] },
  ];
  assert.deepEqual(
    inboxBots(machines).map((entry) => entry.environmentId),
    ["a", "b", "b"],
  );
});

test("KingsBot follows run state and only gestures on a change of mood", () => {
  assert.equal(kingsBotActivity("working", true), "Thinking");
  assert.equal(kingsBotActivity("working", false), "Coding");
  assert.equal(kingsBotActivity("paused", true), "Sleep");
  assert.equal(kingsBotActivity("idle", false), "Idle");
  assert.deepEqual(kingsBotPoses["needs-you"], ["Listening", "Curious"]);
  assert.equal(kingsBotGesture("working", "celebrating", true), "Celebrate");
  assert.equal(kingsBotGesture("celebrating", "celebrating", true), null);
  assert.equal(kingsBotGesture("paused", "idle", true), "Wake");
});
