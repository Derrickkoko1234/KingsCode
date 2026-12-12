import assert from "node:assert/strict";
import { test } from "node:test";
import type { GitActionProgressEvent, VcsRef, VcsStatusResult } from "@t3tools/contracts";

import {
  actionIncludesCommit,
  availableGitActions,
  branchSwitchTarget,
  commitFilePathsError,
  deselectAfterStagingHunk,
  gitActionProgressLabel,
  newBranchName,
} from "./threadGitActions.ts";

const status: VcsStatusResult = {
  isRepo: true,
  hasPrimaryRemote: true,
  isDefaultRef: false,
  refName: "feature/mobile",
  hasWorkingTreeChanges: false,
  workingTree: { files: [], insertions: 0, deletions: 0 },
  hasUpstream: true,
  aheadCount: 0,
  behindCount: 0,
  pr: null,
};

test("offers web's quick commit stack and preserves the standalone commit action", () => {
  const dirty = { ...status, hasWorkingTreeChanges: true };
  assert.deepEqual(availableGitActions(dirty).stacked, ["commit", "commit_push_pr"]);
  assert.deepEqual(availableGitActions({ ...dirty, isDefaultRef: true }).stacked, [
    "commit",
    "commit_push",
  ]);
  const pr = {
    number: 3,
    title: "Mobile changes",
    url: "https://example.com/pull/3",
    baseRef: "main",
    headRef: "feature/mobile",
    state: "open",
  } as const;
  assert.deepEqual(availableGitActions({ ...dirty, pr }).stacked, ["commit", "commit_push"]);
  assert.deepEqual(availableGitActions({ ...dirty, refName: null }).stacked, ["commit"]);
  assert.deepEqual(
    availableGitActions({ ...dirty, hasPrimaryRemote: false, hasUpstream: false }).stacked,
    ["commit"],
  );
  assert.deepEqual(availableGitActions({ ...dirty, behindCount: 1 }).stacked, ["commit"]);
  assert.equal(actionIncludesCommit("commit_push_pr"), true);
  assert.equal(actionIncludesCommit("create_pr"), false);
});

test("gates standalone push and PR creation on local commits and upstream state", () => {
  assert.deepEqual(availableGitActions({ ...status, aheadCount: 2 }).stacked, [
    "push",
    "create_pr",
  ]);
  assert.deepEqual(availableGitActions({ ...status, aheadOfDefaultCount: 1 }).stacked, [
    "create_pr",
  ]);
  assert.deepEqual(availableGitActions({ ...status, aheadCount: 2, behindCount: 1 }).stacked, []);
  assert.deepEqual(availableGitActions({ ...status, isRepo: false, aheadCount: 2 }).stacked, []);
});

test("offers pull only for an attached clean branch that can fast-forward", () => {
  assert.equal(availableGitActions({ ...status, behindCount: 2 }).canPull, true);
  assert.equal(availableGitActions({ ...status, behindCount: 2, aheadCount: 1 }).canPull, false);
  assert.equal(
    availableGitActions({ ...status, behindCount: 2, hasWorkingTreeChanges: true }).canPull,
    false,
  );
  assert.equal(availableGitActions({ ...status, behindCount: 2, refName: null }).canPull, false);
  assert.equal(
    availableGitActions({ ...status, behindCount: 2, hasUpstream: false }).canPull,
    false,
  );
  assert.equal(availableGitActions(null).canPull, false);
});

test("normalizes a new branch the same way as web and rejects blanks and exact duplicates", () => {
  const existing: VcsRef = {
    name: "feature/new-branch",
    current: false,
    isDefault: false,
    worktreePath: null,
  };
  assert.equal(newBranchName("  feature/new\t branch  ", []), "feature/new-branch");
  assert.equal(newBranchName("feature/new branch", [existing]), null);
  assert.equal(newBranchName("  \t ", []), null);
});

test("never sends a file selection the daemon would broaden", () => {
  const files = [{ path: "src/app.ts" }, { path: "src/*.ts" }, { path: "README.md" }];
  assert.equal(commitFilePathsError(["src/app.ts", "README.md"], files), null);
  assert.match(commitFilePathsError([], files) ?? "", /selected files changed/u);
  assert.match(commitFilePathsError(["gone.ts"], files) ?? "", /selected files changed/u);
  assert.match(commitFilePathsError(["src/*.ts"], files) ?? "", /can’t be staged by name/u);
});

test("deselects only the file whose hunk was staged", () => {
  const files = [{ path: "a.ts" }, { path: "b.ts" }, { path: "c.ts" }];
  assert.deepEqual([...deselectAfterStagingHunk(undefined, files, "b.ts")], ["a.ts", "c.ts"]);
  const selected = new Set(["a.ts", "b.ts"]);
  assert.deepEqual([...deselectAfterStagingHunk(selected, files, "b.ts")], ["a.ts"]);
  assert.deepEqual([...selected], ["a.ts", "b.ts"]);
});

test("keeps branch switches in their checkout unless web moves the thread", () => {
  const project = "/repositories/main/packages/mobile";
  const worktree = "/worktrees/mobile";
  assert.deepEqual(
    branchSwitchTarget({ worktreePath: null, isDefault: false }, project, worktree),
    {
      cwd: worktree,
      worktreePath: worktree,
    },
  );
  assert.deepEqual(branchSwitchTarget({ worktreePath: null, isDefault: true }, project, worktree), {
    cwd: project,
    worktreePath: null,
  });
  assert.deepEqual(
    branchSwitchTarget({ worktreePath: "/repositories/main", isDefault: false }, project, worktree),
    {
      cwd: "/repositories/main",
      worktreePath: null,
    },
  );
  assert.deepEqual(
    branchSwitchTarget({ worktreePath: "/worktrees/docs", isDefault: false }, project, worktree),
    {
      cwd: "/worktrees/docs",
      worktreePath: "/worktrees/docs",
    },
  );
});

test("presents streamed labels, hook output, and terminal results", () => {
  const base = { action: "commit_push", actionId: "action-1", cwd: "/repositories/main" } as const;
  const events: readonly GitActionProgressEvent[] = [
    { ...base, kind: "action_started", phases: ["commit", "push"] },
    { ...base, kind: "phase_started", phase: "commit", label: "Generating commit message…" },
    { ...base, kind: "hook_started", hookName: "pre-commit" },
    { ...base, kind: "hook_output", hookName: "pre-commit", stream: "stdout", text: "Lint passed" },
    { ...base, kind: "hook_finished", hookName: "pre-commit", exitCode: 0, durationMs: 100 },
    {
      ...base,
      kind: "action_finished",
      result: {
        action: base.action,
        branch: { status: "skipped_not_requested" },
        commit: { status: "created" },
        push: { status: "pushed" },
        pr: { status: "skipped_not_requested" },
        toast: { title: "Committed and pushed changes", cta: { kind: "none" } },
      },
    },
    { ...base, kind: "action_failed", phase: null, message: "Push was rejected." },
  ];
  assert.deepEqual(events.map(gitActionProgressLabel), [
    "Starting Git action…",
    "Generating commit message…",
    "Running pre-commit hook…",
    "Lint passed",
    "pre-commit hook exited with code 0",
    "Committed and pushed changes",
    "Push was rejected.",
  ]);
});
