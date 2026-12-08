import type {
  BotTemplate,
  BotTemplateCategory,
  BotTemplateEventTrigger,
  BotTemplateSchedule,
} from "@kingscode/protocol";
import { describe, expect, it } from "vite-plus/test";

import {
  groupBotTemplates,
  TEMPLATE_CATEGORY_ORDER,
  templateCategoryLabel,
  templateTriggerCount,
} from "./botTemplates.logic";

const TEMPLATE_SCHEDULE: BotTemplateSchedule = {
  title: "Morning standup",
  prompt: "Write the standup.",
  schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] },
  runsIn: "new_chat",
  resultsTo: "chat",
};

const TEMPLATE_EVENT_TRIGGER: BotTemplateEventTrigger = {
  name: "Thread settled",
  prompt: "Check the settled thread.",
  trigger: { type: "thread_status", status: "settled" },
  runsIn: "new_chat",
  resultsTo: "chat",
};

function template(
  id: string,
  category: BotTemplateCategory,
  schedules: ReadonlyArray<BotTemplateSchedule> = [],
  eventTriggers: ReadonlyArray<BotTemplateEventTrigger> = [],
): BotTemplate {
  return {
    id,
    name: id,
    category,
    summary: `${id} summary`,
    avatar: { style: "orb", color: "#4F86C6", seed: 1 },
    wakesOn: "Weekdays at 09:00",
    schedules: [...schedules],
    eventTriggers: [...eventTriggers],
  };
}

describe("groupBotTemplates", () => {
  it("orders the groups personal, planning, coding, releases", () => {
    const groups = groupBotTemplates([
      template("personal-1", "personal"),
      template("planning-1", "planning"),
      template("releases-1", "releases"),
      template("coding-1", "coding"),
    ]);
    expect(groups.map((group) => group.category)).toEqual([...TEMPLATE_CATEGORY_ORDER]);
  });

  it("keeps each category's templates in the order the daemon sent them", () => {
    const groups = groupBotTemplates([
      template("coding-1", "coding"),
      template("coding-2", "coding"),
      template("planning-1", "planning"),
    ]);
    expect(groups[0]?.templates.map((entry) => entry.id)).toEqual(["planning-1"]);
    expect(groups[1]?.templates.map((entry) => entry.id)).toEqual(["coding-1", "coding-2"]);
  });

  it("drops categories that have no templates", () => {
    const groups = groupBotTemplates([template("planning-1", "planning")]);
    expect(groups.map((group) => group.category)).toEqual(["planning"]);
  });

  it("has no groups when there are no templates", () => {
    expect(groupBotTemplates([])).toEqual([]);
  });
});

describe("templateCategoryLabel", () => {
  it("names every category in gallery order", () => {
    expect(TEMPLATE_CATEGORY_ORDER.map((category) => templateCategoryLabel(category))).toEqual([
      "Personal",
      "Planning",
      "Coding",
      "Releases",
    ]);
  });
});

describe("templateTriggerCount", () => {
  it("counts schedules and event triggers together", () => {
    expect(templateTriggerCount(template("empty", "coding"))).toBe(0);
    expect(templateTriggerCount(template("scheduled", "coding", [TEMPLATE_SCHEDULE]))).toBe(1);
    expect(
      templateTriggerCount(
        template(
          "both",
          "releases",
          [TEMPLATE_SCHEDULE, TEMPLATE_SCHEDULE],
          [TEMPLATE_EVENT_TRIGGER],
        ),
      ),
    ).toBe(3);
  });
});
