import { Stack, useLocalSearchParams } from "expo-router";
import { ActivityIndicator, ScrollView, Text } from "react-native";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";

export default function ProjectsScreen() {
  const { environmentId } = useLocalSearchParams<{ environmentId: string }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = connections[environmentId];
  const projects = connection?.shell?.projects;

  return (
    <ScrollView
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={browserStyles.content}
    >
      <Stack.Screen options={{ title: environment?.label ?? "Projects" }} />
      {environment && (
        <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.text }]}>
          Projects
        </Text>
      )}
      {environment && <ConnectionIndicator status={connection?.status} />}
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
