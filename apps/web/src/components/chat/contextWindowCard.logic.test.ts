import type { ContextWindowSnapshot } from "@t3tools/client-runtime/state/context-window";
import { hasDismissedResumeCompaction } from "@t3tools/client-runtime/state/context-window";
import { describe, expect, it } from "vite-plus/test";

import { formatContextWindowTokensPrecise } from "../../lib/contextWindow";
import { describeContextWindowCard } from "./contextWindowCard.logic";

function snapshot(overrides: Partial<ContextWindowSnapshot>): ContextWindowSnapshot {
  return {
    usedTokens: 0,
    totalProcessedTokens: null,
    maxTokens: null,
    remainingTokens: null,
    usedPercentage: null,
    remainingPercentage: null,
    inputTokens: null,
    cachedInputTokens: null,
    outputTokens: null,
    reasoningOutputTokens: null,
    lastUsedTokens: null,
    lastInputTokens: null,
    lastCachedInputTokens: null,
    lastOutputTokens: null,
    lastReasoningOutputTokens: null,
    toolUses: null,
    durationMs: null,
    compactsAutomatically: null,
    autoCompactThreshold: null,
    breakdown: null,
    cost: null,
    updatedAt: "2026-12-07T00:00:00.000Z",
    ...overrides,
  };
}

describe("describeContextWindowCard", () => {
  it("splits used context into instructions and conversation, then free room", () => {
    const view = describeContextWindowCard(
      snapshot({
        usedTokens: 14_925,
        maxTokens: 512_000,
        breakdown: {
          instructionsTokens: 14_800,
          conversationTokens: 125,
          reservedTokens: 0,
          estimated: false,
        },
      }),
    );
    expect(view.usedPercent).toBe(3);
    expect(view.estimated).toBe(false);
    expect(view.segments.map(({ kind, tokens }) => [kind, tokens])).toEqual([
      ["instructions", 14_800],
      ["conversation", 125],
      ["free", 497_075],
    ]);
  });

  it("shows reserved room apart from free room, and never more than is left", () => {
    const view = describeContextWindowCard(
      snapshot({
        usedTokens: 190_000,
        maxTokens: 200_000,
        breakdown: {
          instructionsTokens: 20_000,
          conversationTokens: 170_000,
          reservedTokens: 33_000,
          estimated: true,
        },
      }),
    );
    expect(view.estimated).toBe(true);
    expect(view.segments.map(({ kind, tokens }) => [kind, tokens])).toEqual([
      ["instructions", 20_000],
      ["conversation", 170_000],
      ["reserved", 10_000],
      ["free", 0],
    ]);
  });

  it("falls back to one used row without a breakdown, and to no free row without a window", () => {
    expect(
      describeContextWindowCard(snapshot({ usedTokens: 1_000, maxTokens: 4_000 })).segments.map(
        ({ kind, tokens, percent }) => [kind, tokens, percent],
      ),
    ).toEqual([
      ["used", 1_000, 25],
      ["free", 3_000, 75],
    ]);
    const unknownWindow = describeContextWindowCard(snapshot({ usedTokens: 1_000 }));
    expect(unknownWindow.usedPercent).toBeNull();
    expect(unknownWindow.segments).toEqual([{ kind: "used", tokens: 1_000, percent: null }]);
  });
});

describe("formatContextWindowTokensPrecise", () => {
  it("keeps one decimal at every scale", () => {
    expect(formatContextWindowTokensPrecise(125)).toBe("125");
    expect(formatContextWindowTokensPrecise(14_800)).toBe("14.8k");
    expect(formatContextWindowTokensPrecise(497_075)).toBe("497.1k");
    expect(formatContextWindowTokensPrecise(512_000)).toBe("512k");
    expect(formatContextWindowTokensPrecise(999_960)).toBe("1m");
    expect(formatContextWindowTokensPrecise(1_250_000)).toBe("1.3m");
    expect(formatContextWindowTokensPrecise(null)).toBe("0");
  });
});

describe("resume compaction answers", () => {
  it("recognizes a resume question answered with Don't ask again, keyed by its text", () => {
    // The daemon keys the resume question's answer by the question text.
    const question =
      "This session is 2h 14m old and uses 312,000 tokens. Compact it before continuing?";
    expect(
      hasDismissedResumeCompaction([
        { kind: "user-input.resolved", payload: { answers: { [question]: "Don't ask again" } } },
      ]),
    ).toBe(true);
  });
});
