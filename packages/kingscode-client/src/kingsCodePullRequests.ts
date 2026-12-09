/**
 * Pull requests and issues for the KingsCode adapter, read and written through the GitHub CLI.
 * The daemon runs one vetted `gh` command per call (`gh.run`) and stores thread links
 * (`thread.set_links`); everything else lives here: building the `gh` arguments, mapping `gh`'s
 * JSON to the T3 contract shapes the UI decodes, thread ↔ pull request/issue links, and keeping
 * linked pull request snapshots fresh so merged threads can settle.
 *
 * Only GitHub projects are served. Other hosts answer `provider-unsupported`; a missing or
 * signed-out `gh` answers `cli-missing` / `cli-unauthenticated` (issues: `tool-missing` /
 * `unauthenticated`), and listings degrade to empty results that carry the reason.
 */
import type {
  GhRunResult,
  Project as DaemonProject,
  Thread as DaemonThread,
  ThreadGetResult,
  ThreadListResult,
  ThreadSetLinksResult,
} from "@kingscode/protocol";
import {
  EnvironmentInternalError,
  IssueOperationError,
  IssueTrackerKind,
  IssueUnavailableError,
  ProjectId,
  PullRequestOperationError,
  PullRequestUnavailableError,
  SourceControlProviderKind,
  ThreadId,
  ThreadIssueLink,
  ThreadPullRequestLink,
  WS_METHODS,
  threadIssueKeyOf,
  type EnvironmentId,
  type IssueCandidates,
  type IssueCapabilities,
  type IssueComment,
  type IssueCommentInput,
  type IssueCommentsPage,
  type IssueCreateInput,
  type IssueCreateResult,
  type IssueDetail,
  type IssueDetailInput,
  type IssueLinkedThreadsResult,
  type IssueListEntry,
  type IssueListInput,
  type IssueListResult,
  type IssueScopeRef,
  type IssueSetStateInput,
  type IssueState,
  type IssueTemplateList,
  type IssueUpdateInput,
  type OrchestrationV2Command,
  type PullRequestActionInput,
  type PullRequestActivity,
  type PullRequestActor,
  type PullRequestCapabilities,
  type PullRequestChangeBreakdown,
  type PullRequestCheck,
  type PullRequestCheckStatus,
  type PullRequestChecks,
  type PullRequestChecksState,
  type PullRequestComment,
  type PullRequestCommentInput,
  type PullRequestCommentUpdateInput,
  type PullRequestCommit,
  type PullRequestDetail,
  type PullRequestDiffFileContentsInput,
  type PullRequestDiffFileContentsResult,
  type PullRequestDiffInput,
  type PullRequestDiffResult,
  type PullRequestFileViewed,
  type PullRequestFilesViewedResult,
  type PullRequestFilterOptions,
  type PullRequestFilterOptionsInput,
  type PullRequestInvalidateInput,
  type PullRequestLabel,
  type PullRequestLabelCandidateList,
  type PullRequestLabelChangeInput,
  type PullRequestLinkedThreadsResult,
  type PullRequestListEntry,
  type PullRequestListInput,
  type PullRequestListResult,
  type PullRequestListStatsInput,
  type PullRequestListStatsResult,
  type PullRequestMergeability,
  type PullRequestMergeCapabilities,
  type PullRequestMergeMethod,
  type PullRequestPreview,
  type PullRequestRef,
  type PullRequestReportStateInput,
  type PullRequestReviewDecision,
  type PullRequestReviewPosition,
  type PullRequestReviewThread,
  type PullRequestReviewerCandidateList,
  type PullRequestReviewerRequestInput,
  type PullRequestRoutingIdentityInput,
  type PullRequestRoutingIdentityResult,
  type PullRequestRoutingResult,
  type PullRequestSetFilesViewedInput,
  type PullRequestState,
  type PullRequestSubmitReviewInput,
  type PullRequestSummary,
  type PullRequestThreadComment,
  type PullRequestThreadCommentsResult,
  type PullRequestThreadReplyInput,
  type PullRequestThreadResolutionInput,
  type PullRequestUpdateInput,
  type PullRequestViewerPermissions,
  type RepositoryIdentity,
  type ThreadPullRequestSnapshot,
} from "@t3tools/contracts";
import { PullRequestDiffLoader } from "@t3tools/client-runtime/state/pull-requests";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

// ── Constants ──────────────────────────────────────────────────────────────────────────────────

const GITHUB_HOST = "github.com";
const GITHUB_KIND = SourceControlProviderKind.make("github");
const GITHUB_TRACKER = IssueTrackerKind.make("github");
const DEFAULT_LIST_LIMIT = 50;
const PROJECT_CONCURRENCY = 4;
const EPOCH_ISO = "1970-01-01T00:00:00.000Z";
/** Linked open pull requests are re-read this often by `syncLinkedPullRequests`. */
export const PULL_REQUEST_SYNC_INTERVAL_MS = 5 * 60 * 1000;
const GH_MISSING_REQUIREMENT =
  "Install the GitHub CLI (gh) and run `gh auth login` to browse pull requests and issues.";
const GH_SIGNED_OUT_REQUIREMENT = "Run `gh auth login` to sign the GitHub CLI in.";

const PR_LIST_FIELDS = [
  "number",
  "title",
  "url",
  "author",
  "headRefName",
  "baseRefName",
  "state",
  "isDraft",
  "mergeable",
  "createdAt",
  "updatedAt",
  "labels",
  "reviewDecision",
  "statusCheckRollup",
  "additions",
  "deletions",
].join(",");

const PR_SUMMARY_FIELDS = [
  PR_LIST_FIELDS,
  "changedFiles",
  "headRefOid",
  "mergedAt",
  "closedAt",
  "autoMergeRequest",
  "mergeStateStatus",
].join(",");

const PR_DETAIL_FIELDS = [
  PR_SUMMARY_FIELDS,
  "id",
  "body",
  "headRepository",
  "headRepositoryOwner",
  "isCrossRepository",
  "mergedBy",
  "mergeCommit",
  "reviewRequests",
  "latestReviews",
  "maintainerCanModify",
].join(",");

const ISSUE_LIST_FIELDS = [
  "number",
  "title",
  "url",
  "author",
  "state",
  "stateReason",
  "createdAt",
  "updatedAt",
  "closedAt",
  "assignees",
  "labels",
  "comments",
].join(",");

const PULL_REQUEST_ACTIONS: PullRequestCapabilities["actions"] = [
  "merge",
  "ready",
  "draft",
  "close",
  "reopen",
  "delete-branch",
  "update-branch",
  "enable-auto-merge",
  "disable-auto-merge",
];

const PULL_REQUEST_CAPABILITIES: PullRequestCapabilities = {
  diff: true,
  comment: true,
  actions: PULL_REQUEST_ACTIONS,
  mergeMethods: ["merge", "squash", "rebase"],
  deleteBranch: true,
  updateMethods: ["merge", "rebase"],
  search: true,
  reactions: false,
  viewedFiles: "host",
  review: {
    inlineComment: true,
    rangeComment: true,
    reply: true,
    resolve: true,
    verdicts: ["comment", "approve", "request-changes"],
  },
  reviewers: { request: true, listCandidates: true, searchCandidates: false },
  edit: { changeRequest: true, comment: true, maintainerEdits: false },
  stacks: false,
  labels: true,
  mentions: false,
  referenceSigils: ["#"],
  withheldFileDiff: false,
};

const ISSUE_CAPABILITIES: IssueCapabilities = {
  create: true,
  edit: true,
  comment: true,
  labels: true,
  assignees: true,
  reactions: false,
  templates: false,
  linkedPullRequests: false,
  events: false,
  search: true,
};

const OPEN_ISSUE_STATE: IssueState = { category: "open", name: "Open" };
const COMPLETED_ISSUE_STATE: IssueState = {
  category: "closed",
  name: "Closed",
  closeReason: "completed",
};
const NOT_PLANNED_ISSUE_STATE: IssueState = {
  category: "closed",
  name: "Closed as not planned",
  closeReason: "not planned",
};
const ISSUE_STATES: ReadonlyArray<IssueState> = [
  OPEN_ISSUE_STATE,
  COMPLETED_ISSUE_STATE,
  NOT_PLANNED_ISSUE_STATE,
];

// ── Loose JSON readers ─────────────────────────────────────────────────────────────────────────

type Json = Record<string, unknown>;

function asRecord(value: unknown): Json | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Json)
    : null;
}

function asArray(value: unknown): ReadonlyArray<unknown> {
  return Array.isArray(value) ? value : [];
}

function str(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function nonEmpty(value: unknown): string | null {
  const text = str(value)?.trim();
  return text ? text : null;
}

function count(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? Math.floor(value) : 0;
}

function parseJson(text: string, what: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    throw new Error(`gh returned unreadable JSON for ${what}.`);
  }
}

// ── gh JSON → contract mapping (exported for tests) ────────────────────────────────────────────

