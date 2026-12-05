import type { AutomationTrigger, BotEventTrigger, BotSchedule } from "@kingscode/protocol";
import { describe, expect, it } from "vite-plus/test";

import {
  datetimeLocalToIso,
  emptyEventTriggerDraft,
  emptyScheduleDraft,
  eventTriggerDescription,
  eventTriggerDraftFromRecord,
  eventTriggerDraftToUpsertInput,
  formatLocalDateTime,
  isoToDatetimeLocal,
  nextRunLabel,
  scheduleDescription,
  scheduleDraftFromRecord,
  scheduleDraftToUpsertInput,
  scheduleToUpsertInput,
  validateEventTriggerDraft,
  validateScheduleDraft,
} from "./botTriggers.logic";

const NOW = Date.parse("2026-12-05T12:00:00.000Z");

function eventTrigger(
  trigger: AutomationTrigger,
  conditions: BotEventTrigger["automation"]["conditions"] = [],
): BotEventTrigger {
  return {
    automation: {
      id: "automation-1",
      projectId: null,
      name: "Watch turns",
      enabled: true,
      trigger,
      conditions,
      actions: [],
      consecutiveFailures: 0,
      runCount: 0,
      createdAt: "2026-12-01T00:00:00.000Z",
      updatedAt: "2026-12-01T00:00:00.000Z",
    },
    prompt: "Summarize the chat.",
    runsIn: "home_chat",
    resultsTo: "notification",
  };
}

function botSchedule(
  schedule: BotSchedule["task"]["schedule"],
  overrides: Partial<BotSchedule["task"]> = {},
): BotSchedule {
  return {
    task: {
      id: "task-1",
      title: "Morning brief",
      prompt: "Write the brief.",
      enabled: true,
      schedule,
      projectId: "scratch",
      threadId: null,
      threadMode: "new_thread",
      modelSelection: {
        agentId: "claude",
        instanceId: "claude",
        model: "sonnet",
        options: null,
      },
      runtimeMode: "full-access",
      interactionMode: "default",
      createdBy: "user",
      creationSource: "bot",
      createdAt: "2026-12-01T00:00:00.000Z",
      updatedAt: "2026-12-01T00:00:00.000Z",
      lastRunStatus: "never",
      runCount: 0,
      workspaceStrategy: null,
      ...overrides,
    },
    runsIn: "new_chat",
    resultsTo: "chat",
  };
}

describe("scheduleDescription", () => {
  it("counts intervals in the largest whole unit", () => {
    expect(scheduleDescription({ type: "interval", everyMs: 60_000 })).toBe("Every minute");
    expect(scheduleDescription({ type: "interval", everyMs: 3_600_000 })).toBe("Every hour");
    expect(scheduleDescription({ type: "interval", everyMs: 7_200_000 })).toBe("Every 2 hours");
    expect(scheduleDescription({ type: "interval", everyMs: 5_400_000 })).toBe("Every 90 minutes");
    expect(scheduleDescription({ type: "interval", everyMs: 86_400_000 })).toBe("Every day");
    expect(scheduleDescription({ type: "interval", everyMs: 259_200_000 })).toBe("Every 3 days");
  });

  it("names the days a fixed time runs on", () => {
    expect(scheduleDescription({ type: "fixed_time", timeOfDay: "09:00", weekdays: [] })).toBe(
      "Every day at 09:00",
    );
    expect(
      scheduleDescription({
        type: "fixed_time",
        timeOfDay: "09:00",
        weekdays: [0, 1, 2, 3, 4, 5, 6],
      }),
    ).toBe("Every day at 09:00");
    expect(
      scheduleDescription({ type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] }),
    ).toBe("Weekdays at 09:00");
    expect(scheduleDescription({ type: "fixed_time", timeOfDay: "10:30", weekdays: [6, 0] })).toBe(
      "Weekends at 10:30",
    );
    expect(scheduleDescription({ type: "fixed_time", timeOfDay: "16:00", weekdays: [5, 1] })).toBe(
      "Mon, Fri at 16:00",
    );
  });

  it("shows a one-time run in the user's local time", () => {
    const runAt = new Date(2026, 11, 5, 9, 0).toISOString();
    const description = scheduleDescription({ type: "once", runAt });
    expect(description.startsWith("Once on ")).toBe(true);
    expect(description).toContain("2026");
    expect(description).toContain(formatLocalDateTime(runAt));
  });

  it("calls a webhook a webhook", () => {
    expect(
      scheduleDescription({
        type: "webhook",
        signature: null,
        maxDeliveryAgeMinutes: null,
        dedupe: null,
        filters: null,
      }),
    ).toBe("Webhook");
  });
});

