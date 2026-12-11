import {
  voiceInputBlocksSubmission,
  type VoiceInputState,
} from "@t3tools/client-runtime/voice-input";
import { SPEECH_PCM_SAMPLE_RATE } from "@t3tools/client-runtime/voice-input/pcm-resampler";
import type { OrchestrationProjectShell, ServerSettings } from "@t3tools/contracts";
import { resolveProjectSettings } from "@t3tools/shared/projectSettings";
import {
  getRecordingPermissionsAsync,
  PermissionStatus,
  requestRecordingPermissionsAsync,
  useAudioStream,
} from "expo-audio";
import * as Haptics from "expo-haptics";
import { SymbolView } from "expo-symbols";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  AppState,
  Linking,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  type TextInputProps,
  View,
} from "react-native";

import { spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";
import { createComposerVoice, type ComposerVoiceSession } from "./composerVoice.ts";

type Selection = { start: number; end: number };
const IDLE: VoiceInputState = { phase: "idle", error: null, errorAction: null };

async function requestMicrophone() {
  const permission = await getRecordingPermissionsAsync();
  if (permission.granted || !permission.canAskAgain) return permission;
  if (Platform.OS === "android" && permission.status === PermissionStatus.UNDETERMINED) {
    const proceed = await new Promise<boolean>((resolve) => {
      Alert.alert(
        "Use the microphone for dictation?",
        "KingsCode sends your recording to the paired computer to transcribe into a message.",
        [
          { text: "Cancel", style: "cancel", onPress: () => resolve(false) },
          { text: "Continue", onPress: () => resolve(true) },
        ],
        { cancelable: true, onDismiss: () => resolve(false) },
      );
    });
    if (!proceed) return permission;
  }
  return requestRecordingPermissionsAsync();
}

/** Tracks the native editor cursor and binds dictation to the focused draft and session. */
export function useComposerVoice(input: {
  readonly session: ComposerVoiceSession | undefined;
  readonly ownerKey: string;
  readonly draft: string;
  readonly setDraft: (text: string) => void;
  readonly project: OrchestrationProjectShell | undefined;
  readonly settings: ServerSettings | undefined;
  readonly disabled: boolean;
}) {
  const { session, ownerKey } = input;
  const currentInput = useRef(input);
  const voice = useRef<ReturnType<typeof createComposerVoice> | null>(null);
  const [snapshot, setSnapshot] = useState<{
    session: ComposerVoiceSession;
    ownerKey: string;
    state: VoiceInputState;
    available: boolean;
    startedAt: number | null;
  }>();
  const [cleanupEnabled, setCleanupEnabled] = useState(false);
  const cursor = useRef<Selection>({ start: 0, end: 0 });
  const [selection, setSelection] = useState<Selection>();
  const level = useRef(0);
  const { stream } = useAudioStream({
    sampleRate: SPEECH_PCM_SAMPLE_RATE,
    channels: 1,
    encoding: "float32",
    onBuffer: (buffer) => voice.current?.onBuffer(buffer.data, buffer.sampleRate),
  });

  useLayoutEffect(() => {
    currentInput.current = input;
  });
  useLayoutEffect(() => {
    if (!session) return;
    const controller = createComposerVoice({
      session,
      stream,
      requestPermission: requestMicrophone,
      project: () => {
        const { project, settings } = currentInput.current;
        return {
          name: project?.title ?? null,
          words: settings
            ? resolveProjectSettings(settings, project?.id ?? null).settings
                .speechProjectCustomWords
            : [],
        };
      },
      readDraft: () => {
        const text = currentInput.current.draft;
        return {
          ownerKey,
          text,
          selection: {
            start: Math.min(cursor.current.start, text.length),
            end: Math.min(cursor.current.end, text.length),
          },
        };
      },
      commitDraft(text, selection) {
        currentInput.current.setDraft(text);
        cursor.current = selection;
        setSelection(selection);
      },
      onState: (state) => {
        if (state.phase === "preparing") setCleanupEnabled(false);
        if (state.phase === "recording") {
          level.current = 0;
        }
        setSnapshot({
          session,
          ownerKey,
          state,
          available: controller.available,
          startedAt: state.phase === "recording" ? Date.now() : null,
        });
      },
      onLevel: (next) => {
        level.current = next;
      },
      onCleanupError: () =>
        Alert.alert("Transcript cleanup failed", "The original transcript was added."),
    });
    voice.current = controller;
    const status = stream.addListener("audioStreamStatus", ({ isStreaming }) => {
      if (!isStreaming && !stream.isStreaming) controller.onStreamStopped();
    });
    const appState = AppState.addEventListener("change", (state) => {
      // iOS goes inactive for its microphone permission prompt.
      if (state === "background") controller.onBackground();
    });
    return () => {
      voice.current = null;
      controller.dispose();
      status.remove();
      appState.remove();
      setSnapshot(undefined);
    };
  }, [session, ownerKey, stream]);

  const current =
    snapshot?.session === session && snapshot?.ownerKey === ownerKey ? snapshot : undefined;
  const state = current?.state ?? IDLE;
  const onSelectionChange: NonNullable<TextInputProps["onSelectionChange"]> = ({ nativeEvent }) => {
    cursor.current = nativeEvent.selection;
    setSelection((pending) =>
      pending?.start === nativeEvent.selection.start && pending.end === nativeEvent.selection.end
        ? undefined
        : pending,
    );
  };

  return {
    state,
    disabled: !session || current?.available === false || input.disabled,
    blocksSubmission: voiceInputBlocksSubmission(state),
    isBlockingSubmission: () => voice.current?.blocksSubmission === true,
    startedAt: current?.startedAt ?? null,
    level,
    cleanupEnabled,
    toggleCleanup() {
      const next = !cleanupEnabled;
      voice.current?.enableCleanup(next);
      setCleanupEnabled(next);
    },
    skipCleanup: () => voice.current?.skipCleanup(),
    press() {
      void voice.current?.toggle();
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light).catch(() => {});
    },
    selection,
    onSelectionChange,
    setSelection(next?: Selection) {
      if (next) cursor.current = next;
      setSelection(next);
    },
  };
}

