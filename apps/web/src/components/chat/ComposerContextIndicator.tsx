import type { ContextWindowSnapshot } from "@t3tools/client-runtime/state/context-window";
import { useGT } from "gt-react";

import { formatContextWindowTokens } from "../../lib/contextWindow";
import { cn } from "../../lib/utils";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import type { ComposerControlSize } from "./ComposerControl";
import { ContextWindowTooltipContent, describeContextWindowUsage } from "./ThreadDetailsUsage";

const RADIUS = 6;
const CIRCUMFERENCE = 2 * Math.PI * RADIUS;

/**
 * A ring beside the model picker that fills as the thread's context window is used. It turns
 * warning at 80% and error at 90%, matching the details panel; hovering shows the token counts.
 */
export function ComposerContextIndicator({
  usage,
  size,
}: {
  readonly usage: ContextWindowSnapshot;
  readonly size: ComposerControlSize;
}) {
  const gt = useGT();
  const { used, tone } = describeContextWindowUsage(usage);
  // Without a known window the ring cannot fill, so it stays an empty track.
  const fill = used ?? 0;
  const label =
    used !== null
      ? gt("Context: {used}% used", { used })
      : gt("Context: {usedTokens} tokens used", {
          usedTokens: formatContextWindowTokens(usage.usedTokens),
        });
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <span
            tabIndex={0}
            role="meter"
            aria-label={label}
            aria-valuemin={0}
            aria-valuemax={100}
            {...(used !== null ? { "aria-valuenow": used } : {})}
            data-composer-context-indicator
            className={cn(
              "inline-flex shrink-0 cursor-default items-center justify-center rounded-(--control-radius) outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
              size === "xs" ? "size-7 sm:size-6" : "size-7",
            )}
          />
        }
      >
        <svg
          aria-hidden
          viewBox="0 0 16 16"
          className={cn("-rotate-90", size === "xs" ? "size-3.5" : "size-4")}
        >
          <circle
            cx="8"
            cy="8"
            r={RADIUS}
            fill="none"
            strokeWidth="2"
            className="stroke-muted-foreground/30 dark:stroke-muted-foreground/20"
          />
          {fill > 0 ? (
            <circle
              cx="8"
              cy="8"
              r={RADIUS}
              fill="none"
              strokeWidth="2"
              strokeLinecap="round"
              strokeDasharray={CIRCUMFERENCE}
              // A sliver stays visible at 1%, as the panel bar keeps a minimum width.
              strokeDashoffset={CIRCUMFERENCE * (1 - Math.max(fill, 4) / 100)}
              className={cn(
                "transition-[stroke-dashoffset] duration-300",
                tone === "error"
                  ? "stroke-error"
                  : tone === "warning"
                    ? "stroke-warning"
                    : "stroke-muted-foreground",
              )}
            />
          ) : null}
        </svg>
      </TooltipTrigger>
      <TooltipPopup side="top">
        <div className="flex flex-col gap-0.5">
          <ContextWindowTooltipContent usage={usage} />
        </div>
      </TooltipPopup>
    </Tooltip>
  );
}
