// Shows the PR, its check runs, and the combined GitHub patch on the connected machine.
import {
  pullRequestChecksRefreshIntervalMs,
  resolvePullRequestDetailChecks,
} from "@t3tools/client-runtime/pull-request-checks";
import type { PullRequestCheckStatus, PullRequestRef } from "@t3tools/contracts";
import { useIsFocused, useLocalSearchParams, useRouter } from "expo-router";
import { useEffect, useMemo, useState } from "react";
import { ActivityIndicator, Alert, Linking, StyleSheet, Text, View } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import {
  browserStyles,
  ConnectionIndicator,
  spacing,
  withAlpha,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";
import { PullRequestCheckout } from "../../../../src/pullRequestCheckoutView.tsx";
import { usePullRequestRead, usePullRequestRefreshes } from "../../../../src/pullRequestReads.ts";
import { PullRequestStatus } from "../../../../src/pullRequestRows.tsx";
import {
  githubPullRequestLink,
  readPullRequestReference,
  summarizePullRequestChecks,
} from "../../../../src/pullRequests.ts";
import { ThreadActionButton } from "../../../../src/threadActionButton.tsx";
import { indexThreadChanges } from "../../../../src/threadChanges.ts";
import { DiffCounts, ThreadChangesList } from "../../../../src/threadChangesView.tsx";
import type { ConnectionSnapshot } from "../../../../src/watchEnvironment.ts";

const CHECK_STATUS_LABELS: Record<PullRequestCheckStatus, string> = {
  pending: "Pending",
  "action-required": "Action required",
  success: "Passed",
  failure: "Failed",
  skipped: "Skipped",
  neutral: "Neutral",
  cancelled: "Cancelled",
};

export default function PullRequestDetailsScreen() {
  const { environmentId, projectId, number, repository, host } = useLocalSearchParams<{
    environmentId: string;
    projectId: string;
    number: string;
    repository?: string;
    host?: string;
  }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  const environment = environments.find(({ id }) => id === environmentId);
  const reference = useMemo(
    () => readPullRequestReference({ projectId, number, repository, host }),
    [projectId, number, repository, host],
  );

  return (
    <SafeAreaView
      edges={["bottom", "left", "right"]}
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
    >
      {isLoading ? (
        <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading pull request" />
      ) : environment && reference ? (
        <PullRequestDetails
          key={JSON.stringify([environmentId, projectId, repository, host, number])}
          environmentId={environmentId}
          reference={reference}
          connection={connections[environmentId]}
        />
      ) : (
        <View style={browserStyles.content}>
          <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
            {storageError ?? "Pull request not found."}
          </Text>
        </View>
      )}
    </SafeAreaView>
  );
}

function PullRequestDetails({
  environmentId,
  reference,
  connection,
}: {
  readonly environmentId: string;
  readonly reference: PullRequestRef;
  readonly connection?: ConnectionSnapshot;
}) {
  const colors = useBrowserColors();
  const router = useRouter();
  const focused = useIsFocused();
  const session = focused ? connection?.threadSession : undefined;
  const pullRequests = session?.pullRequests;
  const project = connection?.shell?.projects.find(({ id }) => id === reference.projectId);
  const refreshRevision = usePullRequestRefreshes(pullRequests);
  const [manualRevision, setManualRevision] = useState(0);
  const [checkRevision, setCheckRevision] = useState(0);
  const revision = manualRevision + refreshRevision;
  const readDetail = useMemo(
    () =>
      pullRequests &&
      ((signal: AbortSignal) => pullRequests.detail({ ...reference, allowStale: false }, signal)),
    [pullRequests, reference],
  );
  const readChecks = useMemo(
    () => pullRequests && ((signal: AbortSignal) => pullRequests.checks(reference, signal)),
    [pullRequests, reference],
  );
  const readDiff = useMemo(
    () =>
      pullRequests &&
      (async (signal: AbortSignal) => {
        // Web's Code tab reads the combined patch from the same KingsCode diff loader.
        const result = await pullRequests.diff(reference, signal);
        const indexed = indexThreadChanges({ diff: result.patch });
        return {
          ...indexed,
          isTruncated: indexed.isTruncated || result.truncated || result.nextCursor !== null,
        };
      }),
    [pullRequests, reference],
  );

  const detailRead = usePullRequestRead(readDetail, revision, "Could not load the pull request.");
  const checks = usePullRequestRead(
    detailRead.value ? readChecks : undefined,
    revision + checkRevision,
    "Could not refresh check runs.",
  );
  const diff = usePullRequestRead(readDiff, revision, "Could not load changed files.");
  const detail = resolvePullRequestDetailChecks(
    detailRead.value ?? null,
    checks.value ?? null,
    true,
  );
  const reportedChecks = detail?.checks;
  const checkInterval = reportedChecks
    ? pullRequestChecksRefreshIntervalMs(reportedChecks)
    : undefined;
  useEffect(() => {
    if (
      !session ||
      detail?.state !== "open" ||
      checks.value === null ||
      checks.loading ||
      checkInterval === undefined
    )
      return;
    const refresh = setTimeout(() => setCheckRevision((value) => value + 1), checkInterval);
    return () => clearTimeout(refresh);
  }, [session, detail?.state, checks.value, checks.loading, checkInterval]);

  const [linkError, setLinkError] = useState(false);
  const [openingLink, setOpeningLink] = useState(false);
  const githubUrl = detail ? githubPullRequestLink(detail.url) : null;
  const refreshing = detailRead.loading || diff.loading;
  const refresh = () => {
    if (session && !refreshing) setManualRevision((value) => value + 1);
  };
  const error = detailRead.error ?? diff.error;
  return (
    <ThreadChangesList
      files={diff.value?.files}
      refreshing={refreshing && !!detail}
      onRefresh={session ? refresh : undefined}
      header={
        <View style={styles.summary}>
          {!connection?.threadSession && (
            <>
              <ConnectionIndicator status={connection?.status} />
              {!detail && (
                <Text style={{ color: colors.muted }}>
                  Connect to this machine to load the pull request.
                </Text>
              )}
            </>
          )}
          {!detail && detailRead.loading && (
            <ActivityIndicator accessibilityLabel="Loading pull request" />
          )}
          {detail && (
            <>
              <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
                #{detail.number} {detail.title}
              </Text>
              <PullRequestStatus
                state={detail.state}
                isDraft={detail.isDraft}
                checks={summarizePullRequestChecks(detail.checks)}
              />
              <Text
                accessibilityLabel={`Base branch ${detail.baseBranch}, head branch ${detail.headBranch}`}
                style={[styles.branches, { color: colors.text, backgroundColor: colors.card }]}
              >
                {detail.baseBranch} ← {detail.headBranch}
              </Text>
              {detail.body.trim() && (
                <Text selectable style={[styles.body, { color: colors.text }]}>
                  {detail.body}
                </Text>
              )}
              <View style={styles.actions}>
                {githubUrl && (
                  <ThreadActionButton
                    label="Open on GitHub"
                    role="link"
                    disabled={!session || openingLink}
                    onPress={() => {
                      if (!session || openingLink) return;
                      setOpeningLink(true);
                      setLinkError(false);
                      void Linking.openURL(githubUrl)
                        .catch(() => setLinkError(true))
                        .finally(() => setOpeningLink(false));
                    }}
                  />
                )}
                {linkError && (
                  <Text accessibilityRole="alert" style={{ color: colors.text }}>
                    Could not open GitHub.
                  </Text>
                )}
              </View>
              <PullRequestCheckout
                detail={detail}
                reference={reference}
                project={project}
                session={session}
                disabled={!!detailRead.error}
                threadExists={(id) =>
                  connection?.shell?.threads.some((thread) => thread.id === id) === true
                }
                onOpenThread={(threadId, isOnPullRequestHead) => {
                  router.navigate({
                    pathname: "/thread/[environmentId]/[threadId]",
                    params: { environmentId, threadId },
                  });
                  if (!isOnPullRequestHead) {
                    Alert.alert(
                      "Checkout differs from the pull request",
                      "The checkout could not be confirmed at the latest pull request commit. Local commits or edits can keep a checkout at an earlier commit.",
                    );
                  }
                }}
              />
              <Text accessibilityRole="header" style={[styles.heading, { color: colors.text }]}>
                Checks
              </Text>
              {checks.loading && !detail.checks.length && (
                <ActivityIndicator accessibilityLabel="Loading check runs" />
              )}
              {checks.error && (
                <Text accessibilityRole="alert" style={{ color: colors.text }}>
                  {checks.error}
                </Text>
              )}
              {!checks.loading && !checks.error && detail.checks.length === 0 && (
                <Text style={{ color: colors.muted }}>No check runs reported.</Text>
              )}
              {detail.checks.length > 0 && (
                <View style={[styles.checks, { backgroundColor: colors.card }]}>
                  {detail.checks.map((check, index) => {
                    const color =
                      check.status === "success"
                        ? colors.online
                        : check.status === "failure"
                          ? colors.danger
                          : check.status === "pending" || check.status === "action-required"
                            ? colors.action
                            : colors.muted;
                    return (
                      <View
                        key={`${check.name}:${index}`}
                        style={[
                          styles.check,
                          index > 0 && {
                            borderTopWidth: StyleSheet.hairlineWidth,
                            borderColor: colors.line,
                          },
                        ]}
                      >
                        <Text style={[styles.checkName, { color: colors.text }]}>{check.name}</Text>
                        <Text
                          style={[
                            styles.status,
                            { color, backgroundColor: withAlpha(color, 0.12) },
                          ]}
                        >
                          {CHECK_STATUS_LABELS[check.status]}
                        </Text>
                      </View>
                    );
                  })}
                </View>
              )}
              <View style={styles.actions}>
                <Text accessibilityRole="header" style={[styles.heading, { color: colors.text }]}>
                  Changed files · {detail.changedFiles}
                </Text>
                {diff.value && !diff.value.isTruncated && (
                  <DiffCounts additions={diff.value.additions} deletions={diff.value.deletions} />
                )}
              </View>
            </>
          )}
          {diff.loading && !diff.value && (
            <ActivityIndicator accessibilityLabel="Loading changed files" />
          )}
          {error && (
            <Text accessibilityRole="alert" style={{ color: colors.text }}>
              {error}
            </Text>
          )}
          {(error || checks.error) && (
            <ThreadActionButton
              label="Retry pull request"
              onPress={refresh}
              disabled={!session || refreshing}
            />
          )}
          {diff.value?.isTruncated && (
            <Text accessibilityRole="alert" style={{ color: colors.text }}>
              Some changes are missing from the returned patch.
            </Text>
          )}
          {diff.value?.files.length === 0 && (
            <Text style={{ color: colors.muted }}>
              {detail && detail.changedFiles > 0 ? "No patch text available." : "No changed files."}
            </Text>
          )}
        </View>
      }
    />
  );
}

const styles = StyleSheet.create({
  summary: { gap: spacing.md, paddingBottom: spacing.md },
  branches: {
    fontSize: 15,
    fontWeight: "500",
    padding: spacing.md,
    borderRadius: 12,
    overflow: "hidden",
  },
  body: { fontSize: 16, lineHeight: 23 },
  checks: { borderRadius: 18, borderCurve: "continuous", paddingHorizontal: spacing.lg },
  status: {
    fontSize: 13,
    fontWeight: "600",
    paddingHorizontal: spacing.sm,
    paddingVertical: spacing.xs,
    overflow: "hidden",
    borderRadius: 12,
    maxWidth: "48%",
  },
  title: { fontSize: 22, fontWeight: "700" },
  heading: { fontSize: 17, fontWeight: "600" },
  actions: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 8 },
  check: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingVertical: spacing.md,
  },
  checkName: { flex: 1, fontSize: 15 },
});
