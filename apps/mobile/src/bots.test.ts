import { EMPTY_BOT_SUMMARY } from "@kingscode/client/botStatus";
import type { Bot, BotSchedule } from "@kingscode/protocol";
import assert from "node:assert/strict";
import test from "node:test";

import { botStatus } from "./bots.ts";

const bot = { paused: false, disabledReason: null, consecutiveFailures: 0 } as Bot;
const now = Date.parse("2026-12-11T10:00:00Z");

function schedule(enabled: boolean, nextRunAt: string): BotSchedule {
  return { task: { enabled, nextRunAt } } as BotSchedule;
}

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
