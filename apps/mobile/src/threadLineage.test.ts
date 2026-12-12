import assert from "node:assert/strict";
import { test } from "node:test";
import { EnvironmentId, NodeId, RunId, RuntimeRequestId, ThreadId } from "@t3tools/contracts";
import { makeUnsafe } from "effect/DateTime";

import {
  deriveThreadLineage,
  findRequestingChildren,
  resolveThreadLineageStopTarget,
  threadLineageStatusLabel,
} from "./threadLineage.ts";

type LineageInput = Parameters<typeof deriveThreadLineage>[0];
type Shell = LineageInput["relatedThreads"][number];
type Agent = Parameters<typeof resolveThreadLineageStopTarget>[0]["agent"];

const environmentId = EnvironmentId.make("desktop");
const peerEnvironmentId = EnvironmentId.make("laptop");
const parentId = ThreadId.make("parent");
const childId = ThreadId.make("child");
const time = makeUnsafe(1_000);
const approval = {
  id: RuntimeRequestId.make("request"),
  kind: "permission",
  createdAt: time,
} as const;

function makeShell(id: ThreadId, overrides: Partial<Shell> = {}): Shell {
  return {
    id,
    title: id,
    creationSource: "mcp",
    lineage: {
      rootThreadId: parentId,
      parentThreadId: id === parentId ? null : parentId,
      relationshipToParent: id === parentId ? null : "subagent",
    },
    status: "idle",
    latestRunId: null,
    pendingRuntimeRequest: null,
    archivedAt: null,
    deletedAt: null,
    ...overrides,
  };
}

function makeAgent(overrides: Partial<Agent> = {}): Agent {
  return {
    id: NodeId.make("task"),
    threadId: parentId,
    origin: "app_owned",
    childThreadId: childId,
    title: "Subagent: Review changes",
    startedAt: time,
    status: "running",
    ...overrides,
  };
}

test("groups direct children, merges shell and agent records, and ignores unrelated lineage", () => {
  const nativeId = ThreadId.make("native");
  const queuedId = ThreadId.make("queued");
  const grandchildId = ThreadId.make("grandchild");
  const workflowId = ThreadId.make("workflow");
  const workflowCoordinatorId = ThreadId.make("workflow-coordinator");
  const deletedId = ThreadId.make("deleted");
  const child = makeShell(childId, {
    title: "Subagent: Fresh title",
    status: "completed",
    activityRunStatus: "waiting",
    pendingRuntimeRequest: approval,
  });
  const lineage = deriveThreadLineage({
    environmentId,
    thread: makeShell(parentId),
    relatedThreads: [
      child,
      { ...child, title: "Old archived title", archivedAt: time },
      makeShell(nativeId, { creationSource: "provider", status: "rolled_back" }),
      makeShell(queuedId, { status: "queued" }),
      makeShell(grandchildId, { lineage: { ...child.lineage, parentThreadId: childId } }),
      makeShell(workflowId, { lineage: { ...child.lineage, workflowStep: true } }),
      makeShell(workflowCoordinatorId),
      makeShell(deletedId, { deletedAt: time }),
      makeShell(ThreadId.make("fork"), {
        lineage: { ...child.lineage, relationshipToParent: "fork" },
      }),
    ],
    subagents: [
      makeAgent(),
      makeAgent({ childThreadId: deletedId }),
      makeAgent({ childThreadId: workflowId }),
      makeAgent({ childThreadId: workflowCoordinatorId, workflow: { agents: [], phases: [] } }),
      makeAgent({ childThreadId: grandchildId, threadId: childId }),
      makeAgent({ childThreadId: null, workflow: { agents: [], phases: [] } }),
    ],
  });

  assert.equal(lineage.currentAgentKind, null);
  assert.equal(lineage.parent, null);
  assert.deepEqual(
    lineage.activeChildren.map(({ status, title }) => [status, title]),
    [
      ["waiting", "Fresh title"],
      ["queued", "queued"],
    ],
  );
  assert.deepEqual(lineage.activeChildren[0]?.pendingRequest, approval);
  assert.deepEqual(lineage.activeChildren[0]?.stopTarget, {
    environmentId,
    command: { type: "thread.stop", threadId: childId },
  });
  assert.deepEqual(
    lineage.previousChildren.map(({ title, status, agentKind }) => [title, status, agentKind]),
    [["native", "interrupted", "provider-native"]],
  );
});

