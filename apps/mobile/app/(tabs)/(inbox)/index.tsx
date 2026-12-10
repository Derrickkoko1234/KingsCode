import { Stack, useIsFocused, useRouter } from "expo-router";
import { useEffect, useMemo, useState } from "react";
import {
  ActivityIndicator,
  Pressable,
  ScrollView,
  SectionList,
  StyleSheet,
  Text,
  View,
} from "react-native";

import {
  browserStyles,
  ConnectionIndicator,
  spacing,
  ThreadRow,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { ConnectComputerCard } from "../../../src/ConnectComputerCard.tsx";
import {
  collectLiveThreadKeys,
  groupInboxThreads,
  listEnvironmentThreads,
} from "../../../src/inbox.ts";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";

export default function InboxScreen() {
  const router = useRouter();
  const { environments, connections, isLoading, storageError, refresh } = useMobileEnvironments();
  const colors = useBrowserColors();
  const [isRefreshing, setIsRefreshing] = useState(false);
  const [nowMs, setNowMs] = useState(Date.now);
  const isFocused = useIsFocused();
  const sections = useMemo(() => {
    const liveThreadKeys = collectLiveThreadKeys(
      environments.map(({ id }) => ({ id, shell: connections[id]?.shell })),
    );
    return groupInboxThreads(
      environments.flatMap((environment) =>
        listEnvironmentThreads(
          environment,
          connections[environment.id]?.shell,
          undefined,
          liveThreadKeys,
        ),
      ),
    );
  }, [environments, connections]);
  const disconnectedCount = environments.filter(
    ({ id }) => connections[id]?.status !== "connected",
  ).length;
  const isSyncing = environments.some(
    ({ id }) => connections[id]?.status === "connecting" && !connections[id]?.shell,
  );
  const hasMachines = environments.length > 0;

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
    <>
      {hasMachines && (
        <Stack.Toolbar placement="right">
          <Stack.Toolbar.Button
            icon="square.and.pencil"
            accessibilityLabel="New thread"
            onPress={() => router.navigate("/new-thread")}
          />
        </Stack.Toolbar>
      )}
      <SectionList
        contentInsetAdjustmentBehavior="automatic"
        style={[browserStyles.screen, { backgroundColor: colors.background }]}
        contentContainerStyle={browserStyles.content}
        alwaysBounceVertical
        sections={sections}
        extraData={nowMs}
        stickySectionHeadersEnabled={false}
        refreshing={isRefreshing}
        onRefresh={hasMachines ? () => void refreshInbox() : undefined}
        keyExtractor={(thread) => JSON.stringify([thread.environmentId, thread.id])}
        renderItem={({ item }) => <ThreadRow thread={item} nowMs={nowMs} />}
        renderSectionHeader={({ section }) => (
          <Text
            accessibilityRole="header"
            style={[
              browserStyles.heading,
              {
                color:
                  section.tone === "action"
                    ? colors.action
                    : section.tone === "active"
                      ? colors.accent
                      : colors.muted,
              },
            ]}
          >
            {section.title}
          </Text>
        )}
        ListHeaderComponent={
          hasMachines ? (
            <View style={styles.summary}>
              <ScrollView
                horizontal
                showsHorizontalScrollIndicator={false}
                contentContainerStyle={styles.machines}
              >
                {environments.map(({ id, label }) => (
                  <Pressable
                    key={id}
                    accessibilityRole="link"
                    onPress={() =>
                      router.push({
                        pathname: "/workspaces/[environmentId]",
                        params: { environmentId: id },
                      })
                    }
                    style={({ pressed }) => [
                      styles.machine,
                      { backgroundColor: pressed ? colors.raised : colors.card },
                    ]}
                  >
                    <Text numberOfLines={1} style={[styles.machineName, { color: colors.text }]}>
                      {label}
                    </Text>
                    <ConnectionIndicator status={connections[id]?.status} />
                  </Pressable>
                ))}
              </ScrollView>
              {disconnectedCount > 0 && sections.length > 0 && (
                <Text style={[styles.hint, { color: colors.muted }]}>
                  Threads from offline machines appear when they reconnect.
                </Text>
              )}
            </View>
          ) : undefined
        }
        ListEmptyComponent={
          isLoading || isSyncing ? (
            <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading threads" />
          ) : storageError ? (
            <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
              {storageError}
            </Text>
          ) : !hasMachines ? (
            <ConnectComputerCard />
          ) : (
            <View style={styles.empty}>
              <Text style={[styles.emptyTitle, { color: colors.text }]}>
                {disconnectedCount > 0 ? "Waiting for your machines" : "No threads yet"}
              </Text>
              <Text style={[styles.emptyBody, { color: colors.muted }]}>
                {disconnectedCount > 0
                  ? "Threads will appear as your machines come online."
                  : "Start a thread in KingsCode on your computer and follow it here."}
              </Text>
            </View>
          )
        }
      />
    </>
  );
}

const styles = StyleSheet.create({
  summary: { gap: spacing.sm, marginHorizontal: -spacing.lg },
  machines: { gap: spacing.sm, paddingHorizontal: spacing.lg, paddingVertical: spacing.xs },
  machine: {
    minWidth: 150,
    maxWidth: 220,
    gap: 6,
    borderRadius: 18,
    borderCurve: "continuous",
    paddingHorizontal: spacing.lg,
    paddingVertical: spacing.md,
  },
  machineName: { fontSize: 16, fontWeight: "600" },
  hint: { fontSize: 13, paddingHorizontal: spacing.lg + spacing.xs },
  empty: { alignItems: "center", gap: spacing.sm, paddingTop: spacing.xxl * 2 },
  emptyTitle: { fontSize: 20, fontWeight: "700" },
  emptyBody: { fontSize: 15, lineHeight: 21, textAlign: "center", maxWidth: 300 },
});
