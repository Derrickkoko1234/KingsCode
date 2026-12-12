// Formats scheduled tasks for both desktop and native lists.
import type { ScheduledTaskRunStatus, ScheduledTaskSchedule } from "@t3tools/contracts";
import type { TimestampFormat } from "@t3tools/contracts/settings";
import { mFallback, msg } from "gt-i18n";
import type { MFunctionType } from "gt-i18n/types";

import { scheduleTimeZoneLabel } from "./scheduledTaskTimeZone.ts";

const labelFormatters = new Map<string, Intl.DateTimeFormat>();

function getScheduleFormatter(
  kind: "date-time" | "wall-clock",
  format: TimestampFormat,
  locale: string | undefined,
): Intl.DateTimeFormat {
  const key = JSON.stringify([kind, format, locale]);
  const cached = labelFormatters.get(key);
  if (cached) return cached;
  const formatter = new Intl.DateTimeFormat(locale, {
    ...(kind === "date-time"
      ? { dateStyle: "medium", timeStyle: "short" }
      : { hour: "numeric", minute: "2-digit", timeZone: "UTC" }),
    ...(format === "locale" ? {} : { hour12: format === "12-hour" }),
  });
  labelFormatters.set(key, formatter);
  return formatter;
}

/** Abbreviated weekday name, 0 = Sunday. Uses the system locale when none is supplied. */
export function weekdayShortLabel(day: number, locale?: string): string {
  // 2024-01-07 was a Sunday.
  return new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" }).format(
    Date.UTC(2024, 0, 7 + day),
  );
}

function formatDateTimeTimestamp(
  isoDate: string,
  timestampFormat: TimestampFormat,
  locale?: string,
): string {
  const timestampMs = Date.parse(isoDate);
  if (Number.isNaN(timestampMs)) return "";
  return getScheduleFormatter("date-time", timestampFormat, locale).format(timestampMs);
}

/** Formats a clock time without letting the host time zone change its wall-clock value. */
function formatTimeOfDay(
  timeOfDay: string,
  timestampFormat: TimestampFormat,
  locale?: string,
): string {
  const match = /^(\d{1,2}):(\d{2})$/.exec(timeOfDay);
  if (!match) return timeOfDay;
  return getScheduleFormatter("wall-clock", timestampFormat, locale).format(
    Date.UTC(2000, 0, 1, Number(match[1]), Number(match[2])),
  );
}

/** Uses the app language for weekday names and the system language for clocks. */
export interface ScheduleLabelOptions {
  readonly timestampFormat?: TimestampFormat;
  readonly timeZone?: string;
  readonly runAt?: string | null;
  readonly resolve?: MFunctionType;
  readonly locale?: string;
  readonly timestampLocale?: string;
}

/** A localized summary of a scheduled task, including the server zone for fixed-time schedules. */
export function scheduleLabel(
  schedule: ScheduledTaskSchedule,
  options: ScheduleLabelOptions = {},
): string {
  const {
    timestampFormat = "locale",
    timeZone,
    runAt,
    resolve = mFallback,
    locale,
    timestampLocale,
  } = options;
  if (schedule.type === "webhook") return resolve(msg("On webhook"));
  if (schedule.type === "once") {
    return resolve(
      msg("Once, {time}", {
        time: formatDateTimeTimestamp(schedule.runAt, timestampFormat, timestampLocale),
      }),
    );
  }
  if (schedule.type === "interval") {
    const minutes = schedule.everyMs / 60_000;
    return Number.isInteger(minutes)
      ? resolve(msg("Every {minutes} min", { minutes }))
      : resolve(msg("Every {seconds} sec", { seconds: Math.round(schedule.everyMs / 1000) }));
  }
  const weekdays = schedule.weekdays ?? [];
  const time = formatTimeOfDay(schedule.timeOfDay, timestampFormat, timestampLocale);
  const zone = scheduleTimeZoneLabel(timeZone, runAt);
  if (weekdays.length === 0) {
    return zone === undefined
      ? resolve(msg("Daily at {time}", { time }))
      : resolve(msg("Daily at {time} {zone}", { time, zone }));
  }
  if (weekdays.length === 5 && weekdays.every((day) => day >= 1 && day <= 5)) {
    return zone === undefined
      ? resolve(msg("Weekdays at {time}", { time }))
      : resolve(msg("Weekdays at {time} {zone}", { time, zone }));
  }
  const days = weekdays
    .map((day) => (day >= 0 && day <= 6 ? weekdayShortLabel(day, locale) : ""))
    .join(", ");
  return zone === undefined
    ? resolve(msg("{days} at {time}", { days, time }))
    : resolve(msg("{days} at {time} {zone}", { days, time, zone }));
}

/** Formats the positive time remaining until a scheduled run. */
export function formatFutureScheduledRun(
  remainingMs: number,
  resolve: MFunctionType = mFallback,
): string {
  const minutes = Math.ceil(remainingMs / 60_000);
  if (minutes < 2) return resolve(msg("in under a minute"));
  if (minutes < 60) return resolve(msg("in {minutes}m", { minutes }));
  const hours = Math.round(minutes / 60);
  if (hours < 24) return resolve(msg("in {hours}h", { hours }));
  return resolve(msg("in {days}d", { days: Math.round(hours / 24) }));
}

const RUN_STATUS_LABELS: Readonly<Record<ScheduledTaskRunStatus, string>> = {
  never: msg("Never run"),
  running: msg("Running", { $context: "scheduled task run status" }),
  succeeded: msg("Succeeded"),
  failed: msg("Failed", { $context: "scheduled task run status" }),
};

/** Localized label for a scheduled task's last-run status. */
export function scheduledTaskRunStatusLabel(
  status: ScheduledTaskRunStatus,
  resolve: MFunctionType = mFallback,
): string {
  return resolve(RUN_STATUS_LABELS[status]);
}
