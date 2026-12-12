import type { BotRun } from "@kingscode/protocol";
import type { ThreadStructure } from "@t3tools/client-runtime/state/shell";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vite-plus/test";

import { deriveKingsBotEvent } from "./kingsBotEvents";

const run = {
  id: "bot-run",
  botId: "bot",
  threadId: "actual-thread",
  startedAt: "2026-12-12T10:00:00.000Z",
  finishedAt: null,
  status: "running",
} as BotRun;

function projection(changes: Record<string, unknown> = {}): ThreadStructure {
  return {
    thread: { id: "actual-thread" },
    runs: [
      {
        id: "old-turn",
        ordinal: 1,
        status: "completed",
        requestedAt: DateTime.makeUnsafe("2026-12-12T09:00:00.000Z"),
      },
      {
        id: "live-turn",
        ordinal: 2,
        status: "running",
        activeAttemptId: "second-attempt",
        requestedAt: DateTime.makeUnsafe("2026-12-12T10:00:01.000Z"),
      },
    ],
    attempts: [],
    turnItems: [],
    runtimeRequests: [],
    providerTurns: [],
    subagents: [],
    ...changes,
  } as unknown as ThreadStructure;
}

function item(id: string, type: string, status: string, runId = "live-turn", ordinal = 1) {
  return { id, type, status, runId, ordinal, providerTurnId: null };
}

describe("deriveKingsBotEvent", () => {
  it("requires the run's real thread and ignores older turns", () => {
    expect(deriveKingsBotEvent(run, projection({ thread: { id: "other" } }))).toBeUndefined();
    const event = deriveKingsBotEvent(
      run,
      projection({ turnItems: [item("old-tool", "command_execution", "running", "old-turn")] }),
    );
    expect(event?.activity).toBe("Thinking");
    expect(event?.cueId).toContain("actual-thread:live-turn:TaskAck");
  });

  it("gives a pending approval precedence over parallel tools and streaming", () => {
    const event = deriveKingsBotEvent(
      run,
      projection({
        turnItems: [
          item("tool-1", "command_execution", "running"),
          item("tool-2", "dynamic_tool", "running", "live-turn", 2),
          { ...item("speech", "assistant_message", "running", "live-turn", 3), streaming: true },
          {
            ...item("approval", "approval_request", "waiting", "live-turn", 4),
            requestId: "request",
          },
        ],
        runtimeRequests: [{ id: "request", status: "pending" }],
      }),
    );
    expect(event).toMatchObject({
      activity: "Listening",
      gesture: "PermissionCheck",
      expression: "Patient",
    });
    expect(event?.cueId).toContain("approval");
  });

  it("keeps parallel work active, isolates retries and only signals a real stream", () => {
    const first = item("first", "command_execution", "running");
    const second = item("second", "dynamic_tool", "running");
    const derive = (...turnItems: unknown[]) => deriveKingsBotEvent(run, projection({ turnItems }));
    expect(derive(first, second)).toEqual(derive({ ...first, status: "completed" }, second));
    expect(derive(first)).toMatchObject({ activity: "Coding", gesture: "ToolCallDispatch" });
    expect(derive({ ...first, status: "completed" })?.activity).toBe("Thinking");
    expect(derive({ ...item("retry", "error", "running"), retry: { attempt: 2 } })?.gesture).toBe(
      "RetryBackoff",
    );
    expect(
      derive({ ...item("speech", "assistant_message", "running"), streaming: true }),
    ).toMatchObject({ activity: "Speaking", expression: "TokenStream" });
    expect(
      derive({ ...item("speech", "assistant_message", "completed"), streaming: false })?.activity,
    ).toBe("Thinking");
  });

  it("uses the active attempt after retry and settles completed streams", () => {
    const retryProjection = projection({
      providerTurns: [
        {
          id: "retry",
          runAttemptId: "second-attempt",
          tokenUsage: { usedTokens: 93, maxTokens: 100 },
        },
      ],
      attempts: [
        { runId: "live-turn", attemptOrdinal: 2, providerTurnId: "retry", status: "running" },
      ],
      turnItems: [
        { ...item("old-error", "error", "failed"), providerTurnId: "failed-attempt" },
        {
          ...item("new-tool", "command_execution", "running", "live-turn", 2),
          providerTurnId: "retry",
        },
      ],
    });
    expect(deriveKingsBotEvent(run, retryProjection)).toMatchObject({
      activity: "Coding",
      contextUsage: 0.93,
    });
    expect(deriveKingsBotEvent({ ...run, status: "cancelled" }, retryProjection)?.activity).toBe(
      "Idle",
    );
    expect(deriveKingsBotEvent({ ...run, status: "done" }, retryProjection)).toMatchObject({
      activity: "Success",
      gesture: "LastLook",
    });
  });
});
