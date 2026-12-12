/**
 * A bot as a friendly three-step overview: when it starts, how it works, and how it keeps you
 * posted. Demo mode explains bots on the empty home with an everyday morning recap; live mode
 * summarizes a real bot and lets you click any card to jump straight to that setting.
 */
import type { Bot } from "@kingscode/protocol";
import { useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import {
  BellRingIcon,
  CalendarClockIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  MessageCircleIcon,
  SparklesIcon,
  SunIcon,
} from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "../../lib/utils";
import { BotAvatar } from "./BotAvatar";
import { useBotModelChoices } from "./BotModelPicker";
import { type BotMood, resolveBotAvatar } from "./botAvatar.logic";
import {
  activeBotRun,
  type BotSummary,
  modelSelectionLabel,
  wakeDescriptions,
} from "./botStatus.logic";

/** How many schedules the live card lists before "+N more". */
const SHOWN_WAKES = 2;

/** The demo's friendly helper on the empty home page. */
const DEMO_AVATAR = { style: "face", color: "#0ea5e9", seed: 12 } as const;

type BotPipelineStripProps =
  | { readonly mode: "demo" }
  | {
      readonly mode: "live";
      readonly bot: Bot;
      readonly summary: BotSummary;
      readonly mood: BotMood;
    };

export function BotPipelineStrip(props: BotPipelineStripProps) {
  return props.mode === "demo" ? (
    <DemoPipeline />
  ) : (
    <LivePipeline bot={props.bot} summary={props.summary} mood={props.mood} />
  );
}

function DemoPipeline() {
  const gt = useGT();
  return (
    <PipelineFrame
      label={gt("How a bot works")}
      color={DEMO_AVATAR.color}
      active
      trigger={
        <PipelineNode kicker={gt("1. Starts on its own")} icon={<CalendarClockIcon />}>
          <Chip icon={<SunIcon />}>{gt("Weekdays at 9:00")}</Chip>
          <Chip icon={<MessageCircleIcon />}>{gt("Or whenever you ask")}</Chip>
        </PipelineNode>
      }
      brain={
        <PipelineNode kicker={gt("2. Does its job")} icon={<SparklesIcon />} centered>
          <BotAvatar avatar={DEMO_AVATAR} size="md" mood="working" interactive />
          <span className="text-sm font-medium text-foreground">{gt("Morning recap")}</span>
          <span className="text-xs text-muted-foreground">
            {gt("Gathers updates and remembers what matters")}
          </span>
        </PipelineNode>
      }
      output={
        <PipelineNode kicker={gt("3. Keeps you posted")} icon={<BellRingIcon />}>
          <Chip icon={<CheckIcon />}>{gt("Stays quiet if nothing's new")}</Chip>
          <Chip icon={<BellRingIcon />} tone="warning">
            {gt("Checks in when it matters")}
          </Chip>
        </PipelineNode>
      }
    />
  );
}

function LivePipeline({
  bot,
  summary,
  mood,
}: {
  readonly bot: Bot;
  readonly summary: BotSummary;
  readonly mood: BotMood;
}) {
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const { namer } = useBotModelChoices();
  const wakes = wakeDescriptions(summary, messages);
  const color = resolveBotAvatar(bot.avatar, bot.id).color;
  const active = mood === "working" || mood === "backup" || mood === "waking";
  const openSetup = (section: string) =>
    void navigate({ to: "/bots", search: { bot: bot.id, tab: "setup", section } });
  const notifications = bot.notifications;
  const outputs = [
    notifications.taskComplete ? gt("Notifies when done") : null,
    notifications.needsYou ? gt("Asks when it needs you") : null,
    notifications.couldNotFinish ? gt("Alerts if something goes wrong") : null,
  ].filter((line) => line !== null);

  return (
    <PipelineFrame
      label={gt("How {bot} works", { bot: bot.name })}
      color={color}
      active={active}
      trigger={
        <PipelineNode
          kicker={gt("When it checks in")}
          icon={<CalendarClockIcon />}
          onClick={() => openSetup("schedule")}
          actionLabel={gt("Change when it works")}
        >
          {wakes.length === 0 ? (
            <>
              <Chip icon={<MessageCircleIcon />}>{gt("Only when you ask")}</Chip>
              <span className="text-xs text-muted-foreground">{gt("Set a schedule →")}</span>
            </>
          ) : (
            <>
              {wakes.slice(0, SHOWN_WAKES).map((wake, index) => (
                <Chip key={index} icon={<CalendarClockIcon />}>
                  {wake}
                </Chip>
              ))}
              {wakes.length > SHOWN_WAKES ? (
                <span className="text-xs text-muted-foreground">
                  {gt("+{count} more", { count: wakes.length - SHOWN_WAKES })}
                </span>
              ) : null}
            </>
          )}
        </PipelineNode>
      }
      brain={
        <PipelineNode
          kicker={gt("What it looks after")}
          icon={<SparklesIcon />}
          onClick={() => openSetup("instructions")}
          actionLabel={gt("Edit instructions")}
          centered
        >
          <BotAvatar
            avatar={bot.avatar}
            avatarKey={bot.id}
            size="md"
            mood={mood}
            activity={
              mood === "working" && activeBotRun(summary)?.status === "queued"
                ? "Thinking"
                : undefined
            }
            interactive
          />
          <span className="line-clamp-2 max-w-full text-xs font-medium text-foreground">
            {bot.purpose.trim().length > 0 ? bot.purpose : gt("Ready to help whenever you ask")}
          </span>
          <span className="max-w-full truncate text-2xs text-muted-foreground">
            {[
              bot.projectIds.length === 0
                ? gt("All workspaces")
                : gt("{count, plural, one {# workspace} other {# workspaces}}", {
                    count: bot.projectIds.length,
                  }),
              modelSelectionLabel(bot.modelSelection, namer),
            ].join(" · ")}
          </span>
        </PipelineNode>
      }
      output={
        <PipelineNode
          kicker={gt("How it updates you")}
          icon={<BellRingIcon />}
          onClick={() => openSetup("notifications")}
          actionLabel={gt("Change notifications")}
        >
          {outputs.length === 0 ? (
            <Chip icon={<CheckIcon />}>{gt("Quiet · updates stay in chat")}</Chip>
          ) : (
            outputs.map((line) => (
              <Chip key={line} icon={<BellRingIcon />}>
                {line}
              </Chip>
            ))
          )}
          <span className="text-xs text-muted-foreground">
            {notifications.native ? gt("Sends desktop alerts") : gt("Quiet in-app updates")}
            {notifications.sound ? ` · ${gt("with sound")}` : ""}
          </span>
        </PipelineNode>
      }
    />
  );
}

/** The three cards in a row, with a soft animated connector between each step. */
function PipelineFrame({
  label,
  color,
  active,
  trigger,
  brain,
  output,
}: {
  readonly label: string;
  readonly color: string;
  /** Pulses flow across the connectors; otherwise they appear gently on hover. */
  readonly active: boolean;
  readonly trigger: ReactNode;
  readonly brain: ReactNode;
  readonly output: ReactNode;
}) {
  return (
    <section
      aria-label={label}
      className="group/pipeline flex w-full flex-col items-stretch gap-1 sm:flex-row sm:gap-0"
    >
      {trigger}
      <PipelineWire color={color} active={active} delaySeconds={0} />
      {brain}
      <PipelineWire color={color} active={active} delaySeconds={1.2} />
      {output}
    </section>
  );
}

function PipelineWire({
  color,
  active,
  delaySeconds,
}: {
  readonly color: string;
  readonly active: boolean;
  /** Offsets the second connector so motion flows left to right through the bot. */
  readonly delaySeconds: number;
}) {
  return (
    <div aria-hidden="true" className="flex items-center justify-center sm:w-12 sm:shrink-0">
      <ChevronDownIcon className="size-3.5 text-muted-foreground/60 sm:hidden" />
      <div className="relative hidden h-0.5 flex-1 overflow-hidden rounded-full bg-border sm:block">
        {/* The keyframes animate the pulse's own opacity, so hover fades this wrapper instead. */}
        <span
          className={cn(
            "absolute inset-0 transition-opacity duration-300",
            active ? "opacity-100" : "opacity-0 group-hover/pipeline:opacity-70",
          )}
        >
          <span
            className="bot-pipeline-pulse absolute inset-y-0 left-0 w-2/5 rounded-full"
            style={{
              background: `linear-gradient(90deg, transparent, ${color}, transparent)`,
              animationDelay: `${delaySeconds}s`,
            }}
          />
        </span>
      </div>
      <ChevronRightIcon className="-ml-1 hidden size-3 text-muted-foreground/60 sm:block" />
    </div>
  );
}

function PipelineNode({
  kicker,
  icon,
  onClick,
  actionLabel,
  centered = false,
  children,
}: {
  readonly kicker: string;
  readonly icon: ReactNode;
  /** Makes the card clickable, e.g. opening the matching Setup section. */
  readonly onClick?: () => void;
  /** Tooltip and accessible description of what clicking does. */
  readonly actionLabel?: string;
  readonly centered?: boolean;
  readonly children: ReactNode;
}) {
  const className = cn(
    "flex min-w-0 flex-1 flex-col gap-2 rounded-2xl border bg-card p-3.5 text-left",
    centered && "items-center text-center",
    onClick !== undefined &&
      "transition-colors hover:border-foreground/20 hover:bg-accent/30 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
  );
  const content = (
    <>
      <span
        className={cn(
          "flex items-center gap-1.5 text-xs font-medium text-muted-foreground [&_svg]:size-3.5",
          centered && "self-stretch justify-center",
        )}
      >
        {icon}
        {kicker}
      </span>
      {children}
    </>
  );
  if (onClick === undefined) return <div className={className}>{content}</div>;
  return (
    <button type="button" className={className} title={actionLabel} onClick={onClick}>
      {content}
    </button>
  );
}

function Chip({
  icon,
  tone = "default",
  children,
}: {
  readonly icon: ReactNode;
  readonly tone?: "default" | "warning";
  readonly children: ReactNode;
}) {
  return (
    <span
      className={cn(
        "inline-flex max-w-full items-center gap-1.5 self-start rounded-full px-2.5 py-0.5 text-xs [&_svg]:size-3 [&_svg]:shrink-0",
        tone === "warning"
          ? "bg-warning/10 text-warning-foreground"
          : "bg-muted text-foreground/80",
      )}
    >
      {icon}
      <span className="truncate">{children}</span>
    </span>
  );
}
