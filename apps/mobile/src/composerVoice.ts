import {
  openSpeechStream,
  resolveEnvironmentVoiceMode,
  resolveVoiceRecordingOptions,
  voiceCleanupContext,
  VoiceInputController,
  voiceInputBlocksSubmission,
  VoiceTranscriptionError,
  type VoiceDraftSnapshot,
  type VoiceInputState,
} from "@t3tools/client-runtime/voice-input";
import { SPEECH_PCM_SAMPLE_RATE } from "@t3tools/client-runtime/voice-input/pcm-resampler";
import {
  DEFAULT_CLIENT_SETTINGS,
  type EnvironmentSpeechStatus,
  type SpeechCustomWords,
  type SpeechPostProcessingOptions,
  type SpeechTranscriptionOptions,
} from "@t3tools/contracts";

import { createVoicePcmCapture } from "./voicePcm.ts";

type DraftContent = Pick<VoiceDraftSnapshot, "text" | "selection">;

/** Voice requests bound to one live, authenticated machine connection. */
export interface ComposerVoiceSession {
  getStatus(signal: AbortSignal): Promise<EnvironmentSpeechStatus>;
  getStreamUrl(signal: AbortSignal): Promise<string>;
  transcribe(
    pcm: Uint8Array,
    options: SpeechTranscriptionOptions,
    signal: AbortSignal,
  ): Promise<string>;
  postProcess(
    transcript: string,
    draft: DraftContent,
    options: SpeechPostProcessingOptions,
    signal: AbortSignal,
  ): Promise<string>;
}

const IDLE: VoiceInputState = { phase: "idle", error: null, errorAction: null };
const PREPARING: VoiceInputState = { ...IDLE, phase: "preparing" };
// The controller uses a URI as a recording handle. Mobile owns one in-memory buffer per controller.
const MEMORY_RECORDING = "memory:dictation";

