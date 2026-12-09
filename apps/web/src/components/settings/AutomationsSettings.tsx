/**
 * Settings → Automations: "when this happens, do that" rules the KingsCode daemon runs
 * (`automations.*`). Each automation has one trigger, an optional project and chat-title filter,
 * one or more actions, and a run history.
 */
import type {
  Automation,
  AutomationAction,
  AutomationCondition,
  AutomationListResult,
  AutomationRun,
  AutomationTrigger,
  ProjectListResult,
} from "@kingscode/protocol";
import { PlayIcon, PencilIcon, PlusIcon, Trash2Icon, XIcon, ZapIcon } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { useGT } from "gt-react";

import { isKingsCodeDaemonActive } from "@kingscode/client/daemonBootstrap";
import { getKingsCodeDaemonClient } from "../../client/webDaemonClient";
import { formatRelativeTime } from "../../timestampFormat";
import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Label } from "../ui/label";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Switch } from "../ui/switch";
import { Textarea } from "../ui/textarea";
import { SettingsPageContainer, SettingsSection } from "./settingsLayout";
import {
  type AutomationDraft,
  type DraftAction,
  type TriggerChoice,
  automationDraftFromRecord,
  draftToUpsertInput,
  emptyAutomationDraft,
  validateAutomationDraft,
} from "./automationsSettings.logic";

interface ScheduledTaskOption {
  readonly id: string;
  readonly title: string;
}

interface ProjectOption {
  readonly id: string;
  readonly name: string;
}

