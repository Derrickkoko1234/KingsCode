import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  assetFileName,
  buildFullChangelog,
  buildUpdaterManifest,
  formatChecksums,
  formatReleaseNotes,
  parseAiHighlightsResponse,
  parseVersion,
  planRelease,
} from "./lib.mjs";

describe("parseVersion", () => {
  it("accepts stable and beta versions, with or without a leading v", () => {
    assert.deepEqual(parseVersion("v1.2.3"), { major: 1, minor: 2, patch: 3, beta: null });
    assert.deepEqual(parseVersion("1.2.3-beta.4"), { major: 1, minor: 2, patch: 3, beta: 4 });
  });

  it("rejects anything else", () => {
    for (const raw of ["1.2", "1.2.3-rc.1", "1.2.3-beta", "beta", "1.2.3-nightly.20260101.1"]) {
      assert.equal(parseVersion(raw), null, raw);
    }
  });
});

describe("planRelease", () => {
  const plan = (channel, tags, requestedVersion = "", packageVersion = "0.1.0") =>
    planRelease({ channel, tags, requestedVersion, packageVersion });

  it("starts the first beta from the repository version", () => {
    assert.deepEqual(plan("beta", []), {
      version: "0.1.0-beta.1",
      tag: "v0.1.0-beta.1",
      previousTag: null,
    });
  });

  it("numbers betas of the same version and links notes to the previous release", () => {
    assert.deepEqual(plan("beta", ["v0.1.0-beta.1", "v0.1.0-beta.2"]), {
      version: "0.1.0-beta.3",
      tag: "v0.1.0-beta.3",
      previousTag: "v0.1.0-beta.2",
    });
  });

  it("promotes the newest beta's version to stable, with notes since the last stable", () => {
    assert.deepEqual(plan("stable", ["v0.1.0-beta.1", "v0.1.0-beta.2"]), {
      version: "0.1.0",
      tag: "v0.1.0",
      previousTag: null,
    });
    assert.deepEqual(plan("stable", ["v0.1.0", "v0.1.1-beta.1", "v0.1.1-beta.2"]), {
      version: "0.1.1",
      tag: "v0.1.1",
      previousTag: "v0.1.0",
    });
  });

  it("moves betas to the next patch after a stable release", () => {
    assert.deepEqual(plan("beta", ["v0.1.0-beta.2", "v0.1.0"]), {
      version: "0.1.1-beta.1",
      tag: "v0.1.1-beta.1",
      previousTag: "v0.1.0",
    });
  });

  it("uses a requested version and continues its beta numbering", () => {
    assert.deepEqual(plan("beta", ["v0.1.0", "v0.2.0-beta.1"], "0.2.0"), {
      version: "0.2.0-beta.2",
      tag: "v0.2.0-beta.2",
      previousTag: "v0.2.0-beta.1",
    });
    assert.deepEqual(plan("stable", ["v0.1.0"], "0.3.0"), {
      version: "0.3.0",
      tag: "v0.3.0",
      previousTag: "v0.1.0",
    });
  });

  it("refuses releases that are not newer than the latest stable", () => {
    assert.throws(() => plan("stable", ["v0.1.0"], "0.1.0"), /not newer/);
    assert.throws(() => plan("stable", ["v0.2.0"], "0.1.5"), /not newer/);
    assert.throws(() => plan("beta", ["v0.2.0"], "0.2.0"), /not newer/);
    assert.throws(() => plan("stable", ["v0.1.0"]), /not newer/);
  });

  it("rejects bad input", () => {
    assert.throws(() => plan("nightly", []), /Unknown channel/);
    assert.throws(() => plan("beta", [], "0.2.0-beta.1"), /must look like/);
    assert.throws(() => plan("beta", [], "", "not-a-version"), /not a valid/);
  });

  it("ignores tags that are not release versions", () => {
    assert.deepEqual(plan("beta", ["beta", "desktop-preview", "v0.1.0-rc.1"]), {
      version: "0.1.0-beta.1",
      tag: "v0.1.0-beta.1",
      previousTag: null,
    });
  });
});

describe("buildUpdaterManifest", () => {
  it("merges signed platforms from every build and drops unsigned ones", () => {
    const manifest = buildUpdaterManifest({
      version: "0.2.0",
      notes: "- **Faster.** It is faster.",
      pubDate: "2026-12-01T00:00:00.000Z",
      fragments: [
        { platforms: { "windows-x86_64": { url: "https://x/w.exe", signature: "sig-w" } } },
        {
          platforms: {
            "darwin-aarch64": { url: "https://x/a.tar.gz", signature: "sig-a" },
            "linux-x86_64-rpm": { url: "https://x/l.rpm", signature: " " },
          },
        },
      ],
    });
    assert.deepEqual(manifest, {
      version: "0.2.0",
      notes: "- **Faster.** It is faster.",
      pub_date: "2026-12-01T00:00:00.000Z",
      platforms: {
        "darwin-aarch64": { url: "https://x/a.tar.gz", signature: "sig-a" },
        "windows-x86_64": { url: "https://x/w.exe", signature: "sig-w" },
      },
    });
  });

  it("refuses a platform produced by two builds", () => {
    const entry = { url: "u", signature: "s" };
    assert.throws(
      () =>
        buildUpdaterManifest({
          version: "0.2.0",
          notes: "",
          pubDate: "",
          fragments: [
            { platforms: { "darwin-aarch64": entry } },
            { platforms: { "darwin-aarch64": entry } },
          ],
        }),
      /produced twice/,
    );
  });
});

