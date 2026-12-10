// Derives subagent lineage rows and stop targets from mobile thread snapshots.
import { scopeThreadRef, scopedThreadKey } from "@t3tools/client-runtime/environment";
import type { LinkedThreadTarget } from "@t3tools/client-runtime/linked-thread";
import { formatSubagentDisplayTitle } from "@t3tools/client-runtime/state/subagent-display";
import {
  isDelegatedAppThread,
  isOrchestrationV2WorkActive,
  isProviderNativeSubagentThread,
  type EnvironmentId,
  type ModelSelection,
  type OrchestrationV2AppThread,
  type OrchestrationV2Command,
  type OrchestrationV2PendingRuntimeRequestSummary,
  type OrchestrationV2ShellThreadStatus,
  type OrchestrationV2Subagent,
  type OrchestrationV2ThreadShell,
  type ScopedThreadRef,
  type ThreadId,
} from "@t3tools/contracts";

type LineageThread = Pick<
  OrchestrationV2AppThread,
  "id" | "creationSource" | "lineage" | "delegatedFrom" | "workflowRun" | "linkOrigin"
>;
type LineageShell = LineageThread &
  Pick<
    OrchestrationV2ThreadShell,
    | "title"
    | "status"
    | "activityRunStatus"
    | "activityRunStartedAt"
    | "latestRunId"
    | "pendingRuntimeRequest"
    | "archivedAt"
    | "deletedAt"
  > &
  Partial<Pick<OrchestrationV2ThreadShell, "modelSelection">>;
type LineageAgent = Pick<
  OrchestrationV2Subagent,
  | "id"
  | "threadId"
  | "origin"
  | "childThreadId"
  | "remoteChild"
  | "startedAt"
  | "status"
  | "title"
  | "workflow"
> &
  Partial<
    Pick<
      OrchestrationV2Subagent,
      "runId" | "modelSelection" | "providerInstanceId" | "model" | "executedModel"
    >
  >;

/** The subagent types presented by mobile lineage. */
export type ThreadLineageAgentKind = "delegated" | "provider-native";

/** A lineage status with rollback presented as interruption. */
export type ThreadLineageStatus =
  | Exclude<OrchestrationV2ShellThreadStatus, "rolled_back">
  | OrchestrationV2Subagent["status"];

/** The connection and thread identity to use when opening a lineage row. */
export type ThreadLineageTarget =
  | { readonly kind: "thread"; readonly ref: ScopedThreadRef }
  | { readonly kind: "peer-parent"; readonly ref: ScopedThreadRef }
  | ({ readonly kind: "linked-thread" } & LinkedThreadTarget);

/** A local delegated child stop command, ready for the caller to add a command ID. */
export interface ThreadLineageStopTarget {
  readonly environmentId: EnvironmentId;
  readonly parentCommand?: Omit<
    Extract<OrchestrationV2Command, { type: "subagent.stop" }>,
    "commandId"
  >;
  readonly command: { readonly type: "thread.stop"; readonly threadId: ThreadId };
}

/** A parent row can be rendered before the parent shell has loaded. */
export interface ThreadLineageParentRow {
  readonly key: string;
  readonly title: string;
  readonly status: ThreadLineageStatus | null;
  readonly peerLabel?: string;
  readonly needsTitle?: boolean;
  readonly target: Extract<ThreadLineageTarget, { kind: "thread" | "peer-parent" }>;
}

/** An immediate subagent row, with request metadata from its shell when available. */
export interface ThreadLineageChildRow {
  readonly key: string;
  readonly title: string;
  readonly status: ThreadLineageStatus;
  readonly agentKind: ThreadLineageAgentKind;
  readonly target: ThreadLineageTarget | null;
  readonly pendingRequest: OrchestrationV2PendingRuntimeRequestSummary | null;
  readonly modelSelection?: ModelSelection;
  readonly stopTarget: ThreadLineageStopTarget | null;
}

/** Relationships and the current thread's agent kind for the mobile thread screen. */
export interface ThreadLineage {
  readonly currentAgentKind: ThreadLineageAgentKind | null;
  readonly parent: ThreadLineageParentRow | null;
  readonly activeChildren: readonly ThreadLineageChildRow[];
  readonly previousChildren: readonly ThreadLineageChildRow[];
}

