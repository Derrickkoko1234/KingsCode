/**
 * Wording and form conversions for the bot Triggers tab: how a schedule or event trigger reads
 * in plain words, and how the editor drafts map onto the daemon's save shapes. Kept pure so the
 * wording and conversions can be tested without rendering.
 */
import type {
  AutomationCondition,
  AutomationTrigger,
  BotEventTrigger,
  BotEventTriggerUpsertInput,
  BotResultsTo,
  BotRunsIn,
  BotSchedule,
  BotScheduleUpsertInput,
  ScheduledTaskSchedule,
  ScheduledTaskUpsertSchedule,
} from "@kingscode/protocol";
import { msg } from "gt-react";

import { getActiveLocale, m, type MessageResolver } from "../../i18n/messages";
import { formatRelativeTime } from "../../timestampFormat";

const MINUTE_MS = 60_000;
const HOUR_MS = 3_600_000;
const DAY_MS = 86_400_000;

/** The unit an interval is entered in. */
export type IntervalUnit = "minutes" | "hours" | "days";

/** Minutes, hours or days in milliseconds. */
export function intervalUnitMs(unit: IntervalUnit): number {
  switch (unit) {
    case "minutes":
      return MINUTE_MS;
    case "hours":
      return HOUR_MS;
    case "days":
      return DAY_MS;
  }
}

/** An interval in milliseconds, rounded so fractional units still save a whole number. */
export function intervalMs(count: number, unit: IntervalUnit): number {
  return Math.round(count * intervalUnitMs(unit));
}

// ---- Schedules -------------------------------------------------------------------------------

/** The four ways a bot schedule can fire. */
export type ScheduleKind = "interval" | "time" | "once" | "webhook";

/** What the schedule editor holds while the user edits a schedule. */
export interface ScheduleDraft {
  readonly kind: ScheduleKind;
  /** Whole minutes, hours or days, as typed; validated before it is read as a number. */
  readonly intervalCount: string;
  readonly intervalUnit: IntervalUnit;
  /** Wall-clock `HH:MM`. */
  readonly timeOfDay: string;
  /** `Date#getDay` indexes, 0 = Sunday. Empty means every day. */
  readonly weekdays: ReadonlyArray<number>;
  /** A `datetime-local` value in the user's zone, `YYYY-MM-DDTHH:MM`. */
  readonly onceLocal: string;
  readonly title: string;
  readonly prompt: string;
  readonly enabled: boolean;
  readonly runsIn: BotRunsIn;
  readonly resultsTo: BotResultsTo;
}

export function emptyScheduleDraft(): ScheduleDraft {
  return {
    kind: "interval",
    intervalCount: "1",
    intervalUnit: "hours",
    timeOfDay: "09:00",
    weekdays: [],
    onceLocal: "",
    title: "",
    prompt: "",
    enabled: true,
    runsIn: "new_chat",
    resultsTo: "chat",
  };
}

/** Every day of the week as `Date#getDay` indexes, Sunday first. */
export const WEEKDAYS: ReadonlyArray<number> = [0, 1, 2, 3, 4, 5, 6];

/** A weekday's short name in the UI language. */
export function weekdayName(day: number): string {
  // 2024-01-07 was a Sunday, so `day` days after it names that weekday; UTC keeps it stable.
  return new Intl.DateTimeFormat(getActiveLocale(), {
    weekday: "short",
    timeZone: "UTC",
  }).format(new Date(Date.UTC(2024, 0, 7 + day)));
}

/** An ISO instant as the user's local date and time, or the input when it cannot be read. */
export function formatLocalDateTime(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return new Intl.DateTimeFormat(getActiveLocale(), {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date);
}

/** A `datetime-local` value as ISO 8601, or `null` when the value names no real moment. */
export function datetimeLocalToIso(value: string): string | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})$/.exec(value);
  if (!match) return null;
  const [, year, month, day, hour, minute] = match;
  const date = new Date(
    Number(year),
    Number(month) - 1,
    Number(day),
    Number(hour),
    Number(minute),
    0,
    0,
  );
  if (Number.isNaN(date.getTime())) return null;
  // Feb 30 and 25:00 roll over; a real moment keeps every part it was given.
  if (
    date.getFullYear() !== Number(year) ||
    date.getMonth() !== Number(month) - 1 ||
    date.getDate() !== Number(day) ||
    date.getHours() !== Number(hour) ||
    date.getMinutes() !== Number(minute)
  ) {
    return null;
  }
  return date.toISOString();
}

