import { githubHeadingSlug } from "./markdownFragments";

// Link/footnote definitions, footnote references, and container directives can tie distant blocks together.
const DOCUMENT_WIDE_SYNTAX = /^ {0,3}(?:\[[^\]\n]+\]:|:::)|\[\^/m;
// A backtick fence's info string cannot contain a backtick, so "```a``` is inline" is a code span.
const FENCE_PATTERN = /^ {0,3}(`{3,}(?![^`\n]*`)|~{3,})/;
// After a blank line these still continue the previous block: a list item or indented content.
const CONTINUATION_PATTERN = /^(?:[ \t]|(?:[-*+]|\d{1,9}[.)])(?:[ \t]|$))/;
// Claude insight fences render as one callout, so they stay in one block until the closing rule.
const INSIGHT_OPEN_PATTERN = /^( {0,3})(`?)★ Insight[ \t]+─{3,}\2[ \t]*$/u;
const INSIGHT_CLOSE_PATTERN = /^( {0,3})(`?)─{3,}\2[ \t]*$/u;
// An ATX heading, also inside a list item or blockquote; group 1 is its text.
const ATX_HEADING_PATTERN =
  /^(?:[ \t]*(?:>|[-*+](?=[ \t])|\d{1,9}[.)](?=[ \t])))*[ \t]*#{1,6}(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$/;
// Setext headings may span a paragraph and containers, so leave their parsing to the renderer.
const SETEXT_UNDERLINE_PATTERN =
  /^(?:[ \t]*(?:>|[-*+](?=[ \t])|\d{1,9}[.)](?=[ \t])))*[ \t]*(?:=+|-+)[ \t]*$/;
// Display math fence opener at the start of a block line.
const MATH_OPEN_PATTERN = /^ {0,3}\$\$/;
// Block-level HTML start (CommonMark HTML block lines begin with up to 3 spaces then `<`).
const HTML_BLOCK_LINE_START = /^ {0,3}<(?:[A-Za-z!?/])/;
// HTML tags, comments, CDATA, and processing instructions.
const HTML_TOKEN_PATTERN =
  /<!--|<!\[CDATA\[|<\?|<(\/?)([A-Za-z][\w:-]*)((?:\s+[^\s"'>/=]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s"'=<>`]+))?)*)\s*(\/?)>/g;
