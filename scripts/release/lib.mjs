// Pure helpers for the release workflow (.github/workflows/release.yml): version planning,
// release asset naming, and the Tauri updater manifest / checksum files. No I/O here, so the
// rules can be unit-tested (lib.test.mjs); release.mjs does the file and git work.

/** Release channels. Stable versions are `X.Y.Z`; beta versions are `X.Y.Z-beta.N`. */
export const CHANNELS = /** @type {const} */ (["stable", "beta"]);

const VERSION_PATTERN = /^(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?$/;

/**
 * Parses a KingsCode release version (optionally with a leading `v`).
 * @param {string} raw
 * @returns {{ major: number, minor: number, patch: number, beta: number | null } | null}
 *   null when the string is not `X.Y.Z` or `X.Y.Z-beta.N`.
 */
export function parseVersion(raw) {
  const match = VERSION_PATTERN.exec(raw.trim().replace(/^v/, ""));
  if (!match) return null;
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    beta: match[4] === undefined ? null : Number(match[4]),
  };
}

/** @param {{ major: number, minor: number, patch: number, beta: number | null }} version */
export function formatVersion(version) {
  const base = `${version.major}.${version.minor}.${version.patch}`;
  return version.beta === null ? base : `${base}-beta.${version.beta}`;
}

/**
 * Semver ordering for parsed versions: a beta sorts before the stable release of the same base.
 * @returns {number} negative, zero or positive like Array#sort comparators
 */
export function compareVersions(left, right) {
  for (const key of ["major", "minor", "patch"]) {
    if (left[key] !== right[key]) return left[key] - right[key];
  }
  if (left.beta === right.beta) return 0;
  if (left.beta === null) return 1;
  if (right.beta === null) return -1;
  return left.beta - right.beta;
}

function baseOf(version) {
  return { major: version.major, minor: version.minor, patch: version.patch, beta: null };
}

/**
 * Decides the version, tag and previous tag (for release notes) of a new release.
 *
 * - Stable: the requested `X.Y.Z`, else the base of the newest beta (promoting what was tested),
 *   else the repo's current version.
 * - Beta: `<base>-beta.<next N>`, where base is the requested `X.Y.Z`, else the newest beta's base
 *   while it is still unreleased as stable, else the next patch after the newest stable, else the
 *   repo's current version.
 * - The previous tag is the newest stable before it (stable) or the newest release of either kind
 *   before it (beta); null for the first release.
 *
 * @param {{ channel: string, requestedVersion?: string, tags: string[], packageVersion: string }} input
 * @returns {{ version: string, tag: string, previousTag: string | null }}
 * @throws {Error} on an unknown channel, a malformed or already released version, or a beta of a
 *   version that is already out as stable.
 */
export function planRelease({ channel, requestedVersion = "", tags, packageVersion }) {
  if (!CHANNELS.includes(channel)) {
    throw new Error(`Unknown channel "${channel}"; expected one of ${CHANNELS.join(", ")}.`);
  }
  const released = tags
    .map((tag) => ({ tag, version: parseVersion(tag) }))
    .filter((entry) => entry.tag.startsWith("v") && entry.version !== null)
    .sort((left, right) => compareVersions(left.version, right.version));
  const stables = released.filter((entry) => entry.version.beta === null);
  const betas = released.filter((entry) => entry.version.beta !== null);
  const newestStable = stables.at(-1)?.version ?? null;
  const newestBeta = betas.at(-1)?.version ?? null;

  let requested = null;
  if (requestedVersion.trim() !== "") {
    requested = parseVersion(requestedVersion);
    if (requested === null || requested.beta !== null) {
      throw new Error(
        `Version "${requestedVersion}" must look like 1.2.3 (the beta number is added automatically).`,
      );
    }
  }
  const fallback = parseVersion(packageVersion);
  if (requested === null && fallback === null) {
    throw new Error(`The repository version "${packageVersion}" is not a valid X.Y.Z version.`);
  }

  let version;
  if (channel === "stable") {
    version =
      requested ??
      (newestBeta !== null &&
      (newestStable === null || compareVersions(baseOf(newestBeta), newestStable) > 0)
        ? baseOf(newestBeta)
        : fallback);
    if (newestStable !== null && compareVersions(version, newestStable) <= 0) {
      throw new Error(
        `Stable ${formatVersion(version)} is not newer than the latest stable ${formatVersion(newestStable)}.`,
      );
    }
  } else {
    let base = requested;
    if (base === null) {
      if (
        newestBeta !== null &&
        (newestStable === null || compareVersions(baseOf(newestBeta), newestStable) > 0)
      ) {
        base = baseOf(newestBeta);
      } else if (newestStable !== null) {
        base = { ...newestStable, patch: newestStable.patch + 1 };
      } else {
        base = fallback;
      }
    }
    if (newestStable !== null && compareVersions(base, newestStable) <= 0) {
      throw new Error(
        `Beta of ${formatVersion(base)} is not newer than the latest stable ${formatVersion(newestStable)}; pick a higher version.`,
      );
    }
    const sameBase = betas.filter((entry) => compareVersions(baseOf(entry.version), base) === 0);
    const nextNumber = sameBase.length === 0 ? 1 : (sameBase.at(-1)?.version.beta ?? 0) + 1;
    version = { ...base, beta: nextNumber };
  }

  const tag = `v${formatVersion(version)}`;
  if (released.some((entry) => entry.tag === tag)) {
    throw new Error(`${tag} has already been released.`);
  }
  const candidates = (channel === "stable" ? stables : released).filter(
    (entry) => compareVersions(entry.version, version) < 0,
  );
  return {
    version: formatVersion(version),
    tag,
    previousTag: candidates.at(-1)?.tag ?? null,
  };
}

