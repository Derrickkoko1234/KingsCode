// State machine values for the KingsBot artboard on mobile and desktop.
import type { BotMood } from "./botStatus.ts";

/** The activity and expressionOverride enum values exposed by AB_KingsBot_Master. */
export const kingsBotPoses = {
  idle: ["Idle", "Auto"],
  waking: ["Idle", "Auto"],
  working: ["Coding", "Auto"],
  backup: ["Thinking", "Determined"],
  "needs-you": ["Listening", "Curious"],
  celebrating: ["Success", "Auto"],
  quiet: ["Idle", "Happy"],
  paused: ["Sleep", "Auto"],
  failing: ["Error", "Concerned"],
} as const satisfies Record<BotMood, readonly [string, string]>;

/** A queued run shows the thinking loop until the agent starts writing. */
export function kingsBotActivity(mood: BotMood, queued: boolean) {
  return mood === "working" && queued ? "Thinking" : kingsBotPoses[mood][0];
}

/** Request one gesture per transition, even when the list refreshes repeatedly. */
export function kingsBotGesture(previous: BotMood | null, mood: BotMood, welcome: boolean) {
  if (previous === mood) return null;
  if (mood === "waking") return "Wake";
  if (mood === "celebrating") return "Celebrate";
  if (mood === "quiet") return "Nod";
  if (mood === "paused" || mood === "failing") return null;
  if (previous === "paused") return "Wake";
  if (previous === "failing") return "Recover";
  if (previous === null && welcome && mood === "idle") return "Wave";
  return null;
}