function getAgentKind(thread: LineageThread): ThreadLineageAgentKind | null {
  if (isExcludedThread(thread)) return null;
  if (isProviderNativeSubagentThread(thread)) return "provider-native";
  return isDelegatedAppThread(thread) ? "delegated" : null;
}

function isExcludedThread(thread: LineageThread) {
  return (
    thread.workflowRun != null ||
    thread.lineage.workflowStep === true ||
    thread.lineage.sideChat === true
  );
}

function normalizeStatus(status: OrchestrationV2ShellThreadStatus | LineageAgent["status"]) {
  return status === "rolled_back" ? "interrupted" : status;
}

/** Mirrors ThreadRelationshipIcon's status labels and highlights pending user requests. */
export function threadLineageStatusLabel(status: string | null, hasPendingRequest = false) {
  if (hasPendingRequest) return "Needs action";
  switch (status) {
    case "preparing":
    case "starting":
      return "Starting";
    case "pending":
    case "queued":
      return "Queued";
    case "running":
    case "in_progress":
      return "Running";
    case "waiting":
    case "blocked":
      return "Waiting";
    case "completed":
      return "Done";
    case "failed":
    case "error":
      return "Failed";
    case "interrupted":
    case "cancelled":
    case "rolled_back":
      return "Stopped";
    case "idle":
      return "Idle";
    default:
      return "Unknown";
  }
}

function getChildStatus(agent: LineageAgent | undefined, child: LineageShell | undefined) {
  const shellStatus = child && normalizeStatus(child.activityRunStatus ?? child.status);
  if (shellStatus && isActiveStatus(shellStatus)) return shellStatus;
  return agent && (isOrchestrationV2WorkActive(agent.status) || child?.latestRunId == null)
    ? agent.status
    : (shellStatus ?? "idle");
}

function isActiveStatus(status: ThreadLineageStatus) {
  return (
    status === "queued" ||
    status === "preparing" ||
    status === "starting" ||
    isOrchestrationV2WorkActive(status)
  );
}

/**
 * Mirrors interruptThreadTurn for started, active, app-owned local delegation.
 * The KingsCode adapter supports app-owned stops and rejects provider-native stops.
 */
export function resolveThreadLineageStopTarget(input: {
  readonly environmentId: EnvironmentId;
  readonly parentThreadId: ThreadId;
  readonly agent: LineageAgent;
  readonly child?: LineageShell | undefined;
}): ThreadLineageStopTarget | null {
  const { agent, child, environmentId, parentThreadId } = input;
  const status = getChildStatus(agent, child);
  const startedAt =
    child?.activityRunStartedAt ??
    (isOrchestrationV2WorkActive(agent.status) ? agent.startedAt : null);
  if (
    agent.origin !== "app_owned" ||
    agent.workflow != null ||
    agent.remoteChild != null ||
    agent.threadId !== parentThreadId ||
    agent.childThreadId === null ||
    agent.childThreadId === parentThreadId ||
    (child &&
      (child.id !== agent.childThreadId ||
        child.archivedAt != null ||
        child.deletedAt != null ||
        isExcludedThread(child) ||
        isProviderNativeSubagentThread(child) ||
        (child.lineage.parentThreadId !== null &&
          child.lineage.parentThreadId !== parentThreadId))) ||
    startedAt == null ||
    status === "queued" ||
    !isActiveStatus(status)
  ) {
    return null;
  }

  return {
    environmentId,
    ...(agent.runId == null
      ? {}
      : {
          parentCommand: {
            type: "subagent.stop" as const,
            threadId: parentThreadId,
            runId: agent.runId,
            subagentId: agent.id,
          },
        }),
    command: { type: "thread.stop", threadId: agent.childThreadId },
  };
}

/**
 * Groups immediate subagents from local shells and the current thread's projection.
 * Supply live shells before archived shells so the first copy of an ID wins.
 */
