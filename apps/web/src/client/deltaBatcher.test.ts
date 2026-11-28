import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import type { EphemeralDelta } from "@kingscode/protocol";

import { DeltaBatcher } from "./deltaBatcher";

describe("DeltaBatcher", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("coalesces multiple deltas for the same message within a frame", () => {
    vi.useFakeTimers();
    const flushes: EphemeralDelta[][] = [];
    const batcher = new DeltaBatcher((deltas) => {
      flushes.push([...deltas]);
    });

    batcher.push({
      kind: "text_delta",
      thread_id: "t1",
      turn_id: "turn1",
      message_id: "m1",
      content_index: 0,
      offset: 0,
      text: "Hello ",
    });
    batcher.push({
      kind: "text_delta",
      thread_id: "t1",
      turn_id: "turn1",
      message_id: "m1",
      content_index: 0,
      offset: 6,
      text: "world",
    });

    expect(flushes).toHaveLength(0);
    vi.advanceTimersByTime(55);
    expect(flushes).toHaveLength(1);
    expect(flushes[0]).toEqual([
      {
        kind: "text_delta",
        thread_id: "t1",
        turn_id: "turn1",
        message_id: "m1",
        content_index: 0,
        offset: 0,
        text: "Hello world",
      },
    ]);
    batcher.dispose();
  });

  it("flushes immediately when combined bytes exceed maxMessageBytes", () => {
    vi.useFakeTimers();
    const flushes: EphemeralDelta[][] = [];
    const batcher = new DeltaBatcher(
      (deltas) => {
        flushes.push([...deltas]);
      },
      { maxMessageBytes: 10, fallbackMs: 50 },
    );

    batcher.push({
      kind: "tool_output_delta",
      thread_id: "t1",
      turn_id: "turn1",
      call_id: "call-1",
      content_index: 0,
      offset: 0,
      chunk: "123456",
    });
    batcher.push({
      kind: "tool_output_delta",
      thread_id: "t1",
      turn_id: "turn1",
      call_id: "call-1",
      content_index: 0,
      offset: 6,
      chunk: "78901",
    });

    expect(flushes).toHaveLength(1);
    expect(flushes[0]?.[0]).toMatchObject({ chunk: "123456" });

    batcher.flushNow();
    expect(flushes).toHaveLength(2);
    expect(flushes[1]?.[0]).toMatchObject({ chunk: "78901" });
    batcher.dispose();
  });
});
