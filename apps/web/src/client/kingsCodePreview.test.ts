import { BrowserProfileId, PreviewTabId, ThreadId, type PreviewEvent } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import { describe, expect, it, vi } from "vite-plus/test";

import {
  createKingsCodePreviewRegistry,
  existingForwardedPreviewUrl,
  originalPreviewUrl,
} from "./kingsCodePreview";

describe("createKingsCodePreviewRegistry", () => {
  it("keeps same-port forwards to different loopback hosts independent", async () => {
    const closeIpv4 = vi.fn();
    const closeIpv6 = vi.fn();
    const openForward = vi.fn(({ host }: { host?: string }) =>
      Effect.succeed(
        host === "[::1]"
          ? { baseUrl: "http://127.0.0.1:41006/", close: Effect.sync(closeIpv6) }
          : { baseUrl: "http://127.0.0.1:41004/", close: Effect.sync(closeIpv4) },
      ),
    );
    const registry = createKingsCodePreviewRegistry({
      openForward,
      defaultForwardHost: "127.0.0.1",
    });
    const threadId = ThreadId.make("remote-thread");
    await Effect.runPromise(
      Effect.gen(function* () {
        const locallyNamed = yield* registry.open({ threadId, url: "http://localhost:3000/" });
        const explicitIpv4 = yield* registry.open({ threadId, url: "http://127.0.0.1:3000/" });
        const explicitIpv6 = yield* registry.open({ threadId, url: "http://[::1]:3000/" });
        expect(locallyNamed.navStatus).toMatchObject({ url: "http://127.0.0.1:41004/" });
        expect(explicitIpv4.navStatus).toMatchObject({ url: "http://127.0.0.1:41004/" });
        expect(explicitIpv6.navStatus).toMatchObject({ url: "http://127.0.0.1:41006/" });
        expect(openForward.mock.calls).toEqual([[{ port: 3000 }], [{ host: "[::1]", port: 3000 }]]);
        yield* registry.close({ threadId, tabId: locallyNamed.tabId });
        expect(closeIpv4).not.toHaveBeenCalled();
        yield* registry.close({ threadId, tabId: explicitIpv6.tabId });
        expect(closeIpv4).not.toHaveBeenCalled();
        expect(closeIpv6).toHaveBeenCalledTimes(1);
      }).pipe(Effect.ensuring(registry.dispose)),
    );
    expect(closeIpv4).toHaveBeenCalledTimes(1);
    expect(closeIpv6).toHaveBeenCalledTimes(1);
  });

  it("keeps the original address after the webview reports navigation within the forward", async () => {
    const registry = createKingsCodePreviewRegistry({
      openForward: () => Effect.succeed({ baseUrl: "http://127.0.0.1:41002/", close: Effect.void }),
    });
    const threadId = ThreadId.make("remote-thread");
    await Effect.runPromise(
      Effect.gen(function* () {
        const snapshot = yield* registry.open({ threadId, url: "http://localhost:3000/start" });
        expect(
          existingForwardedPreviewUrl(snapshot, "http://localhost:3000/next?key=value#hash"),
        ).toBe("http://127.0.0.1:41002/next?key=value#hash");
        expect(existingForwardedPreviewUrl(snapshot, "http://localhost:4000/")).toBeUndefined();
        yield* registry.reportStatus({
          threadId,
          tabId: snapshot.tabId,
          navStatus: {
            _tag: "Success",
            url: "http://127.0.0.1:41002/next?key=value#hash",
            title: "Next",
          },
          canGoBack: true,
          canGoForward: false,
        });
        const {
          sessions: [updated],
        } = yield* registry.list({ threadId });
        expect(
          updated &&
            updated.navStatus._tag !== "Idle" &&
            originalPreviewUrl(updated, updated.navStatus.url),
        ).toBe("http://localhost:3000/next?key=value#hash");
      }).pipe(Effect.ensuring(registry.dispose)),
    );
  });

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
