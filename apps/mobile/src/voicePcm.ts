import {
  PcmResampler,
  SPEECH_PCM_SAMPLE_RATE,
} from "@t3tools/client-runtime/voice-input/pcm-resampler";

// Match the browser's half-second frames so live transcription gets updates at the same cadence.
const CHUNK_SAMPLES = SPEECH_PCM_SAMPLE_RATE / 2;

/** Meters and chunks Expo's mono float32 buffers, resampling only on hardware fallback. */
export function createVoicePcmCapture(input: {
  readonly maxSamples: number;
  readonly onChunk: (samples: Float32Array) => void;
  readonly onLevel: (level: number) => void;
}) {
  let resampler: PcmResampler | undefined;
  let chunk = new Float32Array(CHUNK_SAMPLES);
  let length = 0;
  let total = 0;

  function append(samples: Float32Array) {
    let offset = 0;
    while (offset < samples.length && total < input.maxSamples) {
      const count = Math.min(
        samples.length - offset,
        chunk.length - length,
        input.maxSamples - total,
      );
      chunk.set(samples.subarray(offset, offset + count), length);
      length += count;
      total += count;
      offset += count;
      if (length === chunk.length) {
        input.onChunk(chunk);
        chunk = new Float32Array(CHUNK_SAMPLES);
        length = 0;
      }
    }
  }

  return {
    push(data: ArrayBuffer, sampleRate: number) {
      const samples = new Float32Array(data);
      if (!samples.length) return;
      let energy = 0;
      for (const sample of samples) energy += sample * sample;
      input.onLevel(Math.min(1, Math.sqrt(energy / samples.length) * 4));
      if (sampleRate === SPEECH_PCM_SAMPLE_RATE) {
        append(samples);
      } else {
        resampler ??= new PcmResampler(sampleRate);
        append(resampler.push(samples));
      }
    },
    finish() {
      if (resampler) append(resampler.flush());
      if (length) input.onChunk(chunk.slice(0, length));
    },
  };
}
