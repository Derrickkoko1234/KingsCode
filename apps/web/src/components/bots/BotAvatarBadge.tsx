import type { Bot } from "@kingscode/protocol";

import { cn } from "../../lib/utils";

/** A bot's (or template's) emoji on a rounded square, tinted with its color when it has one. */
export function BotAvatarBadge({
  avatar,
  size = "sm",
}: {
  readonly avatar: Bot["avatar"];
  readonly size?: "sm" | "lg";
}) {
  const emoji = avatar?.emoji ?? "🤖";
  const color = avatar?.color ?? null;
  // A plain hex color gets a quiet tint behind the emoji; anything else falls back to the theme.
  const tint = color !== null && /^#[0-9a-fA-F]{6}$/.test(color) ? `${color}26` : null;
  return (
    <span
      aria-hidden="true"
      className={cn(
        "flex shrink-0 items-center justify-center rounded-lg bg-muted",
        size === "lg" ? "size-11 text-2xl" : "size-8 text-base",
      )}
      style={tint === null ? undefined : { backgroundColor: tint }}
    >
      {emoji}
    </span>
  );
}
