// Browses the GitHub pull requests for one project on a paired machine.
import type { ProjectId, PullRequestListState } from "@t3tools/contracts";
import { useIsFocused, useLocalSearchParams } from "expo-router";
import { useMemo, useState } from "react";
import { ActivityIndicator, FlatList, Pressable, StyleSheet, Text, View } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  formatRelativeTime,
  spacing,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";
import { usePullRequestRead, usePullRequestRefreshes } from "../../../../src/pullRequestReads.ts";
import { PullRequestStatus, pullRequestDetailsHref } from "../../../../src/pullRequestRows.tsx";
import { ThreadActionButton } from "../../../../src/threadActionButton.tsx";
import type { ConnectionSnapshot } from "../../../../src/watchEnvironment.ts";

const PAGE_SIZE = 99;
const MAX_LIST_SIZE = 500;
const STATE_FILTERS = { open: "Open", closed: "Closed", merged: "Merged", all: "All" } as const;

export default function ProjectPullRequestsScreen() {
  const { environmentId, projectId } = useLocalSearchParams<{
    environmentId: string;
    projectId: string;
  }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  const [filter, setFilter] = useState<PullRequestListState>("open");
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = environment ? connections[environmentId] : undefined;
  const project = connection?.shell?.projects.find(({ id }) => id === projectId);

  return (
    <SafeAreaView
      edges={["bottom", "left", "right"]}
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
    >
      {isLoading ? (
        <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading projects" />
      ) : project ? (
        <ProjectPullRequests
          key={JSON.stringify([environmentId, project.id, filter])}
          environmentId={environmentId}
          projectId={project.id}
          title={project.title}
          connection={connection}
          filter={filter}
          onFilterChange={setFilter}
        />
      ) : (
        <View style={browserStyles.content}>
          {environment && !connection?.shell && <ConnectionIndicator status={connection?.status} />}
          <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
            {storageError ??
              (environment && !connection?.shell
                ? "Connect to this machine to load pull requests."
                : "Project not found.")}
          </Text>
        </View>
      )}
    </SafeAreaView>
  );
}

function ProjectPullRequests({
  environmentId,
  projectId,
  title,
  connection,
  filter,
  onFilterChange,
}: {
  readonly environmentId: string;
  readonly projectId: ProjectId;
  readonly title: string;
  readonly connection?: ConnectionSnapshot;
  readonly filter: PullRequestListState;
  readonly onFilterChange: (filter: PullRequestListState) => void;
}) {
  const colors = useBrowserColors();
  const focused = useIsFocused();
  const session = focused ? connection?.threadSession?.pullRequests : undefined;
  const [limit, setLimit] = useState(PAGE_SIZE);
  const [manualRevision, setManualRevision] = useState(0);
  const refreshRevision = usePullRequestRefreshes(session);
  // Mirrors PullRequestsPage.tsx's default involvement and first page size.
  const readList = useMemo(
    () =>
      session &&
      ((signal: AbortSignal) =>
        session.list({ projectId, state: filter, involvement: "all", limit }, signal)),
    [session, projectId, filter, limit],
  );
  const list = usePullRequestRead(
    readList,
    manualRevision + refreshRevision,
    "Could not load pull requests.",
  );
  const entries = list.value?.entries;
  const loadError =
    list.error ??
    (session && !list.loading && list.value?.errors.length
      ? "Could not load all pull requests for this project."
      : undefined);
  const refresh = () => {
    if (session && !list.loading) setManualRevision((revision) => revision + 1);
  };
  const now = Date.now();

  return (
    <FlatList
      style={browserStyles.screen}
      contentContainerStyle={browserStyles.content}
      data={entries}
      keyExtractor={(entry) => JSON.stringify([entry.host, entry.repository, entry.number])}
      refreshing={list.loading && entries !== undefined}
      onRefresh={session ? refresh : undefined}
      ListHeaderComponent={
        <View style={styles.header}>
          <Text
            accessibilityRole="header"
            style={{ color: colors.text, fontSize: 22, fontWeight: "700" }}
          >
            {title}
          </Text>
          {!connection?.threadSession && <ConnectionIndicator status={connection?.status} />}
          <View
            accessibilityRole="radiogroup"
            style={[styles.filters, { backgroundColor: colors.raised }]}
          >
            {Object.entries(STATE_FILTERS).map(([value, label]) => (
              <Pressable
                key={value}
                accessibilityRole="radio"
                accessibilityState={{
                  checked: value === filter,
                  disabled: !session || list.loading,
                }}
                disabled={!session || list.loading}
                onPress={() => onFilterChange(value as PullRequestListState)}
                style={({ pressed }) => [
                  styles.segment,
                  value === filter && { backgroundColor: colors.card },
                  pressed && { opacity: 0.6 },
                ]}
              >
                <Text style={[styles.label, { color: colors.text }]}>{label}</Text>
              </Pressable>
            ))}
          </View>
          {loadError && (
            <View style={styles.header}>
              <Text accessibilityRole="alert" style={{ color: colors.text }}>
                {loadError}
              </Text>
              <ThreadActionButton
                label="Retry pull requests"
                onPress={refresh}
                disabled={!session || list.loading}
              />
            </View>
          )}
        </View>
      }
      ListEmptyComponent={
        !connection?.threadSession ? (
          <Text style={[browserStyles.empty, { color: colors.muted }]}>
            Connect to this machine to load pull requests.
          </Text>
        ) : list.loading || (!list.value && !loadError) ? (
          <ActivityIndicator
            style={browserStyles.empty}
            accessibilityLabel="Loading pull requests"
          />
        ) : loadError ? undefined : (
          <Text style={[browserStyles.empty, { color: colors.muted }]}>
            No {filter === "all" ? "" : filter + " "}pull requests in this project.
          </Text>
        )
      }
      renderItem={({ item }) => (
        <BrowserRow
          href={pullRequestDetailsHref(environmentId, item)}
          title={`#${item.number} ${item.title}`}
          disabled={!session}
        >
          <Text style={{ color: colors.muted }}>
            {item.author?.login ?? "Unknown author"} · Updated{" "}
            {formatRelativeTime(Date.parse(item.updatedAt), now).toLowerCase()}
          </Text>
          <PullRequestStatus state={item.state} isDraft={item.isDraft} checks={item.checksState} />
        </BrowserRow>
      )}
      ListFooterComponent={
        list.value?.truncated ? (
          <View style={styles.header}>
            {limit < MAX_LIST_SIZE || list.loading ? (
              <ThreadActionButton
                label="Load more pull requests"
                disabled={!session || list.loading}
                onPress={() => setLimit((size) => Math.min(size + PAGE_SIZE, MAX_LIST_SIZE))}
              />
            ) : (
              <Text style={{ color: colors.muted }}>
                Showing up to {MAX_LIST_SIZE} pull requests.
              </Text>
            )}
          </View>
        ) : undefined
      }
    />
  );
}

const styles = StyleSheet.create({
  header: { gap: spacing.md, paddingBottom: spacing.md },
  filters: { flexDirection: "row", flexWrap: "wrap", borderRadius: 14, padding: 3 },
  segment: {
    flexGrow: 1,
    flexBasis: "auto",
    minHeight: 44,
    borderRadius: 11,
    justifyContent: "center",
    paddingHorizontal: spacing.sm,
  },
  label: { fontSize: 15, fontWeight: "600", textAlign: "center" },
});
