import { groupWorkflowRuns, workflowTriggerLine } from "@t3tools/client-runtime/workflows";

import {
  AutomationGroup,
  AutomationMachines,
  AutomationNotice,
  AutomationText,
  useAutomationMachine,
} from "../../../../src/automationView.tsx";
import { BrowserRow } from "../../../../src/browserRows.tsx";

export default function WorkflowsScreen() {
  return <AutomationMachines render={(id) => <MachineWorkflows key={id} id={id} />} />;
}

function MachineWorkflows({ id }: { readonly id: string }) {
  const { machine, connection, data, loading, failed } = useAutomationMachine(id);
  const snapshot = data && "workflows" in data ? data.workflows : undefined;
  if (!machine) return null;
  const groups =
    snapshot && groupWorkflowRuns(snapshot.workflows, snapshot.runs, snapshot.questions);
  return (
    <AutomationGroup title={machine.label} machine={{ status: connection?.status }}>
      {failed && <AutomationNotice message="Could not load workflows. Pull to retry." error />}
      {groups?.workflows.map((workflow) => (
        <BrowserRow
          key={workflow.name}
          grouped
          icon="point.3.connected.trianglepath.dotted"
          title={workflow.name}
          href={{
            pathname: "/settings/workflows/[environmentId]/[workflow]",
            params: { environmentId: id, workflow: workflow.name },
          }}
        >
          <AutomationText>{workflowTriggerLine(workflow)}</AutomationText>
        </BrowserRow>
      ))}
      {!failed && !groups?.workflows.length && (
        <AutomationNotice
          loading={loading}
          message={
            loading
              ? "Loading workflows…"
              : snapshot
                ? "No workflows on this computer."
                : "Connect this computer to see its workflows."
          }
        />
      )}
    </AutomationGroup>
  );
}
