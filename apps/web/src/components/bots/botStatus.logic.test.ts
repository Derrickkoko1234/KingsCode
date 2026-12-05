import type { Bot, BotItem, BotRun, BotSchedule } from "@kingscode/protocol";
import { describe, expect, it } from "vite-plus/test";

import { botMood, botStatusLine, EMPTY_BOT_SUMMARY, type BotSummary } from "./botStatus.logic";

// The status logic reads only these fields, so the fixtures leave the rest out.
function bot(overrides: Partial<Pick<Bot, "paused" | "disabledReason" | "consecutiveFailures">>) {
  return { paused: false, disabledReason: null, consecutiveFailures: 0, ...overrides } as Bot;
}

function run(status: BotRun["status"]): BotRun {
  return { status } as BotRun;
}

function question(): BotItem {
  return { status: "needs_you" } as BotItem;
}

function schedule(enabled: boolean, nextRunAt?: string): BotSchedule {
  return {
    task: {
      enabled,
      schedule: { type: "interval", everyMs: 3_600_000 },
      ...(nextRunAt === undefined ? {} : { nextRunAt }),
    },
  } as BotSchedule;
}

function summary(overrides: Partial<BotSummary>): BotSummary {
  return { ...EMPTY_BOT_SUMMARY, ...overrides };
}

describe("botMood", () => {
  it("shows paused over everything else", () => {
    expect(botMood(bot({ paused: true }), summary({ runs: [run("running")] }))).toBe("paused");
  });

  it("shows working over a waiting question", () => {
    expect(botMood(bot({}), summary({ runs: [run("queued")], items: [question()] }))).toBe(
      "working",
    );
  });

  it("shows a waiting question over a failed run", () => {
    expect(botMood(bot({}), summary({ runs: [run("failed")], items: [question()] }))).toBe(
      "needs-you",
    );
  });

  it("shows failing when the latest run failed", () => {
    expect(botMood(bot({}), summary({ runs: [run("failed"), run("done")] }))).toBe("failing");
  });

  it("is idle otherwise", () => {
    expect(botMood(bot({}), EMPTY_BOT_SUMMARY)).toBe("idle");
  });
});

describe("botStatusLine", () => {
  const nowMs = Date.parse("2026-12-05T09:00:00.000Z");

  it("says why a bot is paused", () => {
    expect(
      botStatusLine(bot({ paused: true, disabledReason: "3 failures" }), EMPTY_BOT_SUMMARY, nowMs),
    ).toBe("Paused: 3 failures");
  });

  it("counts the questions waiting for the owner", () => {
    expect(botStatusLine(bot({}), summary({ items: [question(), question()] }), nowMs)).toBe(
      "Needs 2 answers from you",
    );
  });

  it("names the next run when a schedule is on", () => {
    const line = botStatusLine(
      bot({}),
      summary({ schedules: [schedule(false), schedule(true, "2026-12-05T10:00:00.000Z")] }),
      nowMs,
    );
    expect(line.startsWith("Next run ")).toBe(true);
  });

  it("says it only runs on request when nothing wakes it", () => {
    expect(botStatusLine(bot({}), summary({ schedules: [schedule(false)] }), nowMs)).toBe(
      "Runs when you ask it to",
    );
  });
});
