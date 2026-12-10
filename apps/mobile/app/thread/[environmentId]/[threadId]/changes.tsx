import { ThreadId, type VcsStatusResult } from "@t3tools/contracts";
import { useLocalSearchParams } from "expo-router";
import { useEffect, useMemo, useState } from "react";
import { ActivityIndicator, StyleSheet, Text, View } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import {
  browserStyles,
  ConnectionIndicator,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";
import { ThreadActionButton } from "../../../../src/threadActionButton.tsx";
import { indexThreadChanges, selectCheckpointDiffRange } from "../../../../src/threadChanges.ts";
import { ThreadChangesList } from "../../../../src/threadChangesView.tsx";
import type { ConnectionSnapshot } from "../../../../src/watchEnvironment.ts";
import {
  initialThreadView,
  watchThread,
  type ThreadSession,
  type ThreadView,
} from "../../../../src/watchThread.ts";

type Changes = ReturnType<typeof indexThreadChanges>;

export default function ChangesScreen() {
  const { environmentId, threadId, runId } = useLocalSearchParams<{
    environmentId: string;
    threadId: string;
    runId?: string;
  }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  const environment = environments.find(({ id }) => id === environmentId);
  const screenStyle = [browserStyles.screen, { backgroundColor: colors.background }];
  if (
    !environment ||
    typeof threadId !== "string" ||
    !threadId ||
    threadId !== threadId.trim() ||
    (runId !== undefined && (typeof runId !== "string" || !runId || runId !== runId.trim()))
  ) {
    return (
      <View style={[screenStyle, browserStyles.content]}>
        {isLoading ? (
          <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading changes" />
        ) : (
          <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
            {storageError ?? "Changes not found."}
          </Text>
        )}
      </View>
    );
  }
  return (
    <SafeAreaView edges={["bottom", "left", "right"]} style={screenStyle}>
      <ChangesDetail
        key={JSON.stringify([environmentId, threadId, runId])}
        threadId={ThreadId.make(threadId)}
        runId={runId}
        connection={connections[environmentId]}
      />
    </SafeAreaView>
  );
}

function ChangesDetail({
  threadId,
  runId,
  connection,
}: {
  readonly threadId: ThreadId;
  readonly runId: string | undefined;
  readonly connection: ConnectionSnapshot | undefined;
}) {
  const colors = useBrowserColors();
  const [retryCount, setRetryCount] = useState(0);
  const session = connection?.threadSession;
  const [thread, setThread] = useState<{
    readonly session: ThreadSession;
    readonly view: ThreadView;
  }>();
  const [diff, setDiff] = useState<{
    readonly session: ThreadSession;
    readonly fromTurnCount: number;
    readonly turnCount: number;
    readonly retryCount: number;
    readonly changes: Changes | null;
  }>();

  useEffect(() => {
    if (!session) return;
    const watcher = watchThread(session, threadId, initialThreadView.stream, (view) => {
      setThread({ session, view });
    });
    return watcher.stop;
  }, [session, threadId, retryCount]);

  const view = thread?.session === session ? thread?.view : undefined;
  const projection = view?.stream.projection;
  const range = useMemo(
    () =>
      view?.status === "live" && projection ? selectCheckpointDiffRange(projection, runId) : null,
    [view?.status, projection, runId],
  );
  const fromTurnCount = range?.fromTurnCount ?? 0;
  const turnCount = range?.toTurnCount ?? null;
  useEffect(() => {
    if (!session || turnCount === null || turnCount === 0) return;
    const request = new AbortController();
    const { signal } = request;
    // Web uses the full-thread RPC whenever the range starts at the baseline.
    const fetchDiff =
      fromTurnCount === 0
        ? session.getFullThreadDiff({ threadId, toTurnCount: turnCount }, signal)
        : session.getTurnDiff({ threadId, fromTurnCount, toTurnCount: turnCount }, signal);
    void fetchDiff
      .then((result) => {
        if (!signal.aborted) {
          setDiff({
            session,
            fromTurnCount,
            turnCount,
            retryCount,
            changes: indexThreadChanges(result),
          });
        }
      })
      .catch(() => {
        if (!signal.aborted)
          setDiff({ session, fromTurnCount, turnCount, retryCount, changes: null });
      });
    return () => request.abort();
  }, [session, threadId, fromTurnCount, turnCount, retryCount]);

  const shell = connection?.shell;
  const metadata =
    projection?.thread ??
    shell?.threads.find(({ id }) => id === threadId) ??
    shell?.archivedThreads.find(({ id }) => id === threadId);
  const project = shell?.projects.find(({ id }) => id === metadata?.projectId);
  const cwd = metadata?.worktreePath ?? project?.workspaceRoot;
  const currentDiff =
    diff &&
    diff.session === session &&
    diff.fromTurnCount === fromTurnCount &&
    diff.turnCount === turnCount &&
    diff.retryCount === retryCount
      ? diff
      : undefined;
  const changes = currentDiff?.changes;
  const hasError = view?.status === "error" || currentDiff?.changes === null;
  const isLoading =
    session &&
    (!view || view.status === "loading" || (turnCount !== null && turnCount > 0 && !currentDiff));
  const title =
    runId === undefined
      ? "Thread changes"
      : turnCount
        ? `Turn ${turnCount} changes`
        : "Turn changes";

  return (
    <ThreadChangesList
      files={changes?.files}
      header={
        <View style={[styles.summary, { borderColor: colors.line }]}>
          <View style={styles.headingRow}>
            <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
              {title}
            </Text>
            {metadata?.worktreePath && (
              <Text style={[styles.badge, { color: colors.muted, borderColor: colors.line }]}>
                Worktree
              </Text>
            )}
          </View>
          <WorkspaceStatus key={cwd} cwd={cwd} session={session} branch={metadata?.branch} />
          {changes && (
            <Text style={{ color: colors.text }}>
              {changes.files.length} {changes.files.length === 1 ? "file" : "files"} changed · +
              {changes.additions} −{changes.deletions}
            </Text>
          )}
          {changes?.isTruncated && (
            <Text accessibilityRole="alert" style={{ color: colors.action }}>
              The server truncated this diff. File and line totals reflect the patch shown.
            </Text>
          )}
          {!session && (
            <>
              <ConnectionIndicator status={connection?.status} />
              <Text style={{ color: colors.muted }}>Connect to this machine to load changes.</Text>
            </>
          )}
          {isLoading && <ActivityIndicator accessibilityLabel="Loading changes" />}
          {hasError && (
            <View style={styles.error}>
              <Text accessibilityRole="alert" style={{ color: colors.text }}>
                Could not load changes.
              </Text>
              <ThreadActionButton
                label="Retry changes"
                onPress={() => setRetryCount((count) => count + 1)}
              />
            </View>
          )}
          {view?.status === "missing" && (
            <Text accessibilityRole="alert" style={{ color: colors.text }}>
              Thread not found.
            </Text>
          )}
          {view?.status === "live" &&
            (turnCount === null ||
              turnCount === 0 ||
              (changes?.files.length === 0 && !changes.isTruncated)) && (
              <Text style={{ color: colors.muted }}>
                {turnCount === null
                  ? "This turn’s changes are unavailable."
                  : "No recorded changes."}
              </Text>
            )}
        </View>
      }
    />
  );
}

function WorkspaceStatus({
  cwd,
  session,
  branch,
}: {
  readonly cwd: string | undefined;
  readonly session: ThreadSession | undefined;
  readonly branch: string | null | undefined;
}) {
  const colors = useBrowserColors();
  const [retryCount, setRetryCount] = useState(0);
  const [result, setResult] = useState<{
    readonly session: ThreadSession;
    readonly retryCount: number;
    readonly status: VcsStatusResult | null;
  }>();
  useEffect(() => {
    if (!cwd || !session) return;
    return session.subscribeGitStatus(
      cwd,
      (status) => setResult({ session, retryCount, status }),
      () => setResult({ session, retryCount, status: null }),
    );
  }, [cwd, session, retryCount]);
  const status =
    result?.session === session && result?.retryCount === retryCount ? result.status : undefined;
  const branchName = status ? status.refName : branch;
  return (
    <>
      <Text style={{ color: colors.muted }}>
        {status?.isRepo === false
          ? "No Git repository"
          : (branchName ?? (status ? "Detached HEAD" : "Branch unavailable"))}
      </Text>
      {status?.isRepo && (
        <>
          <Text style={{ color: colors.muted }}>
            {status.hasUpstream
              ? `${status.aheadCount} ahead · ${status.behindCount} behind`
              : "No upstream branch"}
          </Text>
          <Text style={{ color: colors.muted }}>
            Working tree · {status.workingTree.files.length} changed · +
            {status.workingTree.insertions} −{status.workingTree.deletions}
          </Text>
        </>
      )}
      {session && cwd && status === undefined && (
        <Text style={{ color: colors.muted }}>Loading Git status…</Text>
      )}
      {status === null && (
        <View style={styles.error}>
          <Text accessibilityRole="alert" style={{ color: colors.text }}>
            Git status unavailable.
          </Text>
          <ThreadActionButton
            label="Retry Git status"
            onPress={() => setRetryCount((count) => count + 1)}
          />
        </View>
      )}
    </>
  );
}

const styles = StyleSheet.create({
  summary: { gap: 8, paddingVertical: 16, borderBottomWidth: StyleSheet.hairlineWidth },
  headingRow: { flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 10 },
  title: { fontSize: 21, fontWeight: "700" },
  badge: { borderWidth: 1, borderRadius: 12, paddingHorizontal: 8, paddingVertical: 3 },
  error: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 8 },
});
