import type { ContextWindowSnapshot } from "@t3tools/client-runtime/state/context-window";

/**
 * One part of the context window: what the agent's instructions and tools take, the
 * conversation, used context the agent did not split, room held back for compaction, and the
 * free rest.
 */
export type ContextWindowSegmentKind =
  | "instructions"
  | "conversation"
  | "used"
  | "reserved"
  | "free";

export interface ContextWindowSegment {
  readonly kind: ContextWindowSegmentKind;
  readonly tokens: number;
  /** The segment's share of the window, from 0 to 100, or null without a known window. */
  readonly percent: number | null;
}

export interface ContextWindowCardView {
  readonly usedTokens: number;
  readonly maxTokens: number | null;
  /** Used share of the window, rounded, from 0 to 100; null without a known window. */
  readonly usedPercent: number | null;
  /** The rows in display order; the bar draws every one except `free`. */
  readonly segments: ReadonlyArray<ContextWindowSegment>;
  /** Whether the instructions and conversation split is estimated. */
  readonly estimated: boolean;
}

/**
 * The context window card's rows. With a breakdown, used context splits into instructions and
 * conversation; without one it is a single used row. With a known window, reserved room (when
 * the agent holds some back for compaction) and free room follow.
 */
export function describeContextWindowCard(usage: ContextWindowSnapshot): ContextWindowCardView {
  const usedTokens = Math.max(0, usage.usedTokens);
  const maxTokens = usage.maxTokens != null && usage.maxTokens > 0 ? usage.maxTokens : null;
  const percentOf = (tokens: number) =>
    maxTokens === null ? null : Math.max(0, Math.min(100, (tokens / maxTokens) * 100));
  const segment = (kind: ContextWindowSegmentKind, tokens: number): ContextWindowSegment => ({
    kind,
    tokens,
    percent: percentOf(tokens),
  });

  const breakdown = usage.breakdown;
  const segments: ContextWindowSegment[] = [];
  if (breakdown != null) {
    const instructions = Math.min(Math.max(0, breakdown.instructionsTokens), usedTokens);
    segments.push(segment("instructions", instructions));
    segments.push(segment("conversation", usedTokens - instructions));
  } else {
    segments.push(segment("used", usedTokens));
  }

  if (maxTokens !== null) {
    const room = Math.max(0, maxTokens - usedTokens);
    const reserved = Math.min(Math.max(0, breakdown?.reservedTokens ?? 0), room);
    if (reserved > 0) segments.push(segment("reserved", reserved));
    segments.push(segment("free", room - reserved));
  }

  const usedPercent =
    maxTokens === null
      ? null
      : Math.round(Math.max(0, Math.min(100, (usedTokens / maxTokens) * 100)));
  return {
    usedTokens,
    maxTokens,
    usedPercent,
    segments,
    estimated: breakdown?.estimated === true,
  };
}
