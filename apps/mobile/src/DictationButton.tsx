import { requireOptionalNativeModule } from "expo";
import { useIsFocused } from "expo-router";
import { SymbolView } from "expo-symbols";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type SetStateAction,
} from "react";
import { ActivityIndicator, AppState, Platform, Pressable } from "react-native";

import { useBrowserColors } from "./browserRows.tsx";
import { appendDictation, dictationError } from "./dictation.ts";

// Android's native on-device recognizer is selected by this module from API 33.
// An older dev client without the module can still compose and send text.
const speech =
  Platform.OS === "android" && Platform.Version < 33
    ? null
    : requireOptionalNativeModule<
        typeof import("expo-speech-recognition").ExpoSpeechRecognitionModule
      >("ExpoSpeechRecognition");

// The recognizer is process-wide. Only one composer may own its callbacks.
let owner: symbol | undefined;

export function DictationButton({
  disabled,
  setDraft,
  setError,
  setDictating,
}: {
  disabled: boolean;
  setDraft: Dispatch<SetStateAction<string>>;
  setError: (message: string | undefined) => void;
  setDictating: (active: boolean) => void;
}) {
  const colors = useBrowserColors();
  const focused = useIsFocused();
  const active = useRef<symbol | undefined>(undefined);
  const [phase, setPhase] = useState<"idle" | "starting" | "listening" | "stopping">("idle");

  const finish = useCallback(() => {
    if (!active.current) return;
    if (owner === active.current) owner = undefined;
    active.current = undefined;
    setPhase("idle");
    setDictating(false);
  }, [setDictating]);

  // Do not strand the composer if the OS stops delivering recognizer callbacks.
  useEffect(() => {
    if (phase !== "stopping" && phase !== "listening") return;
    const token = active.current;
    const timeout = setTimeout(
      () => {
        if (!token || active.current !== token) return;
        finish();
        speech?.abort();
        setError(dictationError("speech-timeout"));
      },
      phase === "stopping" ? 8000 : 65000,
    );
    return () => clearTimeout(timeout);
  }, [phase, finish, setError]);

  useEffect(() => {
    if (!speech || !focused || disabled) return;
    const native = speech;
    const events = [
      native.addListener("result", ({ isFinal, results }) => {
        if (!active.current || !isFinal) return;
        const text = results[0]?.transcript ?? "";
        if (text.trim()) setDraft((draft) => appendDictation(draft, text));
        else setError(dictationError("no-speech"));
        finish();
      }),
      native.addListener("error", ({ error }) => {
        if (!active.current) return;
        if (error !== "aborted") setError(dictationError(error));
        finish();
      }),
      native.addListener("end", finish),
      AppState.addEventListener("change", (state) => {
        if (state !== "background" || !active.current) return;
        finish();
        native.abort();
      }),
    ];
    return () => {
      events.forEach((event) => event.remove());
      if (active.current) {
        finish();
        native.abort();
      }
    };
  }, [disabled, focused, setDraft, setError, finish]);

  if (!speech) return null;
  const native = speech;
  async function toggle() {
    try {
      if (phase === "listening") {
        setPhase("stopping");
        native.stop();
        return;
      }
      if (owner || !focused || disabled) return;
      if (!native.supportsOnDeviceRecognition()) {
        setError(dictationError("service-not-allowed"));
        return;
      }
      const token = Symbol();
      owner = token;
      active.current = token;
      setDictating(true);
      setPhase("starting");
      setError(undefined);
      const permission = await native.requestMicrophonePermissionsAsync();
      if (active.current !== token) return;
      if (!permission.granted) {
        finish();
        setError(dictationError("not-allowed"));
        return;
      }
      native.start({
        lang: Intl.DateTimeFormat().resolvedOptions().locale,
        requiresOnDeviceRecognition: true,
        continuous: false,
        interimResults: false,
        recordingOptions: { persist: false },
      });
      setPhase("listening");
    } catch {
      finish();
      setError(dictationError("service-not-allowed"));
    }
  }
  const listening = phase === "listening";
  const busy = phase === "starting" || phase === "stopping";
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={listening ? "Stop dictation" : "Dictate a message on this device"}
      accessibilityState={{ busy, disabled: disabled || busy, selected: listening }}
      disabled={disabled || busy}
      onPress={() => void toggle()}
      hitSlop={4}
      style={{
        width: 36,
        height: 40,
        justifyContent: "center",
        alignItems: "center",
        opacity: disabled ? 0.45 : 1,
      }}
    >
      {busy ? (
        <ActivityIndicator size="small" color={colors.accent} />
      ) : (
        <SymbolView
          name={
            listening
              ? { ios: "stop.circle.fill", android: "stop_circle" }
              : { ios: "mic.fill", android: "mic" }
          }
          size={listening ? 24 : 20}
          tintColor={listening ? colors.accent : colors.muted}
        />
      )}
    </Pressable>
  );
}