const ANY = "__any__";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function AutomationsSettings() {
  const gt = useGT();
  const daemonActive = isKingsCodeDaemonActive();
  const [automations, setAutomations] = useState<ReadonlyArray<Automation> | null>(null);
  const [runs, setRuns] = useState<ReadonlyArray<AutomationRun>>([]);
  const [projects, setProjects] = useState<ReadonlyArray<ProjectOption>>([]);
  const [tasks, setTasks] = useState<ReadonlyArray<ScheduledTaskOption>>([]);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState<AutomationDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [busyIds, setBusyIds] = useState<ReadonlySet<string>>(() => new Set());

  const applySnapshot = useCallback((raw: unknown) => {
    const snapshot = raw as AutomationListResult;
    setAutomations(snapshot.automations);
    setRuns(snapshot.runs);
  }, []);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- daemon topic subscription: the snapshot, then live changes
  useEffect(() => {
    if (!daemonActive) return;
    const client = getKingsCodeDaemonClient();
    let active = true;
    const load = () => {
      client
        .request<AutomationListResult>("automations.subscribe", {})
        .then((snapshot) => {
          if (active) applySnapshot(snapshot);
        })
        .catch((cause: unknown) => {
          if (active) setError(errorText(cause));
        });
      client
        .request<ProjectListResult>("project.list", {})
        .then((result) => {
          if (active) {
            setProjects(result.projects.map((project) => ({ id: project.id, name: project.name })));
          }
        })
        .catch(() => undefined);
      client
        .request<{ readonly tasks: ReadonlyArray<ScheduledTaskOption> }>(
          "scheduledTasks.subscribe",
          {},
        )
        .then((result) => {
          if (active) {
            setTasks(result.tasks.map((task) => ({ id: task.id, title: task.title })));
          }
        })
        .catch(() => undefined);
    };
    const unlisten = client.subscribeTopic("automations", (payload) => {
      if (active) applySnapshot(payload);
    });
    load();
    // A dropped socket misses changes; ask again after it reconnects.
    let dropped = false;
    const unlistenConnection =
      typeof client.onConnectionStateChange === "function"
        ? client.onConnectionStateChange((state) => {
            if (state !== "connected") {
              dropped = true;
              return;
            }
            if (!dropped) return;
            dropped = false;
            load();
          })
        : () => undefined;
    return () => {
      active = false;
      unlisten();
      unlistenConnection();
    };
  }, [daemonActive, applySnapshot]);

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

  const setEnabled = (automation: Automation, enabled: boolean) =>
    withBusy(automation.id, async () => {
      await getKingsCodeDaemonClient().request("automations.setEnabled", {
        id: automation.id,
        enabled,
      });
    });

  const runNow = (automation: Automation) =>
    withBusy(automation.id, async () => {
      await getKingsCodeDaemonClient().request("automations.runNow", { id: automation.id });
    });

  const remove = (automation: Automation) =>
    withBusy(automation.id, async () => {
      if (!window.confirm(gt('Delete the automation "{name}"?', { name: automation.name }))) {
        return;
      }
      await getKingsCodeDaemonClient().request("automations.delete", { id: automation.id });
    });

  const save = async () => {
    if (draft === null) return;
    const problem = validateAutomationDraft(draft);
    if (problem !== null) {
      setError(problem);
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await getKingsCodeDaemonClient().request("automations.upsert", draftToUpsertInput(draft));
      setDraft(null);
    } catch (cause) {
      setError(errorText(cause));
    }
    setSaving(false);
  };

  if (!daemonActive) {
    return (
      <SettingsPageContainer showScope={false}>
        <SettingsSection id="automations" title={gt("Automations")}>
          <p className="px-4 py-3 text-xs text-muted-foreground">
            {gt("Automations run in the KingsCode app.")}
          </p>
        </SettingsSection>
      </SettingsPageContainer>
    );
  }

  return (
    <SettingsPageContainer showScope={false}>
      <SettingsSection
        id="automations"
        title={gt("Automations")}
        variant="plain"
        icon={<ZapIcon className="size-4 text-muted-foreground" />}
        headerAction={
          draft === null ? (
            <Button size="sm" onClick={() => setDraft(emptyAutomationDraft())}>
              <PlusIcon className="size-3.5" />
              <span>{gt("New automation")}</span>
            </Button>
          ) : null
        }
      >
        <div className="space-y-3">
          <p className="px-1 text-xs text-muted-foreground">
            {gt(
              "Let the agent react on its own: when something happens (a chat finishes, a pull request is merged, a scheduled task runs), do something (send a message, start a new chat).",
            )}
          </p>

          {error ? (
            <div
              role="alert"
              className="rounded-xl border border-destructive/40 bg-destructive/10 px-4 py-3 text-xs text-destructive"
            >
              {error}
            </div>
          ) : null}

          {draft !== null ? (
            <AutomationEditor
              draft={draft}
              projects={projects}
              tasks={tasks}
              saving={saving}
              onChange={setDraft}
              onCancel={() => {
                setDraft(null);
                setError(null);
              }}
              onSave={() => void save()}
            />
          ) : null}

          {automations === null && error === null ? (
            <p className="px-1 text-xs text-muted-foreground">{gt("Loading automations…")}</p>
          ) : automations !== null && automations.length === 0 && draft === null ? (
            <div className="rounded-xl border border-dashed border-border px-4 py-6 text-center text-xs text-muted-foreground">
              {gt('No automations yet. Click "New automation" to make one.')}
            </div>
          ) : (
            (automations ?? []).map((automation) => (
              <AutomationCard
                key={automation.id}
                automation={automation}
                runs={runs.filter((run) => run.automationId === automation.id)}
                projects={projects}
                tasks={tasks}
                busy={busyIds.has(automation.id)}
                onToggle={(enabled) => void setEnabled(automation, enabled)}
                onRun={() => void runNow(automation)}
                onEdit={() => {
                  setError(null);
                  setDraft(automationDraftFromRecord(automation));
                }}
                onDelete={() => void remove(automation)}
              />
            ))
          )}
        </div>
      </SettingsSection>
    </SettingsPageContainer>
  );
}

// ---- One automation --------------------------------------------------------------------------

