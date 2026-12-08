/**
 * A bot as a three-node circuit: what wakes it, the bot and the model it thinks with, and where
 * its work goes. The demo mode explains bots on the empty home with a made-up release checker;
 * the live mode shows a real bot's triggers, model and notifications, each node opening the
 * Setup section that changes it, with pulses running down the wires while the bot works.
 */
import type { Bot } from "@kingscode/protocol";
import { useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import {
  BellRingIcon,
  BrainIcon,
  CalendarClockIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  GitMergeIcon,
  SendIcon,
  ZapIcon,
} from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "../../lib/utils";
import { BotAvatar } from "./BotAvatar";
import { useBotModelChoices } from "./BotModelPicker";
import { type BotMood, resolveBotAvatar } from "./botAvatar.logic";
import {
  type BotSummary,
  modelSelectionLabel,
  selectionEffort,
  wakeDescriptions,
} from "./botStatus.logic";

/** How many triggers the live trigger node lists before "+N more". */
const SHOWN_WAKES = 2;

/** The demo's bot: a green terminal that checks each merge and stays quiet when all is well. */
const DEMO_AVATAR = { style: "terminal", color: "#22c55e", seed: 42 } as const;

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
        <PipelineNode kicker={gt("trigger")} icon={<ZapIcon />}>
          <Chip icon={<GitMergeIcon />}>{gt("PR merged")}</Chip>
          <Chip icon={<CalendarClockIcon />}>{gt("09:00 · weekdays")}</Chip>
        </PipelineNode>
      }
      brain={
        <PipelineNode kicker={gt("bot")} icon={<BrainIcon />} centered>
          <BotAvatar avatar={DEMO_AVATAR} size="md" mood="working" interactive />
          <span className="text-sm font-medium text-foreground">{gt("Release checker")}</span>
          <span className="font-mono text-2xs text-muted-foreground">
            {gt("reads the diff · runs checks")}
          </span>
        </PipelineNode>
      }
      output={
        <PipelineNode kicker={gt("output")} icon={<SendIcon />}>
          <Chip icon={<CheckIcon />}>{gt("Silent if OK")}</Chip>
          <Chip icon={<BellRingIcon />} tone="warning">
            {gt("Alerts if broken")}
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
  const effort = selectionEffort(bot.modelSelection);
  const backups = bot.fallback.models.map((model) => modelSelectionLabel(model, namer));
  const color = resolveBotAvatar(bot.avatar, bot.id).color;
  const active = mood === "working" || mood === "backup" || mood === "waking";
  const openSetup = (section: string) =>
    void navigate({ to: "/bots", search: { bot: bot.id, tab: "setup", section } });
  const notifications = bot.notifications;
  const outputs = [
    notifications.taskComplete ? gt("Notifies when done") : null,
    notifications.needsYou ? gt("Asks when it needs you") : null,
    notifications.couldNotFinish ? gt("Alerts if it fails") : null,
  ].filter((line) => line !== null);

  return (
    <PipelineFrame
      label={gt("How {bot} works", { bot: bot.name })}
      color={color}
      active={active}
      trigger={
        <PipelineNode
          kicker={gt("trigger")}
          icon={<ZapIcon />}
          onClick={() => openSetup("schedule")}
          actionLabel={gt("Change when it works")}
        >
          {wakes.length === 0 ? (
            <>
              <Chip icon={<CalendarClockIcon />}>{gt("Run now only")}</Chip>
              <span className="text-2xs text-muted-foreground">{gt("Set a schedule")}</span>
            </>
          ) : (
            <>
              {wakes.slice(0, SHOWN_WAKES).map((wake, index) => (
                <Chip key={index} icon={<CalendarClockIcon />}>
                  {wake}
                </Chip>
              ))}
              {wakes.length > SHOWN_WAKES ? (
                <span className="text-2xs text-muted-foreground">
                  {gt("+{count} more", { count: wakes.length - SHOWN_WAKES })}
                </span>
              ) : null}
            </>
          )}
        </PipelineNode>
      }
      brain={
        <PipelineNode
          kicker={gt("bot")}
          icon={<BrainIcon />}
          onClick={() => openSetup("brain")}
          actionLabel={gt("Change its model")}
          centered
        >
          <BotAvatar avatar={bot.avatar} avatarKey={bot.id} size="md" mood={mood} interactive />
          <span className="max-w-full truncate text-sm font-medium text-foreground">
            {modelSelectionLabel(bot.modelSelection, namer)}
          </span>
          <span className="font-mono text-2xs text-muted-foreground">
            {[
              effort === null ? null : gt("{level} reasoning", { level: effort }),
              bot.projectIds.length === 0
                ? gt("All projects")
                : gt("{count, plural, one {# project} other {# projects}}", {
                    count: bot.projectIds.length,
                  }),
            ]
              .filter((part) => part !== null)
              .join(" · ")}
          </span>
          <span
            className={cn(
              "max-w-full truncate text-2xs",
              backups.length === 0 ? "text-warning-foreground" : "text-muted-foreground",
            )}
          >
            {backups.length === 0
              ? gt("No backup model")
              : gt("Backup: {models}", { models: backups.join(" → ") })}
          </span>
        </PipelineNode>
      }
      output={
        <PipelineNode
          kicker={gt("output")}
          icon={<SendIcon />}
          onClick={() => openSetup("notifications")}
          actionLabel={gt("Change its notifications")}
        >
          {outputs.length === 0 ? (
            <Chip icon={<CheckIcon />}>{gt("Quiet · results stay in its chat")}</Chip>
          ) : (
            outputs.map((line) => (
              <Chip key={line} icon={<BellRingIcon />}>
                {line}
              </Chip>
            ))
          )}
          <span className="text-2xs text-muted-foreground">
            {notifications.native ? gt("Desktop notifications") : gt("In-app only")}
            {notifications.sound ? ` · ${gt("with sound")}` : ""}
          </span>
        </PipelineNode>
      }
    />
  );
}

/** The three nodes in a row, with a pulsing wire between each pair. */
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
  /** Pulses run down the wires; otherwise they only show on hover. */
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
  /** Offsets the second wire so a pulse seems to pass through the bot. */
  readonly delaySeconds: number;
}) {
  return (
    <div aria-hidden="true" className="flex items-center justify-center sm:w-14 sm:shrink-0">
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
  /** The node's role in lowercase monospace: trigger, brain or output. */
  readonly kicker: string;
  readonly icon: ReactNode;
  /** Makes the node a button, such as one opening the Setup section it summarizes. */
  readonly onClick?: () => void;
  /** What clicking does, for the tooltip and screen readers. */
  readonly actionLabel?: string;
  readonly centered?: boolean;
  readonly children: ReactNode;
}) {
  const className = cn(
    "flex min-w-0 flex-1 flex-col gap-1.5 rounded-xl border bg-card p-3 text-left",
    centered && "items-center text-center",
    onClick !== undefined &&
      "transition-colors hover:border-foreground/20 hover:bg-accent/30 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
  );
  const content = (
    <>
      <span
        className={cn(
          "flex items-center gap-1 font-mono text-2xs uppercase tracking-wider text-muted-foreground [&_svg]:size-3",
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
        "inline-flex max-w-full items-center gap-1 self-start rounded-md px-1.5 py-0.5 font-mono text-2xs [&_svg]:size-3 [&_svg]:shrink-0",
        tone === "warning"
          ? "bg-warning/10 text-warning-foreground"
          : "bg-muted text-muted-foreground",
      )}
    >
      {icon}
      <span className="truncate">{children}</span>
    </span>
  );
}
