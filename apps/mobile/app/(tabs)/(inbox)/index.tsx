import AsyncStorage from "@react-native-async-storage/async-storage";
import { SymbolView } from "expo-symbols";
import { Stack, useIsFocused, useRouter } from "expo-router";
import { useEffect, useMemo, useState } from "react";
import {
  ActivityIndicator,
  Pressable,
  ScrollView,
  SectionList,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";

import {
  withAlpha,
  browserStyles,
  ConnectionIndicator,
  OfflineCacheIndicator,
  spacing,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { InboxBots } from "../../../src/InboxBots.tsx";
import { InboxThreadRow } from "../../../src/InboxThreadRow.tsx";
import { ConnectComputerCard } from "../../../src/ConnectComputerCard.tsx";
import {
  collectLiveThreadKeys,
  groupInboxThreads,
  listEnvironmentThreads,
} from "../../../src/inbox.ts";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";
import { isSelectedThread } from "../../../src/threadSplit.ts";
import { ThreadSplitView, useThreadSplitSelection } from "../../../src/ThreadSplitView.tsx";

const groupingKey = "kingscode.inbox.byProject";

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
  const [query, setQuery] = useState("");
  const [byProject, setByProject] = useState<boolean>();
  const [collapsed, setCollapsed] = useState(() => new Set(["settled", "snoozed"]));
  useEffect(() => {
    void AsyncStorage.getItem(groupingKey).then(
      (value) => setByProject((current) => current ?? value === "true"),
      () => {},
    );
  }, []);
  function toggleGrouping() {
    const next = !byProject;
    setByProject(next);
    void AsyncStorage.setItem(groupingKey, String(next)).catch(() => {});
  }
  const threads = useMemo(() => {
    const machines = environments.map(({ id }) => ({ id, shell: browserShells.get(id)?.data }));
    const visibleThreadKeys = collectLiveThreadKeys(machines);
    // A parent in a cached shell must not hide a delegated thread with live activity.
    const liveThreadKeys = collectLiveThreadKeys(
      machines.filter(({ id }) => browserShells.get(id)?.cachedAtMs === undefined),
    );
    return environments.flatMap((environment) =>
      listEnvironmentThreads(
        environment,
        browserShells.get(environment.id)?.data,
        undefined,
        browserShells.get(environment.id)?.cachedAtMs === undefined
          ? liveThreadKeys
          : visibleThreadKeys,
      ),
    );
  }, [environments, browserShells]);
  const sections = useMemo(
    () =>
      groupInboxThreads(threads, { query, byProject, nowMs }).map((group) => {
        const hidden = !query.trim() && collapsed.has(group.key);
        return { ...group, count: group.data.length, hidden, data: hidden ? [] : group.data };
      }),
    [threads, query, byProject, nowMs, collapsed],
  );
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
        keyboardShouldPersistTaps="handled"
        keyboardDismissMode="on-drag"
        stickySectionHeadersEnabled={false}
        refreshing={isRefreshing}
        onRefresh={hasMachines ? () => void refreshInbox() : undefined}
        keyExtractor={(thread) => JSON.stringify([thread.environmentId, thread.id])}
        renderItem={({ item, index, section }) => (
          <InboxThreadRow
            first={index === 0}
            last={index === section.data.length - 1}
            thread={item}
            nowMs={nowMs}
            cachedAtMs={browserShells.get(item.environmentId)?.cachedAtMs}
            selected={wide ? isSelectedThread(selected, item) : undefined}
            onPress={wide ? () => select(item) : undefined}
          />
        )}
        renderSectionHeader={({ section }) => (
          <Pressable
            style={styles.section}
            accessibilityRole={query.trim() ? "header" : "button"}
            accessibilityState={{ expanded: !section.hidden }}
            disabled={!!query.trim()}
            onPress={() =>
              setCollapsed((previous) => {
                const next = new Set(previous);
                if (next.has(section.key)) next.delete(section.key);
                else next.add(section.key);
                return next;
              })
            }
          >
            {section.tone === "project" && (
              <SymbolView
                name={{ ios: "folder.fill", android: "folder" }}
                size={16}
                tintColor={colors.accent}
              />
            )}
            <Text numberOfLines={1} style={[styles.heading, { color: colors.text }]}>
              {section.title}
            </Text>
            <Text style={[styles.count, { color: colors.muted, backgroundColor: colors.raised }]}>
              {section.count}
            </Text>
            {!query.trim() && (
              <SymbolView
                name={
                  section.hidden
                    ? { ios: "chevron.right", android: "chevron_right" }
                    : { ios: "chevron.down", android: "expand_more" }
                }
                size={12}
                weight="semibold"
                tintColor={colors.muted}
              />
            )}
          </Pressable>
        )}
        ListHeaderComponent={
          hasMachines ? (
            <View>
              <View style={styles.tools}>
                <ScrollView
                  style={{ flex: 1 }}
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
                        <Text
                          numberOfLines={1}
                          style={[styles.machineName, { color: colors.text }]}
                        >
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
                <Pressable
                  accessibilityRole="link"
                  accessibilityLabel={`Notifications, ${unread} unread`}
                  onPress={() => router.push("/(tabs)/(inbox)/notifications")}
                  style={({ pressed }) => [
                    styles.control,
                    { backgroundColor: pressed ? colors.raised : colors.card },
                  ]}
                >
                  <SymbolView
                    name={{
                      ios: unread ? "bell.badge.fill" : "bell",
                      android: unread ? "notifications_active" : "notifications_none",
                    }}
                    size={18}
                    tintColor={unread ? colors.accent : colors.text}
                  />
                  {unread > 0 && (
                    <Text style={[styles.badge, { color: colors.accent }]}>
                      {unread > 99 ? "99+" : unread}
                    </Text>
                  )}
                </Pressable>
                <Pressable
                  accessibilityRole="togglebutton"
                  accessibilityLabel="Group by project"
                  accessibilityState={{ checked: !!byProject }}
                  onPress={toggleGrouping}
                  style={({ pressed }) => [
                    styles.control,
                    {
                      backgroundColor: pressed
                        ? colors.raised
                        : byProject
                          ? withAlpha(colors.accent, 0.14)
                          : colors.card,
                    },
                  ]}
                >
                  <SymbolView
                    name={{
                      ios: byProject ? "folder.fill" : "list.bullet",
                      android: byProject ? "folder" : "format_list_bulleted",
                    }}
                    size={18}
                    tintColor={byProject ? colors.accent : colors.text}
                  />
                </Pressable>
              </View>
              <View style={[styles.search, { backgroundColor: colors.card }]}>
                <SymbolView
                  name={{ ios: "magnifyingglass", android: "search" }}
                  size={17}
                  tintColor={colors.muted}
                />
                <TextInput
                  value={query}
                  onChangeText={setQuery}
                  placeholder="Search threads"
                  accessibilityLabel="Search threads, projects and machines"
                  placeholderTextColor={colors.muted}
                  autoCapitalize="none"
                  autoCorrect={false}
                  returnKeyType="search"
                  style={[styles.input, { color: colors.text }]}
                />
                {!!query && (
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel="Clear search"
                    onPress={() => setQuery("")}
                    hitSlop={8}
                  >
                    <SymbolView
                      name={{ ios: "xmark.circle.fill", android: "cancel" }}
                      size={19}
                      tintColor={colors.muted}
                    />
                  </Pressable>
                )}
              </View>
              <InboxBots nowMs={nowMs} />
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
          ) : query.trim() ? (
            <Text style={[browserStyles.empty, { color: colors.muted }]}>No matching threads</Text>
          ) : !hasMachines ? (
            <ConnectComputerCard />
          ) : (
            <View style={styles.empty}>
              <Text style={[styles.emptyTitle, { color: colors.text }]}>
                {hasShell ? "No threads yet" : "Waiting for your machines"}
              </Text>
              <Text style={[styles.emptyBody, { color: colors.muted }]}>
                {hasLiveMachine
                  ? "Use the compose button to start a thread."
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
  tools: { flexDirection: "row", alignItems: "center", gap: spacing.sm, marginBottom: spacing.md },
  control: {
    minWidth: 44,
    minHeight: 44,
    paddingHorizontal: 10,
    gap: 4,
    alignItems: "center",
    justifyContent: "center",
    borderRadius: 16,
    flexDirection: "row",
  },
  badge: { fontSize: 13, fontWeight: "700" },
  machines: { gap: spacing.sm, flexGrow: 1 },
  machine: {
    flexGrow: 1,
    flexShrink: 1,
    maxWidth: 290,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    minHeight: 44,
    gap: spacing.sm,
    borderRadius: 16,
    paddingHorizontal: spacing.md,
  },
  machineName: { flexShrink: 1, fontSize: 14, fontWeight: "600" },
  search: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    paddingHorizontal: 14,
    borderRadius: 16,
    borderCurve: "continuous",
  },
  input: { flex: 1, minHeight: 44, fontSize: 16 },
  section: {
    flexDirection: "row",
    gap: spacing.sm,
    alignItems: "center",
    minHeight: 48,
    paddingHorizontal: 4,
    paddingTop: spacing.sm,
  },
  heading: { fontSize: 18, fontWeight: "700", letterSpacing: -0.45, flexShrink: 1 },
  count: {
    fontVariant: ["tabular-nums"],
    fontWeight: "600",
    fontSize: 12,
    paddingHorizontal: 7,
    paddingVertical: 2,
    borderRadius: 9,
    overflow: "hidden",
  },
  empty: { alignItems: "center", gap: spacing.sm, paddingTop: spacing.xxl * 2 },
  emptyTitle: { fontSize: 20, fontWeight: "700" },
  emptyBody: { fontSize: 15, lineHeight: 21, textAlign: "center", maxWidth: 300 },
});
