// The thread's queued follow-ups, its rewind and fork actions, and the provider's prompt
// suggestion. Destructive actions ask first; every command goes through the live session.
import { BottomSheetScrollView, BottomSheetTextInput } from "@gorhom/bottom-sheet";
import {
  consumeRollbackConfirmationOverride,
  registerRollbackConfirmationOverride,
  unwrapRollbackConfirmationError,
  type RollbackConfirmationDetails,
  type RollbackConfirmationOverrides,
} from "@kingscode/client/rollbackConfirmation";
import {
  deriveThreadQueueWorkflowState,
  type QueuedThreadRun,
} from "@t3tools/client-runtime/state/thread-workflows";
import {
  CommandId,
  ThreadId,
  type OrchestrationV2PromptSuggestion,
  type OrchestrationV2ThreadProjection,
  type RunId,
} from "@t3tools/contracts";
import { randomUUID } from "expo-crypto";
import { useRouter } from "expo-router";
import { SymbolView, type SFSymbol } from "expo-symbols";
import { useEffect, useMemo, useRef, useState } from "react";
import { Alert, Pressable, StyleSheet, Text, View } from "react-native";

import { AppBottomSheet } from "./AppBottomSheet.tsx";
import { spacing, useBrowserColors } from "./browserRows.tsx";
import { ThreadActionButton } from "./threadActionButton.tsx";
import {
  buildForkCommand,
  buildQueuedRunEditCommand,
  buildRewindCommand,
  confirmedRollbackOverrides,
  offeredPromptSuggestion,
  queuedRunMove,
  type RewindTarget,
} from "./threadControls.ts";
import type { ThreadSession } from "./watchThread.ts";

function failureMessage(failure: unknown, fallback: string) {
  return failure instanceof Error && failure.message ? failure.message : fallback;
}

function confirmDestructive(title: string, message: string, label: string) {
  return new Promise<boolean>((resolve) => {
    Alert.alert(
      title,
      message,
      [
        { text: "Cancel", style: "cancel", onPress: () => resolve(false) },
        { text: label, style: "destructive", onPress: () => resolve(true) },
      ],
      { cancelable: true, onDismiss: () => resolve(false) },
    );
  });
}

/** Asks whether a rewind also reverts files; a snapshot that is not ready offers only the chat. */
function chooseRewind(canRestoreFiles: boolean) {
  return new Promise<{ readonly restoreFiles: boolean } | null>((resolve) => {
    Alert.alert(
      "Rewind to this message?",
      canRestoreFiles
        ? "This message and later messages will be removed. Only this message’s text returns to the composer. Restoring files also reverts the workspace changes made since."
        : "This message and later messages will be removed. Only this message’s text returns to the composer. Workspace files stay as they are.",
      [
        { text: "Cancel", style: "cancel", onPress: () => resolve(null) },
        {
          text: "Rewind conversation",
          style: canRestoreFiles ? "default" : "destructive",
          onPress: () => resolve({ restoreFiles: false }),
        },
        ...(canRestoreFiles
          ? [
              {
                text: "Rewind and restore files",
                style: "destructive" as const,
                onPress: () => resolve({ restoreFiles: true }),
              },
            ]
          : []),
      ],
      { cancelable: true, onDismiss: () => resolve(null) },
    );
  });
}

function confirmRollbackOverride(details: RollbackConfirmationDetails) {
  const title =
    details.reason === "too_many_deletions"
      ? "Confirm large file deletion"
      : details.reason === "safety_snapshot_aborted"
        ? "Continue without a safety snapshot?"
        : "Confirm file rollback";
  const warning =
    details.warning ??
    (details.reason === "too_many_deletions"
      ? "Rolling back will delete a large number of files from the workspace."
      : details.reason === "safety_snapshot_aborted"
        ? "A safety snapshot could not be created before rolling back workspace files."
        : "Rolling back workspace files needs your confirmation.");
  const paths = details.affectedPaths.slice(0, 8).join("\n");
  const more = details.affectedPaths.length - 8;
  return confirmDestructive(
    title,
    `${warning} Nothing has changed yet.${paths ? `\n\n${paths}` : ""}${more > 0 ? `\n…and ${more} more` : ""}`,
    "Rewind anyway",
  );
}

/**
 * Rewinds to a user message and forks from a reply. A rewind puts the message's text back in
 * the composer through `onRewound`; a fork opens the new thread.
 */
