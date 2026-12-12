import { hasCompactableConversation } from "@t3tools/client-runtime/state/context-window";
import { resolveActiveThreadRun } from "@t3tools/client-runtime/state/thread-workflows";
import { EnvironmentId, ThreadId, type RunId } from "@t3tools/contracts";
import { Stack, useIsFocused, useRouter } from "expo-router";
import { useHeaderHeight } from "expo-router/react-navigation";
import { SymbolView, type SFSymbol } from "expo-symbols";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Keyboard,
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
} from "./browserRows.tsx";
import { useMobileEnvironments } from "./mobileEnvironments.tsx";
import { readOfflineThread, removeOfflineThread } from "./offlineCache.ts";
import type { OfflineSnapshot, OfflineThread } from "./offlineSnapshots.ts";
import { usePeerLinkNames } from "./peerLinkNames.ts";
import { PickerSheet } from "./PickerSheet.tsx";
import { ThreadChildResponses } from "./threadChildResponses.tsx";
import { isActiveRun } from "./threadComposer.ts";
import { ThreadComposer } from "./threadComposerView.tsx";
import { deriveMessageControls } from "./threadControls.ts";
import {
  ThreadQueue,
  usePromptSuggestion,
  useThreadMessageActions,
} from "./threadControlsView.tsx";
import { deriveThreadLineage, findRequestingChildren } from "./threadLineage.ts";
import {
  ProviderSubagentBar,
  ThreadLineageView,
  useLineageProviders,
} from "./threadLineageView.tsx";
import { ThreadTimeline } from "./threadTimelineView.tsx";
import { isThreadUsageLimited } from "./threadUsageLimit.ts";
import { ThreadUsageLimit } from "./threadUsageLimitView.tsx";
import type { ConnectionSnapshot } from "./watchEnvironment.ts";
import {
  initialThreadView,
  watchThread,
  type ThreadSession,
  type ThreadView,
} from "./watchThread.ts";

/** Renders the same live or cached conversation in the stack and in the split detail pane. */
export function ThreadScreen({
  environmentId,
  threadId,
  embedded = false,
}: {
  readonly environmentId: string;
  readonly threadId: string;
  readonly embedded?: boolean;
}) {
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
      embedded={embedded}
    />
  );
}

function ThreadDetail({
  environmentId,
  threadId,
  connection,
  embedded,
}: {
  readonly environmentId: string;
  readonly threadId: ThreadId;
  readonly connection: ConnectionSnapshot | undefined;
  readonly embedded: boolean;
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
  const [toolsOpen, setToolsOpen] = useState(false);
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
  // A provider's own subagent is read-only here, as is a cached snapshot.
  const controlSession = providerSubagent ? undefined : actionSession;
  const [restoredDraft, setRestoredDraft] = useState<{ readonly text: string }>();
  const messageActionHandlers = useThreadMessageActions({
    environmentId,
    threadId,
    title: headerMetadata?.title ?? "",
    session: controlSession,
    onRewound: (text) => setRestoredDraft({ text }),
  });
  const promptSuggestion = usePromptSuggestion(
    environmentId,
    threadId,
    controlSession,
    projection?.runs ?? [],
  );
  const hasMoreHistory = view.stream.historyCursor !== null;
  const messageControls = useMemo(
    () =>
      projection && controlSession
        ? deriveMessageControls(projection, { running, hasMoreHistory })
        : undefined,
    [projection, controlSession, running, hasMoreHistory],
  );
  const activeRunId =
    thread?.activeRunId ?? (projection ? resolveActiveThreadRun(projection)?.id : undefined);

  if (view.status === "missing") {
    return (
      <View style={[screenStyle, browserStyles.content]}>
        <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
          Thread not found.
        </Text>
      </View>
    );
  }

  const title = headerMetadata?.title ?? "Thread";
  const tools: { id: string; title: string; icon: SFSymbol; open: () => void }[] = [
    {
      id: "terminal",
      title: "Terminal",
      icon: "terminal",
      open: () =>
        router.push({
          pathname: "/thread/[environmentId]/[threadId]/terminal",
          params: { environmentId, threadId },
        }),
    },
    { id: "changes", title: "Changes", icon: "plus.forwardslash.minus", open: () => openChanges() },
    ...(project
      ? [
          {
            id: "files",
            title: "Files",
            icon: "folder" as const,
            open: () =>
              router.push({
                pathname: "/files/[environmentId]",
                params: { environmentId, threadId },
              }),
          },
        ]
      : []),
    {
      id: "preview",
      title: "Preview dev servers",
      icon: "safari",
      open: () => router.push({ pathname: "/preview/[environmentId]", params: { environmentId } }),
    },
  ];
  const hasTools = !providerSubagent && headerMetadata !== undefined;

  return (
    <SafeAreaView edges={embedded ? [] : ["bottom", "left", "right"]} style={screenStyle}>
      <KeyboardAvoidingView
        behavior={Platform.OS === "ios" ? "padding" : undefined}
        keyboardVerticalOffset={headerHeight}
        style={browserStyles.screen}
      >
        {embedded ? (
          <View style={styles.detailHeader}>
            <Text
              accessibilityRole="header"
              numberOfLines={1}
              style={[styles.detailTitle, { color: colors.text }]}
            >
              {title}
            </Text>
            {hasTools && (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Thread tools"
                onPress={() => {
                  Keyboard.dismiss();
                  setToolsOpen(true);
                }}
                style={styles.toolsButton}
              >
                <SymbolView name="ellipsis" size={20} weight="semibold" tintColor={colors.accent} />
              </Pressable>
            )}
          </View>
        ) : (
          <>
            <Stack.Screen options={{ title }} />
            {hasTools && (
              <Stack.Toolbar placement="right">
                <Stack.Toolbar.Menu icon="ellipsis" accessibilityLabel="Thread tools">
                  {tools.map((tool) => (
                    <Stack.Toolbar.MenuAction
                      key={tool.id}
                      icon={tool.icon}
                      disabled={!actionSession}
                      onPress={tool.open}
                    >
                      {tool.title}
                    </Stack.Toolbar.MenuAction>
                  ))}
                </Stack.Toolbar.Menu>
              </Stack.Toolbar>
            )}
          </>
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
              messageActions={
                messageControls && {
                  controls: messageControls,
                  isBusy: messageActionHandlers.isBusy,
                  rewind: messageActionHandlers.rewind,
                  fork: messageActionHandlers.fork,
                }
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
            <>
              {projection && (
                <ThreadQueue threadId={threadId} session={actionSession} projection={projection} />
              )}
              <ThreadComposer
                environmentId={environmentId}
                threadId={threadId}
                session={actionSession}
                running={running}
                activeRunId={activeRunId}
                promptSuggestion={promptSuggestion}
                restoredDraft={restoredDraft}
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
            </>
          ))}
        {embedded && toolsOpen && hasTools && (
          <PickerSheet
            title="Thread tools"
            sections={[
              {
                options: tools.map(({ id, title, icon }) => ({
                  id,
                  title,
                  icon,
                  disabled: !actionSession,
                })),
              },
            ]}
            onSelect={(id) => tools.find((tool) => tool.id === id)?.open()}
            onClose={() => setToolsOpen(false)}
          />
        )}
      </KeyboardAvoidingView>
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  detailHeader: {
    minHeight: 48,
    flexDirection: "row",
    alignItems: "center",
    paddingLeft: spacing.lg,
    paddingRight: spacing.sm,
  },
  detailTitle: { flex: 1, fontSize: 21, fontWeight: "700" },
  toolsButton: { width: 44, height: 44, alignItems: "center", justifyContent: "center" },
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
