/**
 * One daemon subscription for the sidebar's bot row and its bottom Bots button, so both read the
 * same bots, summaries and clock instead of each opening its own `bots` topic subscription.
 */
import { createContext, type ReactNode, use } from "react";

import { useNowMinute } from "../../hooks/useNowMinute";
import type { BotSummary } from "./botStatus.logic";
import { useBotSummaries } from "./useBotSummary";
import { type BotsState, useBots } from "./useBots";

interface BotDirectoryValue extends BotsState {
  readonly summaries: ReadonlyMap<string, BotSummary>;
  readonly nowMs: number;
}

const BotDirectory = createContext<BotDirectoryValue>({
  bots: [],
  summaries: new Map(),
  nowMs: 0,
  loaded: false,
  error: null,
});

export function BotDirectoryProvider({ children }: { readonly children: ReactNode }) {
  const snapshot = useBots();
  const summaries = useBotSummaries(snapshot.bots);
  // Re-render on minute ticks so a fresh completion expires, but read the real time so a
  // completion pushed during this minute still shows as just finished.
  useNowMinute();
  const nowMs = Date.now();
  return <BotDirectory value={{ ...snapshot, summaries, nowMs }}>{children}</BotDirectory>;
}

/** The sidebar's bots; empty outside a `BotDirectoryProvider`. */
export function useBotDirectory(): BotDirectoryValue {
  return use(BotDirectory);
}
