/**
 * The pure parts of a bot's drawn avatar: its colors, seeded random details across all seven
 * styles, expressive terminal glyphs per mood, and the blob outlines the Blob style morphs between.
 */
import type { BotAvatar, BotAvatarStyle } from "@kingscode/protocol";
import { msg } from "gt-react";

import { m, type MessageResolver } from "../../i18n/messages";

/** What a bot is doing, which the avatar shows with its motion, expression, and status accents. */
export type BotMood =
  | "idle"
  | "waking"
  | "working"
  | "backup"
  | "needs-you"
  | "celebrating"
  | "quiet"
  | "paused"
  | "failing";

/** Short-lived interactive reactions driven by hovering nearby controls (Run, Pause, Delete). */
export type BotAvatarReaction = "none" | "eager" | "sleepy" | "worried";

export const KINGSBOT = { style: "kingsbot", color: "#0ea5e9", seed: 0 } as const;

export const BOT_AVATAR_STYLES: ReadonlyArray<BotAvatarStyle> = [
  "kingsbot",
  "orb",
  "blob",
  "face",
  "dots",
  "terminal",
  "radar",
  "prism",
];

/** Moods shown in the avatar picker so users can preview every state live. */
export const BOT_PREVIEW_MOODS: ReadonlyArray<BotMood> = [
  "idle",
  "waking",
  "working",
  "backup",
  "needs-you",
  "celebrating",
  "quiet",
  "paused",
  "failing",
];

const STYLE_LABELS = {
  kingsbot: msg("KingsBot"),
  orb: msg("Orb", { $context: "bot avatar style: a glowing sphere" }),
  blob: msg("Blob", { $context: "bot avatar style: a soft shape that changes form" }),
  face: msg("Face", { $context: "bot avatar style: a rounded face that blinks" }),
  dots: msg("Dots", { $context: "bot avatar style: a cluster of pulsing dots" }),
  terminal: msg("Retro", {
    $context: "bot avatar style: a friendly retro screen with expressive eyes",
  }),
  radar: msg("Radar", { $context: "bot avatar style: a gentle sweeping scanner" }),
  prism: msg("Crystal", { $context: "bot avatar style: a faceted crystal with a soft ring" }),
} as const;

const MOOD_LABELS = {
  idle: msg("Idle"),
  waking: msg("Waking"),
  working: msg("Working"),
  backup: msg("Backup"),
  "needs-you": msg("Waiting"),
  celebrating: msg("Done"),
  quiet: msg("All clear"),
  paused: msg("Sleeping"),
  failing: msg("Stuck"),
} as const;

export function avatarStyleLabel(style: BotAvatarStyle, resolve: MessageResolver = m): string {
  return resolve(STYLE_LABELS[style]);
}

export function botMoodLabel(mood: BotMood, resolve: MessageResolver = m): string {
  return resolve(MOOD_LABELS[mood]);
}

/** The colors the avatar picker offers; any `#rrggbb` color still draws. */
export const BOT_AVATAR_COLORS: ReadonlyArray<string> = [
  "#6366f1",
  "#8b5cf6",
  "#ec4899",
  "#ef4444",
  "#f59e0b",
  "#22c55e",
  "#14b8a6",
  "#0ea5e9",
  "#64748b",
];

const FALLBACK_COLOR = "#6366f1";

/** A bot with no avatar yet gets an orb whose color and seed come from its id. */
export function resolveBotAvatar(avatar: BotAvatar | null, key: string): BotAvatar {
  if (avatar !== null) return avatar;
  const hash = hashString(key);
  return {
    style: "orb",
    color: BOT_AVATAR_COLORS[hash % BOT_AVATAR_COLORS.length] ?? FALLBACK_COLOR,
    seed: hash % 10_000,
  };
}

/** A fresh avatar for the picker's Shuffle: a new seed, keeping the style and color. */
export function shuffledAvatar(avatar: BotAvatar, random: () => number = Math.random): BotAvatar {
  let seed = Math.floor(random() * 10_000);
  if (seed === avatar.seed) seed = (seed + 1) % 10_000;
  return { ...avatar, seed };
}

/** Deterministic negative animation phase offset so sibling bots breathe and blink out of sync. */
export function ambientPhaseOffsetSeconds(seed: number): number {
  const random = seededRandom(seed ^ 0x51f2);
  return -Math.round(random() * 60) / 10;
}

/** FNV-1a: a small, stable hash so the same key always draws the same avatar. */
export function hashString(value: string): number {
  let hash = 0x811c9dc5;
  for (let index = 0; index < value.length; index += 1) {
    hash ^= value.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return hash >>> 0;
}

/** Mulberry32: a seeded generator, so an avatar's random details never change between renders. */
export function seededRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4_294_967_296;
  };
}

