// Follows a linked thread and merges its history without depending on the mobile transport.
import {
  applyThreadHistoryPage,
  applyThreadStreamItem,
  prependThreadHistory,
  type ThreadStreamState,
} from "@t3tools/client-runtime/state/thread-stream";
import {
  EnvironmentAuthorizationError,
  PeerLinkError,
  PeerLinkThreadReadError,
  type OrchestrationV2GetTurnItemResult,
  type OrchestrationV2ThreadHistoryPage,
  type OrchestrationV2ThreadStreamItem,
  type PeerLinkName,
  type PeerLinkThreadHistoryInput,
  type PeerLinkThreadInput,
  type PeerLinkThreadItemInput,
} from "@t3tools/contracts";

import { initialThreadView, type ThreadView } from "./watchThread.ts";

const peerLinkErrorMessages = {
  unsupported: "This machine does not support linked threads.",
  disabled: "Linked environments are disabled on this machine.",
  forbidden: "This session lacks permission for this peer link operation.",
  unknown_link: "This machine no longer has the peer link.",
  expired: "The peer link has expired.",
  rejected: "The linked machine refused the request.",
  unreachable: "Could not reach the linked thread.",
  thread_not_found: "The linked thread could not be found.",
  incompatible: "The linked machine does not support linked thread reads.",
  history_failed: "Could not load earlier turns.",
  query_failed: "Could not load the peer links.",
  disconnected: "The machine is disconnected.",
  cancelled: "The request was cancelled.",
} as const;

/** A peer operation failure with a user-facing message that excludes raw RPC details. */
export class PeerLinkSessionError extends Error {
  readonly code: keyof typeof peerLinkErrorMessages;

  constructor(code: keyof typeof peerLinkErrorMessages) {
    super(peerLinkErrorMessages[code]);
    this.name = "PeerLinkSessionError";
    this.code = code;
  }
}

/** Preserves recognized RPC reasons for callers and discards upstream messages and causes. */
export function sanitizePeerError(error: unknown, fallback: PeerLinkSessionError["code"]) {
  if (error instanceof EnvironmentAuthorizationError) {
    return new PeerLinkSessionError("forbidden");
  }
  if (error instanceof PeerLinkThreadReadError) {
    return new PeerLinkSessionError(error.reason);
  }
  if (error instanceof PeerLinkError && error.reason === "disabled") {
    return new PeerLinkSessionError("disabled");
  }
  return new PeerLinkSessionError(fallback);
}

/**
 * Peer operations on the existing paired session to the machine holding the links.
 * Requests reject with a sanitized `PeerLinkSessionError`.
 */
export interface PeerLinkSession {
  /** Whether the paired daemon advertises the peer-link protocol. The daemon checks each grant. */
  readonly supported: boolean;
  /** Reads unexpired peer names without probing the peers. */
  readonly names: (signal?: AbortSignal) => Promise<{ readonly links: readonly PeerLinkName[] }>;
  /** Follows a linked thread until it ends or the returned function unsubscribes. */
  readonly subscribeThread: (
    target: PeerLinkThreadInput,
    onItems: (items: readonly OrchestrationV2ThreadStreamItem[]) => void,
    onEnd: (error: PeerLinkSessionError) => void,
  ) => () => void;
  /** Reads the page before a linked thread's current history cursor. */
  readonly loadHistory: (
    input: PeerLinkThreadHistoryInput,
    signal?: AbortSignal,
  ) => Promise<OrchestrationV2ThreadHistoryPage>;
  /** Reads the full contents of an item in a linked thread, or returns a null item if absent. */
  readonly getThreadItem: (
    input: PeerLinkThreadItemInput,
    signal?: AbortSignal,
  ) => Promise<OrchestrationV2GetTurnItemResult>;
}

/** A linked thread timeline with a sanitized failure for the current stream. */
export interface PeerThreadView extends ThreadView {
  readonly error: PeerLinkSessionError | null;
}

/** The linked timeline before a session starts. */
export const initialPeerThreadView: PeerThreadView = { ...initialThreadView, error: null };

function needsHistoryRestore(current: ThreadStreamState, previous: ThreadStreamState) {
  if (current.historyCursor === null || current.historyCursor === previous.historyCursor) {
    return false;
  }
  const oldest = previous.projection?.visibleTurnItems[0];
  return (
    oldest !== undefined &&
    !current.projection?.visibleTurnItems.some(
      (row) =>
        row.sourceItemId === oldest.sourceItemId && row.sourceThreadId === oldest.sourceThreadId,
    )
  );
}

/**
 * Watches one linked thread and restores its previously visible history after a new snapshot.
 * Pass the last stream for this target on reconnect. Stopping releases the subscription and any
 * pending history request, and leaves the last published view intact.
 */
