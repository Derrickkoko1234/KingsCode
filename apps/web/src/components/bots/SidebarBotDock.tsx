/**
 * The sidebar's Bots button. While no bot is working or waiting it is the plain Bots icon; once
 * one is, it becomes that bot's live mini avatar with a dot (amber when a bot needs you,
 * pulsing while one works) and a tooltip naming each busy bot. Clicking opens the bots home,
 * or the bot itself when only one is busy.
 */
import type { Bot } from "@kingscode/protocol";
import { useGT, useMessages } from "gt-react";
import { BotIcon } from "lucide-react";

import { useNowMinute } from "../../hooks/useNowMinute";
import { cn } from "../../lib/utils";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { SidebarMenuButton, SidebarMenuItem } from "../ui/sidebar";
import { BotAvatar } from "./BotAvatar";
import type { BotMood } from "./botAvatar.logic";
import { botMood, botStatusLine, EMPTY_BOT_SUMMARY } from "./botStatus.logic";
import { useBotSummaries } from "./useBotSummary";
import { useBots } from "./useBots";

/** The moods that put a bot in the dock. */
const DOCKED_MOODS: ReadonlySet<BotMood> = new Set(["working", "backup", "needs-you", "failing"]);

/** Moods that need the user, so the dock shows them first and turns amber. */
const ATTENTION_MOODS: ReadonlySet<BotMood> = new Set(["needs-you", "failing"]);

export function SidebarBotDock({
  onOpenBots,
}: {
  /** Opens the bots home, or one bot's page when its id is given. */
  readonly onOpenBots: (botId?: string) => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  // `useBots` stays empty unless bots are supported and the daemon is running.
  const { bots } = useBots();
  const summaries = useBotSummaries(bots);
  const nowMinute = useNowMinute();
  const nowMs = Date.parse(`${nowMinute}:00.000Z`);
  const busy: Array<{ readonly bot: Bot; readonly mood: BotMood; readonly status: string }> = [];
  for (const bot of bots) {
    const summary = summaries.get(bot.id) ?? EMPTY_BOT_SUMMARY;
    const mood = botMood(bot, summary);
    if (DOCKED_MOODS.has(mood)) {
      busy.push({ bot, mood, status: botStatusLine(bot, summary, nowMs, messages) });
    }
  }
  busy.sort((a, b) => Number(ATTENTION_MOODS.has(b.mood)) - Number(ATTENTION_MOODS.has(a.mood)));
  const lead = busy[0];
  const label = gt("Bots");

  if (lead === undefined) {
    return (
      <SidebarMenuItem className="shrink-0">
        <SharedTooltipTrigger
          render={
            <SidebarMenuButton aria-label={label} onClick={() => onOpenBots()} size="icon">
              <BotIcon />
            </SidebarMenuButton>
          }
          label={label}
        />
      </SidebarMenuItem>
    );
  }

  const needsAttention = ATTENTION_MOODS.has(lead.mood);
  const ariaLabel =
    busy.length === 1
      ? gt("Bots: {bot} — {status}", { bot: lead.bot.name, status: lead.status })
      : gt("Bots: {count} busy", { count: busy.length });

  return (
    <SidebarMenuItem className="shrink-0">
      <SharedTooltipTrigger
        render={
          <SidebarMenuButton
            aria-label={ariaLabel}
            onClick={() => onOpenBots(busy.length === 1 ? lead.bot.id : undefined)}
            size="icon"
          >
            <span className="relative inline-flex">
              <BotAvatar
                avatar={lead.bot.avatar}
                avatarKey={lead.bot.id}
                size="xs"
                mood={lead.mood}
              />
              <span
                aria-hidden="true"
                className={cn(
                  "absolute -top-1 -right-1.5 flex h-3 min-w-3 items-center justify-center rounded-full px-0.5 text-[9px] leading-none font-semibold text-white ring-2 ring-sidebar",
                  needsAttention ? "bg-warning" : "bg-primary motion-safe:visible-animate-pulse",
                )}
              >
                {busy.length > 1 ? busy.length : null}
              </span>
            </span>
          </SidebarMenuButton>
        }
        // A string, not JSX: the shared tooltip compares labels to know when to redraw.
        label={busy.map(({ bot, status }) => `${bot.name} — ${status}`).join("\n")}
        className="whitespace-pre-line"
      />
    </SidebarMenuItem>
  );
}
