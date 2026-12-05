/**
 * The schedule editor dialog: a title and prompt, when the schedule fires, and where the bot's
 * work and results go.
 */
import type { BotSchedule } from "@kingscode/protocol";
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
import { Toggle, ToggleGroup } from "../ui/toggle-group";
import {
  INTERVAL_UNIT_OPTIONS,
  RESULTS_TO_OPTIONS,
  RUNS_IN_OPTIONS,
  SCHEDULE_KIND_OPTIONS,
  type ScheduleDraft,
  type ScheduleKind,
  WEEKDAYS,
  emptyScheduleDraft,
  optionLabel,
  scheduleDraftFromRecord,
  scheduleDraftToUpsertInput,
  validateScheduleDraft,
  weekdayName,
} from "./botTriggers.logic";
import { upsertBotSchedule } from "./useBots";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function BotScheduleEditor({
  botId,
  schedule,
  onOpenChange,
}: {
  readonly botId: string;
  /** The schedule to edit, or `null` to create one. */
  readonly schedule: BotSchedule | null;
  readonly onOpenChange: (open: boolean) => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  const [draft, setDraft] = useState<ScheduleDraft>(() =>
    schedule === null ? emptyScheduleDraft() : scheduleDraftFromRecord(schedule),
  );
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const set = (patch: Partial<ScheduleDraft>) => setDraft({ ...draft, ...patch });

  const save = async () => {
    const problem = validateScheduleDraft(draft, Date.now());
    if (problem !== null) {
      setError(problem);
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await upsertBotSchedule(scheduleDraftToUpsertInput(botId, draft, schedule?.task.id));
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
          <DialogTitle>{schedule === null ? gt("Add schedule") : gt("Edit schedule")}</DialogTitle>
        </DialogHeader>
        <DialogPanel className="space-y-4">
          <div className="grid gap-1.5">
            <Label htmlFor="bot-schedule-title">{gt("Title")}</Label>
            <Input
              id="bot-schedule-title"
              value={draft.title}
              placeholder={gt("e.g. Morning brief")}
              autoComplete="off"
              onChange={(event) => set({ title: event.target.value })}
            />
          </div>

          <div className="grid gap-1.5">
            <Label htmlFor="bot-schedule-kind">{gt("When")}</Label>
            <Select
              value={draft.kind}
              onValueChange={(value) => set({ kind: value as ScheduleKind })}
            >
              <SelectTrigger id="bot-schedule-kind">
                <SelectValue>
                  {(value: string) => optionLabel(SCHEDULE_KIND_OPTIONS, value, messages)}
                </SelectValue>
              </SelectTrigger>
              <SelectPopup alignItemWithTrigger={false}>
                {SCHEDULE_KIND_OPTIONS.map((option) => (
                  <SelectItem key={option.value} value={option.value}>
                    {messages(option.label)}
                  </SelectItem>
                ))}
              </SelectPopup>
            </Select>
          </div>

          {draft.kind === "interval" ? (
            <div className="grid gap-1.5">
              <Label htmlFor="bot-schedule-interval">{gt("How often")}</Label>
              <div className="flex items-center gap-2">
                <Input
                  id="bot-schedule-interval"
                  type="number"
                  min={1}
                  step={1}
                  className="w-24"
                  value={draft.intervalCount}
                  onChange={(event) => set({ intervalCount: event.target.value })}
                />
                <Select
                  value={draft.intervalUnit}
                  onValueChange={(value) =>
                    set({ intervalUnit: value as ScheduleDraft["intervalUnit"] })
                  }
                >
                  <SelectTrigger size="sm" aria-label={gt("Interval unit")} className="w-32">
                    <SelectValue>
                      {(value: string) => optionLabel(INTERVAL_UNIT_OPTIONS, value, messages)}
                    </SelectValue>
                  </SelectTrigger>
                  <SelectPopup alignItemWithTrigger={false}>
                    {INTERVAL_UNIT_OPTIONS.map((option) => (
                      <SelectItem key={option.value} value={option.value}>
                        {messages(option.label)}
                      </SelectItem>
                    ))}
                  </SelectPopup>
                </Select>
              </div>
            </div>
          ) : null}

          {draft.kind === "time" ? (
            <>
              <div className="grid gap-1.5">
                <Label htmlFor="bot-schedule-time">{gt("At")}</Label>
                <Input
                  id="bot-schedule-time"
                  type="time"
                  className="w-36"
                  value={draft.timeOfDay}
                  onChange={(event) => set({ timeOfDay: event.target.value })}
                />
              </div>
              <div className="grid gap-1.5">
                <span className="text-sm font-medium">{gt("Days")}</span>
                <ToggleGroup
                  aria-label={gt("Days of the week")}
                  variant="segmented"
                  multiple
                  value={draft.weekdays.map(String)}
                  onValueChange={(next) =>
                    set({ weekdays: next.map(Number).sort((a, b) => a - b) })
                  }
                >
                  {WEEKDAYS.map((day) => (
                    <Toggle key={day} value={String(day)}>
                      {weekdayName(day)}
                    </Toggle>
                  ))}
                </ToggleGroup>
                <p className="text-xs text-muted-foreground">
                  {gt("With no day selected, it runs every day.")}
                </p>
              </div>
            </>
          ) : null}

          {draft.kind === "once" ? (
            <div className="grid gap-1.5">
              <Label htmlFor="bot-schedule-once">{gt("Date and time")}</Label>
              <Input
                id="bot-schedule-once"
                type="datetime-local"
                value={draft.onceLocal}
                onChange={(event) => set({ onceLocal: event.target.value })}
              />
            </div>
          ) : null}

          {draft.kind === "webhook" ? (
            <p className="text-xs text-muted-foreground">
              {gt("The webhook URL appears on the Triggers tab once you save.")}
            </p>
          ) : null}

          <div className="grid gap-1.5">
            <Label htmlFor="bot-schedule-prompt">{gt("Prompt")}</Label>
            <Textarea
              id="bot-schedule-prompt"
              rows={3}
              value={draft.prompt}
              placeholder={gt("What should the bot do when this fires?")}
              onChange={(event) => set({ prompt: event.target.value })}
            />
          </div>

          <div className="grid gap-3 sm:grid-cols-2">
            <div className="grid gap-1.5">
              <Label htmlFor="bot-schedule-runs-in">{gt("Run in")}</Label>
              <Select
                value={draft.runsIn}
                onValueChange={(value) => set({ runsIn: value as ScheduleDraft["runsIn"] })}
              >
                <SelectTrigger id="bot-schedule-runs-in" size="sm">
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
              <Label htmlFor="bot-schedule-results">{gt("Results")}</Label>
              <Select
                value={draft.resultsTo}
                onValueChange={(value) => set({ resultsTo: value as ScheduleDraft["resultsTo"] })}
              >
                <SelectTrigger id="bot-schedule-results" size="sm">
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
            {saving ? gt("Saving…") : gt("Save schedule")}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
