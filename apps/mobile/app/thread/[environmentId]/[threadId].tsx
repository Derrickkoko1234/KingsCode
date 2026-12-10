import { ThreadId } from "@t3tools/contracts";
import { useLocalSearchParams } from "expo-router";
import { useEffect, useRef, useState } from "react";
import { ActivityIndicator, Pressable, StyleSheet, Text, View } from "react-native";

import {
  browserStyles,
  ConnectionIndicator,
  ThreadStatusPill,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";
import { ThreadTimeline } from "../../../src/threadTimelineView.tsx";
import type { ConnectionSnapshot } from "../../../src/watchEnvironment.ts";
import { initialThreadView, watchThread } from "../../../src/watchThread.ts";

export default function ThreadScreen() {
  const { environmentId, threadId } = useLocalSearchParams<{
    environmentId: string;
    threadId: string;
  }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  const environment = environments.find(({ id }) => id === environmentId);
  const screenStyle = [browserStyles.screen, { backgroundColor: colors.background }];

  if (!environment || typeof threadId !== "string" || !threadId || threadId !== threadId.trim()) {
    return (
      <View style={[screenStyle, browserStyles.content]}>
        {isLoading ? (
          <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading thread" />
        ) : (
          <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
            {storageError ?? "Thread not found."}
          </Text>
        )}
      </View>
    );
  }

  return (
    <ThreadDetail
      key={JSON.stringify([environmentId, threadId])}
      threadId={ThreadId.make(threadId)}
      connection={connections[environmentId]}
    />
  );
}

function ThreadDetail({
  threadId,
  connection,
}: {
  readonly threadId: ThreadId;
  readonly connection: ConnectionSnapshot | undefined;
}) {
  const colors = useBrowserColors();
  const [view, setView] = useState(initialThreadView);
  const [retryCount, setRetryCount] = useState(0);
  const previous = useRef(initialThreadView.stream);
  const watcher = useRef<ReturnType<typeof watchThread> | null>(null);
  const session = connection?.threadSession;

  useEffect(() => {
    if (!session) return;
    const subscription = watchThread(session, threadId, previous.current, (next) => {
      previous.current = next.stream;
      setView(next);
    });
    watcher.current = subscription;
    return () => {
      watcher.current = null;
      subscription.stop();
    };
  }, [session, threadId, retryCount]);

  const shell = connection?.shell;
  const thread =
    shell?.threads.find(({ id }) => id === threadId) ??
    shell?.archivedThreads.find(({ id }) => id === threadId);
  const projection = view.stream.projection;
  const metadata = projection?.thread ?? thread;
  const project = shell?.projects.find(({ id }) => id === metadata?.projectId);
  const runStatus =
    thread?.activityRunStatus ?? thread?.status ?? projection?.runs.at(-1)?.status ?? "idle";
  const isReconnecting = connection?.status === "waiting" || connection?.status === "connecting";
  const screenStyle = [browserStyles.screen, { backgroundColor: colors.background }];
  if (view.status === "missing") {
    return (
      <View style={[screenStyle, browserStyles.content]}>
        <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
          Thread not found.
        </Text>
      </View>
    );
  }

  return (
    <View style={screenStyle}>
      <View style={[styles.header, { borderColor: colors.line }]}>
        <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
          {metadata?.title ?? "Thread"}
        </Text>
        {metadata && (
          <View style={styles.metadata}>
            <View style={styles.metadataText}>
              <Text style={{ color: colors.muted }}>{project?.title ?? "Unknown project"}</Text>
              {metadata.branch && <Text style={{ color: colors.muted }}>{metadata.branch}</Text>}
            </View>
            <ThreadStatusPill activity={{ status: runStatus, pendingRuntimeRequest: null }} />
          </View>
        )}
        {connection && !session && <ConnectionIndicator status={connection.status} />}
        {session && view.status === "loading" && projection && (
          <Text accessibilityLiveRegion="polite" style={{ color: colors.muted }}>
            Catching up with this thread…
          </Text>
        )}
        {session && view.status === "error" && (
          <View style={styles.error}>
            <Text accessibilityRole="alert" style={{ color: colors.text }}>
              Could not sync this thread.
            </Text>
            <Pressable
              accessibilityRole="button"
              onPress={() => setRetryCount((count) => count + 1)}
              style={styles.retry}
            >
              <Text style={{ color: colors.accent }}>Retry</Text>
            </Pressable>
          </View>
        )}
      </View>
      {projection ? (
        <ThreadTimeline
          view={view}
          canLoadHistory={session !== undefined && view.status === "live"}
          loadEarlier={() => void watcher.current?.loadEarlier()}
        />
      ) : view.status === "loading" && (session || isReconnecting || !connection) ? (
        <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading thread" />
      ) : !session ? (
        <View style={browserStyles.content}>
          <Text style={[browserStyles.empty, { color: colors.muted }]}>
            {connection?.status === "auth rejected"
              ? "Pair this machine again to load the thread."
              : "This thread will load when its machine connects."}
          </Text>
        </View>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  header: {
    paddingHorizontal: 16,
    paddingVertical: 12,
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: 7,
  },
  title: { fontSize: 22, fontWeight: "700" },
  metadata: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 10 },
  metadataText: { flexShrink: 1, gap: 2 },
  error: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 12 },
  retry: { minHeight: 44, justifyContent: "center", paddingHorizontal: 8 },
});
