import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentIdentificationMode } from "@t3tools/contracts";
import { useId } from "react";

import { APP_STAGE_LABEL } from "../branding";
import { resolveServerBackedAppStageLabel } from "../branding.logic";
import { primaryServerConfigAtom } from "../state/server";
import { KINGSCODE_CROWN_PATHS, KINGSCODE_CROWN_VIEW_BOX } from "./kingsCodeCrown";

export type SidebarStageBackdropVariant = "beta" | "dev";
export type EnvironmentIdentificationPillLabel = "Dev" | "Beta";

const STAGE_BACKDROP_VIEW_BOX = "0 0 8192 96";

export function resolveSidebarStageBackdropVariant(
  stageLabel: string,
  mode: EnvironmentIdentificationMode = "artwork",
): SidebarStageBackdropVariant | null {
  if (mode === "beta-artwork") return "beta";
  if (mode === "dev-artwork") return "dev";
  if (mode !== "artwork") return null;
  const normalized = stageLabel.trim().toLowerCase();
  if (normalized === "beta") return "beta";
  if (normalized === "dev") return "dev";
  return null;
}

export function resolveEnvironmentIdentificationPillLabel(
  stageLabel: string,
): EnvironmentIdentificationPillLabel | null {
  const normalized = stageLabel.trim().toLowerCase();
  // oxlint-disable-next-line t3code/no-untranslated-copy -- release channel names
  if (normalized === "dev") return "Dev";
  // oxlint-disable-next-line t3code/no-untranslated-copy -- release channel names
  if (normalized === "beta") return "Beta";
  return null;
}

export function useEnvironmentStageLabel(): string {
  const primaryServerVersion =
    useAtomValue(primaryServerConfigAtom)?.environment.serverVersion ?? null;

  return resolveServerBackedAppStageLabel({
    primaryServerVersion,
    fallbackStageLabel: APP_STAGE_LABEL,
  });
}

export function useSidebarStageBackdropVariant(
  mode: EnvironmentIdentificationMode,
): SidebarStageBackdropVariant | null {
  return resolveSidebarStageBackdropVariant(useEnvironmentStageLabel(), mode);
}

export function SidebarStageBackdrop({ variant }: { variant: SidebarStageBackdropVariant }) {
  return (
    <div
      aria-hidden
      className="sidebar-stage-backdrop pointer-events-none absolute inset-x-0 top-0 z-0 h-20 select-none overflow-hidden"
    >
      <StageBackdropArt variant={variant} />
    </div>
  );
}

function StageBackdropArt({ variant }: { variant: SidebarStageBackdropVariant }) {
  return variant === "beta" ? <BetaRoyalArt /> : <DevBlueprintArt />;
}

export function StageBackdropButtonArt({ variant }: { variant: SidebarStageBackdropVariant }) {
  return variant === "beta" ? <BetaRoyalArt compact /> : <DevBlueprintArt compact />;
}

/** Faint crown watermarks, tilted and sized unevenly so the tiling doesn't read as wallpaper. */
const BETA_CROWNS: ReadonlyArray<{
  x: number;
  y: number;
  width: number;
  rotate: number;
  opacity: number;
}> = [
  { x: 244, y: 8, width: 46, rotate: -10, opacity: 0.13 },
  { x: 330, y: 50, width: 26, rotate: 8, opacity: 0.11 },
  { x: 452, y: 16, width: 34, rotate: -4, opacity: 0.13 },
  { x: 560, y: 54, width: 22, rotate: 12, opacity: 0.09 },
];

/** Four-point glints, the banner's take on jewels catching light. */
const BETA_GLINTS: ReadonlyArray<{ x: number; y: number; size: number; opacity: number }> = [
  { x: 186, y: 14, size: 3.2, opacity: 0.85 },
  { x: 288, y: 30, size: 2.2, opacity: 0.6 },
  { x: 396, y: 10, size: 2.6, opacity: 0.7 },
  { x: 512, y: 40, size: 2, opacity: 0.55 },
  { x: 610, y: 18, size: 3, opacity: 0.8 },
  { x: 96, y: 52, size: 1.8, opacity: 0.45 },
];

function glintPath({ x, y, size }: { x: number; y: number; size: number }) {
  const waist = size * 0.22;
  return `M${x} ${y - size}L${x + waist} ${y - waist}L${x + size} ${y}L${x + waist} ${y + waist}L${x} ${y + size}L${x - waist} ${y + waist}L${x - size} ${y}L${x - waist} ${y - waist}Z`;
}

