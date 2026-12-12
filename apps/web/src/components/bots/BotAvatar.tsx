/**
 * A bot's drawn avatar: an orb, blob, face, dot cluster, CRT terminal, radar sentinel or prism
 * crystal in the bot's color, choreographed to show what the bot is doing right now — breathing
 * calmly while idle, spinning up with orbiting sparks while working, tilting with a question mark
 * when it needs you, celebrating a finished run, drifting zZz while sleeping, and glitching on
 * error. Supports subtle cursor tracking and button-hover reactions, and stops all motion when
 * reduced motion is requested.
 */
import type { BotAvatar as BotAvatarValue } from "@kingscode/protocol";
import { type CSSProperties, type PointerEvent, useId, useState } from "react";

import { useKingsBotMotion } from "./kingsBotSettings";
import { KingsBotAvatar, type KingsBotPreview } from "./KingsBotAvatar";
import type { KingsBotActivity } from "./kingsBot.logic";
import { useMediaQuery } from "../../hooks/useMediaQuery";
import { cn } from "../../lib/utils";
import {
  ambientPhaseOffsetSeconds,
  avatarPalette,
  type AvatarPalette,
  blobFrames,
  type BotAvatarReaction,
  type BotMood,
  dotLayout,
  faceFeatures,
  prismFeatures,
  radarFeatures,
  resolveBotAvatar,
  terminalFaceForMood,
  terminalFeatures,
} from "./botAvatar.logic";

const SIZES = {
  xs: "size-5",
  sm: "size-8",
  md: "size-10",
  lg: "size-14",
  xl: "size-20",
} as const;

export type BotAvatarSize = keyof typeof SIZES;

const MAX_LOOK_PX = 2.4;

