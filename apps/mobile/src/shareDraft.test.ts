import assert from "node:assert/strict";
import { test } from "node:test";
import type { ShareIntentFile } from "expo-share-intent";

import { readShareDraft } from "./shareDraft.ts";

const url = "https://example.com/reference";

test("uses shared text as the draft", () => {
  const text = "  Keep the indentation\n";
  assert.deepEqual(readShareDraft({ text }), { text, images: [] });
});

test("uses a shared URL as draft text", () => {
  assert.deepEqual(readShareDraft({ webUrl: url }), { text: url, images: [] });
});

test("adds a separate URL without repeating an embedded or identical URL", () => {
  const text = `Look at this\n${url}`;
  assert.equal(readShareDraft({ text: "Look at this", webUrl: url }).text, text);
  assert.equal(readShareDraft({ text, webUrl: url }).text, text);
  assert.equal(readShareDraft({ text: url, webUrl: url }).text, url);
});

test("keeps local images in order and excludes unsupported files and remote paths", () => {
  const photo: ShareIntentFile = {
    path: "file:///cache/photo.jpg",
    fileName: "photo.jpg",
    mimeType: "image/jpeg",
    size: 1024,
    width: 32,
    height: 32,
    duration: null,
  };
  const image = {
    ...photo,
    path: "file:///cache/image.png",
    fileName: "image.png",
    mimeType: "image/png",
  };
  const video = {
    ...photo,
    path: "file:///cache/video.mp4",
    fileName: "video.mp4",
    mimeType: "video/mp4",
  };
  assert.deepEqual(readShareDraft({ files: [photo, video, image, { ...photo, path: url }] }), {
    text: "",
    images: [
      { uri: photo.path, name: photo.fileName, mimeType: photo.mimeType },
      { uri: image.path, name: image.fileName, mimeType: image.mimeType },
    ],
  });
});

test("returns an empty draft for an empty payload", () => {
  assert.deepEqual(readShareDraft({}), { text: "", images: [] });
  assert.deepEqual(readShareDraft({ text: " \n", webUrl: null, files: [] }), {
    text: "",
    images: [],
  });
});
