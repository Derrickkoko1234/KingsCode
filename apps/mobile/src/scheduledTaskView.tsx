import {
  scheduledTaskRunStatusLabel,
  scheduleLabel,
} from "@t3tools/client-runtime/scheduled-task-presentation";
import type { ScheduledTask } from "@t3tools/contracts";
import { StyleSheet, View } from "react-native";

import { describeNextScheduledRun } from "./automations.ts";
import { AutomationPill, AutomationText } from "./automationView.tsx";
import { formatRelativeTime, spacing } from "./browserRows.tsx";

/** Describes the schedule and its current state using the server's time zone and next run. */
export function ScheduledTaskMetadata({
  task,
  timeZone,
  nowMs,
}: {
  readonly task: ScheduledTask;
  readonly timeZone?: string;
  readonly nowMs: number;
}) {
  const next = describeNextScheduledRun(task, nowMs);
  return (
    <>
      <AutomationText>
        {scheduleLabel(task.schedule, { timeZone, runAt: task.nextRunAt })}
      </AutomationText>
      {task.enabled || task.blockedByPolicy !== undefined ? (
        <AutomationText variant={task.blockedByPolicy === undefined ? "caption" : "error"}>
          {next}
        </AutomationText>
      ) : null}
      <AutomationPill
        label={task.enabled ? "Enabled" : "Paused"}
        tone={task.enabled ? "done" : "quiet"}
      />
    </>
  );
}

/** Shows the outcome and relative time of the only run exposed by the task snapshot. */
export function ScheduledTaskLastRun({
  task,
  nowMs,
}: {
  readonly task: ScheduledTask;
  readonly nowMs: number;
}) {
  const status = task.lastRunStatus;
  const tone =
    status === "running"
      ? "working"
      : status === "succeeded"
        ? "done"
        : status === "failed"
          ? "failed"
          : "quiet";
  return (
    <View style={styles.status}>
      {task.lastRunAt !== null && (
        <AutomationText>
          Last run {formatRelativeTime(Date.parse(task.lastRunAt), nowMs).toLowerCase()}
        </AutomationText>
      )}
      <AutomationPill label={scheduledTaskRunStatusLabel(status)} tone={tone} />
    </View>
  );
}

const styles = StyleSheet.create({
  status: { flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: spacing.sm },
});
