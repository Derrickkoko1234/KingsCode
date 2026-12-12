/**
 * Lazily loaded Rive runtime and KingsBot file, kept out of the main bundle until an animated
 * KingsBot is actually on screen.
 */
import { Rive, RuntimeLoader } from "@rive-app/webgl2";
import wasmUrl from "@rive-app/webgl2/rive.wasm?url";
import fallbackUrl from "@rive-app/webgl2/rive_fallback.wasm?url";
import botUrl from "../../assets/kingscode-bot.riv?url";

RuntimeLoader.setWasmUrl(wasmUrl);
RuntimeLoader.setWasmFallbackUrl(fallbackUrl);

// GPU Canvas needs a separate session per canvas. Share the bytes across instances.
let bytes: Promise<ArrayBuffer> | undefined;

export async function loadKingsBot() {
  bytes ??= fetch(botUrl)
    .then(async (response) => {
      if (!response.ok) throw new Error("Could not load KingsBot");
      return response.arrayBuffer();
    })
    .catch((error: unknown) => {
      bytes = undefined;
      throw error;
    });
  return { Rive, buffer: await bytes };
}
