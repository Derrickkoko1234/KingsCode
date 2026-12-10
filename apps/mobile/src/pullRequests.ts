// Defines mobile's pull request reads and validates checkout and navigation targets.
import {
  ProjectId,
  PullRequestUnavailableError,
  type GitPreparePullRequestThreadInput,
  type GitPreparePullRequestThreadResult,
  type GitPullRequestRefInput,
  type GitResolvePullRequestResult,
  type PullRequestCheck,
  type PullRequestChecks,
  type PullRequestChecksState,
  type PullRequestDetail,
  type PullRequestDiffInput,
  type PullRequestDiffResult,
  type PullRequestListInput,
  type PullRequestListResult,
  type PullRequestRef,
  type PullRequestState,
  type PullRequestSummary,
  type RepositoryIdentity,
  type ServerConfig,
  type ThreadId,
} from "@t3tools/contracts";

export interface PullRequestSession {
  readonly list: (
    input: PullRequestListInput,
    signal: AbortSignal,
  ) => Promise<PullRequestListResult>;
  readonly detail: (input: PullRequestRef, signal: AbortSignal) => Promise<PullRequestDetail>;
  readonly summary: (input: PullRequestRef, signal: AbortSignal) => Promise<PullRequestSummary>;
  readonly checks: (
    input: PullRequestRef,
    signal: AbortSignal,
  ) => Promise<PullRequestChecks | null>;
  readonly diff: (
    input: PullRequestDiffInput,
    signal: AbortSignal,
  ) => Promise<PullRequestDiffResult>;
  readonly subscribeRefreshes: (receive: () => void, onEnd: () => void) => () => void;
  readonly resolve: (
    input: GitPullRequestRefInput,
    signal: AbortSignal,
  ) => Promise<GitResolvePullRequestResult>;
  readonly prepare: (
    input: GitPreparePullRequestThreadInput,
  ) => Promise<GitPreparePullRequestThreadResult>;
  readonly getServerConfig: () => Promise<ServerConfig>;
}

export type PullRequestCheckoutMode = GitPreparePullRequestThreadInput["mode"];
export type PullRequestAddress = Pick<PullRequestRef, "repository" | "number"> & {
  readonly host: string;
};

const GITHUB_REPOSITORY = /^[a-z\d_.-]+\/[a-z\d_.-]+$/iu;
const GITHUB_HOST = /^[a-z\d.-]+$/iu;

const STATE_LABELS = {
  draft: "Draft",
  open: "Open",
  merged: "Merged",
  closed: "Closed",
} as const;

/** Uses the draft state only for open PRs, as in web's pullRequestPresentation.tsx. */
export function pullRequestStateLabel(state: PullRequestState, isDraft: boolean | undefined) {
  return STATE_LABELS[state === "open" && isDraft ? "draft" : state];
}

/** Mirrors the check precedence in web's pullRequestDetail.logic.ts for actual check runs. */
export function summarizePullRequestChecks(
  checks: readonly Pick<PullRequestCheck, "status" | "placeholder">[],
): PullRequestChecksState | undefined {
  const runs = checks.filter((check) => !check.placeholder);
  if (runs.length === 0) return undefined;
  if (runs.some(({ status }) => status === "failure" || status === "cancelled")) return "failing";
  if (runs.some(({ status }) => status === "pending" || status === "action-required"))
    return "pending";
  return "passing";
}

/** Parses the identity carried in a daemon-returned GitHub-format pull request URL. */
export function parsePullRequestAddress(value: string): PullRequestAddress | null {
  try {
    const url = new URL(value);
    // Embedded credentials sit between the scheme and host in href but never in origin.
    if (url.protocol !== "https:" || url.port || !url.href.startsWith(`${url.origin}/`))
      return null;
    const match = /^\/([\w.-]+\/[\w.-]+)\/pull\/([1-9]\d*)(?:\/[\w.-]+)?\/?$/u.exec(url.pathname);
    const number = Number(match?.[2]);
    if (!match || !Number.isSafeInteger(number) || !GITHUB_HOST.test(url.hostname)) return null;
    return { host: url.hostname, repository: match[1], number };
  } catch {
    return null;
  }
}

