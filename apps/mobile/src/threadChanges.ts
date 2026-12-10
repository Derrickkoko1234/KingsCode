// Indexes checkpoint patches for the file list and reads numbered rows only as they are opened.
import {
  repositoryFilePath,
  turnDiffSections,
} from "@t3tools/client-runtime/state/thread-repositories";
import { deriveThreadCheckpointSummaries } from "@t3tools/client-runtime/state/thread-checkpoints";
import {
  CHECKPOINT_DIFF_TRUNCATED_MARKER,
  type OrchestrationGetFullThreadDiffResult,
  type OrchestrationV2ThreadProjection,
} from "@t3tools/contracts";
import { unquoteGitPatchPath } from "@t3tools/shared/gitPatchPath";

export interface ChangedFile {
  readonly key: string;
  readonly path: string;
  readonly previousPath?: string;
  readonly kind: "Added" | "Deleted" | "Modified" | "Renamed" | "Copied";
  readonly additions: number;
  readonly deletions: number;
  readonly patch: string;
}

/** Selects checkpoint boundaries for the thread or turn, skipping rolled back runs. */
export function selectCheckpointDiffRange(
  projection: OrchestrationV2ThreadProjection,
  runId: string | undefined,
) {
  const settledRuns = new Set(
    projection.runs
      .filter(({ status, completedAt }) => status !== "rolled_back" && completedAt !== null)
      .map(({ id }) => id),
  );
  const checkpoints = deriveThreadCheckpointSummaries(projection).filter((checkpoint) =>
    settledRuns.has(checkpoint.runId),
  );
  if (runId === undefined) {
    let toTurnCount = 0;
    for (const checkpoint of checkpoints) {
      if (checkpoint.status === "ready" || checkpoint.repositories?.length) {
        toTurnCount = Math.max(toTurnCount, checkpoint.checkpointTurnCount);
      }
    }
    return { fromTurnCount: 0, toTurnCount };
  }

  const selected = checkpoints.find((checkpoint) => checkpoint.runId === runId);
  if (!selected) return null;
  // Git's turn indices keep increasing after rollback, even though the removed indices
  // can no longer serve as diff boundaries.
  let fromTurnCount = 0;
  for (const { checkpointTurnCount } of checkpoints) {
    if (checkpointTurnCount < selected.checkpointTurnCount) {
      fromTurnCount = Math.max(fromTurnCount, checkpointTurnCount);
    }
  }
  return { fromTurnCount, toTurnCount: selected.checkpointTurnCount };
}

function readPatchPath(token: string | undefined) {
  if (token === undefined || token === "/dev/null") return undefined;
  // Git can put a tab after an unquoted marker path that contains spaces.
  return unquoteGitPatchPath(token.split("\t", 1)[0]).replace(/^[ab]\//, "");
}

function readFilePatch(patch: string) {
  const hunkOffset = patch.indexOf("\n@@ ");
  const header = hunkOffset === -1 ? patch : patch.slice(0, hunkOffset);
  const moved = /^(rename|copy) from (.+)\r?$/mu.exec(header);
  const destination = /^(?:rename|copy) to (.+)\r?$/mu.exec(header)?.[1];
  const oldPath = /^--- (.+)\r?$/mu.exec(header)?.[1];
  const newPath = /^\+\+\+ (.+)\r?$/mu.exec(header)?.[1];
  // Mode-only and binary patches can omit the marker paths. Their two header paths
  // match, so the midpoint also works for unquoted filenames containing " b/".
  const firstNewline = patch.indexOf("\n");
  const firstLineEnd = firstNewline === -1 ? patch.length : firstNewline;
  const names = patch.slice("diff --git ".length, firstLineEnd).replace(/\r$/u, "");
  const midpoint = Math.floor(names.length / 2);
  const headerPath =
    names[midpoint] === " " && /^"?b\//u.test(names.slice(midpoint + 1))
      ? names.slice(midpoint + 1)
      : / ("(?:[^"\\]|\\.)*"|b\/.*)$/u.exec(names)?.[1];
  const path = destination
    ? unquoteGitPatchPath(destination)
    : (readPatchPath(newPath) ?? readPatchPath(oldPath) ?? readPatchPath(headerPath));
  if (!path) return null;

  const kind =
    moved?.[1] === "rename"
      ? "Renamed"
      : moved?.[1] === "copy"
        ? "Copied"
        : oldPath === "/dev/null" || /^new file mode /mu.test(header)
          ? "Added"
          : newPath === "/dev/null" || /^deleted file mode /mu.test(header)
            ? "Deleted"
            : "Modified";
  const body = patch.slice((hunkOffset === -1 ? firstLineEnd : hunkOffset) + 1);
  let additions = 0;
  let deletions = 0;
  if (hunkOffset !== -1) {
    // Count from the first hunk so marker lines never contribute to the totals.
    let lineEnd = body.indexOf("\n");
    while (lineEnd !== -1) {
      if (body[lineEnd + 1] === "+") additions += 1;
      if (body[lineEnd + 1] === "-") deletions += 1;
      lineEnd = body.indexOf("\n", lineEnd + 1);
    }
  }
  return {
    path,
    previousPath: moved ? unquoteGitPatchPath(moved[2]) : undefined,
    kind,
    additions,
    deletions,
    patch: body,
  } as const;
}

