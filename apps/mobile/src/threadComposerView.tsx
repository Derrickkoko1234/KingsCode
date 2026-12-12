// The thread's message bar: a rounded Liquid Glass field with circular send and stop buttons,
// laid out like T3 Code's mobile composer.
import type { ComposerSlashMenuItem } from "@t3tools/client-runtime/composer-slash-commands";
import { resolveProvidersForCwd } from "@t3tools/client-runtime/providerSkills";
import {
  CommandId,
  DEFAULT_CLIENT_SETTINGS,
  isProviderWorkspaceSnapshotCurrent,
  isProviderWorkspaceSnapshotPending,
  MessageId,
  type ModelSelection,
  type OrchestrationProjectShell,
  type RunId,
  type ThreadId,
} from "@t3tools/contracts";
import { draftModelPickMatchesThread } from "@t3tools/shared/model";
import { randomUUID } from "expo-crypto";
import { GlassView, isLiquidGlassAvailable } from "expo-glass-effect";
import * as Haptics from "expo-haptics";
import { useRouter } from "expo-router";
import { SymbolView, type SFSymbol } from "expo-symbols";
import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  ActivityIndicator,
  Alert,
  Keyboard,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  type TextInputInstance,
  useColorScheme,
  View,
} from "react-native";

import { spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";
import {
  AttachmentButton,
  AttachmentStrip,
  uploadComposerAttachments,
  useComposerAttachments,
} from "./composerAttachmentsView.tsx";
import { EffortPickerSheet, ModelPickerSheet } from "./ComposerModelPicker.tsx";
import { DictationButton } from "./DictationButton.tsx";
import { textInputShortcut, type ComposerActions } from "./keyboardShortcuts.ts";
import { ComposerShortcuts } from "./keyboardShortcutsView.tsx";
import { useMobileEnvironments } from "./mobileEnvironments.tsx";
import { findReasoningOption, selectableProviders, selectedOptionValue } from "./newThread.ts";
import { buildMessageCommand } from "./threadComposer.ts";
import {
  applyComposerSlashItem,
  findComposerSlashItems,
  leadingSlashTrigger,
} from "./threadComposerSlash.ts";
import { forceStopOutcomeNotice } from "./threadControls.ts";
import { buildThreadModelSelectionCommand } from "./threadModelSelection.ts";
import { useComposerConfig } from "./useComposerConfig.ts";
import type { ThreadSession } from "./watchThread.ts";

// Unsent text per thread. Crossing the split-view width (rotating an iPad mini, resizing in
// multitasking) remounts the thread screen, so the draft has to outlive the component.
const unsentDraftsByThreadId = new Map<string, string>();
// Rewound messages already put in a draft, so a remount does not append one twice.
const appliedRestoredDrafts = new WeakSet<object>();

/** Keeps the draft available across reconnects and dispatches only through a live thread session. */
export function ThreadComposer({
  environmentId,
  threadId,
  session,
  running,
  modelSelection,
  project,
  cwd,
  canCompact,
  unavailableMessage,
  activeRunId,
  promptSuggestion,
  restoredDraft,
}: {
  readonly environmentId: string;
  readonly threadId: ThreadId;
  readonly session: ThreadSession | undefined;
  readonly running: boolean;
  readonly modelSelection: ModelSelection;
  readonly project: OrchestrationProjectShell | undefined;
  readonly cwd: string | undefined;
  readonly canCompact: boolean;
  readonly unavailableMessage: string;
  /** The run a Stop targets, so a later Force stop cannot hit a newer run. */
  readonly activeRunId?: RunId;
  readonly promptSuggestion?: { readonly text: string; readonly dismiss: () => void };
  /** A rewound message's text, appended to the draft once per object. */
  readonly restoredDraft?: { readonly text: string };
}) {
  const colors = useBrowserColors();
  const router = useRouter();
  const { prepareAgentRun } = useMobileEnvironments();
  const [draft, setDraft] = useState(() => unsentDraftsByThreadId.get(threadId) ?? "");
  useEffect(() => {
    if (draft === "") unsentDraftsByThreadId.delete(threadId);
    else unsentDraftsByThreadId.set(threadId, draft);
  }, [draft, threadId]);
  useEffect(() => {
    if (!restoredDraft || appliedRestoredDrafts.has(restoredDraft)) return;
    appliedRestoredDrafts.add(restoredDraft);
    // Like web, a rewind adds the message below any text already in the draft.
    setDraft((current) =>
      current.trim() === "" ? restoredDraft.text : `${current}\n\n${restoredDraft.text}`,
    );
  }, [restoredDraft]);
  // The run a Stop was sent for; Force stop is offered while that run keeps going.
  const [stopRequestedRunId, setStopRequestedRunId] = useState<RunId>();
  const [isForceStopping, setIsForceStopping] = useState(false);
  const [dictating, setDictating] = useState(false);
  const [isSending, setIsSending] = useState(false);
  const [isStopping, setIsStopping] = useState(false);
  const [isSavingModel, setIsSavingModel] = useState(false);
  const [error, setError] = useState<string>();
  const [modelPick, setModelPick] = useState<ModelSelection>();
  const [picker, setPicker] = useState<"model" | "effort">();
  const [isSlashOpen, setIsSlashOpen] = useState(false);
  const [slashSelection, setSlashSelection] = useState<{ start: number; end: number }>();
  const [isRefreshingCommands, setIsRefreshingCommands] = useState(false);
  const sending = useRef(false);
  const stopping = useRef(false);
  const savingModel = useRef(false);
  const messageInput = useRef<TextInputInstance>(null);
  const config = useComposerConfig(session);
  const selection = modelPick ?? modelSelection;
  const providers = resolveProvidersForCwd(config?.providers ?? [], cwd);
  const provider = providers.find(({ instanceId }) => instanceId === selection.instanceId);
  const model = provider?.models.find(({ slug }) => slug === selection.model);
  const effort = findReasoningOption(provider, selection.model);
  const effortValue = effort ? selectedOptionValue(selection, effort) : undefined;
  const fileLimit = config?.environment.capabilities.fileAttachments?.maxUploadBytes;
  const attachmentOptions = { maxFileAttachmentBytes: fileLimit };
  const attachments = useComposerAttachments(attachmentOptions);
  const slashTrigger = leadingSlashTrigger(draft);
  const workspaceSnapshot = provider?.workspaceSnapshots?.find((snapshot) => snapshot.cwd === cwd);
  const shouldRefreshCommands =
    !workspaceSnapshot ||
    isProviderWorkspaceSnapshotPending(workspaceSnapshot) ||
    !isProviderWorkspaceSnapshotCurrent(workspaceSnapshot, Date.now());
  const providerInstanceId = provider?.instanceId;

  useEffect(() => {
    if (!modelPick || !draftModelPickMatchesThread(modelPick, modelSelection)) return;
    setModelPick(undefined);
  }, [modelPick, modelSelection]);

  useEffect(() => {
    if (!isSlashOpen || !session || !cwd || !providerInstanceId || !shouldRefreshCommands) return;
    let isCurrent = true;
    setIsRefreshingCommands(true);
    void session
      .refreshComposerProviders({ instanceId: providerInstanceId, cwd })
      .catch(() => {
        // The machine catalog remains available if the workspace scan fails.
      })
      .finally(() => {
        if (isCurrent) setIsRefreshingCommands(false);
      });
    return () => {
      isCurrent = false;
    };
  }, [isSlashOpen, session, cwd, providerInstanceId, shouldRefreshCommands]);

  function changeDraft(text: string) {
    const nextTrigger = leadingSlashTrigger(text);
    if (nextTrigger?.query !== slashTrigger?.query) {
      setIsSlashOpen(Boolean(nextTrigger && session));
    } else if (
      nextTrigger &&
      text.slice(nextTrigger.rangeEnd) !== draft.slice(nextTrigger.rangeEnd)
    ) {
      setIsSlashOpen(false);
    }
    setSlashSelection(undefined);
    setDraft(text);
  }

  function openPicker(next: "model" | "effort") {
    setIsSlashOpen(false);
    Keyboard.dismiss();
    setPicker(next);
  }

  function selectSlashItem(item: ComposerSlashMenuItem) {
    const next = applyComposerSlashItem(draft, item);
    setDraft(next.text);
    setIsSlashOpen(false);
    if (item.type === "slash-command") {
      openPicker("model");
      return;
    }
    setSlashSelection({ start: next.cursor, end: next.cursor });
    messageInput.current?.focus();
  }

  async function selectModel(next: ModelSelection) {
    if (!session || savingModel.current || sending.current) return;
    setError(undefined);
    setModelPick(next);
    const command = buildThreadModelSelectionCommand({
      threadId,
      commandId: CommandId.make(randomUUID()),
      currentSelection: modelSelection,
      nextSelection: next,
    });
    if (!command) return;
    savingModel.current = true;
    setIsSavingModel(true);
    try {
      const startAgentRun = prepareAgentRun(environmentId, threadId);
      await session.dispatch(command);
      startAgentRun();
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : "Could not change the model.");
    } finally {
      savingModel.current = false;
      setIsSavingModel(false);
    }
  }

  async function send(queue: boolean) {
    if (
      !session ||
      sending.current ||
      stopping.current ||
      savingModel.current ||
      attachments.isPicking ||
      dictating ||
      !hasDraft
    )
      return;
    sending.current = true;
    setIsSending(true);
    setIsSlashOpen(false);
    setError(undefined);
    try {
      const uploaded = await uploadComposerAttachments(
        session,
        attachments.files,
        attachmentOptions,
      );
      const command = buildMessageCommand({
        threadId,
        commandId: CommandId.make(randomUUID()),
        messageId: MessageId.make(randomUUID()),
        text: draft,
        attachments: uploaded.attachments,
        modelSelection: selection,
        running,
        queue,
      });
      if (!command) {
        await uploaded.discard();
        return;
      }
      await session.dispatch(command);
      setDraft("");
      attachments.clear();
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : "Could not send the message.");
    } finally {
      sending.current = false;
      setIsSending(false);
    }
  }

  async function stop() {
    if (!session || !running || stopping.current) return;
    stopping.current = true;
    setIsStopping(true);
    setError(undefined);
    try {
      await session.dispatch({
        type: "thread.stop",
        commandId: CommandId.make(randomUUID()),
        threadId,
      });
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : "Could not stop the run.");
    } finally {
      setStopRequestedRunId(activeRunId);
      stopping.current = false;
      setIsStopping(false);
    }
  }

  function forceStop() {
    if (!session || !stopRequestedRunId || stopping.current) return;
    Alert.alert(
      "Force stop the agent?",
      "This kills the agent's processes and ends the turn as interrupted. Work the agent has not saved is lost.",
      [
        { text: "Cancel", style: "cancel" },
        {
          text: "Force stop",
          style: "destructive",
          onPress: () => {
            if (stopping.current) return;
            stopping.current = true;
            setIsForceStopping(true);
            setError(undefined);
            void session
              .forceStopThread({ threadId, runId: stopRequestedRunId })
              .then(
                (result) => {
                  setStopRequestedRunId(undefined);
                  setError(forceStopOutcomeNotice(result));
                },
                (failure: unknown) =>
                  setError(
                    failure instanceof Error ? failure.message : "Could not force stop the agent.",
                  ),
              )
              .finally(() => {
                stopping.current = false;
                setIsForceStopping(false);
              });
          },
        },
      ],
    );
  }

  const hasDraft = draft.trim() !== "" || attachments.files.length > 0;
  const sendDisabled =
    dictating ||
    !session ||
    isSending ||
    isStopping ||
    isForceStopping ||
    isSavingModel ||
    attachments.isPicking ||
    !hasDraft;
  const pickerDisabled = !session || isSending || isSavingModel;
  const notice = error ?? attachments.error;
  // Offered only after a Stop the run has not answered, and where the machine supports it.
  const showForceStop =
    running &&
    config?.environment.capabilities.threadForceStop === true &&
    stopRequestedRunId !== undefined &&
    !isStopping &&
    stopRequestedRunId === activeRunId;
  const suggestion =
    !running && !dictating && draft === "" && attachments.files.length === 0
      ? promptSuggestion
      : undefined;
  const effortLabel = effort?.options.find(({ id }) => id === effortValue)?.label ?? effort?.label;
  const slashItems = isSlashOpen
    ? findComposerSlashItems({
        provider,
        cwd,
        showSkills: DEFAULT_CLIENT_SETTINGS.showSkillsInSlashMenu,
        canCompact:
          canCompact &&
          attachments.files.length === 0 &&
          draft.slice(slashTrigger?.rangeEnd ?? 0).trim() === "",
        query: slashTrigger?.query ?? "",
      })
    : [];
  return (
    <View style={styles.container}>
      {(!session || notice) && (
        <Text
          accessibilityRole={notice ? "alert" : undefined}
          style={[styles.notice, { color: notice ? colors.danger : colors.muted }]}
        >
          {notice ?? unavailableMessage}
        </Text>
      )}
      {isSlashOpen && (
        <ScrollView
          keyboardShouldPersistTaps="handled"
          style={[styles.slashMenu, { backgroundColor: colors.card, borderColor: colors.line }]}
        >
          {slashItems.map((item) => (
            <Pressable
              key={item.id}
              accessibilityRole="button"
              onPress={() => selectSlashItem(item)}
              style={({ pressed }) => [
                styles.slashRow,
                { backgroundColor: pressed ? colors.raised : colors.card },
              ]}
            >
              <SymbolView
                name={
                  item.type === "skill"
                    ? "sparkles"
                    : item.type === "slash-command"
                      ? "cpu"
                      : "terminal"
                }
                size={16}
                tintColor={colors.accent}
              />
              <View style={styles.slashText}>
                <Text style={[styles.slashTitle, { color: colors.text }]}>{item.label}</Text>
                {item.description !== "" && (
                  <Text
                    numberOfLines={2}
                    style={[styles.slashDescription, { color: colors.muted }]}
                  >
                    {item.description}
                  </Text>
                )}
              </View>
            </Pressable>
          ))}
          {slashItems.length === 0 && (
            <Text style={[styles.slashEmpty, { color: colors.muted }]}>
              {isRefreshingCommands && shouldRefreshCommands
                ? "Loading commands and skills…"
                : "No matches."}
            </Text>
          )}
        </ScrollView>
      )}
      {suggestion && (
        <View
          style={[styles.suggestion, { backgroundColor: colors.card, borderColor: colors.line }]}
        >
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Use suggested prompt: ${suggestion.text}`}
            accessibilityState={{ disabled: !session }}
            disabled={!session}
            onPress={() => {
              setDraft(suggestion.text);
              messageInput.current?.focus();
            }}
            style={({ pressed }) => [styles.suggestionUse, pressed && styles.pressed]}
          >
            <SymbolView name="sparkles" size={14} tintColor={colors.accent} />
            <Text numberOfLines={2} style={[styles.suggestionText, { color: colors.text }]}>
              {suggestion.text}
            </Text>
          </Pressable>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Dismiss suggested prompt"
            hitSlop={6}
            onPress={suggestion.dismiss}
            style={({ pressed }) => [styles.suggestionDismiss, pressed && styles.pressed]}
          >
            <SymbolView name="xmark" size={12} weight="semibold" tintColor={colors.muted} />
          </Pressable>
        </View>
      )}
      {showForceStop && (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Force stop"
          accessibilityHint="Kills the agent when Stop has not ended the turn"
          accessibilityState={{ disabled: isForceStopping, busy: isForceStopping }}
          disabled={isForceStopping}
          onPress={forceStop}
          style={({ pressed }) => [
            styles.queue,
            {
              backgroundColor: withAlpha(colors.danger, 0.14),
              opacity: pressed ? 0.7 : 1,
            },
          ]}
        >
          {isForceStopping ? (
            <ActivityIndicator size="small" color={colors.danger} />
          ) : (
            <Text style={[styles.queueLabel, { color: colors.danger }]}>Force stop</Text>
          )}
        </Pressable>
      )}
      <AttachmentStrip
        files={attachments.files}
        disabled={isSending}
        onRemove={attachments.remove}
      />
      <View style={styles.toolbar}>
        <AttachmentButton
          disabled={!session || !config || isSending}
          isPicking={attachments.isPicking}
          onPick={(source) => {
            setIsSlashOpen(false);
            void attachments.pick(source);
          }}
        />
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Slash commands and skills"
          accessibilityState={{ expanded: isSlashOpen, disabled: !session || isSending }}
          disabled={!session || isSending}
          hitSlop={4}
          onPress={() => {
            if (!isSlashOpen) {
              if (draft === "") setDraft("/");
              messageInput.current?.focus();
            }
            setIsSlashOpen(!isSlashOpen);
          }}
          style={({ pressed }) => [
            styles.slashButton,
            { backgroundColor: isSlashOpen ? withAlpha(colors.accent, 0.14) : "transparent" },
            pressed && styles.pressed,
          ]}
        >
          <SymbolView
            name="terminal"
            size={17}
            tintColor={isSlashOpen ? colors.accent : colors.muted}
          />
        </Pressable>
        <DictationButton
          disabled={!session || isSending || attachments.isPicking || Boolean(picker)}
          setDraft={setDraft}
          setError={setError}
          setDictating={setDictating}
        />
        <View style={[styles.modelControl, { backgroundColor: colors.raised }]}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Model: ${model?.name ?? selection.model}`}
            accessibilityHint={
              selection.instanceId !== modelSelection.instanceId
                ? "Applies to the next message"
                : undefined
            }
            accessibilityState={{ disabled: pickerDisabled, busy: isSavingModel }}
            disabled={pickerDisabled}
            onPress={() => openPicker("model")}
            style={({ pressed }) => [styles.modelButton, pressed && styles.pressed]}
          >
            <SymbolView name="cpu" size={15} tintColor={colors.accent} />
            <Text numberOfLines={1} style={[styles.modelLabel, { color: colors.text }]}>
              {model?.shortName ?? model?.name ?? selection.model}
            </Text>
            {!effortLabel && <SymbolView name="chevron.down" size={10} tintColor={colors.muted} />}
          </Pressable>
          {effortLabel && (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={`${effort?.label ?? "Effort"}: ${effortLabel}`}
              accessibilityState={{ disabled: pickerDisabled }}
              disabled={pickerDisabled}
              onPress={() => openPicker("effort")}
              style={({ pressed }) => [
                styles.effortButton,
                { borderLeftColor: colors.line },
                pressed && styles.pressed,
              ]}
            >
              <Text numberOfLines={1} style={[styles.modelLabel, { color: colors.muted }]}>
                {effortLabel}
              </Text>
              <SymbolView name="chevron.down" size={10} tintColor={colors.muted} />
            </Pressable>
          )}
        </View>
      </View>
      <ComposerSurface
        actions={
          picker || isSending || attachments.isPicking
            ? {}
            : {
                send: sendDisabled ? undefined : () => void send(false),
                queue: running && !sendDisabled ? () => void send(true) : undefined,
                newThread: () =>
                  router.navigate({
                    pathname: "/new-thread",
                    params: { environmentId, projectId: project?.id },
                  }),
                dismiss: () => setIsSlashOpen(false),
              }
        }
      >
        <TextInput
          ref={messageInput}
          accessibilityLabel="Message"
          multiline
          editable={!isSending}
          placeholder={running ? "Steer or queue a follow-up" : "Message"}
          placeholderTextColor={colors.muted}
          value={draft}
          onChangeText={changeDraft}
          onKeyPress={({ nativeEvent }) => {
            if (textInputShortcut(nativeEvent.key) === "dismiss") setIsSlashOpen(false);
          }}
          selection={slashSelection}
          onSelectionChange={({ nativeEvent: { selection: current } }) => {
            if (current.start === slashSelection?.start && current.end === slashSelection.end) {
              setSlashSelection(undefined);
            }
          }}
          style={[styles.input, { color: colors.text }]}
        />
        <View style={styles.actions}>
          {running && hasDraft && (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Queue follow-up"
              accessibilityHint="Sends after the current run finishes"
              disabled={sendDisabled}
              onPress={() => void send(true)}
              style={({ pressed }) => [
                styles.queue,
                {
                  backgroundColor: withAlpha(colors.accent, 0.14),
                  opacity: sendDisabled ? 0.4 : pressed ? 0.7 : 1,
                },
              ]}
            >
              <Text style={[styles.queueLabel, { color: colors.accent }]}>Queue</Text>
            </Pressable>
          )}
          {running && (
            <CircleButton
              icon="stop.fill"
              accessibilityLabel="Stop run"
              color={colors.danger}
              disabled={!session || isStopping || isForceStopping}
              isLoading={isStopping}
              onPress={() => void stop()}
            />
          )}
          {(!running || hasDraft) && (
            <CircleButton
              icon="arrow.up"
              accessibilityLabel={running ? "Send follow-up to steer the run" : "Send message"}
              color={colors.accent}
              disabled={sendDisabled}
              isLoading={isSending}
              onPress={() => void send(false)}
            />
          )}
        </View>
      </ComposerSurface>
      {picker === "model" && (
        <ModelPickerSheet
          providers={
            config && project
              ? resolveProvidersForCwd(selectableProviders(config, project), cwd)
              : providers
          }
          selection={selection}
          onSelect={(next) => void selectModel(next)}
          onClose={() => setPicker(undefined)}
        />
      )}
      {picker === "effort" && (
        <EffortPickerSheet
          provider={provider}
          selection={selection}
          onSelect={(next) => void selectModel(next)}
          onClose={() => setPicker(undefined)}
        />
      )}
    </View>
  );
}