/** Connects native PCM capture to the shared dictation controller for one composer and machine. */
export function createComposerVoice(input: {
  readonly session: ComposerVoiceSession;
  readonly stream: { start(): Promise<void>; stop(): void; readonly sampleRate: number };
  readonly requestPermission: () => Promise<{ granted: boolean; canAskAgain: boolean }>;
  readonly project: () => { name: string | null; words: SpeechCustomWords };
  readonly readDraft: () => VoiceDraftSnapshot;
  readonly commitDraft: (text: string, selection: VoiceDraftSnapshot["selection"]) => void;
  readonly onState: (state: VoiceInputState) => void;
  readonly onLevel: (level: number) => void;
  readonly onCleanupError: () => void;
}) {
  let disposed = false;
  let available = true;
  let preflight: AbortController | null = null;
  let status: Extract<EnvironmentSpeechStatus, { supported: true }>;
  let signal: AbortSignal;
  let socket: ReturnType<typeof openSpeechStream> | undefined;
  let durationTimer: ReturnType<typeof setTimeout> | undefined;
  let capturing = false;
  let capture: ReturnType<typeof createVoicePcmCapture> | undefined;
  let hasRecording = false;
  let chunks: Float32Array[] = [];
  let cleanupOptions: SpeechPostProcessingOptions | null = null;
  let cleanupEnabled = false;

  const publish = (state: VoiceInputState) => {
    if (!disposed) input.onState(state);
  };
  const controller = new VoiceInputController({
    recorder: {
      get uri() {
        return hasRecording ? MEMORY_RECORDING : null;
      },
      async prepareToRecordAsync() {
        await input.stream.start();
        capturing = true;
        signal.throwIfAborted();
        if (input.stream.sampleRate < SPEECH_PCM_SAMPLE_RATE) {
          throw new Error("Microphone sample rate must be at least 16 kHz.");
        }
        hasRecording = true;
      },
      record({ forDuration }) {
        capture = createVoicePcmCapture({
          maxSamples: SPEECH_PCM_SAMPLE_RATE * forDuration,
          onChunk: (chunk) => {
            if (socket) socket.feed(chunk);
            else chunks.push(chunk);
          },
          onLevel: input.onLevel,
        });
        durationTimer = setTimeout(() => void controller.stop(), forDuration * 1_000);
      },
      async stop() {
        clearTimeout(durationTimer);
        if (!capturing) return;
        capturing = false;
        const recording = capture;
        capture = undefined;
        input.stream.stop();
        if (!signal.aborted) recording?.finish();
      },
    },
    getTranscriber: () => ({
      async prepare(options) {
        signal = options.signal;
        socket = undefined;
        const settings = DEFAULT_CLIENT_SETTINGS;
        const project = input.project();
        const preferences = resolveVoiceRecordingOptions({
          settings,
          projectName: project.name,
          projectWords: project.words,
          cleanupEnabled: true,
          cleanupAvailable: true,
        });
        cleanupOptions = preferences.cleanup;
        const transcription = preferences.transcription;
        const mode = resolveEnvironmentVoiceMode(status, transcription, settings.speechStreaming);
        const transcribe = async (_uri: string, { signal }: { signal: AbortSignal }) => {
          const byteLength = chunks.reduce((length, chunk) => length + chunk.byteLength, 0);
          if (!byteLength) return "";
          const pcm = new Uint8Array(byteLength);
          let offset = 0;
          for (const chunk of chunks) {
            pcm.set(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength), offset);
            offset += chunk.byteLength;
          }
          chunks = [];
          return input.session.transcribe(pcm, transcription, signal);
        };
        if (!mode.stream) return { locale: mode.batchLocale, transcribe };
        const url = await input.session.getStreamUrl(signal);
        const streaming = openSpeechStream({
          url,
          options: transcription,
          signal: options.signal,
          canSend: () => !disposed && !options.signal.aborted,
          onText: () => {},
          onError: (error) => void controller.interruptRecording(error.message),
        });
        socket = streaming;
        return {
          locale: mode.streamLocale,
          transcribe,
          streaming: {
            async finish() {
              try {
                return await streaming.finish();
              } catch (cause) {
                throw new VoiceTranscriptionError({
                  code: "transcription-failed",
                  message: cause instanceof Error ? cause.message : "Live transcription failed.",
                  cause,
                });
              }
            },
          },
        };
      },
    }),
    requestPermission: input.requestPermission,
    configureRecording: async () => {},
    releaseRecording: async () => {
      socket = undefined;
    },
    deleteRecording() {
      hasRecording = false;
      chunks = [];
    },
    postProcess(transcript, { signal, draft }) {
      if (!cleanupEnabled || !cleanupOptions) return null;
      return input.session.postProcess(
        transcript,
        voiceCleanupContext(draft),
        cleanupOptions,
        signal,
      );
    },
    onPostProcessingError: () => {
      if (!disposed) input.onCleanupError();
    },
    readDraft: input.readDraft,
    commitDraft: input.commitDraft,
    onStateChange: publish,
  });

  return {
    get available() {
      return available;
    },
    get blocksSubmission() {
      return preflight !== null || voiceInputBlocksSubmission(controller.currentState);
    },
    async toggle() {
      if (controller.currentState.phase === "recording") {
        await controller.stop();
        return;
      }
      if (
        disposed ||
        !available ||
        preflight ||
        voiceInputBlocksSubmission(controller.currentState)
      )
        return;
      const request = new AbortController();
      preflight = request;
      publish(PREPARING);
      let current: EnvironmentSpeechStatus;
      try {
        current = await input.session.getStatus(request.signal);
      } catch {
        if (!request.signal.aborted) {
          publish({
            phase: "error",
            error: "Could not check voice input on this machine.",
            errorAction: "retry",
          });
        }
        return;
      } finally {
        if (preflight === request) preflight = null;
      }
      if (request.signal.aborted) return;
      if (!current.supported) {
        available = false;
        publish({ phase: "error", error: current.reason, errorAction: null });
        return;
      }
      if (current.state === "missing-model") {
        publish({
          phase: "error",
          error:
            "Voice input needs a speech model on this machine. Open KingsCode on your computer and install one in Settings → Voice.",
          errorAction: "retry",
        });
        return;
      }
      status = current;
      cleanupEnabled = false;
      await controller.start();
    },
    onBuffer(data: ArrayBuffer, sampleRate: number) {
      if (!capture || signal.aborted) return;
      capture.push(data, sampleRate);
    },
    onStreamStopped() {
      if (capturing) void controller.interruptRecording();
    },
    onBackground() {
      if (preflight) {
        preflight.abort();
        preflight = null;
        publish(IDLE);
      }
      void controller.appMovedToBackground();
    },
    enableCleanup(enabled: boolean) {
      cleanupEnabled = enabled;
    },
    skipCleanup() {
      controller.skipPostProcessing();
    },
    dispose() {
      disposed = true;
      preflight?.abort();
      controller.dispose();
    },
  };
}
