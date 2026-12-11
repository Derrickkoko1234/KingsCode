import { resolveLinkedThreadOpen } from "@t3tools/client-runtime/linked-thread";
import {
  allWorkflowRunNodes,
  groupWorkflowRuns,
  workflowRunRefreshKey,
  workflowRunState,
  workflowStepTime,
} from "@t3tools/client-runtime/workflows";
import { EnvironmentId, type WorkflowRunDetail, type WorkflowStep } from "@t3tools/contracts";
import { Stack, useIsFocused, useLocalSearchParams } from "expo-router";
import { useEffect, useState } from "react";

import type { AutomationSession } from "../../../../../../src/automations.ts";
import {
  AutomationCell,
  AutomationGroup,
  AutomationNotice,
  AutomationPill,
  AutomationScroll,
  AutomationText,
  useAutomationClock,
  useAutomationMachine,
} from "../../../../../../src/automationView.tsx";
import { BrowserRow } from "../../../../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../../../../src/mobileEnvironments.tsx";
import { usePeerLinkNames } from "../../../../../../src/peerLinkNames.ts";

interface RunRead {
  readonly session: AutomationSession;
  readonly refreshKey: unknown;
  readonly revision: number;
  readonly detail?: WorkflowRunDetail;
  readonly failed?: boolean;
}

export default function WorkflowRunScreen() {
  const { environmentId, runId } = useLocalSearchParams<{ environmentId: string; runId: string }>();
  return (
    <WorkflowRun
      key={JSON.stringify([environmentId, runId])}
      environmentId={environmentId}
      runId={runId}
    />
  );
}

function WorkflowRun({
  environmentId,
  runId,
}: {
  readonly environmentId: string;
  readonly runId: string;
}) {
  const { machine, connection, data, session, loading, refresh, refreshing, revision } =
    useAutomationMachine(environmentId);
  const focused = useIsFocused();
  const nowMs = useAutomationClock();
  const [reading, setReading] = useState<RunRead>();
  const snapshot = data && "workflows" in data ? data.workflows : undefined;
  const refreshKey = workflowRunRefreshKey(snapshot, runId);
  const detail = machine ? reading?.detail : undefined;
  const peerLinks = usePeerLinkNames(
    connection?.threadSession?.peerLinks,
    focused && !!detail?.steps.some((step) => step.environmentId !== null),
  );
  const isLoaded =
    !!session &&
    reading?.session === session &&
    reading.refreshKey === refreshKey &&
    reading.revision === revision;
  const failed = isLoaded && reading?.failed === true;

  useEffect(() => {
    if (!session || !focused) return;
    const request = new AbortController();
    void session.getWorkflowRun(runId, request.signal).then(
      (detail) => {
        if (!request.signal.aborted) setReading({ session, refreshKey, revision, detail });
      },
      () => {
        if (!request.signal.aborted) {
          setReading((previous) => ({
            session,
            refreshKey,
            revision,
            detail: previous?.detail,
            failed: true,
          }));
        }
      },
    );
    return () => request.abort();
  }, [session, focused, runId, refreshKey, revision]);

  const nodes =
    snapshot &&
    allWorkflowRunNodes(groupWorkflowRuns(snapshot.workflows, snapshot.runs, snapshot.questions));
  const node = nodes?.find(({ run }) => run.runId === runId);
  const status =
    detail &&
    workflowRunState({
      run: detail.run,
      questions: node?.questions ?? [],
      children: node?.children ?? [],
    });

  return (
    <AutomationScroll
      refreshing={refreshing || (!!session && revision > 0 && reading?.revision !== revision)}
      onRefresh={refresh}
    >
      <Stack.Screen options={{ title: detail?.run.title ?? "Workflow run" }} />
      {failed && (
        <AutomationNotice message="Could not load this workflow run. Pull to retry." error />
      )}
      {detail && status && machine ? (
        <>
          <AutomationGroup title={machine.label} machine={{ status: connection?.status }}>
            <AutomationCell>
              <AutomationText>
                {detail.run.workflow} · v{detail.run.version}
              </AutomationText>
              <AutomationPill label={status.word} tone={status.tone} />
              <RunTiming
                startedAt={detail.run.startedAt}
                endedAt={detail.run.endedAt}
                nowMs={nowMs}
              />
              {detail.run.detail && (
                <AutomationText variant={status.tone === "failed" ? "error" : "caption"}>
                  {detail.run.detail}
                </AutomationText>
              )}
            </AutomationCell>
          </AutomationGroup>
          <AutomationGroup title="Steps">
            {detail.steps.length === 0 && <AutomationNotice message="No steps recorded yet." />}
            {detail.steps.map((step) => (
              <WorkflowStepRow
                key={step.name}
                step={step}
                nowMs={nowMs}
                viaEnvironmentId={environmentId}
                linked={peerLinks.some((link) => link.environmentId === step.environmentId)}
              />
            ))}
          </AutomationGroup>
          {!!node?.children.length && (
            <AutomationGroup title="Invoked runs">
              {node.children.map(({ run }) => (
                <BrowserRow
                  key={run.runId}
                  grouped
                  title={run.title}
                  icon="point.3.connected.trianglepath.dotted"
                  href={{
                    pathname: "/settings/workflows/[environmentId]/run/[runId]",
                    params: { environmentId, runId: run.runId },
                  }}
                />
              ))}
            </AutomationGroup>
          )}
        </>
      ) : (
        !failed && (
          <AutomationNotice
            loading={loading || !!session}
            message={
              loading || session
                ? "Loading workflow run…"
                : machine
                  ? "Connect this computer to see the workflow run."
                  : "This computer is no longer paired."
            }
          />
        )
      )}
    </AutomationScroll>
  );
}

