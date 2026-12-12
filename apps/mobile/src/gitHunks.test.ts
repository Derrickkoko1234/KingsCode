import assert from "node:assert/strict";
import { test } from "node:test";

import { isLiteralGitPath, readStageableHunks, WHOLE_FILE_ONLY } from "./gitHunks.ts";

const header = [
  "diff --git a/src/app.ts b/src/app.ts",
  "index 1111111..2222222 100644",
  "--- a/src/app.ts",
  "+++ b/src/app.ts",
  "",
].join("\n");
const firstHunk = "@@ -1,3 +1,3 @@\n import a;\n-const b = 1;\n+const b = 2;\n export {};\n";
const secondHunk = "@@ -10,2 +10,3 @@ function f() {\n one\n+two\n three\n";
const otherFile =
  "diff --git a/other.ts b/other.ts\n--- a/other.ts\n+++ b/other.ts\n@@ -1 +1 @@\n-x\n+y\n";

function workingTree(diff: string, truncated = false) {
  return [{ kind: "working-tree", diff, truncated }];
}

test("splits a modified file into single-hunk patches that keep its header", () => {
  const result = readStageableHunks(
    workingTree(otherFile + header + firstHunk + secondHunk),
    "src/app.ts",
  );
  assert.deepEqual(result, {
    hunks: [
      { text: firstHunk, additions: 1, deletions: 1, patch: header + firstHunk },
      { text: secondHunk, additions: 1, deletions: 0, patch: header + secondHunk },
    ],
  });
});

test("reads quoted, spaced and newline-less paths and hunks", () => {
  const spaced = "diff --git a/my file.ts b/my file.ts\n--- a/my file.ts\t\n+++ b/my file.ts\t\n";
  const hunk = "@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n\\ No newline at end of file";
  const spacedResult = readStageableHunks(workingTree(spaced + hunk), "my file.ts");
  assert.ok("hunks" in spacedResult);
  assert.equal(spacedResult.hunks[0]?.patch, `${spaced}${hunk}\n`);

  const quoted =
    'diff --git "a/caf\\303\\251.ts" "b/caf\\303\\251.ts"\n--- "a/caf\\303\\251.ts"\n+++ "b/caf\\303\\251.ts"\n';
  const quotedResult = readStageableHunks(workingTree(`${quoted}@@ -1 +1 @@\n-a\n+b\n`), "café.ts");
  assert.ok("hunks" in quotedResult);
  assert.equal(quotedResult.hunks.length, 1);
});

test("leaves new, deleted, renamed, mode and unprefixed changes to whole-file staging", () => {
  const cases = [
    "diff --git a/f.ts b/f.ts\nnew file mode 100644\n--- /dev/null\n+++ b/f.ts\n@@ -0,0 +1 @@\n+a\n",
    "diff --git a/f.ts b/f.ts\ndeleted file mode 100644\n--- a/f.ts\n+++ /dev/null\n@@ -1 +0,0 @@\n-a\n",
    "diff --git a/old.ts b/f.ts\nsimilarity index 90%\nrename from old.ts\nrename to f.ts\n--- a/old.ts\n+++ b/f.ts\n@@ -1 +1 @@\n-a\n+b\n",
    "diff --git a/f.ts b/f.ts\nold mode 100644\nnew mode 100755\n--- a/f.ts\n+++ b/f.ts\n@@ -1 +1 @@\n-a\n+b\n",
    // `git apply` strips one path component, so a header without prefixes could hit another file.
    "diff --git f.ts f.ts\n--- f.ts\n+++ f.ts\n@@ -1 +1 @@\n-a\n+b\n",
  ];
  for (const diff of cases) {
    assert.deepEqual(readStageableHunks(workingTree(diff), "f.ts"), { reason: WHOLE_FILE_ONLY });
  }
});

test("refuses truncated, malformed, missing and pattern-like input", () => {
  const diff = header + firstHunk;
  assert.ok("reason" in readStageableHunks(workingTree(diff, true), "src/app.ts"));
  assert.ok(
    "reason" in readStageableHunks(workingTree(header + firstHunk.slice(0, -12)), "src/app.ts"),
  );
  assert.ok("reason" in readStageableHunks(workingTree(otherFile), "src/app.ts"));
  assert.ok("reason" in readStageableHunks([], "src/app.ts"));
  assert.deepEqual(readStageableHunks(workingTree(diff), "src/*.ts"), { reason: WHOLE_FILE_ONLY });
});

test("accepts only paths Git reads literally inside the repository", () => {
  for (const path of ["src/app.ts", "my file.ts", "café.ts", "untracked/", ".github/ci.yml"]) {
    assert.equal(isLiteralGitPath(path), true, path);
  }
  for (const path of [
    "",
    ":(top)src",
    ":!keep",
    "src/*.ts",
    "a?.ts",
    "[ab].ts",
    "back\\slash",
    "/etc/passwd",
    "../outside",
    "a/./b",
    "a//b",
    "line\nbreak",
  ]) {
    assert.equal(isLiteralGitPath(path), false, path);
  }
});
