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
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  OfflineCacheIndicator,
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
import { isSelectedThread } from "../../../src/threadSplit.ts";
import { ThreadSplitView, useThreadSplitSelection } from "../../../src/ThreadSplitView.tsx";

/** Shows the unified triage list and the selected conversation when the window can fit both. */
export default function InboxScreen() {
  const router = useRouter();
  const { environments, connections, browserShells, isLoading, storageError, refresh } =
    useMobileEnvironments();
  const colors = useBrowserColors();
  const [isRefreshing, setIsRefreshing] = useState(false);
  const [nowMs, setNowMs] = useState(Date.now);
  const isFocused = useIsFocused();
  const { wide, selected, select } = useThreadSplitSelection();
  const sections = useMemo(() => {
    const machines = environments.map(({ id }) => ({ id, shell: browserShells.get(id)?.data }));
    const visibleThreadKeys = collectLiveThreadKeys(machines);
    // A parent in a cached shell must not hide a delegated thread with live activity.
    const liveThreadKeys = collectLiveThreadKeys(
      machines.filter(({ id }) => browserShells.get(id)?.cachedAtMs === undefined),
    );
    return groupInboxThreads(
      environments.flatMap((environment) =>
        listEnvironmentThreads(
          environment,
          browserShells.get(environment.id)?.data,
          undefined,
          browserShells.get(environment.id)?.cachedAtMs === undefined
            ? liveThreadKeys
            : visibleThreadKeys,
        ),
      ),
    );
  }, [environments, browserShells]);
  const hasLiveMachine = environments.some(
    ({ id }) => connections[id]?.threadSession !== undefined,
  );
  const hasShell = environments.some(({ id }) => browserShells.get(id)?.data !== undefined);
  const isSyncing = environments.some(
    ({ id }) => connections[id]?.status === "connecting" && !browserShells.get(id)?.data,
  );
  const hasMachines = environments.length > 0;
  const unread = environments.reduce(
    (total, { id }) => total + (connections[id]?.notifications?.unread ?? 0),
    0,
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
    <ThreadSplitView wide={wide} selected={selected}>
      {hasMachines && (
        <Stack.Toolbar placement="right">
          <Stack.Toolbar.Button
            icon="square.and.pencil"
            accessibilityLabel="New thread"
            disabled={!hasLiveMachine}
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
        extraData={{ nowMs, selected }}
        keyboardShouldPersistTaps={wide ? "handled" : undefined}
        stickySectionHeadersEnabled={false}
        refreshing={isRefreshing}
        onRefresh={hasMachines ? () => void refreshInbox() : undefined}
        keyExtractor={(thread) => JSON.stringify([thread.environmentId, thread.id])}
        renderItem={({ item }) => (
          <ThreadRow
            thread={item}
            nowMs={nowMs}
            cachedAtMs={browserShells.get(item.environmentId)?.cachedAtMs}
            selected={wide ? isSelectedThread(selected, item) : undefined}
            onPress={wide ? () => select(item) : undefined}
          />
        )}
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
                {environments.map(({ id, label }) => {
                  const cachedAtMs = browserShells.get(id)?.cachedAtMs;
                  return (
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
                      {cachedAtMs === undefined ? (
                        <ConnectionIndicator status={connections[id]?.status} />
                      ) : (
                        <OfflineCacheIndicator updatedAtMs={cachedAtMs} nowMs={nowMs} />
                      )}
                    </Pressable>
                  );
                })}
              </ScrollView>
              <View style={styles.notifications}>
                <BrowserRow
                  icon="bell.fill"
                  title="Notifications"
                  href="/(tabs)/(inbox)/notifications"
                >
                  {unread > 0 && (
                    <Text style={{ color: colors.accent, fontSize: 13 }}>{unread} unread</Text>
                  )}
                </BrowserRow>
              </View>
            </View>
          ) : undefined
        }
        ListEmptyComponent={
          isLoading || (!hasShell && isSyncing) ? (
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
                {hasShell ? "No threads yet" : "Waiting for your machines"}
              </Text>
              <Text style={[styles.emptyBody, { color: colors.muted }]}>
                {hasLiveMachine
                  ? "Start a thread in KingsCode on your computer and follow it here."
                  : "Threads will update as your machines come online."}
              </Text>
            </View>
          )
        }
      />
    </ThreadSplitView>
  );
}

const styles = StyleSheet.create({
  summary: { gap: spacing.sm, marginHorizontal: -spacing.lg },
  notifications: { marginHorizontal: spacing.lg, marginTop: spacing.sm },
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
  empty: { alignItems: "center", gap: spacing.sm, paddingTop: spacing.xxl * 2 },
  emptyTitle: { fontSize: 20, fontWeight: "700" },
  emptyBody: { fontSize: 15, lineHeight: 21, textAlign: "center", maxWidth: 300 },
});
