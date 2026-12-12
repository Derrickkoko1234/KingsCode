/**
 * Chooses a bot's avatar: KingsBot or a drawn style, a color, Shuffle for a new variation,
 * and interactive mood pills so the user can preview how the bot animates in every state.
 */
import type { BotAvatar as BotAvatarValue } from "@kingscode/protocol";
import { useGT, useMessages } from "gt-react";
import { ShuffleIcon } from "lucide-react";
import type { ViewModelInstance } from "@rive-app/webgl2";
import { BOT_FINISHES, BOT_SHAPES, useKingsBotMotion } from "./kingsBotSettings";
import { requestKingsBotGesture } from "./kingsBotInputs";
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

function displayName(value: string) {
  return value.replace(/([a-z])([A-Z])/g, "$1 $2");
}

/** Keep catalog experiments on the preview canvas, outside saved bot settings. */
function KingsBotCatalog({ model }: { model: ViewModelInstance }) {
  const [gesture, setGesture] = useState("Wave");
  const [trace, setTrace] = useState("");
  const selectClass = "min-w-0 rounded-md border bg-background px-2 py-1";
  return (
    <details
      className="text-xs"
      onToggle={(event) => {
        if (!event.currentTarget.open) return;
        const interaction = model.trigger("interactionEvent")!;
        interaction.off();
        interaction.on(() => setTrace(model.enum("lastInteraction")!.value));
        for (const key of ["completedId", "cancelledId"]) {
          const output = model.number(key)!;
          output.off();
          output.on(() => setTrace(`${key} #${output.value}`));
        }
      }}
    >
      <summary className="cursor-pointer">Developer animation catalog</summary>
      <div className="mt-2 grid gap-2">
        {["activity", "expressionOverride", "gesture"].map((key) => {
          const input = model.enum(key)!;
          return (
            <label key={key} className="grid grid-cols-2 items-center">
              {key}
              <select
                className={selectClass}
                defaultValue={key === "gesture" ? gesture : input.value}
                onChange={(event) => {
                  if (key === "gesture") setGesture(event.target.value);
                  else input.value = event.target.value;
                }}
              >
                {input.values
                  .filter((value) => value !== "None")
                  .map((value) => (
                    <option key={value}>{value}</option>
                  ))}
              </select>
            </label>
          );
        })}
        <div className="flex items-center gap-2">
          <Button type="button" size="xs" onClick={() => requestKingsBotGesture(model, gesture)}>
            Play gesture
          </Button>
          <output>{trace}</output>
        </div>
        <p className="text-muted-foreground">
          Interaction outputs ·{" "}
          {model
            .enum("lastInteraction")!
            .values.filter((value) => value !== "None")
            .join(" · ")}
        </p>
      </div>
    </details>
  );
}

/** Choose a saved avatar and try moods without dispatching any real bot actions. */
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
  const [model, setModel] = useState<ViewModelInstance | null>(null);
  const [fetchActive, setFetchActive] = useState(false);
  const [motion, setMotion] = useKingsBotMotion();
  const isKingsBot = value.style === "kingsbot";
  const [previewMood, setPreviewMood] = useState<BotMood>("idle");

  return (
    <div className="space-y-3">
      <div className="grid gap-4">
        <div className="flex items-center gap-3">
          <div className="flex size-28 shrink-0 items-center justify-center rounded-2xl border bg-muted/30 p-2">
            <BotAvatar
              preview={{ onModel: setModel, fetchActive }}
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
            className="grid grid-cols-4 gap-1.5 sm:grid-cols-[1.35fr_repeat(7,minmax(0,1fr))]"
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
          {isKingsBot && (
            <>
              <fieldset disabled={disabled}>
                <legend className="mb-1.5 text-xs font-medium">{gt("Character")}</legend>
                <div className="grid grid-cols-5 gap-1.5">
                  {BOT_SHAPES.map((botShape) => (
                    <button
                      key={botShape}
                      type="button"
                      className="flex min-w-0 flex-col items-center rounded-xl border px-0.5 py-1.5 text-2xs hover:bg-accent/40 focus-visible:ring-2 focus-visible:ring-ring aria-pressed:border-primary aria-pressed:bg-accent/40"
                      aria-pressed={(value.botShape ?? BOT_SHAPES[0]) === botShape}
                      onClick={() => onChange({ ...value, botShape })}
                    >
                      <BotAvatar avatar={{ ...value, botShape }} size="lg" still />
                      <span className="max-w-full truncate">{displayName(botShape)}</span>
                    </button>
                  ))}
                </div>
              </fieldset>
              <div className="grid grid-cols-2 gap-2 text-xs">
                <label className="grid gap-1.5">
                  {gt("Finish")}
                  <select
                    disabled={disabled}
                    className="rounded-md border bg-background px-2 py-1.5"
                    value={value.finish ?? BOT_FINISHES[0]}
                    onChange={(event) => {
                      const finish = BOT_FINISHES.find((item) => item === event.target.value);
                      if (finish) onChange({ ...value, finish });
                    }}
                  >
                    {BOT_FINISHES.map((finish) => (
                      <option key={finish} value={finish}>
                        {displayName(finish)}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="grid gap-1.5">
                  {gt("Motion on this device")}
                  <select
                    className="rounded-md border bg-background px-2 py-1.5"
                    value={motion}
                    onChange={(event) => {
                      const next = event.target.value;
                      if (
                        next === "system" ||
                        next === "full" ||
                        next === "gentle" ||
                        next === "reduced"
                      )
                        setMotion(next);
                    }}
                  >
                    <option value="system">{gt("System")}</option>
                    <option value="full">{gt("Full")}</option>
                    <option value="gentle">{gt("Gentle")}</option>
                    <option value="reduced">{gt("Reduced")}</option>
                  </select>
                </label>
              </div>
              {model && (
                <div className="flex items-center gap-3 text-xs">
                  <Button
                    type="button"
                    size="xs"
                    variant="outline"
                    onClick={() => requestKingsBotGesture(model, "Wave")}
                  >
                    {gt("Wave")}
                  </Button>
                  <Button
                    type="button"
                    size="xs"
                    variant="outline"
                    onClick={() => requestKingsBotGesture(model, "InteractiveHighFive")}
                  >
                    {gt("High five")}
                  </Button>
                  <label className="flex items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={fetchActive}
                      onChange={(event) => setFetchActive(event.target.checked)}
                    />
                    {gt("Play fetch")}
                  </label>
                </div>
              )}
              {import.meta.env.DEV && model && <KingsBotCatalog model={model} />}
            </>
          )}
          {!isKingsBot && (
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
