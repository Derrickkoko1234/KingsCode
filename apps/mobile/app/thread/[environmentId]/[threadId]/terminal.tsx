import { ThreadId, type TerminalSummary } from "@t3tools/contracts";
import { projectScriptCwd, projectScriptRuntimeEnv } from "@t3tools/shared/projectScripts";
import { getTerminalLabel, nextTerminalId } from "@t3tools/shared/terminalLabels";
import { randomUUID } from "expo-crypto";
import { useKeepAwake } from "expo-keep-awake";
import { useLocalSearchParams } from "expo-router";
import { useHeaderHeight } from "expo-router/react-navigation";
import { SymbolView } from "expo-symbols";
import { useEffect, useState } from "react";
import {
  ActivityIndicator,
  KeyboardAvoidingView,
  Platform,
  ScrollView,
  StyleSheet,
  Switch,
  Text,
  View,
} from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import {
  browserStyles,
  ConnectionIndicator,
  spacing,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";
import type { TerminalGrid } from "../../../../src/terminalBridge.ts";
import { TerminalSurface } from "../../../../src/terminalSurface.tsx";
import { ThreadActionButton } from "../../../../src/threadActionButton.tsx";
import type { ConnectionSnapshot } from "../../../../src/watchEnvironment.ts";
import type { ThreadSession } from "../../../../src/watchThread.ts";

export default function TerminalScreen() {
  const { environmentId, threadId } = useLocalSearchParams<{
    environmentId: string;
    threadId: string;
  }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  const headerHeight = useHeaderHeight();
  const screenStyle = [browserStyles.screen, { backgroundColor: colors.background }];
  if (
    !environments.some(({ id }) => id === environmentId) ||
    typeof threadId !== "string" ||
    !threadId ||
    threadId !== threadId.trim()
  ) {
    return (
      <View style={[screenStyle, browserStyles.content]}>
        {isLoading ? (
          <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading terminal" />
        ) : (
          <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
            {storageError ?? "Thread not found."}
          </Text>
        )}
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
        <ThreadTerminals
          key={JSON.stringify([environmentId, threadId])}
          threadId={ThreadId.make(threadId)}
          connection={connections[environmentId]}
        />
      </KeyboardAvoidingView>
    </SafeAreaView>
  );
}

function KeepTerminalAwake() {
  useKeepAwake();
  return null;
}

function ThreadTerminals({
  threadId,
  connection,
}: {
  readonly threadId: ThreadId;
  readonly connection: ConnectionSnapshot | undefined;
}) {
  const colors = useBrowserColors();
  const [keepAwake, setKeepAwake] = useState(false);
  const [retryCount, setRetryCount] = useState(0);
  const [selectedId, setSelectedId] = useState<string>();
  const [listing, setListing] = useState<{
    readonly session: ThreadSession;
    readonly retryCount: number;
    readonly terminals: readonly TerminalSummary[];
    readonly hasError: boolean;
  }>();
  const [isChanging, setIsChanging] = useState(false);
  const [actionError, setActionError] = useState<string>();
  const session = connection?.threadSession;
  const shell = connection?.shell;
  const thread =
    shell?.threads.find(({ id }) => id === threadId) ??
    shell?.archivedThreads.find(({ id }) => id === threadId);
  const project = shell?.projects.find(({ id }) => id === thread?.projectId);

  useEffect(() => {
    if (!session) return;
    return session.listTerminals(
      threadId,
      (terminals) => {
        const sorted = [...terminals].sort((first, second) =>
          first.terminalId.localeCompare(second.terminalId, undefined, { numeric: true }),
        );
        setSelectedId((previous) => previous ?? sorted[0]?.terminalId);
        setListing({ session, retryCount, terminals: sorted, hasError: false });
      },
      () => {
        setListing((previous) => ({
          session,
          retryCount,
          terminals: previous?.terminals ?? [],
          hasError: true,
        }));
      },
    );
  }, [retryCount, session, threadId]);

  const terminals = listing?.terminals ?? [];
  const terminal = terminals.find(({ terminalId }) => terminalId === selectedId) ?? terminals[0];
  const currentList =
    listing?.session === session && listing?.retryCount === retryCount ? listing : undefined;
  const activeSession = currentList && !currentList.hasError ? session : undefined;

  async function openTerminal(existing?: TerminalSummary, size?: TerminalGrid | null) {
    if (!activeSession || isChanging) return;
    const worktreePath = existing ? existing.worktreePath : thread?.worktreePath;
    const cwd =
      existing?.cwd ??
      (project
        ? projectScriptCwd({ project: { cwd: project.workspaceRoot }, worktreePath })
        : undefined);
    if (!cwd) return;
    const terminalId =
      existing?.terminalId ??
      nextTerminalId(
        terminals.map((entry) => entry.terminalId),
        randomUUID(),
      );
    setActionError(undefined);
    setIsChanging(true);
    try {
      const opened = await activeSession.openTerminal({
        threadId,
        terminalId,
        cwd,
        ...(worktreePath ? { worktreePath } : {}),
        ...(project
          ? {
              env: projectScriptRuntimeEnv({
                project: { cwd: project.workspaceRoot },
                worktreePath,
              }),
            }
          : {}),
        ...size,
      });
      setSelectedId(opened.terminalId);
    } catch {
      setActionError(existing ? "Could not reopen the terminal." : "Could not open a terminal.");
    } finally {
      setIsChanging(false);
    }
  }

  async function closeTerminal() {
    if (!activeSession || !terminal || isChanging) return;
    setActionError(undefined);
    setIsChanging(true);
    try {
      await activeSession.closeTerminal({
        threadId,
        terminalId: terminal.terminalId,
        deleteHistory: true,
      });
    } catch {
      setActionError("Could not close the terminal.");
    } finally {
      setIsChanging(false);
    }
  }

  return (
    <View style={browserStyles.screen}>
      <View style={styles.controls}>
        <View style={styles.actions}>
          <ThreadActionButton
            label="New terminal"
            disabled={!activeSession || !project || isChanging}
            onPress={() => void openTerminal()}
          />
          {terminal && (
            <ThreadActionButton
              label="Close"
              accessibilityLabel="Close selected terminal"
              disabled={!activeSession || isChanging}
              onPress={() => void closeTerminal()}
            />
          )}
          <View style={[styles.awake, { backgroundColor: colors.card }]}>
            <Text style={[styles.awakeLabel, { color: colors.text }]}>Keep awake</Text>
            <Switch
              trackColor={{ true: colors.accent }}
              accessibilityLabel="Keep screen awake"
              value={keepAwake}
              onValueChange={setKeepAwake}
            />
            {keepAwake && <KeepTerminalAwake />}
          </View>
        </View>
        {terminals.length > 1 && (
          <ScrollView
            horizontal
            style={styles.tabBar}
            contentContainerStyle={styles.tabs}
            keyboardShouldPersistTaps="always"
          >
            {terminals.map((entry) => (
              <ThreadActionButton
                key={entry.terminalId}
                label={getTerminalLabel(entry.terminalId)}
                role="radio"
                checked={entry.terminalId === terminal?.terminalId}
                disabled={isChanging}
                onPress={() => setSelectedId(entry.terminalId)}
              />
            ))}
          </ScrollView>
        )}
        {!session && <ConnectionIndicator status={connection?.status} />}
        {session && !currentList && <ActivityIndicator accessibilityLabel="Loading terminals" />}
        {currentList?.hasError && (
          <View style={styles.actions}>
            <Text accessibilityRole="alert" style={{ color: colors.text }}>
              Could not list terminals.
            </Text>
            <ThreadActionButton
              label="Retry list"
              onPress={() => setRetryCount((count) => count + 1)}
            />
          </View>
        )}
        {actionError && (
          <Text accessibilityRole="alert" style={{ color: colors.text }}>
            {actionError}
          </Text>
        )}
      </View>
      {terminal ? (
        <TerminalSurface
          key={terminal.terminalId}
          threadId={threadId}
          terminal={terminal}
          session={activeSession}
          isChanging={isChanging}
          onReopen={(size) => void openTerminal(terminal, size)}
        />
      ) : activeSession ? (
        <View style={styles.empty}>
          <SymbolView
            name={{ ios: "terminal", android: "terminal" }}
            tintColor={colors.accent}
            size={32}
          />
          <Text style={[styles.emptyTitle, { color: colors.text }]}>
            {project ? "No terminals yet." : "The thread’s workspace is unavailable."}
          </Text>
          {project && (
            <Text style={[styles.project, { color: colors.muted }]}>{project.title}</Text>
          )}
        </View>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  controls: { gap: spacing.sm, paddingHorizontal: spacing.md, paddingBottom: spacing.sm },
  actions: { flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: spacing.sm },
  awake: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    marginLeft: "auto",
    minHeight: 44,
    paddingLeft: spacing.md,
    paddingRight: spacing.sm,
    borderRadius: 24,
  },
  awakeLabel: { fontSize: 14, fontWeight: "500", flexShrink: 1 },
  tabBar: { flexGrow: 0 },
  tabs: { flexDirection: "row", gap: spacing.sm },
  empty: {
    flex: 1,
    justifyContent: "center",
    alignItems: "center",
    padding: spacing.lg,
    gap: spacing.sm,
  },
  emptyTitle: { fontSize: 18, fontWeight: "600", textAlign: "center" },
  project: { fontSize: 15, textAlign: "center" },
});