test("opens a local parent of a provider-native subagent, including an unloaded parent", () => {
  const input = { environmentId, thread: makeShell(childId, { creationSource: "provider" }) };
  const unloaded = deriveThreadLineage({ ...input, relatedThreads: [] });
  assert.equal(unloaded.currentAgentKind, "provider-native");
  assert.deepEqual(unloaded.parent, {
    key: "desktop:parent",
    title: "Parent thread",
    status: null,
    needsTitle: true,
    target: { kind: "thread", ref: { environmentId, threadId: parentId } },
  });
  const parent = makeShell(parentId, { title: "Parent agent", status: "running" });
  const loaded = deriveThreadLineage({ ...input, relatedThreads: [parent] });
  assert.equal(loaded.parent?.title, "Parent agent");
  assert.equal(loaded.parent?.status, "running");
  assert.equal(
    deriveThreadLineage({ ...input, relatedThreads: [{ ...parent, deletedAt: time }] }).parent,
    null,
  );
});

test("retains the peer parent independently of a local thread with the same ID", () => {
  const child = makeShell(childId, {
    lineage: { rootThreadId: childId, parentThreadId: null, relationshipToParent: null },
    delegatedFrom: { environmentId: peerEnvironmentId, threadId: parentId, title: "At delegation" },
  });
  const input = { environmentId, thread: child, relatedThreads: [makeShell(parentId)] };
  const unloaded = deriveThreadLineage(input);
  assert.equal(unloaded.currentAgentKind, "delegated");
  assert.deepEqual(unloaded.parent, {
    key: "laptop:parent",
    title: "At delegation",
    status: null,
    target: { kind: "peer-parent", ref: { environmentId: peerEnvironmentId, threadId: parentId } },
  });
});

test("routes a remote child through the source environment even if a local ID matches", () => {
  const remote = makeAgent({
    childThreadId: null,
    remoteChild: { environmentId: peerEnvironmentId, threadId: childId, label: "Laptop" },
  });
  const lineage = deriveThreadLineage({
    environmentId,
    thread: makeShell(parentId),
    relatedThreads: [makeShell(childId, { status: "completed" })],
    subagents: [
      remote,
      makeAgent({
        id: NodeId.make("remote-previous"),
        status: "failed",
        childThreadId: null,
        remoteChild: {
          environmentId: peerEnvironmentId,
          threadId: ThreadId.make("previous"),
          label: "Laptop",
        },
      }),
    ],
  });
  const remoteRow = lineage.activeChildren[0];
  assert.deepEqual(remoteRow?.target, {
    kind: "linked-thread",
    viaEnvironmentId: environmentId,
    environmentId: peerEnvironmentId,
    threadId: childId,
    label: "Laptop",
    title: "Review changes",
  });
  assert.equal(remoteRow?.status, "running");
  assert.equal(remoteRow?.stopTarget, null);
  assert.deepEqual(
    lineage.previousChildren.map(({ key, status }) => [key, status]),
    [
      ["desktop:child", "completed"],
      ["laptop:previous", "failed"],
    ],
  );
});