function useTriggerText() {
  const gt = useGT();
  return (trigger: AutomationTrigger, tasks: ReadonlyArray<ScheduledTaskOption>): string => {
    switch (trigger.type) {
      case "manual":
        return gt("Only when you click Run");
      case "turn_ended":
        switch (trigger.outcome) {
          case "completed":
            return gt("When a chat finishes a reply successfully");
          case "failed":
            return gt("When a chat's reply fails");
          case "interrupted":
            return gt("When a chat's reply is stopped");
          default:
            return gt("When a chat finishes a reply");
        }
      case "thread_status":
        return gt("When a chat is marked settled");
      case "scheduled_task_ran": {
        const task = tasks.find((candidate) => candidate.id === trigger.taskId);
        return task
          ? gt('When the scheduled task "{title}" finishes', { title: task.title })
          : gt("When any scheduled task finishes");
      }
      case "pull_request_state":
        switch (trigger.state) {
          case "open":
            return gt("When a pull request is opened");
          case "closed":
            return gt("When a pull request is closed without merging");
          case "any":
            return gt("When a pull request changes");
          default:
            return gt("When a pull request is merged");
        }
    }
  };
}

function useActionText() {
  const gt = useGT();
  return (action: AutomationAction): string => {
    switch (action.type) {
      case "send_prompt":
        return gt('Send to that chat: "{prompt}"', { prompt: action.prompt });
      case "launch_thread":
        return action.worktree
          ? gt('Start a new chat in a worktree: "{prompt}"', { prompt: action.prompt })
          : gt('Start a new chat: "{prompt}"', { prompt: action.prompt });
      case "create_scheduled_task":
        return gt('Create the scheduled task "{title}"', { title: action.title });
      case "notify":
        return gt('Write in the history: "{message}"', { message: action.message });
      case "run_bot":
        return gt("Wake a bot");
    }
  };
}

