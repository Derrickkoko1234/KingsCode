import {
  allWorkflowRunNodes,
  groupWorkflowRuns,
  workflowRunNow,
  workflowRunState,
} from "@t3tools/client-runtime/workflows";
import { Stack, useLocalSearchParams } from "expo-router";

import {
  AutomationGroup,
  AutomationNotice,
  AutomationPill,
  AutomationScroll,
  AutomationText,
  useAutomationClock,
  useAutomationMachine,
} from "../../../../../src/automationView.tsx";
import { BrowserRow, formatRelativeTime } from "../../../../../src/browserRows.tsx";

export default function WorkflowRunsScreen() {
  const { environmentId, workflow } = useLocalSearchParams<{
    environmentId: string;
    workflow: string;
  }>();
  const { machine, connection, data, failed, loading, refresh, refreshing } =
    useAutomationMachine(environmentId);
  const nowMs = useAutomationClock();
  const snapshot = data && "workflows" in data ? data.workflows : undefined;
  const nodes = snapshot
    ? allWorkflowRunNodes(groupWorkflowRuns(snapshot.workflows, snapshot.runs, snapshot.questions))
        .filter(({ run }) => run.workflow === workflow)
        .sort((left, right) => right.run.startedAt.localeCompare(left.run.startedAt))
    : [];
  return (
    <AutomationScroll refreshing={refreshing} onRefresh={refresh}>
      <Stack.Screen options={{ title: workflow || "Workflow" }} />
      <AutomationGroup
        title={machine?.label ?? "Runs"}
        machine={machine && { status: connection?.status }}
      >
        {failed && <AutomationNotice message="Could not load runs. Pull to retry." error />}
        {nodes.map((node) => {
          const { run } = node;
          const status = workflowRunState(node);
          return (
            <BrowserRow
              key={run.runId}
              grouped
              icon="list.bullet.rectangle"
              title={run.title}
              href={{
                pathname: "/settings/workflows/[environmentId]/run/[runId]",
                params: { environmentId, runId: run.runId },
              }}
            >
              <AutomationText>
                Started {formatRelativeTime(Date.parse(run.startedAt), nowMs).toLowerCase()}
              </AutomationText>
              <AutomationText>{workflowRunNow(node)}</AutomationText>
              <AutomationPill label={status.word} tone={status.tone} />
            </BrowserRow>
          );
        })}
        {!failed && nodes.length === 0 && (
          <AutomationNotice
            loading={loading}
            message={
              loading
                ? "Loading workflow runs…"
                : !machine
                  ? "This computer is no longer paired."
                  : snapshot
                    ? "No recent runs for this workflow."
                    : "Connect this computer to see its runs."
            }
          />
        )}
      </AutomationGroup>
    </AutomationScroll>
  );
}
