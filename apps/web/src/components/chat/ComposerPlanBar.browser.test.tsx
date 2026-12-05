import {
  NodeId,
  PlanId,
  RunId,
  ThreadId,
  type OrchestrationV2PlanArtifact,
} from "@t3tools/contracts";
import { expect, it } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";

import "~/index.css";

import { render } from "../../../test/render";
import { ComposerBanner } from "./ComposerBanner";
import { ComposerPlanBar, type TodoListPlanArtifact } from "./ComposerPlanBar";

function makePlan(
  steps: ReadonlyArray<{ id: string; text: string; status: "pending" | "running" | "completed" }>,
): TodoListPlanArtifact {
  const allDone = steps.length > 0 && steps.every((step) => step.status === "completed");
  const plan: OrchestrationV2PlanArtifact = {
    id: PlanId.make("plan-1"),
    threadId: ThreadId.make("thread-1"),
    runId: RunId.make("run-1"),
    nodeId: NodeId.make("node-plan-1"),
    status: allDone ? "completed" : "active",
    kind: "todo_list",
    steps,
  };
  return plan;
}

it("starts collapsed on the active step and expands into the full checklist on click", async () => {
  await using screen = await render(
    <ComposerBanner.Column>
      <ComposerPlanBar
        plan={makePlan([
          { id: "s1", text: "Fix protocol drift", status: "completed" },
          { id: "s2", text: "Merge PRs into main", status: "running" },
          { id: "s3", text: "Trigger release 0.2.4", status: "pending" },
        ])}
      />
    </ComposerBanner.Column>,
  );

  const toggle = screen.getByRole("button", { name: /Merge PRs into main/i });
  expect(toggle.element().getAttribute("aria-expanded")).toBe("false");
  expect(screen.container.textContent).toContain("1/3");
  expect(screen.container.textContent).not.toContain("Trigger release 0.2.4");

  await userEvent.click(toggle);
  expect(toggle.element().getAttribute("aria-expanded")).toBe("true");
  expect(screen.container.textContent).toContain("Fix protocol drift");
  expect(screen.container.textContent).toContain("Trigger release 0.2.4");

  await userEvent.click(toggle);
  expect(toggle.element().getAttribute("aria-expanded")).toBe("false");
});

it("allows dismissing once all tasks are completed", async () => {
  await using screen = await render(
    <ComposerBanner.Column>
      <ComposerPlanBar
        plan={makePlan([
          { id: "s1", text: "Fix protocol drift", status: "completed" },
          { id: "s2", text: "Merge PRs into main", status: "completed" },
        ])}
      />
    </ComposerBanner.Column>,
  );

  expect(screen.container.textContent).toContain("2/2");
  expect(screen.container.textContent).toContain("All tasks completed");

  const dismiss = screen.getByRole("button", { name: "Dismiss completed tasks", exact: true });
  await userEvent.click(dismiss);
  expect(screen.container.querySelector("[data-composer-plan-bar]")).toBeNull();
});
