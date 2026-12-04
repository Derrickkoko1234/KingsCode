/**
 * Live GitHub release resolution for the KingsCode marketing site.
 *
 * Shared by the Next.js build-time Server Component, the Cloudflare Pages
 * Function (`/api/releases`), and the client-side `ReleaseProvider` so every
 * layer parses release versions and download assets identically.
 */

export const GITHUB_REPO_SLUG = "Derrickkoko1234/KingsCode";
export const GITHUB_RELEASES_API_URL = `https://api.github.com/repos/${GITHUB_REPO_SLUG}/releases?per_page=30`;
export const GITHUB_BETA_FEED_URL = `https://github.com/${GITHUB_REPO_SLUG}/releases/download/beta/latest.json`;
export const GITHUB_STABLE_FEED_URL = `https://github.com/${GITHUB_REPO_SLUG}/releases/latest/download/latest.json`;

/** Offline fallback used only when both build-time and live fetches fail. */
export const FALLBACK_VERSION = "0.1.0-beta.4";

const VERSION_PATTERN = /^(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?$/;

const INSTALLER_ASSET_SUFFIXES = [
  ".dmg",
  "-setup.exe",
  ".AppImage",
  ".deb",
  ".rpm",
] as const;

const STANDARD_DOWNLOAD_FILENAMES = [
  "KingsCode-{version}-macos-arm64.dmg",
  "KingsCode-{version}-macos-x64.dmg",
  "KingsCode-{version}-windows-x64-setup.exe",
  "KingsCode-{version}-linux-x64.AppImage",
  "SHA256SUMS.txt",
] as const;

export interface ParsedReleaseVersion {
  readonly major: number;
  readonly minor: number;
  readonly patch: number;
  readonly beta: number | null;
}

export interface ReleaseSummary {
  readonly version: string;
  readonly tag: string;
  readonly htmlUrl: string;
  readonly publishedAt: string | null;
  readonly assets: Readonly<Record<string, string>>;
}

export interface ReleaseCatalog {
  readonly latest: ReleaseSummary;
  readonly beta: ReleaseSummary | null;
  readonly stable: ReleaseSummary | null;
}

/**
 * Parses a KingsCode version (`X.Y.Z` or `X.Y.Z-beta.N`, with optional leading `v`).
 * Matches the versioning contract in `scripts/release/lib.mjs`.
 */
export function parseReleaseVersion(raw: string): ParsedReleaseVersion | null {
  const match = VERSION_PATTERN.exec(raw.trim().replace(/^v/, ""));
  if (!match) return null;
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    beta: match[4] === undefined ? null : Number(match[4]),
  };
}

/**
 * Semver comparator where a beta sorts before the stable release of the same base.
 */
export function compareReleaseVersions(
  left: ParsedReleaseVersion,
  right: ParsedReleaseVersion,
): number {
  if (left.major !== right.major) return left.major - right.major;
  if (left.minor !== right.minor) return left.minor - right.minor;
  if (left.patch !== right.patch) return left.patch - right.patch;
  if (left.beta === right.beta) return 0;
  if (left.beta === null) return 1;
  if (right.beta === null) return -1;
  return left.beta - right.beta;
}

function formatParsedVersion(version: ParsedReleaseVersion): string {
  const base = `${version.major}.${version.minor}.${version.patch}`;
  return version.beta === null ? base : `${base}-beta.${version.beta}`;
}

function buildStandardAssetMap(tag: string, version: string): Record<string, string> {
  const baseDownloadUrl = `https://github.com/${GITHUB_REPO_SLUG}/releases/download/${tag}`;
  const assets: Record<string, string> = {};
  for (const template of STANDARD_DOWNLOAD_FILENAMES) {
    const filename = template.replace("{version}", version);
    assets[filename] = `${baseDownloadUrl}/${filename}`;
  }
  return assets;
}

function isExposedAssetName(name: string): boolean {
  if (name === "SHA256SUMS.txt") return true;
  return INSTALLER_ASSET_SUFFIXES.some((suffix) => name.endsWith(suffix));
}

function isSafeHttpsUrl(value: unknown): value is string {
  return typeof value === "string" && value.startsWith("https://");
}

function buildSummaryFromVersion(
  version: string,
  options?: {
    tag?: string;
    htmlUrl?: string;
    publishedAt?: string | null;
    assets?: Record<string, string>;
  },
): ReleaseSummary {
  const tag = options?.tag ?? `v${version}`;
  return {
    version,
    tag,
    htmlUrl: options?.htmlUrl ?? `https://github.com/${GITHUB_REPO_SLUG}/releases/tag/${tag}`,
    publishedAt: options?.publishedAt ?? null,
    assets: options?.assets ?? buildStandardAssetMap(tag, version),
  };
}

interface CandidateRelease {
  readonly parsed: ParsedReleaseVersion;
  readonly summary: ReleaseSummary;
}

function pickCatalogFromCandidates(
  betas: CandidateRelease[],
  stables: CandidateRelease[],
): ReleaseCatalog | null {
  betas.sort((a, b) => compareReleaseVersions(a.parsed, b.parsed));
  stables.sort((a, b) => compareReleaseVersions(a.parsed, b.parsed));

  const newestBeta = betas.at(-1) ?? null;
  const newestStable = stables.at(-1) ?? null;

  if (!newestBeta && !newestStable) {
    return null;
  }

  let latest: ReleaseSummary;
  if (newestStable && newestBeta) {
    latest =
      compareReleaseVersions(newestStable.parsed, newestBeta.parsed) >= 0
        ? newestStable.summary
        : newestBeta.summary;
  } else {
    latest = (newestStable ?? newestBeta)!.summary;
  }

  return {
    latest,
    beta: newestBeta?.summary ?? null,
    stable: newestStable?.summary ?? null,
  };
}

