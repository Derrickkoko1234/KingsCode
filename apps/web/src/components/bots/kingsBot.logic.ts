import { kingsBotPoses } from "@kingscode/client/kingsBot";
import type { BotAvatarReaction, BotMood } from "./botAvatar.logic";

export type KingsBotActivity = "Thinking" | "Speaking" | "Listening" | "Offline";

const REACTIONS = { eager: "Delighted", sleepy: "Sleepy", worried: "Concerned" } as const;

export function kingsBotPose(
  mood: BotMood,
  reaction: BotAvatarReaction,
  activity?: KingsBotActivity,
) {
  const [base, expression] = kingsBotPoses[mood];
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