test("keeps projected children when their shells are omitted and shows agents without a child route", () => {
  const lineage = deriveThreadLineage({
    environmentId,
    thread: makeShell(parentId),
    relatedThreads: [],
    subagents: [
      makeAgent({ status: "completed" }),
      makeAgent({
        id: NodeId.make("native-task"),
        origin: "provider_native",
        childThreadId: null,
        status: "pending",
        startedAt: null,
      }),
    ],
  });
  assert.deepEqual(lineage.previousChildren[0]?.target, {
    kind: "thread",
    ref: { environmentId, threadId: childId },
  });
  assert.equal(lineage.previousChildren[0]?.title, "Review changes");
  assert.equal(lineage.activeChildren[0]?.agentKind, "provider-native");
  assert.equal(lineage.activeChildren[0]?.status, "pending");
  assert.equal(lineage.activeChildren[0]?.target, null);
  assert.equal(lineage.activeChildren[0]?.stopTarget, null);
});

test("only offers stops to started, live local delegated children", () => {
  const stop = (agent: Agent, child?: Shell) =>
    resolveThreadLineageStopTarget({ environmentId, parentThreadId: parentId, agent, child });
  const expected = { environmentId, command: { type: "thread.stop", threadId: childId } };
  assert.deepEqual(stop(makeAgent({ status: "pending" })), expected);
  assert.deepEqual(stop(makeAgent({ status: "waiting" })), expected);
  for (const agent of [
    makeAgent({ origin: "provider_native" }),
    makeAgent({ status: "pending", startedAt: null }),
    makeAgent({ status: "completed" }),
    makeAgent({ status: "failed" }),
    makeAgent({ status: "idle" }),
    makeAgent({ status: "cancelled" }),
    makeAgent({ status: "interrupted" }),
    makeAgent({ threadId: childId }),
    makeAgent({ childThreadId: parentId }),
    makeAgent({ childThreadId: null }),
    makeAgent({
      remoteChild: { environmentId: peerEnvironmentId, threadId: childId, label: "Laptop" },
    }),
  ])
    assert.equal(stop(agent), null, JSON.stringify(agent));

  const runningChild = makeShell(childId, {
    activityRunStatus: "running",
    activityRunStartedAt: time,
  });
  assert.deepEqual(stop(makeAgent({ status: "completed" }), runningChild), expected);
  assert.equal(
    stop(
      makeAgent({ status: "completed" }),
      makeShell(childId, { status: "queued", latestRunId: RunId.make("queued") }),
    ),
    null,
  );
  assert.equal(stop(makeAgent(), { ...runningChild, archivedAt: time }), null);
  assert.equal(stop(makeAgent(), { ...runningChild, deletedAt: time }), null);
  assert.equal(stop(makeAgent(), { ...runningChild, creationSource: "provider" }), null);
  const runId = RunId.make("delegation");
  assert.deepEqual(stop(makeAgent({ runId })), {
    ...expected,
    parentCommand: {
      type: "subagent.stop",
      threadId: parentId,
      runId,
      subagentId: NodeId.make("task"),
    },
  });
});

test("labels subagent work and prioritizes pending requests", () => {
  assert.deepEqual(
    ["running", "waiting", "completed", "failed", "rolled_back"].map((status) =>
      threadLineageStatusLabel(status),
    ),
    ["Running", "Waiting", "Done", "Failed", "Stopped"],
  );
  assert.equal(threadLineageStatusLabel("waiting", true), "Needs action");
});

test("surfaces live descendant questions and approvals through their owning threads", () => {
  const grandchildId = ThreadId.make("grandchild");
  const child = makeShell(childId, { status: "waiting", pendingRuntimeRequest: approval });
  const grandchild = makeShell(grandchildId, {
    lineage: { ...child.lineage, parentThreadId: childId },
    status: "running",
    pendingRuntimeRequest: { ...approval, kind: "user_input" },
  });
  const native = makeShell(ThreadId.make("native"), {
    creationSource: "provider",
    status: "waiting",
    pendingRuntimeRequest: approval,
  });
  const finished = makeShell(ThreadId.make("finished"), {
    status: "completed",
    pendingRuntimeRequest: approval,
  });
  assert.deepEqual(
    findRequestingChildren(parentId, [child, grandchild, native, finished]).map(({ id }) => id),
    [childId, grandchildId],
  );
});
