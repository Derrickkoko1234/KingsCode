import assert from "node:assert/strict";
import { test } from "node:test";

import {
  isSelectedThread,
  readThreadSelection,
  threadScreenRoute,
  threadSplitRoute,
  usesThreadSplit,
} from "./threadSplit.ts";

const thread = { environmentId: "machine-a", threadId: "thread-a" };

test("switches at 768 logical points in either direction", () => {
  assert.deepEqual([390, 767, 768, 1024, 600].map(usesThreadSplit), [
    false,
    false,
    true,
    true,
    false,
  ]);
});

test("reads only complete machine-scoped selections from route parameters", () => {
  assert.deepEqual(readThreadSelection(thread.environmentId, thread.threadId), thread);
  assert.equal(readThreadSelection(thread.environmentId, undefined), undefined);
  assert.equal(readThreadSelection(undefined, thread.threadId), undefined);
  assert.equal(readThreadSelection(thread.environmentId, [thread.threadId]), undefined);
  assert.equal(readThreadSelection(thread.environmentId, " "), undefined);
});

test("replacing the selected detail highlights exactly the new machine-scoped thread", () => {
  const row = { environmentId: thread.environmentId, id: thread.threadId };
  const otherMachineRow = { ...row, environmentId: "machine-b" };
  assert.equal(isSelectedThread(undefined, row), false);
  assert.equal(isSelectedThread(thread, row), true);
  assert.equal(isSelectedThread(thread, otherMachineRow), false);
  const next = readThreadSelection(otherMachineRow.environmentId, otherMachineRow.id);
  assert.equal(isSelectedThread(next, row), false);
  assert.equal(isSelectedThread(next, otherMachineRow), true);
});

test("canonical thread links open with Inbox as the wide list", () => {
  assert.deepEqual(threadScreenRoute(thread), {
    pathname: "/thread/[environmentId]/[threadId]",
    params: thread,
  });
  assert.deepEqual(threadSplitRoute(thread), {
    pathname: "/(tabs)/(inbox)",
    params: { selectedEnvironmentId: thread.environmentId, selectedThreadId: thread.threadId },
  });
});

test("resizing a project detail keeps its project as the source list", () => {
  const { params } = threadScreenRoute(thread, "project-a");
  assert.deepEqual(threadSplitRoute(params, params.sourceProjectId), {
    pathname: "/workspaces/[environmentId]/[projectId]",
    params: {
      environmentId: thread.environmentId,
      projectId: "project-a",
      selectedEnvironmentId: thread.environmentId,
      selectedThreadId: thread.threadId,
    },
  });
});
