import { Stack, useLocalSearchParams, useRouter } from "expo-router";
import { ActivityIndicator, FlatList, StyleSheet, Text, View } from "react-native";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  OfflineCacheIndicator,
  spacing,
  ThreadRow,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { collectLiveThreadKeys, listEnvironmentThreads } from "../../../../src/inbox.ts";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";
import { isSelectedThread } from "../../../../src/threadSplit.ts";
import { ThreadSplitView, useThreadSplitSelection } from "../../../../src/ThreadSplitView.tsx";

/** Shows project tools and threads alongside the selected conversation on wide windows. */
export default function ProjectThreadsScreen() {
  const { environmentId, projectId } = useLocalSearchParams<{
    environmentId: string;
    projectId: string;
  }>();
  const { wide, selected, select } = useThreadSplitSelection(projectId);
  const { environments, connections, browserShells, isLoading, storageError } =
    useMobileEnvironments();
  const colors = useBrowserColors();
  const router = useRouter();
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = connections[environmentId];
  const snapshot = browserShells.get(environmentId);
  const shell = snapshot?.data;
  const cachedAtMs = snapshot?.cachedAtMs;
  const project = shell?.projects.find(({ id }) => id === projectId);
  const liveThreadKeys = collectLiveThreadKeys(
    environments.map(({ id }) => {
      const machine = browserShells.get(id);
      return {
        id,
        shell:
          cachedAtMs !== undefined || machine?.cachedAtMs === undefined ? machine?.data : undefined,
      };
    }),
  );
  const threads =
    environment && project
      ? listEnvironmentThreads(environment, shell, projectId, liveThreadKeys)
      : [];
  const nowMs = Date.now();

  return (
    <ThreadSplitView wide={wide} selected={selected}>
      <Stack.Screen options={{ title: project?.title ?? "Threads" }} />
      {project && (
        <Stack.Toolbar placement="right">
          <Stack.Toolbar.Button
            icon="square.and.pencil"
            accessibilityLabel={`New thread in ${project.title}`}
            disabled={!connection?.threadSession}
            onPress={() =>
              router.navigate({
                pathname: "/new-thread",
                params: { environmentId, projectId, sourceProjectId: projectId },
              })
            }
          />
        </Stack.Toolbar>
      )}
      <FlatList
        contentInsetAdjustmentBehavior="automatic"
        style={[browserStyles.screen, { backgroundColor: colors.background }]}
        contentContainerStyle={browserStyles.content}
        data={threads}
        keyExtractor={(thread) => thread.id}
        extraData={selected}
        keyboardShouldPersistTaps={wide ? "handled" : undefined}
        renderItem={({ item }) => (
          <ThreadRow
            thread={item}
            nowMs={nowMs}
            selected={wide ? isSelectedThread(selected, item) : undefined}
            onPress={wide ? () => select(item) : undefined}
            sourceProjectId={projectId}
          />
        )}
        ListHeaderComponent={
          <>
            {environment && connection?.status !== "connected" && (
              <View style={styles.status}>
                {cachedAtMs === undefined ? (
                  <ConnectionIndicator status={connection?.status} />
                ) : (
                  <OfflineCacheIndicator updatedAtMs={cachedAtMs} />
                )}
              </View>
            )}
            {(project || (environment && !shell)) && (
              <Text
                accessibilityRole="header"
                style={[browserStyles.heading, { color: colors.muted }]}
              >
                Tools
              </Text>
            )}
            {project && environment && (
              <BrowserRow
                href={{
                  pathname: "/files/[environmentId]",
                  params: { environmentId: environment.id, projectId: project.id },
                }}
                icon="doc.text.magnifyingglass"
                title="Files"
                disabled={!connection?.threadSession}
              />
            )}
            {project && (
              <BrowserRow
                href={{
                  pathname: "/pull-requests/[environmentId]/[projectId]",
                  params: { environmentId, projectId },
                }}
                icon="arrow.triangle.pull"
                iconColor={colors.online}
                title="Pull requests"
                disabled={!connection?.threadSession}
              />
            )}
            {environment && (project || !shell) && (
              <BrowserRow
                href={{ pathname: "/preview/[environmentId]", params: { environmentId } }}
                icon="globe"
                iconColor={colors.action}
                title="Dev servers"
                disabled={!connection?.threadSession}
              />
            )}
            {threads.length > 0 && (
              <Text
                accessibilityRole="header"
                style={[browserStyles.heading, { color: colors.muted }]}
              >
                Threads
              </Text>
            )}
          </>
        }
        ListEmptyComponent={
          isLoading || (!shell && connection?.status === "connecting") ? (
            <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading threads" />
          ) : (
            <Text
              accessibilityRole={storageError ? "alert" : undefined}
              style={[browserStyles.empty, { color: colors.text }]}
            >
              {storageError ??
                (project
                  ? "No threads in this project."
                  : !environment || shell
                    ? "Project not found."
                    : "Threads will appear when this machine connects.")}
            </Text>
          )
        }
      />
    </ThreadSplitView>
  );
}

const styles = StyleSheet.create({
  status: { paddingHorizontal: spacing.xs, paddingTop: spacing.sm },
});