/** `gh`'s `author`/`user` object as a contract actor; bots keep their login without `app/`. */
export function mapGhActor(raw: unknown): PullRequestActor | null {
  const record = asRecord(raw);
  const rawLogin = nonEmpty(record?.login);
  if (record === null || rawLogin === null) return null;
  const isBot = record.is_bot === true || rawLogin.startsWith("app/");
  const login = rawLogin.replace(/^app\//, "");
  const avatar =
    nonEmpty(record.avatarUrl) ??
    nonEmpty(record.avatar_url) ??
    (isBot ? null : `https://avatars.githubusercontent.com/${encodeURIComponent(login)}`);
  return {
    ...(isBot ? { isBot: true } : {}),
    login,
    name: nonEmpty(record.name),
    avatarUrl: avatar,
  };
}

export function mapGhPullRequestState(raw: unknown): PullRequestState {
  switch (str(raw)?.toUpperCase()) {
    case "MERGED":
      return "merged";
    case "CLOSED":
      return "closed";
    default:
      return "open";
  }
}

export function mapGhMergeability(raw: unknown): PullRequestMergeability {
  switch (str(raw)?.toUpperCase()) {
    case "MERGEABLE":
      return "mergeable";
    case "CONFLICTING":
      return "conflicting";
    default:
      return "unknown";
  }
}

export function mapGhReviewDecision(raw: unknown): PullRequestReviewDecision | undefined {
  switch (str(raw)?.toUpperCase()) {
    case "APPROVED":
      return "approved";
    case "CHANGES_REQUESTED":
      return "changes-requested";
    case "REVIEW_REQUIRED":
      return "review-required";
    default:
      return undefined;
  }
}

export function mapGhLabel(raw: unknown): PullRequestLabel | null {
  const record = asRecord(raw);
  const name = nonEmpty(record?.name);
  if (record === null || name === null) return null;
  const color = nonEmpty(record.color);
  return {
    name,
    color: color === null ? null : color.startsWith("#") ? color : `#${color}`,
    description: str(record.description),
  };
}

function mapGhLabels(raw: unknown): PullRequestLabel[] {
  return asArray(raw).flatMap((entry) => {
    const label = mapGhLabel(entry);
    return label === null ? [] : [label];
  });
}

function mapCheckRunStatus(status: string, conclusion: string): PullRequestCheckStatus {
  if (status !== "COMPLETED") return status === "WAITING" ? "action-required" : "pending";
  switch (conclusion) {
    case "SUCCESS":
      return "success";
    case "FAILURE":
    case "TIMED_OUT":
    case "STARTUP_FAILURE":
      return "failure";
    case "SKIPPED":
      return "skipped";
    case "CANCELLED":
      return "cancelled";
    case "ACTION_REQUIRED":
      return "action-required";
    default:
      return "neutral";
  }
}

/** One `statusCheckRollup` entry (a check run or a commit status) as a contract check. */
export function mapGhCheck(raw: unknown): PullRequestCheck | null {
  const record = asRecord(raw);
  if (record === null) return null;
  if (record.__typename === "StatusContext" || record.context !== undefined) {
    const name = nonEmpty(record.context);
    if (name === null) return null;
    const state = str(record.state)?.toUpperCase() ?? "";
    const status: PullRequestCheckStatus =
      state === "SUCCESS"
        ? "success"
        : state === "FAILURE" || state === "ERROR"
          ? "failure"
          : "pending";
    return {
      name,
      status,
      description: str(record.description),
      url: nonEmpty(record.targetUrl),
    };
  }
  const name = nonEmpty(record.name);
  if (name === null) return null;
  return {
    name,
    status: mapCheckRunStatus(
      str(record.status)?.toUpperCase() ?? "",
      str(record.conclusion)?.toUpperCase() ?? "",
    ),
    description: nonEmpty(record.workflowName),
    url: nonEmpty(record.detailsUrl),
  };
}

export function mapGhChecks(raw: unknown): PullRequestCheck[] {
  return asArray(raw).flatMap((entry) => {
    const check = mapGhCheck(entry);
    return check === null ? [] : [check];
  });
}

/** Failing beats pending beats passing; no checks at all is no state. */
export function checksStateOf(
  checks: ReadonlyArray<PullRequestCheck>,
): PullRequestChecksState | undefined {
  if (checks.length === 0) return undefined;
  if (
    checks.some(
      (check) =>
        check.status === "failure" ||
        check.status === "cancelled" ||
        check.status === "action-required",
    )
  ) {
    return "failing";
  }
  if (checks.some((check) => check.status === "pending")) return "pending";
  return "passing";
}

function mergeMethodOf(raw: unknown): PullRequestMergeMethod | undefined {
  switch (str(raw)?.toUpperCase()) {
    case "MERGE":
      return "merge";
    case "SQUASH":
      return "squash";
    case "REBASE":
      return "rebase";
    default:
      return undefined;
  }
}

/** The project and repository a read is for. */
export interface RepositoryContext {
  readonly projectId: string;
  readonly projectTitle: string;
  readonly workspaceRoot: string;
  readonly host: string;
  /** `owner/name`. */
  readonly repository: string;
}

function titleOf(raw: Json, number: number): string {
  return nonEmpty(raw.title) ?? `#${number}`;
}

function numberOf(raw: Json): number | null {
  const value = raw.number;
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;
}

/** One `gh pr list` row as a list entry, or null when it lacks what the contract requires. */
export function mapGhPullRequestListEntry(
  raw: unknown,
  context: RepositoryContext,
  viewer: string | null,
): PullRequestListEntry | null {
  const record = asRecord(raw);
  if (record === null) return null;
  const number = numberOf(record);
  const url = nonEmpty(record.url);
  const headBranch = nonEmpty(record.headRefName);
  const baseBranch = nonEmpty(record.baseRefName);
  if (number === null || url === null || headBranch === null || baseBranch === null) return null;
  const createdAt = nonEmpty(record.createdAt) ?? EPOCH_ISO;
  const reviewDecision = mapGhReviewDecision(record.reviewDecision);
  const checksState = checksStateOf(mapGhChecks(record.statusCheckRollup));
  const requested = asArray(record.reviewRequests).some(
    (request) => viewer !== null && nonEmpty(asRecord(request)?.login) === viewer,
  );
  return {
    provider: GITHUB_KIND,
    host: context.host,
    projectId: ProjectId.make(context.projectId),
    projectTitle: context.projectTitle,
    repository: context.repository,
    number,
    title: titleOf(record, number),
    url,
    author: mapGhActor(record.author),
    headBranch,
    baseBranch,
    state: mapGhPullRequestState(record.state),
    isDraft: record.isDraft === true,
    mergeability: mapGhMergeability(record.mergeable),
    additions: count(record.additions),
    deletions: count(record.deletions),
    createdAt,
    updatedAt: nonEmpty(record.updatedAt) ?? createdAt,
    viewerReviewRequested: requested,
    labels: mapGhLabels(record.labels),
    ...(reviewDecision !== undefined ? { reviewDecision } : {}),
    ...(checksState !== undefined ? { checksState } : {}),
  };
}

/** `gh pr view` output as a summary. */
export function mapGhPullRequestSummary(
  raw: unknown,
  context: RepositoryContext,
): PullRequestSummary | null {
  const record = asRecord(raw);
  const entry = mapGhPullRequestListEntry(raw, context, null);
  if (record === null || entry === null) return null;
  const autoMerge = asRecord(record.autoMergeRequest);
  const autoMergeMethod = mergeMethodOf(autoMerge?.mergeMethod);
  const headSha = nonEmpty(record.headRefOid);
  return {
    provider: GITHUB_KIND,
    projectId: entry.projectId,
    repository: entry.repository,
    number: entry.number,
    title: entry.title,
    url: entry.url,
    state: entry.state,
    isDraft: entry.isDraft,
    headBranch: entry.headBranch,
    baseBranch: entry.baseBranch,
    closedAt: str(record.closedAt),
    mergedAt: str(record.mergedAt),
    updatedAt: entry.updatedAt,
    observedAt: DateTime.nowUnsafe().epochMilliseconds,
    author: entry.author,
    additions: entry.additions,
    deletions: entry.deletions,
    changedFiles: count(record.changedFiles),
    reviewDecision: entry.reviewDecision ?? null,
    checksState: entry.checksState ?? null,
    mergeability: entry.mergeability,
    ...(headSha !== null ? { headSha } : {}),
    // `gh pr view` always reports the auto-merge request, so null means off.
    autoMergeEnabled: autoMerge !== null,
    ...(autoMergeMethod !== undefined ? { autoMergeMethod } : {}),
  };
}

/** What the repository allows and what the viewer may do there (`gh repo view`). */
export interface RepositoryAccess {
  readonly canWrite: boolean;
  readonly merge: PullRequestMergeCapabilities;
}

export function mapGhRepositoryAccess(raw: unknown): RepositoryAccess {
  const record = asRecord(raw) ?? {};
  const permission = str(record.viewerPermission)?.toUpperCase() ?? "";
  return {
    canWrite: permission === "ADMIN" || permission === "MAINTAIN" || permission === "WRITE",
    merge: {
      merge: record.mergeCommitAllowed !== false,
      squash: record.squashMergeAllowed !== false,
      rebase: record.rebaseMergeAllowed !== false,
    },
  };
}

function viewerPermissionsFor(
  access: RepositoryAccess,
  isAuthor: boolean,
): PullRequestViewerPermissions {
  const authorActions: PullRequestViewerPermissions["actions"] = [
    "ready",
    "draft",
    "close",
    "reopen",
    "update-branch",
  ];
  return {
    actions: access.canWrite ? PULL_REQUEST_ACTIONS : isAuthor ? authorActions : [],
    comment: true,
    resolve: access.canWrite || isAuthor,
    // GitHub refuses an approval or change request from the pull request's own author.
    verdicts: isAuthor ? ["comment"] : ["comment", "approve", "request-changes"],
    requestReviewers: access.canWrite,
    updateMethods: access.canWrite || isAuthor ? ["merge", "rebase"] : [],
    labels: access.canWrite,
    editChangeRequest: access.canWrite || isAuthor,
    maintainerEdits: false,
  };
}

/** `gh pr view` output with the repository's access as the full detail. */
export function mapGhPullRequestDetail(
  raw: unknown,
  context: RepositoryContext,
  access: RepositoryAccess,
  viewer: string | null,
): PullRequestDetail | null {
  const record = asRecord(raw);
  const summary = mapGhPullRequestSummary(raw, context);
  if (record === null || summary === null) return null;
  const checks = mapGhChecks(record.statusCheckRollup);
  const reviewers = new Map<string, PullRequestActor>();
  for (const request of asArray(record.reviewRequests)) {
    const actor = mapGhActor(request);
    if (actor !== null) reviewers.set(actor.login, actor);
    // Team requests carry a slug instead of a login.
    const slug = nonEmpty(asRecord(request)?.slug) ?? nonEmpty(asRecord(request)?.name);
    if (actor === null && slug !== null) {
      reviewers.set(slug, { login: slug, name: null, avatarUrl: null });
    }
  }
  for (const review of asArray(record.latestReviews)) {
    const actor = mapGhActor(asRecord(review)?.author);
    if (actor !== null && !reviewers.has(actor.login)) reviewers.set(actor.login, actor);
  }
  const mergedBy = mapGhActor(record.mergedBy);
  const mergeCommitSha = nonEmpty(asRecord(record.mergeCommit)?.oid);
  const headOwner = nonEmpty(asRecord(record.headRepositoryOwner)?.login);
  const headName = nonEmpty(asRecord(record.headRepository)?.name);
  const mergeState = str(record.mergeStateStatus)?.toUpperCase();
  const isAuthor = viewer !== null && summary.author?.login === viewer;
  return {
    provider: GITHUB_KIND,
    capabilities: PULL_REQUEST_CAPABILITIES,
    viewerPermissions: viewerPermissionsFor(access, isAuthor),
    projectId: summary.projectId,
    projectTitle: context.projectTitle,
    workspaceRoot: context.workspaceRoot,
    repository: summary.repository,
    number: summary.number,
    title: summary.title,
    body: str(record.body) ?? "",
    url: summary.url,
    author: summary.author ?? null,
    state: summary.state,
    isDraft: summary.isDraft === true,
    mergeability: summary.mergeability ?? "unknown",
    additions: summary.additions ?? 0,
    deletions: summary.deletions ?? 0,
    changedFiles: summary.changedFiles ?? 0,
    headBranch: summary.headBranch,
    headRepositoryNameWithOwner:
      headOwner !== null && headName !== null ? `${headOwner}/${headName}` : null,
    ...(summary.headSha !== undefined ? { headSha: summary.headSha } : {}),
    baseBranch: summary.baseBranch,
    createdAt: nonEmpty(record.createdAt) ?? summary.updatedAt,
    updatedAt: summary.updatedAt,
    observedAt: DateTime.nowUnsafe().epochMilliseconds,
    mergedAt: nonEmpty(record.mergedAt),
    ...(mergeCommitSha !== null ? { mergeCommitSha } : {}),
    ...(mergedBy !== null ? { mergedBy } : {}),
    closedAt: nonEmpty(record.closedAt),
    reviewers: [...reviewers.values()],
    labels: mapGhLabels(record.labels),
    checks,
    mergeCapabilities: access.merge,
    ...(viewer !== null ? { viewer } : {}),
    baseComparison:
      mergeState === "BEHIND" ? "behind" : mergeState === "UNKNOWN" ? "unknown" : "up-to-date",
    ...(summary.autoMergeEnabled !== undefined
      ? { autoMergeEnabled: summary.autoMergeEnabled }
      : {}),
    ...(summary.autoMergeMethod !== undefined ? { autoMergeMethod: summary.autoMergeMethod } : {}),
    ...(typeof record.maintainerCanModify === "boolean"
      ? { maintainerCanModify: record.maintainerCanModify }
      : {}),
  };
}

function mapGhIssueComment(raw: unknown): PullRequestComment | null {
  const record = asRecord(raw);
  const id = nonEmpty(record?.id);
  const createdAt = nonEmpty(record?.createdAt);
  if (record === null || id === null || createdAt === null) return null;
  return {
    id,
    kind: "issue-comment",
    author: mapGhActor(record.author),
    body: str(record.body) ?? "",
    createdAt,
    url: nonEmpty(record.url),
    path: null,
    reviewState: null,
    canEdit: record.viewerDidAuthor === true,
  };
}

function mapGhReview(raw: unknown): PullRequestComment | null {
  const record = asRecord(raw);
  const id = nonEmpty(record?.id);
  const createdAt = nonEmpty(record?.submittedAt);
  const state = str(record?.state)?.toUpperCase() ?? "";
  const body = str(record?.body) ?? "";
  // A COMMENTED review with no text is the wrapper of inline comments shown in their threads.
  if (record === null || id === null || createdAt === null) return null;
  if (state === "COMMENTED" && body.trim() === "") return null;
  if (state === "PENDING") return null;
  return {
    id,
    kind: "review",
    author: mapGhActor(record.author),
    body,
    createdAt,
    url: null,
    path: null,
    reviewState: state.toLowerCase().replace(/_/g, "-"),
  };
}

function mapGhCommit(raw: unknown): PullRequestCommit | null {
  const record = asRecord(raw);
  const oid = nonEmpty(record?.oid);
  if (record === null || oid === null) return null;
  const authors = asArray(record.authors).flatMap((author) => {
    const actor = mapGhActor(author);
    return actor === null ? [] : [actor];
  });
  return {
    oid,
    messageHeadline: str(record.messageHeadline) ?? "",
    committedDate: nonEmpty(record.committedDate) ?? nonEmpty(record.authoredDate) ?? "",
    ...(authors.length > 0 ? { authors } : {}),
  };
}

function mapReviewThreadComment(raw: unknown): PullRequestThreadComment | null {
  const record = asRecord(raw);
  const id = nonEmpty(record?.id);
  const createdAt = nonEmpty(record?.createdAt);
  if (record === null || id === null || createdAt === null) return null;
  return {
    id,
    author: mapGhActor(record.author),
    body: str(record.body) ?? "",
    createdAt,
    editedAt: nonEmpty(record.lastEditedAt),
    url: nonEmpty(record.url),
    reviewUrl: nonEmpty(asRecord(record.pullRequestReview)?.url),
    canEdit: record.viewerCanUpdate === true,
  };
}

/** `reviewThreads.nodes` from the GraphQL read as contract review threads. */
export function mapGhReviewThreads(raw: unknown): PullRequestReviewThread[] {
  return asArray(raw).flatMap((node): PullRequestReviewThread[] => {
    const record = asRecord(node);
    const id = nonEmpty(record?.id);
    const path = nonEmpty(record?.path);
    if (record === null || id === null || path === null) return [];
    const line =
      typeof record.line === "number" && record.line > 0
        ? record.line
        : typeof record.originalLine === "number" && record.originalLine > 0
          ? record.originalLine
          : null;
    const commentsRecord = asRecord(record.comments);
    const comments = asArray(commentsRecord?.nodes).flatMap((comment) => {
      const mapped = mapReviewThreadComment(comment);
      return mapped === null ? [] : [mapped];
    });
    return [
      {
        id,
        path,
        line,
        side: str(record.diffSide)?.toUpperCase() === "LEFT" ? "left" : "right",
        isResolved: record.isResolved === true,
        isOutdated: record.isOutdated === true,
        comments,
        commentCount: Math.max(count(commentsRecord?.totalCount), comments.length),
        ...(typeof record.viewerCanResolve === "boolean"
          ? { canResolve: record.viewerCanResolve || record.viewerCanUnresolve === true }
          : {}),
      },
    ];
  });
}

/** `gh pr view --json comments,reviews,commits` plus GraphQL review threads as the activity. */
export function mapGhPullRequestActivity(
  raw: unknown,
  reviewThreads: unknown,
): PullRequestActivity {
  const record = asRecord(raw) ?? {};
  const comments = [
    ...asArray(record.comments).map(mapGhIssueComment),
    ...asArray(record.reviews).map(mapGhReview),
  ]
    .filter((comment): comment is PullRequestComment => comment !== null)
    .sort((left, right) => Date.parse(left.createdAt) - Date.parse(right.createdAt));
  const commits = asArray(record.commits).flatMap((commit) => {
    const mapped = mapGhCommit(commit);
    return mapped === null ? [] : [mapped];
  });
  const author = mapGhActor(record.author);
  return {
    author,
    comments,
    commentCount: comments.length,
    commentsTruncated: false,
    reviewThreads: mapGhReviewThreads(reviewThreads),
    reviewThreadsTruncated: false,
    commits,
  };
}

const TEST_PATH = /(^|\/)(__tests__|tests?|spec|e2e)(\/|$)|[._-](test|spec)\.[^/]+$/i;
const MOCK_PATH = /(^|\/)(__mocks__|mocks?|fixtures?|__snapshots__)(\/|$)|\.snap$/i;
const GENERATED_PATH =
  /(^|\/)(generated|dist|vendor)(\/|$)|(^|\/)(pnpm-lock\.yaml|package-lock\.json|yarn\.lock|Cargo\.lock|go\.sum|bun\.lockb?)$|\.min\.(js|css)$|\.pb\.go$/i;
const DOCS_PATH = /(^|\/)docs?(\/|$)|\.(md|mdx|rst|adoc|txt)$/i;

/** Splits `gh pr view --json files` line counts by what each file is, judged from its path. */
export function mapGhChangeBreakdown(raw: unknown): PullRequestChangeBreakdown {
  const record = asRecord(raw);
  const files = asArray(record?.files);
  // GitHub lists at most 100 files here; a partial split would not add up to the totals.
  if (files.length === 0 || files.length >= 100) return null;
  const zero = () => ({ additions: 0, deletions: 0 });
  const breakdown = {
    code: zero(),
    tests: zero(),
    mocks: zero(),
    generated: zero(),
    docs: zero(),
  };
  for (const file of files) {
    const entry = asRecord(file);
    const path = str(entry?.path) ?? "";
    const bucket = GENERATED_PATH.test(path)
      ? breakdown.generated
      : MOCK_PATH.test(path)
        ? breakdown.mocks
        : TEST_PATH.test(path)
          ? breakdown.tests
          : DOCS_PATH.test(path)
            ? breakdown.docs
            : breakdown.code;
    bucket.additions += count(entry?.additions);
    bucket.deletions += count(entry?.deletions);
  }
  return breakdown;
}

export function mapGhIssueState(stateRaw: unknown, reasonRaw: unknown): IssueState {
  if (str(stateRaw)?.toUpperCase() !== "CLOSED") return OPEN_ISSUE_STATE;
  switch (str(reasonRaw)?.toUpperCase()) {
    case "NOT_PLANNED":
      return NOT_PLANNED_ISSUE_STATE;
    case "DUPLICATE":
      return { category: "closed", name: "Closed as duplicate", closeReason: "duplicate" };
    default:
      return COMPLETED_ISSUE_STATE;
  }
}

function mapGhActors(raw: unknown): PullRequestActor[] {
  return asArray(raw).flatMap((entry) => {
    const actor = mapGhActor(entry);
    return actor === null ? [] : [actor];
  });
}

/** One `gh issue list`/`gh issue view` row as a listing entry. */
export function mapGhIssueListEntry(
  raw: unknown,
  context: RepositoryContext,
): IssueListEntry | null {
  const record = asRecord(raw);
  if (record === null) return null;
  const number = numberOf(record);
  const url = nonEmpty(record.url);
  if (number === null || url === null) return null;
  const createdAt = nonEmpty(record.createdAt) ?? EPOCH_ISO;
  const comments = record.comments;
  return {
    tracker: GITHUB_TRACKER,
    host: context.host,
    scope: context.repository,
    key: String(number),
    displayKey: `#${number}`,
    title: titleOf(record, number),
    url,
    author: mapGhActor(record.author),
    state: mapGhIssueState(record.state, record.stateReason),
    createdAt,
    updatedAt: nonEmpty(record.updatedAt) ?? createdAt,
    closedAt: nonEmpty(record.closedAt),
    assignees: mapGhActors(record.assignees),
    labels: mapGhLabels(record.labels),
    commentCount: Array.isArray(comments) ? comments.length : count(asRecord(comments)?.totalCount),
    projectId: ProjectId.make(context.projectId),
    projectTitle: context.projectTitle,
  };
}

function mapGhIssueComments(raw: unknown): IssueComment[] {
  return asArray(raw).flatMap((entry): IssueComment[] => {
    const record = asRecord(entry);
    const id = nonEmpty(record?.id);
    const createdAt = nonEmpty(record?.createdAt);
    if (record === null || id === null || createdAt === null) return [];
    return [
      {
        id,
        author: mapGhActor(record.author),
        body: str(record.body) ?? "",
        createdAt,
        url: nonEmpty(record.url),
      },
    ];
  });
}

// ── Review positions ───────────────────────────────────────────────────────────────────────────

/** A review position as the REST API's `line` and `side`. */
export function restLineOf(position: PullRequestReviewPosition): {
  readonly line: number;
  readonly side: "LEFT" | "RIGHT";
} {
  switch (position.kind) {
    case "added":
      return { line: position.newLine, side: "RIGHT" };
    case "deleted":
      return { line: position.oldLine, side: "LEFT" };
    case "context":
      return position.side === "left"
        ? { line: position.oldLine, side: "LEFT" }
        : { line: position.newLine, side: "RIGHT" };
  }
}

// ── Thread links ───────────────────────────────────────────────────────────────────────────────

const decodePullRequestLink = Schema.decodeUnknownOption(ThreadPullRequestLink);
const decodeIssueLink = Schema.decodeUnknownOption(ThreadIssueLink);

/** The thread's stored links in the contract shapes, dropping any entry that no longer decodes. */
export function threadLinksOf(thread: Pick<DaemonThread, "links">): {
  readonly pullRequests: ThreadPullRequestLink[];
  readonly issues: ThreadIssueLink[];
} {
  const pullRequests = (thread.links?.pullRequests ?? []).flatMap((entry) =>
    Option.match(decodePullRequestLink(entry), { onNone: () => [], onSome: (link) => [link] }),
  );
  const issues = (thread.links?.issues ?? []).flatMap((entry) =>
    Option.match(decodeIssueLink(entry), { onNone: () => [], onSome: (link) => [link] }),
  );
  return { pullRequests, issues };
}

/** The `pullRequests` / `issues` fields of a thread shell or app thread. */
export function threadLinkShellFields(thread: Pick<DaemonThread, "links">): {
  readonly pullRequests?: ThreadPullRequestLink[];
  readonly issues?: ThreadIssueLink[];
} {
  if (thread.links === undefined || thread.links === null) return {};
  const { pullRequests, issues } = threadLinksOf(thread);
  return {
    ...(pullRequests.length > 0 ? { pullRequests } : {}),
    ...(issues.length > 0 ? { issues } : {}),
  };
}

function archivedAtOf(thread: Pick<DaemonThread, "archived" | "updatedAtMs">): string | null {
  if (!thread.archived) return null;
  const archivedAt = Option.getOrThrowWith(
    DateTime.make(thread.updatedAtMs),
    () => new RangeError("Invalid time value"),
  );
  return DateTime.formatIso(archivedAt);
}

function samePullRequest(
  link: Pick<ThreadPullRequestLink, "host" | "repository" | "number">,
  key: { readonly host?: string | undefined; readonly repository: string; readonly number: number },
): boolean {
  return (
    link.number === key.number &&
    link.repository.trim().toLowerCase() === key.repository.trim().toLowerCase() &&
    (key.host === undefined || link.host.trim().toLowerCase() === key.host.trim().toLowerCase())
  );
}

/** A thread with an open (or not yet read) pull request linked, for "Keep threads with a PR". */
export function hasOpenPullRequestLink(thread: Pick<DaemonThread, "links">): boolean {
  return threadLinksOf(thread).pullRequests.some(
    (link) =>
      link.source !== "stack-dismissed" &&
      (link.snapshot === null || link.snapshot.state === "open"),
  );
}

/** A snapshot of `summary` for a thread link, as of `syncedAt`. */
export function snapshotOfSummary(
  summary: PullRequestSummary,
  syncedAt: string,
): ThreadPullRequestSnapshot {
  return {
    state: summary.state,
    title: summary.title,
    headBranch: summary.headBranch,
    baseBranch: summary.baseBranch,
    isDraft: summary.isDraft === true,
    updatedAt: summary.updatedAt,
    syncedAt,
    ...(summary.closedAt !== undefined ? { closedAt: summary.closedAt } : {}),
    ...(summary.mergedAt !== undefined ? { mergedAt: summary.mergedAt } : {}),
    ...(summary.author !== undefined ? { author: summary.author } : {}),
    ...(summary.additions !== undefined ? { additions: summary.additions } : {}),
    ...(summary.deletions !== undefined ? { deletions: summary.deletions } : {}),
    ...(summary.changedFiles !== undefined ? { changedFiles: summary.changedFiles } : {}),
    ...(summary.reviewDecision !== undefined ? { reviewDecision: summary.reviewDecision } : {}),
    ...(summary.checksState !== undefined ? { checksState: summary.checksState } : {}),
    ...(summary.mergeability !== undefined ? { mergeability: summary.mergeability } : {}),
  };
}

// ── Errors ─────────────────────────────────────────────────────────────────────────────────────

type GhFailureKind = "missing" | "unauthenticated" | "not-found" | "failed";

// Instance schemas preserve the constructor checks for errors forwarded by the adapter.
const isPullRequestError = Schema.is(
  Schema.Union([
    Schema.instanceOf(PullRequestUnavailableError),
    Schema.instanceOf(PullRequestOperationError),
  ]),
);
const isIssueError = Schema.is(
  Schema.Union([Schema.instanceOf(IssueUnavailableError), Schema.instanceOf(IssueOperationError)]),
);
const isEnvironmentInternalError = Schema.is(Schema.instanceOf(EnvironmentInternalError));

/** Why a `gh` command failed, judged from its error text. */
export function classifyGhFailure(stderr: string): GhFailureKind {
  if (
    /gh auth login|not logged in|authentication required|HTTP 401|bad credentials/i.test(stderr)
  ) {
    return "unauthenticated";
  }
  if (
    /could not resolve to a|no pull requests? found|not found|HTTP 404|no issues? found/i.test(
      stderr,
    )
  ) {
    return "not-found";
  }
  return "failed";
}

class GhCommandError extends Error {
  readonly kind: GhFailureKind;

  constructor(kind: GhFailureKind, message: string) {
    super(message);
    this.kind = kind;
    this.name = "GhCommandError";
  }
}

function pullRequestError(operation: string, error: unknown): Error {
  if (isPullRequestError(error)) return error;
  if (error instanceof GhCommandError) {
    if (error.kind === "missing") {
      return new PullRequestUnavailableError({
        reason: "cli-missing",
        provider: GITHUB_KIND,
        requirement: GH_MISSING_REQUIREMENT,
      });
    }
    if (error.kind === "unauthenticated") {
      return new PullRequestUnavailableError({
        reason: "cli-unauthenticated",
        provider: GITHUB_KIND,
        requirement: GH_SIGNED_OUT_REQUIREMENT,
      });
    }
    return new PullRequestOperationError({
      operation,
      detail: error.message.trim() || "gh failed",
      ...(error.kind === "not-found" ? { reason: "not-found" as const } : {}),
    });
  }
  const message = error instanceof Error ? error.message : String(error);
  return new PullRequestOperationError({ operation, detail: message.trim() || "failed" });
}

function issueError(operation: string, error: unknown): Error {
  if (isIssueError(error)) return error;
  if (error instanceof GhCommandError) {
    if (error.kind === "missing") {
      return new IssueUnavailableError({ reason: "tool-missing", tracker: GITHUB_TRACKER });
    }
    if (error.kind === "unauthenticated") {
      return new IssueUnavailableError({ reason: "unauthenticated", tracker: GITHUB_TRACKER });
    }
    return new IssueOperationError({
      operation,
      detail: error.message.trim() || "gh failed",
      ...(error.kind === "not-found" ? { reason: "not-found" as const } : {}),
    });
  }
  const message = error instanceof Error ? error.message : String(error);
  return new IssueOperationError({ operation, detail: message.trim() || "failed" });
}

/** The user-facing reason a whole listing could not be read, or null for a per-project error. */
function unavailableRequirement(error: unknown): string | null {
  if (error instanceof GhCommandError) {
    if (error.kind === "missing") return GH_MISSING_REQUIREMENT;
    if (error.kind === "unauthenticated") return GH_SIGNED_OUT_REQUIREMENT;
  }
  return null;
}

function errorMessage(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  return message.trim() || "gh failed";
}

// ── Small helpers ──────────────────────────────────────────────────────────────────────────────

async function mapConcurrent<T, R>(
  items: ReadonlyArray<T>,
  limit: number,
  run: (item: T) => Promise<R>,
): Promise<R[]> {
  const results: R[] = Array.from({ length: items.length });
  let next = 0;
  const worker = async () => {
    while (next < items.length) {
      const index = next++;
      results[index] = await run(items[index]!);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return results;
}

function repoFlag(host: string, repository: string): string[] {
  return ["--repo", host === GITHUB_HOST ? repository : `${host}/${repository}`];
}

function hostFlag(host: string): string[] {
  return host === GITHUB_HOST ? [] : ["--hostname", host];
}

function splitRepository(repository: string): { owner: string; name: string } {
  const slash = repository.lastIndexOf("/");
  return { owner: repository.slice(0, slash), name: repository.slice(slash + 1) };
}

function contentsPath(path: string): string {
  return path.split("/").map(encodeURIComponent).join("/");
}

/** `gh pr list --search` qualifiers for the filters `gh`'s own flags do not cover. */
export function pullRequestSearchQualifiers(input: PullRequestListInput): string[] {
  const qualifiers: string[] = [];
  const filters = input.filters;
  if (input.involvement === "reviewing") qualifiers.push("review-requested:@me");
  if (filters?.draft === "hide") qualifiers.push("draft:false");
  switch (filters?.review) {
    case "approved":
      qualifiers.push("review:approved");
      break;
    case "changes-requested":
      qualifiers.push("review:changes_requested");
      break;
    case "review-required":
      qualifiers.push("review:required");
      break;
    case "none":
      qualifiers.push("review:none");
      break;
  }
  if (filters?.checks === "passing") qualifiers.push("status:success");
  if (filters?.checks === "failing") qualifiers.push("status:failure");
  const quote = (label: string) => `"${label.replace(/"/g, "")}"`;
  for (const group of filters?.labels ?? []) {
    if (group.length > 0) qualifiers.push(`label:${group.map(quote).join(",")}`);
  }
  for (const label of filters?.excludedLabels ?? []) qualifiers.push(`-label:${quote(label)}`);
  if (input.query !== undefined) qualifiers.push(input.query);
  return qualifiers;
}

// ── Controller ─────────────────────────────────────────────────────────────────────────────────

/** What the controller needs from the adapter session. */
export interface KingsCodePullRequestDeps {
  /** Calls a daemon RPC; rejects with an error carrying the daemon's `code`. */
  readonly request: <T>(method: string, params: unknown) => Promise<T>;
  readonly projects: () => Iterable<DaemonProject>;
  readonly repositoryIdentity: (projectId: string) => RepositoryIdentity | null | undefined;
  /** The project's resolved `sidebarAutoSettleOnMerge`. */
  readonly settleOnMerge: (projectId: string) => boolean;
  /** Settles a thread whose pull request merged, running the settle actions. */
  readonly settleThread: (threadId: string) => Promise<void>;
}

export type KingsCodePullRequests = ReturnType<typeof createKingsCodePullRequests>;

/** Every WS method `invoke` answers. */
export const KINGSCODE_PULL_REQUEST_METHODS: ReadonlySet<string> = new Set<string>([
  WS_METHODS.pullRequestsList,
  WS_METHODS.pullRequestsListStats,
  WS_METHODS.pullRequestsFilterOptions,
  WS_METHODS.pullRequestsSummary,
  WS_METHODS.pullRequestsRouting,
  WS_METHODS.pullRequestsRoutingIdentity,
  WS_METHODS.pullRequestsLinkedThreads,
  WS_METHODS.pullRequestsDetail,
  WS_METHODS.pullRequestsPreview,
  WS_METHODS.pullRequestsChecks,
  WS_METHODS.pullRequestsActivity,
  WS_METHODS.pullRequestsThreadComments,
  WS_METHODS.pullRequestsDiffFileContents,
  WS_METHODS.pullRequestsFilesViewed,
  WS_METHODS.pullRequestsChangeBreakdown,
  WS_METHODS.pullRequestsSetFilesViewed,
  WS_METHODS.pullRequestsRunAction,
  WS_METHODS.pullRequestsUpdate,
  WS_METHODS.pullRequestsComment,
  WS_METHODS.pullRequestsUpdateComment,
  WS_METHODS.pullRequestsSubmitReview,
  WS_METHODS.pullRequestsReplyToThread,
  WS_METHODS.pullRequestsSetThreadResolution,
  WS_METHODS.pullRequestsInvalidate,
  WS_METHODS.pullRequestsReportState,
  WS_METHODS.pullRequestsReviewerCandidates,
  WS_METHODS.pullRequestsRequestReviewers,
  WS_METHODS.pullRequestsLabelCandidates,
  WS_METHODS.pullRequestsSetLabels,
  WS_METHODS.issuesList,
  WS_METHODS.issuesDetail,
  WS_METHODS.issuesComments,
  WS_METHODS.issuesTemplates,
  WS_METHODS.issuesCandidates,
  WS_METHODS.issuesCreate,
  WS_METHODS.issuesComment,
  WS_METHODS.issuesUpdate,
  WS_METHODS.issuesSetState,
  WS_METHODS.issuesLinkedThreads,
]);

type ThreadLinkCommand = Extract<
  OrchestrationV2Command,
  {
    readonly type:
      | "thread.pull-request.link"
      | "thread.pull-request.unlink"
      | "thread.pull-request-link.sync"
      | "thread.pull-request.watch"
      | "thread.pull-request.sync"
      | "thread.issue.link"
      | "thread.issue.unlink";
  }
>;

export function createKingsCodePullRequests(deps: KingsCodePullRequestDeps) {
  const viewerByHost = new Map<string, Promise<string | null>>();
  const accessByRepository = new Map<string, Promise<RepositoryAccess>>();
  const statsByKey = new Map<string, { additions: number; deletions: number }>();
  const linkWrites = new Map<string, Promise<unknown>>();

  // ── gh plumbing ──

  const runGh = async (cwd: string, args: string[], stdin?: string): Promise<string> => {
    let result: GhRunResult;
    try {
      result = await deps.request<GhRunResult>("gh.run", {
        cwd,
        args,
        ...(stdin !== undefined ? { stdin } : {}),
      });
    } catch (error) {
      const code = (error as { readonly code?: unknown } | null)?.code;
      if (code === "gh_missing") throw new GhCommandError("missing", errorMessage(error));
      throw error;
    }
    if (!result.success) {
      const text = result.stderr.trim() || result.stdout.trim() || "gh failed";
      throw new GhCommandError(classifyGhFailure(text), text);
    }
    return result.stdout;
  };

  const ghJson = async (cwd: string, args: string[], what: string, stdin?: string) =>
    parseJson(await runGh(cwd, args, stdin), what);

  const graphql = async (
    context: RepositoryContext,
    query: string,
    variables: Record<string, string | number>,
  ): Promise<Json> => {
    const args = ["api", "graphql", ...hostFlag(context.host), "-f", `query=${query}`];
    for (const [key, value] of Object.entries(variables)) {
      // -F sends numbers typed; -f keeps strings (an owner named "123" stays a string).
      args.push(typeof value === "number" ? "-F" : "-f", `${key}=${value}`);
    }
    const payload = asRecord(await ghJson(context.workspaceRoot, args, "a GraphQL read"));
    const errors = asArray(payload?.errors);
    if (errors.length > 0) {
      const message = nonEmpty(asRecord(errors[0])?.message) ?? "GraphQL request failed";
      throw new GhCommandError(classifyGhFailure(message), message);
    }
    return asRecord(payload?.data) ?? {};
  };

  // ── Projects and repositories ──

  const contextOf = (project: DaemonProject): RepositoryContext | null => {
    const identity = deps.repositoryIdentity(project.id);
    if (identity === null || identity === undefined || identity.provider !== GITHUB_KIND) {
      return null;
    }
    const repository = identity.displayName ?? `${identity.owner ?? ""}/${identity.name ?? ""}`;
    const host = identity.canonicalKey.split("/")[0] ?? GITHUB_HOST;
    if (!repository.includes("/")) return null;
    return {
      projectId: project.id,
      projectTitle: project.name.trim() || repository,
      workspaceRoot: project.rootPath,
      host,
      repository,
    };
  };

  const projectById = (projectId: string): DaemonProject | undefined => {
    for (const project of deps.projects()) if (project.id === projectId) return project;
    return undefined;
  };

  /** The project's GitHub context, pointed at `repository` when the ref names another one. */
  const requireContext = (
    projectId: string,
    repository?: string,
    host?: string,
  ): RepositoryContext => {
    const project = projectById(projectId);
    const context = project === undefined ? null : contextOf(project);
    if (context === null) {
      throw new PullRequestUnavailableError({ reason: "provider-unsupported" });
    }
    return {
      ...context,
      ...(repository !== undefined ? { repository: repository.trim() } : {}),
      ...(host !== undefined ? { host: host.trim().toLowerCase() } : {}),
    };
  };

  const requireIssueContext = (ref: IssueScopeRef): RepositoryContext => {
    if (ref.tracker !== GITHUB_TRACKER) {
      throw new IssueUnavailableError({ reason: "tracker-unsupported", tracker: ref.tracker });
    }
    const project = projectById(ref.projectId);
    const context = project === undefined ? null : contextOf(project);
    if (context === null) {
      throw new IssueUnavailableError({ reason: "tracker-unsupported", tracker: ref.tracker });
    }
    return { ...context, repository: ref.scope.trim(), host: ref.host?.trim() || context.host };
  };

  const githubProjects = (filter?: {
    readonly projectId?: string | undefined;
    readonly projectIds?: ReadonlyArray<string> | undefined;
    readonly excludeProjectIds?: ReadonlyArray<string> | undefined;
    readonly host?: string | undefined;
  }): RepositoryContext[] => {
    const wanted =
      filter?.projectId !== undefined
        ? new Set([filter.projectId])
        : filter?.projectIds !== undefined
          ? new Set(filter.projectIds)
          : null;
    const excluded = new Set(filter?.excludeProjectIds ?? []);
    const seen = new Set<string>();
    const contexts: RepositoryContext[] = [];
    for (const project of deps.projects()) {
      if (wanted !== null && !wanted.has(project.id)) continue;
      if (excluded.has(project.id)) continue;
      const context = contextOf(project);
      if (context === null) continue;
      if (filter?.host !== undefined && filter.host.toLowerCase() !== context.host) continue;
      // Two projects on one repository list its pull requests once.
      const key = `${context.host}/${context.repository}`.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      contexts.push(context);
    }
    return contexts;
  };

  const viewerFor = (context: RepositoryContext): Promise<string | null> => {
    let viewer = viewerByHost.get(context.host);
    if (viewer === undefined) {
      viewer = runGh(context.workspaceRoot, [
        "api",
        "user",
        ...hostFlag(context.host),
        "--jq",
        ".login",
      ])
        .then((login) => login.trim() || null)
        .catch((error: unknown) => {
          viewerByHost.delete(context.host);
          throw error;
        });
      viewerByHost.set(context.host, viewer);
    }
    return viewer;
  };

  const accessFor = (context: RepositoryContext): Promise<RepositoryAccess> => {
    const key = `${context.host}/${context.repository}`.toLowerCase();
    let access = accessByRepository.get(key);
    if (access === undefined) {
      const repo =
        context.host === GITHUB_HOST ? context.repository : `${context.host}/${context.repository}`;
      access = ghJson(
        context.workspaceRoot,
        [
          "repo",
          "view",
          repo,
          "--json",
          "viewerPermission,mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed",
        ],
        "the repository",
      )
        .then(mapGhRepositoryAccess)
        .catch((error: unknown) => {
          accessByRepository.delete(key);
          throw error;
        });
      accessByRepository.set(key, access);
    }
    return access;
  };

  const statsKey = (projectId: string, repository: string, number: number) =>
    `${projectId}\u0000${repository.toLowerCase()}\u0000${number}`;

  const viewPullRequest = (context: RepositoryContext, number: number, fields: string) =>
    ghJson(
      context.workspaceRoot,
      [
        "pr",
        "view",
        String(number),
        ...repoFlag(context.host, context.repository),
        "--json",
        fields,
      ],
      `pull request #${number}`,
    );

  const readSummary = async (ref: PullRequestRef): Promise<PullRequestSummary> => {
    const context = requireContext(ref.projectId, ref.repository, ref.host);
    const raw = await viewPullRequest(context, ref.number, PR_SUMMARY_FIELDS);
    const summary = mapGhPullRequestSummary(raw, context);
    if (summary === null) throw new Error(`gh returned no pull request #${ref.number}.`);
    statsByKey.set(statsKey(ref.projectId, context.repository, ref.number), {
      additions: summary.additions ?? 0,
      deletions: summary.deletions ?? 0,
    });
    return summary;
  };

  // ── Thread links ──

  /** Applies `change` to the thread's stored links, one write per thread at a time. */
  const updateThreadLinks = (
    threadId: string,
    change: (links: {
      pullRequests: ThreadPullRequestLink[];
      issues: ThreadIssueLink[];
    }) => { pullRequests?: ThreadPullRequestLink[]; issues?: ThreadIssueLink[] } | null,
  ): Promise<DaemonThread> => {
    const previous = linkWrites.get(threadId) ?? Promise.resolve();
    const next = previous
      .catch(() => undefined)
      .then(async () => {
        const { thread } = await deps.request<ThreadGetResult>("thread.get", { threadId });
        const changed = change(threadLinksOf(thread));
        if (changed === null) return thread;
        const result = await deps.request<ThreadSetLinksResult>("thread.set_links", {
          threadId,
          ...changed,
        });
        return result.thread;
      });
    linkWrites.set(threadId, next);
    void next.finally(() => {
      if (linkWrites.get(threadId) === next) linkWrites.delete(threadId);
    });
    return next;
  };

  const listThreads = async (): Promise<DaemonThread[]> =>
    (await deps.request<ThreadListResult>("thread.list", { includeArchived: true })).threads;

  /**
   * Records a pull request's latest state on every thread linking it, settling a thread whose
   * pull request just merged when the project's "Auto-settle merged threads" is on.
   */
  const recordPullRequestSummary = async (
    summary: Pick<PullRequestSummary, "repository" | "number"> & Partial<PullRequestSummary>,
    host: string | undefined,
    threads?: ReadonlyArray<DaemonThread>,
  ): Promise<void> => {
    const syncedAt = DateTime.formatIso(DateTime.nowUnsafe());
    for (const thread of threads ?? (await listThreads())) {
      const linked = threadLinksOf(thread).pullRequests.find((link) =>
        samePullRequest(link, { host, repository: summary.repository, number: summary.number }),
      );
      if (linked === undefined) continue;
      const wasMerged = linked.snapshot?.state === "merged";
      const snapshot: ThreadPullRequestSnapshot | null =
        summary.title !== undefined &&
        summary.headBranch !== undefined &&
        summary.baseBranch !== undefined &&
        summary.state !== undefined &&
        summary.updatedAt !== undefined
          ? snapshotOfSummary(summary as PullRequestSummary, syncedAt)
          : linked.snapshot === null || summary.state === undefined
            ? linked.snapshot
            : {
                ...linked.snapshot,
                state: summary.state,
                ...(summary.isDraft !== undefined ? { isDraft: summary.isDraft } : {}),
                syncedAt,
              };
      if (snapshot === null) continue;
      const { syncedAt: _previousSync, ...previousRest } = linked.snapshot ?? { syncedAt };
      const { syncedAt: _nextSync, ...nextRest } = snapshot;
      if (linked.snapshot !== null && JSON.stringify(previousRest) === JSON.stringify(nextRest)) {
        continue;
      }
      await updateThreadLinks(thread.id, (links) => ({
        pullRequests: links.pullRequests.map((link) =>
          samePullRequest(link, linked) ? { ...link, snapshot } : link,
        ),
      }));
      const organization = thread.organization;
      if (
        !wasMerged &&
        snapshot.state === "merged" &&
        !thread.archived &&
        deps.settleOnMerge(thread.projectId) &&
        (organization === undefined ||
          organization === null ||
          (organization.settledAtMs === null && organization.settledOverride === null))
      ) {
        await deps.settleThread(thread.id).catch(() => undefined);
      }
    }
  };

  /** Re-reads every open pull request linked to a live thread. */
  const syncLinkedPullRequests = async (): Promise<void> => {
    const threads = (await listThreads()).filter((thread) => !thread.archived);
    const seen = new Set<string>();
    for (const thread of threads) {
      for (const link of threadLinksOf(thread).pullRequests) {
        if (link.snapshot !== null && link.snapshot.state !== "open") continue;
        const key = `${link.host}/${link.repository}#${link.number}`.toLowerCase();
        if (seen.has(key)) continue;
        seen.add(key);
        try {
          const summary = await readSummary({
            projectId: ProjectId.make(thread.projectId),
            host: link.host,
            repository: link.repository,
            number: link.number,
          });
          await recordPullRequestSummary(summary, link.host, threads);
        } catch {
          // gh missing, signed out or the pull request gone: keep the last snapshot.
        }
      }
    }
  };

  const dispatchThreadCommand = async (cmd: ThreadLinkCommand): Promise<void> => {
    switch (cmd.type) {
      case "thread.pull-request.link": {
        const now = DateTime.formatIso(DateTime.nowUnsafe());
        const thread = await updateThreadLinks(cmd.threadId, (links) => {
          if (links.pullRequests.some((link) => samePullRequest(link, cmd))) {
            return {
              pullRequests: links.pullRequests.map((link) =>
                samePullRequest(link, cmd) && link.source === "stack-dismissed"
                  ? { ...link, source: cmd.source }
                  : link,
              ),
            };
          }
          const link: ThreadPullRequestLink = {
            host: cmd.host,
            repository: cmd.repository,
            number: cmd.number,
            url: cmd.url,
            ...(cmd.repositoryWebUrl !== undefined
              ? { repositoryWebUrl: cmd.repositoryWebUrl }
              : {}),
            source: cmd.source,
            linkedAt: now,
            snapshot: null,
            stack: null,
          };
          return { pullRequests: [...links.pullRequests, link] };
        });
        // Fill the new link's snapshot in the background; the link itself is already saved.
        void readSummary({
          projectId: ProjectId.make(thread.projectId),
          host: cmd.host,
          repository: cmd.repository,
          number: cmd.number,
        })
          .then((summary) => recordPullRequestSummary(summary, cmd.host, [thread]))
          .catch(() => undefined);
        return;
      }
      case "thread.pull-request.unlink":
        await updateThreadLinks(cmd.threadId, (links) => ({
          pullRequests: links.pullRequests.filter((link) => !samePullRequest(link, cmd)),
        }));
        return;
      case "thread.pull-request-link.sync":
        await updateThreadLinks(cmd.threadId, (links) => ({
          pullRequests: links.pullRequests.map((link) =>
            samePullRequest(link, cmd)
              ? { ...link, snapshot: cmd.snapshot, stack: cmd.stack }
              : link,
          ),
        }));
        return;
      case "thread.pull-request.watch":
        if (cmd.watching) {
          throw new Error("Watching pull request checks isn't available in KingsCode yet.");
        }
        // Nothing starts a watch here, so stopping one only clears a stale record.
        await updateThreadLinks(cmd.threadId, (links) =>
          links.pullRequests.some((link) => samePullRequest(link, cmd) && link.watch !== undefined)
            ? {
                pullRequests: links.pullRequests.map((link) => {
                  if (!samePullRequest(link, cmd)) return link;
                  const { watch: _watch, ...rest } = link;
                  return rest;
                }),
              }
            : null,
        );
        return;
      case "thread.pull-request.sync":
        throw new Error("Pull request branch sync isn't available in KingsCode yet.");
      case "thread.issue.link": {
        const now = DateTime.formatIso(DateTime.nowUnsafe());
        await updateThreadLinks(cmd.threadId, (links) => {
          const key = threadIssueKeyOf(cmd);
          if (links.issues.some((link) => threadIssueKeyOf(link) === key)) return null;
          const link: ThreadIssueLink = {
            tracker: cmd.tracker,
            host: cmd.host,
            scope: cmd.scope,
            key: cmd.key,
            projectId: cmd.projectId,
            url: cmd.url,
            source: cmd.source,
            linkedAt: now,
            displayKey: cmd.displayKey,
            title: cmd.title,
          };
          return { issues: [...links.issues, link] };
        });
        return;
      }
      case "thread.issue.unlink": {
        const key = threadIssueKeyOf(cmd);
        await updateThreadLinks(cmd.threadId, (links) => ({
          issues: links.issues.filter((link) => threadIssueKeyOf(link) !== key),
        }));
        return;
      }
    }
  };

  // ── Pull request reads ──

  const listPullRequests = async (input: PullRequestListInput): Promise<PullRequestListResult> => {
    const contexts = githubProjects(input);
    if (input.projectId !== undefined && contexts.length === 0) {
      throw new PullRequestUnavailableError({ reason: "provider-unsupported" });
    }
    const limit = input.limit ?? DEFAULT_LIST_LIMIT;
    const viewers: Record<string, string> = {};
    const errors: PullRequestListResult["errors"][number][] = [];
    const entries: PullRequestListEntry[] = [];
    let truncated = false;
    let requirement: string | null = null;
    let failures = 0;
    await mapConcurrent(contexts, PROJECT_CONCURRENCY, async (context) => {
      try {
        const viewer = await viewerFor(context).catch((error: unknown) => {
          if (unavailableRequirement(error) !== null) throw error;
          return null;
        });
        if (viewer !== null) viewers[context.host] = viewer;
        const args = [
          "pr",
          "list",
          ...repoFlag(context.host, context.repository),
          "--state",
          input.state,
          "--limit",
          String(limit),
          "--json",
          `${PR_LIST_FIELDS},reviewRequests`,
        ];
        if (input.involvement === "authored") args.push("--author", "@me");
        else if (input.filters?.author !== undefined) args.push("--author", input.filters.author);
        if (input.filters?.draft === "only") args.push("--draft");
        const search = pullRequestSearchQualifiers(input);
        if (search.length > 0) args.push("--search", search.join(" "));
        const rows = asArray(await ghJson(context.workspaceRoot, args, "pull requests"));
        if (rows.length >= limit) truncated = true;
        for (const row of rows) {
          const entry = mapGhPullRequestListEntry(row, context, viewer);
          if (entry === null) continue;
          statsByKey.set(statsKey(context.projectId, entry.repository, entry.number), {
            additions: entry.additions,
            deletions: entry.deletions,
          });
          entries.push(entry);
        }
      } catch (error) {
        failures += 1;
        requirement ??= unavailableRequirement(error);
        errors.push({
          projectId: ProjectId.make(context.projectId),
          projectTitle: context.projectTitle,
          message: unavailableRequirement(error) ?? errorMessage(error),
        });
      }
    });
    const hosts = new Map<string, RepositoryContext[]>();
    for (const context of contexts) {
      hosts.set(context.host, [...(hosts.get(context.host) ?? []), context]);
    }
    const result: PullRequestListResult = {
      viewers,
      providers: [...hosts].map(([host, hostContexts]) => ({
        host,
        kind: GITHUB_KIND,
        searchesOnHost: true,
        actions: PULL_REQUEST_ACTIONS,
        projectCount: hostContexts.length,
        projectIds: hostContexts.map((context) => ProjectId.make(context.projectId)),
        configured: requirement === null,
        detail: requirement,
      })),
      entries: entries.sort(
        (left, right) => Date.parse(right.updatedAt) - Date.parse(left.updatedAt),
      ),
      errors,
      truncated,
      nextCursors: {},
    };
    if (contexts.length > 0 && failures === contexts.length && requirement !== null) {
      const missing = requirement === GH_MISSING_REQUIREMENT;
      throw new PullRequestUnavailableError({
        reason: missing ? "cli-missing" : "cli-unauthenticated",
        provider: GITHUB_KIND,
        requirement,
        listResult: result,
      });
    }
    return result;
  };

  const listStats = async (
    input: PullRequestListStatsInput,
  ): Promise<PullRequestListStatsResult> => {
    const stats = await mapConcurrent(input.refs, PROJECT_CONCURRENCY, async (ref) => {
      const key = statsKey(ref.projectId, ref.repository, ref.number);
      let known = statsByKey.get(key);
      if (known === undefined) {
        try {
          await readSummary(ref);
          known = statsByKey.get(key);
        } catch {
          return null;
        }
      }
      return known === undefined
        ? null
        : {
            projectId: ref.projectId,
            repository: ref.repository,
            number: ref.number,
            additions: known.additions,
            deletions: known.deletions,
          };
    });
    return { stats: stats.filter((stat) => stat !== null) };
  };

  const filterOptions = async (
    input: PullRequestFilterOptionsInput,
  ): Promise<PullRequestFilterOptions> => {
    const empty: PullRequestFilterOptions = {
      labels: [],
      authors: [],
      references: [],
      truncated: false,
    };
    const contexts = githubProjects(input);
    const context = contexts[0];
    if (context === undefined) return empty;
    switch (input.kind) {
      case "labels": {
        const raw = await ghJson(
          context.workspaceRoot,
          ["api", ...hostFlag(context.host), `repos/${context.repository}/labels?per_page=100`],
          "labels",
        );
        const query = input.query?.toLowerCase();
        const labels = mapGhLabels(raw).filter(
          (label) => query === undefined || label.name.toLowerCase().includes(query),
        );
        return { ...empty, labels, truncated: asArray(raw).length >= 100 };
      }
      case "authors": {
        const raw = await ghJson(
          context.workspaceRoot,
          [
            "pr",
            "list",
            ...repoFlag(context.host, context.repository),
            "--state",
            "all",
            "--limit",
            "100",
            "--json",
            "author",
          ],
          "pull request authors",
        );
        const authors = new Map<string, PullRequestActor>();
        const query = input.query?.toLowerCase();
        for (const row of asArray(raw)) {
          const actor = mapGhActor(asRecord(row)?.author);
          if (actor === null) continue;
          if (query !== undefined && !actor.login.toLowerCase().includes(query)) continue;
          authors.set(actor.login, actor);
        }
        return { ...empty, authors: [...authors.values()] };
      }
      case "references": {
        const q = [`repo:${context.repository}`, input.query ?? ""].join(" ").trim();
        const raw = asRecord(
          await ghJson(
            context.workspaceRoot,
            [
              "api",
              ...hostFlag(context.host),
              "-X",
              "GET",
              "search/issues",
              "-f",
              `q=${q}`,
              "-f",
              "per_page=20",
              "-f",
              "sort=updated",
            ],
            "issue references",
          ),
        );
        const references = asArray(raw?.items).flatMap(
          (item): PullRequestFilterOptions["references"][number][] => {
            const record = asRecord(item);
            const number = record === null ? null : numberOf(record);
            if (record === null || number === null) return [];
            const isPullRequest = asRecord(record.pull_request) !== null;
            const merged = nonEmpty(asRecord(record.pull_request)?.merged_at) !== null;
            return [
              {
                reference: `#${number}`,
                kind: isPullRequest ? "change-request" : "issue",
                number,
                title: str(record.title) ?? "",
                state: merged ? "merged" : str(record.state) === "closed" ? "closed" : "open",
              },
            ];
          },
        );
        return { ...empty, references, truncated: raw?.incomplete_results === true };
      }
    }
  };

  const detail = async (ref: PullRequestRef): Promise<PullRequestDetail> => {
    const context = requireContext(ref.projectId, ref.repository, ref.host);
    const [raw, access, viewer] = await Promise.all([
      viewPullRequest(context, ref.number, PR_DETAIL_FIELDS),
      accessFor(context),
      viewerFor(context).catch(() => null),
    ]);
    const mapped = mapGhPullRequestDetail(raw, context, access, viewer);
    if (mapped === null) throw new Error(`gh returned no pull request #${ref.number}.`);
    statsByKey.set(statsKey(ref.projectId, context.repository, ref.number), {
      additions: mapped.additions,
      deletions: mapped.deletions,
    });
    return mapped;
  };

  const REVIEW_THREADS_QUERY = `query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){reviewThreads(first:100){nodes{id isResolved isOutdated path line originalLine diffSide viewerCanResolve viewerCanUnresolve comments(first:100){totalCount nodes{id author{login avatarUrl} body createdAt lastEditedAt url viewerCanUpdate pullRequestReview{url}}}}}}}}`;

  const activity = async (ref: PullRequestRef): Promise<PullRequestActivity> => {
    const context = requireContext(ref.projectId, ref.repository, ref.host);
    const { owner, name } = splitRepository(context.repository);
    const [raw, threads] = await Promise.all([
      viewPullRequest(context, ref.number, "author,comments,reviews,commits"),
      graphql(context, REVIEW_THREADS_QUERY, { owner, name, number: ref.number }),
    ]);
    const reviewThreads = asRecord(
      asRecord(asRecord(threads.repository)?.pullRequest)?.reviewThreads,
    )?.nodes;
    return mapGhPullRequestActivity(raw, reviewThreads);
  };

  const checks = async (ref: PullRequestRef): Promise<PullRequestChecks> => {
    const context = requireContext(ref.projectId, ref.repository, ref.host);
    const raw = asRecord(await viewPullRequest(context, ref.number, "state,statusCheckRollup"));
    return {
      observedAt: DateTime.nowUnsafe().epochMilliseconds,
      state: mapGhPullRequestState(raw?.state),
      checks: mapGhChecks(raw?.statusCheckRollup),
    };
  };

  const readFileAt = async (context: RepositoryContext, path: string, ref: string) => {
    try {
      return await runGh(context.workspaceRoot, [
        "api",
        ...hostFlag(context.host),
        "-H",
        "Accept: application/vnd.github.raw",
        `repos/${context.repository}/contents/${contentsPath(path)}?ref=${encodeURIComponent(ref)}`,
      ]);
    } catch (error) {
      if (error instanceof GhCommandError && error.kind === "not-found") return "";
      throw error;
    }
  };

  const diffFileContents = async (
    input: PullRequestDiffFileContentsInput,
  ): Promise<PullRequestDiffFileContentsResult> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    let oldRef: string;
    let newRef: string;
    if (input.commit !== undefined) {
      newRef = input.commit;
      oldRef = (
        await runGh(context.workspaceRoot, [
          "api",
          ...hostFlag(context.host),
          `repos/${context.repository}/commits/${input.commit}`,
          "--jq",
          ".parents[0].sha",
        ])
      ).trim();
    } else {
      const raw = asRecord(await viewPullRequest(context, input.number, "baseRefName,headRefOid"));
      newRef = str(raw?.headRefOid) ?? "";
      const base = str(raw?.baseRefName) ?? "";
      // The diff is against the merge base, not the base branch's current tip.
      oldRef = (
        await runGh(context.workspaceRoot, [
          "api",
          ...hostFlag(context.host),
          `repos/${context.repository}/compare/${encodeURIComponent(base)}...${newRef}`,
          "--jq",
          ".merge_base_commit.sha",
        ])
      ).trim();
    }
    const [oldContents, newContents] = await Promise.all([
      input.changeType === "new" || oldRef === ""
        ? Promise.resolve("")
        : readFileAt(context, input.oldPath, oldRef),
      input.changeType === "deleted"
        ? Promise.resolve("")
        : readFileAt(context, input.newPath, newRef),
    ]);
    return { oldContents, newContents };
  };

  const FILES_VIEWED_QUERY = `query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){id files(first:100){pageInfo{hasNextPage} nodes{path viewerViewedState}}}}}`;

  const filesViewed = async (ref: PullRequestRef): Promise<PullRequestFilesViewedResult> => {
    const context = requireContext(ref.projectId, ref.repository, ref.host);
    const { owner, name } = splitRepository(context.repository);
    const data = await graphql(context, FILES_VIEWED_QUERY, { owner, name, number: ref.number });
    const files = asRecord(asRecord(asRecord(data.repository)?.pullRequest)?.files);
    const viewed = asArray(files?.nodes).flatMap((node): PullRequestFileViewed[] => {
      const record = asRecord(node);
      const path = str(record?.path);
      const state = str(record?.viewerViewedState)?.toUpperCase();
      if (path === null || path === "") return [];
      if (state === "VIEWED") return [{ path, state: "viewed" }];
      if (state === "DISMISSED") return [{ path, state: "dismissed" }];
      return [];
    });
    return { files: viewed, truncated: asRecord(files?.pageInfo)?.hasNextPage === true };
  };

  const pullRequestNodeId = async (context: RepositoryContext, number: number) => {
    const raw = asRecord(await viewPullRequest(context, number, "id"));
    const id = nonEmpty(raw?.id);
    if (id === null) throw new Error(`gh returned no id for pull request #${number}.`);
    return id;
  };

  // ── Pull request writes ──

  const runAction = async (
    input: PullRequestActionInput,
  ): Promise<PullRequestSummary | undefined> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    const number = String(input.number);
    const repo = repoFlag(context.host, context.repository);
    const methodFlag = (method: PullRequestMergeMethod | undefined) => {
      switch (method) {
        case "squash":
          return "--squash";
        case "rebase":
        case "fast-forward":
          return "--rebase";
        default:
          return "--merge";
      }
    };
    switch (input.action) {
      case "merge":
        if (input.mergeMethod === "fast-forward") {
          throw new PullRequestOperationError({
            operation: "merge",
            detail: "GitHub cannot fast-forward merge a pull request.",
          });
        }
        await runGh(context.workspaceRoot, [
          "pr",
          "merge",
          number,
          ...repo,
          methodFlag(input.mergeMethod),
          ...(input.expectedHeadSha !== undefined
            ? ["--match-head-commit", input.expectedHeadSha]
            : []),
        ]);
        break;
      case "enable-auto-merge":
        await runGh(context.workspaceRoot, [
          "pr",
          "merge",
          number,
          ...repo,
          "--auto",
          methodFlag(input.mergeMethod),
        ]);
        break;
      case "disable-auto-merge":
        await runGh(context.workspaceRoot, ["pr", "merge", number, ...repo, "--disable-auto"]);
        break;
      case "ready":
        await runGh(context.workspaceRoot, ["pr", "ready", number, ...repo]);
        break;
      case "draft":
        await runGh(context.workspaceRoot, ["pr", "ready", number, ...repo, "--undo"]);
        break;
      case "close":
        await runGh(context.workspaceRoot, ["pr", "close", number, ...repo]);
        break;
      case "reopen":
        await runGh(context.workspaceRoot, ["pr", "reopen", number, ...repo]);
        break;
      case "update-branch":
        await runGh(context.workspaceRoot, [
          "pr",
          "update-branch",
          number,
          ...repo,
          ...(input.updateMethod === "rebase" ? ["--rebase"] : []),
        ]);
        break;
      case "delete-branch": {
        const raw = asRecord(
          await viewPullRequest(context, input.number, "headRefName,isCrossRepository"),
        );
        const branch = nonEmpty(raw?.headRefName);
        if (branch === null || raw?.isCrossRepository === true) {
          throw new PullRequestOperationError({
            operation: "delete-branch",
            detail: "This pull request's branch is not in this repository.",
          });
        }
        await runGh(context.workspaceRoot, [
          "api",
          ...hostFlag(context.host),
          "-X",
          "DELETE",
          `repos/${context.repository}/git/refs/heads/${contentsPath(branch)}`,
        ]);
        break;
      }
      default:
        throw new PullRequestOperationError({
          operation: input.action,
          detail: `${input.action} isn't available in KingsCode yet.`,
        });
    }
    const summary = await readSummary(input).catch(() => undefined);
    if (summary !== undefined) {
      await recordPullRequestSummary(summary, input.host).catch(() => undefined);
    }
    return input.replyWithSummary === true ? summary : undefined;
  };

  const updatePullRequest = async (input: PullRequestUpdateInput): Promise<void> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    if (input.maintainerCanModify !== undefined) {
      throw new PullRequestOperationError({
        operation: "update",
        detail: "Changing maintainer edits isn't available in KingsCode yet.",
      });
    }
    if (input.title === undefined && input.body === undefined) return;
    await runGh(
      context.workspaceRoot,
      [
        "pr",
        "edit",
        String(input.number),
        ...repoFlag(context.host, context.repository),
        ...(input.title !== undefined ? ["--title", input.title] : []),
        ...(input.body !== undefined ? ["--body-file", "-"] : []),
      ],
      input.body,
    );
  };

  const comment = async (input: PullRequestCommentInput): Promise<void> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    await runGh(
      context.workspaceRoot,
      [
        "pr",
        "comment",
        String(input.number),
        ...repoFlag(context.host, context.repository),
        "--body-file",
        "-",
      ],
      input.body,
    );
  };

  const mutate = async (
    context: RepositoryContext,
    mutation: string,
    variables: Record<string, string>,
  ) => {
    await graphql(context, mutation, variables);
  };

  const updateComment = async (input: PullRequestCommentUpdateInput): Promise<void> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    await mutate(
      context,
      input.kind === "issue-comment"
        ? `mutation($id:ID!,$body:String!){updateIssueComment(input:{id:$id,body:$body}){clientMutationId}}`
        : `mutation($id:ID!,$body:String!){updatePullRequestReviewComment(input:{pullRequestReviewCommentId:$id,body:$body}){clientMutationId}}`,
      { id: input.commentId, body: input.body },
    );
  };

  const submitReview = async (input: PullRequestSubmitReviewInput): Promise<void> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    const event =
      input.verdict === "approve"
        ? "APPROVE"
        : input.verdict === "request-changes"
          ? "REQUEST_CHANGES"
          : "COMMENT";
    const comments = input.comments.map((draft) => {
      const end = restLineOf(draft.position);
      const start = draft.startPosition === undefined ? null : restLineOf(draft.startPosition);
      return {
        path: draft.path,
        body: draft.body,
        line: end.line,
        side: end.side,
        ...(start !== null && (start.line !== end.line || start.side !== end.side)
          ? { start_line: start.line, start_side: start.side }
          : {}),
      };
    });
    const payload = {
      event,
      body: input.body,
      ...(input.expectedHeadSha !== undefined ? { commit_id: input.expectedHeadSha } : {}),
      ...(comments.length > 0 ? { comments } : {}),
    };
    await runGh(
      context.workspaceRoot,
      [
        "api",
        ...hostFlag(context.host),
        "-X",
        "POST",
        `repos/${context.repository}/pulls/${input.number}/reviews`,
        "--input",
        "-",
      ],
      JSON.stringify(payload),
    );
  };

  const replyToThread = async (input: PullRequestThreadReplyInput): Promise<void> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    await mutate(
      context,
      `mutation($id:ID!,$body:String!){addPullRequestReviewThreadReply(input:{pullRequestReviewThreadId:$id,body:$body}){clientMutationId}}`,
      { id: input.threadId, body: input.body },
    );
  };

  const setThreadResolution = async (input: PullRequestThreadResolutionInput): Promise<void> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    await mutate(
      context,
      input.resolved
        ? `mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){clientMutationId}}`
        : `mutation($id:ID!){unresolveReviewThread(input:{threadId:$id}){clientMutationId}}`,
      { id: input.threadId },
    );
  };

  const setFilesViewed = async (input: PullRequestSetFilesViewedInput): Promise<void> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    const pullRequestId = await pullRequestNodeId(context, input.number);
    for (const file of input.files) {
      await mutate(
        context,
        file.viewed
          ? `mutation($id:ID!,$path:String!){markFileAsViewed(input:{pullRequestId:$id,path:$path}){clientMutationId}}`
          : `mutation($id:ID!,$path:String!){unmarkFileAsViewed(input:{pullRequestId:$id,path:$path}){clientMutationId}}`,
        { id: pullRequestId, path: file.path },
      );
    }
  };

  const reviewerCandidates = async (
    ref: PullRequestRef,
  ): Promise<PullRequestReviewerCandidateList> => {
    const context = requireContext(ref.projectId, ref.repository, ref.host);
    const [collaborators, raw] = await Promise.all([
      ghJson(
        context.workspaceRoot,
        [
          "api",
          ...hostFlag(context.host),
          `repos/${context.repository}/collaborators?per_page=100`,
        ],
        "collaborators",
      ).catch(() => []),
      viewPullRequest(context, ref.number, "author,reviewRequests"),
    ]);
    const record = asRecord(raw);
    const author = mapGhActor(record?.author)?.login;
    const requested = new Set(
      asArray(record?.reviewRequests).flatMap((request) => {
        const login = nonEmpty(asRecord(request)?.login);
        return login === null ? [] : [login];
      }),
    );
    const candidates = asArray(collaborators).flatMap(
      (entry): PullRequestReviewerCandidateList["candidates"][number][] => {
        const actor = mapGhActor(entry);
        if (actor === null || actor.login === author) return [];
        return [
          { ...actor, id: actor.login, kind: "user", isRequested: requested.has(actor.login) },
        ];
      },
    );
    return { candidates, truncated: asArray(collaborators).length >= 100 };
  };

  const requestReviewers = async (input: PullRequestReviewerRequestInput): Promise<void> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    const names = input.reviewers.map((reviewer) => reviewer.id).join(",");
    await runGh(context.workspaceRoot, [
      "pr",
      "edit",
      String(input.number),
      ...repoFlag(context.host, context.repository),
      input.requested ? "--add-reviewer" : "--remove-reviewer",
      names,
    ]);
  };

  const labelCandidates = async (ref: PullRequestRef): Promise<PullRequestLabelCandidateList> => {
    const context = requireContext(ref.projectId, ref.repository, ref.host);
    const [rawLabels, raw] = await Promise.all([
      ghJson(
        context.workspaceRoot,
        ["api", ...hostFlag(context.host), `repos/${context.repository}/labels?per_page=100`],
        "labels",
      ),
      viewPullRequest(context, ref.number, "labels"),
    ]);
    const applied = new Set(mapGhLabels(asRecord(raw)?.labels).map((label) => label.name));
    return {
      candidates: mapGhLabels(rawLabels).map((label) => ({
        ...label,
        description: label.description ?? null,
        isApplied: applied.has(label.name),
      })),
      truncated: asArray(rawLabels).length >= 100,
    };
  };

  const setLabels = async (input: PullRequestLabelChangeInput): Promise<void> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    await runGh(context.workspaceRoot, [
      "pr",
      "edit",
      String(input.number),
      ...repoFlag(context.host, context.repository),
      input.applied ? "--add-label" : "--remove-label",
      input.labels.join(","),
    ]);
  };

  const linkedThreads = async (ref: PullRequestRef): Promise<PullRequestLinkedThreadsResult> => {
    const threads = await listThreads();
    return {
      threads: threads
        .filter((thread) =>
          threadLinksOf(thread).pullRequests.some(
            (link) => link.source !== "stack-dismissed" && samePullRequest(link, ref),
          ),
        )
        .sort((left, right) => right.updatedAtMs - left.updatedAtMs)
        .map((thread) => ({
          id: ThreadId.make(thread.id),
          projectId: ProjectId.make(thread.projectId),
          title: thread.title,
          archivedAt: archivedAtOf(thread),
          settled: thread.organization?.settledAtMs != null,
        })),
    };
  };

  const routing = async (ref: PullRequestRef): Promise<PullRequestRoutingResult> => {
    const context = requireContext(ref.projectId, ref.repository, ref.host);
    const viewer = await viewerFor(context);
    if (viewer === null) {
      throw new PullRequestUnavailableError({
        reason: "cli-unauthenticated",
        provider: GITHUB_KIND,
        requirement: GH_SIGNED_OUT_REQUIREMENT,
      });
    }
    return {
      accountId: viewer,
      host: context.host,
      provider: GITHUB_KIND,
      viewer,
      projectTitle: context.projectTitle,
      workspaceRoot: context.workspaceRoot,
    };
  };

  const routingIdentity = async (
    input: PullRequestRoutingIdentityInput,
  ): Promise<PullRequestRoutingIdentityResult> => {
    const context = githubProjects({ host: input.host })[0];
    if (context === undefined) {
      throw new PullRequestUnavailableError({
        reason: "repository-without-project",
        host: input.host,
      });
    }
    const viewer = await viewerFor(context);
    if (viewer === null) {
      throw new PullRequestUnavailableError({
        reason: "cli-unauthenticated",
        provider: GITHUB_KIND,
        requirement: GH_SIGNED_OUT_REQUIREMENT,
      });
    }
    return { accountId: viewer, host: context.host, provider: GITHUB_KIND, viewer };
  };

  const preview = async (ref: PullRequestRef): Promise<PullRequestPreview> => {
    const summary = await readSummary(ref);
    return {
      projectId: summary.projectId,
      repository: summary.repository,
      number: summary.number,
      title: summary.title,
      url: summary.url,
      author: summary.author ?? null,
      state: summary.state,
      isDraft: summary.isDraft === true,
      createdAt: summary.updatedAt,
      updatedAt: summary.updatedAt,
      observedAt: DateTime.nowUnsafe().epochMilliseconds,
    };
  };

  const changeBreakdown = async (ref: PullRequestRef): Promise<PullRequestChangeBreakdown> => {
    const context = requireContext(ref.projectId, ref.repository, ref.host);
    return mapGhChangeBreakdown(await viewPullRequest(context, ref.number, "files"));
  };

  const invalidate = (input: PullRequestInvalidateInput): void => {
    if (input.reference === undefined) {
      viewerByHost.clear();
      accessByRepository.clear();
      statsByKey.clear();
      return;
    }
    statsByKey.delete(
      statsKey(input.reference.projectId, input.reference.repository, input.reference.number),
    );
  };

  const reportState = async (input: PullRequestReportStateInput): Promise<void> => {
    await recordPullRequestSummary(
      {
        repository: input.reference.repository,
        number: input.reference.number,
        state: input.state,
        ...(input.isDraft !== undefined ? { isDraft: input.isDraft } : {}),
      },
      input.reference.host,
    );
  };

  /** `gh pr diff` (or one commit's diff) for the pull request diff loader. */
  const diff = async (input: PullRequestDiffInput): Promise<PullRequestDiffResult> => {
    const context = requireContext(input.projectId, input.repository, input.host);
    const patch =
      input.commit !== undefined
        ? await runGh(context.workspaceRoot, [
            "api",
            ...hostFlag(context.host),
            "-H",
            "Accept: application/vnd.github.diff",
            `repos/${context.repository}/commits/${input.commit}`,
          ])
        : // Not `--patch`: that prints one mail-formatted patch per commit, so a file touched by
          // two commits would render twice instead of as the pull request's combined change.
          await runGh(context.workspaceRoot, [
            "pr",
            "diff",
            String(input.number),
            ...repoFlag(context.host, context.repository),
          ]);
    return { patch, truncated: false, nextCursor: null };
  };

  // ── Issues ──

  const listIssues = async (input: IssueListInput): Promise<IssueListResult> => {
    const contexts = githubProjects(input);
    const limit = input.limit ?? DEFAULT_LIST_LIMIT;
    const viewers: Record<string, string> = {};
    const errors: IssueListResult["errors"][number][] = [];
    const entries: IssueListEntry[] = [];
    let requirement: string | null = null;
    await mapConcurrent(contexts, PROJECT_CONCURRENCY, async (context) => {
      try {
        if (input.involvement !== undefined && input.involvement !== "all") {
          const viewer = await viewerFor(context);
          if (viewer !== null) viewers[context.host] = viewer;
        }
        const args = [
          "issue",
          "list",
          ...repoFlag(context.host, context.repository),
          "--state",
          input.state,
          "--limit",
          String(limit),
          "--json",
          ISSUE_LIST_FIELDS,
        ];
        if (input.involvement === "assigned") args.push("--assignee", "@me");
        else if (input.assignee !== undefined) args.push("--assignee", input.assignee);
        if (input.involvement === "authored") args.push("--author", "@me");
        if (input.involvement === "mentioned") args.push("--mention", "@me");
        for (const label of input.labels ?? []) args.push("--label", label);
        const search = [
          ...(input.query !== undefined ? [input.query] : []),
          ...(input.sort === "created" ? ["sort:created-desc"] : []),
        ];
        if (search.length > 0) args.push("--search", search.join(" "));
        for (const row of asArray(await ghJson(context.workspaceRoot, args, "issues"))) {
          const entry = mapGhIssueListEntry(row, context);
          if (entry !== null) entries.push(entry);
        }
      } catch (error) {
        requirement ??= unavailableRequirement(error);
        errors.push({
          projectId: ProjectId.make(context.projectId),
          projectTitle: context.projectTitle,
          message: unavailableRequirement(error) ?? errorMessage(error),
        });
      }
    });
    const sortKey = (entry: IssueListEntry) =>
      Date.parse(input.sort === "created" ? entry.createdAt : entry.updatedAt);
    const hosts = new Map<string, number>();
    for (const context of contexts) hosts.set(context.host, (hosts.get(context.host) ?? 0) + 1);
    return {
      viewers,
      trackers: [...hosts].map(([host, projectCount]) => ({
        tracker: GITHUB_TRACKER,
        host,
        projectCount,
        capabilities: ISSUE_CAPABILITIES,
        configured: requirement === null,
        detail: requirement,
      })),
      entries: entries.sort((left, right) => sortKey(right) - sortKey(left)),
      errors,
      nextCursors: {},
      scopes: contexts.map((context) => ({
        projectId: ProjectId.make(context.projectId),
        tracker: GITHUB_TRACKER,
        host: context.host,
        scope: context.repository,
      })),
    };
  };

  const issueDetail = async (input: IssueDetailInput): Promise<IssueDetail> => {
    const context = requireIssueContext(input);
    const [raw, access, viewer] = await Promise.all([
      ghJson(
        context.workspaceRoot,
        [
          "issue",
          "view",
          input.key,
          ...repoFlag(context.host, context.repository),
          "--json",
          `${ISSUE_LIST_FIELDS},body`,
        ],
        `issue #${input.key}`,
      ),
      accessFor(context).catch(() => mapGhRepositoryAccess({})),
      viewerFor(context).catch(() => null),
    ]);
    const entry = mapGhIssueListEntry(raw, context);
    if (entry === null) throw new Error(`gh returned no issue #${input.key}.`);
    const record = asRecord(raw) ?? {};
    const isAuthor = viewer !== null && entry.author?.login === viewer;
    const canWrite = access.canWrite;
    return {
      ...entry,
      writable: true,
      capabilities: ISSUE_CAPABILITIES,
      viewerPermissions: {
        setState: canWrite || isAuthor,
        comment: true,
        edit: canWrite || isAuthor,
        labels: canWrite,
        assignees: canWrite,
      },
      states: ISSUE_STATES,
      viewer,
      body: str(record.body) ?? "",
      comments: mapGhIssueComments(record.comments),
      commentsCursor: null,
      events: [],
      linkedPullRequests: [],
    };
  };

  const issueCandidates = async (ref: IssueScopeRef): Promise<IssueCandidates> => {
    const context = requireIssueContext(ref);
    const [labels, assignees] = await Promise.all([
      ghJson(
        context.workspaceRoot,
        ["api", ...hostFlag(context.host), `repos/${context.repository}/labels?per_page=100`],
        "labels",
      ),
      ghJson(
        context.workspaceRoot,
        ["api", ...hostFlag(context.host), `repos/${context.repository}/assignees?per_page=100`],
        "assignees",
      ),
    ]);
    return {
      labels: mapGhLabels(labels).map((label) => ({
        ...label,
        description: label.description ?? null,
      })),
      assignees: mapGhActors(assignees).map((actor) => ({ ...actor, id: actor.login })),
      truncated: asArray(labels).length >= 100 || asArray(assignees).length >= 100,
    };
  };

  const createIssue = async (input: IssueCreateInput): Promise<IssueCreateResult> => {
    const context = requireIssueContext(input);
    const output = await runGh(
      context.workspaceRoot,
      [
        "issue",
        "create",
        ...repoFlag(context.host, context.repository),
        "--title",
        input.title,
        "--body-file",
        "-",
        ...input.labels.flatMap((label) => ["--label", label]),
        ...input.assignees.flatMap((assignee) => ["--assignee", assignee]),
      ],
      input.body,
    );
    const url = output.trim().split(/\s+/).at(-1) ?? "";
    const key = /\/issues\/(\d+)/.exec(url)?.[1];
    if (key === undefined) throw new Error(`gh did not report the new issue: ${output.trim()}`);
    return { key, displayKey: `#${key}`, url };
  };

  const commentOnIssue = async (input: IssueCommentInput): Promise<void> => {
    const context = requireIssueContext(input);
    if (input.body.trim() === "") throw new Error("A comment needs some text.");
    await runGh(
      context.workspaceRoot,
      [
        "issue",
        "comment",
        input.key,
        ...repoFlag(context.host, context.repository),
        "--body-file",
        "-",
      ],
      input.body,
    );
  };

  const updateIssue = async (input: IssueUpdateInput): Promise<void> => {
    const context = requireIssueContext(input);
    const args = ["issue", "edit", input.key, ...repoFlag(context.host, context.repository)];
    const baseLength = args.length;
    if (input.title !== undefined) args.push("--title", input.title);
    if (input.body !== undefined) args.push("--body-file", "-");
    if (input.labels !== undefined || input.assignees !== undefined) {
      // `labels` and `assignees` are whole sets; gh edits them as additions and removals.
      const current = asRecord(
        await ghJson(
          context.workspaceRoot,
          [
            "issue",
            "view",
            input.key,
            ...repoFlag(context.host, context.repository),
            "--json",
            "labels,assignees",
          ],
          `issue #${input.key}`,
        ),
      );
      const diffSets = (now: ReadonlyArray<string>, next: ReadonlyArray<string>) => ({
        add: next.filter((name) => !now.includes(name)),
        remove: now.filter((name) => !next.includes(name)),
      });
      if (input.labels !== undefined) {
        const now = mapGhLabels(current?.labels).map((label) => label.name);
        const { add, remove } = diffSets(now, input.labels);
        if (add.length > 0) args.push("--add-label", add.join(","));
        if (remove.length > 0) args.push("--remove-label", remove.join(","));
      }
      if (input.assignees !== undefined) {
        const now = mapGhActors(current?.assignees).map((actor) => actor.login);
        const { add, remove } = diffSets(now, input.assignees);
        if (add.length > 0) args.push("--add-assignee", add.join(","));
        if (remove.length > 0) args.push("--remove-assignee", remove.join(","));
      }
    }
    if (args.length === baseLength) return;
    await runGh(context.workspaceRoot, args, input.body);
  };

  const setIssueState = async (input: IssueSetStateInput): Promise<void> => {
    const context = requireIssueContext(input);
    const repo = repoFlag(context.host, context.repository);
    const state = ISSUE_STATES.find((candidate) => candidate.name === input.state);
    if (state === undefined) throw new Error(`An issue cannot move to "${input.state}".`);
    if (state.category === "open") {
      await runGh(context.workspaceRoot, ["issue", "reopen", input.key, ...repo]);
      return;
    }
    await runGh(context.workspaceRoot, [
      "issue",
      "close",
      input.key,
      ...repo,
      "--reason",
      state.closeReason ?? "completed",
    ]);
  };

  const issueLinkedThreads = async (
    key: Parameters<typeof threadIssueKeyOf>[0],
  ): Promise<IssueLinkedThreadsResult> => {
    const wanted = threadIssueKeyOf(key);
    const threads = await listThreads();
    return {
      threads: threads
        .filter((thread) =>
          threadLinksOf(thread).issues.some((link) => threadIssueKeyOf(link) === wanted),
        )
        .sort((left, right) => right.updatedAtMs - left.updatedAtMs)
        .map((thread) => ({
          id: ThreadId.make(thread.id),
          projectId: ProjectId.make(thread.projectId),
          title: thread.title,
          archivedAt: archivedAtOf(thread),
          settled: thread.organization?.settledAtMs != null,
        })),
    };
  };

  /** Answers one of `KINGSCODE_PULL_REQUEST_METHODS`. */
  const invoke = async (method: string, payload: unknown): Promise<unknown> => {
    const pr = <T>(operation: string, run: () => Promise<T>) =>
      run().catch((error: unknown) => {
        throw pullRequestError(operation, error);
      });
    const issue = <T>(operation: string, run: () => Promise<T>) =>
      run().catch((error: unknown) => {
        throw issueError(operation, error);
      });
    const input = payload as never;
    switch (method) {
      case WS_METHODS.pullRequestsList:
        return pr("list", () => listPullRequests(input));
      case WS_METHODS.pullRequestsListStats:
        return pr("listStats", () => listStats(input));
      case WS_METHODS.pullRequestsFilterOptions:
        return pr("filterOptions", () => filterOptions(input));
      case WS_METHODS.pullRequestsSummary:
        return pr("summary", () => readSummary(input));
      case WS_METHODS.pullRequestsRouting:
        return pr("routing", () => routing(input));
      case WS_METHODS.pullRequestsRoutingIdentity:
        return pr("routingIdentity", () => routingIdentity(input));
      case WS_METHODS.pullRequestsLinkedThreads:
        return pr("linkedThreads", () => linkedThreads(input));
      case WS_METHODS.pullRequestsDetail:
        return pr("detail", () => detail(input));
      case WS_METHODS.pullRequestsPreview:
        return pr("preview", () => preview(input));
      case WS_METHODS.pullRequestsChecks:
        return pr("checks", () => checks(input));
      case WS_METHODS.pullRequestsActivity:
        return pr("activity", () => activity(input));
      case WS_METHODS.pullRequestsThreadComments:
        // Activity reads each thread's first 100 comments and hands out no cursor.
        return { comments: [], nextCursor: null } satisfies PullRequestThreadCommentsResult;
      case WS_METHODS.pullRequestsDiffFileContents:
        return pr("diffFileContents", () => diffFileContents(input));
      case WS_METHODS.pullRequestsFilesViewed:
        return pr("filesViewed", () => filesViewed(input));
      case WS_METHODS.pullRequestsChangeBreakdown:
        return pr("changeBreakdown", () => changeBreakdown(input));
      case WS_METHODS.pullRequestsSetFilesViewed:
        return pr("setFilesViewed", () => setFilesViewed(input));
      case WS_METHODS.pullRequestsRunAction:
        return pr("runAction", () => runAction(input));
      case WS_METHODS.pullRequestsUpdate:
        return pr("update", () => updatePullRequest(input));
      case WS_METHODS.pullRequestsComment:
        return pr("comment", () => comment(input));
      case WS_METHODS.pullRequestsUpdateComment:
        return pr("updateComment", () => updateComment(input));
      case WS_METHODS.pullRequestsSubmitReview:
        return pr("submitReview", () => submitReview(input));
      case WS_METHODS.pullRequestsReplyToThread:
        return pr("replyToThread", () => replyToThread(input));
      case WS_METHODS.pullRequestsSetThreadResolution:
        return pr("setThreadResolution", () => setThreadResolution(input));
      case WS_METHODS.pullRequestsInvalidate:
        invalidate(input);
        return undefined;
      case WS_METHODS.pullRequestsReportState:
        return pr("reportState", () => reportState(input));
      case WS_METHODS.pullRequestsReviewerCandidates:
        return pr("reviewerCandidates", () => reviewerCandidates(input));
      case WS_METHODS.pullRequestsRequestReviewers:
        return pr("requestReviewers", () => requestReviewers(input));
      case WS_METHODS.pullRequestsLabelCandidates:
        return pr("labelCandidates", () => labelCandidates(input));
      case WS_METHODS.pullRequestsSetLabels:
        return pr("setLabels", () => setLabels(input));
      case WS_METHODS.issuesList:
        return issue("list", () => listIssues(input));
      case WS_METHODS.issuesDetail:
        return issue("detail", () => issueDetail(input));
      case WS_METHODS.issuesComments:
        // The detail carries the whole conversation, so there are never older pages.
        return { comments: [], nextCursor: null } satisfies IssueCommentsPage;
      case WS_METHODS.issuesTemplates:
        requireIssueContext(input as IssueScopeRef);
        return { templates: [], blankIssuesEnabled: true } satisfies IssueTemplateList;
      case WS_METHODS.issuesCandidates:
        return issue("candidates", () => issueCandidates(input));
      case WS_METHODS.issuesCreate:
        return issue("create", () => createIssue(input));
      case WS_METHODS.issuesComment:
        return issue("comment", () => commentOnIssue(input));
      case WS_METHODS.issuesUpdate:
        return issue("update", () => updateIssue(input));
      case WS_METHODS.issuesSetState:
        return issue("setState", () => setIssueState(input));
      case WS_METHODS.issuesLinkedThreads:
        return issue("linkedThreads", () => issueLinkedThreads(input));
      default:
        throw new Error(`${method} isn't handled by the pull request module.`);
    }
  };

  /** The pull request diff the detail panel's code tab reads. */
  const loadDiff = (input: PullRequestDiffInput): Promise<PullRequestDiffResult> =>
    diff(input).catch((error: unknown) => {
      throw pullRequestError("diff", error);
    });

  return { invoke, dispatchThreadCommand, syncLinkedPullRequests, loadDiff };
}