export function BotAvatar({
  avatar,
  avatarKey,
  preview,
  dock = false,
  size = "sm",
  mood = "idle",
  reaction = "none",
  activity,
  welcome = false,
  interactive = false,
  still = false,
  className,
}: {
  readonly avatar: BotAvatarValue | null;
  /** Seeds the avatar of a bot that has none yet, usually the bot's id. */
  readonly avatarKey?: string;
  readonly preview?: KingsBotPreview | undefined;
  readonly dock?: boolean;
  readonly size?: BotAvatarSize;
  readonly mood?: BotMood;
  /** More specific Rive activity for queued runs or a live chat. */
  readonly activity?: KingsBotActivity | undefined;
  readonly welcome?: boolean;
  /** Short-lived reaction when the user hovers nearby controls like Run, Pause or Delete. */
  readonly reaction?: BotAvatarReaction;
  /** Enables subtle cursor tracking and hover perk-up on larger cards and previews. */
  readonly interactive?: boolean;
  /** Draws without motion, for dense lists where many avatars would be busy. */
  readonly still?: boolean;
  readonly className?: string;
}) {
  const id = useId().replace(/:/g, "");
  const reducedMotion = useMediaQuery("(prefers-reduced-motion: reduce)");
  const resolved = resolveBotAvatar(avatar, avatarKey ?? "bot");
  const palette = avatarPalette(resolved.color);
  const [motion] = useKingsBotMotion();
  const reduce =
    resolved.style === "kingsbot" && motion !== "system" ? motion === "reduced" : reducedMotion;
  const animate = !still && !reduce;
  const phase = ambientPhaseOffsetSeconds(resolved.seed);
  const [look, setLook] = useState<{ readonly x: number; readonly y: number }>({ x: 0, y: 0 });

  const kingsBot = resolved.style === "kingsbot";
  const handlePointerMove = (event: PointerEvent<HTMLSpanElement>) => {
    if (!interactive || !animate) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const nx = ((event.clientX - rect.left) / rect.width) * 2 - 1;
    const ny = ((event.clientY - rect.top) / rect.height) * 2 - 1;
    setLook({
      x: Math.max(-MAX_LOOK_PX, Math.min(MAX_LOOK_PX, nx * MAX_LOOK_PX)),
      y: Math.max(-MAX_LOOK_PX, Math.min(MAX_LOOK_PX, ny * MAX_LOOK_PX)),
    });
  };

  const handlePointerLeave = () => {
    if (look.x !== 0 || look.y !== 0) setLook({ x: 0, y: 0 });
  };

  const showDetailOverlays = size !== "xs";
  const styleVars = {
    "--bot-avatar-phase": `${phase}s`,
    "--bot-avatar-color": palette.base,
    "--bot-avatar-light": palette.light,
    "--bot-look-x": `${look.x.toFixed(2)}px`,
    "--bot-look-y": `${look.y.toFixed(2)}px`,
  } as CSSProperties;

  return (
    <span
      aria-hidden="true"
      data-mood={mood}
      data-reaction={reaction}
      data-interactive={interactive ? "true" : "false"}
      data-animate={animate ? "true" : "false"}
      style={styleVars}
      onPointerMove={interactive && !kingsBot ? handlePointerMove : undefined}
      onPointerLeave={interactive && !kingsBot ? handlePointerLeave : undefined}
      className={cn("bot-avatar relative inline-flex shrink-0 select-none", SIZES[size], className)}
    >
      {kingsBot ? (
        <>
          <KingsBotAvatar
            key={avatarKey}
            botId={avatarKey}
            avatar={resolved}
            preview={preview}
            dock={dock}
            gentle={motion === "gentle"}
            mood={mood}
            reaction={reaction}
            animate={animate}
            interactive={interactive}
            activity={activity}
            welcome={welcome}
          />
          {showDetailOverlays &&
            (mood === "needs-you" ||
              mood === "quiet" ||
              mood === "failing" ||
              mood === "paused" ||
              mood === "backup") && (
              <svg
                viewBox="0 0 64 64"
                className="pointer-events-none absolute inset-0 size-full overflow-visible"
              >
                <MoodAccents mood={mood} palette={palette} />
              </svg>
            )}
        </>
      ) : (
        <>
          <span className="bot-avatar-ring" style={{ borderColor: ringColor(mood, palette) }} />
          {mood === "working" || mood === "waking" ? (
            <span className="bot-avatar-ring-secondary" style={{ borderColor: palette.light }} />
          ) : null}
          <svg viewBox="0 0 64 64" className="bot-avatar-art size-full overflow-visible">
            <g className="bot-avatar-stage">
              {resolved.style === "orb" ? (
                <Orb id={id} palette={palette} seed={resolved.seed} mood={mood} />
              ) : resolved.style === "blob" ? (
                <Blob
                  id={id}
                  palette={palette}
                  seed={resolved.seed}
                  animate={animate}
                  mood={mood}
                />
              ) : resolved.style === "face" ? (
                <Face
                  id={id}
                  palette={palette}
                  seed={resolved.seed}
                  mood={mood}
                  reaction={reaction}
                />
              ) : resolved.style === "dots" ? (
                <Dots id={id} palette={palette} seed={resolved.seed} mood={mood} />
              ) : resolved.style === "terminal" ? (
                <Terminal
                  id={id}
                  palette={palette}
                  seed={resolved.seed}
                  mood={mood}
                  reaction={reaction}
                />
              ) : resolved.style === "radar" ? (
                <Radar id={id} palette={palette} seed={resolved.seed} mood={mood} />
              ) : (
                <Prism id={id} palette={palette} seed={resolved.seed} mood={mood} />
              )}
            </g>
            {showDetailOverlays ? <MoodAccents mood={mood} palette={palette} /> : null}
          </svg>
        </>
      )}
    </span>
  );
}

/** The ring's color for moods that show one; the ring is hidden for the rest. */
function ringColor(mood: BotMood, palette: AvatarPalette): string {
  switch (mood) {
    case "needs-you":
      return "var(--color-warning)";
    case "failing":
      return "var(--color-destructive)";
    case "celebrating":
    case "quiet":
      return "var(--color-success, #22c55e)";
    case "backup":
      return "#f59e0b";
    default:
      return palette.light;
  }
}

