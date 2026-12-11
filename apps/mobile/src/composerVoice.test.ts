import assert from "node:assert/strict";
import test from "node:test";
import type {
  EnvironmentSpeechStatus,
  SpeechStreamEvent,
  SpeechTranscriptionOptions,
} from "@t3tools/contracts";

import { createComposerVoice, type ComposerVoiceSession } from "./composerVoice.ts";
import { createVoicePcmCapture } from "./voicePcm.ts";

const ready: EnvironmentSpeechStatus = {
  supported: true,
  state: "ready",
  modelId: "speech-model",
  model: "Speech model",
  size: 1,
  supportsStreaming: false,
  supportsTranslation: false,
  acceleration: "cpu",
  modelUnloadTimeout: "min_15",
  gpuDevices: [],
  benchmarkTier: "cpu",
};

function fixture(overrides: Partial<ComposerVoiceSession> = {}) {
  const phases: string[] = [];
  const events: string[] = [];
  let error: string | null = null;
  let audio: Uint8Array | undefined;
  let options: SpeechTranscriptionOptions | undefined;
  let draft = { ownerKey: "thread", text: "Hello world!", selection: { start: 6, end: 11 } };
  const voice = createComposerVoice({
    session: {
      getStatus: async () => ready,
      getStreamUrl: async () => assert.fail("batch does not request a WebSocket ticket"),
      transcribe: async (pcm, transcriptionOptions) => {
        audio = pcm;
        options = transcriptionOptions;
        return "there";
      },
      postProcess: async () => assert.fail("cleanup needs a separate opt-in"),
      ...overrides,
    },
    stream: {
      sampleRate: 16_000,
      start: async () => {
        events.push("start");
      },
      stop: () => {
        events.push("stop");
      },
    },
    requestPermission: async () => {
      events.push("permission");
      return { granted: true, canAskAgain: true };
    },
    project: () => ({ name: "KingsCode", words: [{ term: "Expo", aliases: ["ex po"] }] }),
    readDraft: () => draft,
    commitDraft: (text, selection) => {
      draft = { ...draft, text, selection };
    },
    onState: (state) => {
      phases.push(state.phase);
      error = state.error;
    },
    onLevel: () => {},
    onCleanupError: () => {
      events.push("cleanup failed");
    },
  });
  return {
    voice,
    phases,
    events,
    get draft() {
      return draft;
    },
    get error() {
      return error;
    },
    get audio() {
      return audio;
    },
    get options() {
      return options;
    },
  };
}

const samples = Float32Array.of(0.25, -0.5, 0.125);

test("batch dictation sends raw PCM and inserts the transcript at the selected range", async (t) => {
  const testVoice = fixture();
  t.after(() => testVoice.voice.dispose());
  await testVoice.voice.toggle();
  assert.equal(testVoice.voice.blocksSubmission, true);
  testVoice.voice.onBuffer(samples.buffer, 16_000);
  await testVoice.voice.toggle();
  assert.deepEqual(testVoice.audio, new Uint8Array(samples.buffer));
  assert.deepEqual(testVoice.options?.speechHints, ["KingsCode"]);
  assert.deepEqual(testVoice.options?.speechCustomWords, [{ term: "Expo", aliases: ["ex po"] }]);
  assert.deepEqual(testVoice.draft, {
    ownerKey: "thread",
    text: "Hello there!",
    selection: { start: 11, end: 11 },
  });
  assert.deepEqual(testVoice.events, ["permission", "start", "stop"]);
  assert.deepEqual(testVoice.phases.slice(-3), ["recording", "transcribing", "idle"]);
});

test("streaming dictation sends PCM during capture and flushes the tail before finish", async (t) => {
  const messages: Array<string | Uint8Array> = [];
  const socket = Object.assign(new EventTarget(), {
    send: (data: string | Uint8Array) => {
      messages.push(data);
    },
    close: () => {},
  });
  const url = "wss://machine.example/ws/voice?wsTicket=ticket";
  const original = globalThis.WebSocket;
  globalThis.WebSocket = function (requestedUrl: string) {
    assert.equal(requestedUrl, url);
    return socket;
  } as unknown as typeof WebSocket;
  t.after(() => {
    globalThis.WebSocket = original;
  });
  const testVoice = fixture({
    getStatus: async () => ({ ...ready, supportsStreaming: true }),
    getStreamUrl: async () => url,
    transcribe: async () => assert.fail("live dictation must not upload a batch"),
  });
  t.after(() => testVoice.voice.dispose());
  const receive = (event: SpeechStreamEvent) =>
    socket.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(event) }));

  await testVoice.voice.toggle();
  socket.dispatchEvent(new Event("open"));
  receive({ type: "ready" });
  assert.equal(JSON.parse(messages[0] as string).type, "start");
  testVoice.voice.onBuffer(new Float32Array(8_000).fill(0.25).buffer, 16_000);
  assert.equal((messages[1] as Uint8Array).byteLength, 32_000);
  receive({ type: "update", revision: 1, text: null });
  testVoice.voice.onBuffer(samples.buffer, 16_000);
  const stop = testVoice.voice.toggle();
  assert.deepEqual(messages[2], new Uint8Array(samples.buffer));
  receive({ type: "update", revision: 2, text: null });
  await new Promise<void>((resolve) => setImmediate(resolve));
  assert.equal(messages[3], '{"type":"finish"}');
  receive({ type: "finished", text: "there" });
  await stop;
  assert.equal(testVoice.draft.text, "Hello there!");
});