export function deriveThreadLineage(input: {
  readonly environmentId: EnvironmentId;
  readonly thread: LineageThread;
  readonly relatedThreads: readonly LineageShell[];
  readonly subagents?: readonly LineageAgent[];
}): ThreadLineage {
  const { environmentId, thread } = input;
  const localThreads = new Map<ThreadId, LineageShell>();
  for (const shell of input.relatedThreads) {
    if (!localThreads.has(shell.id)) localThreads.set(shell.id, shell);
  }
  const currentAgentKind = getAgentKind(thread);
  const parent = getParentRow(environmentId, thread, currentAgentKind, localThreads);
  const children = new Map<string, ThreadLineageChildRow>();
  const agents = (input.subagents ?? []).filter((agent) => agent.threadId === thread.id);
  const workflowChildren = new Set(
    agents.filter((agent) => agent.workflow != null).map((agent) => agent.childThreadId),
  );
  for (const shell of localThreads.values()) {
    const agentKind = getAgentKind(shell);
    if (
      agentKind === null ||
      shell.deletedAt != null ||
      shell.id === thread.id ||
      workflowChildren.has(shell.id) ||
      shell.lineage.relationshipToParent !== "subagent" ||
      shell.lineage.parentThreadId !== thread.id
    )
      continue;
    const row = getLocalChildRow(environmentId, thread.id, agentKind, shell.id, shell);
    children.set(row.key, row);
  }

  for (const agent of agents) {
    if (agent.workflow != null) continue;
    const remote = agent.remoteChild;
    if (remote) {
      if (remote.environmentId === environmentId) continue;
      const key = scopedThreadKey(scopeThreadRef(remote.environmentId, remote.threadId));
      const title = getAgentTitle(agent.title ?? remote.title);
      children.set(key, {
        key,
        title,
        status: agent.status,
        agentKind: "delegated",
        target: {
          kind: "linked-thread",
          viaEnvironmentId: environmentId,
          environmentId: remote.environmentId,
          threadId: remote.threadId,
          label: remote.label,
          title,
        },
        pendingRequest: null,
        modelSelection: getAgentModel(agent),
        stopTarget: null,
      });
      continue;
    }

    const agentKind = agent.origin === "provider_native" ? "provider-native" : "delegated";
    if (agent.childThreadId === null) {
      const key = JSON.stringify([environmentId, thread.id, agent.id]);
      children.set(key, {
        key,
        title: getAgentTitle(agent.title),
        status: agent.status,
        agentKind,
        target: null,
        pendingRequest: null,
        modelSelection: getAgentModel(agent),
        stopTarget: null,
      });
      continue;
    }
    if (agent.childThreadId === thread.id) continue;
    const shell = localThreads.get(agent.childThreadId);
    if (shell && (shell.deletedAt != null || isExcludedThread(shell))) continue;
    const kind = shell && isProviderNativeSubagentThread(shell) ? "provider-native" : agentKind;
    const row = getLocalChildRow(environmentId, thread.id, kind, agent.childThreadId, shell, agent);
    children.set(row.key, row);
  }

  const activeChildren: ThreadLineageChildRow[] = [];
  const previousChildren: ThreadLineageChildRow[] = [];
  for (const row of children.values()) {
    (isActiveStatus(row.status) || row.pendingRequest !== null
      ? activeChildren
      : previousChildren
    ).push(row);
  }
  return { currentAgentKind, parent, activeChildren, previousChildren };
}

function getAgentTitle(title: string | null | undefined) {
  return formatSubagentDisplayTitle(title?.trim() ?? "") || "Subagent";
}

function getChildRequest(child: LineageShell | undefined, agentKind: ThreadLineageAgentKind) {
  const request = child?.pendingRuntimeRequest;
  if (
    !child ||
    !request ||
    agentKind !== "delegated" ||
    child.archivedAt != null ||
    request.kind === "auth_refresh" ||
    request.kind === "dynamic_tool_call"
  )
    return null;
  // An asynchronous request can outlive the run that held up its parent.
  const isLive =
    child.activityRunStatus !== undefined
      ? child.activityRunStatus !== null
      : child.status !== "queued" && isActiveStatus(normalizeStatus(child.status));
  return isLive ? request : null;
}

