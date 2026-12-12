import {
  activeBotRun,
  botMood,
  hasActiveTriggers,
  nextBotRunAt,
  type BotSummary,
} from "@kingscode/client/botStatus";
import type {
  Bot,
  BotChatsListResult,
  BotItemShowResult,
  BotListResult,
} from "@kingscode/protocol";

import { formatFutureScheduledRun } from "@t3tools/client-runtime/scheduled-task-presentation";

/** Bot reads and chat/item actions on a paired machine's authenticated socket. */
export interface BotSession {
  readonly subscribe: (
    onSnapshot: (snapshot: BotListResult) => void,
    onEnd: () => void,
  ) => () => void;
  readonly readSummary: (id: string, limit: number, signal: AbortSignal) => Promise<BotSummary>;
  readonly listChats: (id: string, signal: AbortSignal) => Promise<BotChatsListResult>;
  readonly startChat: (id: string) => Promise<string>;
  readonly showItem: (id: string, signal: AbortSignal) => Promise<BotItemShowResult>;
  readonly answerItem: (id: string, answer: string) => Promise<void>;
}

/** Distinguishes paused, active, waiting, failed and idle bots using the same precedence as web. */
export function botStatus(
  bot: Bot,
  summary: BotSummary,
  nowMs: number,
): { label: string; tone: "input" | "failed" | "working" | "quiet" | "done" } {
  switch (botMood(bot, summary, nowMs)) {
    case "paused":
      return { label: bot.disabledReason ?? "Paused", tone: "quiet" };
    case "waking":
      return { label: "Waking up…", tone: "working" };
    case "working":
      return {
        label: activeBotRun(summary)?.status === "queued" ? "Getting ready…" : "Working now",
        tone: "working",
      };
    case "backup":
      return { label: "Working on backup model", tone: "working" };
    case "needs-you":
      return { label: "Needs your answer", tone: "input" };
    case "failing":
      return { label: "Run failed", tone: "failed" };
    case "celebrating":
      return { label: "Finished just now", tone: "done" };
    case "quiet":
      return { label: "Checked in", tone: "done" };
    case "idle": {
      const next = nextBotRunAt(summary);
      if (next !== undefined) {
        const remaining = Date.parse(next) - nowMs;
        if (Number.isFinite(remaining)) {
          return {
            label:
              remaining > 0 ? `Next run ${formatFutureScheduledRun(remaining)}` : "Next run due",
            tone: "quiet",
          };
        }
      }
      return {
        label: hasActiveTriggers(summary) ? "Waiting for a trigger" : "Runs when you ask it to",
        tone: "quiet",
      };
    }
  }
}

/** Fill the single shortcut row in saved machine order, even if snapshots arrive out of order. */
export function inboxBots(machines: readonly { id: string; bots: readonly Bot[] }[]) {
  return machines
    .flatMap(({ id, bots }) => bots.slice(0, 3).map((bot) => ({ environmentId: id, bot })))
    .slice(0, 3);
}