export function useThreadMessageActions({
  environmentId,
  threadId,
  title,
  session,
  onRewound,
}: {
  readonly environmentId: string;
  readonly threadId: ThreadId;
  readonly title: string;
  readonly session: ThreadSession | undefined;
  readonly onRewound: (text: string) => void;
}) {
  const router = useRouter();
  const [isBusy, setIsBusy] = useState(false);
  const busy = useRef(false);

  async function run(action: (session: ThreadSession) => Promise<void>, failureTitle: string) {
    if (!session || busy.current) return;
    busy.current = true;
    setIsBusy(true);
    try {
      await action(session);
    } catch (failure) {
      Alert.alert(
        failureTitle,
        failureMessage(failure, "Try again when the machine is connected."),
      );
    } finally {
      busy.current = false;
      setIsBusy(false);
    }
  }

  async function rewind(target: RewindTarget) {
    if (!session || busy.current) return;
    const choice = await chooseRewind(target.canRestoreFiles);
    if (!choice) return;
    await run(async (live) => {
      let overrides: RollbackConfirmationOverrides = {};
      for (;;) {
        const commandId = CommandId.make(randomUUID());
        const hasOverrides =
          overrides.allowLargeDelete === true || overrides.allowWithoutSafetySnapshot === true;
        // The adapter reads confirmed overrides by command id; a stale entry must not linger.
        if (hasOverrides) registerRollbackConfirmationOverride(commandId, overrides);
        try {
          await live.dispatch(
            buildRewindCommand({ threadId, commandId, target, restoreFiles: choice.restoreFiles }),
          );
          break;
        } catch (failure) {
          const confirmation = unwrapRollbackConfirmationError(failure);
          if (!confirmation) throw failure;
          const next = confirmedRollbackOverrides(confirmation.details, overrides);
          // The daemon asked again for something already confirmed; retrying would loop.
          if (
            next.allowLargeDelete === overrides.allowLargeDelete &&
            next.allowWithoutSafetySnapshot === overrides.allowWithoutSafetySnapshot
          ) {
            throw failure;
          }
          if (!(await confirmRollbackOverride(confirmation.details))) return;
          overrides = next;
        } finally {
          if (hasOverrides) consumeRollbackConfirmationOverride(commandId);
        }
      }
      onRewound(target.text);
    }, "Could not rewind");
  }

  function fork(runId: RunId) {
    void run(async (live) => {
      const targetThreadId = ThreadId.make(randomUUID());
      await live.dispatch(
        buildForkCommand({
          commandId: CommandId.make(randomUUID()),
          sourceThreadId: threadId,
          targetThreadId,
          runId,
          title,
        }),
      );
      router.push({
        pathname: "/thread/[environmentId]/[threadId]",
        params: { environmentId, threadId: targetThreadId },
      });
    }, "Could not fork");
  }

  return {
    isBusy,
    rewind: (target: RewindTarget) => void rewind(target),
    fork,
  };
}

// Dismissed suggestions outlive the composer, as on web. Run ids repeat across machines.
const dismissedSuggestionKeys = new Set<string>();

/** The provider's predicted next prompt while its run is the latest one and not dismissed. */
export function usePromptSuggestion(
  environmentId: string,
  threadId: ThreadId,
  session: ThreadSession | undefined,
  runs: OrchestrationV2ThreadProjection["runs"],
) {
  const [received, setReceived] = useState<{
    readonly session: ThreadSession;
    readonly suggestion: OrchestrationV2PromptSuggestion;
  }>();
  const [, setDismissCount] = useState(0);
  useEffect(() => {
    if (!session) return;
    // The machine sends null while the setting is off, so no separate check is needed here.
    return session.subscribePromptSuggestion(threadId, (suggestion) =>
      setReceived({ session, suggestion }),
    );
  }, [session, threadId]);
  const suggestion = received && received.session === session ? received.suggestion : undefined;
  const text = offeredPromptSuggestion(suggestion, runs);
  if (!suggestion || text === null) return undefined;
  const key = JSON.stringify([environmentId, threadId, suggestion.runId]);
  if (dismissedSuggestionKeys.has(key)) return undefined;
  return {
    text,
    dismiss: () => {
      dismissedSuggestionKeys.add(key);
      setDismissCount((count) => count + 1);
    },
  };
}