/**
 * Build targets of the release matrix. `assets` maps a file in the Tauri bundle directory
 * (`<bundle subdirectory>`, matched by suffix) to its published name, and `updater` names the
 * asset (with a `.sig` beside it) that each Tauri updater platform key installs.
 */
export const BUILD_TARGETS = {
  "macos-arm64": {
    rustTarget: "aarch64-apple-darwin",
    assets: [
      { dir: "dmg", suffix: ".dmg", name: ".dmg" },
      { dir: "macos", suffix: ".app.tar.gz", name: ".app.tar.gz" },
    ],
    updater: { "darwin-aarch64": ".app.tar.gz", "darwin-aarch64-app": ".app.tar.gz" },
  },
  "macos-x64": {
    rustTarget: "x86_64-apple-darwin",
    assets: [
      { dir: "dmg", suffix: ".dmg", name: ".dmg" },
      { dir: "macos", suffix: ".app.tar.gz", name: ".app.tar.gz" },
    ],
    updater: { "darwin-x86_64": ".app.tar.gz", "darwin-x86_64-app": ".app.tar.gz" },
  },
  "windows-x64": {
    rustTarget: "x86_64-pc-windows-msvc",
    assets: [{ dir: "nsis", suffix: "-setup.exe", name: "-setup.exe" }],
    updater: { "windows-x86_64": "-setup.exe", "windows-x86_64-nsis": "-setup.exe" },
  },
  "linux-x64": {
    rustTarget: "x86_64-unknown-linux-gnu",
    assets: [
      { dir: "appimage", suffix: ".AppImage", name: ".AppImage" },
      { dir: "deb", suffix: ".deb", name: ".deb" },
      { dir: "rpm", suffix: ".rpm", name: ".rpm" },
    ],
    updater: {
      "linux-x86_64": ".AppImage",
      "linux-x86_64-appimage": ".AppImage",
      "linux-x86_64-deb": ".deb",
      "linux-x86_64-rpm": ".rpm",
    },
  },
};

/** The published file name of a release asset, e.g. `KingsCode-0.2.0-macos-arm64.dmg`. */
export function assetFileName(version, label, nameSuffix) {
  return `KingsCode-${version}-${label}${nameSuffix}`;
}

/**
 * Headless `kingscode` CLI tarball targets. These are separate from `BUILD_TARGETS` (the desktop
 * installers): they have no Tauri updater platforms, but their checksums go into the same
 * `SHA256SUMS.txt`. Labels shared with desktop targets are distinguished by fragment `kind`.
 */
export const HEADLESS_TARGETS = {
  "linux-x64": { rustTarget: "x86_64-unknown-linux-gnu" },
  "linux-arm64": { rustTarget: "aarch64-unknown-linux-gnu" },
  "macos-arm64": { rustTarget: "aarch64-apple-darwin" },
  "macos-x64": { rustTarget: "x86_64-apple-darwin" },
};