describe("datetime-local conversion", () => {
  it("keeps the wall-clock parts through ISO and back", () => {
    expect(isoToDatetimeLocal(datetimeLocalToIso("2030-03-04T17:45") ?? "")).toBe(
      "2030-03-04T17:45",
    );
  });

  it("rejects values that name no real moment", () => {
    expect(datetimeLocalToIso("")).toBeNull();
    expect(datetimeLocalToIso("2030-02-30T09:00")).toBeNull();
    expect(datetimeLocalToIso("2030-01-01T25:00")).toBeNull();
    expect(datetimeLocalToIso("not a date")).toBeNull();
  });
});

describe("scheduleDraftToUpsertInput", () => {
  it("turns an interval and its unit into milliseconds", () => {
    const input = scheduleDraftToUpsertInput("bot-1", {
      ...emptyScheduleDraft(),
      intervalCount: "2",
      intervalUnit: "hours",
      title: "  Morning brief  ",
      prompt: "  Write the brief.  ",
    });
    expect(input.schedule).toEqual({ type: "interval", everyMs: 7_200_000 });
    expect(input.title).toBe("Morning brief");
    expect(input.prompt).toBe("Write the brief.");
    expect(input.runsIn).toBe("new_chat");
    expect(input.resultsTo).toBe("chat");
  });

  it("sorts the weekday set it saves", () => {
    const input = scheduleDraftToUpsertInput("bot-1", {
      ...emptyScheduleDraft(),
      kind: "time",
      timeOfDay: "16:00",
      weekdays: [5, 1, 3],
      title: "Review",
      prompt: "Review the week.",
    });
    expect(input.schedule).toEqual({
      type: "fixed_time",
      timeOfDay: "16:00",
      weekdays: [1, 3, 5],
    });
  });

  it("converts a one-time draft to an ISO instant", () => {
    const input = scheduleDraftToUpsertInput("bot-1", {
      ...emptyScheduleDraft(),
      kind: "once",
      onceLocal: "2030-03-04T17:45",
      title: "Remind me",
      prompt: "Send the reminder.",
    });
    const expected = datetimeLocalToIso("2030-03-04T17:45");
    expect(input.schedule).toEqual({ type: "once", runAt: expected });
  });

  it("saves a webhook with its optional fields left empty", () => {
    const input = scheduleDraftToUpsertInput("bot-1", {
      ...emptyScheduleDraft(),
      kind: "webhook",
      title: "Inbox",
      prompt: "Read the message.",
    });
    expect(input.schedule).toEqual({
      type: "webhook",
      signature: null,
      maxDeliveryAgeMinutes: null,
      dedupe: null,
      filters: null,
    });
  });
});

describe("scheduleDraftFromRecord", () => {
  it("picks the unit that reads best for a stored interval", () => {
    expect(
      scheduleDraftFromRecord(botSchedule({ type: "interval", everyMs: 7_200_000 })),
    ).toMatchObject({
      kind: "interval",
      intervalCount: "2",
      intervalUnit: "hours",
    });
    expect(
      scheduleDraftFromRecord(botSchedule({ type: "interval", everyMs: 5_400_000 })),
    ).toMatchObject({
      kind: "interval",
      intervalCount: "90",
      intervalUnit: "minutes",
    });
  });

  it("keeps a stored time and its days sorted", () => {
    expect(
      scheduleDraftFromRecord(
        botSchedule({ type: "fixed_time", timeOfDay: "16:00", weekdays: [5, 1] }),
      ),
    ).toMatchObject({ kind: "time", timeOfDay: "16:00", weekdays: [1, 5] });
  });

  it("shows a stored one-time run in the local datetime-local form", () => {
    const runAt = new Date(2030, 2, 4, 17, 45).toISOString();
    expect(scheduleDraftFromRecord(botSchedule({ type: "once", runAt }))).toMatchObject({
      kind: "once",
      onceLocal: "2030-03-04T17:45",
    });
  });

  it("returns to the webhook kind with the bot's own destinations", () => {
    const record = botSchedule({
      type: "webhook",
      signature: null,
      maxDeliveryAgeMinutes: null,
      dedupe: null,
      filters: null,
    });
    expect(scheduleDraftFromRecord(record)).toMatchObject({
      kind: "webhook",
      runsIn: "new_chat",
      resultsTo: "chat",
    });
  });
});

