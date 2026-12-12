import { Stack, useLocalSearchParams, useRouter } from "expo-router";
import { ActivityIndicator, ScrollView, StyleSheet, Text, View } from "react-native";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  OfflineCacheIndicator,
  spacing,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";

export default function ProjectsScreen() {
  const { environmentId } = useLocalSearchParams<{ environmentId: string }>();
  const { environments, connections, browserShells, isLoading, storageError } =
    useMobileEnvironments();
  const colors = useBrowserColors();
  const router = useRouter();
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = connections[environmentId];
  const snapshot = browserShells.get(environmentId);
  const projects = snapshot?.data?.projects;
  const cachedAtMs = snapshot?.cachedAtMs;

  return (
    <ScrollView
      contentInsetAdjustmentBehavior="automatic"
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={browserStyles.content}
    >
      <Stack.Screen options={{ title: environment?.label ?? "Projects" }} />
      {!!projects?.length && (
        <Stack.Toolbar placement="right">
          <Stack.Toolbar.Button
            icon="square.and.pencil"
            accessibilityLabel={`New thread on ${environment?.label ?? "this machine"}`}
            disabled={!connection?.threadSession}
            onPress={() => router.navigate({ pathname: "/new-thread", params: { environmentId } })}
          />
        </Stack.Toolbar>
      )}
      {environment && (
        <View style={styles.status}>
          {cachedAtMs === undefined ? (
            <ConnectionIndicator status={connection?.status} />
          ) : (
            <OfflineCacheIndicator updatedAtMs={cachedAtMs} />
          )}
        </View>
      )}
      {environment && (
        <BrowserRow
          icon="cpu"
          title="Bots"
          href={{ pathname: "/workspaces/[environmentId]/bots", params: { environmentId } }}
        />
      )}
      {environment && !!projects?.length && (
        <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
          Projects
        </Text>
      )}
      {isLoading || (!projects && connection?.status === "connecting") ? (
        <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading projects" />
      ) : (
        !projects?.length && (
          <Text
            accessibilityRole={storageError ? "alert" : undefined}
            style={[browserStyles.empty, { color: colors.text }]}
          >
            {storageError ??
              (!environment
                ? "Machine not found."
                : projects
                  ? "No projects on this machine."
                  : "Projects will appear when this machine connects.")}
          </Text>
        )
      )}
      {projects?.map((project) => (
        <BrowserRow
          key={project.id}
          icon="folder.fill"
          title={project.title}
          href={{
            pathname: "/workspaces/[environmentId]/[projectId]",
            params: { environmentId, projectId: project.id },
          }}
        />
      ))}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  status: { paddingHorizontal: spacing.xs, paddingTop: spacing.sm },
});
