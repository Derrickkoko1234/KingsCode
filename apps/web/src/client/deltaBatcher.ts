/**
 * Coalesces high-frequency ephemeral streaming deltas via `requestAnimationFrame`
 * with a 50 ms `setTimeout` background fallback and a 256 KB per-message cap.
 */
import type { EphemeralDelta } from "@kingscode/protocol";

export const DEFAULT_MAX_DELTA_MESSAGE_BYTES = 256 * 1024;
export const DEFAULT_DELTA_FALLBACK_MS = 50;

const UTF8_ENCODER = new TextEncoder();

export interface DeltaBatcherOptions {
  readonly maxMessageBytes?: number;
  readonly fallbackMs?: number;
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

function deltaPayloadBytes(delta: EphemeralDelta): number {
  switch (delta.kind) {
    case "text_delta":
    case "thinking_delta":
      return UTF8_ENCODER.encode(delta.text).byteLength;
    case "tool_output_delta":
      return UTF8_ENCODER.encode(delta.chunk).byteLength;
    case "background_tasks_changed":
      return 0;
  }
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
  private readonly buffer = new Map<string, EphemeralDelta>();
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

  /** Queues an ephemeral delta for coalesced delivery on the next scheduled flush. */
  push(delta: EphemeralDelta): void {
    if (this.disposed) {
      return;
    }

    const key = deltaCoalesceKey(delta);
    const existing = this.buffer.get(key);
    if (!existing) {
      const capped = this.capDeltaSize(delta);
      this.buffer.set(key, capped);
      this.scheduleFlush();
      return;
    }

    const combinedBytes = deltaPayloadBytes(existing) + deltaPayloadBytes(delta);
    if (combinedBytes > this.maxMessageBytes) {
      this.flushNow();
      this.buffer.set(key, this.capDeltaSize(delta));
      this.scheduleFlush();
      return;
    }

    const merged = mergeDeltaPair(existing, delta);
    this.buffer.set(key, merged ?? delta);
    this.scheduleFlush();
  }

  /** Synchronously emits all buffered deltas if any are pending. */
  flushNow(): void {
    this.clearTimers();
    if (this.buffer.size === 0 || this.disposed) {
      this.buffer.clear();
      return;
    }
    const batch = Array.from(this.buffer.values());
    this.buffer.clear();
    this.onFlush(batch);
  }

  /** Cancels any pending timers and clears buffered deltas without emitting. */
  dispose(): void {
    this.disposed = true;
    this.clearTimers();
    this.buffer.clear();
  }

  private capDeltaSize(delta: EphemeralDelta): EphemeralDelta {
    if (
      delta.kind === "background_tasks_changed" ||
      deltaPayloadBytes(delta) <= this.maxMessageBytes
    ) {
      return delta;
    }
    const maxBytes = this.maxMessageBytes;
    const raw = delta.kind === "tool_output_delta" ? delta.chunk : delta.text;
    const encoded = UTF8_ENCODER.encode(raw).slice(0, maxBytes);
    const clipped = new TextDecoder().decode(encoded);
    if (delta.kind === "tool_output_delta") {
      return { ...delta, chunk: clipped };
    }
    return { ...delta, text: clipped };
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