describe("scheduleToUpsertInput", () => {
  it("sends a stored webhook back in save shape", () => {
    const record = botSchedule(
      {
        type: "webhook",
        signature: null,
        maxDeliveryAgeMinutes: null,
        dedupe: null,
        filters: null,
      },
      { enabled: false },
    );
    const input = scheduleToUpsertInput("bot-1", record, true);
    expect(input).toMatchObject({ id: "task-1", enabled: true, title: "Morning brief" });
    expect(input.schedule.type).toBe("webhook");
  });
});

describe("validateScheduleDraft", () => {
  it("asks for a title and a prompt", () => {
    expect(validateScheduleDraft(emptyScheduleDraft(), NOW)).toBe("Give the schedule a title.");
    expect(validateScheduleDraft({ ...emptyScheduleDraft(), title: "Brief" }, NOW)).toBe(
      "Tell the bot what to do when this fires.",
    );
  });

  it("holds intervals to at least a minute", () => {
    const draft = {
      ...emptyScheduleDraft(),
      title: "Brief",
      prompt: "Write it.",
      intervalCount: "0.5",
      intervalUnit: "minutes" as const,
    };
    expect(validateScheduleDraft(draft, NOW)).toBe("The interval must be at least a minute.");
  });

  it("holds a time to a real wall clock and a one-time run to the future", () => {
    const timed = {
      ...emptyScheduleDraft(),
      title: "Brief",
      prompt: "Write it.",
      kind: "time" as const,
    };
    expect(validateScheduleDraft({ ...timed, timeOfDay: "24:00" }, NOW)).toBe(
      "Pick a time of day, like 09:00.",
    );
    expect(validateScheduleDraft({ ...timed, timeOfDay: "09:00" }, NOW)).toBeNull();

    const once = { ...timed, kind: "once" as const, onceLocal: "2020-01-01T09:00" };
    expect(validateScheduleDraft(once, NOW)).toBe("Pick a time in the future.");
    expect(validateScheduleDraft({ ...once, onceLocal: "2030-01-01T09:00" }, NOW)).toBeNull();
  });
});

describe("nextRunLabel", () => {
  it("counts up to the next run and falls back to the last one", () => {
    expect(nextRunLabel(null, NOW)).toBe("Not scheduled");
    expect(nextRunLabel("2026-12-05T12:00:30.000Z", NOW)).toBe("in under a minute");
    expect(nextRunLabel("2026-12-05T12:05:00.000Z", NOW)).toBe("in 5m");
    expect(nextRunLabel("2026-12-05T15:00:00.000Z", NOW)).toBe("in 3h");
    expect(nextRunLabel("2026-12-07T12:00:00.000Z", NOW)).toBe("in 2d");
    expect(nextRunLabel("2026-12-05T11:00:00.000Z", NOW)).toBe("1h ago");
  });
});

describe("eventTriggerDescription", () => {
  it("renders each trigger shape in plain words", () => {
    expect(eventTriggerDescription({ type: "turn_ended", outcome: null })).toBe(
      "When a chat's turn ends",
    );
    expect(eventTriggerDescription({ type: "turn_ended", outcome: "completed" })).toBe(
      "When a chat's turn succeeds",
    );
    expect(eventTriggerDescription({ type: "turn_ended", outcome: "failed" })).toBe(
      "When a chat's turn fails",
    );
    expect(eventTriggerDescription({ type: "turn_ended", outcome: "interrupted" })).toBe(
      "When a chat's turn is stopped",
    );
    expect(eventTriggerDescription({ type: "thread_status", status: "settled" })).toBe(
      "When a chat settles",
    );
    expect(eventTriggerDescription({ type: "pull_request_state", state: "merged" })).toBe(
      "When a pull request is merged",
    );
    expect(eventTriggerDescription({ type: "pull_request_state", state: null })).toBe(
      "When a pull request is merged",
    );
    expect(eventTriggerDescription({ type: "pull_request_state", state: "closed" })).toBe(
      "When a pull request is closed without merging",
    );
    expect(eventTriggerDescription({ type: "scheduled_task_ran", taskId: null })).toBe(
      "When a scheduled task runs",
    );
  });
});