// Multi-line HTML opening tag that hasn't closed its `>` on this line yet.
const HTML_UNCLOSED_OPEN_TAG_PATTERN = /^ {0,3}<([A-Za-z][\w:-]*)(?:\s[^>]*)?$/;
// Inline code spans so `<tag>` inside backticks never opens an HTML block.
const INLINE_CODE_SPAN_PATTERN = /(`+)[\s\S]*?\1/g;

const HTML_VOID_TAGS = new Set([
  "area",
  "base",
  "br",
  "col",
  "embed",
  "hr",
  "img",
  "input",
  "link",
  "meta",
  "param",
  "source",
  "track",
  "wbr",
]);

// CommonMark type-1 raw HTML blocks can contain blank lines and unescaped `<` until their end tag.
const HTML_RAW_BLOCK_TAGS = new Set(["pre", "script", "style", "textarea"]);

// Tags that close an open `<p>` in HTML tokenization (matching `wordsHast.ts`) and can therefore
// remain open across blank lines even when written mid-line.
const HTML_BLOCK_CLOSING_TAGS = new Set([
  "address",
  "article",
  "aside",
  "blockquote",
  "center",
  "details",
  "dialog",
  "dir",
  "div",
  "dl",
  "fieldset",
  "figcaption",
  "figure",
  "footer",
  "form",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "header",
  "hgroup",
  "hr",
  "li",
  "listing",
  "main",
  "menu",
  "nav",
  "ol",
  "p",
  "plaintext",
  "pre",
  "search",
  "section",
  "summary",
  "table",
  "ul",
  "xmp",
  "dd",
  "dt",
]);

interface HtmlBlockState {
  rawCloser: string | null;
  openTagName: string | null;
  svgDepth: number;
  readonly stack: string[];
}

function isHtmlOpen(state: HtmlBlockState): boolean {
  return state.rawCloser !== null || state.openTagName !== null || state.stack.length > 0;
}

function endsWithUnescapedMathClose(line: string): boolean {
  let end = line.length;
  while (end > 0 && (line[end - 1] === " " || line[end - 1] === "\t")) {
    end -= 1;
  }
  if (end < 2 || line[end - 1] !== "$" || line[end - 2] !== "$") {
    return false;
  }
  let backslashes = 0;
  for (let index = end - 3; index >= 0 && line[index] === "\\"; index -= 1) {
    backslashes += 1;
  }
  return backslashes % 2 === 0;
}

function findCaseInsensitiveRawEnd(line: string, rawCloser: string, fromIndex: number): number {
  if (rawCloser === "-->" || rawCloser === "]]>" || rawCloser === "?>") {
    const idx = line.indexOf(rawCloser, fromIndex);
    return idx === -1 ? -1 : idx + rawCloser.length;
  }
  const lower = line.toLowerCase();
  const prefix = `</${rawCloser}`;
  let searchFrom = fromIndex;
  while (searchFrom < lower.length) {
    const idx = lower.indexOf(prefix, searchFrom);
    if (idx === -1) return -1;
    let cursor = idx + prefix.length;
    while (cursor < lower.length && (lower[cursor] === " " || lower[cursor] === "\t")) {
      cursor += 1;
    }
    if (lower[cursor] === ">") {
      return cursor + 1;
    }
    searchFrom = idx + prefix.length;
  }
  return -1;
}

function scanHtmlLine(line: string, state: HtmlBlockState): void {
  let cursor = 0;

  if (state.openTagName !== null) {
    const closeAngle = line.indexOf(">");
    if (closeAngle === -1) return;
    const pendingTag = state.openTagName;
    state.openTagName = null;
    const isSelfClosing = closeAngle > 0 && line[closeAngle - 1] === "/";
    if (HTML_RAW_BLOCK_TAGS.has(pendingTag)) {
      state.rawCloser = pendingTag;
    } else if (!HTML_VOID_TAGS.has(pendingTag) && !(state.svgDepth > 0 && isSelfClosing)) {
      state.stack.push(pendingTag);
      if (pendingTag === "svg") {
        state.svgDepth += 1;
      }
    }
    cursor = closeAngle + 1;
  }

  if (state.rawCloser !== null) {
    const endIdx = findCaseInsensitiveRawEnd(line, state.rawCloser, cursor);
    if (endIdx === -1) return;
    state.rawCloser = null;
    cursor = endIdx;
  }

  const remaining = cursor === 0 ? line : line.slice(cursor);
  if (!remaining.includes("<")) return;

  // Strip inline code spans so literal tags like `<details>` inside backticks are ignored.
  const lineStartsWithHtmlBlock = cursor === 0 && HTML_BLOCK_LINE_START.test(line);
  const scannable = remaining.includes("`")
    ? remaining.replace(INLINE_CODE_SPAN_PATTERN, (span) => " ".repeat(span.length))
    : remaining;

  let scanOffset = 0;
  while (scanOffset < scannable.length) {
    HTML_TOKEN_PATTERN.lastIndex = scanOffset;
    const match = HTML_TOKEN_PATTERN.exec(scannable);
    if (!match) break;
    const token = match[0];
    const tokenEnd = match.index + token.length;

    if (token === "<!--") {
      const endIdx = findCaseInsensitiveRawEnd(scannable, "-->", tokenEnd);
      if (endIdx === -1) {
        state.rawCloser = "-->";
        return;
      }
      scanOffset = endIdx;
      continue;
    }
    if (token === "<![CDATA[") {
      const endIdx = findCaseInsensitiveRawEnd(scannable, "]]>", tokenEnd);
      if (endIdx === -1) {
        state.rawCloser = "]]>";
        return;
      }
      scanOffset = endIdx;
      continue;
    }
    if (token === "<?") {
      const endIdx = findCaseInsensitiveRawEnd(scannable, "?>", tokenEnd);
      if (endIdx === -1) {
        state.rawCloser = "?>";
        return;
      }
      scanOffset = endIdx;
      continue;
    }

    const isClosing = Boolean(match[1]);
    const tagName = match[2]!.toLowerCase();
    const isSelfClosing = Boolean(match[4]);

    if (isClosing) {
      const at = state.stack.lastIndexOf(tagName);
      if (at >= 0) {
        for (let index = at; index < state.stack.length; index += 1) {
          if (state.stack[index] === "svg") {
            state.svgDepth = Math.max(0, state.svgDepth - 1);
          }
        }
        state.stack.length = at;
      }
      scanOffset = tokenEnd;
      continue;
    }

    if (HTML_RAW_BLOCK_TAGS.has(tagName) && (lineStartsWithHtmlBlock || state.stack.length > 0)) {
      const endIdx = findCaseInsensitiveRawEnd(scannable, tagName, tokenEnd);
      if (endIdx === -1) {
        state.rawCloser = tagName;
        return;
      }
      scanOffset = endIdx;
      continue;
    }

    if (
      !tagName.includes(":") &&
      !HTML_VOID_TAGS.has(tagName) &&
      !(state.svgDepth > 0 && isSelfClosing) &&
      (state.stack.length > 0 ||
        lineStartsWithHtmlBlock ||
        HTML_BLOCK_CLOSING_TAGS.has(tagName) ||
        tagName === "svg")
    ) {
      state.stack.push(tagName);
      if (tagName === "svg") {
        state.svgDepth += 1;
      }
    }
    scanOffset = tokenEnd;
  }

  // Handle a multi-line opening tag like `<details\n  open>` whose `>` hasn't arrived yet.
  if (
    cursor === 0 &&
    state.rawCloser === null &&
    !scannable.includes(">") &&
    HTML_UNCLOSED_OPEN_TAG_PATTERN.test(scannable)
  ) {
    const openMatch = HTML_UNCLOSED_OPEN_TAG_PATTERN.exec(scannable);
    const tagName = openMatch?.[1]?.toLowerCase();
    if (tagName && !tagName.includes(":") && !HTML_VOID_TAGS.has(tagName)) {
      state.openTagName = tagName;
    }
  }
}

