import assert from "node:assert/strict";
import test from "node:test";
import {
  formatStarCount,
  isValidStarsSummary,
  resolveGitHubStarsFromRepoApi,
} from "./stars.ts";

test("resolveGitHubStarsFromRepoApi reads stargazers_count defensively", () => {
  assert.deepEqual(resolveGitHubStarsFromRepoApi({ stargazers_count: 42 }), { stars: 42 });
  assert.deepEqual(resolveGitHubStarsFromRepoApi({ stargazers_count: 0 }), { stars: 0 });

  assert.equal(resolveGitHubStarsFromRepoApi(null), null);
  assert.equal(resolveGitHubStarsFromRepoApi({}), null);
  assert.equal(resolveGitHubStarsFromRepoApi({ stargazers_count: "42" }), null);
  assert.equal(resolveGitHubStarsFromRepoApi({ stargazers_count: 4.2 }), null);
  assert.equal(resolveGitHubStarsFromRepoApi({ stargazers_count: -1 }), null);
});

test("isValidStarsSummary guards the /api/stars client boundary", () => {
  assert.equal(isValidStarsSummary({ stars: 42 }), true);
  assert.equal(isValidStarsSummary({ stars: 0 }), true);

  assert.equal(isValidStarsSummary(null), false);
  assert.equal(isValidStarsSummary(undefined), false);
  assert.equal(isValidStarsSummary({}), false);
  assert.equal(isValidStarsSummary({ stars: "42" }), false);
  assert.equal(isValidStarsSummary({ stars: 4.2 }), false);
  assert.equal(isValidStarsSummary({ stars: -3 }), false);
});

test("formatStarCount renders GitHub-style compact counts", () => {
  assert.equal(formatStarCount(0), "0");
  assert.equal(formatStarCount(42), "42");
  assert.equal(formatStarCount(999), "999");
  assert.equal(formatStarCount(1000), "1k");
  assert.equal(formatStarCount(1234), "1.2k");
  assert.equal(formatStarCount(9999), "10k");
  assert.equal(formatStarCount(12345), "12.3k");
  assert.equal(formatStarCount(123456), "123k");
  assert.equal(formatStarCount(1234567), "1.2M");
  // Rounding up to the next unit moves to it instead of "1000k".
  assert.equal(formatStarCount(999_499), "999k");
  assert.equal(formatStarCount(999_999), "1M");
});
