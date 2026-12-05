/**
 * A bot's drawn avatar: an orb, a blob, a face or a cluster of dots in the bot's color, moving
 * gently to show what the bot is doing. It breathes while idle, speeds up while working, pulses
 * an amber ring when it needs you, and goes gray and still when paused. Motion stops when the
 * system asks for reduced motion.
 */
import type { BotAvatar as BotAvatarValue } from "@kingscode/protocol";
import { useId } from "react";

import { useMediaQuery } from "../../hooks/useMediaQuery";
import { cn } from "../../lib/utils";
import {
  avatarPalette,
  type AvatarPalette,
  blobFrames,
  type BotMood,
  dotLayout,
  faceFeatures,
  resolveBotAvatar,
} from "./botAvatar.logic";

const SIZES = {
  xs: "size-5",
  sm: "size-8",
  md: "size-10",
  lg: "size-14",
  xl: "size-20",
} as const;

export type BotAvatarSize = keyof typeof SIZES;

export function BotAvatar({
  avatar,
  avatarKey,
  size = "sm",
  mood = "idle",
  still = false,
  className,
}: {
  readonly avatar: BotAvatarValue | null;
  /** Seeds the avatar of a bot that has none yet, usually the bot's id. */
  readonly avatarKey?: string;
  readonly size?: BotAvatarSize;
  readonly mood?: BotMood;
  /** Draws without motion, for long lists where many avatars would be busy. */
  readonly still?: boolean;
  readonly className?: string;
}) {
  const id = useId().replace(/:/g, "");
  const reducedMotion = useMediaQuery("(prefers-reduced-motion: reduce)");
  const resolved = resolveBotAvatar(avatar, avatarKey ?? "bot");
  const palette = avatarPalette(resolved.color);
  const animate = !still && !reducedMotion && mood !== "paused";
  return (
    <span
      aria-hidden="true"
      data-mood={mood}
      data-animate={animate ? "true" : "false"}
      className={cn("bot-avatar relative inline-flex shrink-0", SIZES[size], className)}
    >
      <span className="bot-avatar-ring" style={{ borderColor: ringColor(mood, palette) }} />
      <svg viewBox="0 0 64 64" className="bot-avatar-art size-full overflow-visible">
        {resolved.style === "orb" ? (
          <Orb id={id} palette={palette} seed={resolved.seed} />
        ) : resolved.style === "blob" ? (
          <Blob id={id} palette={palette} seed={resolved.seed} animate={animate} mood={mood} />
        ) : resolved.style === "face" ? (
          <Face id={id} palette={palette} seed={resolved.seed} mood={mood} />
        ) : (
          <Dots id={id} palette={palette} seed={resolved.seed} />
        )}
      </svg>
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
    default:
      return palette.light;
  }
}

function Orb({
  id,
  palette,
  seed,
}: {
  readonly id: string;
  readonly palette: AvatarPalette;
  readonly seed: number;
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
          <stop offset="0%" stopColor="#ffffff" stopOpacity="0.55" />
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
      </g>
      <ellipse cx="24" cy="20" rx="7" ry="4.5" fill="#ffffff" opacity="0.55" />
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
  const duration = mood === "working" ? "2.4s" : "7s";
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
      <ellipse cx="25" cy="22" rx="6" ry="3.5" fill="#ffffff" opacity="0.45" />
    </g>
  );
}

function Face({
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
  const features = faceFeatures(seed);
  const eyeColor = palette.deep;
  const closed = mood === "paused";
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
          <circle
            cx="32"
            cy="4.5"
            r="3"
            fill={mood === "needs-you" ? "var(--color-warning)" : palette.light}
          />
        </g>
      ) : null}
      <rect x="8" y="11" width="48" height="44" rx="18" fill={`url(#${id}-face)`} />
      <rect x="13" y="17" width="38" height="31" rx="13" fill="#ffffff" opacity="0.92" />
      <g className={closed ? undefined : "bot-avatar-eyes"}>
        {closed ? (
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
      {features.cheeks && !closed ? (
        <>
          <circle cx="19" cy="38" r="2.6" fill={palette.light} opacity="0.7" />
          <circle cx="45" cy="38" r="2.6" fill={palette.light} opacity="0.7" />
        </>
      ) : null}
      <path
        d={
          mood === "failing"
            ? "M27 42 h10"
            : mood === "needs-you"
              ? "M29 41.5 a3 3 0 0 0 6 0 a3 3 0 0 0 -6 0"
              : "M27 40 q5 4 10 0"
        }
        stroke={eyeColor}
        strokeWidth="2.4"
        fill="none"
        strokeLinecap="round"
      />
    </g>
  );
}

function Dots({
  id,
  palette,
  seed,
}: {
  readonly id: string;
  readonly palette: AvatarPalette;
  readonly seed: number;
}) {
  const dots = dotLayout(seed);
  return (
    <g>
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
          style={{ animationDelay: `${index * 0.18}s` }}
        />
      ))}
    </g>
  );
}
