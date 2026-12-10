import { EnvironmentId, ThreadId, type RunId } from "@t3tools/contracts";
import { useLocalSearchParams, useRouter } from "expo-router";
import { useHeaderHeight } from "expo-router/react-navigation";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  KeyboardAvoidingView,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import {
  browserStyles,
  ConnectionIndicator,
  ThreadStatusPill,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";
import { usePeerLinkNames } from "../../../src/peerLinkNames.ts";
import { ThreadChildResponses } from "../../../src/threadChildResponses.tsx";
import { isActiveRun } from "../../../src/threadComposer.ts";
import { ThreadComposer } from "../../../src/threadComposerView.tsx";
import { deriveThreadLineage, findRequestingChildren } from "../../../src/threadLineage.ts";
import {
  ProviderSubagentBar,
  ThreadLineageView,
  useLineageProviders,
} from "../../../src/threadLineageView.tsx";
import { ThreadTimeline } from "../../../src/threadTimelineView.tsx";
import type { ConnectionSnapshot } from "../../../src/watchEnvironment.ts";
import {
  initialThreadView,
  watchThread,
  type ThreadSession,
  type ThreadView,
} from "../../../src/watchThread.ts";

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
      environmentId={environmentId}
      threadId={ThreadId.make(threadId)}
      connection={connections[environmentId]}
    />
  );
}

