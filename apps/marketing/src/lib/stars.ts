/**
 * Live GitHub star resolution for the KingsCode marketing site.
 *
 * Shared by the Next.js build-time Server Component, the Cloudflare Pages
 * Function (`/api/stars`), and the client-side `StarsProvider` so every layer
 * parses the stargazer count identically.
 *
 * Self-contained (no internal imports) so `node --test` can execute it
 * directly, mirroring the release catalog module.
 */

export const GITHUB_REPO_SLUG = "Derrickkoko1234/KingsCode";
export const GITHUB_REPO_API_URL = `https://api.github.com/repos/${GITHUB_REPO_SLUG}`;

export interface GitHubStarsSummary {
  readonly stars: number;
}

/**
 * Resolves the stargazer count from the GitHub REST repository API response.
 */
export function resolveGitHubStarsFromRepoApi(payload: unknown): GitHubStarsSummary | null {
  if (!payload || typeof payload !== "object") return null;
  const record = payload as Record<string, unknown>;
  const stars = record.stargazers_count;
  if (typeof stars !== "number" || !Number.isInteger(stars) || stars < 0) return null;
  return { stars };
}

/**
 * Validates a deserialized `/api/stars` payload at the client boundary.
 */
export function isValidStarsSummary(value: unknown): value is GitHubStarsSummary {
  if (!value || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.stars === "number" && Number.isInteger(record.stars) && record.stars >= 0
  );
}

async function fetchJsonWithTimeout(
  url: string,
  options: { headers?: Record<string, string>; timeoutMs?: number; fetchImpl?: typeof fetch },
): Promise<unknown | null> {
  const fetchImpl = options.fetchImpl ?? fetch;
  const timeoutMs = options.timeoutMs ?? 5000;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);

  try {
    const response = await fetchImpl(url, {
      headers: options.headers,
      signal: controller.signal,
    });
    if (!response.ok) return null;
    return await response.json();
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Fetches the live stargazer count from GitHub (server / edge runtime).
 * Pass `token` where one is configured: unauthenticated calls share a
 * 60-per-hour limit per IP, which Cloudflare's shared egress IPs often exhaust.
 */
export async function fetchLiveGitHubStars(
  fetchImpl: typeof fetch = fetch,
  token?: string,
): Promise<GitHubStarsSummary | null> {
  const headers: Record<string, string> = {
    Accept: "application/vnd.github+json",
    "User-Agent": "kingscode-marketing",
  };
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }
  const payload = await fetchJsonWithTimeout(GITHUB_REPO_API_URL, { headers, fetchImpl });
  return resolveGitHubStarsFromRepoApi(payload);
}

/**
 * GitHub-style compact count: `999` → "999", `1200` → "1.2k", `12345` → "12.3k",
 * `123456` → "123k", `1234567` → "1.2M".
 */
export function formatStarCount(stars: number): string {
  if (!Number.isFinite(stars) || stars < 0) return "0";
  if (stars < 1000) return `${stars}`;

  const units: ReadonlyArray<readonly [divisor: number, suffix: string]> = [
    [1_000, "k"],
    [1_000_000, "M"],
  ];
  for (const [index, [divisor, suffix]] of units.entries()) {
    const value = stars / divisor;
    // One decimal below 100 (1.2k, 12.3k), none at or above (123k, 1.2M).
    const text =
      value >= 100 ? Math.round(value).toString() : value.toFixed(1).replace(/\.0$/, "");
    // Rounding can reach the next unit (999_999 → "1000k"); move up to it instead.
    if (Number(text) < 1000 || index === units.length - 1) {
      return `${text}${suffix}`;
    }
  }
  return `${stars}`;
}
