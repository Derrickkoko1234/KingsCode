import type {
  ClientSettings,
  EnvironmentSpeechStatus,
  SpeechCustomWords,
  SpeechPostProcessingOptions,
  SpeechTranscriptionOptions,
} from "@t3tools/contracts";
import { effectiveSpeechLanguage, resolveSpeechVocabulary } from "@t3tools/shared/speech";

/** Builds the recognition and cleanup options shared by composer dictation clients. */
export function resolveVoiceRecordingOptions(input: {
  readonly settings: ClientSettings;
  readonly projectName: string | null;
  readonly projectWords: SpeechCustomWords;
  readonly cleanupEnabled: boolean;
  readonly cleanupAvailable: boolean;
}): {
  readonly transcription: SpeechTranscriptionOptions;
  readonly cleanup: SpeechPostProcessingOptions | null;
} {
  const { settings } = input;
  const cue = input.cleanupEnabled && input.cleanupAvailable ? settings.speechCorrectionWord : "";
  const { speechCustomWords, speechHints } = resolveSpeechVocabulary({
    personal: settings.speechCustomWords,
    project: input.projectWords,
    hints: [cue, input.projectName ?? ""],
  });
  const correction = cue.trim() ? { speechCorrectionWord: cue } : {};
  return {
    transcription: {
      speechLanguage: settings.speechLanguage,
      speechTranslateToEnglish: settings.speechTranslateToEnglish,
      speechCustomWords,
      ...(speechHints.length > 0 ? { speechHints } : {}),
      speechRemoveFillerWords: settings.speechRemoveFillerWords,
      ...correction,
      speechSilenceFiltering: settings.speechSilenceFiltering,
    },
    cleanup: input.cleanupEnabled
      ? {
          speechCustomWords,
          speechPostProcessingPrompt: settings.speechPostProcessingPrompt,
          ...correction,
        }
      : null,
  };
}

/** Chooses the speech transport and the locale the resulting transcript will use. */
export function resolveEnvironmentVoiceMode(
  status: Extract<EnvironmentSpeechStatus, { supported: true }>,
  options: SpeechTranscriptionOptions,
  streamingEnabled: boolean,
) {
  const language = status.languages
    ? effectiveSpeechLanguage(
        {
          languages: status.languages,
          supportsLanguageDetection: status.supportsLanguageDetection ?? false,
        },
        options.speechLanguage,
      )
    : "auto";
  const batchLocale =
    status.supportsTranslation && options.speechTranslateToEnglish ? "en" : language;
  const nativeStreaming = status.supportsStreaming && streamingEnabled;
  return {
    batchLocale,
    streamLocale: nativeStreaming ? language : batchLocale,
    stream: status.supportsStreaming ? nativeStreaming : status.supportsBufferedStreaming,
  };
}

/** Limits the editor context sent to the optional transcript cleanup provider. */
export function voiceCleanupContext({
  text,
  selection,
}: {
  readonly text: string;
  readonly selection: { readonly start: number; readonly end: number };
}) {
  const limit = 1_024;
  const start = Math.max(0, Math.min(selection.start, text.length));
  const end = Math.max(start, Math.min(selection.end, text.length));
  const before = text.slice(Math.max(0, start - limit), start);
  const selected = text.slice(start, Math.min(end, start + limit));
  return {
    text: before + selected + text.slice(end, end + limit),
    selection: { start: before.length, end: before.length + selected.length },
  };
}
