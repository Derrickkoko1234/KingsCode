/**
 * The event trigger editor dialog: which KingsCode event wakes the bot, which project or chat
 * title it must happen in, and where the bot's work and results go.
 */
import type { BotEventTrigger } from "@kingscode/protocol";
import { useGT, useMessages } from "gt-react";
import { useState } from "react";

import { Button } from "../ui/button";
import {
  Dialog,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { Label } from "../ui/label";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Switch } from "../ui/switch";
import { Textarea } from "../ui/textarea";
import {
  ANY_TURN_OUTCOME_LABEL,
  EVENT_KIND_OPTIONS,
  type EventKind,
  type EventTriggerDraft,
  PULL_REQUEST_STATE_OPTIONS,
  RESULTS_TO_OPTIONS,
  RUNS_IN_OPTIONS,
  TURN_OUTCOME_OPTIONS,
  emptyEventTriggerDraft,
  eventTriggerDraftFromRecord,
  eventTriggerDraftToUpsertInput,
  optionLabel,
  validateEventTriggerDraft,
} from "./botTriggers.logic";
import { upsertBotEventTrigger } from "./useBots";

const ANY_PROJECT = "__any__";

// The outcome select needs a value for "no result in particular"; an empty string would read
// as no selection to the select.
const ANY_OUTCOME = "__any__";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function BotEventTriggerEditor({
  botId,
  trigger,
  projects,
  onOpenChange,
}: {
  readonly botId: string;
  /** The trigger to edit, or `null` to create one. */
  readonly trigger: BotEventTrigger | null;
  readonly projects: ReadonlyArray<{ readonly id: string; readonly name: string }>;
  readonly onOpenChange: (open: boolean) => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  const [draft, setDraft] = useState<EventTriggerDraft>(() =>
    trigger === null ? emptyEventTriggerDraft() : eventTriggerDraftFromRecord(trigger),
  );
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const set = (patch: Partial<EventTriggerDraft>) => setDraft({ ...draft, ...patch });

  const save = async () => {
    const problem = validateEventTriggerDraft(draft);
    if (problem !== null) {
      setError(problem);
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await upsertBotEventTrigger(
        eventTriggerDraftToUpsertInput(botId, draft, trigger?.automation.id),
      );
      onOpenChange(false);
    } catch (cause) {
      setError(errorText(cause));
      setSaving(false);
    }
  };

  return (
    <Dialog open onOpenChange={onOpenChange}>
      <DialogPopup>
        <DialogHeader>
          <DialogTitle>
            {trigger === null ? gt("Add event trigger") : gt("Edit event trigger")}
          </DialogTitle>
        </DialogHeader>
        <DialogPanel className="space-y-4">
          <div className="grid gap-1.5">
            <Label htmlFor="bot-event-name">{gt("Name")}</Label>
            <Input
              id="bot-event-name"
              value={draft.name}
              placeholder={gt("e.g. Review failed turns")}
              autoComplete="off"
              onChange={(event) => set({ name: event.target.value })}
            />
          </div>

          <div className="grid gap-1.5">
            <Label htmlFor="bot-event-kind">{gt("When")}</Label>
            <Select
              value={draft.event}
              onValueChange={(value) => set({ event: value as EventKind })}
            >
              <SelectTrigger id="bot-event-kind">
                <SelectValue>
                  {(value: string) => optionLabel(EVENT_KIND_OPTIONS, value, messages)}
                </SelectValue>
              </SelectTrigger>
              <SelectPopup alignItemWithTrigger={false}>
                {EVENT_KIND_OPTIONS.map((option) => (
                  <SelectItem key={option.value} value={option.value}>
                    {messages(option.label)}
                  </SelectItem>
                ))}
              </SelectPopup>
            </Select>
          </div>

          {draft.event === "turn_ended" ? (
            <div className="grid gap-1.5">
              <Label htmlFor="bot-event-outcome">{gt("Reply result")}</Label>
              <Select
                value={draft.turnOutcome === "" ? ANY_OUTCOME : draft.turnOutcome}
                onValueChange={(value) =>
                  set({
                    turnOutcome:
                      value === ANY_OUTCOME ? "" : (value as EventTriggerDraft["turnOutcome"]),
                  })
                }
              >
                <SelectTrigger id="bot-event-outcome" size="sm">
                  <SelectValue>
                    {(value: string) =>
                      value === ANY_OUTCOME
                        ? messages(ANY_TURN_OUTCOME_LABEL)
                        : optionLabel(TURN_OUTCOME_OPTIONS, value, messages)
                    }
                  </SelectValue>
                </SelectTrigger>
                <SelectPopup alignItemWithTrigger={false}>
                  <SelectItem value={ANY_OUTCOME}>{messages(ANY_TURN_OUTCOME_LABEL)}</SelectItem>
                  {TURN_OUTCOME_OPTIONS.map((option) => (
                    <SelectItem key={option.value} value={option.value}>
                      {messages(option.label)}
                    </SelectItem>
                  ))}
                </SelectPopup>
              </Select>
            </div>
          ) : null}

          {draft.event === "pull_request" ? (
            <div className="grid gap-1.5">
              <Label htmlFor="bot-event-pull-request">{gt("Pull request change")}</Label>
              <Select
                value={draft.pullRequestState}
                onValueChange={(value) =>
                  set({ pullRequestState: value as EventTriggerDraft["pullRequestState"] })
                }
              >
                <SelectTrigger id="bot-event-pull-request" size="sm">
                  <SelectValue>
                    {(value: string) => optionLabel(PULL_REQUEST_STATE_OPTIONS, value, messages)}
                  </SelectValue>
                </SelectTrigger>
                <SelectPopup alignItemWithTrigger={false}>
                  {PULL_REQUEST_STATE_OPTIONS.map((option) => (
                    <SelectItem key={option.value} value={option.value}>
                      {messages(option.label)}
                    </SelectItem>
                  ))}
                </SelectPopup>
              </Select>
            </div>
          ) : null}

          <div className="grid gap-1.5">
            <Label htmlFor="bot-event-project">{gt("Project")}</Label>
            <Select
              value={draft.projectId ?? ANY_PROJECT}
              onValueChange={(value) =>
                set({ projectId: value === ANY_PROJECT ? null : String(value) })
              }
            >
              <SelectTrigger id="bot-event-project" size="sm">
                <SelectValue>
                  {(value: string) =>
                    value === ANY_PROJECT
                      ? gt("Any project")
                      : (projects.find((project) => project.id === value)?.name ?? value)
                  }
                </SelectValue>
              </SelectTrigger>
              <SelectPopup alignItemWithTrigger={false}>
                <SelectItem value={ANY_PROJECT}>{gt("Any project")}</SelectItem>
                {projects.map((project) => (
                  <SelectItem key={project.id} value={project.id}>
                    {project.name}
                  </SelectItem>
                ))}
              </SelectPopup>
            </Select>
          </div>

          <div className="grid gap-1.5">
            <Label htmlFor="bot-event-title-filter">{gt("Chat title contains")}</Label>
            <Input
              id="bot-event-title-filter"
              value={draft.titleContains}
              placeholder={gt("Optional")}
              onChange={(event) => set({ titleContains: event.target.value })}
            />
          </div>

          <div className="grid gap-1.5">
            <Label htmlFor="bot-event-prompt">{gt("Prompt")}</Label>
            <Textarea
              id="bot-event-prompt"
              rows={3}
              value={draft.prompt}
              placeholder={gt("What should the bot do when this happens?")}
              onChange={(event) => set({ prompt: event.target.value })}
            />
          </div>

          <div className="grid gap-3 sm:grid-cols-2">
            <div className="grid gap-1.5">
              <Label htmlFor="bot-event-runs-in">{gt("Run in")}</Label>
              <Select
                value={draft.runsIn}
                onValueChange={(value) => set({ runsIn: value as EventTriggerDraft["runsIn"] })}
              >
                <SelectTrigger id="bot-event-runs-in" size="sm">
                  <SelectValue>
                    {(value: string) => optionLabel(RUNS_IN_OPTIONS, value, messages)}
                  </SelectValue>
                </SelectTrigger>
                <SelectPopup alignItemWithTrigger={false}>
                  {RUNS_IN_OPTIONS.map((option) => (
                    <SelectItem key={option.value} value={option.value}>
                      {messages(option.label)}
                    </SelectItem>
                  ))}
                </SelectPopup>
              </Select>
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor="bot-event-results">{gt("Results")}</Label>
              <Select
                value={draft.resultsTo}
                onValueChange={(value) =>
                  set({ resultsTo: value as EventTriggerDraft["resultsTo"] })
                }
              >
                <SelectTrigger id="bot-event-results" size="sm">
                  <SelectValue>
                    {(value: string) => optionLabel(RESULTS_TO_OPTIONS, value, messages)}
                  </SelectValue>
                </SelectTrigger>
                <SelectPopup alignItemWithTrigger={false}>
                  {RESULTS_TO_OPTIONS.map((option) => (
                    <SelectItem key={option.value} value={option.value}>
                      {messages(option.label)}
                    </SelectItem>
                  ))}
                </SelectPopup>
              </Select>
            </div>
          </div>

          <label className="flex items-center gap-2">
            <Switch
              size="sm"
              checked={draft.enabled}
              onCheckedChange={(checked) => set({ enabled: Boolean(checked) })}
            />
            <span className="text-sm">{gt("On")}</span>
          </label>

          {error === null ? null : (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          )}
        </DialogPanel>
        <DialogFooter>
          <Button variant="outline" disabled={saving} onClick={() => onOpenChange(false)}>
            {gt("Cancel")}
          </Button>
          <Button disabled={saving} onClick={() => void save()}>
            {saving ? gt("Saving…") : gt("Save trigger")}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