interface Rgb {
  readonly r: number;
  readonly g: number;
  readonly b: number;
}

function parseHex(color: string): Rgb {
  const match = /^#([0-9a-f]{6})$/i.exec(color.trim());
  const hex = match?.[1] ?? FALLBACK_COLOR.slice(1);
  return {
    r: Number.parseInt(hex.slice(0, 2), 16),
    g: Number.parseInt(hex.slice(2, 4), 16),
    b: Number.parseInt(hex.slice(4, 6), 16),
  };
}

function toHex({ r, g, b }: Rgb): string {
  const part = (value: number) =>
    Math.round(Math.min(255, Math.max(0, value)))
      .toString(16)
      .padStart(2, "0");
  return `#${part(r)}${part(g)}${part(b)}`;
}

/** `color` moved `amount` (0–1) of the way toward `toward`. */
export function mixColor(color: string, toward: string, amount: number): string {
  const from = parseHex(color);
  const to = parseHex(toward);
  return toHex({
    r: from.r + (to.r - from.r) * amount,
    g: from.g + (to.g - from.g) * amount,
    b: from.b + (to.b - from.b) * amount,
  });
}

/** The shades one avatar is drawn with, all derived from its main color. */
export interface AvatarPalette {
  readonly base: string;
  readonly light: string;
  readonly highlight: string;
  readonly dark: string;
  readonly deep: string;
}

export function avatarPalette(color: string): AvatarPalette {
  const base = toHex(parseHex(color));
  return {
    base,
    light: mixColor(base, "#ffffff", 0.35),
    highlight: mixColor(base, "#ffffff", 0.75),
    dark: mixColor(base, "#000000", 0.3),
    deep: mixColor(base, "#000000", 0.55),
  };
}

/**
 * A closed, smooth outline through points around (32, 32): each point's distance from the
 * center is `radius` scaled by its wobble. Catmull-Rom turned into cubic Béziers, so the same
 * number of wobbles always gives the same commands and the outlines can morph into each other.
 */
export function blobPath(wobbles: ReadonlyArray<number>, radius = 22): string {
  const count = wobbles.length;
  if (count < 3) return "";
  const points = wobbles.map((wobble, index) => {
    const angle = (index / count) * Math.PI * 2 - Math.PI / 2;
    return {
      x: 32 + Math.cos(angle) * radius * wobble,
      y: 32 + Math.sin(angle) * radius * wobble,
    };
  });
  const at = (index: number) => points[((index % count) + count) % count] ?? { x: 32, y: 32 };
  const round = (value: number) => Math.round(value * 100) / 100;
  const first = at(0);
  let path = `M${round(first.x)} ${round(first.y)}`;
  for (let index = 0; index < count; index += 1) {
    const p0 = at(index - 1);
    const p1 = at(index);
    const p2 = at(index + 1);
    const p3 = at(index + 2);
    const c1x = p1.x + (p2.x - p0.x) / 6;
    const c1y = p1.y + (p2.y - p0.y) / 6;
    const c2x = p2.x - (p3.x - p1.x) / 6;
    const c2y = p2.y - (p3.y - p1.y) / 6;
    path += ` C${round(c1x)} ${round(c1y)} ${round(c2x)} ${round(c2y)} ${round(p2.x)} ${round(p2.y)}`;
  }
  return `${path} Z`;
}

/** The Blob style's outlines for one seed: three shapes it morphs through and back. */
export function blobFrames(seed: number, points = 7): ReadonlyArray<string> {
  const random = seededRandom(seed);
  return [0, 1, 2].map(() =>
    blobPath(Array.from({ length: points }, () => 0.84 + random() * 0.26)),
  );
}

/** Where the Dots style puts its dots for one seed, in a 64-unit box. */
export interface DotLayout {
  readonly x: number;
  readonly y: number;
  readonly r: number;
}

export function dotLayout(seed: number): ReadonlyArray<DotLayout> {
  const layouts: ReadonlyArray<ReadonlyArray<DotLayout>> = [
    // Three in a row.
    [
      { x: 16, y: 32, r: 7 },
      { x: 32, y: 32, r: 7 },
      { x: 48, y: 32, r: 7 },
    ],
    // A triangle.
    [
      { x: 32, y: 19, r: 8.5 },
      { x: 20, y: 41, r: 8.5 },
      { x: 44, y: 41, r: 8.5 },
    ],
    // A square of four.
    [
      { x: 22, y: 22, r: 7.5 },
      { x: 42, y: 22, r: 7.5 },
      { x: 42, y: 42, r: 7.5 },
      { x: 22, y: 42, r: 7.5 },
    ],
    // A ring of six around one.
    [
      { x: 32, y: 32, r: 6 },
      ...Array.from({ length: 6 }, (_, index) => {
        const angle = (index / 6) * Math.PI * 2 - Math.PI / 2;
        return {
          x: Math.round((32 + Math.cos(angle) * 18) * 100) / 100,
          y: Math.round((32 + Math.sin(angle) * 18) * 100) / 100,
          r: 5,
        };
      }),
    ],
  ];
  return layouts[seed % layouts.length] ?? layouts[0] ?? [];
}

