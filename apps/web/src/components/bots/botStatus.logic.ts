/**
 * What a bot is doing, in plain words: the mood its avatar shows, the one-line status under its
 * name, its active run, and when it works. Pure, so the wording can be tested without the daemon.
 */
import {
  activeBotRun,
  activeSchedules,
  botMood,
  EMPTY_BOT_SUMMARY,
  needsYouItems,
  nextBotRunAt,
  type BotMood,
  type BotSummary,
} from "@kingscode/client/botStatus";
import type { Bot, TaskModelSelection } from "@kingscode/protocol";
import { msg } from "gt-react";

import { m, type MessageResolver } from "../../i18n/messages";
import { eventTriggerDescription, nextRunLabel, scheduleDescription } from "./botTriggers.logic";

export {
  activeBotRun,
  activeSchedules,
  botMood,
  EMPTY_BOT_SUMMARY,
  hasActiveTriggers,
  needsYouItems,
  type BotSummary,
} from "@kingscode/client/botStatus";

/** Each switched-on trigger in plain words, such as "Weekdays at 09:00". */
export function wakeDescriptions(
  summary: BotSummary,
  resolve: MessageResolver = m,
): ReadonlyArray<string> {
  return [
    ...activeSchedules(summary).map((schedule) =>
      schedule.task.schedule.type === "webhook"
        ? resolve(msg("When its webhook is called"))
        : scheduleDescription(schedule.task.schedule, resolve),
    ),
    ...summary.triggers
      .filter((trigger) => trigger.automation.enabled)
      .map((trigger) => eventTriggerDescription(trigger.automation.trigger, resolve)),
  ];
}

/** The one line under a bot's name: what it is doing now, or when it works next. */
export function botStatusLine(
  bot: Bot,
  summary: BotSummary,
  nowMs: number,
  resolve: MessageResolver = m,
): string {
  switch (botMood(bot, summary, nowMs)) {
    case "paused":
      return bot.disabledReason === null
        ? resolve(msg("Sleeping · paused"))
        : resolve(msg("Paused: {reason}", { reason: bot.disabledReason }));
    case "waking":
      return resolve(msg("Waking up…"));
    case "working": {
      const running = activeBotRun(summary);
      if (running?.status === "queued") return resolve(msg("Getting ready…"));
      return resolve(msg("Working now"));
    }
    case "backup":
      return resolve(msg("Working on backup model"));
    case "needs-you": {
      const count = needsYouItems(summary).length;
      return resolve(
        msg("{count, plural, one {Needs your answer} other {Needs # answers from you}}", {
          count,
        }),
      );
    }
    case "failing":
      return resolve(msg("Ran into a snag"));
    case "celebrating":
      return resolve(msg("Finished just now"));
    case "quiet":
      return resolve(msg("Checked in — all clear"));
    case "idle":
      break;
  }
  const next = nextBotRunAt(summary);
  if (next !== undefined) {
    return resolve(msg("Next run {when}", { when: nextRunLabel(next, nowMs, resolve) }));
  }
  const [first] = wakeDescriptions(summary, resolve);
  if (first !== undefined) return first;
  return resolve(msg("Runs when you ask it to"));
}

/** Row order for the sidebar: needs you first, then working, just finished, idle, sleeping. */
const SIDEBAR_MOOD_RANK: Readonly<Record<BotMood, number>> = {
  "needs-you": 0,
  failing: 0,
  working: 1,
  backup: 1,
  waking: 1,
  celebrating: 2,
  quiet: 2,
  idle: 3,
  paused: 4,
};

export interface SidebarBotEntry {
  readonly bot: Bot;
  readonly summary: BotSummary;
  readonly mood: BotMood;
}

/**
 * The bots the sidebar row shows, at most `limit`: the ones needing attention first, ties kept
 * in the daemon's order. Returns fewer when there are fewer bots, never padding.
 */
export function sidebarBotRow(
  bots: ReadonlyArray<Bot>,
  summaries: ReadonlyMap<string, BotSummary>,
  nowMs: number,
  limit = 3,
): ReadonlyArray<SidebarBotEntry> {
  return bots
    .map((bot) => {
      const summary = summaries.get(bot.id) ?? EMPTY_BOT_SUMMARY;
      return { bot, summary, mood: botMood(bot, summary, nowMs) };
    })
    .sort((a, b) => SIDEBAR_MOOD_RANK[a.mood] - SIDEBAR_MOOD_RANK[b.mood])
    .slice(0, limit);
}

/** How a model reads in a summary: the agent's name, then the model's. */
export interface ModelNamer {
  readonly agentName: (agentId: string) => string | null;
  readonly modelName: (agentId: string, model: string) => string | null;
}

export function modelSelectionLabel(selection: TaskModelSelection, namer: ModelNamer): string {
  const agentId = selection.instanceId ?? selection.agentId;
  const agent = namer.agentName(agentId) ?? agentId;
  if (selection.model === null || selection.model.length === 0) return agent;
  const model = namer.modelName(agentId, selection.model) ?? selection.model;
  return `${agent} · ${model}`;
}

/** The reasoning level saved in a selection's options, when it has one. */
export function selectionEffort(selection: TaskModelSelection): string | null {
  const options = selection.options;
  if (!Array.isArray(options)) return null;
  for (const option of options) {
    if (
      option !== null &&
      typeof option === "object" &&
      "id" in option &&
      "value" in option &&
      typeof option.id === "string" &&
      /effort|reasoning|thinking/i.test(option.id) &&
      typeof option.value === "string"
    ) {
      return option.value;
    }
  }
  return null;
}
