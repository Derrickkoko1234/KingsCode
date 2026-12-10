import { Link, useIsFocused } from "expo-router";
import { useEffect, useMemo, useState } from "react";
import { ActivityIndicator, SectionList, StyleSheet, Text, View } from "react-native";

import {
  browserStyles,
  ConnectionIndicator,
  ThreadRow,
  useBrowserColors,
} from "../../src/browserRows.tsx";
import { groupInboxThreads, listEnvironmentThreads } from "../../src/inbox.ts";
import { useMobileEnvironments } from "../../src/mobileEnvironments.tsx";

export default function InboxScreen() {
  const { environments, connections, isLoading, storageError, refresh } = useMobileEnvironments();
  const colors = useBrowserColors();
  const [isRefreshing, setIsRefreshing] = useState(false);
  const [nowMs, setNowMs] = useState(Date.now);
  const isFocused = useIsFocused();
  const sections = useMemo(
    () =>
      groupInboxThreads(
        environments.flatMap((environment) =>
          listEnvironmentThreads(environment, connections[environment.id]?.shell),
        ),
      ),
    [environments, connections],
  );
  const disconnected = environments.filter(({ id }) => connections[id]?.status !== "connected");
  const isSyncing = environments.some(
    ({ id }) => connections[id]?.status === "connecting" && !connections[id]?.shell,
  );

  useEffect(() => {
    if (!isFocused) return;
    setNowMs(Date.now());
    const timer = setInterval(() => setNowMs(Date.now()), 60_000);
    return () => clearInterval(timer);
  }, [isFocused]);

  async function refreshInbox() {
    setIsRefreshing(true);
    try {
      await refresh();
      setNowMs(Date.now());
    } finally {
      setIsRefreshing(false);
    }
  }

  return (
    <SectionList
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={browserStyles.content}
      alwaysBounceVertical
      sections={sections}
      extraData={nowMs}
      stickySectionHeadersEnabled={false}
      refreshing={isRefreshing}
      onRefresh={() => void refreshInbox()}
      keyExtractor={(thread) => JSON.stringify([thread.environmentId, thread.id])}
      renderItem={({ item }) => <ThreadRow thread={item} nowMs={nowMs} />}
      renderSectionHeader={({ section }) => (
        <Text
          accessibilityRole="header"
          style={[
            browserStyles.heading,
            { color: section.title === "Needs Action" ? colors.action : colors.text },
          ]}
        >
          {section.title}
        </Text>
      )}
      ListHeaderComponent={
        disconnected.length > 0 ? (
          <View style={[styles.connections, { borderColor: colors.line }]}>
            {disconnected.map(({ id, label }) => (
              <View key={id} style={styles.connection}>
                <Text style={[styles.machine, { color: colors.text }]}>{label}</Text>
                <ConnectionIndicator status={connections[id]?.status} />
              </View>
            ))}
          </View>
        ) : undefined
      }
      ListEmptyComponent={
        isLoading || isSyncing ? (
          <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading threads" />
        ) : (
          <View style={browserStyles.empty}>
            <Text
              accessibilityRole={storageError ? "alert" : undefined}
              style={{ color: colors.text }}
            >
              {storageError ??
                (environments.length === 0
                  ? "Pair a machine to see its threads."
                  : disconnected.length > 0
                    ? "Threads will appear as your machines connect."
                    : "No threads yet.")}
            </Text>
            {!storageError && environments.length === 0 && (
              <Link href="/settings" style={[styles.settings, { color: colors.accent }]}>
                Open Settings
              </Link>
            )}
          </View>
        )
      }
    />
  );
}

const styles = StyleSheet.create({
  connections: { gap: 8, paddingVertical: 12, borderBottomWidth: StyleSheet.hairlineWidth },
  connection: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", columnGap: 12 },
  machine: { fontWeight: "600" },
  settings: { marginTop: 12, paddingVertical: 8, fontWeight: "600" },
});
