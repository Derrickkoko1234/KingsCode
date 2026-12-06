import { useLocale, useMessages } from "gt-react";
import { useInsertionEffect, useState } from "react";
import {
  deriveTimelineEntriesFromVisibleTurnItemsWithState,
  type TimelineEntriesInput,
  type TimelineEntriesProjection,
} from "../session-logic";

interface CachedTimelineProjection {
  readonly threadKey: string | null;
  readonly locale: string;
  readonly projection: TimelineEntriesProjection;
}

function sameInput(left: TimelineEntriesInput, right: TimelineEntriesInput): boolean {
  return (
    left.visibleTurnItems === right.visibleTurnItems &&
    left.optimisticMessages === right.optimisticMessages &&
    left.anchoredMessages === right.anchoredMessages &&
    left.attachmentUrlById === right.attachmentUrlById &&
    left.attempts === right.attempts &&
    left.nodes === right.nodes &&
    left.plans === right.plans
  );
}

function createTimelineProjectionCache() {
  let committed: CachedTimelineProjection | null = null;
  return {
    derive(
      threadKey: string | null,
      locale: string,
      input: TimelineEntriesInput,
    ): TimelineEntriesProjection {
      const previous =
        committed !== null && committed.threadKey === threadKey && committed.locale === locale
          ? committed.projection
          : null;
      if (previous !== null && sameInput(previous.input, input)) {
        return previous;
      }
      return deriveTimelineEntriesFromVisibleTurnItemsWithState(input, previous);
    },
    commit(threadKey: string | null, locale: string, projection: TimelineEntriesProjection): void {
      committed = { threadKey, locale, projection };
    },
  };
}

export function useIncrementalTimelineEntries(
  threadKey: string | null,
  timelineInput: TimelineEntriesInput,
): TimelineEntriesProjection["entries"] {
  // Keyed on the locale: without a GTProvider, useMessages() returns a new function every render.
  const locale = useLocale();
  const resolve = useMessages();
  const input = { ...timelineInput, resolve: timelineInput.resolve ?? resolve };
  const [cache] = useState(createTimelineProjectionCache);
  const projection = cache.derive(threadKey, locale, input);
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- records the committed projection for the next incremental render without setState during render
  useInsertionEffect(() => {
    cache.commit(threadKey, locale, projection);
  }, [cache, locale, projection, threadKey]);
  return projection.entries;
}
