import { describe, expect, it } from "vite-plus/test";
import { PullRequestCheck, PullRequestListEntry, PullRequestSummary } from "@t3tools/contracts";
import * as Schema from "effect/Schema";

import {
  checksStateOf,
  classifyGhFailure,
  mapGhChecks,
  mapGhPullRequestListEntry,
  mapGhPullRequestState,
  mapGhPullRequestSummary,
  pullRequestSearchQualifiers,
  threadLinkShellFields,
} from "./kingsCodePullRequests.ts";

const context = {
  projectId: "project-1",
  projectTitle: "KingsCode",
  workspaceRoot: "/repo",
  host: "github.com",
  repository: "acme/kingscode",
};

// A `gh pr view --json …` / `gh pr list --json …` row as gh prints it.
const ghPullRequest = {
  number: 42,
  title: "Add pull request pages",
  url: "https://github.com/acme/kingscode/pull/42",
  author: { login: "octocat", name: "Octo Cat" },
  headRefName: "feature/prs",
  baseRefName: "main",
  state: "OPEN",
  isDraft: false,
  mergeable: "MERGEABLE",
  additions: 120,
  deletions: 8,
  createdAt: "2026-11-20T10:00:00Z",
  updatedAt: "2026-11-21T10:00:00Z",
  reviewDecision: "REVIEW_REQUIRED",
  reviewRequests: [{ login: "reviewer" }],
  labels: [{ name: "feature", color: "0e8a16" }],
  statusCheckRollup: [
    { __typename: "CheckRun", name: "build", status: "COMPLETED", conclusion: "SUCCESS" },
    { __typename: "StatusContext", context: "ci/lint", state: "PENDING" },
  ],
  body: "Adds the pages.",
};

describe("gh pull request mapping", () => {
  it("maps a gh row to a list entry the contract decodes", () => {
    const entry = mapGhPullRequestListEntry(ghPullRequest, context, "reviewer");
    expect(entry).not.toBeNull();
    const decoded = Schema.decodeUnknownSync(PullRequestListEntry)(
      Schema.encodeSync(PullRequestListEntry)(entry!),
    );
    expect(decoded).toMatchObject({
      number: 42,
      repository: "acme/kingscode",
      headBranch: "feature/prs",
      state: "open",
      mergeability: "mergeable",
      reviewDecision: "review-required",
      checksState: "pending",
      viewerReviewRequested: true,
    });
  });

  it("maps gh pr view output to a summary the contract decodes", () => {
    const summary = mapGhPullRequestSummary(ghPullRequest, context);
    expect(summary).not.toBeNull();
    expect(() =>
      Schema.decodeUnknownSync(PullRequestSummary)(Schema.encodeSync(PullRequestSummary)(summary!)),
    ).not.toThrow();
  });

  it("skips rows missing what the contract requires", () => {
    expect(mapGhPullRequestListEntry({ ...ghPullRequest, number: 0 }, context, null)).toBeNull();
    expect(mapGhPullRequestListEntry({ ...ghPullRequest, url: "" }, context, null)).toBeNull();
    expect(mapGhPullRequestListEntry("not a row", context, null)).toBeNull();
  });

  it("maps states and checks", () => {
    expect(mapGhPullRequestState("MERGED")).toBe("merged");
    expect(mapGhPullRequestState("closed")).toBe("closed");
    expect(mapGhPullRequestState(undefined)).toBe("open");
    const checks = mapGhChecks([
      { name: "test", status: "COMPLETED", conclusion: "FAILURE" },
      { context: "deploy", state: "SUCCESS", targetUrl: "https://ci.example/1" },
      { name: "" },
    ]);
    expect(checks).toHaveLength(2);
    for (const check of checks) {
      expect(() => Schema.decodeUnknownSync(PullRequestCheck)(check)).not.toThrow();
    }
    expect(checksStateOf(checks)).toBe("failing");
    expect(checksStateOf([])).toBeUndefined();
  });
});

describe("gh failures and search", () => {
  it("tells signed-out and missing pull requests apart from other failures", () => {
    expect(classifyGhFailure("To get started with GitHub CLI, please run: gh auth login")).toBe(
      "unauthenticated",
    );
    expect(classifyGhFailure("GraphQL: Could not resolve to a PullRequest with the number")).toBe(
      "not-found",
    );
    expect(classifyGhFailure("HTTP 502: Bad gateway")).toBe("failed");
  });

  it("builds search qualifiers for filters gh has no flag for", () => {
    expect(
      pullRequestSearchQualifiers({
        involvement: "reviewing",
        filters: { draft: "hide", review: "approved", checks: "failing", labels: [["bug", 'a"b']] },
        query: "sort:updated-desc",
      } as Parameters<typeof pullRequestSearchQualifiers>[0]),
    ).toEqual([
      "review-requested:@me",
      "draft:false",
      "review:approved",
      "status:failure",
      'label:"bug","ab"',
      "sort:updated-desc",
    ]);
  });
});

describe("threadLinkShellFields", () => {
  it("returns empty fields when links is null or undefined", () => {
    expect(threadLinkShellFields({ links: null })).toEqual({});
    expect(threadLinkShellFields({ links: undefined })).toEqual({});
  });
});
