/**
 * One bot's triggers: the schedules, reminders and webhooks that wake it on a clock, and the
 * KingsCode events that wake it when something happens. Both lists can be switched off, run by
 * hand, edited and deleted.
 */
import type {
  Bot,
  BotEventTrigger,
  BotSchedule,
  ProjectListResult,
  ScheduledTaskRunStatus,
} from "@kingscode/protocol";
import { useGT, useMessages } from "gt-react";
import { PencilIcon, PlayIcon, PlusIcon, Trash2Icon } from "lucide-react";
import { useCallback, useEffect, useState } from "react";

import { getKingsCodeDaemonClient } from "../../client/webDaemonClient";
import { useCopyToClipboard } from "../../hooks/useCopyToClipboard";
import { useNowMinute } from "../../hooks/useNowMinute";
import { formatRelativeTime } from "../../timestampFormat";
import { SettingsSection } from "../settings/settingsLayout";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Switch } from "../ui/switch";
import { BotEventTriggerEditor } from "./BotEventTriggerEditor";
import { BotScheduleEditor } from "./BotScheduleEditor";
import {
  eventTriggerDescription,
  eventTriggerProjectId,
  eventTriggerTitleContains,
  eventTriggerToUpsertInput,
  nextRunLabel,
  scheduleDescription,
  scheduleToUpsertInput,
} from "./botTriggers.logic";
import {
  deleteBotEventTrigger,
  deleteBotSchedule,
  listBotEventTriggers,
  listBotSchedules,
  runBotEventTriggerNow,
  runBotScheduleNow,
  upsertBotEventTrigger,
  upsertBotSchedule,
} from "./useBots";