/** Groups repository patches by file and counts the lines available in the returned patches. */
export function indexThreadChanges(
  diff: Pick<OrchestrationGetFullThreadDiffResult, "diff" | "repositories">,
) {
  const files: ChangedFile[] = [];
  let additions = 0;
  let deletions = 0;
  let isTruncated = false;
  for (const section of turnDiffSections(diff, "")) {
    const truncated = section.diff.endsWith(CHECKPOINT_DIFF_TRUNCATED_MARKER);
    const patch = truncated
      ? section.diff.slice(0, -CHECKPOINT_DIFF_TRUNCATED_MARKER.length)
      : section.diff;
    isTruncated ||= truncated;
    let start: number | undefined;
    for (const boundary of patch.matchAll(/(?:^|\n)diff --git /gu)) {
      const nextStart = boundary.index + (boundary[0].startsWith("\n") ? 1 : 0);
      if (start !== undefined) {
        appendFile(patch.slice(start, nextStart), section.relativePath, section.key);
      }
      start = nextStart;
    }
    if (start !== undefined) {
      appendFile(patch.slice(start), section.relativePath, section.key);
    }
  }
  return { files, additions, deletions, isTruncated };

  function appendFile(patch: string, relativePath: string, sectionKey: string) {
    const file = readFilePatch(patch);
    if (!file) return;
    additions += file.additions;
    deletions += file.deletions;
    files.push({
      ...file,
      key: JSON.stringify([sectionKey, file.path]),
      path: repositoryFilePath(relativePath, file.path),
      ...(file.previousPath === undefined
        ? {}
        : { previousPath: repositoryFilePath(relativePath, file.previousPath) }),
    });
  }
}

interface DiffCursor {
  readonly offset: number;
  readonly oldLine: number | null;
  readonly newLine: number | null;
  readonly continuation?: DiffRow["kind"];
}

interface DiffRow {
  readonly offset: number;
  readonly text: string;
  readonly kind: "added" | "removed" | "context" | "header";
  readonly oldLine: number | null;
  readonly newLine: number | null;
  readonly isContinuation: boolean;
}

/** Reads up to one page of text, continuing unusually wide lines without losing characters. */
export function readDiffPage(patch: string, cursor?: DiffCursor, pageSize = 80) {
  const rows: DiffRow[] = [];
  let { offset, oldLine, newLine, continuation } = cursor ?? {
    offset: 0,
    oldLine: null,
    newLine: null,
  };
  let pageCharacters = 0;
  while (offset < patch.length && rows.length < pageSize && pageCharacters < 12_000) {
    // Bound the text passed to native layout, even for a megabyte-long minified line.
    const window = patch.slice(offset, offset + 2_001);
    const newline = window.indexOf("\n");
    const hasMoreOnLine = newline === -1 && window.length > 2_000;
    const end = newline !== -1 ? newline : hasMoreOnLine ? 2_000 : window.length;
    const fragment = window.slice(0, end);
    const text = hasMoreOnLine
      ? fragment.replace(/[\uD800-\uDBFF]$/u, "")
      : fragment.replace(/\r$/u, "");
    const hunk =
      continuation === undefined ? /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/u.exec(text) : null;
    if (hunk) {
      oldLine = Number(hunk[1]);
      newLine = Number(hunk[2]);
    }
    const prefix = text[0];
    const kind =
      continuation ??
      (oldLine === null || newLine === null
        ? "header"
        : prefix === "+"
          ? "added"
          : prefix === "-"
            ? "removed"
            : prefix === " "
              ? "context"
              : "header");
    const countsOldLine = continuation === undefined && (kind === "removed" || kind === "context");
    const countsNewLine = continuation === undefined && (kind === "added" || kind === "context");
    rows.push({
      offset,
      text,
      kind,
      oldLine: countsOldLine ? oldLine : null,
      newLine: countsNewLine ? newLine : null,
      isContinuation: continuation !== undefined,
    });
    if (countsOldLine && oldLine !== null) oldLine += 1;
    if (countsNewLine && newLine !== null) newLine += 1;
    continuation = hasMoreOnLine ? kind : undefined;
    offset += hasMoreOnLine ? text.length : end + 1;
    pageCharacters += text.length;
  }
  return {
    rows,
    next: offset < patch.length ? { offset, oldLine, newLine, continuation } : undefined,
  };
}
