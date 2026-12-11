import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { expect, it } from "vite-plus/test";

import { daemonTopicStream } from "./kingsCodeAutomation";

it("delivers the snapshot and live updates, then unsubscribes when the stream ends", async () => {
  let listener: ((payload: unknown) => void) | undefined;
  const stream = daemonTopicStream({
    client: {
      request: <T>() => Promise.resolve("snapshot" as T),
      subscribeTopic: (_topic, callback) => {
        listener = callback;
        return () => {
          listener = undefined;
        };
      },
    },
    topic: "notifications",
    method: "notifications.subscribe",
    params: {},
    mapSnapshot: String,
    mapUpdate: String,
  });
  const values = await Effect.runPromise(
    stream.pipe(
      Stream.tap(() => Effect.sync(() => listener?.("update"))),
      Stream.take(2),
      Stream.runCollect,
      Effect.timeout("1 second"),
    ),
  );
  expect(values).toEqual(["snapshot", "update"]);
  expect(listener).toBeUndefined();
});