type ComposerVoice = ReturnType<typeof useComposerVoice>;

/** The composer mic toggles capture and shows a spinner while the machine is working. */
export function ComposerMicButton({ voice }: { readonly voice: ComposerVoice }) {
  const colors = useBrowserColors();
  const recording = voice.state.phase === "recording";
  const busy = voice.blocksSubmission && !recording;
  const disabled = busy || (voice.disabled && !recording);
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={
        recording ? "Stop dictation" : busy ? "Voice input busy" : "Start dictation"
      }
      accessibilityHint={recording || busy ? undefined : "Transcribes on the paired computer"}
      accessibilityState={{ disabled, busy }}
      disabled={disabled}
      onPress={voice.press}
      hitSlop={6}
      style={({ pressed }) => [
        styles.mic,
        { backgroundColor: recording ? withAlpha(colors.danger, 0.14) : colors.raised },
        { opacity: voice.disabled ? 0.4 : pressed ? 0.7 : 1 },
      ]}
    >
      {busy ? (
        <ActivityIndicator size="small" color={colors.muted} />
      ) : (
        <SymbolView
          name={{ ios: recording ? "mic.fill" : "mic", android: recording ? "mic" : "mic_none" }}
          size={17}
          tintColor={recording ? colors.danger : colors.muted}
        />
      )}
    </Pressable>
  );
}

/** Reports recording activity, setup and errors without disturbing the editor's cursor. */
export function ComposerVoiceStatus({ voice }: { readonly voice: ComposerVoice }) {
  const colors = useBrowserColors();
  const { state } = voice;
  if (voice.startedAt !== null) {
    return (
      <View style={styles.status}>
        <RecordingActivity startedAt={voice.startedAt} level={voice.level} />
        <Pressable
          accessibilityRole="checkbox"
          accessibilityState={{ checked: voice.cleanupEnabled }}
          accessibilityLabel="Clean up with AI"
          accessibilityHint="Sends the transcript and nearby draft text to the machine's configured provider"
          onPress={voice.toggleCleanup}
          hitSlop={6}
        >
          <Text
            style={{ color: voice.cleanupEnabled ? colors.accent : colors.muted, fontSize: 13 }}
          >
            {voice.cleanupEnabled ? "AI cleanup on" : "Clean up with AI"}
          </Text>
        </Pressable>
      </View>
    );
  }
  const message =
    state.error ??
    (state.phase === "preparing"
      ? "Preparing voice input…"
      : state.phase === "transcribing"
        ? "Transcribing…"
        : state.phase === "post-processing"
          ? "Cleaning up transcript…"
          : null);
  if (!message) return null;
  return (
    <View style={styles.status}>
      <Text
        accessibilityRole={state.error ? "alert" : undefined}
        accessibilityLiveRegion="polite"
        style={[styles.notice, { color: state.error ? colors.danger : colors.muted }]}
      >
        {message}
      </Text>
      {state.phase === "post-processing" && (
        <Pressable accessibilityRole="button" onPress={voice.skipCleanup} hitSlop={6}>
          <Text style={{ color: colors.accent, fontSize: 13 }}>Skip cleanup</Text>
        </Pressable>
      )}
      {state.errorAction === "settings" && (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Open microphone settings"
          onPress={() => void Linking.openSettings().catch(() => {})}
          hitSlop={6}
        >
          <Text style={{ color: colors.accent, fontSize: 13 }}>Settings</Text>
        </Pressable>
      )}
    </View>
  );
}

function RecordingActivity({
  startedAt,
  level,
}: {
  startedAt: number;
  level: { readonly current: number };
}) {
  const colors = useBrowserColors();
  const [activity, setActivity] = useState({ seconds: 0, level: 0 });
  useEffect(() => {
    const timer = setInterval(() => {
      setActivity({ seconds: Math.floor((Date.now() - startedAt) / 1_000), level: level.current });
    }, 100);
    return () => clearInterval(timer);
  }, [startedAt, level]);
  const elapsed = `${Math.floor(activity.seconds / 60)}:${String(activity.seconds % 60).padStart(2, "0")}`;
  return (
    <View style={styles.activity} accessibilityLabel={`Recording, ${elapsed}`} accessible>
      <SymbolView
        name={{ ios: "waveform", android: "graphic_eq" }}
        size={15}
        tintColor={colors.danger}
      />
      <View style={[styles.meter, { backgroundColor: withAlpha(colors.danger, 0.2) }]}>
        <View
          style={{
            width: `${activity.level * 100}%`,
            height: "100%",
            backgroundColor: colors.danger,
          }}
        />
      </View>
      <Text style={{ color: colors.danger, fontSize: 13, fontVariant: ["tabular-nums"] }}>
        {elapsed}
      </Text>
    </View>
  );
}

const styles = StyleSheet.create({
  mic: { width: 32, height: 32, borderRadius: 16, alignItems: "center", justifyContent: "center" },
  status: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: spacing.sm,
    paddingHorizontal: spacing.sm,
    minHeight: 25,
  },
  activity: { flexDirection: "row", alignItems: "center", gap: spacing.xs },
  notice: { flex: 1, fontSize: 13 },
  meter: { width: 34, height: 4, borderRadius: 2, overflow: "hidden" },
});