/** Allows opening an HTTPS PR URL on github.com in the device's browser. */
export function githubPullRequestLink(value: string): string | null {
  return parsePullRequestAddress(value)?.host === "github.com" ? new URL(value).href : null;
}

/** Builds a machine-scoped PR reference from display-route parameters. */
export function readPullRequestReference(input: {
  readonly projectId: string;
  readonly repository?: string;
  readonly number: string;
  readonly host?: string;
}): PullRequestRef | null {
  if (
    typeof input.projectId !== "string" ||
    !input.projectId ||
    input.projectId.trim() !== input.projectId ||
    typeof input.repository !== "string" ||
    !GITHUB_REPOSITORY.test(input.repository) ||
    typeof input.host !== "string" ||
    !GITHUB_HOST.test(input.host) ||
    typeof input.number !== "string" ||
    !/^[1-9]\d*$/u.test(input.number)
  )
    return null;
  const number = Number(input.number);
  if (!Number.isSafeInteger(number)) return null;
  return {
    projectId: ProjectId.make(input.projectId),
    host: input.host,
    repository: input.repository,
    number,
  };
}

/** Compares a PR reference against an independent Git resolution of the selected URL. */
export function matchesPullRequest(reference: PullRequestRef, url: string): boolean {
  const address = parsePullRequestAddress(url);
  return (
    address !== null &&
    address.number === reference.number &&
    address.repository.toLowerCase() === reference.repository.toLowerCase() &&
    (reference.host === undefined || address.host === reference.host.toLowerCase())
  );
}

/** Checks that the selected PR belongs to the origin remote used by the daemon for checkout. */
export function pullRequestMatchesCheckoutRepository(
  reference: PullRequestRef,
  identity: Pick<RepositoryIdentity, "canonicalKey" | "locator"> | null | undefined,
): boolean {
  return (
    identity?.locator.remoteName === "origin" &&
    identity.canonicalKey.toLowerCase() ===
      `${reference.host ?? "github.com"}/${reference.repository}`.toLowerCase()
  );
}

/** Applies the web checkout dialog's mode payload and requires confirmation for local checkout. */
export function pullRequestCheckoutInput(input: {
  readonly cwd: string | undefined;
  readonly reference: PullRequestRef;
  readonly resolved: GitResolvePullRequestResult["pullRequest"] | undefined;
  readonly mode: PullRequestCheckoutMode;
  readonly threadId: ThreadId;
  readonly online: boolean;
  readonly busy: boolean;
  readonly confirmed: boolean;
}): GitPreparePullRequestThreadInput | null {
  if (
    !input.online ||
    input.busy ||
    !input.cwd ||
    !input.resolved ||
    input.resolved.number !== input.reference.number ||
    !matchesPullRequest(input.reference, input.resolved.url) ||
    (input.mode === "local" && !input.confirmed)
  )
    return null;
  return {
    cwd: input.cwd,
    reference: input.resolved.url,
    mode: input.mode,
    ...(input.mode === "worktree" ? { threadId: input.threadId } : {}),
  };
}

/** Describes known GitHub setup failures without displaying daemon or CLI output. */
export function pullRequestReadError(error: unknown, fallback: string): string {
  if (!(error instanceof PullRequestUnavailableError)) return fallback;
  switch (error.reason) {
    case "cli-missing":
      return "Install GitHub CLI on this machine to load pull requests.";
    case "cli-unauthenticated":
      return "Sign in to GitHub CLI on this machine to load pull requests.";
    case "provider-unsupported":
    case "repository-without-project":
      return "This project has no accessible GitHub repository.";
  }
}
