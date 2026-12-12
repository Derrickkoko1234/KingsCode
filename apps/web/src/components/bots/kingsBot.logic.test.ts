import { kingsBotGesture } from "@kingscode/client/kingsBot";
import type { Bot, BotItem, BotRun } from "@kingscode/protocol";
import { describe, expect, it } from "vite-plus/test";

import { EMPTY_BOT_SUMMARY, sidebarBotRow } from "./botStatus.logic";
import { kingsBotPose } from "./kingsBot.logic";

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

describe("sidebar bot row", () => {
  const now = Date.parse("2026-12-11T12:01:45Z");
  const bot = (id: string, paused = false) =>
    ({ id, avatar: null, paused, consecutiveFailures: 0 }) as unknown as Bot;
  const ids = (entries: ReturnType<typeof sidebarBotRow>) => entries.map((entry) => entry.bot.id);

  it("shows only as many bots as exist, up to three", () => {
    expect(sidebarBotRow([], new Map(), now)).toEqual([]);
    expect(ids(sidebarBotRow([bot("one")], new Map(), now))).toEqual(["one"]);
    expect(ids(sidebarBotRow([bot("one"), bot("two")], new Map(), now))).toEqual(["one", "two"]);
    expect(
      sidebarBotRow(
        ["a", "b", "c", "d"].map((id) => bot(id)),
        new Map(),
        now,
      ),
    ).toHaveLength(3);
  });

  it("puts bots that need you, then working, then fresh results ahead of idle and sleeping ones", () => {
    const bots = [bot("sleepy", true), bot("idle"), bot("done"), bot("busy"), bot("asks")];
    const summaries = new Map([
      [
        "done",
        {
          ...EMPTY_BOT_SUMMARY,
          runs: [{ status: "done", finishedAt: new Date(now - 1000).toISOString() } as BotRun],
        },
      ],
      ["busy", { ...EMPTY_BOT_SUMMARY, runs: [{ status: "running" } as BotRun] }],
      ["asks", { ...EMPTY_BOT_SUMMARY, items: [{ status: "needs_you" } as BotItem] }],
    ]);
    const row = sidebarBotRow(bots, summaries, now);
    expect(ids(row)).toEqual(["asks", "busy", "done"]);
    expect(row.map((entry) => entry.mood)).toEqual(["needs-you", "working", "celebrating"]);
    // Once the result goes stale the bot drops back to idle, keeping list order.
    expect(ids(sidebarBotRow(bots, summaries, now + 3_600_000))).toEqual(["asks", "busy", "idle"]);
    expect(sidebarBotRow([bot("sleepy", true)], summaries, now)[0]?.mood).toBe("paused");
  });
});
