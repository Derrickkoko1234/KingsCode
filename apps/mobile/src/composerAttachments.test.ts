import assert from "node:assert/strict";
import { test } from "node:test";
import {
  PROVIDER_SEND_TURN_MAX_ATTACHMENTS,
  PROVIDER_SEND_TURN_MAX_FILE_BYTES,
  PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
} from "@t3tools/contracts";

import {
  appendComposerAttachments,
  prepareComposerAttachments,
  type AttachmentUploadSession,
} from "./composerAttachments.ts";

function pick(name: string, sizeBytes = 1, mimeType = "application/octet-stream") {
  return { uri: `file:///cache/${name}`, name, mimeType, sizeBytes };
}

test("classifies provider images and previewable files using the web attachment rules", () => {
  const inputs = [pick("photo.JPG"), pick("diagram.svg", 1, "image/svg+xml"), pick("notes.txt")];
  const result = appendComposerAttachments([], [...inputs, inputs[0]!]);
  assert.equal(result.error, undefined);
  assert.deepEqual(result.files, [
    { ...pick("photo.JPG", 1, "image/jpeg"), type: "image" },
    { ...inputs[1], type: "file" },
    { ...inputs[2], type: "file" },
  ]);
  const unprepared = appendComposerAttachments([], [pick("original.heic", 1, "image/heic")]);
  assert.deepEqual(unprepared.files, []);
  assert.match(unprepared.error ?? "", /supported image/);
});

test("rejects empty and oversized picks while keeping valid picks", () => {
  const result = appendComposerAttachments(
    [],
    [
      pick("empty.txt", 0),
      pick("big.png", PROVIDER_SEND_TURN_MAX_IMAGE_BYTES + 1),
      pick("big.txt", PROVIDER_SEND_TURN_MAX_FILE_BYTES + 1),
      pick("valid.png", PROVIDER_SEND_TURN_MAX_IMAGE_BYTES),
      pick("valid.txt", PROVIDER_SEND_TURN_MAX_FILE_BYTES),
    ],
  );
  assert.match(result.error ?? "", /empty\.txt.*empty/);
  assert.deepEqual(
    result.files.map((file) => file.name),
    ["valid.png", "valid.txt"],
  );
  const advertised = appendComposerAttachments([], [pick("big.txt", 1025)], {
    maxFileAttachmentBytes: 1024,
  });
  assert.match(advertised.error ?? "", /1 KB attachment limit/);
  assert.deepEqual(advertised.files, []);
});

test("applies the shared limits to existing files and new picks together", () => {
  const images = Array.from({ length: 8 }, (_, index) =>
    pick(`photo-${index}.png`, PROVIDER_SEND_TURN_MAX_IMAGE_BYTES),
  );
  const existingImages = appendComposerAttachments([], images).files;
  const tooManyImages = appendComposerAttachments(existingImages, [
    pick("last.png"),
    pick("notes.txt"),
  ]);
  assert.match(tooManyImages.error ?? "", /80 MiB/);
  assert.equal(tooManyImages.files.length, 9);
  const files = Array.from({ length: PROVIDER_SEND_TURN_MAX_ATTACHMENTS }, (_, index) =>
    pick(`notes-${index}.txt`),
  );
  const existingFiles = appendComposerAttachments([], files).files;
  const tooManyFiles = appendComposerAttachments(existingFiles, [pick("last.txt")]);
  assert.match(tooManyFiles.error ?? "", /up to 100 files/);
  assert.equal(tooManyFiles.files.length, PROVIDER_SEND_TURN_MAX_ATTACHMENTS);
});

test("prepares uploads sequentially and retains successful ids until explicitly discarded", async () => {
  const { files } = appendComposerAttachments([], [pick("photo.jpg"), pick("notes.txt")]);
  const calls: string[] = [];
  const session: AttachmentUploadSession = {
    async createAttachmentUpload(metadata) {
      assert.equal(Object.hasOwn(metadata, "uri"), false);
      calls.push(`mint ${metadata.name}`);
      return {
        attachmentId: `id-${calls.length}`,
        uploadUrl: `https://daemon.test/${metadata.name}`,
      };
    },
    async deleteAttachmentUpload(id) {
      calls.push(`delete ${id}`);
    },
  };
  const { attachments, discard } = await prepareComposerAttachments(
    session,
    files,
    async (file, url) => {
      assert.equal(url, `https://daemon.test/${file.name}`);
      calls.push(`upload ${file.name}`);
      await Promise.resolve();
      calls.push(`finish ${file.name}`);
      return { status: 201 };
    },
  );
  assert.deepEqual(calls, [
    "mint photo.jpg",
    "upload photo.jpg",
    "finish photo.jpg",
    "mint notes.txt",
    "upload notes.txt",
    "finish notes.txt",
  ]);
  assert.deepEqual(attachments, [
    { id: "id-1", name: "photo.jpg", type: "image", mimeType: "image/jpeg", sizeBytes: 1 },
    {
      id: "id-4",
      name: "notes.txt",
      type: "file",
      mimeType: "application/octet-stream",
      sizeBytes: 1,
    },
  ]);
  await Promise.all([discard(), discard()]);
  assert.deepEqual(calls.slice(6), ["delete id-1", "delete id-4"]);
});

test("releases all known ids on a failed upload and keeps the transfer error", async () => {
  const { files } = appendComposerAttachments(
    [],
    [pick("ok.txt"), pick("fails.txt"), pick("later.txt")],
  );
  const deleted: string[] = [];
  const session: AttachmentUploadSession = {
    async createAttachmentUpload({ name }) {
      assert.notEqual(name, "later.txt");
      return { attachmentId: name, uploadUrl: "https://daemon.test/token" };
    },
    async deleteAttachmentUpload(id) {
      deleted.push(id);
      if (id === "ok.txt") throw new Error("Cleanup failed");
    },
  };
  await assert.rejects(
    prepareComposerAttachments(session, files, async ({ name }) => ({
      status: name === "ok.txt" ? 200 : 413,
    })),
    /fails\.txt.*HTTP 413/,
  );
  assert.deepEqual(deleted, ["ok.txt", "fails.txt"]);
});

test("validates against a changed daemon file limit before minting any ids", async () => {
  const { files } = appendComposerAttachments([], [pick("valid.txt"), pick("large.txt", 1025)]);
  const session: AttachmentUploadSession = {
    async createAttachmentUpload() {
      assert.fail("Validation should precede minting");
    },
    async deleteAttachmentUpload() {
      assert.fail("No id was minted");
    },
  };
  await assert.rejects(
    prepareComposerAttachments(session, files, async () => ({ status: 200 }), {
      maxFileAttachmentBytes: 1024,
    }),
    /large\.txt.*1 KB/,
  );
});
