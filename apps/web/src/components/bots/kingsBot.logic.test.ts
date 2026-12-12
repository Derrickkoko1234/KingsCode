import type { Bot, BotItem, BotRun } from "@kingscode/protocol";
import { describe, expect, it } from "vite-plus/test";

import { KINGSBOT } from "./botAvatar.logic";
import { botDock, EMPTY_BOT_SUMMARY } from "./botStatus.logic";
import { kingsBotGesture, kingsBotPose } from "./kingsBot.logic";

describe("KingsBot", () => {
  it("keeps the run active during hover and restores its expression on leave", () => {
    expect(kingsBotPose("working", "sleepy")).toEqual({ activity: "Coding", expression: "Sleepy" });
    expect(kingsBotPose("working", "none")).toEqual({ activity: "Coding", expression: "Auto" });
    expect(kingsBotPose("paused", "eager")).toEqual({ activity: "Sleep", expression: "Auto" });
    expect(kingsBotPose("needs-you", "none")).toEqual({
      activity: "Listening",
      expression: "Curious",
    });
    expect(kingsBotPose("backup", "none")).toEqual({
      activity: "Thinking",
      expression: "Determined",
    });
    expect(kingsBotPose("working", "none", "Thinking").activity).toBe("Thinking");
    expect(kingsBotPose("idle", "none", "Speaking").activity).toBe("Speaking");
    expect(kingsBotPose("idle", "none", "Offline").activity).toBe("Offline");
  });

  it("requests one gesture on a transition", () => {
    expect(kingsBotGesture(null, "idle", true)).toBe("Wave");
    expect(kingsBotGesture("paused", "idle", false)).toBe("Wake");
    expect(kingsBotGesture("working", "celebrating", false)).toBe("Celebrate");
    expect(kingsBotGesture("celebrating", "celebrating", false)).toBeNull();
    expect(kingsBotGesture("working", "quiet", false)).toBe("Nod");
    expect(kingsBotGesture("failing", "working", false)).toBe("Recover");
  });
});

describe("sidebar bot", () => {
  const now = Date.parse("2026-12-11T12:01:45Z");
  const bots = ["one", "two", "three"].map(
    (id) => ({ id, avatar: KINGSBOT, paused: false }) as Bot,
  );
  it("prioritizes attention, counts only busy bots, and keeps sleep visible", () => {
    const summaries = new Map([
      ["two", { ...EMPTY_BOT_SUMMARY, runs: [{ status: "running" } as BotRun] }],
      ["three", { ...EMPTY_BOT_SUMMARY, items: [{ status: "needs_you" } as BotItem] }],
    ]);
    expect(botDock(bots, summaries, now).busy.map((entry) => entry.bot.id)).toEqual([
      "three",
      "two",
    ]);
    expect(botDock(bots, summaries, now).lead?.mood).toBe("needs-you");
    expect(
      botDock(
        bots.map((bot) => ({ ...bot, paused: true })),
        summaries,
        now,
      ).lead?.mood,
    ).toBe("paused");
  });
  it("shows a fresh completion then returns to idle without a busy badge", () => {
    const summaries = new Map([
      [
        "two",
        {
          ...EMPTY_BOT_SUMMARY,
          runs: [{ status: "done", finishedAt: new Date(now - 1000).toISOString() } as BotRun],
        },
      ],
    ]);
    expect(botDock(bots, summaries, now).lead?.mood).toBe("celebrating");
    expect(botDock(bots, summaries, now).busy).toHaveLength(0);
    expect(botDock(bots, summaries, now + 300000).lead?.mood).toBe("idle");
    expect(botDock([], summaries, now).lead).toBeUndefined();
  });
});
