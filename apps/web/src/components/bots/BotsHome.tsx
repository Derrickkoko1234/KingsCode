/**
 * The bots home: every bot as a living card with its avatar, what it does and what it is doing
 * right now, the questions bots are waiting on, what runs next, and, before there are any bots,
 * a short explanation of what a bot is with a few starters to begin from.
 */
import type { Bot, BotItem, BotRun, BotTemplate } from "@kingscode/protocol";
import { formatDuration } from "@t3tools/shared/orchestrationTiming";
import { useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import {
  BellRingIcon,
  BriefcaseIcon,
  CalendarClockIcon,
  PauseIcon,
  PlayIcon,
  PlusIcon,
} from "lucide-react";
import { type CSSProperties, type ReactNode, useEffect, useState } from "react";

import { useNowMinute } from "../../hooks/useNowMinute";
import { useNowSecond } from "../../hooks/useNowSecond";
import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import { BotAvatar } from "./BotAvatar";
import { BotPipelineStrip } from "./BotPipelineStrip";
import { runSubjectLabel } from "./botActivity.logic";
import { type BotAvatarReaction, resolveBotAvatar } from "./botAvatar.logic";
import {
  activeBotRun,
  activeSchedules,
  botMood,
  botStatusLine,
  type BotSummary,
  EMPTY_BOT_SUMMARY,
  hasActiveTriggers,
  needsYouItems,
  wakeDescriptions,
} from "./botStatus.logic";
import { groupBotTemplates, templateCategoryLabel } from "./botTemplates.logic";
import { nextRunLabel } from "./botTriggers.logic";
import { useBotSummaries } from "./useBotSummary";
import { listBotTemplates, runBotNow, setBotPaused } from "./useBots";

/** How many starters the empty home offers before "See all". */
const FEATURED_TEMPLATES = 4;

/** How many upcoming runs the "Coming up" strip shows. */
const COMING_UP_LIMIT = 4;

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function BotsHome({
  bots,
  onNewBot,
}: {
  readonly bots: ReadonlyArray<Bot>;
  /** Opens the New bot dialog, at a template when one is given. */
  readonly onNewBot: (templateId?: string) => void;
}) {
  const summaries = useBotSummaries(bots);
  const nowMinute = useNowMinute();
  const nowMs = Date.parse(`${nowMinute}:00.000Z`);
  if (bots.length === 0) return <BotsIntro onNewBot={onNewBot} />;
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto w-full max-w-5xl space-y-6 px-4 py-6 sm:px-6">
        <NeedsYouStrip bots={bots} summaries={summaries} />
        <ComingUpStrip bots={bots} summaries={summaries} nowMs={nowMs} />
        <ul className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
          {bots.map((bot) => (
            <li key={bot.id}>
              <BotCard
                bot={bot}
                summary={summaries.get(bot.id) ?? EMPTY_BOT_SUMMARY}
                nowMs={nowMs}
              />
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

function BotCard({
  bot,
  summary,
  nowMs,
}: {
  readonly bot: Bot;
  readonly summary: BotSummary;
  readonly nowMs: number;
}) {
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const [reaction, setReaction] = useState<BotAvatarReaction>("none");
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const mood = botMood(bot, summary, nowMs);
  const run = activeBotRun(summary);
  const working = mood === "working" || mood === "backup";
  const wakes = wakeDescriptions(summary, messages);
  const unscheduled = !bot.paused && !hasActiveTriggers(summary);
  const cardStyle = working
    ? ({ "--bot-card-color": resolveBotAvatar(bot.avatar, bot.id).color } as CSSProperties)
    : undefined;

  const act = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setActionError(null);
    try {
      await work();
    } catch (cause) {
      setActionError(errorText(cause));
    }
    setBusy(false);
  };

  return (
    <div
      style={cardStyle}
      className={cn(
        "group relative h-full rounded-2xl border bg-card transition-colors hover:border-foreground/20",
        working && "bot-card-working",
        mood === "needs-you" && "border-warning/50",
      )}
    >
      <button
        type="button"
        className="flex h-full w-full flex-col gap-3 rounded-2xl p-4 text-left transition-colors hover:bg-accent/30 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        onClick={() => void navigate({ to: "/bots", search: { bot: bot.id } })}
      >
        <div className="flex items-center gap-3 pr-16">
          <BotAvatar
            avatar={bot.avatar}
            avatarKey={bot.id}
            size="lg"
            mood={mood}
            reaction={reaction}
            interactive
          />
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
        {run === null ? null : <ActiveRunPill run={run} />}
        {bot.purpose.length === 0 ? null : (
          <p className="line-clamp-2 text-xs text-muted-foreground">{bot.purpose}</p>
        )}
        {actionError === null ? null : (
          <p role="alert" className="line-clamp-2 text-xs text-destructive">
            {actionError}
          </p>
        )}
        <div className="mt-auto flex flex-wrap gap-1.5">
          {unscheduled ? (
            <span className="rounded-full bg-muted px-2.5 py-0.5 text-xs text-muted-foreground">
              {gt("Runs when you ask")}
            </span>
          ) : (
            wakes.slice(0, 2).map((wake, index) => (
              <span
                key={index}
                className="inline-flex max-w-full items-center gap-1 truncate rounded-full bg-muted px-2.5 py-0.5 text-xs text-muted-foreground"
              >
                <CalendarClockIcon aria-hidden="true" className="size-3 shrink-0" />
                <span className="truncate">{wake}</span>
              </span>
            ))
          )}
        </div>
      </button>
      {/* Siblings of the card's button, not children, so they stay valid separate controls. */}
      <div className="absolute top-3 right-3 flex gap-1 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100 pointer-coarse:opacity-100">
        <QuickAction
          label={gt("Run {bot} now", { bot: bot.name })}
          disabled={bot.paused || busy || run !== null}
          onReact={(hovering) => setReaction(hovering ? "eager" : "none")}
          onClick={() =>
            void act(async () => {
              await runBotNow(bot.id);
            })
          }
        >
          <PlayIcon />
        </QuickAction>
        <QuickAction
          label={
            bot.paused
              ? gt("Resume {bot}", { bot: bot.name })
              : gt("Pause {bot}", { bot: bot.name })
          }
          disabled={busy}
          onReact={(hovering) => setReaction(hovering && !bot.paused ? "sleepy" : "none")}
          onClick={() => void act(() => setBotPaused(bot.id, !bot.paused))}
        >
          {bot.paused ? <PlayIcon /> : <PauseIcon />}
        </QuickAction>
      </div>
    </div>
  );
}

/** A small icon button on a bot card that makes the avatar react while hovered or focused. */
function QuickAction({
  label,
  disabled,
  onReact,
  onClick,
  children,
}: {
  readonly label: string;
  readonly disabled: boolean;
  readonly onReact: (hovering: boolean) => void;
  readonly onClick: () => void;
  readonly children: ReactNode;
}) {
  return (
    <Button
      size="icon-sm"
      variant="outline"
      aria-label={label}
      title={label}
      disabled={disabled}
      className="bg-card"
      onPointerEnter={() => onReact(true)}
      onPointerLeave={() => onReact(false)}
      onFocus={() => onReact(true)}
      onBlur={() => onReact(false)}
      onClick={(event) => {
        event.stopPropagation();
        onReact(false);
        onClick();
      }}
    >
      {children}
    </Button>
  );
}

/** The run a card's bot is on right now: what woke it and how long it has been going. */
function ActiveRunPill({ run }: { readonly run: BotRun }) {
  const gt = useGT();
  const messages = useMessages();
  const nowMs = useNowSecond();
  const startedMs = Date.parse(run.startedAt);
  const label =
    run.status === "queued"
      ? gt("Getting ready…")
      : run.subject === null
        ? gt("Working…")
        : runSubjectLabel(run.subject, messages);
  return (
    <p className="flex min-w-0 items-center gap-2 rounded-xl bg-muted/60 px-2.5 py-1.5 text-xs text-muted-foreground">
      <span
        aria-hidden="true"
        className="size-1.5 shrink-0 rounded-full bg-primary motion-safe:visible-animate-pulse"
      />
      <span className="min-w-0 flex-1 truncate text-foreground">{label}</span>
      {Number.isFinite(startedMs) ? (
        <span className="shrink-0 tabular-nums">
          {formatDuration(Math.max(0, nowMs - startedMs))}
        </span>
      ) : null}
    </p>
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

/** Each unpaused bot's next scheduled run, soonest first, so you know what is about to happen. */
function ComingUpStrip({
  bots,
  summaries,
  nowMs,
}: {
  readonly bots: ReadonlyArray<Bot>;
  readonly summaries: ReadonlyMap<string, BotSummary>;
  readonly nowMs: number;
}) {
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const upcoming = bots
    .flatMap((bot) => {
      if (bot.paused) return [];
      // One chip per bot, so a bot that wakes every few minutes can't fill the strip.
      const next = activeSchedules(summaries.get(bot.id) ?? EMPTY_BOT_SUMMARY).find(
        (schedule) => schedule.task.nextRunAt !== undefined,
      );
      const nextRunAt = next?.task.nextRunAt;
      if (nextRunAt === undefined) return [];
      const atMs = Date.parse(nextRunAt);
      return Number.isFinite(atMs) ? [{ bot, nextRunAt, atMs }] : [];
    })
    .toSorted((a, b) => a.atMs - b.atMs)
    .slice(0, COMING_UP_LIMIT);
  if (upcoming.length === 0) return null;
  return (
    <section className="flex flex-wrap items-center gap-2">
      <h2 className="flex items-center gap-1.5 text-xs font-semibold text-muted-foreground">
        <CalendarClockIcon aria-hidden="true" className="size-3.5" />
        {gt("Coming up")}
      </h2>
      <ul className="flex min-w-0 flex-1 flex-wrap gap-2">
        {upcoming.map(({ bot, nextRunAt }) => (
          <li key={bot.id}>
            <button
              type="button"
              className="flex items-center gap-1.5 rounded-full border bg-card py-1 pr-2.5 pl-1 text-xs transition-colors hover:border-foreground/20 hover:bg-accent/30 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onClick={() => void navigate({ to: "/bots", search: { bot: bot.id } })}
            >
              <BotAvatar avatar={bot.avatar} avatarKey={bot.id} size="xs" still />
              <span className="max-w-32 truncate font-medium">{bot.name}</span>
              <span className="text-xs text-muted-foreground tabular-nums">
                {nextRunLabel(nextRunAt, nowMs, messages)}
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

  // Show everyday-friendly starters first (Personal & Planning before Coding & Releases).
  const featured = groupBotTemplates(templates)
    .flatMap((group) => group.templates)
    .slice(0, FEATURED_TEMPLATES);

  // In the same order as the visual walkthrough: when it wakes, what it does, how it updates you.
  const points = [
    {
      icon: CalendarClockIcon,
      title: gt("It works on its own"),
      body: gt("Pick a simple schedule, or ask it to step in whenever something changes."),
    },
    {
      icon: BriefcaseIcon,
      title: gt("Give it one job"),
      body: gt("Describe what you need in plain words. It keeps notes and gets smarter over time."),
    },
    {
      icon: BellRingIcon,
      title: gt("It checks in with you"),
      body: gt(
        "Stays quiet when everything's fine, and pings you when it's done or has a question.",
      ),
    },
  ];

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto flex w-full max-w-3xl flex-col items-center gap-8 px-4 py-10 text-center sm:px-6">
        <div className="flex items-end gap-3" aria-hidden="true">
          <BotAvatar avatar={{ style: "face", color: "#0ea5e9", seed: 4 }} size="lg" interactive />
          <BotAvatar
            avatar={{ style: "orb", color: "#8b5cf6", seed: 12 }}
            size="xl"
            mood="celebrating"
            interactive
          />
          <BotAvatar avatar={{ style: "blob", color: "#ec4899", seed: 7 }} size="lg" interactive />
        </div>
        <div className="space-y-2">
          <h2 className="text-2xl font-semibold tracking-tight">{gt("Meet your bots")}</h2>
          <p className="mx-auto max-w-md text-sm text-muted-foreground">
            {gt(
              "A bot is a personal helper with one job. It works quietly in the background so you don't have to remember everything yourself.",
            )}
          </p>
        </div>
        <div className="w-full space-y-3 text-left">
          <BotPipelineStrip mode="demo" />
          <ul className="grid w-full gap-3 sm:grid-cols-3">
            {points.map((point) => (
              <li key={point.title} className="space-y-1.5 rounded-2xl border bg-card p-4">
                <point.icon aria-hidden="true" className="size-5 text-primary" />
                <p className="text-sm font-medium">{point.title}</p>
                <p className="text-xs text-muted-foreground">{point.body}</p>
              </li>
            ))}
          </ul>
        </div>
        <Button size="lg" onClick={() => onNewBot()}>
          <PlusIcon className="size-4" />
          {gt("Create your first bot")}
        </Button>
        {featured.length === 0 ? null : (
          <div className="w-full space-y-3 text-left">
            <h3 className="text-xs font-semibold text-muted-foreground">
              {gt("Or start with a ready-made helper")}
            </h3>
            <ul className="grid gap-2 sm:grid-cols-2">
              {featured.map((template) => (
                <li key={template.id}>
                  <StarterCard template={template} onPick={() => onNewBot(template.id)} />
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>
    </div>
  );
}

/** One starter: its avatar comes alive while hovered, with its category and when it wakes. */
function StarterCard({
  template,
  onPick,
}: {
  readonly template: BotTemplate;
  readonly onPick: () => void;
}) {
  const messages = useMessages();
  const [hovered, setHovered] = useState(false);
  return (
    <button
      type="button"
      className="flex h-full w-full items-start gap-3 rounded-xl border p-3 text-left transition-colors hover:border-foreground/20 hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      onPointerEnter={() => setHovered(true)}
      onPointerLeave={() => setHovered(false)}
      onFocus={() => setHovered(true)}
      onBlur={() => setHovered(false)}
      onClick={onPick}
    >
      <BotAvatar
        avatar={template.avatar}
        size="md"
        still={!hovered}
        reaction={hovered ? "eager" : "none"}
      />
      <span className="min-w-0 flex-1 space-y-1">
        <span className="flex items-center gap-2">
          <span className="min-w-0 truncate text-sm font-medium">{template.name}</span>
          <span className="shrink-0 rounded-full bg-muted px-1.5 py-px text-2xs text-muted-foreground">
            {templateCategoryLabel(template.category, messages)}
          </span>
        </span>
        <span className="line-clamp-2 block text-xs text-muted-foreground">{template.summary}</span>
        <span className="inline-flex items-center gap-1 rounded-full bg-muted/70 px-2 py-0.5 text-2xs text-muted-foreground">
          <CalendarClockIcon aria-hidden="true" className="size-3" />
          {template.wakesOn}
        </span>
      </span>
    </button>
  );
}
