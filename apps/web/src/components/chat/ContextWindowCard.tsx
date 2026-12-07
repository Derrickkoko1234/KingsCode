import type { ContextWindowSnapshot } from "@t3tools/client-runtime/state/context-window";
import { useGT, useMessages } from "gt-react";

import { formatContextWindowTokensPrecise } from "../../lib/contextWindow";
import { cn } from "../../lib/utils";
import { formatContextWindowCompactionMessage } from "./compaction.logic";
import {
  type ContextWindowSegmentKind,
  describeContextWindowCard,
} from "./contextWindowCard.logic";

/** Each part's fill: the bar segment and its legend dot share it. */
const SEGMENT_FILL: Record<ContextWindowSegmentKind, string> = {
  instructions: "bg-foreground/75",
  conversation: "bg-muted-foreground/55",
  used: "bg-foreground/75",
  reserved: "bg-muted-foreground/25",
  free: "border border-muted-foreground/35 bg-transparent",
};

/**
 * The context window card: how much is used, a bar split into its parts, and one row per part
 * (instructions and tools, conversation, reserved room, free room), with the auto-compaction
 * point under it.
 */
export function ContextWindowCard({ usage }: { readonly usage: ContextWindowSnapshot }) {
  const gt = useGT();
  const m = useMessages();
  const view = describeContextWindowCard(usage);
  const tone =
    view.usedPercent === null
      ? null
      : view.usedPercent >= 90
        ? "error"
        : view.usedPercent >= 80
          ? "warning"
          : null;
  const label = (kind: ContextWindowSegmentKind) => {
    switch (kind) {
      case "instructions":
        return gt("Instructions and tools");
      case "conversation":
        return gt("Conversation", { $context: "context window part: the chat's messages" });
      case "used":
        return gt("Used", { $context: "context window part: used tokens" });
      case "reserved":
        return gt("Reserved for compaction");
      case "free":
        return gt("Free", { $context: "context window part: unused tokens" });
    }
  };
  const threshold = usage.autoCompactThreshold ?? null;
  const usedTokens = formatContextWindowTokensPrecise(view.usedTokens);

  return (
    <div className="flex w-64 flex-col gap-2 py-1 text-xs" data-context-window-card>
      <div className="text-muted-foreground">{gt("Context window")}</div>
      <div className="flex items-baseline justify-between gap-3">
        <span
          className={cn(
            "font-medium",
            tone === "error"
              ? "text-error-foreground"
              : tone === "warning"
                ? "text-warning-foreground"
                : "text-foreground",
          )}
        >
          {view.usedPercent !== null
            ? gt("{used}% used", { used: view.usedPercent })
            : gt("{usedTokens} tokens used", { usedTokens })}
        </span>
        {view.maxTokens !== null ? (
          <span className="text-muted-foreground tabular-nums">
            {gt("{used} of {max} tokens", {
              used: usedTokens,
              max: formatContextWindowTokensPrecise(view.maxTokens),
            })}
          </span>
        ) : null}
      </div>
      {view.maxTokens !== null ? (
        <div
          aria-hidden
          className="flex h-1.5 w-full gap-px overflow-hidden rounded-full bg-muted-foreground/10"
        >
          {view.segments.map((segment) =>
            segment.kind === "free" || segment.tokens <= 0 ? null : (
              <span
                key={segment.kind}
                className={cn("h-full shrink-0 first:rounded-s-full", SEGMENT_FILL[segment.kind])}
                // A sliver stays visible for a part too small to round to a pixel.
                style={{ width: `max(${segment.percent ?? 0}%, 3px)` }}
              />
            ),
          )}
        </div>
      ) : null}
      <ul className="flex flex-col gap-1">
        {view.segments.map((segment) => (
          <li key={segment.kind} className="flex items-center gap-2">
            <span
              aria-hidden
              className={cn("size-2 shrink-0 rounded-full", SEGMENT_FILL[segment.kind])}
            />
            <span className="min-w-0 flex-1 truncate text-foreground/90">
              {label(segment.kind)}
            </span>
            <span className="text-foreground/80 tabular-nums">
              {view.estimated &&
              (segment.kind === "instructions" || segment.kind === "conversation")
                ? "~"
                : ""}
              {formatContextWindowTokensPrecise(segment.tokens)}
            </span>
          </li>
        ))}
      </ul>
      {view.estimated || (threshold !== null && threshold > 0) ? (
        <div className="flex flex-col gap-0.5 border-t pt-2 text-muted-foreground">
          {view.estimated ? (
            <span>{gt("The agent does not report this split, so it is estimated.")}</span>
          ) : null}
          {threshold !== null && threshold > 0 ? (
            <span>{formatContextWindowCompactionMessage(threshold, m)}</span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
