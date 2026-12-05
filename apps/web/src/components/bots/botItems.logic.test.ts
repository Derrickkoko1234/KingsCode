import type { BotItem } from "@kingscode/protocol";
import { describe, expect, it } from "vite-plus/test";

import {
  groupBotItems,
  itemEventActorLabel,
  itemEventKindLabel,
  itemStatusLabel,
  validateItemAnswer,
} from "./botItems.logic";

function item(
  number: number,
  status: BotItem["status"],
  updatedAt: string,
  id: string = `item-${number}`,
): BotItem {
  return {
    id,
    botId: "bot-1",
    number,
    title: `Item ${number}`,
    doneMeans: null,
    status,
    question: null,
    links: [],
    version: 1,
    createdAt: "2026-12-05T09:00:00.000Z",
    updatedAt,
  };
}

describe("groupBotItems", () => {
  it("puts the questions first, newest first", () => {
    const groups = groupBotItems([
      item(1, "needs_you", "2026-12-05T10:00:00.000Z"),
      item(2, "needs_you", "2026-12-05T11:00:00.000Z"),
      item(3, "planned", "2026-12-05T12:00:00.000Z"),
    ]);
    expect(groups.needsYou.map((entry) => entry.number)).toEqual([2, 1]);
    expect(groups.open.map((entry) => entry.number)).toEqual([3]);
    expect(groups.finished).toEqual([]);
  });

  it("orders open work working, then waiting, then planned, newest first within a status", () => {
    const groups = groupBotItems([
      item(1, "planned", "2026-12-05T12:00:00.000Z"),
      item(2, "waiting", "2026-12-05T11:00:00.000Z"),
      item(3, "working", "2026-12-05T09:00:00.000Z"),
      item(4, "working", "2026-12-05T10:00:00.000Z"),
      item(5, "waiting", "2026-12-05T13:00:00.000Z"),
    ]);
    expect(groups.open.map((entry) => entry.number)).toEqual([4, 3, 5, 2, 1]);
  });

  it("keeps done and canceled items apart, newest first", () => {
    const groups = groupBotItems([
      item(1, "done", "2026-12-05T10:00:00.000Z"),
      item(2, "canceled", "2026-12-05T12:00:00.000Z"),
      item(3, "working", "2026-12-05T09:00:00.000Z"),
    ]);
    expect(groups.finished.map((entry) => entry.number)).toEqual([2, 1]);
    expect(groups.open.map((entry) => entry.number)).toEqual([3]);
    expect(groups.needsYou).toEqual([]);
  });

  it("falls back to the bot's numbering when a timestamp cannot be read", () => {
    const groups = groupBotItems([
      item(1, "working", "not a date"),
      item(2, "working", "also not a date"),
    ]);
    expect(groups.open.map((entry) => entry.number)).toEqual([2, 1]);
  });
});

describe("itemStatusLabel", () => {
  it("names every status in plain words", () => {
    expect(itemStatusLabel("planned")).toBe("Planned");
    expect(itemStatusLabel("working")).toBe("Working");
    expect(itemStatusLabel("waiting")).toBe("Waiting on something");
    expect(itemStatusLabel("needs_you")).toBe("Needs you");
    expect(itemStatusLabel("done")).toBe("Done");
    expect(itemStatusLabel("canceled")).toBe("Canceled");
  });
});

describe("itemEventActorLabel and itemEventKindLabel", () => {
  it("names the actor behind an event", () => {
    expect(itemEventActorLabel("bot")).toBe("Bot");
    expect(itemEventActorLabel("user")).toBe("You");
    expect(itemEventActorLabel("someone")).toBe("someone");
  });

  it("names the kind of event", () => {
    expect(itemEventKindLabel("comment")).toBe("Comment");
    expect(itemEventKindLabel("status")).toBe("Status change");
    expect(itemEventKindLabel("answer")).toBe("Answer");
    expect(itemEventKindLabel("link")).toBe("Link");
    expect(itemEventKindLabel("archived")).toBe("archived");
  });
});

describe("validateItemAnswer", () => {
  it("refuses an empty answer", () => {
    expect(validateItemAnswer("")).toBe("Write an answer.");
    expect(validateItemAnswer("   ")).toBe("Write an answer.");
  });

  it("allows an answer up to 4,000 characters", () => {
    expect(validateItemAnswer("a".repeat(4000))).toBeNull();
    expect(validateItemAnswer(`  ${"a".repeat(4000)}  `)).toBeNull();
  });

  it("refuses an answer over 4,000 characters", () => {
    expect(validateItemAnswer("a".repeat(4001))).toBe("Keep the answer under 4,000 characters.");
  });
});
