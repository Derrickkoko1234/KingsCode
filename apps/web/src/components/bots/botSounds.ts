/**
 * The sounds a bot's notifications play. Each tone is made with the Web Audio API rather than a
 * file, so a new tone is a few lines here. Several notifications arriving together play once.
 */
import type { BotNotificationTone } from "@kingscode/protocol";
import { msg } from "gt-react";

import { m, type MessageResolver } from "../../i18n/messages";

export const BOT_NOTIFICATION_TONES: ReadonlyArray<BotNotificationTone> = [
  "chime",
  "ping",
  "bell",
  "bubble",
];

const TONE_LABELS = {
  chime: msg("Chime", { $context: "notification sound: two soft rising notes" }),
  ping: msg("Ping", { $context: "notification sound: one short bright note" }),
  bell: msg("Bell", { $context: "notification sound: a ringing bell" }),
  bubble: msg("Bubble", { $context: "notification sound: a quick light pop" }),
} as const;

export function toneLabel(tone: BotNotificationTone, resolve: MessageResolver = m): string {
  return resolve(TONE_LABELS[tone]);
}

/** Sounds closer together than this play once. */
const COALESCE_MS = 600;
const VOLUME = 0.18;

let context: AudioContext | undefined;
let lastPlayedAt = 0;

function audioContext(): AudioContext | null {
  if (typeof window === "undefined" || typeof window.AudioContext === "undefined") return null;
  context ??= new window.AudioContext();
  if (context.state === "suspended") void context.resume().catch(() => undefined);
  return context;
}

/** One note: a wave at `frequency` that starts at `at` seconds and fades out over `length`. */
function note(
  ctx: AudioContext,
  frequency: number,
  at: number,
  length: number,
  type: OscillatorType = "sine",
  gain = 1,
  glideTo?: number,
) {
  const oscillator = ctx.createOscillator();
  const envelope = ctx.createGain();
  const start = ctx.currentTime + at;
  oscillator.type = type;
  oscillator.frequency.setValueAtTime(frequency, start);
  if (glideTo !== undefined) {
    oscillator.frequency.exponentialRampToValueAtTime(glideTo, start + length * 0.5);
  }
  envelope.gain.setValueAtTime(0.0001, start);
  envelope.gain.exponentialRampToValueAtTime(VOLUME * gain, start + 0.012);
  envelope.gain.exponentialRampToValueAtTime(0.0001, start + length);
  oscillator.connect(envelope);
  envelope.connect(ctx.destination);
  oscillator.start(start);
  oscillator.stop(start + length + 0.05);
}

/** Plays `tone` now, unless another bot sound just played. */
export function playBotTone(tone: BotNotificationTone): void {
  const now = Date.now();
  if (now - lastPlayedAt < COALESCE_MS) return;
  const ctx = audioContext();
  if (ctx === null) return;
  lastPlayedAt = now;
  switch (tone) {
    case "chime":
      note(ctx, 880, 0, 0.45);
      note(ctx, 1318.5, 0.13, 0.6);
      return;
    case "ping":
      note(ctx, 1567.98, 0, 0.3, "triangle");
      return;
    case "bell":
      note(ctx, 660, 0, 1.3);
      note(ctx, 660 * 2.76, 0, 0.8, "sine", 0.35);
      note(ctx, 660 * 5.4, 0, 0.4, "sine", 0.15);
      return;
    case "bubble":
      note(ctx, 380, 0, 0.18, "sine", 1, 920);
      return;
  }
}
