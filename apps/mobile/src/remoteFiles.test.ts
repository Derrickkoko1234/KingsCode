import assert from "node:assert/strict";
import { test } from "node:test";
import type { ProjectEntry, ProjectReadFileResult } from "@t3tools/contracts";

import {
  getRemoteFilePreview,
  isRemoteFilePath,
  joinRemoteFilePath,
  readRemoteFilePage,
  sortRemoteDirectory,
} from "./remoteFiles.ts";

test("keeps route paths and joined children relative to the workspace", () => {
  for (const path of ["", ".env", "notes/meeting notes.md", "100%/%2e%2e.txt", "inside/~"]) {
    assert.equal(isRemoteFilePath(path), true, path);
  }
  for (const path of [
    undefined,
    null,
    ["src"],
    "/root",
    "//server/share",
    "\\root",
    "C:\\root",
    "C:root",
    "src/C:root",
    "~/notes",
    "~",
    "~\\notes",
    ".",
    "../secrets",
    "src/../secrets",
    "src/..\\secrets",
    "src/./notes",
    "src//notes",
    "src/",
    " src/notes",
    "src/file\0.txt",
    ".git/config",
  ]) {
    assert.equal(isRemoteFilePath(path), false, String(path));
  }
  assert.equal(joinRemoteFilePath("", "README.md"), "README.md");
  assert.equal(joinRemoteFilePath("src", "new file.ts"), "src/new file.ts");
  for (const child of ["", "..", "sub/file.ts", "/tmp", "C:secret", "a\\b"]) {
    assert.equal(joinRemoteFilePath("src", child), null, child);
  }
  assert.equal(joinRemoteFilePath("src/..", "notes.txt"), null);
});

test("sorts only immediate children naturally with folders first, retaining dotfiles and ignored entries", () => {
  const ignored = { path: "src/Folder10", kind: "directory", ignored: true } as const;
  const dotfile = { path: "src/.env", kind: "file" } as const;
  const entries: ProjectEntry[] = [
    { path: "src/file10.ts", kind: "file" },
    ignored,
    { path: "elsewhere/file.ts", kind: "file" },
    { path: "src/file2.ts", kind: "file" },
    { path: "src/Folder10/nested.txt", kind: "file" },
    dotfile,
    { path: "src/folder2", kind: "directory" },
    { path: "src/.git", kind: "directory" },
  ];
  assert.deepEqual(sortRemoteDirectory(entries, "src"), [
    entries[6],
    ignored,
    dotfile,
    entries[3],
    entries[0],
  ]);
});

test("classifies complete text, truncated files, images, and structured binary failures", () => {
  const data: ProjectReadFileResult = {
    relativePath: "file.md",
    contents: "# Text",
    byteLength: 6,
    truncated: false,
  };
  assert.deepEqual(getRemoteFilePreview("file.md", { data }), { kind: "text", contents: "# Text" });
  assert.deepEqual(getRemoteFilePreview("file.md", { data: { ...data, truncated: true } }), {
    kind: "text",
    contents: "# Text",
    truncated: true,
  });
  assert.deepEqual(
    getRemoteFilePreview("file.md", { data: { ...data, contents: "", truncated: true } }),
    {
      kind: "large",
    },
  );
  assert.deepEqual(getRemoteFilePreview("icon.svg", { data }), { kind: "binary" });
  assert.deepEqual(getRemoteFilePreview("file.md", { data: { ...data, exists: false } }), {
    kind: "missing",
  });
  assert.deepEqual(
    getRemoteFilePreview("file.dat", {
      error: { code: "binary_file", message: "/private/daemon/output" },
    }),
    { kind: "binary" },
  );
  assert.deepEqual(getRemoteFilePreview("file.dat", { error: { failure: "binary_file" } }), {
    kind: "binary",
  });
  assert.deepEqual(getRemoteFilePreview("file.dat", { error: { code: "not_found" } }), {
    kind: "missing",
  });
  assert.deepEqual(
    getRemoteFilePreview("file.dat", { error: new Error("binary_file /private/daemon/output") }),
    { kind: "error" },
  );
});

test("pages long lines and many lines without splitting surrogate pairs or CRLF", () => {
  const firstLine = `${"x".repeat(1999)}😀${"y".repeat(13_000)}`;
  const contents = `${firstLine}\r\nsecond\rthird\n${"fourth\n".repeat(90)}`;
  let page = readRemoteFilePage(contents);
  const rows = [...page.rows];
  while (page.next) {
    assert.ok(page.rows.length > 0 && page.rows.length <= 80);
    assert.ok(page.rows.reduce((count, { text }) => count + text.length, 0) <= 12_000);
    page = readRemoteFilePage(contents, page.next);
    rows.push(...page.rows);
  }
  assert.ok(rows.every(({ text }) => text.length <= 2_000));
  assert.equal(
    rows
      .filter(({ lineNumber }) => lineNumber === 1)
      .map(({ text }) => text)
      .join(""),
    firstLine,
  );
  assert.equal(rows[1]?.text.startsWith("😀"), true);
  assert.equal(rows[1]?.isContinuation, true);
  assert.deepEqual(
    rows
      .filter(({ lineNumber }) => lineNumber === 2 || lineNumber === 3)
      .map(({ text, lineNumber }) => [lineNumber, text]),
    [
      [2, "second"],
      [3, "third"],
    ],
  );
  assert.equal(readRemoteFilePage("").rows.length, 0);
});
