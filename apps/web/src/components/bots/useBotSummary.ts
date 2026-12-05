/**
 * One bot's latest runs, open items and triggers, read from the daemon whenever the bots topic
 * pushes, for the status line, the avatar's mood and the Overview.
 */
import type { Bot } from "@kingscode/protocol";
import { useEffect, useState } from "react";

import { type BotSummary, EMPTY_BOT_SUMMARY } from "./botStatus.logic";
import { listBotEventTriggers, listBotItems, listBotRuns, listBotSchedules } from "./useBots";

/** How many runs a summary reads; enough for the Overview's recent activity. */
const SUMMARY_RUNS = 8;

export interface BotSummaryState {
  readonly summary: BotSummary;
  readonly loaded: boolean;
  readonly error: string | null;
}

export function useBotSummary(
  botId: string,
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  bots: ReadonlyArray<Bot>,
): BotSummaryState {
  const [state, setState] = useState<BotSummaryState>({
    summary: EMPTY_BOT_SUMMARY,
    loaded: false,
    error: null,
  });

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the bot's runs, items and triggers from the daemon when the bot changes or the bots topic pushes
  useEffect(() => {
    let active = true;
    Promise.all([
      listBotRuns(botId, SUMMARY_RUNS),
      listBotItems(botId),
      listBotSchedules(botId),
      listBotEventTriggers(botId),
    ])
      .then(([runs, items, schedules, triggers]) => {
        if (!active) return;
        setState({
          summary: {
            runs: runs.runs,
            items: items.items,
            schedules: schedules.schedules,
            triggers: triggers.triggers,
          },
          loaded: true,
          error: null,
        });
      })
      .catch((cause: unknown) => {
        if (!active) return;
        setState((previous) => ({
          ...previous,
          loaded: true,
          error: cause instanceof Error ? cause.message : String(cause),
        }));
      });
    return () => {
      active = false;
    };
  }, [botId, bots]);

  return state;
}

/** Every bot's summary, keyed by bot id, for the bots home. */
export function useBotSummaries(
  /** The `useBots` snapshot; read again whenever the daemon pushes on the `bots` topic. */
  bots: ReadonlyArray<Bot>,
): ReadonlyMap<string, BotSummary> {
  const [summaries, setSummaries] = useState<ReadonlyMap<string, BotSummary>>(() => new Map());

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads each bot's runs, items and triggers from the daemon whenever the bots topic pushes
  useEffect(() => {
    let active = true;
    Promise.all(
      bots.map(async (bot) => {
        const [runs, items, schedules, triggers] = await Promise.all([
          listBotRuns(bot.id, 3),
          listBotItems(bot.id),
          listBotSchedules(bot.id),
          listBotEventTriggers(bot.id),
        ]);
        const summary: BotSummary = {
          runs: runs.runs,
          items: items.items,
          schedules: schedules.schedules,
          triggers: triggers.triggers,
        };
        return [bot.id, summary] as const;
      }),
    )
      .then((entries) => {
        if (active) setSummaries(new Map(entries));
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [bots]);

  return summaries;
}
