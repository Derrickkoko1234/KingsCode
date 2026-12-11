// The thread's message bar: a rounded Liquid Glass field with circular send and stop buttons,
// laid out like T3 Code's mobile composer.
import { CommandId, MessageId, type ThreadId } from "@t3tools/contracts";
import { randomUUID } from "expo-crypto";
import { GlassView, isLiquidGlassAvailable } from "expo-glass-effect";
import * as Haptics from "expo-haptics";
import { SymbolView, type SFSymbol } from "expo-symbols";
import { useRef, useState, type ReactNode } from "react";
import {
  ActivityIndicator,
  Pressable,
  StyleSheet,
  Text,
  TextInput,
  useColorScheme,
  View,
} from "react-native";

import { spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";
import { buildMessageCommand } from "./threadComposer.ts";
import type { ThreadSession } from "./watchThread.ts";

/** Keeps the draft available across reconnects and dispatches only through a live thread session. */
export function ThreadComposer({
  threadId,
  session,
  running,
  unavailableMessage,
}: {
  readonly threadId: ThreadId;
  readonly session: ThreadSession | undefined;
  readonly running: boolean;
  readonly unavailableMessage: string;
}) {
  const colors = useBrowserColors();
  const [draft, setDraft] = useState("");
  const [isSending, setIsSending] = useState(false);
  const [isStopping, setIsStopping] = useState(false);
  const [error, setError] = useState<string>();
  const sending = useRef(false);
  const stopping = useRef(false);

  async function send(queue: boolean) {
    if (!session || sending.current || stopping.current || !draft.trim()) return;
    const command = buildMessageCommand({
      threadId,
      commandId: CommandId.make(randomUUID()),
      messageId: MessageId.make(randomUUID()),
      text: draft,
      running,
      queue,
    });
    if (!command) return;
    sending.current = true;
    setIsSending(true);
    setError(undefined);
    try {
      await session.dispatch(command);
      setDraft("");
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
      stopping.current = false;
      setIsStopping(false);
    }
  }

  const hasDraft = draft.trim() !== "";
  const sendDisabled = !session || isSending || isStopping || !hasDraft;
  return (
    <View style={styles.container}>
      {(!session || error) && (
        <Text
          accessibilityRole={error ? "alert" : undefined}
          style={[styles.notice, { color: error ? colors.danger : colors.muted }]}
        >
          {error ?? unavailableMessage}
        </Text>
      )}
      <ComposerSurface>
        <TextInput
          accessibilityLabel="Message"
          multiline
          editable={!isSending}
          placeholder={running ? "Steer or queue a follow-up" : "Message"}
          placeholderTextColor={colors.muted}
          value={draft}
          onChangeText={setDraft}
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
              disabled={!session || isStopping}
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
    </View>
  );
}

/** The message field's rounded container: Liquid Glass on iOS 26, a solid card elsewhere. */
export function ComposerSurface({ children }: { readonly children: ReactNode }) {
  const colors = useBrowserColors();
  const colorScheme = useColorScheme() === "dark" ? "dark" : "light";
  return isLiquidGlassAvailable() ? (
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
});
