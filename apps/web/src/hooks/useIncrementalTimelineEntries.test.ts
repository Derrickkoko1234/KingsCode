import { describe, expect, it, vi } from "vite-plus/test";
import type { TimelineEntriesInput, TimelineEntriesProjection } from "../session-logic";

const reactMocks = vi.hoisted(() => {
  let stateSlot: { initialized: boolean; value: unknown } = {
    initialized: false,
    value: undefined,
  };
  const setState = vi.fn();
  const pendingEffects: Array<() => void> = [];
  let locale = "en";
  const deriveSpy = vi.fn(
    (input: TimelineEntriesInput, previous?: TimelineEntriesProjection | null) =>
      ({
        input,
        entries: [{ id: `entries:${input.visibleTurnItems.length}:${previous ? "inc" : "fresh"}` }],
      }) as unknown as TimelineEntriesProjection,
  );
  return {
    reset() {
      stateSlot = { initialized: false, value: undefined };
      setState.mockClear();
      pendingEffects.length = 0;
      locale = "en";
      deriveSpy.mockClear();
    },
    setLocale(next: string) {
      locale = next;
    },
    getLocale() {
      return locale;
    },
    useState<T>(init: T | (() => T)): [T, typeof setState] {
      if (!stateSlot.initialized) {
        stateSlot.value = typeof init === "function" ? (init as () => T)() : init;
        stateSlot.initialized = true;
      }
      return [stateSlot.value as T, setState];
    },
    useInsertionEffect(effect: () => void) {
      pendingEffects.push(effect);
    },
    commitEffects() {
      for (const effect of pendingEffects.splice(0)) effect();
    },
    setState,
    deriveSpy,
  };
});

vi.mock("react", async (original) => ({
  ...(await original<typeof import("react")>()),
  useState: <T>(init: T | (() => T)) => reactMocks.useState(init),
  useInsertionEffect: (effect: () => void) => reactMocks.useInsertionEffect(effect),
}));

vi.mock("gt-react", () => ({
  useLocale: () => reactMocks.getLocale(),
  useMessages: () => (message: unknown) => String(message),
}));

vi.mock("../session-logic", () => ({
  deriveTimelineEntriesFromVisibleTurnItemsWithState: reactMocks.deriveSpy,
}));

import { useIncrementalTimelineEntries } from "./useIncrementalTimelineEntries";

function makeInput(count: number): TimelineEntriesInput {
  return {
    visibleTurnItems: Array.from({ length: count }) as TimelineEntriesInput["visibleTurnItems"],
    optimisticMessages: [],
    anchoredMessages: [],
    attachmentUrlById: new Map(),
    attempts: [],
    nodes: [],
    plans: [],
  };
}

describe("useIncrementalTimelineEntries", () => {
  it("derives incrementally without calling setState during render and resets on thread or locale switch", () => {
    reactMocks.reset();

    const firstInput = makeInput(1);
    const firstEntries = useIncrementalTimelineEntries("env:t1", firstInput);
    expect(reactMocks.setState).not.toHaveBeenCalled();
    expect(reactMocks.deriveSpy).toHaveBeenCalledTimes(1);
    expect(reactMocks.deriveSpy.mock.calls[0]?.[1]).toBeNull();
    reactMocks.commitEffects();

    // Same input references: returns the cached entries without recomputing or setting state.
    const sameEntries = useIncrementalTimelineEntries("env:t1", { ...firstInput });
    expect(sameEntries).toBe(firstEntries);
    expect(reactMocks.deriveSpy).toHaveBeenCalledTimes(1);
    expect(reactMocks.setState).not.toHaveBeenCalled();
    reactMocks.commitEffects();

    // Updated input on the same thread: passes previous projection incrementally.
    const nextInput = makeInput(2);
    const nextEntries = useIncrementalTimelineEntries("env:t1", nextInput);
    expect(nextEntries).not.toBe(firstEntries);
    expect(reactMocks.deriveSpy).toHaveBeenCalledTimes(2);
    expect(reactMocks.deriveSpy.mock.calls[1]?.[1]).not.toBeNull();
    expect(reactMocks.setState).not.toHaveBeenCalled();
    reactMocks.commitEffects();

    // Thread switch: resets incremental state (previous is null).
    useIncrementalTimelineEntries("env:t2", nextInput);
    expect(reactMocks.deriveSpy).toHaveBeenCalledTimes(3);
    expect(reactMocks.deriveSpy.mock.calls[2]?.[1]).toBeNull();
    reactMocks.commitEffects();

    // Locale change: resets incremental state (previous is null).
    reactMocks.setLocale("fr");
    useIncrementalTimelineEntries("env:t2", nextInput);
    expect(reactMocks.deriveSpy).toHaveBeenCalledTimes(4);
    expect(reactMocks.deriveSpy.mock.calls[3]?.[1]).toBeNull();
    expect(reactMocks.setState).not.toHaveBeenCalled();
  });
});
