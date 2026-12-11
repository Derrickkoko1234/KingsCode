/** A thread selection is scoped to its machine, including in the unified Inbox. */
export interface ThreadSelection {
  readonly environmentId: string;
  readonly threadId: string;
}

/** Uses logical window points so iPad multitasking and Android resizing use the same layout. */
export function usesThreadSplit(windowWidth: number): boolean {
  return windowWidth >= 768;
}

/** Reads the selected thread from either a native route or the list's query parameters. */
export function readThreadSelection(
  environmentId: string | string[] | undefined,
  threadId: string | string[] | undefined,
): ThreadSelection | undefined {
  if (
    typeof environmentId === "string" &&
    environmentId.length > 0 &&
    environmentId === environmentId.trim() &&
    typeof threadId === "string" &&
    threadId.length > 0 &&
    threadId === threadId.trim()
  ) {
    return { environmentId, threadId };
  }
}

/** Highlights only the matching thread and machine, even if another machine has the same ID. */
export function isSelectedThread(
  selected: ThreadSelection | undefined,
  thread: { readonly environmentId: string; readonly id: string },
): boolean {
  return selected?.environmentId === thread.environmentId && selected.threadId === thread.id;
}

/** The phone route keeps the originating project so an expanded window can return to it. */
export function threadScreenRoute(thread: ThreadSelection, sourceProjectId?: string) {
  return {
    pathname: "/thread/[environmentId]/[threadId]" as const,
    params: { ...thread, ...(sourceProjectId ? { sourceProjectId } : {}) },
  };
}

/** Routes a wide thread entry point to its source project or to the unified Inbox. */
export function threadSplitRoute(thread: ThreadSelection, sourceProjectId?: string) {
  const params = { selectedEnvironmentId: thread.environmentId, selectedThreadId: thread.threadId };
  if (sourceProjectId) {
    return {
      pathname: "/workspaces/[environmentId]/[projectId]" as const,
      params: { ...params, environmentId: thread.environmentId, projectId: sourceProjectId },
    };
  }
  return { pathname: "/(tabs)/(inbox)" as const, params };
}
