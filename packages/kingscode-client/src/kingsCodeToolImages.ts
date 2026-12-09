/**
 * Tool output images in the thread projection.
 *
 * The daemon stores each image a tool returned as a thread blob and lists them on the call's
 * `tool_call_updated` / `tool_call_finished` events. The UI shows images from a `dynamic_tool`
 * item's `output` (`toolOutputImages`) and asks `assets.createUrl` for `{threadId, itemId,
 * index}`. So an image-bearing call becomes a `dynamic_tool` item whose output lists one
 * data-less image block per stored image, in daemon order; the index then names the same
 * blob here and in `resolveToolOutputImage`.
 */
import type { ToolOutputImageRef } from "@kingscode/protocol";
import type { OrchestrationV2TurnItem } from "@t3tools/contracts";
import { isWorkspaceImagePreviewPath } from "@t3tools/shared/mediaPreview";

type CommandExecutionItem = Extract<
  OrchestrationV2TurnItem,
  { readonly type: "command_execution" }
>;
type DynamicToolItem = Extract<OrchestrationV2TurnItem, { readonly type: "dynamic_tool" }>;

const TOOL_ITEM_ID_PREFIX = "item-tool-";

interface ToolImageBlock {
  readonly type: "image";
  readonly mimeType: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/** The call id behind a tool turn item id (`item-tool-<callId>`), or null for any other item. */
export function toolCallIdFromItemId(itemId: string): string | null {
  return itemId.startsWith(TOOL_ITEM_ID_PREFIX) && itemId.length > TOOL_ITEM_ID_PREFIX.length
    ? itemId.slice(TOOL_ITEM_ID_PREFIX.length)
    : null;
}

/**
 * The blob the UI's `tool-output-image` asset `index` names.
 * @throws Error when the call has no image at `index`.
 */
export function resolveToolOutputImage(
  images: ReadonlyArray<ToolOutputImageRef> | undefined,
  index: number,
): ToolOutputImageRef {
  const image = images?.[index];
  if (image === undefined) {
    throw new Error(
      `Tool output image ${index} was not found: the call returned ${images?.length ?? 0} image(s).`,
    );
  }
  return image;
}

/** `output` for an image-bearing call: its text, then an image block per stored image. */
export function toolOutputWithImages(
  text: string | undefined,
  images: ReadonlyArray<ToolOutputImageRef>,
): ReadonlyArray<unknown> {
  const blocks: ToolImageBlock[] = images.map((image) => ({
    type: "image",
    mimeType: image.mimeType,
  }));
  return text !== undefined && text.length > 0 ? [{ type: "text", text }, ...blocks] : blocks;
}

/** Swaps the text of an output made by `toolOutputWithImages`, keeping its image blocks. */
export function replaceToolOutputText(output: unknown, text: string): unknown {
  const imageBlocks = Array.isArray(output)
    ? output.filter((block) => isRecord(block) && block.type === "image")
    : [];
  return text.length > 0 ? [{ type: "text", text }, ...imageBlocks] : imageBlocks;
}

/** A tool's own name: the title up to the first colon (`Read: /a.png` is `Read`). */
function toolNameFromTitle(title: string): string | null {
  const name = title.split(":")[0]?.trim();
  return name ? name : null;
}

/**
 * The image file a read call opened, when the UI can show it from the workspace: an absolute
 * path inside `workspaceRoot` with an image extension.
 */
export function viewedImagePathFromRead(
  toolKind: string,
  rawInput: unknown,
  workspaceRoot: string | undefined,
): string | undefined {
  if (toolKind !== "read" || workspaceRoot === undefined || !isRecord(rawInput)) return undefined;
  const path = [rawInput.file_path, rawInput.path].find(
    (candidate): candidate is string => typeof candidate === "string",
  );
  if (path === undefined || /[\r\n]/.test(path) || !isWorkspaceImagePreviewPath(path)) {
    return undefined;
  }
  const root = workspaceRoot.replace(/\/+$/, "");
  return path.startsWith(`${root}/`) ? path : undefined;
}

/** Raw input shown as the call's arguments; a spilled or empty one falls back to its summary. */
function dynamicToolInput(rawInput: unknown, summary: string): unknown {
  if (!isRecord(rawInput) || Object.keys(rawInput).length === 0) return summary;
  const isSpilled = rawInput.truncated === true && typeof rawInput.blobId === "string";
  return isSpilled ? summary : rawInput;
}

/**
 * Turns the `command_execution` item built for a tool call into the `dynamic_tool` item that
 * carries its images. Everything the row shows (title, status, times, text output) is kept.
 *
 * A `read` call has no tool name unless it has a `viewedImagePath`: the UI renders a read as
 * its file path (and the workspace image), which would hide the images stored for it.
 */
export function toDynamicToolItemWithImages(
  item: CommandExecutionItem,
  call: {
    readonly toolKind: string;
    readonly rawInput: unknown;
    readonly images: ReadonlyArray<ToolOutputImageRef>;
    readonly workspaceRoot: string | undefined;
  },
): DynamicToolItem {
  const {
    type: _type,
    input,
    output,
    outputOmitted,
    outputIndicatesFailure: _outputIndicatesFailure,
    exitCode: _exitCode,
    monitor: _monitor,
    completionWake: _completionWake,
    ...common
  } = item;
  const viewedImagePath = viewedImagePathFromRead(call.toolKind, call.rawInput, call.workspaceRoot);
  const readsWithoutPreview = call.toolKind === "read" && viewedImagePath === undefined;
  return {
    ...common,
    type: "dynamic_tool",
    toolName: readsWithoutPreview ? null : toolNameFromTitle(item.title ?? ""),
    ...(viewedImagePath === undefined ? {} : { viewedImagePath }),
    input: dynamicToolInput(call.rawInput, input),
    output: toolOutputWithImages(output, call.images),
    ...(outputOmitted === true ? { outputOmitted } : {}),
  };
}
