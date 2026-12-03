/**
 * Cloudflare Pages Function serving live KingsCode GitHub release metadata at
 * `/api/releases` with short edge caching so new GitHub releases appear on the
 * marketing site automatically without redeploying.
 */

import { fetchLiveReleaseCatalogFromGitHub } from "../../src/lib/releases";

interface PagesFunctionContext {
  request: Request;
  waitUntil(promise: Promise<unknown>): void;
}

interface CloudflareCacheStorage {
  default: Cache;
}

const CACHE_CONTROL_HEADER = "public, max-age=60, s-maxage=300, stale-while-revalidate=600";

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

  const catalog = await fetchLiveReleaseCatalogFromGitHub();
  if (!catalog) {
    return new Response(JSON.stringify({ error: "Unable to load releases from GitHub" }), {
      status: 502,
      headers: {
        "Content-Type": "application/json; charset=utf-8",
        "Cache-Control": "no-store",
      },
    });
  }

  const response = new Response(JSON.stringify(catalog), {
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
