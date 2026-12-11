import { hasCompactableConversation } from "@t3tools/client-runtime/state/context-window";
import { EnvironmentId, ThreadId, type RunId } from "@t3tools/contracts";
import { Stack, useIsFocused, useLocalSearchParams, useRouter } from "expo-router";
import { useHeaderHeight } from "expo-router/react-navigation";
import { SymbolView } from "expo-symbols";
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
  OfflineCacheIndicator,
  spacing,
  ThreadStatusPill,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";
import { readOfflineThread, removeOfflineThread } from "../../../src/offlineCache.ts";
import type { OfflineSnapshot, OfflineThread } from "../../../src/offlineSnapshots.ts";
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
import { isThreadUsageLimited } from "../../../src/threadUsageLimit.ts";
import { ThreadUsageLimit } from "../../../src/threadUsageLimitView.tsx";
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
  const { browserShells, cacheRevision, recordThreadSnapshot } = useMobileEnvironments();
  const isFocused = useIsFocused();
  const [{ view, viewedSession, updatedAtMs }, setDetail] = useState<{
    readonly view: ThreadView;
    readonly viewedSession?: ThreadSession;
    readonly updatedAtMs?: number;
  }>({ view: initialThreadView });
  const [diskSnapshot, setDiskSnapshot] = useState<{
    readonly revision: number;
    readonly snapshot: OfflineSnapshot<OfflineThread> | undefined;
  }>();
  const [retryCount, setRetryCount] = useState(0);
  const previous = useRef(initialThreadView.stream);
  const openedAtMs = useRef<number | undefined>(undefined);
  const watcher = useRef<ReturnType<typeof watchThread> | null>(null);
  const session = connection?.threadSession;

  useEffect(() => {
    if (!isFocused) return;
    const opened = Date.now();
    openedAtMs.current = opened;
    let isCurrent = true;
    void readOfflineThread({ environmentId, threadId, openedAtMs: opened }).then((snapshot) => {
      if (isCurrent) setDiskSnapshot({ revision: cacheRevision, snapshot });
    });
    return () => {
      isCurrent = false;
    };
  }, [cacheRevision, environmentId, isFocused, threadId]);

  useEffect(() => {
    if (!session) return;
    const subscription = watchThread(session, threadId, previous.current, (next) => {
      const projection = next.stream.projection;
      const receivedAt =
        next.status === "live" && projection !== previous.current.projection
          ? Date.now()
          : undefined;
      if (projection && receivedAt !== undefined && openedAtMs.current !== undefined) {
        recordThreadSnapshot(
          { environmentId, threadId, openedAtMs: openedAtMs.current },
          projection,
          receivedAt,
        );
      }
      if (next.status === "missing") {
        setDiskSnapshot(undefined);
        void removeOfflineThread(environmentId, threadId).catch(() => {});
      }
      previous.current = next.stream;
      setDetail((last) => ({
        view: next,
        viewedSession: session,
        updatedAtMs: receivedAt ?? last.updatedAtMs,
      }));
    });
    watcher.current = subscription;
    return () => {
      watcher.current = null;
      subscription.stop();
    };
  }, [environmentId, recordThreadSnapshot, session, threadId, retryCount]);

  const shell = connection?.shell;
  const thread =
    shell?.threads.find(({ id }) => id === threadId) ??
    shell?.archivedThreads.find(({ id }) => id === threadId);
  const projection = view.stream.projection;
  // A disk window is for display only. The watcher keeps its live sequence and paging state.
  const offlineTimeline =
    projection === null && diskSnapshot?.revision === cacheRevision
      ? diskSnapshot.snapshot
      : undefined;
  const metadata = projection?.thread ?? thread;
  const headerMetadata = metadata ?? offlineTimeline?.data.thread;
  const actionSession = view.status === "live" && session === viewedSession ? session : undefined;
  const cachedAtMs = !actionSession
    ? (offlineTimeline?.updatedAtMs ?? (projection ? updatedAtMs : undefined))
    : undefined;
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
  const project = (shell?.projects ?? browserShells.get(environmentId)?.data?.projects)?.find(
    ({ id }) => id === headerMetadata?.projectId,
  );
  // The offline cache keeps only id and title; the composer needs the live project's settings.
  const liveProject = shell?.projects.find(({ id }) => id === headerMetadata?.projectId);
  const runStatus =
    thread?.activityRunStatus ?? thread?.status ?? projection?.runs.at(-1)?.status ?? "idle";
  const running =
    isActiveRun(runStatus) ||
    thread?.activeRunId != null ||
    (thread === undefined && (projection?.runs.some(({ status }) => isActiveRun(status)) ?? false));
  const usageLimitedThread = thread && !running && isThreadUsageLimited(thread) ? thread : null;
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
        <Stack.Screen options={{ title: headerMetadata?.title ?? "Thread" }} />
        {!providerSubagent && headerMetadata && (
          <Stack.Toolbar placement="right">
            <Stack.Toolbar.Menu icon="ellipsis" accessibilityLabel="Thread tools">
              <Stack.Toolbar.MenuAction
                icon="terminal"
                disabled={!actionSession}
                onPress={() =>
                  router.push({
                    pathname: "/thread/[environmentId]/[threadId]/terminal",
                    params: { environmentId, threadId },
                  })
                }
              >
                Terminal
              </Stack.Toolbar.MenuAction>
              <Stack.Toolbar.MenuAction
                icon="plus.forwardslash.minus"
                disabled={!actionSession}
                onPress={() => openChanges()}
              >
                Changes
              </Stack.Toolbar.MenuAction>
              {project && (
                <Stack.Toolbar.MenuAction
                  icon="folder"
                  disabled={!actionSession}
                  onPress={() =>
                    router.push({
                      pathname: "/files/[environmentId]",
                      params: { environmentId, threadId },
                    })
                  }
                >
                  Files
                </Stack.Toolbar.MenuAction>
              )}
              <Stack.Toolbar.MenuAction
                icon="safari"
                disabled={!actionSession}
                onPress={() =>
                  router.push({ pathname: "/preview/[environmentId]", params: { environmentId } })
                }
              >
                Preview dev servers
              </Stack.Toolbar.MenuAction>
            </Stack.Toolbar.Menu>
          </Stack.Toolbar>
        )}
        <View style={[styles.header, { borderColor: colors.line }]}>
          {headerMetadata && (
            <View style={styles.metadata}>
              <SymbolView name="folder" size={13} tintColor={colors.muted} />
              <Text numberOfLines={1} style={[styles.metadataText, { color: colors.muted }]}>
                {project?.title ?? "Unknown project"}
                {headerMetadata.branch ? ` · ${headerMetadata.branch}` : ""}
              </Text>
              {!providerSubagent && metadata && (
                <ThreadStatusPill activity={{ status: runStatus, pendingRuntimeRequest: null }} />
              )}
            </View>
          )}
          {lineage && (
            <ThreadLineageView
              environmentId={EnvironmentId.make(environmentId)}
              lineage={lineage}
              peerLinks={peerLinks}
              session={actionSession}
              actionSession={actionSession}
              providers={providers}
            />
          )}
          {cachedAtMs !== undefined ? (
            <OfflineCacheIndicator updatedAtMs={cachedAtMs} />
          ) : (
            connection && !session && <ConnectionIndicator status={connection.status} />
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
          {projection || offlineTimeline ? (
            <ThreadTimeline
              view={view}
              offlineItems={offlineTimeline?.data.items}
              threadId={threadId}
              session={actionSession}
              readOnly={cachedAtMs !== undefined}
              loadEarlier={actionSession ? () => void watcher.current?.loadEarlier() : undefined}
              openChanges={providerSubagent || !actionSession ? undefined : openChanges}
              peerReferences={
                actionSession && {
                  viaEnvironmentId: EnvironmentId.make(environmentId),
                  links: peerLinks,
                }
              }
              childResponses={
                actionSession && requestingChildren.length
                  ? requestingChildren.map((child) => (
                      <ThreadChildResponses
                        key={child.id}
                        threadId={child.id}
                        title={child.title}
                        session={actionSession}
                      />
                    ))
                  : undefined
              }
              showUsageLimitNotice={usageLimitedThread !== null}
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
        {usageLimitedThread && (
          <ThreadUsageLimit
            key={JSON.stringify([
              usageLimitedThread.latestRunId,
              usageLimitedThread.usageLimitResetAt,
            ])}
            thread={usageLimitedThread}
            session={actionSession}
            focused={isFocused}
            requestPending={
              projection?.runtimeRequests.some(
                ({ status, kind }) =>
                  status === "pending" && kind !== "dynamic_tool_call" && kind !== "auth_refresh",
              ) ?? false
            }
          />
        )}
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
              focused={isFocused}
              running={running}
              modelSelection={metadata.modelSelection}
              project={liveProject}
              cwd={metadata.worktreePath ?? liveProject?.workspaceRoot}
              canCompact={Boolean(
                liveProject &&
                projection &&
                thread?.pendingRuntimeRequest == null &&
                hasCompactableConversation({
                  visibleTurnItems: projection.visibleTurnItems,
                  hasMoreHistory: view.stream.historyCursor !== null,
                  latestUserMessageAt: thread?.latestUserMessageAt ?? null,
                }),
              )}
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
    paddingHorizontal: spacing.lg,
    paddingTop: spacing.xs,
    paddingBottom: spacing.sm,
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: spacing.sm,
  },
  metadata: { flexDirection: "row", alignItems: "center", gap: 6 },
  metadataText: { flex: 1, fontSize: 14 },
  error: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: spacing.md },
  retry: { minHeight: 44, justifyContent: "center", paddingHorizontal: spacing.sm },
});
