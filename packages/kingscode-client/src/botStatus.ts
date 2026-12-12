import type { Bot, BotEventTrigger, BotItem, BotRun, BotSchedule } from "@kingscode/protocol";

/** The states used by the bot avatar and status line. */
export type BotMood =
  | "idle"
  | "waking"
  | "working"
  | "backup"
  | "needs-you"
  | "celebrating"
  | "quiet"
  | "paused"
  | "failing";

/** How long after a run finishes the avatar shows its done/all-clear celebration mood. */
const RECENT_FINISH_WINDOW_MS = 5 * 60_000;

/** What the page knows about one bot beyond its row: its latest runs, open items and triggers. */
export interface BotSummary {
  /** Newest first. */
  readonly runs: ReadonlyArray<BotRun>;
  /** Open items only. */
  readonly items: ReadonlyArray<BotItem>;
  readonly schedules: ReadonlyArray<BotSchedule>;
  readonly triggers: ReadonlyArray<BotEventTrigger>;
}

/** Summary before the daemon has returned details. */
export const EMPTY_BOT_SUMMARY: BotSummary = { runs: [], items: [], schedules: [], triggers: [] };

/** Open bot items that need an answer from the user. */
export function needsYouItems(summary: BotSummary): ReadonlyArray<BotItem> {
  return summary.items.filter((item) => item.status === "needs_you");
}

/** The currently running or queued run, when the bot is active right now. */
export function activeBotRun(summary: BotSummary): BotRun | null {
  return summary.runs.find((run) => run.status === "running" || run.status === "queued") ?? null;
}

/**
 * The mood a bot's avatar shows: paused beats working/backup, which beats a question, then
 * failure, then a recently finished run (when `nowMs` is passed), then idle.
 */
export function botMood(bot: Bot, summary: BotSummary, nowMs?: number): BotMood {
  if (bot.paused) return "paused";
  const running = activeBotRun(summary);
  if (running !== null) {
    return running.usedBackup ? "backup" : "working";
  }
  if (needsYouItems(summary).length > 0) return "needs-you";
  const latest = summary.runs[0];
  if (bot.consecutiveFailures > 0 || latest?.status === "failed") return "failing";
  if (nowMs !== undefined && latest?.finishedAt !== null && latest?.finishedAt !== undefined) {
    const finishedMs = Date.parse(latest.finishedAt);
    if (
      Number.isFinite(finishedMs) &&
      nowMs >= finishedMs &&
      nowMs - finishedMs <= RECENT_FINISH_WINDOW_MS
    ) {
      if (latest.status === "done") return "celebrating";
      if (latest.status === "quiet") return "quiet";
    }
  }
  return "idle";
}

/** The switched-on schedules, soonest first. */
export function activeSchedules(summary: BotSummary): ReadonlyArray<BotSchedule> {
  // filter creates a fresh array, so sorting it is safe on mobile runtimes without toSorted.
  return summary.schedules
    .filter((schedule) => schedule.task.enabled)
    .sort((a, b) => {
      const at = a.task.nextRunAt === undefined ? Infinity : Date.parse(a.task.nextRunAt);
      const bt = b.task.nextRunAt === undefined ? Infinity : Date.parse(b.task.nextRunAt);
      return at - bt;
    });
}

/** The next known occurrence of an enabled schedule, if any. */
export function nextBotRunAt(summary: BotSummary): string | undefined {
  return activeSchedules(summary).find(({ task }) => task.nextRunAt !== undefined)?.task.nextRunAt;
}

/** Whether anything wakes the bot besides Run now. */
export function hasActiveTriggers(summary: BotSummary): boolean {
  return (
    summary.schedules.some((schedule) => schedule.task.enabled) ||
    summary.triggers.some((trigger) => trigger.automation.enabled)
  );
}

/** Checks the trimmed answer against the bot item form's length requirements. */
export function botItemAnswerIssue(answer: string): "empty" | "too-long" | null {
  const length = answer.trim().length;
  if (length === 0) return "empty";
  if (length > 4000) return "too-long";
  return null;
}
