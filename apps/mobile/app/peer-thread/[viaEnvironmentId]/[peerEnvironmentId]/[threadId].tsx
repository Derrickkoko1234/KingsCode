// Displays a peer's transcript through the paired machine that owns the link.
import { LINKED_THREAD_RETRY_MS } from "@t3tools/client-runtime/linked-thread";
import { EnvironmentId, ThreadId, type OrchestrationV2GetTurnItemInput } from "@t3tools/contracts";
import { Link, useLocalSearchParams } from "expo-router";
import { useCallback, useEffect, useRef, useState } from "react";
import { ActivityIndicator, StyleSheet, Text, View } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import {
  browserStyles,
  ConnectionIndicator,
  IconTile,
  spacing,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";
import { usePeerLinkNames } from "../../../../src/peerLinkNames.ts";
import { ThreadActionButton } from "../../../../src/threadActionButton.tsx";
import { ThreadTimeline } from "../../../../src/threadTimelineView.tsx";
import {
  initialPeerThreadView,
  watchPeerThread,
  type PeerLinkSession,
} from "../../../../src/watchPeerThread.ts";

export default function PeerThreadScreen() {
  const params = useLocalSearchParams<{
    viaEnvironmentId: string;
    peerEnvironmentId: string;
    threadId: string;
    label?: string;
    title?: string;
  }>();
  const { environments, connections, isLoading } = useMobileEnvironments();
  const colors = useBrowserColors();
  const { viaEnvironmentId, peerEnvironmentId, threadId } = params;
  const via = environments.find(({ id }) => id === viaEnvironmentId);
  if (
    !via ||
    typeof peerEnvironmentId !== "string" ||
    !peerEnvironmentId ||
    peerEnvironmentId !== peerEnvironmentId.trim() ||
    peerEnvironmentId === viaEnvironmentId ||
    typeof threadId !== "string" ||
    !threadId ||
    threadId !== threadId.trim()
  ) {
    return (
      <View
        style={[
          browserStyles.screen,
          browserStyles.content,
          { backgroundColor: colors.background },
        ]}
      >
        {isLoading ? (
          <ActivityIndicator
            style={browserStyles.empty}
            accessibilityLabel="Loading linked thread"
          />
        ) : (
          <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
            Linked thread not found.
          </Text>
        )}
      </View>
    );
  }
  const connection = connections[viaEnvironmentId];
  return (
    <PeerThreadDetail
      key={JSON.stringify([viaEnvironmentId, peerEnvironmentId, threadId])}
      viaEnvironmentId={viaEnvironmentId}
      viaLabel={via.label}
      peerEnvironmentId={EnvironmentId.make(peerEnvironmentId)}
      threadId={ThreadId.make(threadId)}
      fallbackLabel={typeof params.label === "string" ? params.label : undefined}
      fallbackTitle={typeof params.title === "string" ? params.title : undefined}
      session={connection?.threadSession?.peerLinks}
      status={connection?.status}
    />
  );
}

function PeerThreadDetail({
  viaEnvironmentId,
  viaLabel,
  peerEnvironmentId,
  threadId,
  fallbackLabel,
  fallbackTitle,
  session,
  status,
}: {
  readonly viaEnvironmentId: string;
  readonly viaLabel: string;
  readonly peerEnvironmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly fallbackLabel?: string;
  readonly fallbackTitle?: string;
  readonly session?: PeerLinkSession;
  readonly status?: Parameters<typeof ConnectionIndicator>[0]["status"];
}) {
  const colors = useBrowserColors();
  const [{ view, viewedSession }, setDetail] = useState({
    view: initialPeerThreadView,
    viewedSession: session,
  });
  const [retryCount, setRetryCount] = useState(0);
  const previous = useRef(initialPeerThreadView.stream);
  const watcher = useRef<ReturnType<typeof watchPeerThread> | null>(null);
  const links = usePeerLinkNames(session, true);
  const peerLabel =
    links.find(({ environmentId }) => environmentId === peerEnvironmentId)?.label ??
    fallbackLabel ??
    "Linked machine";

  useEffect(() => {
    if (!session) return;
    const subscription = watchPeerThread(
      session,
      { environmentId: peerEnvironmentId, threadId },
      previous.current,
      (view) => {
        previous.current = view.stream;
        setDetail({ view, viewedSession: session });
      },
    );
    watcher.current = subscription;
    return () => {
      watcher.current = null;
      subscription.stop();
    };
  }, [session, peerEnvironmentId, threadId, retryCount]);

  const isCurrentSession = session !== undefined && session === viewedSession;
  const canLoadItems = isCurrentSession && view.status === "live";
  const loadTurnItem = useCallback(
    (input: OrchestrationV2GetTurnItemInput, signal: AbortSignal) => {
      if (!session) return Promise.reject(new Error("The machine is disconnected."));
      return session.getThreadItem({ ...input, environmentId: peerEnvironmentId }, signal);
    },
    [session, peerEnvironmentId],
  );
  const projection = view.stream.projection;
  const parent = projection?.thread.delegatedFrom;
  const error = isCurrentSession ? view.error : null;
  const canRetry = error?.code === "unreachable" || error?.code === "history_failed";
  useEffect(() => {
    if (error?.code !== "unreachable") return;
    const retry = setTimeout(() => setRetryCount((count) => count + 1), LINKED_THREAD_RETRY_MS);
    return () => clearTimeout(retry);
  }, [error]);

  return (
    <SafeAreaView
      edges={["bottom", "left", "right"]}
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
    >
      <View style={[styles.header, { borderColor: colors.line, backgroundColor: colors.card }]}>
        <View style={styles.link}>
          <IconTile name={{ ios: "link", android: "link" }} color={colors.accent} />
          <View style={styles.description}>
            <Text
              accessibilityRole="header"
              numberOfLines={2}
              style={[styles.title, { color: colors.text }]}
            >
              {projection?.thread.title || fallbackTitle || `Thread on ${peerLabel}`}
            </Text>
            <Text style={{ color: colors.muted }}>
              Read-only on {peerLabel} via {viaLabel}
            </Text>
          </View>
        </View>
        {parent?.environmentId === viaEnvironmentId && (
          <Link
            href={{
              pathname: "/thread/[environmentId]/[threadId]",
              params: { environmentId: viaEnvironmentId, threadId: parent.threadId },
            }}
            accessibilityRole="link"
            style={[styles.parent, { color: colors.accent }]}
          >
            From {parent.title}
          </Link>
        )}
        {!session && <ConnectionIndicator status={status} />}
        {error && (
          <>
            <Text accessibilityRole="alert" style={{ color: colors.danger }}>
              {error.message}
            </Text>
            {canRetry && (
              <ThreadActionButton
                label="Retry linked thread"
                onPress={() => setRetryCount((count) => count + 1)}
              />
            )}
          </>
        )}
      </View>
      {projection ? (
        <ThreadTimeline
          view={view}
          threadId={threadId}
          session={undefined}
          readOnly
          loadEarlier={canLoadItems ? () => void watcher.current?.loadEarlier() : undefined}
          loadTurnItem={canLoadItems ? loadTurnItem : undefined}
        />
      ) : error ? null : session || !status || status === "waiting" || status === "connecting" ? (
        <ActivityIndicator
          style={browserStyles.empty}
          accessibilityLabel={`Reading from ${peerLabel}`}
        />
      ) : (
        <Text style={[browserStyles.content, browserStyles.empty, { color: colors.muted }]}>
          Connect to {viaLabel} to read this thread.
        </Text>
      )}
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  header: {
    paddingHorizontal: 16,
    paddingVertical: 12,
    gap: 7,
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  link: { flexDirection: "row", gap: spacing.md, alignItems: "center" },
  description: { flex: 1, gap: spacing.xs },
  title: { fontSize: 18, fontWeight: "600" },
  parent: { minHeight: 44, textAlignVertical: "center", lineHeight: 44 },
});
