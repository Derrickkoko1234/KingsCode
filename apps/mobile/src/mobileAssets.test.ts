import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const root = new URL("../", import.meta.url);
const config = JSON.parse(readFileSync(new URL("app.json", root), "utf8")).expo;

function pluginOptions(name: string) {
  const plugin = config.plugins.find((entry: unknown) => Array.isArray(entry) && entry[0] === name);
  assert.ok(plugin, `Missing ${name} configuration`);
  return plugin[1];
}

test("mobile launch artwork includes a square 1024px store icon and separate Android and splash images", () => {
  const images = new Set<string>([
    config.icon,
    config.android.adaptiveIcon.foregroundImage,
    pluginOptions("expo-splash-screen").image,
  ]);
  assert.equal(images.size, 3);
  for (const file of images) {
    const png = readFileSync(new URL(file, root));
    assert.equal(png.toString("ascii", 1, 4), "PNG");
    const width = png.readUInt32BE(16);
    assert.equal(width, png.readUInt32BE(20));
    if (file === config.icon) assert.equal(width, 1024);
  }
});

test("camera and picker plugins cannot remove dictation permissions during prebuild", () => {
  const speech = pluginOptions("expo-speech-recognition");
  assert.ok(speech.speechRecognitionPermission && speech.microphonePermission);
  for (const name of ["expo-camera", "expo-image-picker"]) {
    assert.equal(pluginOptions(name).microphonePermission, speech.microphonePermission);
  }
  assert.equal(pluginOptions("expo-camera").recordAudioAndroid, false);
});

test("the offline KingsBot asset exposes the desktop animation bindings", () => {
  const animation = readFileSync(new URL("assets/kingscode-bot.riv", root));
  assert.equal(animation.toString("ascii", 0, 4), "RIVE");
  for (const name of [
    "AB_KingsBot_Master",
    "SM_KingsBot",
    "runtimeReady",
    "expressionOverride",
    "gestureRequest",
  ]) {
    assert.ok(animation.includes(name), name);
  }
});