/** The message field's rounded container: Liquid Glass on iOS 26, a solid card elsewhere. */
export function ComposerSurface({
  children,
  actions,
}: {
  readonly children: ReactNode;
  readonly actions: ComposerActions;
}) {
  const colors = useBrowserColors();
  const colorScheme = useColorScheme() === "dark" ? "dark" : "light";
  const surface = isLiquidGlassAvailable() ? (
    <GlassView colorScheme={colorScheme} style={styles.surface}>
      {children}
    </GlassView>
  ) : (
    <View
      style={[
        styles.surface,
        {
          backgroundColor: colors.card,
          borderColor: colors.line,
          borderWidth: StyleSheet.hairlineWidth,
        },
      ]}
    >
      {children}
    </View>
  );
  return <ComposerShortcuts actions={actions}>{surface}</ComposerShortcuts>;
}

/** A round icon button for the message field, such as send (↑) or stop. */
export function CircleButton({
  icon,
  accessibilityLabel,
  color,
  disabled,
  isLoading,
  onPress,
}: {
  readonly icon: SFSymbol;
  readonly accessibilityLabel: string;
  readonly color: string;
  readonly disabled: boolean;
  readonly isLoading: boolean;
  readonly onPress: () => void;
}) {
  const colors = useBrowserColors();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel}
      accessibilityState={{ disabled, busy: isLoading }}
      disabled={disabled}
      onPress={onPress}
      hitSlop={6}
      style={({ pressed }) => [
        styles.circle,
        { backgroundColor: disabled && !isLoading ? withAlpha(colors.muted, 0.25) : color },
        pressed && { opacity: 0.7 },
      ]}
    >
      {isLoading ? (
        <ActivityIndicator size="small" color="#ffffff" />
      ) : (
        <SymbolView name={icon} size={15} weight="bold" tintColor="#ffffff" />
      )}
    </Pressable>
  );
}

