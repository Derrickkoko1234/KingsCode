/**
 * Cloudflare Pages Function serving the live KingsCode GitHub star count at
 * `/api/stars` with short edge caching so the count on the marketing site
 * keeps itself up to date as stars come in, without redeploying.
 */

import { fetchLiveGitHubStars } from "../../src/lib/stars";

interface PagesFunctionContext {
  request: Request;
  /** Optional `GITHUB_TOKEN` secret: lifts the shared unauthenticated GitHub rate limit. */
  env?: { GITHUB_TOKEN?: string };
  waitUntil(promise: Promise<unknown>): void;
}

interface CloudflareCacheStorage {
  default: Cache;
}

const CACHE_CONTROL_HEADER = "public, max-age=60, s-maxage=180, stale-while-revalidate=600";

function getEdgeCache(): Cache | null {
  const cacheStorage = globalThis.caches as unknown as Partial<CloudflareCacheStorage> | undefined;
  return cacheStorage?.default ?? null;
}

export async function onRequestGet(context: PagesFunctionContext): Promise<Response> {
  const cache = getEdgeCache();
  // Normalize cache key to origin + pathname so query params cannot bypass edge cache.
  const requestUrl = new URL(context.request.url);
  const cacheKey = new Request(`${requestUrl.origin}${requestUrl.pathname}`, { method: "GET" });

  if (cache) {
    const cached = await cache.match(cacheKey);
    if (cached) {
      return cached;
    }
  }

  const summary = await fetchLiveGitHubStars(fetch, context.env?.GITHUB_TOKEN);
  if (!summary) {
    return new Response(JSON.stringify({ error: "Unable to load star count from GitHub" }), {
      status: 502,
      headers: {
        "Content-Type": "application/json; charset=utf-8",
        "Cache-Control": "no-store",
      },
    });
  }

  const response = new Response(JSON.stringify(summary), {
    status: 200,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": CACHE_CONTROL_HEADER,
    },
  });

  if (cache) {
    context.waitUntil(cache.put(cacheKey, response.clone()));
  }

  return response;
}
