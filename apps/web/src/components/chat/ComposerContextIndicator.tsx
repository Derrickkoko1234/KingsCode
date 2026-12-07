import type { ContextWindowSnapshot } from "@t3tools/client-runtime/state/context-window";
import { useGT } from "gt-react";
import { useState } from "react";

import { formatContextWindowTokens } from "../../lib/contextWindow";
import { cn } from "../../lib/utils";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";
import type { ComposerControlSize } from "./ComposerControl";
import { ContextWindowCard } from "./ContextWindowCard";
import { describeContextWindowUsage } from "./ThreadDetailsUsage";

const RADIUS = 6;
const CIRCUMFERENCE = 2 * Math.PI * RADIUS;

/**
 * A ring beside the model picker that fills as the thread's context window is used. It turns
 * warning at 80% and error at 90%, matching the details panel. Hovering shows the context window
 * card; clicking pins it open until the ring is clicked again (or Escape closes it).
 */
export function ComposerContextIndicator({
  usage,
  size,
}: {
  readonly usage: ContextWindowSnapshot;
  readonly size: ComposerControlSize;
}) {
  const gt = useGT();
  const [pinned, setPinned] = useState(false);
  const [hovered, setHovered] = useState(false);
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
    <Popover
      open={pinned || hovered}
      onOpenChange={(open, details) => {
        switch (details.reason) {
          case "trigger-press":
            // A click pins the card and the next one unpins it, whatever the hover did.
            setPinned(!pinned);
            setHovered(false);
            return;
          case "trigger-hover":
            setHovered(open);
            return;
          case "escape-key":
            setPinned(false);
            setHovered(false);
            return;
          default:
            // Clicking elsewhere or moving focus away leaves a pinned card open.
            if (!open && !pinned) setHovered(false);
        }
      }}
    >
      <PopoverTrigger
        openOnHover
        delay={150}
        closeDelay={100}
        render={
          <button
            type="button"
            aria-label={label}
            aria-pressed={pinned}
            data-composer-context-indicator
            className={cn(
              "inline-flex shrink-0 cursor-pointer items-center justify-center rounded-(--control-radius) outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring aria-pressed:bg-accent",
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
      </PopoverTrigger>
      <PopoverPopup side="top" padding="compact" initialFocus={false} finalFocus={false}>
        <ContextWindowCard usage={usage} />
      </PopoverPopup>
    </Popover>
  );
}
