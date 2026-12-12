// Reads the thread's current PR link or the PR reported for its checked-out branch.
import { resolveThreadCurrentPullRequestLink } from "@t3tools/client-runtime/thread-pull-requests";
import type {
  OrchestrationV2ThreadProjection,
  PullRequestRef,
  PullRequestSummary,
  VcsStatusResult,
} from "@t3tools/contracts";
import { useIsFocused } from "expo-router";
import { useEffect, useMemo, useState } from "react";
import { StyleSheet, View } from "react-native";

import { BrowserRow, useBrowserColors } from "./browserRows.tsx";
import { usePullRequestRead, usePullRequestRefreshes } from "./pullRequestReads.ts";
import { PullRequestStatus, pullRequestDetailsHref } from "./pullRequestRows.tsx";
import { parsePullRequestAddress } from "./pullRequests.ts";
import type { ThreadSession } from "./watchThread.ts";

export type ThreadPullRequestMetadata = Pick<
  OrchestrationV2ThreadProjection["thread"],
  "projectId" | "branch" | "pullRequests" | "linkedPullRequest" | "branchPullRequest"
>;

type PullRequestPresentation = Pick<
  PullRequestSummary,
  "title" | "state" | "isDraft" | "checksState"
>;

function threadPullRequest(
  thread: ThreadPullRequestMetadata,
  status: VcsStatusResult | null,
): { readonly reference: PullRequestRef; readonly preview?: PullRequestPresentation } | null {
  const current = resolveThreadCurrentPullRequestLink(thread.pullRequests ?? []);
  if (current) {
    return {
      reference: {
        projectId: thread.projectId,
        host: current.host,
        repository: current.repository,
        number: current.number,
      },
      preview: current.snapshot ?? undefined,
    };
  }

  // ThreadStatusIndicators.tsx prefers a stored link and only trusts live Git status
  // as a fallback when it describes the thread's branch.
  const linked = thread.linkedPullRequest ?? thread.branchPullRequest;
  if (linked) {
    const address = parsePullRequestAddress(linked.url);
    return {
      reference: {
        projectId: linked.projectId,
        repository: linked.repository,
        number: linked.number,
        host: address?.host ?? "github.com",
      },
    };
  }

  const detected = status?.pr;
  if (!thread.branch || status?.refName !== thread.branch || detected?.state !== "open")
    return null;
  const address = parsePullRequestAddress(detected.url);
  if (!address || address.number !== detected.number) return null;
  return {
    reference: { projectId: thread.projectId, ...address },
    preview: detected,
  };
}

/** Shows the current PR without opening a second Git status subscription. */
export function ThreadPullRequestCard({
  environmentId,
  thread,
  status,
  session,
  busy,
}: {
  readonly environmentId: string;
  readonly thread: ThreadPullRequestMetadata;
  readonly status: VcsStatusResult | null;
  readonly session: ThreadSession | undefined;
  readonly busy: boolean;
}) {
  const target = threadPullRequest(thread, status);
  if (!target) return null;
  const { reference, preview } = target;
  return (
    <LinkedPullRequest
      key={JSON.stringify([
        reference.projectId,
        reference.host,
        reference.repository,
        reference.number,
      ])}
      environmentId={environmentId}
      reference={reference}
      preview={preview}
      session={session}
      busy={busy}
    />
  );
}

function LinkedPullRequest({
  environmentId,
  reference,
  preview,
  session,
  busy,
}: {
  readonly environmentId: string;
  readonly reference: PullRequestRef;
  readonly preview: PullRequestPresentation | undefined;
  readonly session: ThreadSession | undefined;
  readonly busy: boolean;
}) {
  const colors = useBrowserColors();
  const focused = useIsFocused();
  const pullRequests = focused ? session?.pullRequests : undefined;
  const { projectId, host, repository, number } = reference;
  const revision = usePullRequestRefreshes(pullRequests);
  const [pollRevision, setPollRevision] = useState(0);
  const read = useMemo(
    () =>
      pullRequests &&
      ((signal: AbortSignal) =>
        pullRequests.summary({ projectId, host, repository, number }, signal)),
    [pullRequests, projectId, host, repository, number],
  );
  const summary = usePullRequestRead(
    read,
    revision + pollRevision,
    "Could not load linked pull request status.",
  );
  const pullRequest = summary.value ?? preview;
  useEffect(() => {
    if (!read || summary.loading || pullRequest?.state === "merged") return;
    const timer = setTimeout(() => setPollRevision((value) => value + 1), 60_000);
    return () => clearTimeout(timer);
  }, [read, summary.loading, pullRequest?.state]);

  return (
    <View style={[styles.card, { borderColor: colors.line }]}>
      <BrowserRow
        href={pullRequestDetailsHref(environmentId, reference)}
        title={`#${number} ${pullRequest?.title ?? "Pull request"}`}
        disabled={!session || busy}
      >
        <PullRequestStatus
          state={pullRequest?.state}
          isDraft={pullRequest?.isDraft}
          checks={pullRequest?.checksState}
        />
      </BrowserRow>
    </View>
  );
}

const styles = StyleSheet.create({
  card: { borderWidth: StyleSheet.hairlineWidth, borderRadius: 8, paddingHorizontal: 10 },
});
