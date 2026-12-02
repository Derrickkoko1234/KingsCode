"use client";

/**
 * Bespoke atmospheric stage backdrops engineered for rock-solid 120fps scrolling
 * (no animated SVG feGaussianBlur filters or mix-blend repaint traps).
 */


interface BackdropProps {
  readonly variant: "alpine-dusk" | "mineral-warm" | "slate-mist";
  /** Adds a subtle upper atmospheric veil for crisp white hero text contrast. */
  readonly heroScrim?: boolean;
  /** Sprinkles static dusk stars across the upper sky. */
  readonly stars?: boolean;
}

// Deterministic star field (no Math.random) so server and client markup match.
// Static on purpose: animated full-size star layers inside the hero caused flicker.
function starAt(index: number) {
  const a = Math.sin(index * 91.7 + 13.3) * 10000;
  const b = Math.sin(index * 47.1 + 7.9) * 10000;
  return { x: a - Math.floor(a), y: (b - Math.floor(b)) * 0.38 + 0.02 };
}

const STAR_GROUPS = [0, 1, 2].map((group) =>
  Array.from({ length: 10 }, (_, i) => starAt(group * 10 + i)),
);

function DuskStars() {
  return (
    <div className="absolute inset-0">
      {STAR_GROUPS.map((stars, group) => (
        <div key={group} className="absolute inset-0" style={{ opacity: 0.45 + group * 0.2 }}>
          {stars.map((star, i) => {
            const size = i % 4 === 0 ? 2.5 : 1.5;
            return (
              <span
                key={i}
                className="absolute rounded-full bg-white shadow-[0_0_6px_rgba(255,255,255,0.7)]"
                style={{
                  left: `${(star.x * 100).toFixed(2)}%`,
                  top: `${(star.y * 100).toFixed(2)}%`,
                  width: size,
                  height: size,
                }}
              />
            );
          })}
        </div>
      ))}
    </div>
  );
}

function AlpineStaticRidges() {
  return (
    <svg
      viewBox="0 0 1440 760"
      preserveAspectRatio="none"
      className="absolute inset-x-0 bottom-0 h-[62%] w-full"
    >
      <defs>
        <linearGradient id="ridge-far-s" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#657690" stopOpacity="0.22" />
          <stop offset="100%" stopColor="#2b374b" stopOpacity="0.88" />
        </linearGradient>
        <linearGradient id="ridge-mid-s" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#3c4c64" stopOpacity="0.45" />
          <stop offset="100%" stopColor="#1b2331" stopOpacity="0.96" />
        </linearGradient>
        <linearGradient id="ridge-near-s" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#202938" stopOpacity="0.88" />
          <stop offset="100%" stopColor="#0f141d" stopOpacity="1" />
        </linearGradient>
      </defs>
      <path
        d="M0 320 C220 250, 410 340, 660 270 C920 195, 1140 245, 1440 190 L1440 760 L0 760 Z"
        fill="url(#ridge-far-s)"
      />
      <path
        d="M0 440 C260 365, 490 420, 760 360 C1030 300, 1230 355, 1440 315 L1440 760 L0 760 Z"
        fill="url(#ridge-mid-s)"
      />
      <path
        d="M0 560 C310 510, 620 585, 960 515 C1180 470, 1340 500, 1440 480 L1440 760 L0 760 Z"
        fill="url(#ridge-near-s)"
      />
    </svg>
  );
}

export function StageBackdrop({
  variant,
  heroScrim = false,
  stars = false,
}: BackdropProps) {
  if (variant === "alpine-dusk") {
    return (
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 overflow-hidden [contain:paint]"
      >
        {/* Painterly multi-layer sky achieved with pure radial/linear gradients (zero CSS blur filters) */}
        <div
          className="absolute inset-0"
          style={{
            background: [
              "radial-gradient(68% 60% at 14% 8%, rgba(244, 236, 222, 0.68) 0%, rgba(190, 203, 220, 0.28) 46%, transparent 78%)",
              "radial-gradient(58% 58% at 92% 34%, rgba(112, 134, 184, 0.45) 0%, rgba(56, 72, 110, 0.24) 52%, transparent 80%)",
              "linear-gradient(155deg, #d7d2c6 0%, #96a4b7 24%, #4f617c 54%, #253144 82%, #131924 100%)",
            ].join(", "),
          }}
        />
        {heroScrim && (
          <div
            className="absolute inset-0"
            style={{
              background:
                "linear-gradient(180deg, rgba(16, 22, 34, 0.34) 0%, rgba(18, 25, 38, 0.24) 42%, rgba(14, 19, 29, 0.14) 100%)",
            }}
          />
        )}

        {stars && <DuskStars />}

        <AlpineStaticRidges />

        <div className="absolute inset-0 rounded-[inherit] ring-1 ring-inset ring-white/25 dark:ring-white/12" />
      </div>
    );
  }

  if (variant === "mineral-warm") {
    return (
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 overflow-hidden [contain:paint]"
      >
        <div
          className="absolute inset-0 dark:hidden"
          style={{
            background: [
              "radial-gradient(52% 52% at 88% 12%, rgba(255, 250, 240, 0.62) 0%, transparent 72%)",
              "linear-gradient(145deg, #e8e3d8 0%, #d4cec2 44%, #b9c1cc 100%)",
            ].join(", "),
          }}
        />
        <div
          className="absolute inset-0 hidden dark:block"
          style={{
            background: [
              "radial-gradient(52% 52% at 88% 12%, rgba(165, 175, 205, 0.16) 0%, transparent 72%)",
              "linear-gradient(145deg, #272933 0%, #191b22 48%, #111319 100%)",
            ].join(", "),
          }}
        />
        <div className="absolute inset-0 rounded-[inherit] ring-1 ring-inset ring-black/8 dark:ring-white/10" />
      </div>
    );
  }

  return (
    <div
      aria-hidden="true"
      className="pointer-events-none absolute inset-0 overflow-hidden [contain:paint]"
    >
      <div
        className="absolute inset-0 dark:hidden"
        style={{
          background: [
            "radial-gradient(50% 50% at 15% 88%, rgba(130, 152, 200, 0.32) 0%, transparent 72%)",
            "linear-gradient(150deg, #dde3ec 0%, #c6d0df 48%, #9aa8be 100%)",
          ].join(", "),
        }}
      />
      <div
        className="absolute inset-0 hidden dark:block"
        style={{
          background: [
            "radial-gradient(50% 50% at 15% 88%, rgba(110, 134, 196, 0.22) 0%, transparent 72%)",
            "linear-gradient(150deg, #1f2533 0%, #151923 52%, #0f121a 100%)",
          ].join(", "),
        }}
      />
      <div className="absolute inset-0 rounded-[inherit] ring-1 ring-inset ring-black/8 dark:ring-white/10" />
    </div>
  );
}
