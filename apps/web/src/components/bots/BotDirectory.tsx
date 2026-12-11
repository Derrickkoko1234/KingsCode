import { createContext, type ReactNode, use } from "react";

import { useNowMinute } from "../../hooks/useNowMinute";
import type { BotSummary } from "./botStatus.logic";
import { useBotSummaries } from "./useBotSummary";
import { type BotsState, useBots } from "./useBots";

interface Directory extends BotsState {
  summaries: ReadonlyMap<string, BotSummary>;
  nowMs: number;
}

const BotDirectory = createContext<Directory>({
  bots: [],
  summaries: new Map(),
  nowMs: 0,
  loaded: false,
  offline: false,
  error: null,
});

/** One subscription for the sidebar and the Bots page, including when both show the same bot. */
export function BotDirectoryProvider({ children }: { children: ReactNode }) {
  const snapshot = useBots();
  const summaries = useBotSummaries(snapshot.bots);
  // Expire recent results on minute ticks, but include completions pushed during this minute.
  useNowMinute();
  const nowMs = Date.now();
  return <BotDirectory value={{ ...snapshot, summaries, nowMs }}>{children}</BotDirectory>;
}

export function useBotDirectory() {
  return use(BotDirectory);
}
