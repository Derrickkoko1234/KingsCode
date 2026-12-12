// Covers PR presentation and the guards for a checkout from a daemon-returned reference.
import assert from "node:assert/strict";
import { test } from "node:test";

import { ProjectId, ThreadId } from "@t3tools/contracts";

import {
  githubPullRequestLink,
  pullRequestCheckoutInput,
  pullRequestMatchesCheckoutRepository,
  pullRequestStateLabel,
  readPullRequestReference,
  summarizePullRequestChecks,
} from "./pullRequests.ts";

test("draft applies only to open pull requests", () => {
  assert.equal(pullRequestStateLabel("open", true), "Draft");
  assert.equal(pullRequestStateLabel("open", false), "Open");
  assert.equal(pullRequestStateLabel("open", undefined), "Open");
  assert.equal(pullRequestStateLabel("merged", true), "Merged");
  assert.equal(pullRequestStateLabel("closed", true), "Closed");
});

test("check rollup prioritizes failure and ignores placeholder checks", () => {
  assert.equal(summarizePullRequestChecks([]), undefined);
  assert.equal(summarizePullRequestChecks([{ status: "pending", placeholder: true }]), undefined);
  assert.equal(
    summarizePullRequestChecks([{ status: "success" }, { status: "skipped" }]),
    "passing",
  );
  assert.equal(
    summarizePullRequestChecks([{ status: "success" }, { status: "action-required" }]),
    "pending",
  );
  assert.equal(
    summarizePullRequestChecks([{ status: "pending" }, { status: "cancelled" }]),
    "failing",
  );
  assert.equal(
    summarizePullRequestChecks([{ status: "failure" }, { status: "success" }]),
    "failing",
  );
});

const reference = {
  projectId: ProjectId.make("project"),
  repository: "owner/repo",
  number: 42,
  host: "github.com",
};

const checkout = {
  cwd: "/repo",
  reference,
  resolved: {
    number: 42,
    title: "Fix example",
    url: "https://github.com/owner/repo/pull/42",
    baseBranch: "main",
    headBranch: "example",
    state: "open",
  },
  threadId: ThreadId.make("thread"),
  mode: "worktree",
  online: true,
  busy: false,
  confirmed: false,
} as const;

test("uses the resolved reference with the thread ID only in worktree mode", () => {
  assert.deepEqual(pullRequestCheckoutInput(checkout), {
    cwd: "/repo",
    reference: checkout.resolved.url,
    mode: "worktree",
    threadId: checkout.threadId,
  });
  assert.equal(pullRequestCheckoutInput({ ...checkout, mode: "local" }), null);
  assert.deepEqual(pullRequestCheckoutInput({ ...checkout, mode: "local", confirmed: true }), {
    cwd: "/repo",
    reference: checkout.resolved.url,
    mode: "local",
  });
});

test("blocks checkout when offline, busy, unresolved, or resolved to a different PR", () => {
  assert.equal(pullRequestCheckoutInput({ ...checkout, online: false }), null);
  assert.equal(pullRequestCheckoutInput({ ...checkout, busy: true }), null);
  assert.equal(pullRequestCheckoutInput({ ...checkout, cwd: undefined }), null);
  assert.equal(pullRequestCheckoutInput({ ...checkout, resolved: undefined }), null);
  assert.equal(
    pullRequestCheckoutInput({
      ...checkout,
      resolved: { ...checkout.resolved, url: "https://github.com/another/repo/pull/42" },
    }),
    null,
  );
  assert.equal(
    pullRequestCheckoutInput({
      ...checkout,
      resolved: { ...checkout.resolved, url: "https://github.com/owner/repo/pull/43" },
    }),
    null,
  );
});

test("checkout must use the origin repository the daemon fetches from", () => {
  const identity = {
    canonicalKey: "github.com/Owner/Repo",
    locator: {
      source: "git-remote",
      remoteName: "origin",
      remoteUrl: "git@github.com:Owner/Repo.git",
    },
  } as const;
  assert.equal(pullRequestMatchesCheckoutRepository(reference, identity), true);
  assert.equal(
    pullRequestMatchesCheckoutRepository({ ...reference, repository: "other/repo" }, identity),
    false,
  );
  assert.equal(
    pullRequestMatchesCheckoutRepository(reference, {
      ...identity,
      locator: { ...identity.locator, remoteName: "upstream" },
    }),
    false,
  );
});

test("opens only HTTPS github.com PR URLs and rejects invalid route identities", () => {
  assert.equal(githubPullRequestLink(checkout.resolved.url), checkout.resolved.url);
  for (const url of [
    "http://github.com/owner/repo/pull/42",
    "https://github.com.example/owner/repo/pull/42",
    "https://github.com@example.com/owner/repo/pull/42",
    "https://user@github.com/owner/repo/pull/42",
    "https://github.com:8443/owner/repo/pull/42",
    "https://github.com/owner/repo",
  ]) {
    assert.equal(githubPullRequestLink(url), null);
  }
  assert.deepEqual(readPullRequestReference({ ...reference, number: "42" }), reference);
  assert.equal(readPullRequestReference({ ...reference, number: "42bad" }), null);
});