/** Finds live local descendants with pending responses, following web's child input roll-up. */
export function findRequestingChildren(parentId: ThreadId, threads: readonly LineageShell[]) {
  const childrenByParent = new Map<ThreadId, LineageShell[]>();
  for (const thread of threads) {
    const id = thread.lineage.parentThreadId;
    if (
      id === null ||
      getAgentKind(thread) === null ||
      thread.lineage.relationshipToParent !== "subagent" ||
      thread.deletedAt !== null ||
      thread.archivedAt !== null
    )
      continue;
    const siblings = childrenByParent.get(id);
    if (siblings) siblings.push(thread);
    else childrenByParent.set(id, [thread]);
  }
  const parents = [parentId];
  const visited = new Set(parents);
  const requesting: LineageShell[] = [];
  for (const id of parents) {
    for (const child of childrenByParent.get(id) ?? []) {
      if (visited.has(child.id)) continue;
      visited.add(child.id);
      parents.push(child.id);
      if (
        getChildRequest(
          child,
          isProviderNativeSubagentThread(child) ? "provider-native" : "delegated",
        )
      )
        requesting.push(child);
    }
  }
  return requesting;
}

function getAgentModel(agent: LineageAgent | undefined, child?: LineageShell) {
  const selection = agent?.modelSelection ?? child?.modelSelection;
  const instanceId = agent?.providerInstanceId ?? selection?.instanceId;
  const model = agent?.executedModel ?? agent?.modelSelection?.model ?? agent?.model;
  return instanceId && model ? { ...selection, instanceId, model } : selection;
}

function getParentRow(
  environmentId: EnvironmentId,
  thread: LineageThread,
  agentKind: ThreadLineageAgentKind | null,
  localThreads: ReadonlyMap<ThreadId, LineageShell>,
): ThreadLineageParentRow | null {
  if (agentKind === null) return null;
  const delegatedFrom = thread.delegatedFrom;
  const localParentId =
    thread.lineage.relationshipToParent === "subagent" ? thread.lineage.parentThreadId : null;
  const ref =
    localParentId !== null
      ? scopeThreadRef(environmentId, localParentId)
      : delegatedFrom != null
        ? scopeThreadRef(delegatedFrom.environmentId, delegatedFrom.threadId)
        : null;
  if (ref === null || (ref.environmentId === environmentId && ref.threadId === thread.id))
    return null;

  const key = scopedThreadKey(ref);
  const isLocal = ref.environmentId === environmentId;
  const shell = isLocal ? localThreads.get(ref.threadId) : undefined;
  if (isLocal && shell?.deletedAt != null) return null;
  return {
    key,
    title:
      (shell?.deletedAt == null ? shell?.title : undefined) ??
      (localParentId === null ? delegatedFrom?.title : undefined) ??
      "Parent thread",
    status:
      shell && shell.deletedAt == null
        ? normalizeStatus(shell.activityRunStatus ?? shell.status)
        : null,
    target: { kind: isLocal ? "thread" : "peer-parent", ref },
    ...(isLocal && !shell ? { needsTitle: true } : {}),
    ...(!isLocal && thread.linkOrigin ? { peerLabel: thread.linkOrigin.label } : {}),
  };
}

function getLocalChildRow(
  environmentId: EnvironmentId,
  parentThreadId: ThreadId,
  agentKind: ThreadLineageAgentKind,
  childThreadId: ThreadId,
  child: LineageShell | undefined,
  agent?: LineageAgent,
): ThreadLineageChildRow {
  const ref = scopeThreadRef(environmentId, childThreadId);
  return {
    key: scopedThreadKey(ref),
    title: getAgentTitle(child?.title ?? agent?.title),
    status: getChildStatus(agent, child),
    agentKind,
    target: { kind: "thread", ref },
    pendingRequest: getChildRequest(child, agentKind),
    modelSelection: getAgentModel(agent, child),
    stopTarget: agent
      ? resolveThreadLineageStopTarget({ environmentId, parentThreadId, agent, child })
      : null,
  };
}
