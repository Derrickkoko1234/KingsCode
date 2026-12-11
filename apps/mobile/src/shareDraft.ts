import { classifyComposerAttachmentFile } from "@t3tools/client-runtime/state/attachments";
import type { ShareIntent } from "expo-share-intent";

/** Converts shared content to draft inputs. The composer still reads and validates each image. */
export function readShareDraft(payload: Partial<Pick<ShareIntent, "text" | "webUrl" | "files">>) {
  const text = typeof payload.text === "string" && payload.text.trim() ? payload.text : "";
  const url = typeof payload.webUrl === "string" ? payload.webUrl.trim() : "";
  // The module also extracts a URL from the text on Android.
  const draftText = url && !text.includes(url) ? (text ? `${text}\n${url}` : url) : text;
  const images = (payload.files ?? []).flatMap((file) => {
    if (typeof file.path !== "string" || !file.path.startsWith("file:///")) return [];
    const name = (typeof file.fileName === "string" && file.fileName.trim()) || "Shared image";
    const mimeType = typeof file.mimeType === "string" ? file.mimeType.trim().toLowerCase() : "";
    const kind = classifyComposerAttachmentFile({ name, type: mimeType });
    return kind === "file" ? [] : [{ uri: file.path, name, mimeType }];
  });
  return { text: draftText, images };
}