/** Expressive state overlays shared across all seven avatar styles. */
function MoodAccents({
  mood,
  palette,
}: {
  readonly mood: BotMood;
  readonly palette: AvatarPalette;
}) {
  if (mood === "paused") {
    return (
      <g className="bot-avatar-zzz-group" fill={palette.light}>
        <text
          x="45"
          y="18"
          fontSize="8.5"
          fontWeight="700"
          fontFamily="ui-monospace, SFMono-Regular, monospace"
          className="bot-avatar-zzz bot-avatar-zzz-1"
        >
          z
        </text>
        <text
          x="51"
          y="11"
          fontSize="10"
          fontWeight="700"
          fontFamily="ui-monospace, SFMono-Regular, monospace"
          className="bot-avatar-zzz bot-avatar-zzz-2"
        >
          z
        </text>
        <text
          x="56"
          y="5"
          fontSize="7"
          fontWeight="700"
          fontFamily="ui-monospace, SFMono-Regular, monospace"
          className="bot-avatar-zzz bot-avatar-zzz-3"
        >
          z
        </text>
      </g>
    );
  }
  if (mood === "working") {
    return (
      <g className="bot-avatar-orbit">
        <circle cx="32" cy="2" r="2.6" fill={palette.highlight} />
        <circle cx="62" cy="32" r="2" fill={palette.light} opacity="0.85" />
        <circle cx="11" cy="53" r="1.7" fill={palette.base} opacity="0.75" />
      </g>
    );
  }
  if (mood === "backup") {
    return (
      <g className="bot-avatar-cooldown">
        <circle
          cx="32"
          cy="32"
          r="30.5"
          fill="none"
          stroke="#f59e0b"
          strokeWidth="2.2"
          strokeDasharray="12 8 4 8"
          strokeLinecap="round"
        />
      </g>
    );
  }
  if (mood === "needs-you") {
    return (
      <g className="bot-avatar-question">
        <circle cx="53" cy="11" r="8" fill="var(--color-warning)" />
        <text
          x="53"
          y="14.5"
          textAnchor="middle"
          fontSize="10.5"
          fontWeight="800"
          fill="#111827"
          fontFamily="system-ui, -apple-system, sans-serif"
        >
          ?
        </text>
      </g>
    );
  }
  if (mood === "celebrating") {
    return (
      <g className="bot-avatar-sparkles">
        <path
          d="M10 12 l1.6 -3.6 l1.6 3.6 l3.6 1.6 l-3.6 1.6 l-1.6 3.6 l-1.6 -3.6 l-3.6 -1.6 Z"
          fill={palette.highlight}
          className="bot-avatar-sparkle bot-avatar-sparkle-1"
        />
        <path
          d="M54 11 l1.3 -3 l1.3 3 l3 1.3 l-3 1.3 l-1.3 3 l-1.3 -3 l-3 -1.3 Z"
          fill="#fbbf24"
          className="bot-avatar-sparkle bot-avatar-sparkle-2"
        />
        <circle
          cx="55"
          cy="50"
          r="2.4"
          fill="#4ade80"
          className="bot-avatar-sparkle bot-avatar-sparkle-3"
        />
        <circle
          cx="9"
          cy="49"
          r="2"
          fill={palette.light}
          className="bot-avatar-sparkle bot-avatar-sparkle-4"
        />
      </g>
    );
  }
  if (mood === "quiet") {
    return (
      <g className="bot-avatar-quiet-badge">
        <circle cx="53" cy="53" r="7.5" fill="#22c55e" />
        <path
          d="M49.5 53 l2.3 2.4 l4.7 -4.9"
          fill="none"
          stroke="#ffffff"
          strokeWidth="2.1"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </g>
    );
  }
  if (mood === "failing") {
    return (
      <g className="bot-avatar-alert-badge">
        <circle cx="53" cy="11" r="7.5" fill="var(--color-destructive)" />
        <path
          d="M53 7.5 v4.2 M53 14.3 v0.4"
          stroke="#ffffff"
          strokeWidth="2.1"
          strokeLinecap="round"
        />
      </g>
    );
  }
  return null;
}

