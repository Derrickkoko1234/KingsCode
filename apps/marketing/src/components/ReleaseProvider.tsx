"use client";

/**
 * Client release state seeded from build-time GitHub metadata and refreshed live
 * from `/api/releases` (Cloudflare Pages Function) with direct GitHub API fallback.
 */

import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import {
  FALLBACK_RELEASE_CATALOG,
  GITHUB_RELEASES_API_URL,
  isValidReleaseCatalog,
  resolveReleaseCatalogFromGitHubApi,
  type ReleaseCatalog,
} from "@/lib/releases";

const ReleaseContext = createContext<ReleaseCatalog>(FALLBACK_RELEASE_CATALOG);

async function fetchClientLiveReleases(signal: AbortSignal): Promise<ReleaseCatalog | null> {
  try {
    const edgeResponse = await fetch("/api/releases", { signal });
    if (edgeResponse.ok) {
      const payload: unknown = await edgeResponse.json();
      if (isValidReleaseCatalog(payload)) {
        return payload;
      }
    }
  } catch {
    if (signal.aborted) return null;
  }

  // Fallback for local `next dev` where Cloudflare Pages Functions are not running.
  try {
    const githubResponse = await fetch(GITHUB_RELEASES_API_URL, {
      headers: { Accept: "application/vnd.github+json" },
      signal,
    });
    if (!githubResponse.ok) return null;
    const payload: unknown = await githubResponse.json();
    return resolveReleaseCatalogFromGitHubApi(payload);
  } catch {
    return null;
  }
}

export function ReleaseProvider({
  initialReleases,
  children,
}: {
  initialReleases: ReleaseCatalog;
  children: ReactNode;
}) {
  const [releases, setReleases] = useState<ReleaseCatalog>(initialReleases);

  useEffect(() => {
    const controller = new AbortController();

    void fetchClientLiveReleases(controller.signal).then((liveReleases) => {
      if (!controller.signal.aborted && liveReleases) {
        setReleases(liveReleases);
      }
    });

    return () => {
      controller.abort();
    };
  }, []);

  return <ReleaseContext.Provider value={releases}>{children}</ReleaseContext.Provider>;
}

export function useReleases(): ReleaseCatalog {
  return useContext(ReleaseContext);
}
