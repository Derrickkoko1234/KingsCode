// Validates picker metadata and stages daemon uploads independently of native modules.
import {
  getProviderAttachmentLimitError,
  PROVIDER_SEND_TURN_MAX_FILE_BYTES,
  PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
  PROVIDER_SEND_TURN_SUPPORTED_IMAGE_MIME_TYPES,
  type AttachmentCreateUploadUrlInput,
  type ChatFileAttachment,
  type ChatImageAttachment,
} from "@t3tools/contracts";
import {
  clampFileAttachmentUploadBytes,
  classifyComposerAttachmentFile,
  composerFileAttachmentMimeType,
  fileAttachmentTooLargeMessage,
  inferImageMimeTypeForUnknownFile,
} from "@t3tools/client-runtime/state/attachments";

/** A readable picker URI and the metadata required to mint its upload. */
export type ComposerAttachmentDraft = Required<AttachmentCreateUploadUrlInput> & {
  readonly uri: string;
};

/** The daemon operations needed to upload a draft and release its unbound blobs. */
export interface AttachmentUploadSession {
  createAttachmentUpload(input: AttachmentCreateUploadUrlInput): Promise<{
    attachmentId: string;
    uploadUrl: string;
  }>;
  deleteAttachmentUpload(attachmentId: string): Promise<void>;
}

/** Upload limits for the selected daemon. Omission uses the contract's file limit. */
export interface ComposerAttachmentOptions {
  readonly maxFileAttachmentBytes?: number | undefined;
}

interface PickedAttachment {
  readonly uri: string;
  readonly name: string;
  readonly mimeType: string;
  readonly sizeBytes: number;
}

function getFileLimitError(
  file: ComposerAttachmentDraft,
  options: ComposerAttachmentOptions,
): string | undefined {
  if (!Number.isSafeInteger(file.sizeBytes) || file.sizeBytes <= 0) {
    return `“${file.name}” is empty or could not be read.`;
  }
  const limit =
    file.type === "image"
      ? PROVIDER_SEND_TURN_MAX_IMAGE_BYTES
      : clampFileAttachmentUploadBytes(
          options.maxFileAttachmentBytes ?? PROVIDER_SEND_TURN_MAX_FILE_BYTES,
        );
  if (file.sizeBytes > limit) return fileAttachmentTooLargeMessage(file.name, limit);
}

function normalizeAttachment(picked: PickedAttachment): ComposerAttachmentDraft | null {
  const name = picked.name.trim().slice(0, 255).trimEnd() || "Attachment";
  const reportedMimeType = picked.mimeType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  const mimeType =
    /^[a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+$/.test(reportedMimeType) &&
    reportedMimeType.length <= 100
      ? reportedMimeType
      : "application/octet-stream";
  const metadata = { name, type: mimeType };
  const kind = classifyComposerAttachmentFile(metadata);
  const { uri, sizeBytes } = picked;
  if (kind === "file") {
    return {
      type: "file",
      uri,
      name,
      mimeType: composerFileAttachmentMimeType(metadata),
      sizeBytes,
    };
  }
  const image = inferImageMimeTypeForUnknownFile(metadata) ?? mimeType;
  const supportedImage = PROVIDER_SEND_TURN_SUPPORTED_IMAGE_MIME_TYPES.find(
    (type) => type === image,
  );
  return kind === "image" && supportedImage
    ? { type: "image", uri, name, mimeType: supportedImage, sizeBytes }
    : null;
}

/** Adds valid picks in order and reports the first rejection while preserving accepted files. */
export function appendComposerAttachments(
  existing: readonly ComposerAttachmentDraft[],
  picked: readonly PickedAttachment[],
  options: ComposerAttachmentOptions = {},
): { files: readonly ComposerAttachmentDraft[]; error: string | undefined } {
  let error: string | undefined;
  const files = [...existing];
  const uris = new Set(files.map((file) => file.uri));
  for (const asset of picked) {
    if (uris.has(asset.uri)) continue;
    const file = normalizeAttachment(asset);
    if (!file) {
      error ??= `“${asset.name}” could not be attached as a supported image.`;
      continue;
    }
    const rejection =
      getFileLimitError(file, options) ?? getProviderAttachmentLimitError([...files, file]);
    if (rejection) {
      error ??= rejection;
      continue;
    }
    files.push(file);
    uris.add(file.uri);
  }
  return { files, error };
}

/**
 * Uploads one file at a time and best-effort deletes all minted ids if staging fails.
 * Call the returned discard function if the staged batch is abandoned before dispatch starts.
 */
export async function prepareComposerAttachments(
  session: AttachmentUploadSession,
  files: readonly ComposerAttachmentDraft[],
  transfer: (file: ComposerAttachmentDraft, uploadUrl: string) => Promise<{ status: number }>,
  options: ComposerAttachmentOptions = {},
): Promise<{
  attachments: (ChatImageAttachment | ChatFileAttachment)[];
  discard: () => Promise<void>;
}> {
  const limitError = getProviderAttachmentLimitError(files);
  if (limitError) throw new Error(limitError);
  for (const file of files) {
    const error = getFileLimitError(file, options);
    if (error) throw new Error(error);
  }

  const mintedIds: string[] = [];
  let cleanup: Promise<void> | undefined;
  function discard() {
    cleanup ??= Promise.allSettled(
      mintedIds.map(async (attachmentId) => session.deleteAttachmentUpload(attachmentId)),
    ).then(() => undefined);
    return cleanup;
  }

  const attachments: (ChatImageAttachment | ChatFileAttachment)[] = [];
  try {
    for (const file of files) {
      const { uri: _uri, ...metadata } = file;
      const { attachmentId, uploadUrl } = await session.createAttachmentUpload(metadata);
      mintedIds.push(attachmentId);
      const { status } = await transfer(file, uploadUrl);
      if (status < 200 || status >= 300) {
        throw new Error(`Could not upload “${file.name}” (HTTP ${status}).`);
      }
      attachments.push({ ...metadata, id: attachmentId });
    }
    return { attachments, discard };
  } catch (error) {
    await discard();
    throw error;
  }
}
