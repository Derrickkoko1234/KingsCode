import { CommandId, type OrchestrationV2ThreadShell } from "@t3tools/contracts";
import {
  CHATGPT_USAGE_LIMIT_CODE,
  CHATGPT_USAGE_URL,
  CHATGPT_WORKSPACE_ADMIN_REQUEST,
  CHATGPT_WORKSPACE_USAGE_LIMIT_CODE,
} from "@t3tools/shared/usageLimits";
import { randomUUID } from "expo-crypto";
import { SymbolView } from "expo-symbols";
import { useEffect, useRef, useState } from "react";
import { Linking, Share, StyleSheet, Text, View } from "react-native";

import { spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";
import { ThreadActionButton } from "./threadActionButton.tsx";
import { buildLimitRecoveryCommand, threadLimitState } from "./threadUsageLimit.ts";
import type { ThreadSession } from "./watchThread.ts";

/** Keeps recovery controls above the composer while the daemon reports a limit pause. */
export function ThreadUsageLimit({
  thread,
  session,
  requestPending,
  focused,
}: {
  readonly thread: OrchestrationV2ThreadShell;
  readonly session: ThreadSession | undefined;
  readonly requestPending: boolean;
  readonly focused: boolean;
}) {
  const colors = useBrowserColors();
  const [now, setNow] = useState(Date.now);
  const [pending, setPending] = useState(false);
  const pendingAction = useRef(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!focused) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 5_000);
    return () => clearInterval(timer);
  }, [focused]);

  const state = threadLimitState(thread, now, requestPending);
  if (state === null) return null;
  const workspaceLimit = thread.lastErrorCode === CHATGPT_WORKSPACE_USAGE_LIMIT_CODE;
  const chatGptLimit = workspaceLimit || thread.lastErrorCode === CHATGPT_USAGE_LIMIT_CODE;

  async function change(action: "resume" | "snooze") {
    if (!session || pendingAction.current) return;
    const checkedAt = Date.now();
    setNow(checkedAt);
    const command = buildLimitRecoveryCommand(
      thread,
      CommandId.make(randomUUID()),
      action,
      checkedAt,
      requestPending,
    );
    if (!command) return;
    pendingAction.current = true;
    setPending(true);
    setError(null);
    try {
      await session.dispatch(command);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "Could not update recovery. Try again.");
    } finally {
      pendingAction.current = false;
      setPending(false);
    }
  }

  function openChatGptUsage() {
    const operation = workspaceLimit
      ? Share.share({ message: CHATGPT_WORKSPACE_ADMIN_REQUEST })
      : Linking.openURL(CHATGPT_USAGE_URL);
    void operation.catch(() =>
      setError(workspaceLimit ? "Could not share the request." : "Could not open ChatGPT usage."),
    );
  }

  return (
    <View
      style={[
        styles.card,
        {
          backgroundColor: withAlpha(colors.action, 0.09),
          borderColor: withAlpha(colors.action, 0.23),
        },
      ]}
    >
      <View style={styles.heading}>
        <SymbolView
          name="gauge.with.dots.needle.50percent"
          size={17}
          tintColor={colors.action}
          style={styles.icon}
        />
        <View style={styles.copy}>
          <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
            {chatGptLimit ? "ChatGPT usage limit reached" : "Paused at usage limit"}
          </Text>
          {workspaceLimit && (
            <Text style={[styles.detail, { color: colors.muted }]}>
              You’ve reached your workspace’s limit for using your ChatGPT plan in other apps.
            </Text>
          )}
          <Text style={[styles.detail, { color: colors.muted }]}>{state.countdown}</Text>
          {!session && state.canSchedule && (
            <Text style={[styles.detail, { color: colors.muted }]}>
              Connect to change recovery.
            </Text>
          )}
        </View>
      </View>
      {(state.canSchedule || chatGptLimit) && (
        <View style={styles.actions}>
          {state.canSchedule && (
            <>
              <ThreadActionButton
                label={
                  state.resumes
                    ? "Cancel auto-resume"
                    : state.resetPassed
                      ? "Resume now"
                      : "Resume at reset"
                }
                disabled={!session || pending}
                onPress={() => void change("resume")}
              />
              <ThreadActionButton
                label={state.snoozed ? "Wake now" : "Snooze until reset"}
                disabled={!session || pending || state.resetPassed}
                onPress={() => void change("snooze")}
              />
            </>
          )}
          {chatGptLimit && (
            <ThreadActionButton
              label={workspaceLimit ? "Share request for admin" : "View ChatGPT usage"}
              disabled={!session}
              onPress={openChatGptUsage}
            />
          )}
        </View>
      )}
      {(pending || error) && (
        <Text
          accessibilityLiveRegion="polite"
          style={[styles.detail, { color: error ? colors.danger : colors.muted }]}
        >
          {error ?? "Saving…"}
        </Text>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  card: {
    marginHorizontal: spacing.lg,
    marginBottom: spacing.sm,
    padding: spacing.md,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 16,
    borderCurve: "continuous",
    gap: spacing.sm,
  },
  heading: { flexDirection: "row", alignItems: "flex-start", gap: spacing.sm },
  icon: { width: 17, height: 17 },
  copy: { flex: 1, gap: spacing.xs },
  title: { fontSize: 15, fontWeight: "600" },
  detail: { fontSize: 13 },
  actions: { flexDirection: "row", flexWrap: "wrap", gap: spacing.sm },
});
