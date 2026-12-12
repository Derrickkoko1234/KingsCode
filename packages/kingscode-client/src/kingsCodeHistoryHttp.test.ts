import { OrchestrationV2ThreadHistoryPage } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { HttpClient, HttpClientRequest, HttpClientResponse } from "effect/http";
import { describe, expect, it } from "vite-plus/test";

import { layerKingsCodeHistoryHttpClient } from "./kingsCodeHistoryHttp.ts";

const networkRequests: string[] = [];
const layerFakeNetwork = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make((request, url) => {
    networkRequests.push(url.pathname);
    return Effect.succeed(HttpClientResponse.fromWeb(request, new Response("network")));
  }),
);

const runGet = (url: string) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const client = yield* HttpClient.HttpClient;
      const response = yield* client.execute(HttpClientRequest.get(url));
      return yield* response.text;
    }).pipe(Effect.provide(layerKingsCodeHistoryHttpClient.pipe(Layer.provide(layerFakeNetwork)))),
  );

describe("layerKingsCodeHistoryHttpClient", () => {
  it("answers thread history requests locally with a page the contract decodes", async () => {
    const body = await runGet(
      "http://127.0.0.1:43123/api/orchestration/threads/thread-1/history?cursor=turns-before%3A4&compactIds=1",
    );
    const page = Schema.decodeUnknownSync(OrchestrationV2ThreadHistoryPage)(JSON.parse(body));
    // No open stream for the thread: nothing further to load.
    expect(page).toEqual({
      snapshotSequence: 0,
      items: [],
      nextCursor: null,
      hasMoreHistory: false,
    });
    expect(networkRequests).toEqual([]);
  });

  it("sends every other request to the network", async () => {
    const body = await runGet("http://127.0.0.1:43123/api/projects");
    expect(body).toBe("network");
    expect(networkRequests).toEqual(["/api/projects"]);
  });
});
