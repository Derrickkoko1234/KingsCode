import assert from "node:assert/strict";
import { test } from "node:test";
import {
  EnvironmentAuthorizationError,
  EnvironmentId,
  EventId,
  PeerLinkThreadReadError,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2ThreadHistoryPage,
  type OrchestrationV2ThreadStreamItem,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";

import {
  v2MessageRow,
  v2Now,
  v2Projection,
  v2ThreadId,
} from "../../../packages/client-runtime/src/state/orchestrationV2TestFixtures.ts";
import {
  initialPeerThreadView,
  PeerLinkSessionError,
  sanitizePeerError,
  watchPeerThread,
  type PeerLinkSession,
  type PeerThreadView,
} from "./watchPeerThread.ts";

const target = { environmentId: EnvironmentId.make("peer"), threadId: v2ThreadId };

const older = v2MessageRow("Older", 1);
const recent = v2MessageRow("Recent", 2);
const latest = v2MessageRow("Latest", 3);

function snapshot(
  snapshotSequence: number,
  historyCursor: string | null,
  ...rows: OrchestrationV2ProjectedTurnItem[]
): OrchestrationV2ThreadStreamItem {
  return {
    kind: "snapshot",
    snapshotSequence,
    historyCursor,
    hasMoreHistory: historyCursor !== null,
    projection: {
      ...v2Projection,
      turnItems: rows.map(({ item }) => item),
      visibleTurnItems: rows,
    },
  };
}

function historyPage(
  snapshotSequence: number,
  nextCursor: string | null,
  ...items: OrchestrationV2ProjectedTurnItem[]
): OrchestrationV2ThreadHistoryPage {
  return { snapshotSequence, items, nextCursor, hasMoreHistory: nextCursor !== null };
}

function makeSession(loadHistory: PeerLinkSession["loadHistory"]) {
  let receive: Parameters<PeerLinkSession["subscribeThread"]>[1] | undefined;
  let end: Parameters<PeerLinkSession["subscribeThread"]>[2] | undefined;
  let unsubscribeCount = 0;
  const session: Parameters<typeof watchPeerThread>[0] = {
    supported: true,
    subscribeThread(input, onItems, onEnd) {
      assert.deepEqual(input, target);
      receive = onItems;
      end = onEnd;
      return () => {
        unsubscribeCount += 1;
      };
    },
    loadHistory,
  };
  return {
    session,
    send: (...items: OrchestrationV2ThreadStreamItem[]) => receive?.(items),
    fail: (code: PeerLinkSessionError["code"]) => end?.(new PeerLinkSessionError(code)),
    unsubscribeCount: () => unsubscribeCount,
  };
}

function visibleIds(view: PeerThreadView) {
  return view.stream.projection?.visibleTurnItems.map((row) => row.sourceItemId);
}

test("keeps paged rows across bounded live snapshots and applies live events only once", async () => {
  const source = makeSession(async (input) => {
    assert.deepEqual(input, { ...target, cursor: "before-recent" });
    return historyPage(4, "before-older", older, recent);
  });
  let view = initialPeerThreadView;
  const watcher = watchPeerThread(source.session, target, view.stream, (next) => {
    view = next;
  });
  source.send(snapshot(4, "before-recent", recent), { kind: "synchronized" });
  await watcher.loadEarlier();
  source.send(snapshot(4, "before-recent", recent, latest));
  assert.deepEqual(visibleIds(view), ["Older", "Recent", "Latest"]);
  assert.equal(view.stream.historyCursor, "before-older");

  function rename(title: string): OrchestrationV2ThreadStreamItem {
    return {
      kind: "event",
      sequence: 5,
      event: {
        id: EventId.make("rename"),
        type: "thread.metadata-updated",
        occurredAt: v2Now,
        threadId: v2ThreadId,
        payload: { ...v2Projection.thread, title },
      },
    };
  }
  source.send(rename("Live title"), rename("Duplicate"), snapshot(4, "before-recent", recent));
  assert.deepEqual(visibleIds(view), ["Older", "Recent", "Latest"]);
  assert.equal(view.stream.projection?.thread.title, "Live title");
  watcher.stop();
});

test("restores previously visible history through the current peer snapshot", async () => {
  const original = makeSession(async () => historyPage(4, null, older));
  let view = initialPeerThreadView;
  const originalWatcher = watchPeerThread(original.session, target, view.stream, (next) => {
    view = next;
  });
  original.send(snapshot(4, "before-recent", recent));
  await originalWatcher.loadEarlier();
  originalWatcher.stop();

  const cursors: string[] = [];
  const reconnected = makeSession(async ({ cursor }) => {
    cursors.push(cursor);
    return cursor === "before-latest"
      ? historyPage(6, "before-recent", recent)
      : historyPage(6, null, older);
  });
  const restored = Promise.withResolvers<void>();
  const watcher = watchPeerThread(reconnected.session, target, view.stream, (next) => {
    view = next;
    if (view.status === "live") restored.resolve();
  });
  reconnected.send(snapshot(6, "before-latest", latest));
  assert.equal(view.status, "loading");
  assert.deepEqual(visibleIds(view), ["Older", "Recent"]);
  await restored.promise;
  assert.deepEqual(cursors, ["before-latest", "before-recent"]);
  assert.deepEqual(visibleIds(view), ["Older", "Recent", "Latest"]);
  assert.equal(view.stream.historyCursor, null);
  watcher.stop();
});

test("discards pages from superseded snapshot revisions and after stopping", async () => {
  const firstPage = Promise.withResolvers<OrchestrationV2ThreadHistoryPage>();
  const lastPage = Promise.withResolvers<OrchestrationV2ThreadHistoryPage>();
  const signals: (AbortSignal | undefined)[] = [];
  const source = makeSession(({ cursor }, signal) => {
    assert.equal(cursor, "before-recent");
    signals.push(signal);
    return signals.length === 1 ? firstPage.promise : lastPage.promise;
  });
  let view = initialPeerThreadView;
  const watcher = watchPeerThread(source.session, target, view.stream, (next) => {
    view = next;
  });
  source.send(snapshot(4, "before-recent", recent));
  const superseded = watcher.loadEarlier();
  await watcher.loadEarlier();
  assert.equal(signals.length, 1);
  source.send(snapshot(6, "before-recent", latest));
  assert.equal(signals[0]?.aborted, true);
  const stopped = watcher.loadEarlier();
  firstPage.resolve(historyPage(4, null, older));
  await superseded;
  assert.deepEqual(visibleIds(view), ["Latest"]);
  assert.equal(view.historyStatus, "loading");
  watcher.stop();
  watcher.stop();
  assert.equal(source.unsubscribeCount(), 1);
  assert.equal(signals[1]?.aborted, true);
  const lastView = view;
  lastPage.resolve(historyPage(6, null, recent));
  source.send(snapshot(7, null, older));
  source.fail("unreachable");
  await stopped;
  assert.equal(view, lastView);
});

test("keeps the cursor on a stale or non-advancing page and lets the reader try again", async () => {
  const pages = [
    historyPage(3, null, older),
    historyPage(4, "before-recent", older),
    historyPage(4, null, older),
  ];
  const source = makeSession(async () => {
    const page = pages.shift();
    assert.ok(page);
    return page;
  });
  let view = initialPeerThreadView;
  const watcher = watchPeerThread(source.session, target, view.stream, (next) => {
    view = next;
  });
  source.send(snapshot(4, "before-recent", recent));
  for (let attempt = 0; attempt < 2; attempt += 1) {
    await watcher.loadEarlier();
    assert.equal(view.historyStatus, "error");
    assert.equal(view.stream.historyCursor, "before-recent");
    assert.deepEqual(visibleIds(view), ["Recent"]);
  }
  await watcher.loadEarlier();
  assert.equal(view.historyStatus, "idle");
  assert.deepEqual(visibleIds(view), ["Older", "Recent"]);
  watcher.stop();
});

test("keeps the last view on a peer failure and clears it when the thread is missing", () => {
  const source = makeSession(async () => {
    assert.fail("Unexpected history request.");
  });
  let view = initialPeerThreadView;
  const watcher = watchPeerThread(source.session, target, view.stream, (next) => {
    view = next;
  });
  source.send(snapshot(4, null, recent));
  source.fail("unreachable");
  assert.equal(view.status, "error");
  assert.equal(view.error?.code, "unreachable");
  assert.deepEqual(visibleIds(view), ["Recent"]);
  watcher.stop();
  assert.equal(source.unsubscribeCount(), 1);

  const replacement = makeSession(source.session.loadHistory);
  watchPeerThread(replacement.session, target, view.stream, (next) => {
    view = next;
  });
  replacement.fail("thread_not_found");
  assert.equal(view.status, "missing");
  assert.equal(view.stream.projection, null);
  assert.equal(replacement.unsubscribeCount(), 1);
});

test("reports unsupported without opening the peer stream", async () => {
  let view = initialPeerThreadView;
  const watcher = watchPeerThread(
    {
      supported: false,
      subscribeThread: () => assert.fail("Unexpected subscription."),
      loadHistory: async () => assert.fail("Unexpected history request."),
    },
    target,
    view.stream,
    (next) => {
      view = next;
    },
  );
  assert.equal(view.error?.code, "unsupported");
  await watcher.loadEarlier();
  watcher.stop();
});

test("keeps peer error codes without exposing upstream text or causes", async () => {
  const upstream = new PeerLinkThreadReadError({
    reason: "expired",
    label: "private machine label",
    message: "private upstream message",
    cause: new Error("private upstream cause"),
  });
  await assert.rejects(Effect.runPromise(Effect.fail(upstream)), (failure: unknown) => {
    const sanitized = sanitizePeerError(failure, "unreachable");
    assert.equal(sanitized.code, "expired");
    assert.equal(sanitized.message, "The peer link has expired.");
    assert.equal(sanitized.cause, undefined);
    return true;
  });
  const forbidden = new EnvironmentAuthorizationError({
    requiredScope: "access:write",
    message: "private auth details",
  });
  assert.equal(sanitizePeerError(forbidden, "unreachable").code, "forbidden");
  const unknown = sanitizePeerError(new Error("private unknown failure"), "query_failed");
  assert.equal(unknown.message, "Could not load the peer links.");
});
