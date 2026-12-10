import { Stack, useLocalSearchParams, useRouter } from "expo-router";
import { ActivityIndicator, FlatList, StyleSheet, Text, View } from "react-native";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  spacing,
  ThreadRow,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { collectLiveThreadKeys, listEnvironmentThreads } from "../../../../src/inbox.ts";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";

export default function ProjectThreadsScreen() {
  const { environmentId, projectId } = useLocalSearchParams<{
    environmentId: string;
    projectId: string;
  }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  const router = useRouter();
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = connections[environmentId];
  const shell = connection?.shell;
  const project = shell?.projects.find(({ id }) => id === projectId);
  const liveThreadKeys = collectLiveThreadKeys(
    environments.map(({ id }) => ({ id, shell: connections[id]?.shell })),
  );
  const threads =
    environment && project
      ? listEnvironmentThreads(environment, shell, projectId, liveThreadKeys)
      : [];
  const nowMs = Date.now();

  return (
    <>
      <Stack.Screen options={{ title: project?.title ?? "Threads" }} />
      {project && (
        <Stack.Toolbar placement="right">
          <Stack.Toolbar.Button
            icon="square.and.pencil"
            accessibilityLabel={`New thread in ${project.title}`}
            onPress={() =>
              router.navigate({ pathname: "/new-thread", params: { environmentId, projectId } })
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
        renderItem={({ item }) => <ThreadRow thread={item} nowMs={nowMs} />}
        ListHeaderComponent={
          <>
            {environment && connection?.status !== "connected" && (
              <View style={styles.status}>
                <ConnectionIndicator status={connection?.status} />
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
    </>
  );
}

const styles = StyleSheet.create({
  status: { paddingHorizontal: spacing.xs, paddingTop: spacing.sm },
});
