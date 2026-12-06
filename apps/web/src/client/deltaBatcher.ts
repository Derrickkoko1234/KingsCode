/**
 * Coalesces high-frequency ephemeral streaming deltas via `requestAnimationFrame`
 * with a 50 ms `setTimeout` background fallback and a 256 KB per-message cap.
 */
import type { EphemeralDelta } from "@kingscode/protocol";

export const DEFAULT_MAX_DELTA_MESSAGE_BYTES = 256 * 1024;
export const DEFAULT_DELTA_FALLBACK_MS = 50;

const UTF8_ENCODER = new TextEncoder();
const UTF8_DECODER = new TextDecoder();

export interface DeltaBatcherOptions {
  readonly maxMessageBytes?: number;
  readonly fallbackMs?: number;
}

interface BufferedDelta {
  readonly delta: EphemeralDelta;
  readonly bytes: number;
}

export function deltaCoalesceKey(delta: EphemeralDelta): string {
  switch (delta.kind) {
    case "text_delta":
      return `text:${delta.turn_id}:${delta.message_id}:${delta.content_index}`;
    case "thinking_delta":
      return `thinking:${delta.turn_id}:${delta.message_id}:${delta.content_index}`;
    case "tool_output_delta":
      return `tool:${delta.turn_id}:${delta.call_id}:${delta.content_index}`;
    // A full set each time: the newest one replaces any still waiting to flush.
    case "background_tasks_changed":
      return "background-tasks";
  }
}

/**
 * Counts UTF-8 bytes of a JS string without allocating a Uint8Array, matching
 * `TextEncoder.encode(text).byteLength` including unpaired surrogates (U+FFFD = 3 bytes).
 */
export function utf8ByteLength(text: string): number {
  let bytes = 0;
  for (let index = 0; index < text.length; index += 1) {
    const code = text.charCodeAt(index);
    if (code <= 0x7f) {
      bytes += 1;
    } else if (code <= 0x7ff) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff) {
      const next = index + 1 < text.length ? text.charCodeAt(index + 1) : 0;
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        index += 1;
      } else {
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
  }
  return bytes;
}

function deltaPayloadText(delta: EphemeralDelta): string | null {
  switch (delta.kind) {
    case "text_delta":
    case "thinking_delta":
      return delta.text;
    case "tool_output_delta":
      return delta.chunk;
    case "background_tasks_changed":
      return null;
  }
}

function deltaPayloadBytes(delta: EphemeralDelta): number {
  const payload = deltaPayloadText(delta);
  return payload === null ? 0 : utf8ByteLength(payload);
}

/**
 * Joining a trailing high surrogate with a leading low surrogate turns two U+FFFD
 * replacements (3 + 3 bytes) into a single 4-byte UTF-8 sequence (-2 bytes).
 */
function joinedSurrogateByteAdjustment(existing: string | null, incoming: string | null): number {
  if (!existing || !incoming) {
    return 0;
  }
  const last = existing.charCodeAt(existing.length - 1);
  const first = incoming.charCodeAt(0);
  return last >= 0xd800 && last <= 0xdbff && first >= 0xdc00 && first <= 0xdfff ? -2 : 0;
}

export function mergeDeltaPair(
  existing: EphemeralDelta,
  incoming: EphemeralDelta,
): EphemeralDelta | null {
  if (existing.kind === "text_delta" && incoming.kind === "text_delta") {
    return {
      ...existing,
      text: `${existing.text}${incoming.text}`,
    };
  }
  if (existing.kind === "thinking_delta" && incoming.kind === "thinking_delta") {
    return {
      ...existing,
      text: `${existing.text}${incoming.text}`,
    };
  }
  if (existing.kind === "tool_output_delta" && incoming.kind === "tool_output_delta") {
    return {
      ...existing,
      chunk: `${existing.chunk}${incoming.chunk}`,
    };
  }
  return null;
}

/**
 * Buffers incoming `EphemeralDelta` frames for a thread and flushes coalesced
 * chunks at most once per animation frame (or 50 ms in unfocused windows).
 */
export class DeltaBatcher {
  private readonly onFlush: (deltas: ReadonlyArray<EphemeralDelta>) => void;
  private readonly maxMessageBytes: number;
  private readonly fallbackMs: number;
  private readonly buffer = new Map<string, BufferedDelta>();
  private bufferedBytes = 0;
  private rafId: number | null = null;
  private timeoutId: ReturnType<typeof setTimeout> | null = null;
  private disposed = false;

