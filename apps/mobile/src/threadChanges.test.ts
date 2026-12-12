import assert from "node:assert/strict";
import { test } from "node:test";
import { CHECKPOINT_DIFF_TRUNCATED_MARKER } from "@t3tools/contracts";

import { indexThreadChanges, readDiffPage } from "./threadChanges.ts";

const change = [
  "diff --git a/notes with spaces.txt b/notes with spaces.txt",
  "--- a/notes with spaces.txt\t",
  "+++ b/notes with spaces.txt\t",
  "@@ -8,2 +12,2 @@",
  " context",
  "---removed",
  "+++added",
  "\\ No newline at end of file",
  "@@ -35 +50 @@ another hunk",
  "-old",
  "+new",
  "",
].join("\n");

test("groups a patch by repository and uses only hunk lines for totals", () => {
  const binary = [
    "diff --git a/assets b/image.bin b/assets b/image.bin",
    "new file mode 100644",
    "Binary files /dev/null and b/assets b/image.bin differ",
  ].join("\n");
  const renamed = [
    'diff --git "a/old\\011name" "b/new\\011name"',
    "similarity index 100%",
    'rename from "old\\011name"',
    'rename to "new\\011name"',
    "",
  ].join("\n");
  const deleted = [
    "diff --git a/deleted b/deleted",
    "deleted file mode 100644",
    "--- a/deleted",
    "+++ /dev/null",
    "@@ -1 +0,0 @@",
    "-gone",
    "",
  ].join("\n");
  const changes = indexThreadChanges({
    diff: change + binary,
    repositories: [
      {
        name: "tools",
        repositoryPath: "/workspace/tools",
        relativePath: "tools",
        diff: change + renamed + deleted + CHECKPOINT_DIFF_TRUNCATED_MARKER,
      },
    ],
  });
  assert.deepEqual(
    changes.files.map(({ path, previousPath, kind, additions, deletions }) => ({
      path,
      previousPath,
      kind,
      additions,
      deletions,
    })),
    [
      {
        path: "notes with spaces.txt",
        previousPath: undefined,
        kind: "Modified",
        additions: 2,
        deletions: 2,
      },
      {
        path: "assets b/image.bin",
        previousPath: undefined,
        kind: "Added",
        additions: 0,
        deletions: 0,
      },
      {
        path: "tools/notes with spaces.txt",
        previousPath: undefined,
        kind: "Modified",
        additions: 2,
        deletions: 2,
      },
      {
        path: "tools/new\tname",
        previousPath: "tools/old\tname",
        kind: "Renamed",
        additions: 0,
        deletions: 0,
      },
      {
        path: "tools/deleted",
        previousPath: undefined,
        kind: "Deleted",
        additions: 0,
        deletions: 1,
      },
    ],
  );
  assert.equal(new Set(changes.files.map(({ key }) => key)).size, changes.files.length);
  assert.equal(changes.additions, 4);
  assert.equal(changes.deletions, 5);
  assert.equal(changes.isTruncated, true);
  assert.ok(changes.files[1].patch.includes("Binary files"));
  assert.ok(changes.files.every(({ patch }) => !patch.includes(CHECKPOINT_DIFF_TRUNCATED_MARKER)));
});

test("keeps old and new line numbers across pages and restarts them at each hunk", () => {
  const [file] = indexThreadChanges({ diff: change }).files;
  const first = readDiffPage(file.patch, undefined, 3);
  assert.ok(first.next);
  const second = readDiffPage(file.patch, first.next);
  assert.deepEqual(
    [...first.rows, ...second.rows].map(({ kind, oldLine, newLine, text }) => [
      kind,
      oldLine,
      newLine,
      text,
    ]),
    [
      ["header", null, null, "@@ -8,2 +12,2 @@"],
      ["context", 8, 12, " context"],
      ["removed", 9, null, "---removed"],
      ["added", null, 13, "+++added"],
      ["header", null, null, "\\ No newline at end of file"],
      ["header", null, null, "@@ -35 +50 @@ another hunk"],
      ["removed", 35, null, "-old"],
      ["added", null, 50, "+new"],
    ],
  );
  assert.equal(second.next, undefined);
});

test("bounds the number of rows read from a large file and preserves a truncated patch notice", () => {
  const patch = "@@ -0,0 +1,10000 @@\n" + "+new\n".repeat(10_000);
  const first = readDiffPage(patch);
  assert.equal(first.rows.length, 80);
  assert.ok(first.next);
  const second = readDiffPage(patch, first.next);
  assert.equal(second.rows[0].newLine, 80);
  assert.deepEqual(indexThreadChanges({ diff: CHECKPOINT_DIFF_TRUNCATED_MARKER }), {
    files: [],
    additions: 0,
    deletions: 0,
    isTruncated: true,
  });
});

test("continues a wide line across page boundaries without losing text or counting it twice", () => {
  const wideLine = "+" + "a".repeat(1_998) + "🐕" + "b".repeat(11_000);
  const patch = `@@ -0,0 +1,2 @@\n${wideLine}\n+after\n`;
  const first = readDiffPage(patch);
  assert.ok(first.next);
  const rows = [...first.rows, ...readDiffPage(patch, first.next).rows];
  assert.equal(
    rows
      .slice(1, -1)
      .map(({ text }) => text)
      .join(""),
    wideLine,
  );
  assert.deepEqual(
    rows.flatMap(({ newLine }) => (newLine === null ? [] : [newLine])),
    [1, 2],
  );
  assert.equal(rows[2]?.isContinuation, true);
  assert.equal(rows[2]?.text.startsWith("🐕"), true);
  assert.ok(rows.every(({ text }) => text.length <= 2_000));
});
