// Validates workspace-relative destinations and bounds the text passed to native layout.
import type { ProjectEntry, ProjectReadFileResult } from "@t3tools/contracts";
import { isWorkspaceImagePreviewPath } from "@t3tools/shared/mediaPreview";
import { isHostPath } from "@t3tools/shared/path";

const entryCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
const FILE_PAGE_MAX_ROWS = 80;
const FILE_PAGE_MAX_CHARACTERS = 12_000;
const FILE_ROW_MAX_CHARACTERS = 2_000;

/** Accepts canonical relative paths and the empty directory path used for the root. */
export function isRemoteFilePath(path: unknown): path is string {
  if (path === "") return true;
  return (
    typeof path === "string" &&
    path === path.trim() &&
    !isHostPath(path) &&
    path !== "~" &&
    !path.includes("\\") &&
    !path.includes("\0") &&
    path
      .split("/")
      .every(
        (part) =>
          part && part !== "." && part !== ".." && part !== ".git" && !/^[a-z]:/i.test(part),
      )
  );
}

/** Joins a safe directory path and one valid child name, or rejects the join. */
export function joinRemoteFilePath(directoryPath: string, name: string): string | null {
  if (!isRemoteFilePath(directoryPath) || !name || name.includes("/")) return null;
  const path = directoryPath ? `${directoryPath}/${name}` : name;
  return isRemoteFilePath(path) ? path : null;
}

/** Returns safe immediate children in the folders-first order of web's fileBreadcrumbChildren. */
export function sortRemoteDirectory(entries: readonly ProjectEntry[], directoryPath: string) {
  return entries
    .flatMap((entry) => {
      const name = entry.path.slice(entry.path.lastIndexOf("/") + 1);
      return joinRemoteFilePath(directoryPath, name) === entry.path ? [{ entry, name }] : [];
    })
    .sort((left, right) =>
      left.entry.kind === right.entry.kind
        ? entryCollator.compare(left.name, right.name)
        : left.entry.kind === "directory"
          ? -1
          : 1,
    )
    .map(({ entry }) => entry);
}

type RemoteFilePreview =
  | { readonly kind: "text"; readonly contents: string; readonly truncated?: true }
  | { readonly kind: "large" | "binary" | "missing" | "error" };

/** Uses the read result's truncation flag and the structured binary failure for preview states. */
export function getRemoteFilePreview(
  path: string,
  outcome: { readonly data: ProjectReadFileResult } | { readonly error: unknown },
): RemoteFilePreview {
  if ("error" in outcome) {
    const error = outcome.error;
    if (typeof error !== "object" || error === null) return { kind: "error" };
    // The KingsCode adapter forwards the daemon code. Web's filePreviewMode uses the typed failure.
    const failure = "code" in error ? error.code : "failure" in error ? error.failure : undefined;
    if (failure === "binary_file") return { kind: "binary" };
    if (failure === "not_found") return { kind: "missing" };
    return { kind: "error" };
  }
  const { data } = outcome;
  if (data.exists === false) return { kind: "missing" };
  // FilePreviewPanel loads images through a separate asset URL. readFile only returns text.
  if (isWorkspaceImagePreviewPath(path)) return { kind: "binary" };
  if (data.truncated) {
    return data.contents
      ? { kind: "text", contents: data.contents, truncated: true }
      : { kind: "large" };
  }
  return { kind: "text", contents: data.contents };
}

interface FileTextCursor {
  readonly offset: number;
  readonly lineNumber: number;
  readonly isContinuation: boolean;
}

/** Reads one page of numbered text, splitting long lines without dropping their characters. */
export function readRemoteFilePage(
  contents: string,
  cursor: FileTextCursor = { offset: 0, lineNumber: 1, isContinuation: false },
) {
  const rows: Array<FileTextCursor & { readonly text: string }> = [];
  let { offset, lineNumber, isContinuation } = cursor;
  let pageCharacters = 0;
  while (
    offset < contents.length &&
    rows.length < FILE_PAGE_MAX_ROWS &&
    pageCharacters < FILE_PAGE_MAX_CHARACTERS
  ) {
    const limit = Math.min(FILE_ROW_MAX_CHARACTERS, FILE_PAGE_MAX_CHARACTERS - pageCharacters);
    const window = contents.slice(offset, offset + limit + 1);
    const newline = window.search(/[\r\n]/u);
    const continues = newline === -1 && window.length > limit;
    const text = continues
      ? window.slice(0, limit).replace(/[\uD800-\uDBFF]$/u, "")
      : window.slice(0, newline === -1 ? window.length : newline);
    // A full page can end one code unit early at a surrogate pair.
    if (continues && !text) break;
    rows.push({ offset, lineNumber, isContinuation, text });
    pageCharacters += text.length;
    offset += text.length;
    if (newline !== -1) {
      offset += contents.startsWith("\r\n", offset) ? 2 : 1;
      lineNumber += 1;
    }
    isContinuation = continues;
  }
  return {
    rows,
    next: offset < contents.length ? { offset, lineNumber, isContinuation } : undefined,
  };
}
