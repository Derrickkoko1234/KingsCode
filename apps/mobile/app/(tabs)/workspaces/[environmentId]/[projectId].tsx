import { Stack, useLocalSearchParams } from "expo-router";
import { ActivityIndicator, FlatList, Text } from "react-native";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  ThreadRow,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { listEnvironmentThreads } from "../../../../src/inbox.ts";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";

export default function ProjectThreadsScreen() {
  const { environmentId, projectId } = useLocalSearchParams<{
    environmentId: string;
    projectId: string;
  }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = connections[environmentId];
  const shell = connection?.shell;
  const project = shell?.projects.find(({ id }) => id === projectId);
  const threads =
    environment && project ? listEnvironmentThreads(environment, shell, projectId) : [];
  const nowMs = Date.now();

  return (
    <>
      <Stack.Screen options={{ title: project?.title ?? "Threads" }} />
      <FlatList
        style={[browserStyles.screen, { backgroundColor: colors.background }]}
        contentContainerStyle={browserStyles.content}
        data={threads}
        keyExtractor={(thread) => thread.id}
        renderItem={({ item }) => <ThreadRow thread={item} nowMs={nowMs} />}
        ListHeaderComponent={
          <>
            {environment && connection?.status !== "connected" && (
              <ConnectionIndicator status={connection?.status} />
            )}
            {project && environment && (
              <BrowserRow
                href={{
                  pathname: "/files/[environmentId]",
                  params: { environmentId: environment.id, projectId: project.id },
                }}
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
                title="Pull requests"
                disabled={!connection?.threadSession}
              />
            )}
            {environment && (project || !shell) && (
              <BrowserRow
                href={{ pathname: "/preview/[environmentId]", params: { environmentId } }}
                title="Dev servers"
              />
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
