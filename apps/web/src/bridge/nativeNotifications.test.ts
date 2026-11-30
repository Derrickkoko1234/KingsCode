import { describe, expect, it, vi } from "vitest";

import {
  createNotificationRegistry,
  isNotificationClickPayload,
  resolveNotificationRequest,
  routeNotificationClick,
  threadHash,
} from "./nativeNotifications";

describe("resolveNotificationRequest", () => {
  it("uses the thread from options.data and keeps the tag", () => {
    expect(
      resolveNotificationRequest("Thread completed", {
        body: "Fix bug",
        tag: "abc123",
        data: { threadId: "thread-1", environmentId: "env-1" },
      }),
    ).toEqual({
      title: "Thread completed",
      body: "Fix bug",
      threadId: "thread-1",
      environmentId: "env-1",
      tag: "abc123",
    });
  });

  it("falls back to the tag as the thread id when the coordinator passes no data", () => {
    expect(resolveNotificationRequest("Done", { tag: "abc123" })).toEqual({
      title: "Done",
      body: "",
      threadId: "abc123",
      tag: "abc123",
    });
  });

  it("returns null when nothing identifies the notification", () => {
    expect(resolveNotificationRequest("Done", undefined)).toBeNull();
    expect(resolveNotificationRequest("Done", { body: "x", data: { threadId: "" } })).toBeNull();
  });
});

describe("routeNotificationClick", () => {
  const actions = () => ({ dispatchClick: vi.fn(), navigate: vi.fn() });

  it("dispatches a click on the live notification found by tag", () => {
    const notification = {};
    const registry = createNotificationRegistry<object>();
    registry.register("tag-1", { notification, threadId: "t", environmentId: "e" });
    const handlers = actions();
    expect(routeNotificationClick({ threadId: "t", tag: "tag-1" }, registry, handlers)).toBe(
      "dispatched",
    );
    expect(handlers.dispatchClick).toHaveBeenCalledWith(notification);
    expect(handlers.navigate).not.toHaveBeenCalled();
  });

  it("navigates straight to the thread when no live notification remains", () => {
    const registry = createNotificationRegistry<object>();
    const handlers = actions();
    expect(
      routeNotificationClick(
        { threadId: "thread 1", environmentId: "env/1", tag: "gone" },
        registry,
        handlers,
      ),
    ).toBe("navigated");
    expect(handlers.navigate).toHaveBeenCalledWith("#/env%2F1/thread%201");
  });

  it("ignores a click it cannot place", () => {
    const registry = createNotificationRegistry<object>();
    const handlers = actions();
    expect(routeNotificationClick({ threadId: "t", tag: "gone" }, registry, handlers)).toBe(
      "ignored",
    );
    expect(handlers.dispatchClick).not.toHaveBeenCalled();
    expect(handlers.navigate).not.toHaveBeenCalled();
  });
});

describe("createNotificationRegistry", () => {
  it("keeps a closed notification routable until the grace period ends", () => {
    const timers: Array<() => void> = [];
    const registry = createNotificationRegistry<object>({
      setTimer: (callback) => timers.push(callback),
    });
    const notification = {};
    registry.register("tag", { notification, threadId: "t", environmentId: null });
    registry.release("tag", notification);
    expect(registry.find("tag")?.notification).toBe(notification);
    timers.forEach((run) => run());
    expect(registry.find("tag")).toBeUndefined();
  });

  it("does not forget a newer notification that reused the tag", () => {
    const timers: Array<() => void> = [];
    const registry = createNotificationRegistry<object>({
      setTimer: (callback) => timers.push(callback),
    });
    const older = {};
    const newer = {};
    registry.register("tag", { notification: older, threadId: "t", environmentId: null });
    registry.release("tag", older);
    registry.register("tag", { notification: newer, threadId: "t", environmentId: null });
    timers.forEach((run) => run());
    expect(registry.find("tag")?.notification).toBe(newer);
  });
});

describe("helpers", () => {
  it("builds hash routes and validates payloads", () => {
    expect(threadHash("e", "t")).toBe("#/e/t");
    expect(isNotificationClickPayload({ threadId: "t" })).toBe(true);
    expect(isNotificationClickPayload({ threadId: "" })).toBe(false);
    expect(isNotificationClickPayload(null)).toBe(false);
  });
});
