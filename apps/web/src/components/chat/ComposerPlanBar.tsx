/**
 * Collapsible checklist accordion attached above the chat composer, showing live task
 * progress from agent step updates (`update_steps`, `TodoWrite`, and ACP/Codex plans).
 */
import type { OrchestrationV2PlanArtifact, RunId } from "@t3tools/contracts";
import { useGT } from "gt-react";
import { CheckCircle2Icon, CircleIcon, ListTodoIcon, LoaderCircleIcon } from "lucide-react";
import { useId, useState } from "react";

import { cn } from "~/lib/utils";
import { ComposerBanner } from "./ComposerBanner";

export type TodoListPlanArtifact = Extract<
  OrchestrationV2PlanArtifact,
  { readonly kind: "todo_list" }
>;

/**
 * Picks the checklist to show above the composer: the newest non-empty `todo_list` plan
 * while it is active, or once completed if it belongs to the thread's latest run.
 */
export function selectComposerTodoPlan(
  plans: ReadonlyArray<OrchestrationV2PlanArtifact> | undefined,
  latestRunId: RunId | null,
): TodoListPlanArtifact | null {
  if (!plans || plans.length === 0) return null;
  for (let index = plans.length - 1; index >= 0; index -= 1) {
    const plan = plans[index];
    if (!plan || plan.kind !== "todo_list" || plan.steps.length === 0) continue;
    if (plan.status === "active") return plan;
    if (plan.status === "completed" && latestRunId !== null && plan.runId === latestRunId) {
      return plan;
    }
    return null;
  }
  return null;
}

/** Attached accordion bar displaying the active thread's step checklist above the composer. */
export function ComposerPlanBar({ plan }: { readonly plan: TodoListPlanArtifact }) {
  const gt = useGT();
  const listId = useId();
  const [expanded, setExpanded] = useState(false);
  const [dismissedPlanId, setDismissedPlanId] = useState<string | null>(null);

  const completedCount = plan.steps.filter((step) => step.status === "completed").length;
  const totalCount = plan.steps.length;
  const allCompleted = totalCount > 0 && completedCount === totalCount;

  if (allCompleted && dismissedPlanId === plan.id) return null;

  const activeStep =
    plan.steps.find((step) => step.status === "running") ??
    plan.steps.find((step) => step.status === "pending");
  const summaryText = allCompleted
    ? gt("All tasks completed")
    : (activeStep?.text ?? gt("Tasks in progress"));

  return (
    <ComposerBanner.Attachment
      data-composer-plan-bar="true"
      className="transition-opacity duration-150 ease-out starting:opacity-0 motion-reduce:transition-none"
    >
      <ComposerBanner.Root
        density="comfortable"
        data-chat-composer-collapsed-controls="true"
        data-composer-plan-expanded={expanded ? "true" : "false"}
      >
        <ComposerBanner.Row
          render={<button type="button" />}
          aria-expanded={expanded}
          aria-controls={listId}
          onPointerDown={(event) => event.preventDefault()}
          onClick={() => setExpanded((value) => !value)}
        >
          <ComposerBanner.Icon>
            {allCompleted ? <CheckCircle2Icon className="text-success" /> : <ListTodoIcon />}
          </ComposerBanner.Icon>
          <ComposerBanner.Content className="min-w-0">
            <span className="shrink-0 font-medium text-muted-foreground">
              {gt("Tasks", { $context: "noun, label for the agent's live step checklist" })}
            </span>
            <ComposerBanner.Separator />
            <span className="min-w-0 truncate text-foreground">{summaryText}</span>
          </ComposerBanner.Content>
          <ComposerBanner.Actions className="gap-0">
            <ComposerBanner.Count>
              {completedCount}/{totalCount}
            </ComposerBanner.Count>
            <ComposerBanner.ToggleIcon expanded={expanded} />
            {allCompleted ? (
              <ComposerBanner.Dismiss
                render={<span role="button" tabIndex={0} />}
                aria-label={gt("Dismiss completed tasks")}
                title={gt("Dismiss completed tasks")}
                data-composer-plan-dismiss="true"
                onClick={(event) => {
                  event.preventDefault();
                  event.stopPropagation();
                  setDismissedPlanId(plan.id);
                }}
                onKeyDown={(event) => {
                  if (event.key !== "Enter" && event.key !== " ") return;
                  event.preventDefault();
                  event.stopPropagation();
                  setDismissedPlanId(plan.id);
                }}
              />
            ) : null}
          </ComposerBanner.Actions>
        </ComposerBanner.Row>
        {expanded ? (
          <ComposerBanner.Scroll className="mt-1">
            <ComposerBanner.Children
              id={listId}
              render={<ol />}
              aria-label={gt("Task steps")}
              className="gap-0.5 pb-0.5"
            >
              {plan.steps.map((step) => (
                <ComposerBanner.Row
                  key={step.id}
                  render={<li />}
                  data-plan-step-status={step.status}
                  className="items-start py-0.5"
                >
                  <ComposerBanner.Icon className="mt-0.5">
                    {step.status === "completed" ? (
                      <CheckCircle2Icon className="text-success" />
                    ) : step.status === "running" ? (
                      <LoaderCircleIcon className="animate-spin text-info-foreground motion-reduce:animate-none" />
                    ) : (
                      <CircleIcon className="text-muted-foreground/60" />
                    )}
                  </ComposerBanner.Icon>
                  <ComposerBanner.Content className="whitespace-normal wrap-anywhere leading-4">
                    <span
                      className={cn(
                        step.status === "completed" && "text-muted-foreground line-through",
                        step.status === "running" && "font-medium text-foreground",
                        step.status === "pending" && "text-muted-foreground",
                      )}
                    >
                      {step.text}
                    </span>
                  </ComposerBanner.Content>
                </ComposerBanner.Row>
              ))}
            </ComposerBanner.Children>
          </ComposerBanner.Scroll>
        ) : null}
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  );
}
