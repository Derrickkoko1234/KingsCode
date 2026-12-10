import { toHtml } from "hast-util-to-html";
import { describe, expect, it } from "vite-plus/test";

import { wordsHast } from "~/markdown/wordsHast";
import { splitMarkdownBlocks } from "./markdownStreamBlocks";

// Whitespace between top-level blocks collapses in the rendered message.
const renderMarkdown = (source: string, math = false) =>
  toHtml(
    wordsHast(source, {
      math,
      breaks: false,
      escapeHtml: false,
      insights: source.includes("★ Insight"),
      extensions: {},
    }),
  )
    .replace(/>\s+</g, "><")
    .trim();

const html = (source: string) => renderMarkdown(source);

const punctuatedHeadings = ["Step 1: Install", "Done:", "apps/web", "Fix (web)", "What's next?"];

describe("splitMarkdownBlocks", () => {
  it.each([
    "# Title\n\nFirst paragraph with `code` and **bold**.\n\nSecond [link](https://example.com).",
    "## Step 1: Install\n\n## Step 1: Install\n\n[second](#step-1-install-1)",
    "## /home/a/b.ts\n\n## home/a/b.ts",
    "## see https://x.com/a\n\n## see httpsxcoma",
    "## Done:\n\n## Done",
    "## `Setup`\n\n## Setup",
    "## a ` x ` b\n\n## a x b",
    "### Fix `ws.rs`\n\nbody\n\n### Fix `ws.rs`\n\n[second](#fix-wsrs-1)",
    "## ``a`b`` then `c`\n\n## ab then c\n\nend",
    "## `*not bold*` and ` `\n\n## not bold and\n\nend",
    "## a `b\n\n## a b",
    "# Setup\n\n# $$ Setup $$\n\n[second](#setup-1)",
    "# Setup\n\n# Setup\n\n[Second setup](#setup-1)",
    "\ufeff# Setup\n\n# Setup\n\n[second](#setup-1)",
    "> Setup\n> ===\n\n> Setup\n> ===",
    "# onetwo\n\none\ntwo\n===",
    "# Setup\n\n# &#83;etup\n\n[second](#setup-1)",
    "# Setup\n\npara\n\n- a\n\n  ```\n  b\nx\n\nSetup\n===\n",
    "Setup\n===\n\n> ## **Setup**\n\n- # [Setup](https://example.com)\n\n```sh\n# Setup\n```",
    "- one\n- two\n\n- loose three\n\n  continued\n\nAfter the list.",
    "1. first\n\n2. second\n\nText\n\n3) restarted",
    "```ts\nconst a = 1;\n\n\nconst b = 2;\n```\n\nafter\n\n~~~\nx\n\n~~~~\n\ny\n~~~\n\nend",
    "> quote\n\n> another quote\n\n> [!NOTE]\n> alert",
    "| a | b |\n| - | - |\n| 1 | 2 |\n\nAfter the table.",
    "para\n\n    indented code\n\nnext",
    "Setext\n===\n\nnext\n---\n\n- [ ] task\n- [x] done",
    "- a\n\n  ```\n  x\n\n```\n\nb",
    "- a\n\n  ```\n  x\n\ny\n\n  ```\n\nb",
    "```a``` is inline.\n\nprose\n\n```\none\n\ntwo\n```\n\nafter",
    "intro\n\n★ Insight ─────\nfirst\n\n```\n─────\n```\n\n- point\n─────\n\nafter\n\n`★ Insight ─────`\nsecond\n`─────`\n\nend",
    "intro\n\n$$\na\n\nb\n$$\n\nafter math\n\n$$ x $$\n\nend",
    "a `<div>` in code\n\nnext\n\n<br>\n\nlast",
    "intro\n\n~~~md\n$$\n\n<div>\n~~~\n\nafter fence",
    "$$\na\\\\$$\n\nafter",
    '<svg>\n<path\n  d="M0 0"\n/>\n</svg>\n\nafter',
    "<https://example.com>\n\nafter",
  ])("renders each block as the whole text renders it, at every streamed prefix: %j", (text) => {
    for (let end = 0; end <= text.length; end++) {
      const source = text.slice(0, end);
      const blocks = splitMarkdownBlocks(source) ?? [source];
      expect(blocks.join("")).toBe(source);
      expect(blocks.map(html).join("")).toBe(html(source));
      expect(blocks.map((block) => renderMarkdown(block, true)).join("")).toBe(
        renderMarkdown(source, true),
      );
    }
  });

  it.each(punctuatedHeadings)("keeps splitting headings with prose punctuation: %s", (heading) => {
    expect(splitMarkdownBlocks(`## ${heading}\n\nNext paragraph.`)).toEqual([
      `## ${heading}\n\n`,
      "Next paragraph.",
    ]);
  });

  it("keeps splitting headings whose only inline syntax is code", () => {
    expect(splitMarkdownBlocks("### Fix `ws.rs`\n\nNext paragraph.")).toEqual([
      "### Fix `ws.rs`\n\n",
      "Next paragraph.",
    ]);
    expect(splitMarkdownBlocks("## `Setup`\n\n## Setup")).toBeNull();
  });

  it("splits only between closed blocks", () => {
    expect(splitMarkdownBlocks("a\n\n```\nb\n\nc\n```\n\n- d\n\n- e\n\nf")).toEqual([
      "a\n\n",
      "```\nb\n\nc\n```\n\n- d\n\n- e\n\n",
      "f",
    ]);
    expect(splitMarkdownBlocks("a\n\n---\n\nb")).toEqual(["a\n\n", "---\n\n", "b"]);
  });

  it.each([
    "[ref]\n\n[ref]: /later",
    "a[^x]\n\n[^x]: note",
    ":::note\n\ncontent\n\n:::",
    "a\r\n\r\nb",
  ])("keeps text with document-wide syntax whole: %j", (text) => {
    expect(splitMarkdownBlocks(text)).toBeNull();
  });

  it("keeps a closed math or HTML block from disabling later splits", () => {
    expect(splitMarkdownBlocks("$$\na\n\nb\n$$\n\nafter")).toEqual(["$$\na\n\nb\n$$\n\n", "after"]);
    expect(splitMarkdownBlocks("<details>\n\nbody\n\n</details>\n\nafter")).toEqual([
      "<details>\n\nbody\n\n</details>\n\n",
      "after",
    ]);
    expect(splitMarkdownBlocks("$$\na\\\\$$\n\nafter")).toEqual(["$$\na\\\\$$\n\n", "after"]);
    expect(splitMarkdownBlocks("$$\na\\$$\n\nafter")).toEqual(["$$\na\\$$\n\nafter"]);
    expect(splitMarkdownBlocks('<svg>\n<path\n  d="M0 0"\n/>\n</svg>\n\nafter')).toEqual([
      '<svg>\n<path\n  d="M0 0"\n/>\n</svg>\n\n',
      "after",
    ]);
    expect(splitMarkdownBlocks("<https://example.com>\n\nafter")).toEqual([
      "<https://example.com>\n\n",
      "after",
    ]);
    expect(splitMarkdownBlocks("<urn:foo:bar>\n\nafter")).toEqual(["<urn:foo:bar>\n\n", "after"]);
  });

  it.each([
    ["math", "intro\n\n$$\na\n\nb", ["intro\n\n", "$$\na\n\nb"]],
    ["HTML", "intro\n\n<details>\n\nbody", ["intro\n\n", "<details>\n\nbody"]],
    ["backtick fence", "intro\n\n```\na\n\nb", ["intro\n\n", "```\na\n\nb"]],
    ["tilde fence", "intro\n\n~~~\na\n\nb", ["intro\n\n", "~~~\na\n\nb"]],
  ])("merges an unclosed %s block into the trailing block", (_label, text, expected) => {
    expect(splitMarkdownBlocks(text)).toEqual(expected);
  });
});