// Inline syntax and path/directive colons need the renderer before a heading's slug is known.
const HEADING_INLINE_SYNTAX_PATTERN = /[`*_~[\]<&\\!$]|:(?!\s|$)/;

/**
 * The text a heading renders as, when that is knowable without the renderer: plain text plus
 * inline code spans, whose content is literal (CommonMark trims one space from each side when
 * both are present). Returns `null` for any other inline syntax or an unmatched backtick run.
 */
function headingPlainText(headingText: string): string | null {
  let text = "";
  let index = 0;
  while (index < headingText.length) {
    const open = headingText.indexOf("`", index);
    const outside = open === -1 ? headingText.slice(index) : headingText.slice(index, open);
    if (HEADING_INLINE_SYNTAX_PATTERN.test(outside)) return null;
    text += outside;
    if (open === -1) break;
    let openEnd = open;
    while (headingText[openEnd] === "`") openEnd += 1;
    const runLength = openEnd - open;
    // A span closes at the next backtick run of exactly the same length.
    let close = -1;
    let search = openEnd;
    while (close === -1) {
      const next = headingText.indexOf("`", search);
      if (next === -1) return null;
      let nextEnd = next;
      while (headingText[nextEnd] === "`") nextEnd += 1;
      if (nextEnd - next === runLength) close = next;
      search = nextEnd;
    }
    let content = headingText.slice(openEnd, close);
    if (content.length >= 2 && content.startsWith(" ") && content.endsWith(" ")) {
      if (!/^ +$/.test(content)) content = content.slice(1, -1);
    }
    text += content;
    index = close + runLength;
  }
  return text;
}

/**
 * Cuts Markdown at blank lines that close every open block, so each piece renders exactly as it
 * would inside the whole text. Closed display math (`$$`) and closed HTML blocks stay self-contained
 * rather than disabling splitting for the entire message; only an unclosed construct merges across
 * blank lines into the trailing active block. Returns `null` when the text uses document-wide
 * syntax (link/footnote definitions, footnote references, container directives, or headings whose
 * deduplicated slugs require whole-document parsing).
 */
