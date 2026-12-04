import type { Automation } from "@kingscode/protocol";
import { describe, expect, it } from "vitest";

import {
  automationDraftFromRecord,
  draftToUpsertInput,
  emptyAutomationDraft,
  validateAutomationDraft,
} from "./automationsSettings.logic";

const saved: Automation = {
  id: "a1",
  projectId: "p1",
  name: "Review merges",
  enabled: true,
  trigger: { type: "pull_request_state", state: "merged" },
  conditions: [
    { type: "thread_title_contains", text: "release" },
    { type: "agent_is", agentId: "claude" },
  ],
  actions: [
    { type: "launch_thread", prompt: "Write release notes", projectId: "p1", worktree: true },
    {
      type: "create_scheduled_task",
      title: "Follow up",
      prompt: "Check",
      projectId: null,
      schedule: { type: "interval", everyMs: 3_600_000 },
    },
  ],
  maxIterations: 3,
  consecutiveFailures: 0,
  runCount: 0,
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
};

describe("automations settings logic", () => {
  it("round-trips a saved automation, keeping what the editor cannot show", () => {
    const draft = automationDraftFromRecord(saved);
    expect(draft.trigger).toBe("pull_request");
    expect(draft.prState).toBe("merged");
    expect(draft.titleContains).toBe("release");
    expect(draft.actions).toEqual([
      { type: "launch_thread", text: "Write release notes", worktree: true },
    ]);
    expect(draft.maxRuns).toBe("3");

    const input = draftToUpsertInput(draft);
    expect(input.id).toBe("a1");
    expect(input.trigger).toEqual({ type: "pull_request_state", state: "merged" });
    expect(input.conditions).toEqual([
      { type: "agent_is", agentId: "claude" },
      { type: "thread_title_contains", text: "release" },
    ]);
    expect(input.actions).toHaveLength(2);
    expect(input.actions[1]?.type).toBe("create_scheduled_task");
    expect(input.maxIterations).toBe(3);
  });

  it("drops filters for a manual automation", () => {
    const draft = {
      ...emptyAutomationDraft(),
      name: "By hand",
      trigger: "manual" as const,
      projectId: "p1",
      titleContains: "x",
      actions: [{ type: "launch_thread" as const, text: "Hi", worktree: false }],
    };
    const input = draftToUpsertInput(draft);
    expect(input.projectId).toBeNull();
    expect(input.conditions).toEqual([]);
    expect(input.trigger).toEqual({ type: "manual" });
  });

  it("explains what is missing before saving", () => {
    const empty = emptyAutomationDraft();
    expect(validateAutomationDraft(empty)).toBe("Give the automation a name.");
    expect(validateAutomationDraft({ ...empty, name: "A" })).toBe(
      "Every action needs its message filled in.",
    );
    const filled = {
      ...empty,
      name: "A",
      actions: [{ type: "send_prompt" as const, text: "Go", worktree: false }],
    };
    expect(validateAutomationDraft(filled)).toBeNull();
    expect(validateAutomationDraft({ ...filled, maxRuns: "1.5" })).toBe(
      "The run limit must be a whole number above zero.",
    );
    expect(draftToUpsertInput({ ...filled, maxRuns: "" }).maxIterations).toBeNull();
  });
});