function Orb({
  id,
  palette,
  seed,
  mood,
}: {
  readonly id: string;
  readonly palette: AvatarPalette;
  readonly seed: number;
  readonly mood: BotMood;
}) {
  // The swirl's tilt varies by seed, so two orbs of one color still differ.
  const tilt = (seed % 12) * 30;
  return (
    <g className="bot-avatar-breathe">
      <defs>
        <radialGradient id={`${id}-orb`} cx="35%" cy="30%" r="75%">
          <stop offset="0%" stopColor={palette.highlight} />
          <stop offset="45%" stopColor={palette.base} />
          <stop offset="100%" stopColor={palette.deep} />
        </radialGradient>
        <linearGradient id={`${id}-swirl`} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stopColor="#ffffff" stopOpacity="0.6" />
          <stop offset="100%" stopColor="#ffffff" stopOpacity="0" />
        </linearGradient>
        <clipPath id={`${id}-clip`}>
          <circle cx="32" cy="32" r="26" />
        </clipPath>
      </defs>
      <circle
        cx="32"
        cy="32"
        r="29"
        fill={palette.light}
        opacity="0.25"
        className="bot-avatar-glow"
      />
      <circle cx="32" cy="32" r="26" fill={`url(#${id}-orb)`} />
      <g clipPath={`url(#${id}-clip)`}>
        <g className="bot-avatar-spin" style={{ rotate: `${tilt}deg` }}>
          <ellipse cx="32" cy="22" rx="24" ry="9" fill={`url(#${id}-swirl)`} />
          <ellipse cx="34" cy="44" rx="20" ry="6" fill={palette.light} opacity="0.35" />
        </g>
        {mood === "working" || mood === "waking" ? (
          <circle
            cx="32"
            cy="32"
            r="11"
            fill={palette.highlight}
            opacity="0.35"
            className="bot-avatar-core-pulse"
          />
        ) : null}
      </g>
      <ellipse
        cx="24"
        cy="20"
        rx="7"
        ry="4.5"
        fill="#ffffff"
        opacity="0.55"
        className="bot-avatar-look-target"
      />
    </g>
  );
}

function Blob({
  id,
  palette,
  seed,
  animate,
  mood,
}: {
  readonly id: string;
  readonly palette: AvatarPalette;
  readonly seed: number;
  readonly animate: boolean;
  readonly mood: BotMood;
}) {
  const frames = blobFrames(seed);
  const first = frames[0] ?? "";
  // A loop through every frame and back to the first, so the morph never jumps.
  const values = [...frames, first].join(";");
  const duration =
    mood === "working" || mood === "waking"
      ? "2.1s"
      : mood === "celebrating"
        ? "1.8s"
        : mood === "paused"
          ? "11s"
          : "6.5s";
  return (
    <g className="bot-avatar-breathe">
      <defs>
        <linearGradient id={`${id}-blob`} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stopColor={palette.highlight} />
          <stop offset="50%" stopColor={palette.base} />
          <stop offset="100%" stopColor={palette.dark} />
        </linearGradient>
      </defs>
      <path
        d={first}
        fill={palette.light}
        opacity="0.3"
        transform="translate(32 32) scale(1.12) translate(-32 -32)"
      >
        {animate ? (
          <animate attributeName="d" dur={duration} repeatCount="indefinite" values={values} />
        ) : null}
      </path>
      <path d={first} fill={`url(#${id}-blob)`}>
        {animate ? (
          <animate
            attributeName="d"
            dur={duration}
            begin="-1.5s"
            repeatCount="indefinite"
            values={values}
          />
        ) : null}
      </path>
      <ellipse
        cx="25"
        cy="22"
        rx="6"
        ry="3.5"
        fill="#ffffff"
        opacity="0.45"
        className="bot-avatar-look-target"
      />
    </g>
  );
}

