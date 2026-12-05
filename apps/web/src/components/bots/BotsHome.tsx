/**
 * The bots home: every bot as a card with its live avatar, what it does and what it is doing,
 * the questions bots are waiting on, and, before there are any bots, a short explanation of
 * what a bot is with a few starters to begin from.
 */
import type { Bot, BotItem, BotTemplate } from "@kingscode/protocol";
import { useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { BellRingIcon, BriefcaseIcon, CalendarClockIcon, PlusIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { useNowMinute } from "../../hooks/useNowMinute";
import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import { BotAvatar } from "./BotAvatar";
import {
  botMood,
  botStatusLine,
  type BotSummary,
  EMPTY_BOT_SUMMARY,
  hasActiveTriggers,
  needsYouItems,
  wakeDescriptions,
} from "./botStatus.logic";
import { useBotSummaries } from "./useBotSummary";
import { listBotTemplates } from "./useBots";

/** How many starters the empty home offers before "See all". */
const FEATURED_TEMPLATES = 4;

export function BotsHome({
  bots,
  onNewBot,
}: {
  readonly bots: ReadonlyArray<Bot>;
  /** Opens the New bot dialog, at a template when one is given. */
  readonly onNewBot: (templateId?: string) => void;
}) {
  const summaries = useBotSummaries(bots);
  if (bots.length === 0) return <BotsIntro onNewBot={onNewBot} />;
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto w-full max-w-5xl space-y-6 px-4 py-6 sm:px-6">
        <NeedsYouStrip bots={bots} summaries={summaries} />
        <ul className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
          {bots.map((bot) => (
            <li key={bot.id}>
              <BotCard bot={bot} summary={summaries.get(bot.id) ?? EMPTY_BOT_SUMMARY} />
            </li>
          ))}
          <li>
            <NewBotCard onClick={() => onNewBot()} />
          </li>
        </ul>
      </div>
    </div>
  );
}

function BotCard({ bot, summary }: { readonly bot: Bot; readonly summary: BotSummary }) {
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const nowMinute = useNowMinute();
  const nowMs = Date.parse(`${nowMinute}:00.000Z`);
  const mood = botMood(bot, summary);
  const wakes = wakeDescriptions(summary, messages);
  const unscheduled = !bot.paused && !hasActiveTriggers(summary);
  return (
    <button
      type="button"
      className={cn(
        "flex h-full w-full flex-col gap-3 rounded-2xl border bg-card p-4 text-left transition-colors hover:border-foreground/20 hover:bg-accent/30 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
        mood === "needs-you" && "border-warning/50",
      )}
      onClick={() => void navigate({ to: "/bots", search: { bot: bot.id } })}
    >
      <div className="flex items-center gap-3">
        <BotAvatar avatar={bot.avatar} avatarKey={bot.id} size="lg" mood={mood} />
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-semibold text-foreground">{bot.name}</p>
          <p
            className={cn(
              "truncate text-xs",
              mood === "needs-you"
                ? "text-warning-foreground"
                : mood === "failing"
                  ? "text-destructive"
                  : "text-muted-foreground",
            )}
          >
            {botStatusLine(bot, summary, nowMs, messages)}
          </p>
        </div>
      </div>
      {bot.purpose.length === 0 ? null : (
        <p className="line-clamp-2 text-xs text-muted-foreground">{bot.purpose}</p>
      )}
      <div className="mt-auto flex flex-wrap gap-1.5">
        {unscheduled ? (
          <span className="rounded-full bg-muted px-2 py-0.5 text-2xs text-muted-foreground">
            {gt("Nothing scheduled")}
          </span>
        ) : (
          wakes.slice(0, 2).map((wake, index) => (
            <span
              key={index}
              className="inline-flex max-w-full items-center gap-1 truncate rounded-full bg-muted px-2 py-0.5 text-2xs text-muted-foreground"
            >
              <CalendarClockIcon aria-hidden="true" className="size-3 shrink-0" />
              <span className="truncate">{wake}</span>
            </span>
          ))
        )}
      </div>
    </button>
  );
}

function NewBotCard({ onClick }: { readonly onClick: () => void }) {
  const gt = useGT();
  return (
    <button
      type="button"
      className="flex h-full min-h-36 w-full flex-col items-center justify-center gap-2 rounded-2xl border border-dashed p-4 text-sm text-muted-foreground transition-colors hover:border-foreground/30 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      onClick={onClick}
    >
      <PlusIcon aria-hidden="true" className="size-5" />
      {gt("New bot")}
    </button>
  );
}

/** The questions bots are waiting on, across every bot, so they are answered first. */
function NeedsYouStrip({
  bots,
  summaries,
}: {
  readonly bots: ReadonlyArray<Bot>;
  readonly summaries: ReadonlyMap<string, BotSummary>;
}) {
  const gt = useGT();
  const navigate = useNavigate();
  const waiting: Array<{ readonly bot: Bot; readonly item: BotItem }> = [];
  for (const bot of bots) {
    for (const item of needsYouItems(summaries.get(bot.id) ?? EMPTY_BOT_SUMMARY)) {
      waiting.push({ bot, item });
    }
  }
  if (waiting.length === 0) return null;
  return (
    <section className="space-y-2 rounded-2xl border border-warning/40 bg-warning/5 p-4">
      <h2 className="flex items-center gap-2 text-sm font-semibold">
        <BellRingIcon aria-hidden="true" className="size-4 text-warning-foreground" />
        {gt("Waiting on you")}
      </h2>
      <ul className="space-y-1">
        {waiting.map(({ bot, item }) => (
          <li key={item.id}>
            <button
              type="button"
              className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left text-sm transition-colors hover:bg-warning/10"
              onClick={() =>
                void navigate({
                  to: "/bots",
                  search: { bot: bot.id, tab: "overview", item: item.id },
                })
              }
            >
              <BotAvatar avatar={bot.avatar} avatarKey={bot.id} size="xs" still />
              <span className="shrink-0 font-medium">{bot.name}</span>
              <span className="min-w-0 flex-1 truncate text-muted-foreground">
                {item.question?.ask ?? item.title}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** What a bot is, for someone who has never made one, with starters to begin from. */
function BotsIntro({ onNewBot }: { readonly onNewBot: (templateId?: string) => void }) {
  const gt = useGT();
  const [templates, setTemplates] = useState<ReadonlyArray<BotTemplate>>([]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the starter gallery once for the empty home
  useEffect(() => {
    let active = true;
    listBotTemplates()
      .then((result) => {
        if (active) setTemplates(result);
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, []);

  const points = [
    {
      icon: BriefcaseIcon,
      title: gt("Give it a job"),
      body: gt("Tell it what to look after, in plain words. It keeps its own notes as it learns."),
    },
    {
      icon: CalendarClockIcon,
      title: gt("It works on its own"),
      body: gt("On a schedule, or when something happens, like a pull request opening."),
    },
    {
      icon: BellRingIcon,
      title: gt("It checks in with you"),
      body: gt("You get a notification when it's done, or when it needs your answer."),
    },
  ];

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto flex w-full max-w-3xl flex-col items-center gap-8 px-4 py-10 text-center sm:px-6">
        <div className="flex items-end gap-3" aria-hidden="true">
          <BotAvatar avatar={{ style: "face", color: "#0ea5e9", seed: 4 }} size="lg" />
          <BotAvatar avatar={{ style: "orb", color: "#8b5cf6", seed: 12 }} size="xl" />
          <BotAvatar avatar={{ style: "blob", color: "#ec4899", seed: 7 }} size="lg" />
        </div>
        <div className="space-y-2">
          <h2 className="text-2xl font-semibold tracking-tight">{gt("Meet your bots")}</h2>
          <p className="mx-auto max-w-md text-sm text-muted-foreground">
            {gt(
              "A bot is a helper with one job. It works in the background so you don't have to remember to.",
            )}
          </p>
        </div>
        <ul className="grid w-full gap-3 text-left sm:grid-cols-3">
          {points.map((point) => (
            <li key={point.title} className="space-y-1.5 rounded-2xl border bg-card p-4">
              <point.icon aria-hidden="true" className="size-5 text-primary" />
              <p className="text-sm font-medium">{point.title}</p>
              <p className="text-xs text-muted-foreground">{point.body}</p>
            </li>
          ))}
        </ul>
        <Button size="lg" onClick={() => onNewBot()}>
          <PlusIcon className="size-4" />
          {gt("Create your first bot")}
        </Button>
        {templates.length === 0 ? null : (
          <div className="w-full space-y-3 text-left">
            <h3 className="text-xs font-semibold text-muted-foreground">
              {gt("Or start from one of these")}
            </h3>
            <ul className="grid gap-2 sm:grid-cols-2">
              {templates.slice(0, FEATURED_TEMPLATES).map((template) => (
                <li key={template.id}>
                  <button
                    type="button"
                    className="flex w-full items-start gap-3 rounded-xl border p-3 text-left transition-colors hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    onClick={() => onNewBot(template.id)}
                  >
                    <BotAvatar avatar={template.avatar} size="md" still />
                    <span className="min-w-0 flex-1">
                      <span className="block text-sm font-medium">{template.name}</span>
                      <span className="block text-xs text-muted-foreground">
                        {template.summary}
                      </span>
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>
    </div>
  );
}