/** An ISO instant as a `datetime-local` value in the user's zone, or "" when it cannot be read. */
export function isoToDatetimeLocal(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function intervalDescription(everyMs: number, resolve: MessageResolver): string {
  if (everyMs >= DAY_MS && everyMs % DAY_MS === 0) {
    const count = everyMs / DAY_MS;
    return count === 1 ? resolve(msg("Every day")) : resolve(msg("Every {count} days", { count }));
  }
  if (everyMs >= HOUR_MS && everyMs % HOUR_MS === 0) {
    const count = everyMs / HOUR_MS;
    return count === 1
      ? resolve(msg("Every hour"))
      : resolve(msg("Every {count} hours", { count }));
  }
  const count = Math.max(1, Math.round(everyMs / MINUTE_MS));
  return count === 1
    ? resolve(msg("Every minute"))
    : resolve(msg("Every {count} minutes", { count }));
}

function weekdaysDescription(
  weekdays: ReadonlyArray<number>,
  timeOfDay: string,
  resolve: MessageResolver,
): string {
  const days = [...new Set(weekdays)].sort((a, b) => a - b);
  if (days.length === 0 || days.length === WEEKDAYS.length) {
    return resolve(msg("Every day at {time}", { time: timeOfDay }));
  }
  if (days.length === 5 && days.every((day, index) => day === index + 1)) {
    return resolve(msg("Weekdays at {time}", { time: timeOfDay }));
  }
  if (days.length === 2 && days[0] === 0 && days[1] === 6) {
    return resolve(msg("Weekends at {time}", { time: timeOfDay }));
  }
  return resolve(
    msg("{days} at {time}", { days: days.map(weekdayName).join(", "), time: timeOfDay }),
  );
}

/** How a stored schedule reads in plain words, such as "Weekdays at 09:00". */
export function scheduleDescription(
  schedule: ScheduledTaskSchedule,
  resolve: MessageResolver = m,
): string {
  switch (schedule.type) {
    case "interval":
      return intervalDescription(schedule.everyMs, resolve);
    case "fixed_time":
      return weekdaysDescription(schedule.weekdays, schedule.timeOfDay, resolve);
    case "once":
      return resolve(msg("Once on {when}", { when: formatLocalDateTime(schedule.runAt) }));
    case "webhook":
      return resolve(msg("Webhook"));
  }
}

/** How soon a schedule fires, counted up from `nowMs`, or its last run once that moment passed. */
export function nextRunLabel(
  value: string | null,
  nowMs: number,
  resolve: MessageResolver = m,
): string {
  if (value === null) return resolve(msg("Not scheduled"));
  const diffMs = new Date(value).getTime() - nowMs;
  if (!Number.isFinite(diffMs)) return resolve(msg("Not scheduled"));
  if (diffMs <= 0) {
    const relative = formatRelativeTime(value, nowMs, resolve);
    return relative === null ? resolve(msg("Not scheduled")) : relative.label;
  }
  const minutes = Math.ceil(diffMs / MINUTE_MS);
  if (minutes < 2) return resolve(msg("in under a minute"));
  if (minutes < 60) return resolve(msg("in {minutes}m", { minutes }));
  const hours = Math.round(minutes / 60);
  if (hours < 24) return resolve(msg("in {hours}h", { hours }));
  return resolve(msg("in {days}d", { days: Math.round(hours / 24) }));
}

/** The unit that reads best for an interval, so 120 minutes becomes 2 hours. */
function intervalUnitFor(everyMs: number): IntervalUnit {
  if (everyMs >= DAY_MS && everyMs % DAY_MS === 0) return "days";
  if (everyMs >= HOUR_MS && everyMs % HOUR_MS === 0) return "hours";
  return "minutes";
}

/** A stored schedule as the editor draft that changes it. */
export function scheduleDraftFromRecord(schedule: BotSchedule): ScheduleDraft {
  const base: Omit<ScheduleDraft, "kind"> = {
    intervalCount: "1",
    intervalUnit: "hours",
    timeOfDay: "09:00",
    weekdays: [],
    onceLocal: "",
    title: schedule.task.title,
    prompt: schedule.task.prompt,
    enabled: schedule.task.enabled,
    runsIn: schedule.runsIn,
    resultsTo: schedule.resultsTo,
  };
  const stored = schedule.task.schedule;
  switch (stored.type) {
    case "interval": {
      const intervalUnit = intervalUnitFor(stored.everyMs);
      return {
        ...base,
        kind: "interval",
        intervalUnit,
        intervalCount: String(
          Math.max(1, Math.round(stored.everyMs / intervalUnitMs(intervalUnit))),
        ),
      };
    }
    case "fixed_time":
      return {
        ...base,
        kind: "time",
        timeOfDay: stored.timeOfDay,
        weekdays: [...stored.weekdays].sort((a, b) => a - b),
      };
    case "once":
      return { ...base, kind: "once", onceLocal: isoToDatetimeLocal(stored.runAt) };
    case "webhook":
      return { ...base, kind: "webhook" };
  }
}

function scheduleFromDraft(draft: ScheduleDraft): ScheduledTaskUpsertSchedule {
  switch (draft.kind) {
    case "interval": {
      const count = Number(draft.intervalCount);
      const safeCount = Number.isFinite(count) && count > 0 ? count : 1;
      return { type: "interval", everyMs: intervalMs(safeCount, draft.intervalUnit) };
    }
    case "time":
      return {
        type: "fixed_time",
        timeOfDay: draft.timeOfDay,
        weekdays: [...draft.weekdays].sort((a, b) => a - b),
      };
    case "once":
      return { type: "once", runAt: datetimeLocalToIso(draft.onceLocal) ?? "" };
    case "webhook":
      return {
        type: "webhook",
        signature: null,
        maxDeliveryAgeMinutes: null,
        dedupe: null,
        filters: null,
      };
  }
}

/** The draft as a `bots.schedules.upsert` input; `id` edits one of the bot's own schedules. */
export function scheduleDraftToUpsertInput(
  botId: string,
  draft: ScheduleDraft,
  id?: string,
): BotScheduleUpsertInput {
  return {
    botId,
    ...(id === undefined ? {} : { id }),
    title: draft.title.trim(),
    prompt: draft.prompt.trim(),
    enabled: draft.enabled,
    schedule: scheduleFromDraft(draft),
    runsIn: draft.runsIn,
    resultsTo: draft.resultsTo,
  };
}

/** A stored schedule back in save shape; the webhook's optional fields reset to none. */
export function scheduledTaskScheduleToUpsertSchedule(
  schedule: ScheduledTaskSchedule,
): ScheduledTaskUpsertSchedule {
  switch (schedule.type) {
    case "interval":
      return { type: "interval", everyMs: schedule.everyMs };
    case "fixed_time":
      return {
        type: "fixed_time",
        timeOfDay: schedule.timeOfDay,
        weekdays: [...schedule.weekdays],
      };
    case "once":
      return { type: "once", runAt: schedule.runAt };
    case "webhook":
      return {
        type: "webhook",
        signature: null,
        maxDeliveryAgeMinutes: null,
        dedupe: null,
        filters: null,
      };
  }
}

/** A stored schedule as an upsert input with a new `enabled` flag, for the list's switch. */
export function scheduleToUpsertInput(
  botId: string,
  schedule: BotSchedule,
  enabled: boolean,
): BotScheduleUpsertInput {
  return {
    botId,
    id: schedule.task.id,
    title: schedule.task.title,
    prompt: schedule.task.prompt,
    enabled,
    schedule: scheduledTaskScheduleToUpsertSchedule(schedule.task.schedule),
    runsIn: schedule.runsIn,
    resultsTo: schedule.resultsTo,
  };
}

const TIME_OF_DAY = /^([01]\d|2[0-3]):[0-5]\d$/;

/** Why a schedule draft cannot be saved, or `null` when it can. */
export function validateScheduleDraft(
  draft: ScheduleDraft,
  nowMs: number = Date.now(),
): string | null {
  if (draft.title.trim().length === 0) return m(msg("Give the schedule a title."));
  if (draft.prompt.trim().length === 0) {
    return m(msg("Tell the bot what to do when this fires."));
  }
  switch (draft.kind) {
    case "interval": {
      const count = Number(draft.intervalCount);
      if (!Number.isFinite(count) || count <= 0) {
        return m(msg("Enter how often this should run."));
      }
      if (intervalMs(count, draft.intervalUnit) < MINUTE_MS) {
        return m(msg("The interval must be at least a minute."));
      }
      return null;
    }
    case "time":
      return TIME_OF_DAY.test(draft.timeOfDay) ? null : m(msg("Pick a time of day, like 09:00."));
    case "once": {
      const iso = datetimeLocalToIso(draft.onceLocal);
      if (iso === null) return m(msg("Pick a date and time."));
      if (Date.parse(iso) <= nowMs) return m(msg("Pick a time in the future."));
      return null;
    }
    case "webhook":
      return null;
  }
}

// ---- Event triggers --------------------------------------------------------------------------

/** The KingsCode events a bot can watch. */
export type EventKind = "turn_ended" | "thread_settled" | "pull_request" | "scheduled_task_ran";

/** Which turn result wakes the bot; empty means any. */
export type TurnOutcome = "" | "completed" | "failed" | "interrupted";

/** Which pull request change wakes the bot. */
export type PullRequestState = "merged" | "closed" | "open" | "any";

/** What the event trigger editor holds while the user edits a trigger. */
export interface EventTriggerDraft {
  readonly name: string;
  readonly enabled: boolean;
  readonly event: EventKind;
  readonly turnOutcome: TurnOutcome;
  readonly pullRequestState: PullRequestState;
  /** The project the event must happen in, or `null` for any. */
  readonly projectId: string | null;
  readonly titleContains: string;
  readonly prompt: string;
  readonly runsIn: BotRunsIn;
  readonly resultsTo: BotResultsTo;
}

export function emptyEventTriggerDraft(): EventTriggerDraft {
  return {
    name: "",
    enabled: true,
    event: "turn_ended",
    turnOutcome: "",
    pullRequestState: "merged",
    projectId: null,
    titleContains: "",
    prompt: "",
    runsIn: "new_chat",
    resultsTo: "chat",
  };
}

function isTurnOutcome(value: string | null): value is Exclude<TurnOutcome, ""> {
  return value === "completed" || value === "failed" || value === "interrupted";
}

function isPullRequestState(value: string | null): value is PullRequestState {
  return value === "merged" || value === "closed" || value === "open" || value === "any";
}

function conditionProjectId(conditions: ReadonlyArray<AutomationCondition>): string | null {
  for (const condition of conditions) {
    if (condition.type === "project_is") return condition.projectId;
  }
  return null;
}

function conditionTitleContains(conditions: ReadonlyArray<AutomationCondition>): string {
  for (const condition of conditions) {
    if (condition.type === "thread_title_contains") return condition.text;
  }
  return "";
}

/** The project a stored event trigger requires, if it requires one. */
export function eventTriggerProjectId(trigger: BotEventTrigger): string | null {
  return conditionProjectId(trigger.automation.conditions);
}

/** The chat-title filter a stored event trigger requires, if it requires one. */
export function eventTriggerTitleContains(trigger: BotEventTrigger): string | null {
  const text = conditionTitleContains(trigger.automation.conditions);
  return text.length === 0 ? null : text;
}

/** A stored event trigger as the editor draft that changes it. */
export function eventTriggerDraftFromRecord(trigger: BotEventTrigger): EventTriggerDraft {
  const base: Omit<EventTriggerDraft, "event" | "turnOutcome" | "pullRequestState"> = {
    name: trigger.automation.name,
    enabled: trigger.automation.enabled,
    projectId: eventTriggerProjectId(trigger),
    titleContains: conditionTitleContains(trigger.automation.conditions),
    prompt: trigger.prompt,
    runsIn: trigger.runsIn,
    resultsTo: trigger.resultsTo,
  };
  const stored = trigger.automation.trigger;
  switch (stored.type) {
    case "turn_ended":
      return {
        ...base,
        event: "turn_ended",
        turnOutcome: isTurnOutcome(stored.outcome) ? stored.outcome : "",
        pullRequestState: "merged",
      };
    case "thread_status":
      return {
        ...base,
        event: "thread_settled",
        turnOutcome: "",
        pullRequestState: "merged",
      };
    case "pull_request_state":
      return {
        ...base,
        event: "pull_request",
        turnOutcome: "",
        pullRequestState: isPullRequestState(stored.state) ? stored.state : "merged",
      };
    case "scheduled_task_ran":
      return {
        ...base,
        event: "scheduled_task_ran",
        turnOutcome: "",
        pullRequestState: "merged",
      };
    case "manual":
      // A bot trigger is never manual; showing it as a turn lets the editor save it again.
      return { ...base, event: "turn_ended", turnOutcome: "", pullRequestState: "merged" };
  }
}

function triggerFromDraft(draft: EventTriggerDraft): AutomationTrigger {
  switch (draft.event) {
    case "turn_ended":
      return {
        type: "turn_ended",
        outcome: draft.turnOutcome === "" ? null : draft.turnOutcome,
      };
    case "thread_settled":
      return { type: "thread_status", status: "settled" };
    case "pull_request":
      return { type: "pull_request_state", state: draft.pullRequestState };
    case "scheduled_task_ran":
      return { type: "scheduled_task_ran", taskId: null };
  }
}

/** The draft as a `bots.eventTriggers.upsert` input; `id` edits one of the bot's own triggers. */
export function eventTriggerDraftToUpsertInput(
  botId: string,
  draft: EventTriggerDraft,
  id?: string,
): BotEventTriggerUpsertInput {
  const conditions: AutomationCondition[] = [];
  if (draft.projectId !== null) {
    conditions.push({ type: "project_is", projectId: draft.projectId });
  }
  const titleContains = draft.titleContains.trim();
  if (titleContains.length > 0) {
    conditions.push({ type: "thread_title_contains", text: titleContains });
  }
  return {
    botId,
    ...(id === undefined ? {} : { id }),
    name: draft.name.trim(),
    enabled: draft.enabled,
    trigger: triggerFromDraft(draft),
    conditions,
    prompt: draft.prompt.trim(),
    runsIn: draft.runsIn,
    resultsTo: draft.resultsTo,
  };
}

/** A stored event trigger as an upsert input with a new `enabled` flag, for the list's switch. */
export function eventTriggerToUpsertInput(
  botId: string,
  trigger: BotEventTrigger,
  enabled: boolean,
): BotEventTriggerUpsertInput {
  return {
    botId,
    id: trigger.automation.id,
    name: trigger.automation.name,
    enabled,
    trigger: trigger.automation.trigger,
    conditions: trigger.automation.conditions,
    prompt: trigger.prompt,
    runsIn: trigger.runsIn,
    resultsTo: trigger.resultsTo,
  };
}

/** How a stored event trigger reads in plain words, such as "When a chat's turn fails". */
export function eventTriggerDescription(
  trigger: AutomationTrigger,
  resolve: MessageResolver = m,
): string {
  switch (trigger.type) {
    case "turn_ended":
      switch (trigger.outcome) {
        case "completed":
          return resolve(msg("When a chat's turn succeeds"));
        case "failed":
          return resolve(msg("When a chat's turn fails"));
        case "interrupted":
          return resolve(msg("When a chat's turn is stopped"));
        default:
          return resolve(msg("When a chat's turn ends"));
      }
    case "thread_status":
      return resolve(msg("When a chat settles"));
    case "pull_request_state":
      switch (trigger.state) {
        case "closed":
          return resolve(msg("When a pull request is closed without merging"));
        case "open":
          return resolve(msg("When a pull request is opened"));
        case "any":
          return resolve(msg("When a pull request changes"));
        default:
          return resolve(msg("When a pull request is merged"));
      }
    case "scheduled_task_ran":
      return resolve(msg("When a scheduled task runs"));
    case "manual":
      return resolve(msg("Only when you press Run now"));
  }
}

/** Why an event trigger draft cannot be saved, or `null` when it can. */
export function validateEventTriggerDraft(draft: EventTriggerDraft): string | null {
  if (draft.name.trim().length === 0) return m(msg("Give the trigger a name."));
  if (draft.prompt.trim().length === 0) {
    return m(msg("Tell the bot what to do when this happens."));
  }
  return null;
}

// ---- Option labels ---------------------------------------------------------------------------

export const SCHEDULE_KIND_OPTIONS: ReadonlyArray<{
  readonly value: ScheduleKind;
  readonly label: string;
}> = [
  { value: "interval", label: msg("Interval") },
  { value: "time", label: msg("Daily or weekly at a time") },
  { value: "once", label: msg("Once") },
  { value: "webhook", label: msg("Webhook") },
];

export const INTERVAL_UNIT_OPTIONS: ReadonlyArray<{
  readonly value: IntervalUnit;
  readonly label: string;
}> = [
  { value: "minutes", label: msg("Minutes") },
  { value: "hours", label: msg("Hours") },
  { value: "days", label: msg("Days") },
];

export const RUNS_IN_OPTIONS: ReadonlyArray<{ readonly value: BotRunsIn; readonly label: string }> =
  [
    { value: "new_chat", label: msg("New chat each time") },
    { value: "home_chat", label: msg("Home chat") },
  ];

export const RESULTS_TO_OPTIONS: ReadonlyArray<{
  readonly value: BotResultsTo;
  readonly label: string;
}> = [
  { value: "chat", label: msg("Post in the chat") },
  { value: "notification", label: msg("Also notify me") },
  { value: "none", label: msg("Nothing") },
];

export const EVENT_KIND_OPTIONS: ReadonlyArray<{
  readonly value: EventKind;
  readonly label: string;
}> = [
  { value: "turn_ended", label: msg("A chat's turn ends") },
  { value: "thread_settled", label: msg("A chat settles") },
  { value: "pull_request", label: msg("A pull request changes") },
  { value: "scheduled_task_ran", label: msg("A scheduled task runs") },
];

export const TURN_OUTCOME_OPTIONS: ReadonlyArray<{
  readonly value: Exclude<TurnOutcome, "">;
  readonly label: string;
}> = [
  { value: "completed", label: msg("It succeeded") },
  { value: "failed", label: msg("It failed") },
  { value: "interrupted", label: msg("It was stopped") },
];

/** The outcome select's first choice: no result in particular. */
export const ANY_TURN_OUTCOME_LABEL = msg("Whatever the result");

export const PULL_REQUEST_STATE_OPTIONS: ReadonlyArray<{
  readonly value: PullRequestState;
  readonly label: string;
}> = [
  { value: "merged", label: msg("Is merged") },
  { value: "closed", label: msg("Is closed without merging") },
  { value: "open", label: msg("Is opened") },
  { value: "any", label: msg("Any change") },
];

/** The label for an option value, falling back to the value itself. */
export function optionLabel<T extends string>(
  options: ReadonlyArray<{ readonly value: T; readonly label: string }>,
  value: string,
  resolve: MessageResolver = m,
): string {
  for (const option of options) {
    if (option.value === value) return resolve(option.label);
  }
  return value;
}
