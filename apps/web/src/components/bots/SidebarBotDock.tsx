/**
 * The sidebar's bots: a row of up to three live KingsBots under the search field, and the Bots
 * button at the bottom.
 *
 * The Bots button. While no bot is working or waiting it is the plain Bots icon; once
 * one is, it becomes that bot's live mini avatar with a dot (amber when a bot needs you,
 * pulsing while one works) and a tooltip naming each busy bot. Clicking opens the bots home,
 * or the bot itself when only one is busy.
 */
import type { Bot } from "@kingscode/protocol";
import { useLocation, useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { BotIcon } from "lucide-react";

import { useMediaQuery } from "../../hooks/useMediaQuery";
import { cn } from "../../lib/utils";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { SidebarMenuButton, SidebarMenuItem, useSidebar } from "../ui/sidebar";
import { BotAvatar } from "./BotAvatar";
import type { BotMood } from "./botAvatar.logic";
import { useBotDirectory } from "./BotDirectory";
import {
  activeBotRun,
  botMood,
  botStatusLine,
  EMPTY_BOT_SUMMARY,
  sidebarBotRow,
} from "./botStatus.logic";
import { KingsBotAvatar } from "./KingsBotAvatar";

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
  // Empty unless bots are supported and the daemon is running.
  const { bots, summaries, nowMs } = useBotDirectory();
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

/** The status dot on a row bot: amber or red when it needs you, pulsing while it works. */
function rowDotClass(mood: BotMood): string | null {
  switch (mood) {
    case "needs-you":
      return "bg-warning";
    case "failing":
      return "bg-destructive";
    case "working":
    case "backup":
    case "waking":
      return "bg-primary motion-safe:visible-animate-pulse";
    default:
      return null;
  }
}

/**
 * Up to three bots side by side under the sidebar search, attention first, each a live KingsBot
 * that opens its bot. Renders nothing when there are no bots.
 */
export function SidebarBotRow() {
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const { isMobile, setOpenMobile } = useSidebar();
  const reducedMotion = useMediaQuery("(prefers-reduced-motion: reduce)");
  const openBotId = useLocation({
    select: (location) =>
      location.pathname === "/bots" && "bot" in location.search
        ? String(location.search.bot)
        : null,
  });
  const { bots, summaries, nowMs } = useBotDirectory();
  const row = sidebarBotRow(bots, summaries, nowMs);
  if (row.length === 0) return null;

  return (
    <ul aria-label={gt("Bots")} className="grid grid-flow-col auto-cols-fr gap-1">
      {row.map(({ bot, summary, mood }) => {
        const status = botStatusLine(bot, summary, nowMs, messages);
        const label = gt("{bot} — {status}", { bot: bot.name, status });
        const dotClass = rowDotClass(mood);
        const isOpen = openBotId === bot.id;
        return (
          <li key={bot.id} className="min-w-0">
            <SharedTooltipTrigger
              render={
                <button
                  type="button"
                  aria-label={label}
                  aria-current={isOpen ? "page" : undefined}
                  onClick={() => {
                    if (isMobile) setOpenMobile(false);
                    void navigate({ to: "/bots", search: { bot: bot.id } });
                  }}
                  className={cn(
                    "flex w-full min-w-0 flex-col items-center gap-0.5 rounded-md px-1 pt-1 pb-0.5 text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-1 focus-visible:ring-ring/70",
                    isOpen && "bg-sidebar-row-active text-sidebar-foreground",
                  )}
                />
              }
              label={label}
            >
              <span className="relative size-10 shrink-0">
                <KingsBotAvatar
                  mood={mood}
                  reaction="none"
                  activity={
                    mood === "working" && activeBotRun(summary)?.status === "queued"
                      ? "Thinking"
                      : undefined
                  }
                  welcome={false}
                  animate={!reducedMotion}
                />
                {dotClass === null ? null : (
                  <span
                    aria-hidden="true"
                    className={cn(
                      "absolute top-0 right-0 size-2 rounded-full ring-2 ring-sidebar",
                      dotClass,
                    )}
                  />
                )}
              </span>
              <span className="w-full truncate text-center text-xs">{bot.name}</span>
            </SharedTooltipTrigger>
          </li>
        );
      })}
    </ul>
  );
}
