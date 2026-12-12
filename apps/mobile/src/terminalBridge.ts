// Defines terminal key mappings and validates messages crossing the WebView bridge.
import { Base64 } from "effect/encoding";

/** Labels and accessible names for the terminal's momentary shortcut keys. */
export const terminalShortcuts = {
  Escape: { label: "Esc", name: "Escape", data: "\x1b" },
  Tab: { label: "Tab", name: "Tab", data: "\t" },
  ArrowLeft: { label: "←", name: "Left arrow", direction: "D" },
  ArrowDown: { label: "↓", name: "Down arrow", direction: "B" },
  ArrowUp: { label: "↑", name: "Up arrow", direction: "A" },
  ArrowRight: { label: "→", name: "Right arrow", direction: "C" },
  Interrupt: { label: "Ctrl-C", name: "Control C", data: "\x03" },
} as const;

export type TerminalShortcut = keyof typeof terminalShortcuts;

/** Control is a local modifier and must never become a WebView shortcut message. */
export type TerminalToolbarKey = TerminalShortcut | "Control";

/** Restores only recognized hidden keys. Missing or corrupt preferences show all shortcuts. */
export function parseHiddenShortcuts(value: string | null): TerminalToolbarKey[] {
  if (!value) return [];
  try {
    const keys: unknown = JSON.parse(value);
    if (!Array.isArray(keys)) return [];
    return keys.filter(
      (key): key is TerminalToolbarKey =>
        typeof key === "string" && (key === "Control" || Object.hasOwn(terminalShortcuts, key)),
    );
  } catch {
    return [];
  }
}

/** Encodes a shortcut in the PTY's cursor-key mode, including Control-arrow sequences. */
export function encodeTerminalShortcut(
  key: TerminalShortcut,
  hasControl: boolean,
  usesApplicationCursorKeys: boolean,
): string {
  const shortcut = terminalShortcuts[key];
  if ("data" in shortcut) return shortcut.data;
  const prefix = hasControl ? "\x1b[1;5" : usesApplicationCursorKeys ? "\x1bO" : "\x1b[";
  return prefix + shortcut.direction;
}

/** Converts one ASCII key to its Control character, preserving composition and pasted text. */
export function encodeTerminalControl(data: string): string {
  if (data.length !== 1) return data;
  if (data === " ") return "\x00";
  if (data === "?") return "\x7f";
  if (/^[@-_a-z]$/.test(data)) return String.fromCharCode(data.charCodeAt(0) & 0x1f);
  return data;
}

const OUTPUT_CHUNK_BYTES = 32 * 1024;

/** Bounds each bridge call and keeps UTF-8 and control bytes intact across chunk boundaries. */
export function* encodeTerminalOutput(data: string | Uint8Array): Generator<string> {
  const bytes = typeof data === "string" ? new TextEncoder().encode(data) : data;
  for (let start = 0; start < bytes.length; start += OUTPUT_CHUNK_BYTES) {
    yield Base64.encode(bytes.subarray(start, start + OUTPUT_CHUNK_BYTES));
  }
}

export interface TerminalGrid {
  readonly cols: number;
  readonly rows: number;
}

type TerminalMessage =
  | { readonly type: "resize"; readonly cols: number; readonly rows: number }
  | { readonly type: "input"; readonly data: string; readonly binary: boolean }
  | {
      readonly type: "shortcut";
      readonly key: TerminalShortcut;
      readonly applicationCursorKeys: boolean;
    };

// A bridge message can carry multiple RPC-sized chunks from a single paste.
const MAX_INPUT_LENGTH = 128 * 1024;

/** Accepts only bounded input, known shortcuts and dimensions supported by the PTY. */
export function parseTerminalMessage(raw: unknown): TerminalMessage | null {
  if (typeof raw !== "string" || raw.length > MAX_INPUT_LENGTH * 6 + 100) return null;
  let message: unknown;
  try {
    message = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!message || typeof message !== "object" || !("type" in message)) return null;

  switch (message.type) {
    case "input":
      if (
        "data" in message &&
        typeof message.data === "string" &&
        message.data.length > 0 &&
        message.data.length <= MAX_INPUT_LENGTH &&
        "binary" in message &&
        typeof message.binary === "boolean" &&
        (!message.binary || !/[\u0100-\u{10ffff}]/u.test(message.data))
      )
        return { type: "input", data: message.data, binary: message.binary };
      return null;
    case "resize":
      if (
        "cols" in message &&
        typeof message.cols === "number" &&
        Number.isInteger(message.cols) &&
        message.cols >= 1 &&
        message.cols <= 1000 &&
        "rows" in message &&
        typeof message.rows === "number" &&
        Number.isInteger(message.rows) &&
        message.rows >= 1 &&
        message.rows <= 500
      )
        return { type: "resize", cols: message.cols, rows: message.rows };
      return null;
    case "shortcut":
      if (
        "key" in message &&
        typeof message.key === "string" &&
        Object.hasOwn(terminalShortcuts, message.key) &&
        "applicationCursorKeys" in message &&
        typeof message.applicationCursorKeys === "boolean"
      )
        return {
          type: "shortcut",
          key: message.key as TerminalShortcut,
          applicationCursorKeys: message.applicationCursorKeys,
        };
      return null;
    default:
      return null;
  }
}