test("a missing model is explained before asking for permission, and the next tap rechecks", async (t) => {
  let checks = 0;
  const testVoice = fixture({
    getStatus: async () => (checks++ === 0 ? { ...ready, state: "missing-model" } : ready),
  });
  t.after(() => testVoice.voice.dispose());
  await testVoice.voice.toggle();
  assert.match(testVoice.error ?? "", /Settings → Voice/);
  assert.deepEqual(testVoice.events, []);
  await testVoice.voice.toggle();
  assert.deepEqual(testVoice.events, ["permission", "start"]);
  await testVoice.voice.toggle();
});

test("an unsupported status disables dictation before asking for microphone permission", async () => {
  const { voice, events } = fixture({
    getStatus: async () => ({ supported: false, reason: "Speech is unavailable on this machine." }),
  });
  await voice.toggle();
  assert.equal(voice.available, false);
  assert.deepEqual(events, []);
  voice.dispose();
});

test("switching away during the status check prevents a late microphone prompt", async () => {
  const status = Promise.withResolvers<EnvironmentSpeechStatus>();
  const { voice, events } = fixture({ getStatus: () => status.promise });
  const preparing = voice.toggle();
  voice.dispose();
  status.resolve(ready);
  await preparing;
  assert.deepEqual(events, []);
});

test("opt-in cleanup uses the shared prompt and keeps the raw transcript on error", async (t) => {
  let request: Parameters<ComposerVoiceSession["postProcess"]> | undefined;
  const testVoice = fixture({
    postProcess: async (...args) => {
      request = args;
      throw new Error("Provider unavailable");
    },
  });
  t.after(() => testVoice.voice.dispose());
  await testVoice.voice.toggle();
  testVoice.voice.onBuffer(samples.buffer, 16_000);
  testVoice.voice.enableCleanup(true);
  await testVoice.voice.toggle();
  assert.equal(request?.[0], "there");
  assert.equal(request?.[1].text, "Hello world!");
  assert.equal(request?.[2].speechPostProcessingPrompt.mode, "default");
  assert.equal(testVoice.draft.text, "Hello there!");
  assert.equal(testVoice.events.at(-1), "cleanup failed");
  assert.deepEqual(testVoice.phases.slice(-3), ["transcribing", "post-processing", "idle"]);
});

test("backgrounding discards captured audio and stops the microphone", async (t) => {
  const testVoice = fixture();
  t.after(() => testVoice.voice.dispose());
  await testVoice.voice.toggle();
  testVoice.voice.onBuffer(samples.buffer, 16_000);
  testVoice.voice.onBackground();
  assert.deepEqual(testVoice.events, ["permission", "start", "stop"]);
  assert.equal(testVoice.audio, undefined);
  assert.equal(testVoice.draft.text, "Hello world!");
  assert.match(testVoice.error ?? "", /interrupted/);
});

test("PCM capture resamples fallback audio, keeps half-second chunks and caps the last chunk", () => {
  const chunks: Float32Array[] = [];
  const levels: number[] = [];
  const capture = createVoicePcmCapture({
    maxSamples: 8_002,
    onChunk: (chunk) => chunks.push(chunk),
    onLevel: (level) => levels.push(level),
  });
  capture.push(new Float32Array(23_999).fill(0.125).buffer, 48_000);
  assert.equal(chunks.length, 0);
  capture.push(new Float32Array(200).fill(0.125).buffer, 48_000);
  capture.finish();
  assert.deepEqual(
    chunks.map((chunk) => chunk.length),
    [8_000, 2],
  );
  assert.ok(Math.abs(chunks[0]![7_500]! - 0.125) < 0.001);
  assert.deepEqual(levels, [0.5, 0.5]);
});