const CROWN_ASPECT = KINGSCODE_CROWN_VIEW_BOX.height / KINGSCODE_CROWN_VIEW_BOX.width;

function BetaRoyalArt({ compact = false }: { compact?: boolean }) {
  const idPrefix = useId().replaceAll(":", "");
  const baseId = `${idPrefix}-stage-royal-base`;
  const glowId = `${idPrefix}-stage-royal-glow`;
  const glowSoftId = `${idPrefix}-stage-royal-glow-soft`;
  const beamId = `${idPrefix}-stage-royal-beam`;
  const glowsId = `${idPrefix}-stage-royal-glows`;
  const beamsId = `${idPrefix}-stage-royal-beams`;
  const crownsId = `${idPrefix}-stage-royal-crowns`;
  const glintsId = `${idPrefix}-stage-royal-glints`;
  const TILE = 672;

  return (
    <svg
      data-stage-art="beta"
      className="h-full w-full"
      fill="none"
      preserveAspectRatio="xMinYMin slice"
      viewBox={compact ? "96 0 8192 96" : STAGE_BACKDROP_VIEW_BOX}
      xmlns="http://www.w3.org/2000/svg"
    >
      <defs>
        <linearGradient
          id={baseId}
          x1="0"
          y1="0"
          x2="336"
          y2="96"
          gradientUnits="userSpaceOnUse"
          spreadMethod="reflect"
        >
          <stop style={{ stopColor: "var(--stage-night-bottom)" }} />
          <stop offset="0.55" style={{ stopColor: "var(--stage-night-mid)" }} />
          <stop offset="1" style={{ stopColor: "var(--stage-night-top)" }} />
        </linearGradient>
        <radialGradient
          id={glowId}
          cx="0"
          cy="0"
          r="1"
          gradientTransform="translate(250 0) rotate(150) scale(170 90)"
          gradientUnits="userSpaceOnUse"
        >
          <stop style={{ stopColor: "var(--stage-night-glow-highlight)" }} stopOpacity="0.55" />
          <stop
            offset="0.55"
            style={{ stopColor: "var(--stage-night-glow-secondary)" }}
            stopOpacity="0.2"
          />
          <stop offset="1" style={{ stopColor: "var(--stage-night-bottom)" }} stopOpacity="0" />
        </radialGradient>
        <radialGradient
          id={glowSoftId}
          cx="0"
          cy="0"
          r="1"
          gradientTransform="translate(540 70) rotate(170) scale(150 70)"
          gradientUnits="userSpaceOnUse"
        >
          <stop style={{ stopColor: "var(--stage-night-highlight)" }} stopOpacity="0.32" />
          <stop offset="1" style={{ stopColor: "var(--stage-night-bottom)" }} stopOpacity="0" />
        </radialGradient>
        <linearGradient id={beamId} x1="0" y1="0" x2="0" y2="96" gradientUnits="userSpaceOnUse">
          <stop style={{ stopColor: "var(--stage-night-highlight)" }} stopOpacity="0.26" />
          <stop offset="1" style={{ stopColor: "var(--stage-night-highlight)" }} stopOpacity="0" />
        </linearGradient>
        <pattern id={glowsId} width={TILE} height="96" patternUnits="userSpaceOnUse">
          <rect width={TILE} height="96" fill={`url(#${glowId})`} />
          <rect width={TILE} height="96" fill={`url(#${glowSoftId})`} />
        </pattern>
        <pattern id={beamsId} width={TILE} height="96" patternUnits="userSpaceOnUse">
          <path d="M176 0H210L160 96H116Z" fill={`url(#${beamId})`} />
          <path d="M222 0H232L184 96H170Z" fill={`url(#${beamId})`} fillOpacity="0.7" />
          <path d="M470 0H520L456 96H396Z" fill={`url(#${beamId})`} fillOpacity="0.8" />
        </pattern>
        <pattern id={crownsId} width={TILE} height="96" patternUnits="userSpaceOnUse">
          <g style={{ fill: "var(--stage-night-line)" }}>
            {BETA_CROWNS.map((crown) => {
              const scale = crown.width / KINGSCODE_CROWN_VIEW_BOX.width;
              const cx = crown.x + crown.width / 2;
              const cy = crown.y + (crown.width * CROWN_ASPECT) / 2;
              return (
                <g
                  key={`${crown.x}-${crown.y}`}
                  fillOpacity={crown.opacity}
                  transform={`rotate(${crown.rotate} ${cx} ${cy}) translate(${crown.x} ${crown.y}) scale(${scale})`}
                >
                  {KINGSCODE_CROWN_PATHS.map((d) => (
                    <path key={d} d={d} />
                  ))}
                </g>
              );
            })}
          </g>
        </pattern>
        <pattern id={glintsId} width={TILE} height="96" patternUnits="userSpaceOnUse">
          <g style={{ fill: "var(--stage-night-sparkle)" }}>
            {BETA_GLINTS.map((glint) => (
              <path
                key={`${glint.x}-${glint.y}`}
                d={glintPath(glint)}
                fillOpacity={glint.opacity}
              />
            ))}
          </g>
        </pattern>
      </defs>

      <rect width="100%" height="96" fill={`url(#${baseId})`} />
      <rect width="100%" height="96" fill={`url(#${glowsId})`} />
      <rect width="100%" height="96" fill={`url(#${beamsId})`} />
      {compact ? null : <rect width="100%" height="96" fill={`url(#${crownsId})`} />}
      <rect width="100%" height="96" fill={`url(#${glintsId})`} />
    </svg>
  );
}