/** Lists the thread's queued follow-ups with edit, remove and reorder controls. */
export function ThreadQueue({
  threadId,
  session,
  projection,
}: {
  readonly threadId: ThreadId;
  readonly session: ThreadSession | undefined;
  readonly projection: OrchestrationV2ThreadProjection;
}) {
  const colors = useBrowserColors();
  const queuedRuns = useMemo(
    () => deriveThreadQueueWorkflowState(projection).queuedRuns,
    [projection],
  );
  const [isBusy, setIsBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [editingRunId, setEditingRunId] = useState<RunId>();
  const busy = useRef(false);
  const runIds = queuedRuns.map(({ run }) => run.id);
  const editing = queuedRuns.find(({ run }) => run.id === editingRunId);

  async function run(action: (session: ThreadSession) => Promise<void>, fallback: string) {
    if (!session || busy.current) return false;
    busy.current = true;
    setIsBusy(true);
    setError(undefined);
    try {
      await action(session);
      return true;
    } catch (failure) {
      setError(failureMessage(failure, fallback));
      return false;
    } finally {
      busy.current = false;
      setIsBusy(false);
    }
  }

  function move(index: number, direction: "up" | "down") {
    const target = queuedRunMove(runIds, index, direction);
    if (!target) return;
    void run(
      (live) =>
        live.dispatch({
          type: "queued-run.reorder",
          commandId: CommandId.make(randomUUID()),
          threadId,
          ...target,
        }),
      "Could not reorder the queue.",
    );
  }

  async function remove(queued: QueuedThreadRun) {
    if (
      !(await confirmDestructive(
        "Remove queued message?",
        queued.text.length > 160 ? `${queued.text.slice(0, 160)}…` : queued.text,
        "Remove",
      ))
    )
      return;
    await run(
      (live) =>
        live.dispatch({
          type: "queued-run.cancel",
          commandId: CommandId.make(randomUUID()),
          threadId,
          runId: queued.run.id,
        }),
      "Could not remove the queued message.",
    );
  }

  if (queuedRuns.length === 0 && editingRunId === undefined) return null;
  return (
    <View style={[styles.queue, { backgroundColor: colors.card, borderColor: colors.line }]}>
      <Text style={[styles.queueTitle, { color: colors.muted }]}>Queued · {queuedRuns.length}</Text>
      {error && (
        <Text accessibilityRole="alert" style={[styles.error, { color: colors.danger }]}>
          {error}
        </Text>
      )}
      {queuedRuns.map((queued, index) => {
        const disabled = !session || isBusy;
        return (
          <View key={queued.run.id} style={styles.queuedRow}>
            <View style={styles.queuedText}>
              <Text numberOfLines={2} style={[styles.queuedMessage, { color: colors.text }]}>
                {queued.text}
              </Text>
              {queued.attachments.length > 0 && (
                <Text style={[styles.queuedDetail, { color: colors.muted }]}>
                  {queued.attachments.length === 1
                    ? "1 attachment"
                    : `${queued.attachments.length} attachments`}
                </Text>
              )}
            </View>
            <IconButton
              icon="arrow.up"
              label="Move up"
              disabled={disabled || index === 0}
              onPress={() => move(index, "up")}
            />
            <IconButton
              icon="arrow.down"
              label="Move down"
              disabled={disabled || index === queuedRuns.length - 1}
              onPress={() => move(index, "down")}
            />
            <IconButton
              icon="pencil"
              label="Edit queued message"
              disabled={disabled}
              onPress={() => setEditingRunId(queued.run.id)}
            />
            <IconButton
              icon="trash"
              label="Remove queued message"
              tone="danger"
              disabled={disabled}
              onPress={() => void remove(queued)}
            />
          </View>
        );
      })}
      {editingRunId !== undefined && (
        <QueuedMessageEditor
          key={editingRunId}
          queued={editing}
          isSaving={isBusy}
          onClose={() => setEditingRunId(undefined)}
          onSave={async (text) => {
            if (!editing) return;
            const command = buildQueuedRunEditCommand({
              threadId,
              commandId: CommandId.make(randomUUID()),
              runId: editing.run.id,
              text,
              hasAttachments: editing.attachments.length > 0,
              context: editing.context,
            });
            if (!command) return;
            const saved = await run(
              (live) => live.dispatch(command),
              "Could not save the queued message.",
            );
            if (saved) setEditingRunId(undefined);
          }}
        />
      )}
    </View>
  );
}

/**
 * Edits a queued message's text in a sheet. When the message leaves the queue meanwhile, the
 * text stays on screen to copy, but it can no longer be saved.
 */
function QueuedMessageEditor({
  queued,
  isSaving,
  onClose,
  onSave,
}: {
  readonly queued: QueuedThreadRun | undefined;
  readonly isSaving: boolean;
  readonly onClose: () => void;
  readonly onSave: (text: string) => Promise<void>;
}) {
  const colors = useBrowserColors();
  const [text, setText] = useState(queued?.text ?? "");
  const attachmentCount = queued?.attachments.length ?? 0;
  const canSave = queued !== undefined && !isSaving && (text.trim() !== "" || attachmentCount > 0);
  return (
    <AppBottomSheet onClose={onClose}>
      <BottomSheetScrollView
        contentContainerStyle={styles.sheetContent}
        keyboardShouldPersistTaps="handled"
      >
        <View style={styles.sheetHeader}>
          <ThreadActionButton label="Cancel" onPress={onClose} />
          <Text accessibilityRole="header" style={[styles.sheetTitle, { color: colors.text }]}>
            Edit queued message
          </Text>
          <ThreadActionButton
            label="Save"
            tone="primary"
            disabled={!canSave}
            onPress={() => void onSave(text)}
          />
        </View>
        {queued === undefined ? (
          <Text accessibilityRole="alert" style={{ color: colors.action }}>
            This message already left the queue, so the edit can't be saved.
          </Text>
        ) : attachmentCount > 0 ? (
          <Text style={{ color: colors.muted }}>
            {attachmentCount === 1
              ? "Its attachment stays with the message."
              : `Its ${attachmentCount} attachments stay with the message.`}
          </Text>
        ) : null}
        <BottomSheetTextInput
          accessibilityLabel="Queued message"
          autoFocus
          multiline
          editable={!isSaving}
          value={text}
          onChangeText={setText}
          style={[styles.editor, { color: colors.text, backgroundColor: colors.card }]}
        />
      </BottomSheetScrollView>
    </AppBottomSheet>
  );
}

function IconButton({
  icon,
  label,
  tone = "normal",
  disabled,
  onPress,
}: {
  readonly icon: SFSymbol;
  readonly label: string;
  readonly tone?: "normal" | "danger";
  readonly disabled: boolean;
  readonly onPress: () => void;
}) {
  const colors = useBrowserColors();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      accessibilityState={{ disabled }}
      disabled={disabled}
      hitSlop={4}
      onPress={onPress}
      style={({ pressed }) => [styles.iconButton, { opacity: disabled ? 0.35 : pressed ? 0.6 : 1 }]}
    >
      <SymbolView
        name={icon}
        size={15}
        tintColor={tone === "danger" ? colors.danger : colors.accent}
      />
    </Pressable>
  );
}