describe("asset names and checksums", () => {
  it("names assets by version and target", () => {
    assert.equal(
      assetFileName("0.2.0-beta.1", "macos-arm64", ".dmg"),
      "KingsCode-0.2.0-beta.1-macos-arm64.dmg",
    );
  });

  it("formats sorted sha256sum lines", () => {
    assert.equal(
      formatChecksums([
        { name: "b.deb", sha256: "22" },
        { name: "a.dmg", sha256: "11" },
      ]),
      "11  a.dmg\n22  b.deb\n",
    );
  });
});

describe("parseAiHighlightsResponse", () => {
  it("normalizes titled and untitled highlights, trims whitespace, and caps at maxHighlights", () => {
    const raw = JSON.stringify({
      highlights: [
        { title: "  Fast startup  ", description: "  Launch time is twice as fast.  " },
        { description: "Added keyboard shortcuts." },
        { title: 123, description: "Improved error recovery." },
      ],
    });
    assert.deepEqual(parseAiHighlightsResponse(raw, 2), [
      { title: "Fast startup", description: "Launch time is twice as fast." },
      { title: "", description: "Added keyboard shortcuts." },
    ]);
  });

  it("returns null for blank, whitespace, or non-string input", () => {
    for (const raw of ["", "   \n\t ", null, undefined, 42, {}]) {
      assert.equal(parseAiHighlightsResponse(raw), null);
    }
  });

  it("returns null for malformed JSON or missing/non-array highlights", () => {
    for (const raw of [
      "{bad json",
      "[]",
      "{}",
      JSON.stringify({ highlights: "nope" }),
      JSON.stringify({ items: [] }),
    ]) {
      assert.equal(parseAiHighlightsResponse(raw), null);
    }
  });

  it("drops entries missing a non-empty description and returns null when none remain", () => {
    const partial = JSON.stringify({
      highlights: [
        null,
        { title: "No description" },
        { title: "Blank description", description: "   " },
        { title: "Valid", description: "Works as expected." },
      ],
    });
    assert.deepEqual(parseAiHighlightsResponse(partial), [
      { title: "Valid", description: "Works as expected." },
    ]);

    const empty = JSON.stringify({
      highlights: [{ title: "Only title" }, { description: "  " }, "string-item"],
    });
    assert.equal(parseAiHighlightsResponse(empty), null);
  });
});

describe("buildFullChangelog", () => {
  it("preserves GitHub's generated PR list unchanged when it already has bullets", () => {
    const generated =
      "## What's Changed\n* fix: thing by @alice in https://github.com/o/r/pull/1\n";
    assert.equal(
      buildFullChangelog({
        repo: "o/r",
        tag: "v0.2.0",
        previousTag: "v0.1.0",
        generatedNotes: generated,
        commits: [{ hash: "abc123", subject: "direct commit" }],
      }),
      generated.trim(),
    );
  });

  it("falls back to a chronological commit list when GitHub generated only a compare link", () => {
    const compareOnly = "**Full Changelog**: https://github.com/o/r/compare/v0.1.0...v0.2.0";
    const result = buildFullChangelog({
      repo: "o/r",
      tag: "v0.2.0",
      previousTag: "v0.1.0",
      generatedNotes: compareOnly,
      commits: [
        { hash: "2222", subject: "fix: second commit" },
        { hash: "1111", subject: "feat: first commit" },
      ],
      commitAuthors: new Map([
        ["1111", "alice"],
        ["2222", "dependabot[bot]"],
      ]),
    });
    assert.equal(
      result,
      [
        "## What's Changed",
        "",
        "- feat: first commit by @alice in https://github.com/o/r/commit/1111",
        "- fix: second commit in https://github.com/o/r/commit/2222",
        "",
        compareOnly,
      ].join("\n"),
    );
  });

  it("synthesizes a Full Changelog link when generatedNotes is empty and previousTag exists", () => {
    const result = buildFullChangelog({
      repo: "o/r",
      tag: "v0.2.0",
      previousTag: "v0.1.0",
      generatedNotes: "",
      commits: [{ hash: "1111", subject: "fix: patch" }],
    });
    assert.match(
      result,
      /\*\*Full Changelog\*\*: https:\/\/github\.com\/o\/r\/compare\/v0\.1\.0\.\.\.v0\.2\.0$/,
    );
  });
});

describe("formatReleaseNotes", () => {
  it("formats compact T3-style notes without extra headings or duplicate contributors", () => {
    const { body, highlightsText } = formatReleaseNotes({
      tag: "v0.1.0-beta.2",
      commitsCount: 10,
      contributorsCount: 2,
      highlights: [
        { title: "Faster rewinds.", description: "Rewinding no longer waits for checkpoints" },
        { title: "", description: "Minor polish." },
      ],
      fullChangelog: "## What's Changed\n\n- fix: thing",
    });

    assert.equal(
      highlightsText,
      "- **Faster rewinds.** Rewinding no longer waits for checkpoints.\n- Minor polish.\n",
    );
    assert.equal(
      body,
      [
        "**v0.1.0-beta.2** · 10 changes from 2 contributors",
        "",
        "- **Faster rewinds.** Rewinding no longer waits for checkpoints.",
        "- Minor polish.",
        "",
        "### Plus 8 more changes.",
        "",
        "<details>",
        "<summary>Full changelog</summary>",
        "",
        "## What's Changed",
        "",
        "- fix: thing",
        "",
        "</details>",
        "",
      ].join("\n"),
    );
  });

  it("omits the remaining line and details block when empty", () => {
    const { body } = formatReleaseNotes({
      tag: "v0.1.0",
      commitsCount: 1,
      contributorsCount: 0,
      highlights: [{ title: "Initial release", description: "First build." }],
      fullChangelog: "",
    });
    assert.equal(body, "**v0.1.0** · 1 change\n\n- **Initial release.** First build.\n");
  });
});
