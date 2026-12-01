import {
  BrowserProfileId,
  PreviewTabId,
  ThreadId,
  type PreviewEvent,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import { describe, expect, it, vi } from "vite-plus/test";

import { createKingsCodePreviewRegistry } from "./kingsCodePreview";

describe("createKingsCodePreviewRegistry", () => {
  it("isolates tabs per thread, tracks monotonic revisions, and emits lifecycle events", async () => {
    let seq = 0;
    const registry = createKingsCodePreviewRegistry({
      serverEpoch: "epoch-test",
      createTabId: () => `tab-${++seq}`,
      now: () => `2026-01-01T00:00:0${seq}.000Z`,
      clearProfileData: async () => undefined,
    });

    const threadA = ThreadId.make("thread-a");
    const threadB = ThreadId.make("thread-b");

    const received: PreviewEvent[] = [];
    const fiber = Effect.runFork(
      Stream.runForEach(Stream.take(registry.subscribeEvents(), 6), (event) =>
        Effect.sync(() => {
          received.push(event);
        }),
      ),
    );
    // Let the stream callback attach.
    await Promise.resolve();

    const snapA = await Effect.runPromise(
      registry.open({
        threadId: threadA,
        url: "localhost:5173",
        profileId: BrowserProfileId.make("default"),
      }),
    );
    expect(snapA.tabId).toBe("tab-1");
    expect(snapA.navStatus).toEqual({
      _tag: "Loading",
      url: "http://localhost:5173/",
      title: "",
    });

    const snapB = await Effect.runPromise(registry.open({ threadId: threadB }));
    expect(snapB.tabId).toBe("tab-2");
    expect(snapB.navStatus).toEqual({ _tag: "Idle" });

    await Effect.runPromise(
      registry.reportStatus({
        threadId: threadA,
        tabId: snapA.tabId,
        navStatus: { _tag: "Success", url: "http://localhost:5173/", title: "App" },
        canGoBack: true,
        canGoForward: false,
      }),
    );

    const resized = await Effect.runPromise(
      registry.resize({
        threadId: threadA,
        tabId: snapA.tabId,
        viewport: { _tag: "freeform", width: 390, height: 844 },
      }),
    );
    expect(resized.viewport).toEqual({ _tag: "freeform", width: 390, height: 844 });

    await Effect.runPromise(
      registry.reportStatus({
        threadId: threadA,
        tabId: snapA.tabId,
        navStatus: {
          _tag: "LoadFailed",
          url: "http://localhost:5173/",
          title: "",
          code: -102,
          description: "Connection refused",
        },
        canGoBack: true,
        canGoForward: false,
      }),
    );

    const listA = await Effect.runPromise(registry.list({ threadId: threadA }));
    const listB = await Effect.runPromise(registry.list({ threadId: threadB }));
    expect(listA.sessions).toHaveLength(1);
    expect(listB.sessions).toHaveLength(1);
    expect(listA.serverEpoch).toBe("epoch-test");
    expect(listA.revision).toBe(5);

    await Effect.runPromise(registry.close({ threadId: threadA, tabId: snapA.tabId }));
    await Effect.runPromise(Fiber.join(fiber));

    expect(received.map((event) => event.type)).toEqual([
      "opened",
      "opened",
      "navigated",
      "resized",
      "failed",
      "closed",
    ]);
    expect(received.map((event) => event.revision)).toEqual([1, 2, 3, 4, 5, 6]);

    const afterCloseA = await Effect.runPromise(registry.list({ threadId: threadA }));
    expect(afterCloseA.sessions).toEqual([]);
  });

  it("rejects disallowed URL schemes and unknown tabs, and forwards profile clearing", async () => {
    const clearProfileData = vi.fn(async () => undefined);
    const registry = createKingsCodePreviewRegistry({ clearProfileData });
    const threadId = ThreadId.make("thread-1");

    const invalidExit = await Effect.runPromiseExit(
      registry.open({ threadId, url: "file:///etc/passwd" }),
    );
    expect(invalidExit._tag).toBe("Failure");

    const lookupExit = await Effect.runPromiseExit(
      registry.resize({
        threadId,
        tabId: PreviewTabId.make("missing"),
        viewport: { _tag: "fill" },
      }),
    );
    expect(lookupExit._tag).toBe("Failure");

    await Effect.runPromise(registry.clearProfile({ profileId: BrowserProfileId.make("work") }));
    expect(clearProfileData).toHaveBeenCalledWith("work");
  });
});
