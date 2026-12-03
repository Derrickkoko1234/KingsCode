import assert from "node:assert/strict";
import test from "node:test";
import {
  compareReleaseVersions,
  isValidReleaseCatalog,
  parseReleaseVersion,
  resolveReleaseCatalogFromFeeds,
  resolveReleaseCatalogFromGitHubApi,
} from "./releases.ts";

test("parseReleaseVersion and compareReleaseVersions follow KingsCode semver rules", () => {
  const beta3 = parseReleaseVersion("v0.1.0-beta.3");
  const beta4 = parseReleaseVersion("0.1.0-beta.4");
  const stable = parseReleaseVersion("v0.1.0");
  const nextBeta = parseReleaseVersion("v0.2.0-beta.1");

  assert.ok(beta3 && beta4 && stable && nextBeta);
  assert.equal(parseReleaseVersion("beta"), null);
  assert.equal(parseReleaseVersion("latest"), null);

  assert.ok(compareReleaseVersions(beta3, beta4) < 0);
  assert.ok(compareReleaseVersions(beta4, stable) < 0);
  assert.ok(compareReleaseVersions(stable, nextBeta) < 0);
});

test("resolveReleaseCatalogFromGitHubApi picks newest beta, skips drafts and rolling beta tag", () => {
  const catalog = resolveReleaseCatalogFromGitHubApi([
    {
      tag_name: "beta",
      draft: false,
      prerelease: true,
      html_url: "https://github.com/Derrickkoko1234/KingsCode/releases/tag/beta",
      published_at: "2026-12-02T08:35:41Z",
      assets: [{ name: "latest.json", browser_download_url: "https://example.com/latest.json" }],
    },
    {
      tag_name: "v0.1.0-beta.5",
      draft: true,
      prerelease: true,
      html_url: "https://github.com/Derrickkoko1234/KingsCode/releases/tag/v0.1.0-beta.5",
      published_at: null,
      assets: [],
    },
    {
      tag_name: "v0.1.0-beta.2",
      draft: false,
      prerelease: false,
      html_url: "https://github.com/Derrickkoko1234/KingsCode/releases/tag/v0.1.0-beta.2",
      published_at: "2026-12-02T11:06:40Z",
      assets: [],
    },
    {
      tag_name: "v0.1.0-beta.4",
      draft: false,
      prerelease: false,
      html_url: "https://github.com/Derrickkoko1234/KingsCode/releases/tag/v0.1.0-beta.4",
      published_at: "2026-12-03T07:30:44Z",
      assets: [
        {
          name: "KingsCode-0.1.0-beta.4-macos-arm64.dmg",
          browser_download_url:
            "https://github.com/Derrickkoko1234/KingsCode/releases/download/v0.1.0-beta.4/KingsCode-0.1.0-beta.4-macos-arm64.dmg",
        },
        {
          name: "KingsCode-0.1.0-beta.4-macos-arm64.app.tar.gz.sig",
          browser_download_url: "https://example.com/ignored.sig",
        },
        {
          name: "SHA256SUMS.txt",
          browser_download_url:
            "https://github.com/Derrickkoko1234/KingsCode/releases/download/v0.1.0-beta.4/SHA256SUMS.txt",
        },
      ],
    },
  ]);

  assert.ok(catalog);
  assert.equal(isValidReleaseCatalog(catalog), true);
  assert.equal(catalog.latest.version, "0.1.0-beta.4");
  assert.equal(catalog.beta?.version, "0.1.0-beta.4");
  assert.equal(catalog.stable, null);
  assert.equal(
    catalog.beta?.assets["KingsCode-0.1.0-beta.4-macos-arm64.dmg"],
    "https://github.com/Derrickkoko1234/KingsCode/releases/download/v0.1.0-beta.4/KingsCode-0.1.0-beta.4-macos-arm64.dmg",
  );
  assert.equal(
    catalog.beta?.assets["KingsCode-0.1.0-beta.4-macos-arm64.app.tar.gz.sig"],
    undefined,
  );
});

test("resolveReleaseCatalogFromGitHubApi promotes stable over earlier beta and tracks newer beta", () => {
  const promoted = resolveReleaseCatalogFromGitHubApi([
    { tag_name: "v0.1.0-beta.4", draft: false, prerelease: true, assets: [] },
    { tag_name: "v0.1.0", draft: false, prerelease: false, assets: [] },
  ]);
  assert.ok(promoted);
  assert.equal(promoted.latest.version, "0.1.0");
  assert.equal(promoted.stable?.version, "0.1.0");
  assert.equal(promoted.beta?.version, "0.1.0-beta.4");

  const nextSeries = resolveReleaseCatalogFromGitHubApi([
    { tag_name: "v0.1.0", draft: false, prerelease: false, assets: [] },
    { tag_name: "v0.1.1-beta.1", draft: false, prerelease: true, assets: [] },
  ]);
  assert.ok(nextSeries);
  assert.equal(nextSeries.latest.version, "0.1.1-beta.1");
  assert.equal(nextSeries.stable?.version, "0.1.0");
  assert.equal(nextSeries.beta?.version, "0.1.1-beta.1");
});

test("resolveReleaseCatalogFromFeeds classifies beta vs stable accurately from latest.json", () => {
  const catalog = resolveReleaseCatalogFromFeeds([
    { version: "0.1.0-beta.4", pub_date: "2026-12-03T07:30:41.730Z" },
    { version: "0.1.0-beta.4", pub_date: "2026-12-03T07:30:41.730Z" },
  ]);

  assert.ok(catalog);
  assert.equal(catalog.latest.version, "0.1.0-beta.4");
  assert.equal(catalog.beta?.version, "0.1.0-beta.4");
  assert.equal(catalog.stable, null);
  assert.equal(
    catalog.beta?.assets["KingsCode-0.1.0-beta.4-macos-arm64.dmg"],
    "https://github.com/Derrickkoko1234/KingsCode/releases/download/v0.1.0-beta.4/KingsCode-0.1.0-beta.4-macos-arm64.dmg",
  );
});
