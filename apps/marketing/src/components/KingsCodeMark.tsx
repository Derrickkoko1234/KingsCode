import { useId, type SVGProps } from "react";

import {
  KINGSCODE_BRAND_GRADIENT,
  KINGSCODE_CROWN_PATHS,
  KINGSCODE_CROWN_VIEW_BOX,
} from "./kingscodeCrown";

/**
 * The KingsCode crown mark from the official brand assets.
 * `currentColor` by default; `tone="brand"` paints it in the royal gradient.
 */
export function KingsCodeCrown({
  tone = "mono",
  ...props
}: SVGProps<SVGSVGElement> & { readonly tone?: "mono" | "brand" }) {
  const gradientId = `${useId().replaceAll(":", "")}-crown`;
  const { width, height } = KINGSCODE_CROWN_VIEW_BOX;
  return (
    <svg
      {...props}
      viewBox={`0 0 ${width} ${height}`}
      fill={tone === "brand" ? `url(#${gradientId})` : "currentColor"}
      xmlns="http://www.w3.org/2000/svg"
    >
      {tone === "brand" ? (
        <defs>
          <linearGradient
            id={gradientId}
            x1="0"
            y1={height}
            x2="0"
            y2="0"
            gradientUnits="userSpaceOnUse"
          >
            <stop stopColor={KINGSCODE_BRAND_GRADIENT.from} />
            <stop offset="1" stopColor={KINGSCODE_BRAND_GRADIENT.to} />
          </linearGradient>
        </defs>
      ) : null}
      {KINGSCODE_CROWN_PATHS.map((d) => (
        <path key={d} d={d} />
      ))}
    </svg>
  );
}