export function watchPeerThread(
  session: Pick<PeerLinkSession, "supported" | "subscribeThread" | "loadHistory">,
  target: PeerLinkThreadInput,
  previous: ThreadStreamState,
  publish: (view: PeerThreadView) => void,
) {
  let stream = initialThreadView.stream;
  let snapshotWindow: { sequence: number; cursor: string | null } | undefined;
  let restoreFrom = previous.projection === null ? null : previous;
  let historyStatus: ThreadView["historyStatus"] = "idle";
  let pendingPage: AbortController | undefined;
  let unsubscribe: (() => void) | undefined;
  let stopped = false;

  function stop() {
    if (stopped) return;
    stopped = true;
    pendingPage?.abort();
    unsubscribe?.();
  }

  function end(error: PeerLinkSessionError) {
    const isMissing = error.code === "thread_not_found";
    stop();
    publish({
      status: isMissing ? "missing" : "error",
      stream: isMissing ? initialThreadView.stream : (restoreFrom ?? stream),
      historyStatus: "idle",
      error,
    });
  }

  function publishProjection() {
    const failedRestore = restoreFrom !== null && historyStatus === "error";
    publish({
      status: failedRestore ? "error" : restoreFrom ? "loading" : "live",
      stream: restoreFrom ?? stream,
      historyStatus,
      error: failedRestore ? new PeerLinkSessionError("history_failed") : null,
    });
  }

  async function loadEarlier() {
    if (stopped || pendingPage || stream.historyCursor === null) return;
    const request = new AbortController();
    pendingPage = request;
    historyStatus = "loading";
    publishProjection();
    try {
      const requestedCursors = new Set<string>();
      do {
        const cursor: string | null = stream.historyCursor;
        if (cursor === null || request.signal.aborted) return;
        requestedCursors.add(cursor);
        const page = await session.loadHistory({ ...target, cursor }, request.signal);
        if (request.signal.aborted) return;
        if (
          page.snapshotSequence < (snapshotWindow?.sequence ?? 0) ||
          (page.hasMoreHistory && (!page.nextCursor || requestedCursors.has(page.nextCursor)))
        ) {
          throw new PeerLinkSessionError("history_failed");
        }
        stream = applyThreadHistoryPage(stream, cursor, page);
      } while (restoreFrom && needsHistoryRestore(stream, restoreFrom));
      restoreFrom = null;
      historyStatus = "idle";
    } catch {
      if (request.signal.aborted) return;
      historyStatus = "error";
    } finally {
      if (pendingPage === request) pendingPage = undefined;
    }
    publishProjection();
  }

  if (!session.supported) {
    end(new PeerLinkSessionError("unsupported"));
    return { loadEarlier, stop };
  }

  publish({ ...initialPeerThreadView, stream: previous });
  unsubscribe = session.subscribeThread(
    target,
    (items) => {
      if (stopped) return;
      const before = stream;
      for (const item of items) {
        if (item.kind === "snapshot" && snapshotWindow && item.snapshotSequence < stream.sequence) {
          continue;
        }
        if (
          (item.kind === "snapshot" && item.projection.thread.deletedAt !== null) ||
          (item.kind === "event" &&
            item.sequence > stream.sequence &&
            item.event.type === "thread.deleted")
        ) {
          end(new PeerLinkSessionError("thread_not_found"));
          return;
        }
        const beforeItem = stream;
        stream = applyThreadStreamItem(stream, item);
        if (item.kind !== "snapshot") continue;

        const hasLoadedHistory =
          snapshotWindow?.cursor != null && snapshotWindow.cursor !== beforeItem.historyCursor;
        const isSameWindow =
          snapshotWindow?.sequence === item.snapshotSequence &&
          snapshotWindow.cursor === stream.historyCursor;
        snapshotWindow = { sequence: item.snapshotSequence, cursor: stream.historyCursor };
        if (isSameWindow && hasLoadedHistory && beforeItem.projection) {
          // The daemon refreshes the bounded snapshot as the latest turn streams.
          stream = prependThreadHistory(
            stream,
            {
              items: beforeItem.projection.visibleTurnItems,
              subagents: beforeItem.projection.subagents,
            },
            beforeItem.historyCursor,
          );
        } else if (!isSameWindow) {
          if (hasLoadedHistory) restoreFrom ??= beforeItem;
          pendingPage?.abort();
          pendingPage = undefined;
          historyStatus = "idle";
        }
      }
      if (stream.projection === null || stream === before) return;
      if (restoreFrom && !pendingPage) {
        if (needsHistoryRestore(stream, restoreFrom)) {
          if (historyStatus === "idle") {
            void loadEarlier();
            return;
          }
        } else {
          restoreFrom = null;
        }
      }
      publishProjection();
    },
    (error) => {
      if (!stopped) end(error);
    },
  );
  if (stopped) unsubscribe();
  return { loadEarlier, stop };
}
