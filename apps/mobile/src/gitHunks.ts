// Splits a working-tree file patch into single-hunk patches for `git apply --cached`.
import { unquoteGitPatchPath } from "@t3tools/shared/gitPatchPath";

export interface GitHunk {
  /** The hunk's exact text, from its `@@` line. A re-read diff must contain it unchanged. */
  readonly text: string;
  readonly additions: number;
  readonly deletions: number;
  /** The file header plus this hunk, ready for the daemon's `git.stage_hunk`. */
  readonly patch: string;
}

interface DiffPreviewSource {
  readonly kind: string;
  readonly diff: string;
  readonly truncated: boolean;
}

export const WHOLE_FILE_ONLY =
  "Stage new, deleted, renamed, binary and mode changes as whole files.";

/**
 * Accepts only paths Git reads literally as a pathspec, without assuming the daemon sets
 * `GIT_LITERAL_PATHSPECS`. Without it, `:(top)…` is magic and `*`, `?` and `[` are globs, which
 * could stage more than the user selected. Also rejects absolute paths and `.`/`..` segments.
 */
export function isLiteralGitPath(path: string): boolean {
  // Git can list an untracked directory with a trailing slash.
  const segments = path.replace(/\/$/u, "").split("/");
  return (
    path.length > 0 &&
    !path.startsWith(":") &&
    !path.includes("[") &&
    !/[*?\\"]|\p{Cc}/u.test(path) &&
    segments.every((segment) => segment !== "" && segment !== "." && segment !== "..")
  );
}

function readMarkerPath(line: string, marker: "--- " | "+++ ") {
  if (!line.startsWith(marker)) return undefined;
  // Git appends a tab to marker paths that contain spaces.
  return unquoteGitPatchPath(line.slice(marker.length).split("\t", 1)[0] ?? "");
}

function readHunk(text: string) {
  const lines = text.split("\n");
  // Every hunk line, including the last, ends with a newline.
  if (lines.pop() !== "") return null;
  const range = /^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@/u.exec(lines[0] ?? "");
  if (!range) return null;
  let oldCount = 0;
  let newCount = 0;
  let additions = 0;
  let deletions = 0;
  for (const line of lines.slice(1)) {
    const prefix = line[0];
    if (prefix === " ") {
      oldCount += 1;
      newCount += 1;
    } else if (prefix === "-") {
      oldCount += 1;
      deletions += 1;
    } else if (prefix === "+") {
      newCount += 1;
      additions += 1;
    } else if (prefix !== "\\") {
      return null;
    }
  }
  // A cut-off or malformed hunk would stage something other than what was shown.
  if (oldCount !== Number(range[1] ?? 1) || newCount !== Number(range[2] ?? 1)) return null;
  return { additions, deletions };
}

/**
 * Reads the hunks of `path` from the daemon's working-tree diff against HEAD, or explains why
 * the file can only be staged whole. Accepts only plain modifications whose header names the
 * same path with Git's default `a/` and `b/` prefixes, so `git apply` (which strips one
 * component) can never write to another path.
 */
export function readStageableHunks(
  sources: readonly DiffPreviewSource[],
  path: string,
): { readonly hunks: readonly GitHunk[] } | { readonly reason: string } {
  if (!isLiteralGitPath(path) || path.endsWith("/")) return { reason: WHOLE_FILE_ONLY };
  const source = sources.find((item) => item.kind === "working-tree");
  if (!source) return { reason: "This file has no changes to stage." };
  if (source.truncated) return { reason: "This file’s diff is too large to stage by hunk." };

  const sections = source.diff.split(/(?:^|\n)(?=diff --git )/u).filter(Boolean);
  for (const raw of sections) {
    const section = raw.endsWith("\n") ? raw : `${raw}\n`;
    const hunkOffset = section.indexOf("\n@@ ");
    const header = hunkOffset === -1 ? section : section.slice(0, hunkOffset + 1);
    const headerLines = header.replace(/\n$/u, "").split("\n");
    const oldPath = headerLines.map((line) => readMarkerPath(line, "--- ")).find(Boolean);
    const newPath = headerLines.map((line) => readMarkerPath(line, "+++ ")).find(Boolean);
    const names = [oldPath, newPath].map((name) => name?.replace(/^[ab]\//u, ""));
    if (!names.includes(path)) continue;

    const isPlainModification =
      hunkOffset !== -1 &&
      oldPath === `a/${path}` &&
      newPath === `b/${path}` &&
      headerLines.every((line) => /^(?:diff --git |index |--- |\+\+\+ )/u.test(line));
    if (!isPlainModification) return { reason: WHOLE_FILE_ONLY };

    const hunks: GitHunk[] = [];
    // Hunk lines start with a prefix character, so only a hunk header can start with "@@ ".
    const texts = section.slice(hunkOffset + 1).split(/\n(?=@@ )/u);
    for (const [index, part] of texts.entries()) {
      const text = index === texts.length - 1 ? part : `${part}\n`;
      const counts = readHunk(text);
      if (!counts) return { reason: "The diff couldn’t be read. Refresh and try again." };
      hunks.push({ text, ...counts, patch: header + text });
    }
    return { hunks };
  }
  return { reason: "This file has no line changes to stage by hunk." };
}