// ── Diff loader bridge ─────────────────────────────────────────────────────────────────────────

const activePullRequestsByEnvironment = new Map<EnvironmentId, KingsCodePullRequests>();
let fallbackActivePullRequests: KingsCodePullRequests | null = null;

/**
 * Registers `controller` for `environmentId` (or clears it when `null`).
 * Passing `expected` on removal avoids clearing a newer session's controller during reconnects.
 */
export function setActiveKingsCodePullRequests(
  controller: KingsCodePullRequests | null,
  environmentId?: EnvironmentId,
  expected?: KingsCodePullRequests,
): void {
  if (environmentId === undefined) {
    if (controller === null) {
      fallbackActivePullRequests = null;
      activePullRequestsByEnvironment.clear();
    } else {
      fallbackActivePullRequests = controller;
    }
    return;
  }
  if (controller === null) {
    if (expected === undefined || activePullRequestsByEnvironment.get(environmentId) === expected) {
      activePullRequestsByEnvironment.delete(environmentId);
    }
    return;
  }
  activePullRequestsByEnvironment.set(environmentId, controller);
}

/**
 * Loads a pull request diff for the connection runtime's `PullRequestDiffLoader`, failing with
 * the environment error type that loader declares.
 */
export async function loadKingsCodePullRequestDiff(
  input: PullRequestDiffInput,
  environmentId?: EnvironmentId,
): Promise<PullRequestDiffResult> {
  const controller =
    (environmentId !== undefined
      ? activePullRequestsByEnvironment.get(environmentId)
      : undefined) ?? fallbackActivePullRequests;
  if (controller === null || controller === undefined) {
    throw new EnvironmentInternalError({
      code: "internal_error",
      reason: "internal_error",
      detail: "KingsCode is not connected.",
      traceId: "kingscode",
    });
  }
  try {
    return await controller.loadDiff(input);
  } catch (error) {
    throw new EnvironmentInternalError({
      code: "internal_error",
      reason: "internal_error",
      detail: errorMessage(error),
      traceId: "kingscode",
    });
  }
}

/**
 * The daemon serves no pull request diff HTTP route, so the default loader's POST always fails;
 * this one reads the diff through `gh` like the rest of the pull request pages.
 */
export const layerKingsCodePullRequestDiffLoader = Layer.succeed(
  PullRequestDiffLoader.PullRequestDiffLoader,
  PullRequestDiffLoader.PullRequestDiffLoader.of({
    load: Effect.fn("PullRequestDiffLoader.PullRequestDiffLoader.load")((prepared, input) =>
      Effect.tryPromise({
        try: () => loadKingsCodePullRequestDiff(input, prepared.environmentId),
        catch: (error) =>
          isEnvironmentInternalError(error)
            ? error
            : new EnvironmentInternalError({
                code: "internal_error",
                reason: "internal_error",
                detail: errorMessage(error),
                traceId: "kingscode",
              }),
      }),
    ),
  }),
);
