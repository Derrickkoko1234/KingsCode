import { CommandId, MessageId, type ThreadId } from "@t3tools/contracts";
import { randomUUID } from "expo-crypto";
import { useRef, useState } from "react";
import { ActivityIndicator, StyleSheet, Text, TextInput, View } from "react-native";

import { useBrowserColors } from "./browserRows.tsx";
import { ThreadActionButton } from "./threadActionButton.tsx";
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

  const sendDisabled = !session || isSending || isStopping || !draft.trim();
  return (
    <View style={[styles.composer, { borderColor: colors.line }]}>
      {!session && <Text style={{ color: colors.muted }}>{unavailableMessage}</Text>}
      {error && (
        <Text accessibilityRole="alert" style={{ color: colors.action }}>
          {error}
        </Text>
      )}
      <TextInput
        accessibilityLabel="Message"
        multiline
        editable={!isSending}
        placeholder={running ? "Write a follow-up…" : "Write a message…"}
        placeholderTextColor={colors.muted}
        value={draft}
        onChangeText={setDraft}
        style={[styles.input, { borderColor: colors.line, color: colors.text }]}
      />
      <View style={styles.actions}>
        {(isSending || isStopping) && (
          <ActivityIndicator accessibilityLabel={isSending ? "Sending message" : "Stopping run"} />
        )}
        {running && (
          <>
            <ThreadActionButton
              label="Stop"
              accessibilityLabel="Stop run"
              disabled={!session || isStopping}
              onPress={() => void stop()}
            />
            <ThreadActionButton
              label="Queue"
              accessibilityLabel="Queue follow-up"
              disabled={sendDisabled}
              onPress={() => void send(true)}
            />
          </>
        )}
        <ThreadActionButton
          label={running ? "Steer" : "Send"}
          accessibilityLabel={running ? "Send follow-up to steer the run" : "Send message"}
          disabled={sendDisabled}
          onPress={() => void send(false)}
        />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  composer: {
    borderTopWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 16,
    paddingVertical: 8,
    gap: 8,
  },
  input: {
    borderWidth: 1,
    borderRadius: 8,
    minHeight: 48,
    maxHeight: 120,
    padding: 10,
    fontSize: 16,
    textAlignVertical: "top",
  },
  actions: {
    flexDirection: "row",
    flexWrap: "wrap",
    justifyContent: "flex-end",
    alignItems: "center",
    gap: 8,
  },
});
