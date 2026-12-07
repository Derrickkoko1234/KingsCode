import { describe, expect, it } from "vite-plus/test";
import type { Element, Root, RootContent } from "hast";
import { toHtml } from "hast-util-to-html";
import { renderSafeMarkdownHast } from "@t3tools/shared/markdownPipeline";

import { wordsHast, type WordsHastOptions } from "../markdown/wordsHast";

function collectElements(node: Root | Element): Element[] {
  const elements: Element[] = [];
  for (const child of node.children as RootContent[]) {
    if (child.type === "element") {
      elements.push(child, ...collectElements(child));
    }
  }
  return elements;
}

const SAFE_WORDS_OPTIONS: WordsHastOptions = {
  math: false,
  breaks: false,
  escapeHtml: true,
  insights: false,
  extensions: {},
};

describe("Markdown security hardening", () => {
  it("neutralizes raw HTML and disallowed URI schemes in shared pipeline", () => {
    const markdown = [
      "Hello <script>alert(1)</script> world",
      "",
      '<img src="x" onerror="alert(1)">',
      "",
      "[xss](javascript:alert(1))",
      "",
      "[local](file:///etc/passwd)",
      "",
      "[ok](https://example.com/docs)",
    ].join("\n");

    const tree = renderSafeMarkdownHast(markdown) as Root;
    const html = toHtml(tree);
    const elements = collectElements(tree);

    expect(elements.some((el) => el.tagName === "script")).toBe(false);
    expect(
      elements.some(
        (el) => "onError" in (el.properties ?? {}) || "onerror" in (el.properties ?? {}),
      ),
    ).toBe(false);
    expect(html).not.toContain("<script>");
    expect(html).not.toContain("onerror=");
    expect(html).not.toContain("javascript:");
    expect(html).not.toContain('href="file://');

    const safeLink = elements.find(
      (el) => el.tagName === "a" && el.properties?.href === "https://example.com/docs",
    );
    expect(safeLink).toBeDefined();
  });

  it("escapes raw HTML and strips unsafe href protocols in live wordsHast", () => {
    const markdown = [
      "<script>alert(1)</script>",
      '<img src="x" onerror="alert(1)">',
      "[bad](javascript:alert(1))",
      "[file](file:///etc/passwd)",
      "[good](https://kingscode.dev)",
    ].join("\n\n");

    const tree = wordsHast(markdown, SAFE_WORDS_OPTIONS);
    const html = toHtml(tree);
    const elements = collectElements(tree);

    expect(elements.some((el) => el.tagName === "script")).toBe(false);
    expect(elements.some((el) => el.tagName === "img")).toBe(false);
    expect(html).not.toContain("<script>");
    expect(html).not.toContain("javascript:");
    expect(html).not.toContain('href="file://');
    expect(
      elements.some((el) => el.tagName === "a" && el.properties?.href === "https://kingscode.dev"),
    ).toBe(true);
  });

  it("drops remote file:// hosts and authored data-local-href attributes", () => {
    const markdown = [
      "[remote](file://attacker.test/share/secret.txt)",
      '<a data-local-href="/etc/passwd">forged</a>',
    ].join("\n\n");

    for (const tree of [
      renderSafeMarkdownHast(markdown) as Root,
      wordsHast(markdown, SAFE_WORDS_OPTIONS),
      wordsHast(markdown, { ...SAFE_WORDS_OPTIONS, escapeHtml: false }),
    ]) {
      const html = toHtml(tree);
      const elements = collectElements(tree);
      expect(html).not.toContain('href="file://');
      expect(elements.every((el) => el.properties?.dataLocalHref === undefined)).toBe(true);
      expect(elements.every((el) => el.properties?.href === undefined)).toBe(true);
    }
  });
});