/** The Face style's features for one seed. */
export interface FaceFeatures {
  /** Eye shape: round dots or tall capsules. */
  readonly eyes: "round" | "capsule";
  readonly antenna: boolean;
  readonly cheeks: boolean;
}

export function faceFeatures(seed: number): FaceFeatures {
  const random = seededRandom(seed);
  return {
    eyes: random() < 0.5 ? "round" : "capsule",
    antenna: random() < 0.5,
    cheeks: random() < 0.6,
  };
}

/** The Terminal (CRT) style's seeded details. */
export interface TerminalFeatures {
  readonly cornerRadius: number;
  readonly hasStand: boolean;
  readonly promptSymbol: ">" | "$" | "~";
}

export function terminalFeatures(seed: number): TerminalFeatures {
  const random = seededRandom(seed ^ 0x1337);
  const symbols: ReadonlyArray<">" | "$" | "~"> = [">", "$", "~"];
  return {
    cornerRadius: random() < 0.5 ? 10 : 14,
    hasStand: random() < 0.65,
    promptSymbol: symbols[Math.floor(random() * symbols.length)] ?? ">",
  };
}

/** The retro ASCII face drawn on the CRT screen for a given mood and hover reaction. */
export function terminalFaceForMood(
  mood: BotMood,
  reaction: BotAvatarReaction = "none",
): { readonly glyph: string; readonly showCursor: boolean } {
  if (reaction === "eager" && mood !== "paused") {
    return { glyph: "!_!", showCursor: true };
  }
  if (reaction === "sleepy") {
    return { glyph: "-_-", showCursor: false };
  }
  if (reaction === "worried") {
    return { glyph: "o_O", showCursor: false };
  }
  switch (mood) {
    case "waking":
      return { glyph: "o_o", showCursor: true };
    case "working":
      return { glyph: ">_>", showCursor: true };
    case "backup":
      return { glyph: "~_~", showCursor: true };
    case "needs-you":
      return { glyph: "?_?", showCursor: false };
    case "celebrating":
      return { glyph: "^_^", showCursor: false };
    case "quiet":
      return { glyph: "._.", showCursor: false };
    case "paused":
      return { glyph: "-_-", showCursor: false };
    case "failing":
      return { glyph: "x_x", showCursor: false };
    case "idle":
      return { glyph: "•_•", showCursor: true };
  }
}

/** One target blip on the Radar sentinel's scope. */
export interface RadarBlip {
  readonly x: number;
  readonly y: number;
  readonly r: number;
  readonly delaySec: number;
}

export interface RadarFeatures {
  readonly blips: ReadonlyArray<RadarBlip>;
  readonly startAngle: number;
  readonly rings: 2 | 3;
}

export function radarFeatures(seed: number): RadarFeatures {
  const random = seededRandom(seed ^ 0x7a12);
  const count = random() < 0.5 ? 2 : 3;
  const blips: Array<RadarBlip> = [];
  for (let index = 0; index < count; index += 1) {
    const angle = (index / count) * Math.PI * 2 + random() * 1.4;
    const dist = 7 + random() * 12;
    blips.push({
      x: Math.round((32 + Math.cos(angle) * dist) * 100) / 100,
      y: Math.round((32 + Math.sin(angle) * dist) * 100) / 100,
      r: index === 0 ? 2.4 : 1.8,
      delaySec: Math.round((angle / (Math.PI * 2)) * 24) / 10,
    });
  }
  return {
    blips,
    startAngle: Math.floor(random() * 360),
    rings: random() < 0.5 ? 2 : 3,
  };
}

/** The Prism wireframe crystal's seeded details. */
export interface PrismFeatures {
  readonly ringTilt: number;
  readonly ringSkew: number;
  readonly sides: 6 | 8;
}

export function prismFeatures(seed: number): PrismFeatures {
  const random = seededRandom(seed ^ 0x4c91);
  return {
    ringTilt: Math.round(-35 + random() * 70),
    ringSkew: Math.round(10 + random() * 5),
    sides: random() < 0.5 ? 6 : 8,
  };
}
