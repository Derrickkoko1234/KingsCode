import {
  NodeId,
  PlanId,
  RunId,
  ThreadId,
  type OrchestrationV2PlanArtifact,
} from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import { selectComposerTodoPlan } from "./ComposerPlanBar";

function todoPlan(
  id: string,
  runId: string,
  status: "active" | "completed" | "superseded",
  stepTexts: string[] = ["First step"],
): OrchestrationV2PlanArtifact {
  return {
    id: PlanId.make(id),
    threadId: ThreadId.make("thread-1"),
    runId: RunId.make(runId),
    nodeId: NodeId.make(`node-${id}`),
    status,
    kind: "todo_list",
    steps: stepTexts.map((text, index) => ({
      id: `${id}-step-${index}`,
      text,
      status: status === "completed" ? "completed" : index === 0 ? "running" : "pending",
    })),
  };
}

describe("selectComposerTodoPlan", () => {
  it("returns the latest active todo_list plan", () => {
    const older = todoPlan("plan-1", "run-1", "completed");
    const active = todoPlan("plan-2", "run-2", "active", ["Merge PRs", "Cut release"]);
    expect(selectComposerTodoPlan([older, active], RunId.make("run-2"))).toEqual(active);
  });

  it("keeps a completed todo_list visible while it belongs to the latest run", () => {
    const done = todoPlan("plan-1", "run-1", "completed", ["Merge PRs"]);
    expect(selectComposerTodoPlan([done], RunId.make("run-1"))).toEqual(done);
    expect(selectComposerTodoPlan([done], RunId.make("run-2"))).toBeNull();
  });

  it("ignores proposed_plan entries and empty checklists", () => {
    const proposed: OrchestrationV2PlanArtifact = {
      id: PlanId.make("proposed-1"),
      threadId: ThreadId.make("thread-1"),
      runId: RunId.make("run-1"),
      nodeId: NodeId.make("node-proposed-1"),
      status: "active",
      kind: "proposed_plan",
      markdown: "# Plan",
    };
    const empty = todoPlan("plan-empty", "run-1", "active", []);
    expect(selectComposerTodoPlan([proposed, empty], RunId.make("run-1"))).toBeNull();
  });
});
