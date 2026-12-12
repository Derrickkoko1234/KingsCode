// Presents the same PR state and check labels on the list and the Changes screen.
import type { PullRequestChecksState, PullRequestRef, PullRequestState } from "@t3tools/contracts";
import type { Href } from "expo-router";
import { StyleSheet, Text, View } from "react-native";

import { useBrowserColors, withAlpha } from "./browserRows.tsx";
import { pullRequestStateLabel } from "./pullRequests.ts";

const CHECK_LABELS: Record<PullRequestChecksState, string> = {
  passing: "Checks passing",
  failing: "Checks failing",
  pending: "Checks pending",
};

/** Builds the same detail route for a list row and a linked PR. */
export function pullRequestDetailsHref(environmentId: string, reference: PullRequestRef): Href {
  return {
    pathname: "/pull-requests/[environmentId]/[projectId]/[number]",
    params: {
      environmentId,
      projectId: reference.projectId,
      number: String(reference.number),
      repository: reference.repository,
      host: reference.host ?? "github.com",
    },
  };
}

/** Shows the PR state and the reported check rollup with readable text labels. */
export function PullRequestStatus({
  state,
  isDraft,
  checks,
}: {
  readonly state?: PullRequestState;
  readonly isDraft?: boolean;
  readonly checks?: PullRequestChecksState | null;
}) {
  const colors = useBrowserColors();
  const stateColor =
    state === "merged"
      ? colors.accent
      : state === "open" && !isDraft
        ? colors.online
        : colors.muted;
  const checkColor =
    checks === "passing"
      ? colors.online
      : checks === "failing"
        ? colors.danger
        : checks
          ? colors.action
          : colors.muted;
  return (
    <View style={styles.metadata}>
      <Text
        style={[styles.state, { color: stateColor, backgroundColor: withAlpha(stateColor, 0.13) }]}
      >
        {state ? pullRequestStateLabel(state, isDraft) : "State unavailable"}
      </Text>
      <Text style={{ color: checkColor }}>
        {checks ? CHECK_LABELS[checks] : "No checks reported"}
      </Text>
    </View>
  );
}

const styles = StyleSheet.create({
  metadata: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 8 },
  state: {
    overflow: "hidden",
    fontSize: 13,
    fontWeight: "600",
    borderRadius: 10,
    paddingHorizontal: 7,
    paddingVertical: 2,
  },
});
