/**
 * Wording and ordering for the bot Items tab: how a status or a history event reads in plain
 * words, the order items appear in, and what makes an answer sendable. Kept pure so the wording
 * and ordering can be tested without rendering.
 */
import { botItemAnswerIssue } from "@kingscode/client/botStatus";
import type { BotItem, BotItemStatus } from "@kingscode/protocol";
import { msg } from "gt-react";

import { m, type MessageResolver } from "../../i18n/messages";

/** An item's status as plain words, the way a badge shows it. */
export function itemStatusLabel(status: BotItemStatus, resolve: MessageResolver = m): string {
  switch (status) {
    case "planned":
      return resolve(msg("Planned"));
    case "working":
      return resolve(msg("Working"));
    case "waiting":
      return resolve(msg("Waiting on something"));
    case "needs_you":
      return resolve(msg("Needs you"));
    case "done":
      return resolve(msg("Done"));
    case "canceled":
      return resolve(msg("Canceled"));
  }
}

/**
 * The statuses a person can pick by hand, in menu order. "Needs you" is left out on purpose: it
 * is the bot's question, and the user answers it rather than choosing it.
 */
export const ITEM_STATUS_CHOICES: ReadonlyArray<Exclude<BotItemStatus, "needs_you">> = [
  "planned",
  "working",
  "waiting",
  "done",
  "canceled",
];

/** The statuses the tab shows as still open work, in the order they appear. */
function openStatusRank(status: BotItemStatus): number {
  switch (status) {
    case "working":
      return 0;
    case "waiting":
      return 1;
    case "planned":
      return 2;
    default:
      return 3;
  }
}

/** The most recently touched first; an unreadable date falls back to the bot's own numbering. */
function byUpdatedAtDesc(left: BotItem, right: BotItem): number {
  const leftMs = Date.parse(left.updatedAt);
  const rightMs = Date.parse(right.updatedAt);
  if (!Number.isFinite(leftMs) || !Number.isFinite(rightMs)) return right.number - left.number;
  return rightMs - leftMs;
}

export interface BotItemGroups {
  /** The bot is blocked on the user; these come first and are highlighted. */
  readonly needsYou: ReadonlyArray<BotItem>;
  /** Planned, working and waiting items, busy ones first. */
  readonly open: ReadonlyArray<BotItem>;
  /** Done and canceled items. */
  readonly finished: ReadonlyArray<BotItem>;
}

/** Group a bot's items for the tab: its questions first, then open work, then finished work. */
export function groupBotItems(items: ReadonlyArray<BotItem>): BotItemGroups {
  const needsYou: BotItem[] = [];
  const open: BotItem[] = [];
  const finished: BotItem[] = [];
  for (const item of items) {
    if (item.status === "needs_you") {
      needsYou.push(item);
    } else if (item.status === "done" || item.status === "canceled") {
      finished.push(item);
    } else {
      open.push(item);
    }
  }
  needsYou.sort(byUpdatedAtDesc);
  open.sort(
    (left, right) =>
      openStatusRank(left.status) - openStatusRank(right.status) || byUpdatedAtDesc(left, right),
  );
  finished.sort(byUpdatedAtDesc);
  return { needsYou, open, finished };
}

/** Who recorded a history event: the bot or the person. */
export function itemEventActorLabel(actor: string, resolve: MessageResolver = m): string {
  if (actor === "bot") return resolve(msg("Bot"));
  if (actor === "user") return resolve(msg("You"));
  return actor;
}

/** What kind of change a history event records. */
export function itemEventKindLabel(kind: string, resolve: MessageResolver = m): string {
  switch (kind) {
    case "comment":
      return resolve(msg("Comment"));
    case "status":
      return resolve(msg("Status change"));
    case "answer":
      return resolve(msg("Answer"));
    case "link":
      return resolve(msg("Link"));
    default:
      return kind;
  }
}

/** Why an answer cannot be sent, or `null` when it can. */
export function validateItemAnswer(answer: string): string | null {
  const issue = botItemAnswerIssue(answer);
  if (issue === "empty") return m(msg("Write an answer."));
  if (issue === "too-long") return m(msg("Keep the answer under 4,000 characters."));
  return null;
}
