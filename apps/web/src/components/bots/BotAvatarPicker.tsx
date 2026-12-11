/**
 * Chooses a bot's avatar: KingsBot or a drawn style, a color, Shuffle for a new variation,
 * and interactive mood pills so the user can preview how the bot animates in every state.
 */
import type { BotAvatar as BotAvatarValue } from "@kingscode/protocol";
import { useGT, useMessages } from "gt-react";
import { ShuffleIcon } from "lucide-react";
import { useState } from "react";

import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import { BotAvatar } from "./BotAvatar";
import {
  avatarStyleLabel,
  BOT_AVATAR_COLORS,
  BOT_AVATAR_STYLES,
  BOT_PREVIEW_MOODS,
  type BotMood,
  botMoodLabel,
  shuffledAvatar,
} from "./botAvatar.logic";

export function BotAvatarPicker({
  value,
  onChange,
  disabled = false,
}: {
  readonly value: BotAvatarValue;
  readonly onChange: (next: BotAvatarValue) => void;
  readonly disabled?: boolean;
}) {
  const gt = useGT();
  const messages = useMessages();
  const [previewMood, setPreviewMood] = useState<BotMood>("idle");

  return (
    <div className="space-y-3">
      <div className="grid gap-4">
        <div className="flex items-center gap-3">
          <div className="flex size-28 shrink-0 items-center justify-center rounded-2xl border bg-muted/30 p-2">
            <BotAvatar
              avatar={value}
              size="xl"
              className="size-24"
              mood={previewMood}
              interactive
            />
          </div>
          <div
            className="flex flex-wrap justify-center gap-1"
            role="radiogroup"
            aria-label={gt("Preview animation state")}
          >
            {BOT_PREVIEW_MOODS.map((mood) => {
              const active = previewMood === mood;
              return (
                <button
                  key={mood}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  className={cn(
                    "rounded-full px-2 py-0.5 text-2xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                    active
                      ? "bg-primary text-primary-foreground"
                      : "bg-muted text-muted-foreground hover:text-foreground",
                  )}
                  onClick={() => setPreviewMood(mood)}
                >
                  {botMoodLabel(mood, messages)}
                </button>
              );
            })}
          </div>
        </div>
        <div className="grid min-w-0 flex-1 gap-3">
          <div
            className="grid grid-cols-4 gap-1.5 sm:grid-cols-8"
            role="radiogroup"
            aria-label={gt("Avatar style")}
          >
            {BOT_AVATAR_STYLES.map((style) => {
              const selected = value.style === style;
              return (
                <button
                  key={style}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  disabled={disabled}
                  className={cn(
                    "flex min-w-0 flex-col items-center gap-1 rounded-xl border px-0.5 py-2 text-2xs text-muted-foreground transition-colors hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                    selected && "border-primary bg-accent/40 text-foreground",
                  )}
                  onClick={() => onChange({ ...value, style })}
                >
                  <BotAvatar
                    avatar={{ ...value, style }}
                    size="sm"
                    mood={selected ? previewMood : "idle"}
                    still={!selected || style === "kingsbot"}
                  />
                  <span className="max-w-full truncate">{avatarStyleLabel(style, messages)}</span>
                </button>
              );
            })}
          </div>
          {value.style !== "kingsbot" && (
            <div className="flex flex-wrap items-center gap-1.5">
              <div
                className="flex flex-wrap gap-1.5"
                role="radiogroup"
                aria-label={gt("Avatar color")}
              >
                {BOT_AVATAR_COLORS.map((color) => (
                  <button
                    key={color}
                    type="button"
                    role="radio"
                    aria-checked={value.color === color}
                    aria-label={color}
                    disabled={disabled}
                    className={cn(
                      "size-6 rounded-full transition-transform hover:scale-110 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                      value.color === color &&
                        "ring-2 ring-ring ring-offset-2 ring-offset-background",
                    )}
                    style={{ backgroundColor: color }}
                    onClick={() => onChange({ ...value, color })}
                  />
                ))}
              </div>
              <Button
                size="xs"
                variant="ghost"
                disabled={disabled}
                onClick={() => onChange(shuffledAvatar(value))}
              >
                <ShuffleIcon className="size-3.5" />
                {gt("Shuffle")}
              </Button>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
