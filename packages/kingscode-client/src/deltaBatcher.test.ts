import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import type { EphemeralDelta } from "@kingscode/protocol";

import { DeltaBatcher, utf8ByteLength } from "./deltaBatcher.ts";

const textEncoder = new TextEncoder();

describe("utf8ByteLength", () => {
  it("matches TextEncoder for ASCII, multi-byte, emoji, and unpaired surrogates", () => {
    const samples = [
      "",
      "hello world 123!",
      "café naïve résumé",
      "日本語と한국어",
      "🚀🔥👨‍👩‍👧‍👦🎉",
      "mix: a + é + 界 + 😀 + end",
      "\ud83d",
      "\ude00",
      "\ud83d\ud83d\ude00",
      "a\ud83db\ude00c",
    ];
    for (const sample of samples) {
      expect(utf8ByteLength(sample)).toBe(textEncoder.encode(sample).byteLength);
    }
  });
});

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
    expect(batcher.pendingBytes).toBe(0);
    batcher.dispose();
  });

  it("tracks running UTF-8 byte count matching TextEncoder across ASCII, multi-byte, emoji, split surrogates, and flushes", () => {
    vi.useFakeTimers();
    const flushes: EphemeralDelta[][] = [];
    const batcher = new DeltaBatcher((deltas) => {
      flushes.push([...deltas]);
    });

    const chunks = ["hello ", "café ", "日本語 ", "🚀🎉", "\ud83d", "\ude00", " done!"];
    let joined = "";
    let offset = 0;

    for (const chunk of chunks) {
      batcher.push({
        kind: "text_delta",
        thread_id: "t1",
        turn_id: "turn1",
        message_id: "m1",
        content_index: 0,
        offset,
        text: chunk,
      });
      joined += chunk;
      offset += chunk.length;
      expect(batcher.pendingBytes).toBe(textEncoder.encode(joined).byteLength);
    }

    batcher.flushNow();
    expect(batcher.pendingBytes).toBe(0);
    expect(flushes).toHaveLength(1);
    expect(flushes[0]?.[0]).toMatchObject({ text: joined });

    // After flush, a new sequence starts counting from zero again.
    const nextChunks = ["é", "界", "👨‍👩‍👧‍👦"];
    let nextJoined = "";
    for (const chunk of nextChunks) {
      batcher.push({
        kind: "thinking_delta",
        thread_id: "t1",
        turn_id: "turn1",
        message_id: "m2",
        content_index: 0,
        offset: nextJoined.length,
        text: chunk,
      });
      nextJoined += chunk;
      expect(batcher.pendingBytes).toBe(textEncoder.encode(nextJoined).byteLength);
    }

    // Multiple buffered keys sum their UTF-8 byte counts and reset on flush.
    const toolChunk = "stdout: ✓";
    batcher.push({
      kind: "tool_output_delta",
      thread_id: "t1",
      turn_id: "turn1",
      call_id: "c1",
      content_index: 0,
      offset: 0,
      chunk: toolChunk,
    });
    expect(batcher.pendingBytes).toBe(
      textEncoder.encode(nextJoined).byteLength + textEncoder.encode(toolChunk).byteLength,
    );

    batcher.flushNow();
    expect(batcher.pendingBytes).toBe(0);
    batcher.dispose();
  });

  it("flushes based on exact UTF-8 byte length for multi-byte and emoji chunks", () => {
    vi.useFakeTimers();
    const flushes: EphemeralDelta[][] = [];
    const batcher = new DeltaBatcher(
      (deltas) => {
        flushes.push([...deltas]);
      },
      { maxMessageBytes: 8, fallbackMs: 50 },
    );

    // "🚀" is 4 UTF-8 bytes; two emojis = 8 bytes (fits), third pushes to 12 bytes (flushes first).
    batcher.push({
      kind: "text_delta",
      thread_id: "t1",
      turn_id: "turn1",
      message_id: "m1",
      content_index: 0,
      offset: 0,
      text: "🚀",
    });
    batcher.push({
      kind: "text_delta",
      thread_id: "t1",
      turn_id: "turn1",
      message_id: "m1",
      content_index: 0,
      offset: 2,
      text: "🔥",
    });
    expect(flushes).toHaveLength(0);
    expect(batcher.pendingBytes).toBe(8);

    batcher.push({
      kind: "text_delta",
      thread_id: "t1",
      turn_id: "turn1",
      message_id: "m1",
      content_index: 0,
      offset: 4,
      text: "🎉",
    });
    expect(flushes).toHaveLength(1);
    expect(flushes[0]?.[0]).toMatchObject({ text: "🚀🔥" });
    expect(batcher.pendingBytes).toBe(4);

    batcher.dispose();
    expect(batcher.pendingBytes).toBe(0);
  });
});
