import { DaemonRpcError } from "@kingscode/client/daemonClient";
import { Stack, useLocalSearchParams } from "expo-router";
import { useRef, useState } from "react";
import { Alert } from "react-native";

import { canRunScheduledTaskNow, getScheduledTaskThread } from "../../../../../src/automations.ts";
import {
  AutomationCell,
  AutomationGroup,
  AutomationNotice,
  AutomationScroll,
  AutomationText,
  useAutomationClock,
  useAutomationMachine,
} from "../../../../../src/automationView.tsx";
import { BrowserRow } from "../../../../../src/browserRows.tsx";
import {
  ScheduledTaskLastRun,
  ScheduledTaskMetadata,
} from "../../../../../src/scheduledTaskView.tsx";

export default function ScheduledTaskScreen() {
  const { environmentId, taskId } = useLocalSearchParams<{
    environmentId: string;
    taskId: string;
  }>();
  const { machine, connection, data, session, isCurrent, failed, loading, refresh, refreshing } =
    useAutomationMachine(environmentId);
  const snapshot = data && "scheduledTasks" in data ? data.scheduledTasks : undefined;
  const task = snapshot?.tasks.find(({ id }) => id === taskId);
  const nowMs = useAutomationClock();
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const threadId = task ? getScheduledTaskThread(task) : null;

  async function updateTask(action: "toggle" | "run") {
    if (pending.current || !session || !task || !isCurrent) return;
    pending.current = true;
    setBusy(true);
    try {
      if (action === "toggle") {
        await session.setScheduledTaskEnabled({ id: task.id, enabled: !task.enabled });
      } else if (canRunScheduledTaskNow(task)) {
        await session.runScheduledTaskNow({ id: task.id });
      }
    } catch (error) {
      const message =
        error instanceof DaemonRpcError ? error.message : "Check your connection and try again.";
      Alert.alert(action === "run" ? "Could not run task" : "Could not update schedule", message);
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  return (
    <AutomationScroll refreshing={refreshing} onRefresh={refresh}>
      <Stack.Screen options={{ title: task?.title ?? "Scheduled task" }} />
      {failed && <AutomationNotice message="Could not load the schedule. Pull to retry." error />}
      {task && machine && snapshot ? (
        <>
          <AutomationGroup title={machine.label} machine={{ status: connection?.status }}>
            <AutomationCell>
              <ScheduledTaskMetadata task={task} timeZone={snapshot.timeZone} nowMs={nowMs} />
              <AutomationText>{task.prompt}</AutomationText>
            </AutomationCell>
            <BrowserRow
              grouped
              title={task.enabled ? "Pause schedule" : "Resume schedule"}
              icon={task.enabled ? "pause.fill" : "playpause"}
              disabled={!isCurrent || busy || refreshing}
              onPress={() => void updateTask("toggle")}
            />
            {task.schedule.type !== "webhook" && (
              <BrowserRow
                grouped
                title="Run now"
                icon="play.fill"
                disabled={!isCurrent || busy || refreshing || !canRunScheduledTaskNow(task)}
                onPress={() => void updateTask("run")}
              />
            )}
          </AutomationGroup>
          <AutomationGroup title="Latest run">
            <AutomationCell>
              <ScheduledTaskLastRun task={task} nowMs={nowMs} />
              {task.lastRunAt !== null && (
                <AutomationText>{new Date(task.lastRunAt).toLocaleString()}</AutomationText>
              )}
              {task.lastRunError && (
                <AutomationText variant="error">{task.lastRunError}</AutomationText>
              )}
            </AutomationCell>
            {threadId !== null && (
              <BrowserRow
                grouped
                icon="bubble.left"
                title="Open task thread"
                href={{
                  pathname: "/thread/[environmentId]/[threadId]",
                  params: { environmentId, threadId },
                }}
              />
            )}
          </AutomationGroup>
        </>
      ) : (
        !failed && (
          <AutomationNotice
            loading={loading}
            message={
              loading
                ? "Loading scheduled task…"
                : !machine
                  ? "This computer is no longer paired."
                  : session && snapshot
                    ? "This scheduled task is unavailable."
                    : "Connect this computer to see the scheduled task."
            }
          />
        )
      )}
    </AutomationScroll>
  );
}
