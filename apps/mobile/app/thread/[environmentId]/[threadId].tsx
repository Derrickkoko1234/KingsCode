import { useLocalSearchParams } from "expo-router";
import { ActivityIndicator, ScrollView, StyleSheet, Text } from "react-native";

import { browserStyles, ThreadStatusPill, useBrowserColors } from "../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";

export default function ThreadScreen() {
  const { environmentId, threadId } = useLocalSearchParams<{
    environmentId: string;
    threadId: string;
  }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = connections[environmentId];
  const shell = environment && connection?.shell;
  const thread = shell?.threads.find(({ id }) => id === threadId);
  const project = shell?.projects.find(({ id }) => id === thread?.projectId);

  return (
    <ScrollView
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={[browserStyles.content, styles.content]}
    >
      {thread ? (
        <>
          <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
            {thread.title}
          </Text>
          <Text style={{ color: colors.muted }}>{project?.title ?? "Unknown project"}</Text>
          <ThreadStatusPill activity={thread} />
        </>
      ) : isLoading || (!shell && connection?.status === "connecting") ? (
        <ActivityIndicator accessibilityLabel="Loading thread" />
      ) : (
        <Text accessibilityRole={storageError ? "alert" : undefined} style={{ color: colors.text }}>
          {storageError ??
            (!environment || shell
              ? "Thread not found."
              : "This thread will appear when its machine connects.")}
        </Text>
      )}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  content: { paddingVertical: 20, gap: 10 },
  title: { fontSize: 24, fontWeight: "700" },
});
