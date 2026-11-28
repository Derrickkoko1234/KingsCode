import type { SVGProps } from "react";

/**
 * KingsCode geometric crown mark (export name preserved to avoid breaking upstream imports).
 */
export function T3Wordmark(props: SVGProps<SVGSVGElement>) {
  return (
    <svg
      {...props}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.85}
      strokeLinecap="round"
      strokeLinejoin="round"
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M3.5 17.5h17" />
      <path d="M4.5 14.5 3.5 7.5l5 3.75L12 5.5l3.5 5.75 5-3.75-1 7z" />
    </svg>
  );
}