function ThreadDetail({
  environmentId,
  threadId,
  connection,
}: {
  readonly environmentId: string;
  readonly threadId: ThreadId;
  readonly connection: ConnectionSnapshot | undefined;
}) {
  const colors = useBrowserColors();
  const router = useRouter();
  const headerHeight = useHeaderHeight();
  const [{ view, viewedSession }, setDetail] = useState<{
    readonly view: ThreadView;
    readonly viewedSession?: ThreadSession;
  }>({ view: initialThreadView });
  const [retryCount, setRetryCount] = useState(0);
  const previous = useRef(initialThreadView.stream);
  const watcher = useRef<ReturnType<typeof watchThread> | null>(null);
  const session = connection?.threadSession;

  useEffect(() => {
    if (!session) return;
    const subscription = watchThread(session, threadId, previous.current, (next) => {
      previous.current = next.stream;
      setDetail({ view: next, viewedSession: session });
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
  const lineage = useMemo(
    () =>
      metadata
        ? deriveThreadLineage({
            environmentId: EnvironmentId.make(environmentId),
            thread: metadata,
            relatedThreads: [...(shell?.threads ?? []), ...(shell?.archivedThreads ?? [])],
            subagents: projection?.subagents,
          })
        : null,
    [environmentId, metadata, projection?.subagents, shell],
  );
  const requestingChildren = useMemo(
    () => findRequestingChildren(threadId, shell?.threads ?? []),
    [threadId, shell?.threads],
  );
  const providerSubagent = lineage?.currentAgentKind === "provider-native";
  const peerLinks = usePeerLinkNames(session?.peerLinks, metadata !== undefined);
  const providers = useLineageProviders(
    session,
    providerSubagent ||
      (lineage !== null &&
        (lineage.activeChildren.length > 0 || lineage.previousChildren.length > 0)),
  );
  const project = shell?.projects.find(({ id }) => id === metadata?.projectId);
  const runStatus =
    thread?.activityRunStatus ?? thread?.status ?? projection?.runs.at(-1)?.status ?? "idle";
  const running =
    isActiveRun(runStatus) ||
    thread?.activeRunId != null ||
    (thread === undefined && (projection?.runs.some(({ status }) => isActiveRun(status)) ?? false));
  const actionSession = view.status === "live" && session === viewedSession ? session : undefined;
  const isReconnecting = connection?.status === "waiting" || connection?.status === "connecting";
  const screenStyle = [browserStyles.screen, { backgroundColor: colors.background }];
  const openChanges = useCallback(
    (runId?: RunId) => {
      router.push({
        pathname: "/thread/[environmentId]/[threadId]/changes",
        params: { environmentId, threadId, ...(runId === undefined ? {} : { runId }) },
      });
    },
    [router, environmentId, threadId],
  );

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
    <SafeAreaView edges={["bottom", "left", "right"]} style={screenStyle}>
      <KeyboardAvoidingView
        behavior={Platform.OS === "ios" ? "padding" : undefined}
        keyboardVerticalOffset={headerHeight}
        style={browserStyles.screen}
      >
        <View style={[styles.header, { borderColor: colors.line }]}>
          <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
            {metadata?.title ?? "Thread"}
          </Text>
          {!providerSubagent && (project || metadata) && (
            <View style={styles.headerActions}>
              {project && (
                <Pressable
                  accessibilityRole="link"
                  accessibilityLabel="Thread files"
                  accessibilityState={{ disabled: !session }}
                  disabled={!session}
                  onPress={() =>
                    router.push({
                      pathname: "/files/[environmentId]",
                      params: { environmentId, threadId },
                    })
                  }
                  style={styles.retry}
                >
                  <Text style={{ color: session ? colors.accent : colors.muted }}>Files ›</Text>
                </Pressable>
              )}
              {metadata && (
                <>
                  <Pressable
                    accessibilityRole="link"
                    accessibilityLabel="Thread terminal"
                    onPress={() =>
                      router.push({
                        pathname: "/thread/[environmentId]/[threadId]/terminal",
                        params: { environmentId, threadId },
                      })
                    }
                    style={styles.retry}
                  >
                    <Text style={{ color: colors.accent }}>Terminal ›</Text>
                  </Pressable>
                  <Pressable
                    accessibilityRole="link"
                    accessibilityLabel="Thread changes"
                    onPress={() => openChanges()}
                    style={styles.retry}
                  >
                    <Text style={{ color: colors.accent }}>Changes ›</Text>
                  </Pressable>
                  <Pressable
                    accessibilityRole="link"
                    accessibilityLabel="Preview dev servers"
                    onPress={() =>
                      router.push({
                        pathname: "/preview/[environmentId]",
                        params: { environmentId },
                      })
                    }
                    style={styles.retry}
                  >
                    <Text style={{ color: colors.accent }}>Preview ›</Text>
                  </Pressable>
                </>
              )}
            </View>
          )}
          {metadata && (
            <View style={styles.metadata}>
              <View style={styles.metadataText}>
                <Text style={{ color: colors.muted }}>{project?.title ?? "Unknown project"}</Text>
                {metadata.branch && <Text style={{ color: colors.muted }}>{metadata.branch}</Text>}
              </View>
              {!providerSubagent && (
                <ThreadStatusPill activity={{ status: runStatus, pendingRuntimeRequest: null }} />
              )}
            </View>
          )}
          {lineage && (
            <ThreadLineageView
              environmentId={EnvironmentId.make(environmentId)}
              lineage={lineage}
              peerLinks={peerLinks}
              session={session}
              actionSession={actionSession}
              providers={providers}
            />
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
                accessibilityLabel="Retry thread sync"
                onPress={() => setRetryCount((count) => count + 1)}
                style={styles.retry}
              >
                <Text style={{ color: colors.accent }}>Retry</Text>
              </Pressable>
            </View>
          )}
        </View>
        <View style={browserStyles.screen}>
          {projection ? (
            <ThreadTimeline
              view={view}
              threadId={threadId}
              session={actionSession}
              loadEarlier={actionSession ? () => void watcher.current?.loadEarlier() : undefined}
              openChanges={providerSubagent ? undefined : openChanges}
              peerReferences={{
                viaEnvironmentId: EnvironmentId.make(environmentId),
                links: peerLinks,
              }}
              childResponses={
                requestingChildren.length
                  ? requestingChildren.map((child) => (
                      <ThreadChildResponses
                        key={child.id}
                        threadId={child.id}
                        title={child.title}
                        session={session}
                      />
                    ))
                  : undefined
              }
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
        {metadata &&
          (providerSubagent ? (
            <ProviderSubagentBar
              projection={projection}
              modelSelection={metadata.modelSelection}
              fallbackStatus={runStatus === "rolled_back" ? "interrupted" : runStatus}
              providers={providers}
            />
          ) : (
            <ThreadComposer
              threadId={threadId}
              session={actionSession}
              running={running}
              unavailableMessage={
                session
                  ? "Waiting for this thread to sync…"
                  : "Connect to this machine to send a message."
              }
            />
          ))}
      </KeyboardAvoidingView>
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  header: {
    paddingHorizontal: 16,
    paddingVertical: 12,
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: 7,
  },
  headerActions: { flexDirection: "row", flexWrap: "wrap", gap: 8 },
  title: { fontSize: 22, fontWeight: "700" },
  metadata: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 10 },
  metadataText: { flexShrink: 1, gap: 2 },
  error: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 12 },
  retry: { minHeight: 44, justifyContent: "center", paddingHorizontal: 8 },
});