const CIRCLE_SIZE = 32;

const styles = StyleSheet.create({
  container: {
    paddingHorizontal: spacing.md,
    paddingTop: spacing.xs,
    paddingBottom: spacing.sm,
    gap: spacing.xs,
  },
  notice: { fontSize: 13, paddingHorizontal: spacing.sm },
  toolbar: { minHeight: 44, flexDirection: "row", alignItems: "center", gap: spacing.xs },
  slashButton: {
    width: 36,
    height: 36,
    borderRadius: 18,
    alignItems: "center",
    justifyContent: "center",
  },
  modelControl: {
    flexDirection: "row",
    marginLeft: "auto",
    flexShrink: 1,
    borderRadius: 18,
    borderCurve: "continuous",
    overflow: "hidden",
  },
  modelButton: {
    minHeight: 36,
    flexShrink: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.xs,
    paddingHorizontal: spacing.md,
  },
  effortButton: {
    minHeight: 36,
    maxWidth: 126,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.xs,
    paddingHorizontal: spacing.sm,
    borderLeftWidth: StyleSheet.hairlineWidth,
  },
  modelLabel: { fontSize: 13, fontWeight: "600", flexShrink: 1 },
  pressed: { opacity: 0.62 },
  slashMenu: {
    maxHeight: 212,
    borderRadius: 16,
    borderCurve: "continuous",
    borderWidth: StyleSheet.hairlineWidth,
  },
  slashRow: {
    minHeight: 46,
    paddingVertical: spacing.sm,
    paddingHorizontal: spacing.md,
    alignItems: "center",
    flexDirection: "row",
    gap: spacing.md,
  },
  slashText: { flex: 1 },
  slashTitle: { fontSize: 15, fontWeight: "600" },
  slashDescription: { fontSize: 13 },
  slashEmpty: { padding: spacing.md, fontSize: 14 },
  surface: {
    flexDirection: "row",
    alignItems: "flex-end",
    borderRadius: 24,
    borderCurve: "continuous",
    overflow: "hidden",
    paddingLeft: spacing.lg,
    paddingRight: 6,
    paddingVertical: 6,
    gap: spacing.sm,
  },
  input: {
    flex: 1,
    minHeight: CIRCLE_SIZE,
    maxHeight: 140,
    paddingTop: 7,
    paddingBottom: 7,
    fontSize: 16,
    lineHeight: 21,
  },
  actions: { flexDirection: "row", alignItems: "center", gap: 6 },
  circle: {
    width: CIRCLE_SIZE,
    height: CIRCLE_SIZE,
    borderRadius: CIRCLE_SIZE / 2,
    alignItems: "center",
    justifyContent: "center",
  },
  queue: {
    height: CIRCLE_SIZE,
    borderRadius: CIRCLE_SIZE / 2,
    paddingHorizontal: spacing.md,
    justifyContent: "center",
  },
  queueLabel: { fontSize: 14, fontWeight: "600" },
  suggestion: {
    flexDirection: "row",
    alignItems: "center",
    borderRadius: 16,
    borderCurve: "continuous",
    borderWidth: StyleSheet.hairlineWidth,
    paddingLeft: spacing.md,
  },
  suggestionUse: {
    flex: 1,
    minHeight: 44,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    paddingVertical: spacing.xs,
  },
  suggestionText: { flex: 1, fontSize: 14, lineHeight: 19 },
  suggestionDismiss: { width: 44, height: 44, alignItems: "center", justifyContent: "center" },
});