function DevBlueprintArt({ compact = false }: { compact?: boolean }) {
  const idPrefix = useId().replaceAll(":", "");
  const paperId = `${idPrefix}-stage-bp-paper`;
  const glowId = `${idPrefix}-stage-bp-glow`;
  const celesteGlowId = `${idPrefix}-stage-bp-glow-celeste`;
  const violetGlowId = `${idPrefix}-stage-bp-glow-violet`;
  const minorGridId = `${idPrefix}-stage-bp-grid-minor`;
  const majorGridId = `${idPrefix}-stage-bp-grid-major`;
  const rulerId = `${idPrefix}-stage-bp-ruler`;
  const glowsId = `${idPrefix}-stage-bp-glows`;
  const annotationsId = `${idPrefix}-stage-bp-annotations`;

  return (
    <svg
      data-stage-art="blueprint"
      className="h-full w-full"
      fill="none"
      preserveAspectRatio="xMinYMin slice"
      viewBox={compact ? "64 0 8192 96" : STAGE_BACKDROP_VIEW_BOX}
      xmlns="http://www.w3.org/2000/svg"
    >
      <defs>
        <linearGradient
          id={paperId}
          x1="60"
          y1="0"
          x2="220"
          y2="96"
          gradientUnits="userSpaceOnUse"
          spreadMethod="reflect"
        >
          <stop style={{ stopColor: "var(--stage-art-bottom)" }} />
          <stop offset="0.5" style={{ stopColor: "var(--stage-art-mid)" }} />
          <stop offset="1" style={{ stopColor: "var(--stage-art-top)" }} />
        </linearGradient>
        <radialGradient
          id={glowId}
          cx="0"
          cy="0"
          r="1"
          gradientTransform="translate(216 14) rotate(137) scale(120 84)"
          gradientUnits="userSpaceOnUse"
        >
          <stop style={{ stopColor: "var(--stage-art-highlight)" }} stopOpacity="0.4" />
          <stop
            offset="0.52"
            style={{ stopColor: "var(--stage-art-secondary)" }}
            stopOpacity="0.16"
          />
          <stop offset="1" style={{ stopColor: "var(--stage-art-bottom)" }} stopOpacity="0" />
        </radialGradient>
        <radialGradient
          id={celesteGlowId}
          cx="0"
          cy="0"
          r="1"
          gradientTransform="translate(474 44) rotate(166) scale(156 92)"
          gradientUnits="userSpaceOnUse"
        >
          <stop style={{ stopColor: "var(--stage-art-celeste-highlight)" }} stopOpacity="0.34" />
          <stop
            offset="0.5"
            style={{ stopColor: "var(--stage-art-celeste-secondary)" }}
            stopOpacity="0.18"
          />
          <stop offset="1" style={{ stopColor: "var(--stage-art-bottom)" }} stopOpacity="0" />
        </radialGradient>
        <radialGradient
          id={violetGlowId}
          cx="0"
          cy="0"
          r="1"
          gradientTransform="translate(704 18) rotate(145) scale(132 88)"
          gradientUnits="userSpaceOnUse"
        >
          <stop style={{ stopColor: "var(--stage-art-violet-highlight)" }} stopOpacity="0.3" />
          <stop
            offset="0.52"
            style={{ stopColor: "var(--stage-art-tertiary)" }}
            stopOpacity="0.14"
          />
          <stop offset="1" style={{ stopColor: "var(--stage-art-bottom)" }} stopOpacity="0" />
        </radialGradient>
        <pattern id={minorGridId} width="8" height="8" patternUnits="userSpaceOnUse">
          <path
            d="M8 0H0V8"
            style={{ stroke: "var(--stage-art-grid-line)" }}
            strokeOpacity="0.14"
            strokeWidth="0.5"
          />
        </pattern>
        <pattern id={majorGridId} width="32" height="32" patternUnits="userSpaceOnUse">
          <path
            d="M32 0H0V32"
            style={{ stroke: "var(--stage-art-grid-line)" }}
            strokeOpacity="0.26"
            strokeWidth="0.6"
          />
        </pattern>
        <pattern id={rulerId} width="32" height="6" patternUnits="userSpaceOnUse">
          <path
            d="M4 0V2.5M12 0V2.5M20 0V4M28 0V2.5"
            style={{ stroke: "var(--stage-art-line)" }}
            strokeOpacity="0.5"
            strokeWidth="0.5"
          />
        </pattern>
        <pattern id={glowsId} width="768" height="96" patternUnits="userSpaceOnUse">
          <rect width="768" height="96" fill={`url(#${glowId})`} />
          <rect width="768" height="96" fill={`url(#${celesteGlowId})`} />
          <rect width="768" height="96" fill={`url(#${violetGlowId})`} />
        </pattern>
        <pattern id={annotationsId} width="768" height="96" patternUnits="userSpaceOnUse">
          <g
            style={{ stroke: "var(--stage-art-line)" }}
            strokeLinecap="round"
            strokeOpacity="0.6"
            strokeWidth="0.7"
          >
            <path d="M180 64H264" strokeDasharray="5 4" />
            <path d="M180 61V67M264 61V67" />
            <path d="M276 10V44" strokeDasharray="4 4" strokeOpacity="0.5" />
            <path d="M273 10H279M273 44H279" strokeOpacity="0.5" />
            <path d="M348 30H428" strokeDasharray="3.5 5" strokeOpacity="0.5" />
            <path d="M348 27V33M428 27V33" strokeOpacity="0.5" />
            <path d="M512 48V80" strokeDasharray="5 3" strokeOpacity="0.45" />
            <path d="M509 48H515M509 80H515" strokeOpacity="0.45" />
            <path d="M590 70H724" strokeDasharray="7 4" strokeOpacity="0.55" />
            <path d="M590 67V73M724 67V73" strokeOpacity="0.55" />
          </g>

          <g
            style={{ stroke: "var(--stage-art-line)" }}
            strokeLinecap="round"
            strokeOpacity="0.55"
            strokeWidth="0.6"
          >
            <g>
              <path d="M34 60L38 64M38 60L34 64" />
            </g>
            <g>
              <path d="M228 26H234M231 23V29" />
            </g>
            <g>
              <path d="M143 51H149M146 48V54" />
            </g>
            <g>
              <path d="M316 16L322 22M322 16L316 22" />
            </g>
            <g>
              <path d="M468 70H476M472 66V74" />
            </g>
            <g>
              <path d="M558 28L564 34M564 28L558 34" />
            </g>
            <g>
              <path d="M742 44H750M746 40V48" />
            </g>
          </g>

          <g style={{ stroke: "var(--stage-art-line)" }} strokeOpacity="0.35" strokeWidth="0.6">
            <circle cx="196" cy="38" r="13" strokeDasharray="3.5 4" />
            <path d="M196 33V43M191 38H201" strokeOpacity="0.6" strokeWidth="0.4" />
            <circle cx="414" cy="64" r="10" strokeDasharray="2.5 3.5" />
            <path d="M414 60V68M410 64H418" strokeOpacity="0.6" strokeWidth="0.4" />
            <circle cx="648" cy="32" r="15" strokeDasharray="4 5" />
            <path d="M648 26V38M642 32H654" strokeOpacity="0.6" strokeWidth="0.4" />
          </g>
        </pattern>
      </defs>

      <rect width="100%" height="96" fill={`url(#${paperId})`} />
      <rect width="100%" height="96" fill={`url(#${glowsId})`} />
      <rect width="100%" height="96" fill={`url(#${minorGridId})`} />
      <rect width="100%" height="96" fill={`url(#${majorGridId})`} />
      <rect width="100%" height="6" fill={`url(#${rulerId})`} />
      <rect width="100%" height="96" fill={`url(#${annotationsId})`} />
    </svg>
  );
}