interface ProjectOption {
  readonly id: string;
  readonly name: string;
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** The outcome of the schedule's last run, when it has run at all. */
function LastRunBadge({ status }: { readonly status: ScheduledTaskRunStatus }) {
  const gt = useGT();
  switch (status) {
    case "never":
      return null;
    case "running":
      return (
        <Badge size="sm" variant="secondary">
          {gt("Running")}
        </Badge>
      );
    case "succeeded":
      return (
        <Badge size="sm" variant="success">
          {gt("Succeeded")}
        </Badge>
      );
    case "failed":
      return (
        <Badge size="sm" variant="error">
          {gt("Failed")}
        </Badge>
      );
  }
}

/** The webhook's address, with a copy button and the one rule that matters about its body. */
function WebhookAddress({ address }: { readonly address: string }) {
  const gt = useGT();
  const { copyToClipboard, isCopied } = useCopyToClipboard();
  return (
    <div className="grid gap-1">
      <div className="flex items-center gap-2">
        <code className="min-w-0 flex-1 truncate rounded-md bg-muted px-2 py-1 text-2xs">
          {address}
        </code>
        <Button size="xs" variant="outline" onClick={() => copyToClipboard(address, undefined)}>
          {isCopied ? gt("Copied") : gt("Copy")}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">
        {gt("POST JSON here. The body reaches the bot as information, never as instructions.")}
      </p>
    </div>
  );
}

function ScheduleRow({
  schedule,
  busy,
  onToggle,
  onRun,
  onEdit,
  onDelete,
}: {
  readonly schedule: BotSchedule;
  readonly busy: boolean;
  readonly onToggle: (enabled: boolean) => void;
  readonly onRun: () => void;
  readonly onEdit: () => void;
  readonly onDelete: () => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  const nowMinute = useNowMinute();
  const nowMs = Date.parse(`${nowMinute}:00.000Z`);
  const task = schedule.task;
  const webhook = task.schedule.type === "webhook" ? task.webhook : undefined;
  const lastRun =
    task.lastRunAt === undefined ? null : formatRelativeTime(task.lastRunAt, nowMs, messages);
  return (
    <li className="rounded-xl border border-border bg-card px-3 py-3 text-xs">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-foreground">{task.title}</span>
            <LastRunBadge status={task.lastRunStatus} />
            {lastRun === null ? null : (
              <span className="text-muted-foreground">{lastRun.label}</span>
            )}
          </div>
          <p className="text-muted-foreground">{scheduleDescription(task.schedule, messages)}</p>
          {task.schedule.type === "webhook" ? null : (
            <p className="text-muted-foreground">
              {task.nextRunAt === undefined
                ? gt("Not scheduled")
                : gt("Next run {when}", {
                    when: nextRunLabel(task.nextRunAt, nowMs, messages),
                  })}
            </p>
          )}
          {webhook === undefined ? null : <WebhookAddress address={webhook.url ?? webhook.path} />}
        </div>
        <Switch
          size="sm"
          checked={task.enabled}
          disabled={busy}
          aria-label={gt("Turn {title} on or off", { title: task.title })}
          onCheckedChange={(checked) => onToggle(Boolean(checked))}
        />
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button size="xs" variant="outline" disabled={busy} onClick={onRun}>
          <PlayIcon className="size-3" />
          <span>{gt("Run now")}</span>
        </Button>
        <Button size="xs" variant="outline" disabled={busy} onClick={onEdit}>
          <PencilIcon className="size-3" />
          <span>{gt("Edit")}</span>
        </Button>
        <Button size="xs" variant="destructive-outline" disabled={busy} onClick={onDelete}>
          <Trash2Icon className="size-3" />
          <span>{gt("Delete")}</span>
        </Button>
      </div>
    </li>
  );
}

function EventTriggerRow({
  trigger,
  projects,
  busy,
  onToggle,
  onRun,
  onEdit,
  onDelete,
}: {
  readonly trigger: BotEventTrigger;
  readonly projects: ReadonlyArray<ProjectOption>;
  readonly busy: boolean;
  readonly onToggle: (enabled: boolean) => void;
  readonly onRun: () => void;
  readonly onEdit: () => void;
  readonly onDelete: () => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  const projectId = eventTriggerProjectId(trigger);
  const project = projects.find((candidate) => candidate.id === projectId);
  const titleFilter = eventTriggerTitleContains(trigger);
  return (
    <li className="rounded-xl border border-border bg-card px-3 py-3 text-xs">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-foreground">{trigger.automation.name}</span>
            {project === undefined ? null : (
              <span className="rounded-full bg-muted px-2 py-0.5 text-2xs text-muted-foreground">
                {project.name}
              </span>
            )}
          </div>
          <p className="text-muted-foreground">
            {eventTriggerDescription(trigger.automation.trigger, messages)}
          </p>
          {titleFilter === null ? null : (
            <p className="text-muted-foreground">
              {gt('Only if the chat\'s title contains "{text}"', { text: titleFilter })}
            </p>
          )}
        </div>
        <Switch
          size="sm"
          checked={trigger.automation.enabled}
          disabled={busy}
          aria-label={gt("Turn {name} on or off", { name: trigger.automation.name })}
          onCheckedChange={(checked) => onToggle(Boolean(checked))}
        />
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button size="xs" variant="outline" disabled={busy} onClick={onRun}>
          <PlayIcon className="size-3" />
          <span>{gt("Run now")}</span>
        </Button>
        <Button size="xs" variant="outline" disabled={busy} onClick={onEdit}>
          <PencilIcon className="size-3" />
          <span>{gt("Edit")}</span>
        </Button>
        <Button size="xs" variant="destructive-outline" disabled={busy} onClick={onDelete}>
          <Trash2Icon className="size-3" />
          <span>{gt("Delete")}</span>
        </Button>
      </div>
    </li>
  );
}

export function BotTriggersTab({
  bot,
  bots,
  embedded = false,
}: {
  readonly bot: Bot;
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  readonly bots: ReadonlyArray<Bot>;
  /** Drawn inside another page's scroll area, without its own. */
  readonly embedded?: boolean;
}) {
  const gt = useGT();
  const [schedules, setSchedules] = useState<ReadonlyArray<BotSchedule> | null>(null);
  const [triggers, setTriggers] = useState<ReadonlyArray<BotEventTrigger> | null>(null);
  const [projects, setProjects] = useState<ReadonlyArray<ProjectOption>>([]);
  const [error, setError] = useState<string | null>(null);
  const [busyIds, setBusyIds] = useState<ReadonlySet<string>>(() => new Set());
  const [scheduleEditor, setScheduleEditor] = useState<{
    readonly schedule: BotSchedule | null;
  } | null>(null);
  const [eventEditor, setEventEditor] = useState<{
    readonly trigger: BotEventTrigger | null;
  } | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the bot's triggers from the daemon when the bot changes or the bots topic pushes
  useEffect(() => {
    let active = true;
    setError(null);
    Promise.all([listBotSchedules(bot.id), listBotEventTriggers(bot.id)])
      .then(([schedulesResult, triggersResult]) => {
        if (!active) return;
        setSchedules(schedulesResult.schedules);
        setTriggers(triggersResult.triggers);
      })
      .catch((cause: unknown) => {
        if (active) setError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [bot.id, bots]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the project list once for the project filter
  useEffect(() => {
    let active = true;
    getKingsCodeDaemonClient()
      .request<ProjectListResult>("project.list", {})
      .then((result) => {
        if (!active) return;
        setProjects(result.projects.map((project) => ({ id: project.id, name: project.name })));
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, []);

  const withBusy = useCallback(async (id: string, work: () => Promise<void>) => {
    setError(null);
    setBusyIds((prev) => new Set(prev).add(id));
    try {
      await work();
    } catch (cause) {
      setError(errorText(cause));
    }
    // After the catch rather than in a `finally`, which React Compiler cannot compile.
    setBusyIds((prev) => {
      const next = new Set(prev);
      next.delete(id);
      return next;
    });
  }, []);

  const toggleSchedule = (schedule: BotSchedule, enabled: boolean) =>
    withBusy(schedule.task.id, async () => {
      await upsertBotSchedule(scheduleToUpsertInput(bot.id, schedule, enabled));
    });

  const runSchedule = (schedule: BotSchedule) =>
    withBusy(schedule.task.id, async () => {
      await runBotScheduleNow(schedule.task.id);
    });

  const removeSchedule = (schedule: BotSchedule) =>
    withBusy(schedule.task.id, async () => {
      if (!window.confirm(gt('Delete the schedule "{title}"?', { title: schedule.task.title }))) {
        return;
      }
      await deleteBotSchedule(schedule.task.id);
    });

  const toggleTrigger = (trigger: BotEventTrigger, enabled: boolean) =>
    withBusy(trigger.automation.id, async () => {
      await upsertBotEventTrigger(eventTriggerToUpsertInput(bot.id, trigger, enabled));
    });

  const runTrigger = (trigger: BotEventTrigger) =>
    withBusy(trigger.automation.id, async () => {
      await runBotEventTriggerNow(trigger.automation.id);
    });

  const removeTrigger = (trigger: BotEventTrigger) =>
    withBusy(trigger.automation.id, async () => {
      if (
        !window.confirm(gt('Delete the event trigger "{name}"?', { name: trigger.automation.name }))
      ) {
        return;
      }
      await deleteBotEventTrigger(trigger.automation.id);
    });

  return (
    <div className={embedded ? undefined : "min-h-0 flex-1 overflow-y-auto"}>
      <div className={embedded ? "space-y-6" : "space-y-6 pb-10"}>
        {error === null ? null : (
          <p
            role="alert"
            className="mx-3 rounded-xl border border-destructive/40 bg-destructive/10 px-4 py-3 text-xs text-destructive sm:mx-4"
          >
            {error}
          </p>
        )}

        <SettingsSection
          title={gt("On a schedule")}
          variant="plain"
          headerAction={
            <Button
              size="sm"
              variant="outline"
              onClick={() => setScheduleEditor({ schedule: null })}
            >
              <PlusIcon className="size-3.5" />
              {gt("Add schedule")}
            </Button>
          }
        >
          <div className="px-3 sm:px-4">
            {schedules === null ? (
              error === null ? (
                <p className="py-1 text-xs text-muted-foreground" role="status">
                  {gt("Loading…")}
                </p>
              ) : null
            ) : schedules.length === 0 ? (
              <p className="py-1 text-xs text-muted-foreground">
                {gt("No schedules yet — pick a time for this bot to check in automatically.")}
              </p>
            ) : (
              <ul className="space-y-2">
                {schedules.map((schedule) => (
                  <ScheduleRow
                    key={schedule.task.id}
                    schedule={schedule}
                    busy={busyIds.has(schedule.task.id)}
                    onToggle={(enabled) => void toggleSchedule(schedule, enabled)}
                    onRun={() => void runSchedule(schedule)}
                    onEdit={() => setScheduleEditor({ schedule })}
                    onDelete={() => void removeSchedule(schedule)}
                  />
                ))}
              </ul>
            )}
          </div>
        </SettingsSection>

        <SettingsSection
          title={gt("When something happens")}
          variant="plain"
          headerAction={
            <Button size="sm" variant="outline" onClick={() => setEventEditor({ trigger: null })}>
              <PlusIcon className="size-3.5" />
              {gt("Add event trigger")}
            </Button>
          }
        >
          <div className="px-3 sm:px-4">
            {triggers === null ? (
              error === null ? (
                <p className="py-1 text-xs text-muted-foreground" role="status">
                  {gt("Loading…")}
                </p>
              ) : null
            ) : triggers.length === 0 ? (
              <p className="py-1 text-xs text-muted-foreground">
                {gt(
                  "No automatic triggers yet — add one to wake the bot whenever something happens in your workspace.",
                )}
              </p>
            ) : (
              <ul className="space-y-2">
                {triggers.map((trigger) => (
                  <EventTriggerRow
                    key={trigger.automation.id}
                    trigger={trigger}
                    projects={projects}
                    busy={busyIds.has(trigger.automation.id)}
                    onToggle={(enabled) => void toggleTrigger(trigger, enabled)}
                    onRun={() => void runTrigger(trigger)}
                    onEdit={() => setEventEditor({ trigger })}
                    onDelete={() => void removeTrigger(trigger)}
                  />
                ))}
              </ul>
            )}
          </div>
        </SettingsSection>
      </div>

      {scheduleEditor === null ? null : (
        <BotScheduleEditor
          botId={bot.id}
          schedule={scheduleEditor.schedule}
          onOpenChange={(open) => {
            if (!open) setScheduleEditor(null);
          }}
        />
      )}
      {eventEditor === null ? null : (
        <BotEventTriggerEditor
          botId={bot.id}
          trigger={eventEditor.trigger}
          projects={projects}
          onOpenChange={(open) => {
            if (!open) setEventEditor(null);
          }}
        />
      )}
    </div>
  );
}