describe("eventTriggerDraftToUpsertInput", () => {
  it("maps a turn trigger with its outcome and filters", () => {
    const input = eventTriggerDraftToUpsertInput("bot-1", {
      ...emptyEventTriggerDraft(),
      name: "  Watch turns  ",
      event: "turn_ended",
      turnOutcome: "failed",
      projectId: "project-1",
      titleContains: "  release  ",
      prompt: "  Look into it.  ",
      runsIn: "home_chat",
      resultsTo: "notification",
    });
    expect(input.name).toBe("Watch turns");
    expect(input.trigger).toEqual({ type: "turn_ended", outcome: "failed" });
    expect(input.conditions).toEqual([
      { type: "project_is", projectId: "project-1" },
      { type: "thread_title_contains", text: "release" },
    ]);
    expect(input.runsIn).toBe("home_chat");
    expect(input.resultsTo).toBe("notification");
  });

  it("maps settled chats, pull requests and scheduled tasks", () => {
    expect(
      eventTriggerDraftToUpsertInput("bot-1", {
        ...emptyEventTriggerDraft(),
        name: "Settled",
        event: "thread_settled",
        prompt: "Wrap up.",
      }).trigger,
    ).toEqual({ type: "thread_status", status: "settled" });
    expect(
      eventTriggerDraftToUpsertInput("bot-1", {
        ...emptyEventTriggerDraft(),
        name: "Merged",
        event: "pull_request",
        pullRequestState: "any",
        prompt: "Review it.",
      }).trigger,
    ).toEqual({ type: "pull_request_state", state: "any" });
    expect(
      eventTriggerDraftToUpsertInput("bot-1", {
        ...emptyEventTriggerDraft(),
        name: "Ran",
        event: "scheduled_task_ran",
        prompt: "Check it.",
      }).trigger,
    ).toEqual({ type: "scheduled_task_ran", taskId: null });
  });

  it("leaves optional filters out when they are empty", () => {
    const input = eventTriggerDraftToUpsertInput("bot-1", {
      ...emptyEventTriggerDraft(),
      name: "Any turn",
      event: "turn_ended",
      prompt: "Note it.",
    });
    expect(input.conditions).toEqual([]);
    expect(input.trigger).toEqual({ type: "turn_ended", outcome: null });
  });
});

describe("eventTriggerDraftFromRecord", () => {
  it("reads back the trigger, its filters and where the work goes", () => {
    const draft = eventTriggerDraftFromRecord(
      eventTrigger({ type: "pull_request_state", state: "closed" }, [
        { type: "project_is", projectId: "project-1" },
        { type: "thread_title_contains", text: "release" },
      ]),
    );
    expect(draft).toMatchObject({
      name: "Watch turns",
      enabled: true,
      event: "pull_request",
      pullRequestState: "closed",
      projectId: "project-1",
      titleContains: "release",
      prompt: "Summarize the chat.",
      runsIn: "home_chat",
      resultsTo: "notification",
    });
  });

  it("treats a trigger with no named result as any turn", () => {
    expect(
      eventTriggerDraftFromRecord(eventTrigger({ type: "turn_ended", outcome: null })),
    ).toMatchObject({ event: "turn_ended", turnOutcome: "" });
  });
});

describe("validateEventTriggerDraft", () => {
  it("asks for a name and a prompt", () => {
    expect(validateEventTriggerDraft(emptyEventTriggerDraft())).toBe("Give the trigger a name.");
    expect(validateEventTriggerDraft({ ...emptyEventTriggerDraft(), name: "Watch" })).toBe(
      "Tell the bot what to do when this happens.",
    );
    expect(
      validateEventTriggerDraft({
        ...emptyEventTriggerDraft(),
        name: "Watch",
        prompt: "Look into it.",
      }),
    ).toBeNull();
  });
});