function Face({
  id,
  palette,
  seed,
  mood,
  reaction,
}: {
  readonly id: string;
  readonly palette: AvatarPalette;
  readonly seed: number;
  readonly mood: BotMood;
  readonly reaction: BotAvatarReaction;
}) {
  const features = faceFeatures(seed);
  const eyeColor = palette.deep;
  const sleeping = mood === "paused" || reaction === "sleepy";
  const happy = mood === "celebrating";
  const failed = mood === "failing";
  const antennaColor =
    mood === "needs-you"
      ? "var(--color-warning)"
      : mood === "celebrating" || mood === "quiet"
        ? "#4ade80"
        : mood === "failing"
          ? "var(--color-destructive)"
          : palette.light;

  return (
    <g className="bot-avatar-breathe">
      <defs>
        <linearGradient id={`${id}-face`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor={palette.light} />
          <stop offset="100%" stopColor={palette.base} />
        </linearGradient>
      </defs>
      {features.antenna ? (
        <g className="bot-avatar-antenna">
          <line
            x1="32"
            y1="12"
            x2="32"
            y2="5"
            stroke={palette.dark}
            strokeWidth="2.5"
            strokeLinecap="round"
          />
          <circle cx="32" cy="4.5" r="3" fill={antennaColor} />
        </g>
      ) : null}
      <rect x="8" y="11" width="48" height="44" rx="18" fill={`url(#${id}-face)`} />
      <rect x="13" y="17" width="38" height="31" rx="13" fill="#ffffff" opacity="0.94" />
      <g className="bot-avatar-look-target">
        <g className={sleeping || happy || failed ? undefined : "bot-avatar-eyes"}>
          {sleeping ? (
            <>
              <path
                d="M21 32 q4 3 8 0"
                stroke={eyeColor}
                strokeWidth="2.5"
                fill="none"
                strokeLinecap="round"
              />
              <path
                d="M35 32 q4 3 8 0"
                stroke={eyeColor}
                strokeWidth="2.5"
                fill="none"
                strokeLinecap="round"
              />
            </>
          ) : happy ? (
            <>
              <path
                d="M21 32 q4 -4.5 8 0"
                stroke={eyeColor}
                strokeWidth="2.6"
                fill="none"
                strokeLinecap="round"
              />
              <path
                d="M35 32 q4 -4.5 8 0"
                stroke={eyeColor}
                strokeWidth="2.6"
                fill="none"
                strokeLinecap="round"
              />
            </>
          ) : failed ? (
            <>
              <path
                d="M22 28 l6 6 M28 28 l-6 6"
                stroke={eyeColor}
                strokeWidth="2.3"
                strokeLinecap="round"
              />
              <path
                d="M36 28 l6 6 M42 28 l-6 6"
                stroke={eyeColor}
                strokeWidth="2.3"
                strokeLinecap="round"
              />
            </>
          ) : features.eyes === "round" ? (
            <>
              <circle cx="25" cy="31" r="3.6" fill={eyeColor} className="bot-avatar-eye" />
              <circle cx="39" cy="31" r="3.6" fill={eyeColor} className="bot-avatar-eye" />
            </>
          ) : (
            <>
              <rect
                x="22.5"
                y="26"
                width="5"
                height="10"
                rx="2.5"
                fill={eyeColor}
                className="bot-avatar-eye"
              />
              <rect
                x="36.5"
                y="26"
                width="5"
                height="10"
                rx="2.5"
                fill={eyeColor}
                className="bot-avatar-eye"
              />
            </>
          )}
        </g>
        {features.cheeks && !sleeping && !failed ? (
          <>
            <circle cx="19" cy="38" r="2.6" fill={palette.light} opacity="0.75" />
            <circle cx="45" cy="38" r="2.6" fill={palette.light} opacity="0.75" />
          </>
        ) : null}
        <path
          d={
            failed
              ? "M27 42.5 q5 -3 10 0"
              : reaction === "worried"
                ? "M27 42 h10"
                : mood === "needs-you"
                  ? "M29 41.5 a3 3 0 0 0 6 0 a3 3 0 0 0 -6 0"
                  : happy
                    ? "M25.5 39 q6.5 6 13 0"
                    : sleeping
                      ? "M29 41 h6"
                      : "M27 40 q5 4 10 0"
          }
          stroke={eyeColor}
          strokeWidth="2.4"
          fill="none"
          strokeLinecap="round"
        />
      </g>
    </g>
  );
}

function Dots({
  id,
  palette,
  seed,
  mood,
}: {
  readonly id: string;
  readonly palette: AvatarPalette;
  readonly seed: number;
  readonly mood: BotMood;
}) {
  const dots = dotLayout(seed);
  return (
    <g className={mood === "working" ? "bot-avatar-dots-orbit" : undefined}>
      <defs>
        <radialGradient id={`${id}-dot`} cx="35%" cy="30%" r="80%">
          <stop offset="0%" stopColor={palette.highlight} />
          <stop offset="60%" stopColor={palette.base} />
          <stop offset="100%" stopColor={palette.dark} />
        </radialGradient>
      </defs>
      <circle
        cx="32"
        cy="32"
        r="29"
        fill={palette.light}
        opacity="0.18"
        className="bot-avatar-glow"
      />
      {dots.map((dot, index) => (
        <circle
          key={index}
          cx={dot.x}
          cy={dot.y}
          r={dot.r}
          fill={`url(#${id}-dot)`}
          className="bot-avatar-dot"
          style={{ animationDelay: `${index * 0.16}s` }}
        />
      ))}
    </g>
  );
}

/** Retro developer CRT monitor with phosphor scanlines, status LED and ASCII mood expressions. */
function Terminal({
  id,
  palette,
  seed,
  mood,
  reaction,
}: {
  readonly id: string;
  readonly palette: AvatarPalette;
  readonly seed: number;
  readonly mood: BotMood;
  readonly reaction: BotAvatarReaction;
}) {
  const features = terminalFeatures(seed);
  const face = terminalFaceForMood(mood, reaction);
  const phosphor =
    mood === "failing"
      ? "#f87171"
      : mood === "needs-you"
        ? "#fbbf24"
        : mood === "celebrating" || mood === "quiet"
          ? "#4ade80"
          : palette.highlight;

  return (
    <g className="bot-avatar-breathe">
      <defs>
        <linearGradient id={`${id}-crt-case`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor={palette.light} />
          <stop offset="100%" stopColor={palette.dark} />
        </linearGradient>
        <linearGradient id={`${id}-crt-glass`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#121622" />
          <stop offset="100%" stopColor="#090c14" />
        </linearGradient>
        <clipPath id={`${id}-crt-clip`}>
          <rect x="12" y="15" width="40" height="30" rx="6" />
        </clipPath>
      </defs>
      {features.hasStand ? (
        <path d="M24 53 h16 l3 5 H21 Z" fill={palette.dark} opacity="0.9" />
      ) : null}
      <rect
        x="7"
        y="10"
        width="50"
        height="42"
        rx={features.cornerRadius}
        fill={`url(#${id}-crt-case)`}
      />
      <rect x="12" y="15" width="40" height="30" rx="6" fill={`url(#${id}-crt-glass)`} />
      <g clipPath={`url(#${id}-crt-clip)`}>
        <rect
          x="12"
          y="15"
          width="40"
          height="5"
          fill={phosphor}
          opacity="0.16"
          className="bot-avatar-scanline"
        />
        <g className="bot-avatar-look-target">
          <text
            x="32"
            y="33.5"
            textAnchor="middle"
            fill={phosphor}
            fontSize="13.5"
            fontWeight="700"
            fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
            className="bot-avatar-crt-glyph"
          >
            {face.glyph}
          </text>
        </g>
        {face.showCursor ? (
          <rect
            x="43"
            y="37"
            width="5"
            height="2.2"
            rx="0.8"
            fill={phosphor}
            className="bot-avatar-cursor"
          />
        ) : null}
        <text
          x="15.5"
          y="41"
          fill={phosphor}
          opacity="0.45"
          fontSize="6.5"
          fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
        >
          {features.promptSymbol}
        </text>
      </g>
      <circle
        cx="48"
        cy="48.5"
        r="1.8"
        fill={mood === "paused" ? "#64748b" : phosphor}
        className={mood === "working" ? "bot-avatar-cursor" : undefined}
      />
    </g>
  );
}

/** Tactical radar sentinel with sweeping sonar cone and lock-on blips. */
function Radar({
  id,
  palette,
  seed,
  mood,
}: {
  readonly id: string;
  readonly palette: AvatarPalette;
  readonly seed: number;
  readonly mood: BotMood;
}) {
  const features = radarFeatures(seed);
  const beamColor =
    mood === "failing"
      ? "#f87171"
      : mood === "needs-you"
        ? "#fbbf24"
        : mood === "celebrating" || mood === "quiet"
          ? "#4ade80"
          : palette.light;

  return (
    <g className="bot-avatar-breathe">
      <defs>
        <radialGradient id={`${id}-radar-bg`} cx="50%" cy="50%" r="55%">
          <stop offset="0%" stopColor={palette.deep} />
          <stop offset="100%" stopColor="#0b101b" />
        </radialGradient>
        <linearGradient id={`${id}-sweep`} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stopColor={beamColor} stopOpacity="0.65" />
          <stop offset="100%" stopColor={beamColor} stopOpacity="0" />
        </linearGradient>
        <clipPath id={`${id}-radar-clip`}>
          <circle cx="32" cy="32" r="24" />
        </clipPath>
      </defs>
      <circle
        cx="32"
        cy="32"
        r="27"
        fill={palette.base}
        opacity="0.28"
        className="bot-avatar-glow"
      />
      <circle cx="32" cy="32" r="26" fill={palette.dark} />
      <circle cx="32" cy="32" r="24" fill={`url(#${id}-radar-bg)`} />
      <g clipPath={`url(#${id}-radar-clip)`}>
        <circle
          cx="32"
          cy="32"
          r="17"
          fill="none"
          stroke={beamColor}
          strokeWidth="0.9"
          opacity="0.28"
        />
        <circle
          cx="32"
          cy="32"
          r="9.5"
          fill="none"
          stroke={beamColor}
          strokeWidth="0.9"
          opacity="0.28"
        />
        {features.rings === 3 ? (
          <circle
            cx="32"
            cy="32"
            r="22"
            fill="none"
            stroke={beamColor}
            strokeWidth="0.8"
            opacity="0.2"
          />
        ) : null}
        <line x1="32" y1="8" x2="32" y2="56" stroke={beamColor} strokeWidth="0.8" opacity="0.2" />
        <line x1="8" y1="32" x2="56" y2="32" stroke={beamColor} strokeWidth="0.8" opacity="0.2" />
        <g className="bot-avatar-radar-sweep" style={{ rotate: `${features.startAngle}deg` }}>
          <path d="M32 32 L32 8 A24 24 0 0 1 53 20 Z" fill={`url(#${id}-sweep)`} />
          <line
            x1="32"
            y1="32"
            x2="32"
            y2="8"
            stroke={beamColor}
            strokeWidth="1.8"
            strokeLinecap="round"
          />
        </g>
        {features.blips.map((blip, index) => (
          <circle
            key={index}
            cx={blip.x}
            cy={blip.y}
            r={blip.r}
            fill={beamColor}
            className="bot-avatar-radar-blip"
            style={{ animationDelay: `${blip.delaySec}s` }}
          />
        ))}
        <circle cx="32" cy="32" r="2.8" fill={beamColor} className="bot-avatar-look-target" />
      </g>
    </g>
  );
}

/** Sleek faceted geometric prism crystal with a rotating wireframe orbit. */
function Prism({
  id,
  palette,
  seed,
  mood,
}: {
  readonly id: string;
  readonly palette: AvatarPalette;
  readonly seed: number;
  readonly mood: BotMood;
}) {
  const features = prismFeatures(seed);
  return (
    <g className="bot-avatar-breathe">
      <defs>
        <linearGradient id={`${id}-prism-top`} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stopColor={palette.highlight} />
          <stop offset="100%" stopColor={palette.light} />
        </linearGradient>
        <linearGradient id={`${id}-prism-left`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor={palette.base} />
          <stop offset="100%" stopColor={palette.dark} />
        </linearGradient>
        <linearGradient id={`${id}-prism-right`} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stopColor={palette.dark} />
          <stop offset="100%" stopColor={palette.deep} />
        </linearGradient>
      </defs>
      <circle
        cx="32"
        cy="32"
        r="28"
        fill={palette.light}
        opacity="0.2"
        className="bot-avatar-glow"
      />
      <g className="bot-avatar-prism-ring" style={{ rotate: `${features.ringTilt}deg` }}>
        <ellipse
          cx="32"
          cy="32"
          rx="27"
          ry={features.ringSkew}
          fill="none"
          stroke={palette.light}
          strokeWidth="1.5"
          strokeDasharray={mood === "working" ? "8 5" : undefined}
          opacity="0.65"
        />
      </g>
      <g className="bot-avatar-look-target">
        {features.sides === 6 ? (
          <>
            <polygon points="32,8 51,19 32,30 13,19" fill={`url(#${id}-prism-top)`} />
            <polygon points="13,19 32,30 32,56 13,45" fill={`url(#${id}-prism-left)`} />
            <polygon points="51,19 51,45 32,56 32,30" fill={`url(#${id}-prism-right)`} />
            <polygon
              points="32,20 40,32 32,44 24,32"
              fill="#ffffff"
              opacity="0.28"
              className="bot-avatar-core-pulse"
            />
          </>
        ) : (
          <>
            <polygon points="32,7 51,26 32,32 13,26" fill={`url(#${id}-prism-top)`} />
            <polygon points="13,26 32,32 32,57 17,41" fill={`url(#${id}-prism-left)`} />
            <polygon points="51,26 47,41 32,57 32,32" fill={`url(#${id}-prism-right)`} />
            <polygon
              points="32,18 41,32 32,46 23,32"
              fill="#ffffff"
              opacity="0.28"
              className="bot-avatar-core-pulse"
            />
          </>
        )}
      </g>
    </g>
  );
}
