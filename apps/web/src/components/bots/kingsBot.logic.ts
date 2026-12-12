import type { BotAvatarReaction, BotMood } from "./botAvatar.logic";

export type KingsBotActivity = "Thinking" | "Speaking" | "Listening" | "Offline";

const POSES = {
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

const REACTIONS = { eager: "Delighted", sleepy: "Sleepy", worried: "Concerned" } as const;

export function kingsBotPose(
  mood: BotMood,
  reaction: BotAvatarReaction,
  activity?: KingsBotActivity,
) {
  const [base, expression] = POSES[mood];
  return {
    activity: activity ?? base,
    expression:
      activity === "Offline" || mood === "paused"
        ? "Auto"
        : reaction !== "none"
          ? REACTIONS[reaction]
          : activity
            ? "Auto"
            : expression,
  };
}

/** Gestures are requests, not looping states. Hover and render updates must never replay them. */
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