/**
 * Plans the headless tarball: its file name, top-level directory and the entries inside it.
 * `bin/kingscode` is executable; the web app tree comes from the built `apps/web/dist`.
 *
 * @param {{ version: string, label: string, hasLicense?: boolean }} input
 * @returns {{ name: string, root: string,
 *   entries: Array<{ path: string, kind: "file" | "tree", mode?: number }> }}
 * @throws {Error} on a malformed version or an unknown label.
 */
export function planHeadlessArchive({ version, label, hasLicense = false }) {
  if (parseVersion(version) === null) {
    throw new Error(`"${version}" is not a release version.`);
  }
  if (!(label in HEADLESS_TARGETS)) {
    throw new Error(
      `Unknown headless label "${label}"; expected one of ${Object.keys(HEADLESS_TARGETS).join(", ")}.`,
    );
  }
  const root = `kingscode-daemon-${version}-${label}`;
  const entries = [
    { path: `${root}/bin/kingscode`, kind: /** @type {const} */ ("file"), mode: 0o755 },
    { path: `${root}/share/kingscode/web`, kind: /** @type {const} */ ("tree") },
  ];
  if (hasLicense) entries.push({ path: `${root}/LICENSE`, kind: /** @type {const} */ ("file") });
  entries.push({ path: `${root}/README.txt`, kind: /** @type {const} */ ("file") });
  return { name: `${root}.tar.gz`, root, entries };
}

/**
 * Identifies a build fragment. Desktop and headless targets share label names (`linux-x64`, …),
 * so fragments are matched by kind and label, not label alone.
 * @param {{ label: string, kind?: string }} fragment
 */
export function fragmentKey(fragment) {
  return `${fragment.kind === "headless" ? "headless" : "desktop"}:${fragment.label}`;
}

/**
 * Validates the fragments of one release and splits them into checksum entries and updater input.
 * Every desktop and headless target must have exactly one fragment; headless fragments never feed
 * the Tauri updater manifest.
 *
 * @param {{ fragments: Array<{ label: string, kind?: string,
 *   checksums: Array<{ name: string, sha256: string }>, platforms?: object }> }} input
 * @returns {{ checksums: Array<{ name: string, sha256: string }>,
 *   updaterFragments: Array<{ label: string, platforms?: object }> }}
 * @throws {Error} when a fragment is missing, duplicated or unexpected.
 */
export function planFinalize({ fragments }) {
  const expected = [
    ...Object.keys(BUILD_TARGETS).map((label) => `desktop:${label}`),
    ...Object.keys(HEADLESS_TARGETS).map((label) => `headless:${label}`),
  ].sort();
  const got = fragments.map(fragmentKey).sort();
  if (JSON.stringify(expected) !== JSON.stringify(got)) {
    throw new Error(`Expected build fragments for ${expected.join(", ")}, got ${got.join(", ")}.`);
  }
  return {
    checksums: fragments.flatMap((fragment) => fragment.checksums),
    updaterFragments: fragments.filter((fragment) => fragment.kind !== "headless"),
  };
}

/**
 * Builds a Tauri updater manifest (`latest.json`) from the per-target fragments the build jobs
 * produce. Platforms whose fragments carry no signature (updater keys not configured) are left out.
 *
 * @param {{ version: string, notes: string, pubDate: string,
 *   fragments: Array<{ platforms: Record<string, { url: string, signature: string }> }> }} input
 * @returns {{ version: string, notes: string, pub_date: string,
 *   platforms: Record<string, { url: string, signature: string }> }}
 * @throws {Error} when two fragments claim the same platform key.
 */
export function buildUpdaterManifest({ version, notes, pubDate, fragments }) {
  /** @type {Record<string, { url: string, signature: string }>} */
  const platforms = {};
  for (const fragment of fragments) {
    for (const [key, entry] of Object.entries(fragment.platforms ?? {})) {
      if (key in platforms) throw new Error(`Updater platform ${key} was produced twice.`);
      if (entry.signature.trim() !== "") platforms[key] = entry;
    }
  }
  const sortedPlatforms = Object.fromEntries(
    Object.entries(platforms).sort(([left], [right]) => left.localeCompare(right)),
  );
  return { version, notes, pub_date: pubDate, platforms: sortedPlatforms };
}

/**
 * Formats `sha256sum`-compatible lines, sorted by file name.
 * @param {Array<{ name: string, sha256: string }>} entries
 */
export function formatChecksums(entries) {
  return (
    [...entries]
      .sort((left, right) => left.name.localeCompare(right.name))
      .map((entry) => `${entry.sha256}  ${entry.name}`)
      .join("\n") + "\n"
  );
}

