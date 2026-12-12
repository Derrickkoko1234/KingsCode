/**
 * The client runtime asks an environment for older thread history over HTTP
 * (`GET /api/orchestration/threads/:threadId/history`). KingsCode pages history over the daemon
 * WebSocket instead, so this HTTP client answers that request from the KingsCode adapter's open
 * thread streams and sends every other request to the network unchanged.
 */
import { OrchestrationV2ThreadHistoryPage } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { HttpClient, HttpClientError, HttpClientResponse } from "effect/http";

import { loadKingsCodeThreadHistoryPage } from "./kingsCodeAdapter.ts";

const THREAD_HISTORY_PATH = /^\/api\/orchestration\/threads\/([^/]+)\/history$/;

const encodeThreadHistoryPage = Schema.encodeSync(OrchestrationV2ThreadHistoryPage);

/** A thread with no open stream has nothing further to load. */
const EMPTY_THREAD_HISTORY_PAGE: OrchestrationV2ThreadHistoryPage = {
  snapshotSequence: 0,
  items: [],
  nextCursor: null,
  hasMoreHistory: false,
};

function jsonBody(page: OrchestrationV2ThreadHistoryPage): string {
  return JSON.stringify(encodeThreadHistoryPage(page));
}

/** Wraps the network `HttpClient`, serving thread history pages from the KingsCode adapter. */
export const layerKingsCodeHistoryHttpClient = Layer.effect(
  HttpClient.HttpClient,
  Effect.map(HttpClient.HttpClient, (network) =>
    HttpClient.make((request, url) => {
      const match = THREAD_HISTORY_PATH.exec(url.pathname);
      const cursor = url.searchParams.get("cursor");
      const encodedThreadId = match?.[1];
      if (request.method !== "GET" || encodedThreadId === undefined || cursor === null) {
        return network.execute(request);
      }
      const throughEntryId = url.searchParams.get("throughEntryId");
      return Effect.tryPromise({
        try: () =>
          loadKingsCodeThreadHistoryPage({
            threadId: decodeURIComponent(encodedThreadId),
            cursor,
            httpBaseUrl: url.origin,
            ...(throughEntryId === null ? {} : { throughEntryId }),
          }),
        catch: (cause) =>
          new HttpClientError.HttpClientError({
            reason: new HttpClientError.TransportError({ request, cause }),
          }),
      }).pipe(
        Effect.map((page) =>
          HttpClientResponse.fromWeb(
            request,
            new Response(jsonBody(page ?? EMPTY_THREAD_HISTORY_PAGE), {
              status: 200,
              headers: { "content-type": "application/json" },
            }),
          ),
        ),
      );
    }),
  ),
);