const styles = StyleSheet.create({
  queue: {
    marginHorizontal: spacing.md,
    marginTop: spacing.xs,
    paddingHorizontal: spacing.md,
    paddingVertical: spacing.sm,
    borderRadius: 16,
    borderCurve: "continuous",
    borderWidth: StyleSheet.hairlineWidth,
    gap: spacing.xs,
  },
  queueTitle: { fontSize: 12, fontWeight: "600", textTransform: "uppercase" },
  error: { fontSize: 13 },
  queuedRow: { flexDirection: "row", alignItems: "center", gap: 2 },
  queuedText: { flex: 1, gap: 2, paddingRight: spacing.xs },
  queuedMessage: { fontSize: 14, lineHeight: 19 },
  queuedDetail: { fontSize: 12 },
  iconButton: { width: 36, height: 36, alignItems: "center", justifyContent: "center" },
  sheetContent: { paddingBottom: spacing.lg, paddingHorizontal: spacing.lg, gap: spacing.md },
  sheetHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingTop: spacing.md,
    gap: spacing.sm,
  },
  sheetTitle: { flex: 1, textAlign: "center", fontSize: 17, fontWeight: "600" },
  editor: {
    minHeight: 154,
    maxHeight: 260,
    fontSize: 16,
    lineHeight: 22,
    padding: spacing.md,
    borderRadius: 14,
    borderCurve: "continuous",
    textAlignVertical: "top",
  },
});
