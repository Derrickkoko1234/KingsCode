/**
 * Formatting for the bot Activity tab: what woke a run, and how long it took. Kept pure so the
 * labels and durations can be tested without rendering.
 */
import { formatDuration } from "@t3tools/shared/orchestrationTiming";
import { msg } from "gt-react";

import { m, type MessageResolver } from "../../i18n/messages";

/** What woke a run: a trigger, a chat event, or a person pressing Run now. */
export function runSubjectLabel(subject: string | null, resolve: MessageResolver = m): string {
  if (subject === null) return resolve(msg("Manual", { $context: "how a bot run started" }));
  if (subject.startsWith("trigger:")) {
    return resolve(msg("Trigger", { $context: "a bot run started by a trigger" }));
  }
  if (subject.startsWith("thread:")) {
    return resolve(msg("Chat event", { $context: "a bot run started by a chat event" }));
  }
  return subject;
}

/** How long a finished run took, or `null` while it is still going or its timestamps are unusable. */
export function runDurationText(startedAt: string, finishedAt: string | null): string | null {
  if (finishedAt === null) return null;
  const start = Date.parse(startedAt);
  const finish = Date.parse(finishedAt);
  if (!Number.isFinite(start) || !Number.isFinite(finish) || finish < start) return null;
  return formatDuration(finish - start);
}