function AutomationCard({
  automation,
  runs,
  projects,
  tasks,
  busy,
  onToggle,
  onRun,
  onEdit,
  onDelete,
}: {
  readonly automation: Automation;
  readonly runs: ReadonlyArray<AutomationRun>;
  readonly projects: ReadonlyArray<ProjectOption>;
  readonly tasks: ReadonlyArray<ScheduledTaskOption>;
  readonly busy: boolean;
  readonly onToggle: (enabled: boolean) => void;
  readonly onRun: () => void;
  readonly onEdit: () => void;
  readonly onDelete: () => void;
}) {
  const gt = useGT();
  const triggerText = useTriggerText();
  const actionText = useActionText();
  const [showHistory, setShowHistory] = useState(false);
  const project = projects.find((candidate) => candidate.id === automation.projectId);
  const titleFilter = automation.conditions.find(
    (condition): condition is Extract<AutomationCondition, { type: "thread_title_contains" }> =>
      condition.type === "thread_title_contains",
  );
  const stoppedReason =
    automation.disabledReason === "failures"
      ? gt("Turned off after failing 5 times in a row.")
      : automation.disabledReason === "max-iterations"
        ? gt("Turned off: it reached its run limit.")
        : null;
  const lastRun = runs[0];

  return (
    <div className="rounded-xl border border-border bg-card px-4 py-3 text-xs">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-foreground">{automation.name}</span>
            <span className="rounded-full bg-muted px-2 py-0.5 text-2xs text-muted-foreground">
              {project ? project.name : gt("All projects")}
            </span>
          </div>
          <p className="text-muted-foreground">{triggerText(automation.trigger, tasks)}</p>
          {titleFilter ? (
            <p className="text-muted-foreground">
              {gt('…only if the chat\'s title contains "{text}"', { text: titleFilter.text })}
            </p>
          ) : null}
          <ul className="space-y-0.5">
            {automation.actions.map((action, index) => (
              <li key={index} className="text-foreground">
                → {actionText(action)}
              </li>
            ))}
          </ul>
          {stoppedReason ? <p className="text-warning">{stoppedReason}</p> : null}
        </div>
        <div className="flex items-center gap-2">
          <Switch
            size="sm"
            checked={automation.enabled}
            disabled={busy}
            onCheckedChange={(checked) => onToggle(Boolean(checked))}
            aria-label={gt("Turn {name} on or off", { name: automation.name })}
          />
        </div>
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
        <button
          type="button"
          className="ml-auto text-muted-foreground underline-offset-2 hover:underline"
          onClick={() => setShowHistory((open) => !open)}
        >
          {runs.length === 0
            ? gt("Never ran")
            : gt("Ran {count} times · last {when}", {
                count: automation.runCount,
                when: lastRun ? formatRelativeTime(lastRun.startedAt) : "",
              })}
        </button>
      </div>

      {showHistory && runs.length > 0 ? (
        <ul className="mt-3 space-y-1.5 border-t border-border pt-3">
          {runs.slice(0, 10).map((run) => (
            <li key={run.id} className="flex flex-wrap items-baseline gap-2">
              <span
                className={cn(
                  "rounded-full px-2 py-0.5 text-2xs font-medium",
                  run.status === "succeeded" && "bg-emerald-500/12 text-emerald-500",
                  run.status === "failed" && "bg-destructive/12 text-destructive",
                  (run.status === "running" || run.status === "pending") &&
                    "bg-muted text-muted-foreground",
                  run.status === "skipped" && "bg-muted text-muted-foreground",
                )}
              >
                {runStatusText(run.status, gt)}
              </span>
              <span className="text-muted-foreground">{formatRelativeTime(run.startedAt)}</span>
              {run.detail ? <span className="min-w-0 break-words">{run.detail}</span> : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

function runStatusText(status: AutomationRun["status"], gt: ReturnType<typeof useGT>): string {
  switch (status) {
    case "succeeded":
      return gt("Done");
    case "failed":
      return gt("Failed");
    case "running":
      return gt("Running");
    case "pending":
      return gt("Waiting");
    case "skipped":
      return gt("Skipped");
  }
}

// ---- Editor ----------------------------------------------------------------------------------

function AutomationEditor({
  draft,
  projects,
  tasks,
  saving,
  onChange,
  onCancel,
  onSave,
}: {
  readonly draft: AutomationDraft;
  readonly projects: ReadonlyArray<ProjectOption>;
  readonly tasks: ReadonlyArray<ScheduledTaskOption>;
  readonly saving: boolean;
  readonly onChange: (draft: AutomationDraft) => void;
  readonly onCancel: () => void;
  readonly onSave: () => void;
}) {
  const gt = useGT();
  const set = (patch: Partial<AutomationDraft>) => onChange({ ...draft, ...patch });
  const setAction = (index: number, patch: Partial<DraftAction>) =>
    set({
      actions: draft.actions.map((action, at) => (at === index ? { ...action, ...patch } : action)),
    });

  const triggerLabels: Record<TriggerChoice, string> = {
    turn_ended: gt("A chat finishes a reply"),
    pull_request: gt("A pull request changes"),
    scheduled_task_ran: gt("A scheduled task finishes"),
    thread_settled: gt("A chat is marked settled"),
    manual: gt("Only when I click Run"),
  };
  const outcomeLabels: Record<string, string> = {
    [ANY]: gt("Any result"),
    completed: gt("Succeeded"),
    failed: gt("Failed"),
    interrupted: gt("Was stopped"),
  };
  const prLabels: Record<string, string> = {
    merged: gt("Is merged"),
    closed: gt("Is closed without merging"),
    open: gt("Is opened"),
    any: gt("Any change"),
  };
  const actionLabels: Record<DraftAction["type"], string> = {
    send_prompt: gt("Send a message to that chat"),
    launch_thread: gt("Start a new chat"),
    notify: gt("Write a note in the history"),
  };
  const projectLabel = (id: string) =>
    id === ANY ? gt("All projects") : (projects.find((p) => p.id === id)?.name ?? id);
  const taskLabel = (id: string) =>
    id === ANY ? gt("Any scheduled task") : (tasks.find((t) => t.id === id)?.title ?? id);

  return (
    <div className="space-y-4 rounded-xl border border-primary/40 bg-card px-4 py-4 text-xs">
      <div className="space-y-1.5">
        <Label htmlFor="automation-name">{gt("Name")}</Label>
        <Input
          id="automation-name"
          value={draft.name}
          placeholder={gt("For example: Review merged pull requests")}
          onChange={(event) => set({ name: event.target.value })}
        />
      </div>

      <fieldset className="space-y-2">
        <legend className="mb-1.5 text-sm font-medium">{gt("When")}</legend>
        <Select
          value={draft.trigger}
          onValueChange={(value) => set({ trigger: value as TriggerChoice })}
        >
          <SelectTrigger size="sm" aria-label={gt("When")}>
            <SelectValue>{(value: TriggerChoice) => triggerLabels[value]}</SelectValue>
          </SelectTrigger>
          <SelectPopup alignItemWithTrigger={false}>
            {(Object.keys(triggerLabels) as TriggerChoice[]).map((choice) => (
              <SelectItem key={choice} value={choice}>
                {triggerLabels[choice]}
              </SelectItem>
            ))}
          </SelectPopup>
        </Select>

        {draft.trigger === "turn_ended" ? (
          <Select
            value={draft.outcome ?? ANY}
            onValueChange={(value) => set({ outcome: value === ANY ? null : String(value) })}
          >
            <SelectTrigger size="sm" aria-label={gt("Reply result")}>
              <SelectValue>{(value: string) => outcomeLabels[value]}</SelectValue>
            </SelectTrigger>
            <SelectPopup alignItemWithTrigger={false}>
              {Object.keys(outcomeLabels).map((value) => (
                <SelectItem key={value} value={value}>
                  {outcomeLabels[value]}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        ) : null}

        {draft.trigger === "pull_request" ? (
          <Select value={draft.prState} onValueChange={(value) => set({ prState: String(value) })}>
            <SelectTrigger size="sm" aria-label={gt("Pull request change")}>
              <SelectValue>{(value: string) => prLabels[value]}</SelectValue>
            </SelectTrigger>
            <SelectPopup alignItemWithTrigger={false}>
              {Object.keys(prLabels).map((value) => (
                <SelectItem key={value} value={value}>
                  {prLabels[value]}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        ) : null}

        {draft.trigger === "scheduled_task_ran" ? (
          <Select
            value={draft.taskId ?? ANY}
            onValueChange={(value) => set({ taskId: value === ANY ? null : String(value) })}
          >
            <SelectTrigger size="sm" aria-label={gt("Scheduled task")}>
              <SelectValue>{(value: string) => taskLabel(value)}</SelectValue>
            </SelectTrigger>
            <SelectPopup alignItemWithTrigger={false}>
              <SelectItem value={ANY}>{taskLabel(ANY)}</SelectItem>
              {tasks.map((task) => (
                <SelectItem key={task.id} value={task.id}>
                  {task.title}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        ) : null}

        {draft.trigger === "pull_request" ? (
          <p className="text-muted-foreground">
            {gt(
              "Checked every two minutes for chats active in the last two weeks. Needs the GitHub CLI (gh) signed in.",
            )}
          </p>
        ) : null}
      </fieldset>

      {draft.trigger !== "manual" ? (
        <fieldset className="space-y-2">
          <legend className="mb-1.5 text-sm font-medium">{gt("Only if")}</legend>
          <Select
            value={draft.projectId ?? ANY}
            onValueChange={(value) => set({ projectId: value === ANY ? null : String(value) })}
          >
            <SelectTrigger size="sm" aria-label={gt("Project")}>
              <SelectValue>{(value: string) => projectLabel(value)}</SelectValue>
            </SelectTrigger>
            <SelectPopup alignItemWithTrigger={false}>
              <SelectItem value={ANY}>{projectLabel(ANY)}</SelectItem>
              {projects.map((project) => (
                <SelectItem key={project.id} value={project.id}>
                  {project.name}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
          <Input
            value={draft.titleContains}
            placeholder={gt("…and the chat's title contains (optional)")}
            aria-label={gt("Chat title contains")}
            onChange={(event) => set({ titleContains: event.target.value })}
          />
        </fieldset>
      ) : null}

      <fieldset className="space-y-3">
        <legend className="mb-1.5 text-sm font-medium">{gt("Then")}</legend>
        {draft.actions.map((action, index) => (
          <div key={index} className="space-y-2 rounded-lg border border-border px-3 py-3">
            <div className="flex items-center gap-2">
              <Select
                value={action.type}
                onValueChange={(value) => setAction(index, { type: value as DraftAction["type"] })}
              >
                <SelectTrigger size="sm" aria-label={gt("Action")}>
                  <SelectValue>{(value: DraftAction["type"]) => actionLabels[value]}</SelectValue>
                </SelectTrigger>
                <SelectPopup alignItemWithTrigger={false}>
                  {(Object.keys(actionLabels) as DraftAction["type"][]).map((type) => (
                    <SelectItem key={type} value={type}>
                      {actionLabels[type]}
                    </SelectItem>
                  ))}
                </SelectPopup>
              </Select>
              {draft.actions.length > 1 ? (
                <Button
                  size="icon-xs"
                  variant="ghost"
                  aria-label={gt("Remove this action")}
                  onClick={() => set({ actions: draft.actions.filter((_, at) => at !== index) })}
                >
                  <XIcon className="size-3.5" />
                </Button>
              ) : null}
            </div>
            <Textarea
              value={action.text}
              rows={3}
              placeholder={
                action.type === "notify"
                  ? gt("The note to write")
                  : gt("What to tell the agent, for example: Write release notes for this change")
              }
              aria-label={gt("Message")}
              onChange={(event) => setAction(index, { text: event.target.value })}
            />
            {action.type === "send_prompt" && draft.trigger === "manual" ? (
              <p className="text-warning">
                {gt(
                  'A manual run has no chat to send to. Use "Start a new chat" instead, or pick another trigger.',
                )}
              </p>
            ) : null}
            {action.type === "launch_thread" ? (
              <label className="flex items-center gap-2">
                <Switch
                  size="sm"
                  checked={action.worktree}
                  onCheckedChange={(checked) => setAction(index, { worktree: Boolean(checked) })}
                />
                <span>{gt("In its own worktree")}</span>
              </label>
            ) : null}
          </div>
        ))}
        <Button
          size="xs"
          variant="outline"
          onClick={() =>
            set({
              actions: [...draft.actions, { type: "launch_thread", text: "", worktree: false }],
            })
          }
        >
          <PlusIcon className="size-3" />
          <span>{gt("Add another action")}</span>
        </Button>
      </fieldset>

      <fieldset className="space-y-2">
        <legend className="mb-1.5 text-sm font-medium">{gt("Limits")}</legend>
        <div className="flex items-center gap-2">
          <Label htmlFor="automation-max-runs" className="shrink-0">
            {gt("Stop after this many runs (optional)")}
          </Label>
          <Input
            id="automation-max-runs"
            type="number"
            min={1}
            className="w-24"
            value={draft.maxRuns}
            onChange={(event) => set({ maxRuns: event.target.value })}
          />
        </div>
        <p className="text-muted-foreground">
          {gt(
            "An automation turns itself off after 5 failures in a row, or if it runs more than 30 times in an hour.",
          )}
        </p>
      </fieldset>

      <div className="flex items-center justify-between gap-2 border-t border-border pt-3">
        <label className="flex items-center gap-2">
          <Switch
            size="sm"
            checked={draft.enabled}
            onCheckedChange={(checked) => set({ enabled: Boolean(checked) })}
          />
          <span>{gt("On")}</span>
        </label>
        <div className="flex gap-2">
          <Button size="sm" variant="outline" onClick={onCancel} disabled={saving}>
            {gt("Cancel")}
          </Button>
          <Button size="sm" onClick={onSave} disabled={saving}>
            {saving ? gt("Saving…") : gt("Save automation")}
          </Button>
        </div>
      </div>
    </div>
  );
}