/**
 * Parses and normalizes JSON-mode AI release-note highlights (`{"highlights": [...]}`).
 * @param {unknown} rawContent
 * @param {number} [maxHighlights=7]
 * @returns {Array<{ title: string, description: string }> | null}
 */
export function parseAiHighlightsResponse(rawContent, maxHighlights = 7) {
  if (typeof rawContent !== "string" || rawContent.trim() === "") return null;
  let parsed;
  try {
    parsed = JSON.parse(rawContent.trim());
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== "object" || !Array.isArray(parsed.highlights)) return null;
  const highlights = parsed.highlights
    .filter(
      (item) =>
        item &&
        typeof item === "object" &&
        typeof item.description === "string" &&
        item.description.trim() !== "",
    )
    .map((item) => ({
      title: typeof item.title === "string" ? item.title.trim() : "",
      description: item.description.trim(),
    }))
    .slice(0, maxHighlights);
  return highlights.length > 0 ? highlights : null;
}

/**
 * Formats a single release highlight bullet (`- **Title.** Description.` or `- Description.`).
 * @param {{ title: string, description: string }} highlight
 */
function formatHighlight({ title, description }) {
  const sentence = description.trim().replace(/\.?$/, ".");
  return title.trim() ? `- **${title.trim().replace(/\.$/, "")}.** ${sentence}` : `- ${sentence}`;
}

/**
 * Builds the markdown body inside `<details><summary>Full changelog</summary>`.
 * Keeps GitHub's generated PR notes when they include bullet entries; otherwise falls back to a
 * chronological `## What's Changed` commit list so direct-to-main releases still show changes.
 *
 * @param {{
 *   repo: string,
 *   tag: string,
 *   previousTag: string | null,
 *   generatedNotes: string,
 *   commits: Array<{ hash: string, subject: string }>,
 *   commitAuthors?: Map<string, string>,
 * }} input
 */
export function buildFullChangelog({
  repo,
  tag,
  previousTag,
  generatedNotes,
  commits,
  commitAuthors,
}) {
  const trimmed = generatedNotes.trim();
  if (/^[-*]\s+/m.test(trimmed)) return trimmed;
  if (commits.length === 0) return trimmed;

  const commitLines = [...commits].reverse().map((commit) => {
    const login = commitAuthors?.get(commit.hash) ?? "";
    const authorSuffix = login && !login.endsWith("[bot]") ? ` by @${login}` : "";
    return `- ${commit.subject}${authorSuffix} in https://github.com/${repo}/commit/${commit.hash}`;
  });
  const sections = [`## What's Changed\n\n${commitLines.join("\n")}`];
  if (trimmed !== "") {
    sections.push(trimmed);
  } else if (previousTag) {
    sections.push(`**Full Changelog**: https://github.com/${repo}/compare/${previousTag}...${tag}`);
  }
  return sections.join("\n\n");
}

/**
 * Formats the GitHub release body and the standalone highlights markdown (used for in-app updates).
 *
 * @param {{
 *   tag: string,
 *   commitsCount: number,
 *   contributorsCount: number,
 *   highlights: Array<{ title: string, description: string }>,
 *   fullChangelog: string,
 * }} input
 * @returns {{ body: string, highlightsText: string }}
 */
export function formatReleaseNotes({
  tag,
  commitsCount,
  contributorsCount,
  highlights,
  fullChangelog,
}) {
  const plural = (count, word) => `${count} ${word}${count === 1 ? "" : "s"}`;
  const highlightLines = highlights.map(formatHighlight);
  const remaining = Math.max(0, commitsCount - highlightLines.length);

  const sections = [
    `**${tag}** · ${plural(commitsCount, "change")}` +
      (contributorsCount > 0 ? ` from ${plural(contributorsCount, "contributor")}` : ""),
  ];
  if (highlightLines.length > 0) {
    sections.push(highlightLines.join("\n"));
  }
  if (remaining > 0) {
    sections.push(`### Plus ${plural(remaining, "more change")}.`);
  }
  if (fullChangelog.trim() !== "") {
    sections.push(
      `<details>\n<summary>Full changelog</summary>\n\n${fullChangelog.trim()}\n\n</details>`,
    );
  }

  return {
    body: `${sections.join("\n\n")}\n`,
    highlightsText: highlightLines.length > 0 ? `${highlightLines.join("\n")}\n` : "",
  };
}
