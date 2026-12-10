import type {
  GitActionProgressEvent,
  GitStackedAction,
  VcsRef,
  VcsStatusResult,
} from "@t3tools/contracts";
import { sanitizeNewRefName } from "@t3tools/shared/git";
import { workspaceRelativeFilePath } from "@t3tools/shared/path";

/** Mirrors the web quick action and menu guards for the requested Git actions. */
export function availableGitActions(status: VcsStatusResult | null | undefined) {
  const stacked: GitStackedAction[] = [];
  if (!status?.isRepo) return { stacked, canPull: false };

  const { aheadCount, behindCount, hasPrimaryRemote, hasUpstream, hasWorkingTreeChanges } = status;
  if (hasWorkingTreeChanges) stacked.push("commit");
  if (status.refName === null) return { stacked, canPull: false };

  const hasOpenRequest = status.pr?.state === "open";
  const isAhead = aheadCount > 0;
  const hasDefaultBranchDelta = (status.aheadOfDefaultCount ?? aheadCount) > 0;
  const isBehind = behindCount > 0;
  if (!isBehind && (hasPrimaryRemote || hasUpstream)) {
    if (hasWorkingTreeChanges) {
      stacked.push(hasOpenRequest || status.isDefaultRef ? "commit_push" : "commit_push_pr");
    }
    if (
      isAhead &&
      (hasPrimaryRemote || (!hasWorkingTreeChanges && (hasOpenRequest || status.isDefaultRef)))
    ) {
      stacked.push("push");
    }
    if (
      !hasOpenRequest &&
      ((hasPrimaryRemote && hasDefaultBranchDelta) ||
        (!hasWorkingTreeChanges &&
          !status.isDefaultRef &&
          (isAhead || (hasUpstream && hasDefaultBranchDelta))))
    ) {
      stacked.push("create_pr");
    }
  }
  return { stacked, canPull: !hasWorkingTreeChanges && hasUpstream && !isAhead && isBehind };
}

/** Identifies which stacked actions take the optional commit message. */
export function actionIncludesCommit(action: GitStackedAction): boolean {
  return action === "commit" || action === "commit_push" || action === "commit_push_pr";
}

/** Uses the same normalization and exact-match guard as the web branch picker. */
export function newBranchName(query: string, refs: readonly VcsRef[]): string | null {
  const name = sanitizeNewRefName(query);
  return name && !refs.some((ref) => ref.name === name) ? name : null;
}

/** Resolves where web would check out a ref or reuse its confirmed worktree. */
export function branchSwitchTarget(
  ref: Pick<VcsRef, "worktreePath" | "isDefault">,
  projectCwd: string,
  worktreePath: string | null,
  projectCheckoutRoot?: string,
) {
  if (ref.worktreePath) {
    const isProjectCheckout = projectCheckoutRoot
      ? workspaceRelativeFilePath(projectCheckoutRoot, ref.worktreePath) === "."
      : workspaceRelativeFilePath(projectCwd, ref.worktreePath) !== null;
    return { cwd: ref.worktreePath, worktreePath: isProjectCheckout ? null : ref.worktreePath };
  }
  const nextWorktreePath = ref.isDefault ? null : worktreePath;
  return { cwd: nextWorktreePath ?? projectCwd, worktreePath: nextWorktreePath };
}

/** Converts the action stream's events to text that can be shown and announced on mobile. */
export function gitActionProgressLabel(event: GitActionProgressEvent): string {
  switch (event.kind) {
    case "action_started":
      return "Starting Git action…";
    case "phase_started":
      return event.label;
    case "hook_started":
      return `Running ${event.hookName} hook…`;
    case "hook_output":
      return event.text;
    case "hook_finished":
      return event.exitCode === null
        ? `${event.hookName} hook finished`
        : `${event.hookName} hook exited with code ${event.exitCode}`;
    case "action_finished":
      return event.result.toast.title;
    case "action_failed":
      return event.message;
  }
}
