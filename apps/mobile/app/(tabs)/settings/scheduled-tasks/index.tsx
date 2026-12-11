import {
  AutomationGroup,
  AutomationMachines,
  AutomationNotice,
  useAutomationClock,
  useAutomationMachine,
} from "../../../../src/automationView.tsx";
import { BrowserRow } from "../../../../src/browserRows.tsx";
import { ScheduledTaskLastRun, ScheduledTaskMetadata } from "../../../../src/scheduledTaskView.tsx";

export default function ScheduledTasksScreen() {
  const nowMs = useAutomationClock();
  return <AutomationMachines render={(id) => <MachineTasks key={id} id={id} nowMs={nowMs} />} />;
}

function MachineTasks({ id, nowMs }: { readonly id: string; readonly nowMs: number }) {
  const { machine, connection, data, loading, failed } = useAutomationMachine(id);
  const snapshot = data && "scheduledTasks" in data ? data.scheduledTasks : undefined;
  if (!machine) return null;
  return (
    <AutomationGroup title={machine.label} machine={{ status: connection?.status }}>
      {failed && (
        <AutomationNotice message="Could not load scheduled tasks. Pull to retry." error />
      )}
      {snapshot?.tasks.map((task) => (
        <BrowserRow
          key={task.id}
          grouped
          icon={task.schedule.type === "webhook" ? "link" : "clock"}
          title={task.title}
          href={{
            pathname: "/settings/scheduled-tasks/[environmentId]/[taskId]",
            params: { environmentId: id, taskId: task.id },
          }}
        >
          <ScheduledTaskMetadata task={task} timeZone={snapshot.timeZone} nowMs={nowMs} />
          <ScheduledTaskLastRun task={task} nowMs={nowMs} />
        </BrowserRow>
      ))}
      {!failed && !snapshot?.tasks.length && (
        <AutomationNotice
          loading={loading}
          message={
            loading
              ? "Loading scheduled tasks…"
              : snapshot
                ? "No scheduled tasks on this computer."
                : "Connect this computer to see its scheduled tasks."
          }
        />
      )}
    </AutomationGroup>
  );
}