export function splitMarkdownBlocks(text: string): string[] | null {
  // remark-parse strips a leading BOM before recognizing the first heading.
  if (text.startsWith("\ufeff") || text.includes("\r") || DOCUMENT_WIDE_SYNTAX.test(text))
    return null;
  const blocks: string[] = [];
  let blockStart = 0;
  let lineStart = 0;
  let fence: string | null = null;
  let fenceIndent = 0;
  let inMathBlock = false;
  const htmlState: HtmlBlockState = {
    rawCloser: null,
    openTagName: null,
    svgDepth: 0,
    stack: [],
  };
  let afterBlankLine = false;
  let insightIndent: string | null = null;
  const headingKeys = new Set<string>();
  const needsWholeHeading = (headingText: string | undefined) => {
    if (headingText === undefined) return false;
    const plainText = headingPlainText(headingText);
    if (plainText === null) return true;
    const key = githubHeadingSlug(plainText);
    if (!key) return false;
    if (headingKeys.has(key)) return true;
    headingKeys.add(key);
    return false;
  };
  const headingNeedsWholeDocument = (line: string, mayUnderline = true) =>
    (mayUnderline && SETEXT_UNDERLINE_PATTERN.test(line)) ||
    needsWholeHeading(ATX_HEADING_PATTERN.exec(line)?.[1]);
  // Only a line right after paragraph text can underline it; elsewhere "---" is a thematic break.
  let afterContentLine = false;
  for (const line of text.split("\n")) {
    const opener = FENCE_PATTERN.exec(line)?.[1];
    const mayUnderline = afterContentLine;
    afterContentLine = false;
    if (fence !== null) {
      // A line left of an indented fence may end the list item holding it, which isn't tracked.
      if (/\S/.test(line.slice(0, fenceIndent))) {
        const rest = text.slice(lineStart).split("\n");
        for (const restLine of rest) {
          if (headingNeedsWholeDocument(restLine)) return null;
        }
        break;
      }
      if (
        opener &&
        opener[0] === fence[0] &&
        opener.length >= fence.length &&
        line.trim() === opener
      ) {
        fence = null;
      }
    } else if (inMathBlock) {
      if (line.trim() === "") {
        afterBlankLine = true;
      } else {
        // When math rendering is disabled, lines inside `$$` still parse as ordinary markdown.
        if (headingNeedsWholeDocument(line, mayUnderline)) return null;
        afterContentLine = true;
        if (endsWithUnescapedMathClose(line)) {
          inMathBlock = false;
          afterBlankLine = false;
        }
      }
    } else if (htmlState.rawCloser !== null || htmlState.openTagName !== null) {
      scanHtmlLine(line, htmlState);
      if (!isHtmlOpen(htmlState)) {
        afterBlankLine = false;
      }
    } else if (insightIndent !== null && INSIGHT_CLOSE_PATTERN.exec(line)?.[1] === insightIndent) {
      insightIndent = null;
      afterBlankLine = false;
    } else if (line.trim() === "") {
      afterBlankLine = true;
    } else {
      if (headingNeedsWholeDocument(line, mayUnderline)) return null;
      const isMathOpener = MATH_OPEN_PATTERN.test(line);
      afterContentLine = opener === undefined && !isMathOpener;
      if (
        afterBlankLine &&
        insightIndent === null &&
        !isHtmlOpen(htmlState) &&
        lineStart > blockStart &&
        !CONTINUATION_PATTERN.test(line)
      ) {
        blocks.push(text.slice(blockStart, lineStart));
        blockStart = lineStart;
      }
      afterBlankLine = false;
      if (insightIndent === null) insightIndent = INSIGHT_OPEN_PATTERN.exec(line)?.[1] ?? null;
      if (opener) {
        fence = opener;
        fenceIndent = line.indexOf(opener);
      } else if (isMathOpener) {
        const restAfterOpen = line.replace(MATH_OPEN_PATTERN, "");
        inMathBlock = !endsWithUnescapedMathClose(restAfterOpen);
      } else {
        scanHtmlLine(line, htmlState);
      }
    }
    lineStart += line.length + 1;
  }
  blocks.push(text.slice(blockStart));
  return blocks;
}