const STEP_STATUS = {
  running: { label: "Running", tone: "working" },
  completed: { label: "Completed", tone: "done" },
  failed: { label: "Failed", tone: "failed" },
} as const;

function WorkflowStepRow({
  step,
  nowMs,
  viaEnvironmentId,
  linked,
}: {
  readonly step: WorkflowStep;
  readonly nowMs: number;
  readonly viaEnvironmentId: string;
  readonly linked: boolean;
}) {
  const { environments, connections } = useMobileEnvironments();
  const environmentId = step.environmentId ?? viaEnvironmentId;
  const own = environments.some(({ id }) => id === environmentId);
  const open = resolveLinkedThreadOpen({
    environmentId: EnvironmentId.make(environmentId),
    viaEnvironmentId: EnvironmentId.make(viaEnvironmentId),
    own: own ? { connected: connections[environmentId]?.status === "connected" } : undefined,
    linked,
  });
  const href =
    step.threadId === null || open === "unavailable"
      ? undefined
      : open === "direct"
        ? {
            pathname: "/thread/[environmentId]/[threadId]" as const,
            params: { environmentId, threadId: step.threadId },
          }
        : {
            pathname: "/peer-thread/[viaEnvironmentId]/[peerEnvironmentId]/[threadId]" as const,
            params: { viaEnvironmentId, peerEnvironmentId: environmentId, threadId: step.threadId },
          };

  return (
    <AutomationCell>
      <AutomationText variant="title">{step.name}</AutomationText>
      <AutomationPill {...STEP_STATUS[step.status]} />
      <RunTiming startedAt={step.startedAt} endedAt={step.endedAt} nowMs={nowMs} />
      {step.attempts > 1 && <AutomationText>{step.attempts} attempts</AutomationText>}
      {step.detail && (
        <AutomationText variant={step.status === "failed" ? "error" : "log"}>
          {step.detail}
        </AutomationText>
      )}
      {href ? (
        <BrowserRow grouped icon="bubble.left" title="Open step thread" href={href} />
      ) : step.threadId !== null ? (
        <AutomationText>Step thread unavailable on this device.</AutomationText>
      ) : null}
    </AutomationCell>
  );
}

function RunTiming({
  startedAt,
  endedAt,
  nowMs,
}: {
  readonly startedAt: string;
  readonly endedAt: string | null;
  readonly nowMs: number;
}) {
  const start = new Date(startedAt);
  const end = endedAt === null ? null : new Date(endedAt);
  const durationMs = Math.max(0, (end?.getTime() ?? nowMs) - start.getTime());
  return (
    <>
      <AutomationText>Started {start.toLocaleString()}</AutomationText>
      {end && <AutomationText>Ended {end.toLocaleString()}</AutomationText>}
      {Number.isFinite(durationMs) && (
        <AutomationText>
          {end ? "Duration" : "Elapsed"} {workflowStepTime(durationMs)}
        </AutomationText>
      )}
    </>
  );
}
