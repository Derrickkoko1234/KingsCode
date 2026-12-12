// Lightweight offline highlighting for a single preview row or Markdown fence.
const keywords = new Set(
  "abstract as async await break case catch class const continue def default do else enum export extends finally fn for from func function if impl import in interface let match mod mut new of package private pub public raise return self static struct switch this throw try type use var while with yield".split(
    " ",
  ),
);

const literals = new Set(["true", "false", "null", "undefined", "None", "True", "False"]);
// Consume unfinished strings and comments to the boundary so repeated openers cannot rescan the tail.
const commonTokens =
  /"(?:\\[\s\S]|[^"\\\r\n])*"?|'(?:\\[\s\S]|[^'\\\r\n])*'?|`(?:\\[\s\S]|[^`\\])*`?|\b(?:0x[\da-fA-F]+|\d+(?:\.\d+)?|[a-zA-Z_]\w*)\b/u;
const slashTokens = new RegExp(
  /\/\/[^\r\n]*|\/\*[\s\S]*?(?:\*\/|$)/u.source + "|" + commonTokens.source,
  "gu",
);
const hashTokens = new RegExp(/#[^\r\n]*/u.source + "|" + commonTokens.source, "gu");

type SyntaxSpan = {
  start: number;
  end: number;
  kind: "string" | "comment" | "literal" | "keyword";
};

/** Returns colored ranges only. Unknown languages and large or dense inputs stay plain. */
export function getSyntaxSpans(text: string, hint: string, isFence = false): SyntaxSpan[] {
  if (text.length > (isFence ? 12_000 : 2_000)) return [];
  const language = hint.slice(hint.lastIndexOf(".") + 1).toLowerCase();
  const usesHash = /^(py|python|rb|ruby|sh|bash|shell|zsh|yaml|yml|toml)$/u.test(language);
  if (
    !usesHash &&
    !/^(js|jsx|mjs|cjs|javascript|ts|tsx|mts|cts|typescript|json|jsonc|rs|rust|go|java|c|h|cpp|hpp|cs|csharp|swift|kt|kotlin|dart|php|css)$/u.test(
      language,
    )
  )
    return [];

  const spans: SyntaxSpan[] = [];
  for (const match of text.matchAll(usesHash ? hashTokens : slashTokens)) {
    const token = match[0];
    const kind = /^[#/]/u.test(token)
      ? "comment"
      : /^["'`]/u.test(token)
        ? "string"
        : /^\d/u.test(token) || literals.has(token)
          ? "literal"
          : keywords.has(token)
            ? "keyword"
            : undefined;
    if (!kind) continue;
    if (spans.length >= (isFence ? 200 : 16)) return [];
    spans.push({ start: match.index, end: match.index + token.length, kind });
  }
  return spans;
}