  constructor(
    onFlush: (deltas: ReadonlyArray<EphemeralDelta>) => void,
    options: DeltaBatcherOptions = {},
  ) {
    this.onFlush = onFlush;
    this.maxMessageBytes = options.maxMessageBytes ?? DEFAULT_MAX_DELTA_MESSAGE_BYTES;
    this.fallbackMs = options.fallbackMs ?? DEFAULT_DELTA_FALLBACK_MS;
  }

  /** Running UTF-8 byte count across all buffered deltas waiting to flush. */
  get pendingBytes(): number {
    return this.bufferedBytes;
  }

  /** Queues an ephemeral delta for coalesced delivery on the next scheduled flush. */
  push(delta: EphemeralDelta): void {
    if (this.disposed) {
      return;
    }

    const key = deltaCoalesceKey(delta);
    const incomingBytes = deltaPayloadBytes(delta);
    const existing = this.buffer.get(key);
    if (!existing) {
      const capped = this.capDeltaSize(delta, incomingBytes);
      this.buffer.set(key, capped);
      this.bufferedBytes += capped.bytes;
      this.scheduleFlush();
      return;
    }

    const merged = mergeDeltaPair(existing.delta, delta);
    if (merged === null) {
      const capped = this.capDeltaSize(delta, incomingBytes);
      this.buffer.set(key, capped);
      this.bufferedBytes += capped.bytes - existing.bytes;
      this.scheduleFlush();
      return;
    }

    const combinedBytes =
      existing.bytes +
      incomingBytes +
      joinedSurrogateByteAdjustment(deltaPayloadText(existing.delta), deltaPayloadText(delta));
    if (combinedBytes > this.maxMessageBytes) {
      this.flushNow();
      const capped = this.capDeltaSize(delta, incomingBytes);
      this.buffer.set(key, capped);
      this.bufferedBytes += capped.bytes;
      this.scheduleFlush();
      return;
    }

    this.buffer.set(key, { delta: merged, bytes: combinedBytes });
    this.bufferedBytes += combinedBytes - existing.bytes;
    this.scheduleFlush();
  }

  /** Synchronously emits all buffered deltas if any are pending. */
  flushNow(): void {
    this.clearTimers();
    if (this.buffer.size === 0 || this.disposed) {
      this.buffer.clear();
      this.bufferedBytes = 0;
      return;
    }
    const batch = Array.from(this.buffer.values(), (entry) => entry.delta);
    this.buffer.clear();
    this.bufferedBytes = 0;
    this.onFlush(batch);
  }

  /** Cancels any pending timers and clears buffered deltas without emitting. */
  dispose(): void {
    this.disposed = true;
    this.clearTimers();
    this.buffer.clear();
    this.bufferedBytes = 0;
  }

  private capDeltaSize(delta: EphemeralDelta, byteLength: number): BufferedDelta {
    if (delta.kind === "background_tasks_changed" || byteLength <= this.maxMessageBytes) {
      return { delta, bytes: byteLength };
    }
    const maxBytes = this.maxMessageBytes;
    const raw = delta.kind === "tool_output_delta" ? delta.chunk : delta.text;
    const encoded = UTF8_ENCODER.encode(raw).subarray(0, maxBytes);
    const clipped = UTF8_DECODER.decode(encoded);
    const clippedDelta =
      delta.kind === "tool_output_delta"
        ? { ...delta, chunk: clipped }
        : { ...delta, text: clipped };
    return { delta: clippedDelta, bytes: utf8ByteLength(clipped) };
  }

  private scheduleFlush(): void {
    if (this.rafId === null && typeof globalThis.requestAnimationFrame === "function") {
      this.rafId = globalThis.requestAnimationFrame(() => {
        this.flushNow();
      });
    }
    if (this.timeoutId === null) {
      this.timeoutId = globalThis.setTimeout(() => {
        this.flushNow();
      }, this.fallbackMs);
    }
  }

  private clearTimers(): void {
    if (this.rafId !== null && typeof globalThis.cancelAnimationFrame === "function") {
      globalThis.cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }
    if (this.timeoutId !== null) {
      globalThis.clearTimeout(this.timeoutId);
      this.timeoutId = null;
    }
  }
}