/**
 * Resolves the latest Beta and Stable releases from the GitHub REST Releases API response.
 * Ignores drafts and non-semver tags such as the rolling `beta` updater-feed release.
 */
export function resolveReleaseCatalogFromGitHubApi(payload: unknown): ReleaseCatalog | null {
  if (!Array.isArray(payload)) return null;

  const betas: CandidateRelease[] = [];
  const stables: CandidateRelease[] = [];

  for (const item of payload) {
    if (!item || typeof item !== "object") continue;
    const record = item as Record<string, unknown>;
    if (record.draft === true) continue;
    if (typeof record.tag_name !== "string" || !record.tag_name.startsWith("v")) continue;

    const parsed = parseReleaseVersion(record.tag_name);
    if (!parsed) continue;

    const version = formatParsedVersion(parsed);
    const assets: Record<string, string> = {};
    if (Array.isArray(record.assets)) {
      for (const rawAsset of record.assets) {
        if (!rawAsset || typeof rawAsset !== "object") continue;
        const asset = rawAsset as Record<string, unknown>;
        if (
          typeof asset.name === "string" &&
          isExposedAssetName(asset.name) &&
          isSafeHttpsUrl(asset.browser_download_url)
        ) {
          assets[asset.name] = asset.browser_download_url;
        }
      }
    }

    const summary = buildSummaryFromVersion(version, {
      tag: record.tag_name,
      htmlUrl: isSafeHttpsUrl(record.html_url) ? record.html_url : undefined,
      publishedAt: typeof record.published_at === "string" ? record.published_at : null,
      assets: Object.keys(assets).length > 0 ? assets : buildStandardAssetMap(record.tag_name, version),
    });

    if (parsed.beta !== null) {
      betas.push({ parsed, summary });
    } else if (record.prerelease !== true) {
      stables.push({ parsed, summary });
    }
  }

  return pickCatalogFromCandidates(betas, stables);
}

/**
 * Resolves a release catalog from Tauri updater feed manifests (`latest.json`).
 * Used as a rate-limit-free fallback when GitHub's REST API is unavailable.
 */
export function resolveReleaseCatalogFromFeeds(
  feeds: readonly unknown[],
): ReleaseCatalog | null {
  const betas: CandidateRelease[] = [];
  const stables: CandidateRelease[] = [];

  for (const feed of feeds) {
    if (!feed || typeof feed !== "object") continue;
    const record = feed as Record<string, unknown>;
    if (typeof record.version !== "string") continue;

    const parsed = parseReleaseVersion(record.version);
    if (!parsed) continue;

    const version = formatParsedVersion(parsed);
    const summary = buildSummaryFromVersion(version, {
      publishedAt: typeof record.pub_date === "string" ? record.pub_date : null,
    });

    if (parsed.beta !== null) {
      betas.push({ parsed, summary });
    } else {
      stables.push({ parsed, summary });
    }
  }

  return pickCatalogFromCandidates(betas, stables);
}

function isValidReleaseSummary(value: unknown): value is ReleaseSummary {
  if (!value || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  if (
    typeof record.version !== "string" ||
    parseReleaseVersion(record.version) === null ||
    typeof record.tag !== "string" ||
    !isSafeHttpsUrl(record.htmlUrl) ||
    (record.publishedAt !== null && typeof record.publishedAt !== "string") ||
    !record.assets ||
    typeof record.assets !== "object"
  ) {
    return false;
  }
  return true;
}

/**
 * Validates a deserialized `ReleaseCatalog` payload at the client/API boundary.
 */
export function isValidReleaseCatalog(value: unknown): value is ReleaseCatalog {
  if (!value || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  return (
    isValidReleaseSummary(record.latest) &&
    (record.beta === null || isValidReleaseSummary(record.beta)) &&
    (record.stable === null || isValidReleaseSummary(record.stable))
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
 * Fetches the live release catalog from GitHub (server / edge runtime).
 * Tries the Releases REST API first for exact asset lists, then falls back to
 * the un-rate-limited `latest.json` release feeds.
 */
export async function fetchLiveReleaseCatalogFromGitHub(
  fetchImpl: typeof fetch = fetch,
): Promise<ReleaseCatalog | null> {
  const serverHeaders = {
    Accept: "application/vnd.github+json",
    "User-Agent": "kingscode-marketing",
  };

  const apiPayload = await fetchJsonWithTimeout(GITHUB_RELEASES_API_URL, {
    headers: serverHeaders,
    fetchImpl,
  });
  const fromApi = resolveReleaseCatalogFromGitHubApi(apiPayload);
  if (fromApi) {
    return fromApi;
  }

  const [betaFeed, stableFeed] = await Promise.all([
    fetchJsonWithTimeout(GITHUB_BETA_FEED_URL, {
      headers: { "User-Agent": "kingscode-marketing" },
      fetchImpl,
    }),
    fetchJsonWithTimeout(GITHUB_STABLE_FEED_URL, {
      headers: { "User-Agent": "kingscode-marketing" },
      fetchImpl,
    }),
  ]);

  return resolveReleaseCatalogFromFeeds([betaFeed, stableFeed]);
}

const fallbackSummary = buildSummaryFromVersion(FALLBACK_VERSION);

export const FALLBACK_RELEASE_CATALOG: ReleaseCatalog = {
  latest: fallbackSummary,
  beta: fallbackSummary,
  stable: null,
};
