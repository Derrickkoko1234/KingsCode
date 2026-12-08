import type { Bot } from "@kingscode/protocol";

interface MarkdownLine {
  readonly text: string;
  readonly ending: string;
  readonly fenced: boolean;
}

function scanMarkdown(markdown: string) {
  let fence: { marker: string; length: number; index: number } | undefined;
  const lines: MarkdownLine[] = [];
  for (const raw of markdown.match(/[^\r\n]*(?:\r\n|\r|\n)|[^\r\n]+$/g) ?? []) {
    const ending = raw.match(/(?:\r\n|\r|\n)$/)?.[0] ?? "";
    const text = raw.slice(0, raw.length - ending.length);
    const marker = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(text);
    const run = marker?.[1];
    const rest = marker?.[2] ?? "";
    const wasFenced = fence !== undefined;
    if (run && fence === undefined && (run.startsWith("~") || !rest.includes("`"))) {
      fence = { marker: run.charAt(0), length: run.length, index: lines.length };
    } else if (
      run &&
      fence &&
      run.startsWith(fence.marker) &&
      run.length >= fence.length &&
      !rest.trim()
    ) {
      fence = undefined;
    }
    lines.push({ text, ending, fenced: wasFenced || fence !== undefined });
  }
  return {
    lines,
    newline: lines.find((line) => line.ending)?.ending ?? "\n",
    openFence: fence?.index,
  };
}

interface MemoryNotes {
  readonly notes: ReadonlyArray<string>;
  readonly lines: ReadonlyArray<MarkdownLine>;
  readonly noteLines: ReadonlyArray<number>;
  readonly newline: string;
  readonly openFence: number | undefined;
}

export function parseMemoryNotes(markdown: string): MemoryNotes {
  const source = scanMarkdown(markdown);
  const notes: string[] = [];
  const noteLines: number[] = [];
  source.lines.forEach((line, index) => {
    if (line.fenced || !line.text.startsWith("- ")) return;
    const note = line.text.slice(2).trim();
    if (note.length === 0) return;
    notes.push(note);
    noteLines.push(index);
  });
  return { ...source, notes, noteLines };
}

export function serializeMemoryNotes(parsed: MemoryNotes, notes: ReadonlyArray<string>): string {
  const lines = parsed.lines.map((line) => line.text + line.ending);
  parsed.noteLines.forEach((lineIndex, noteIndex) => {
    const note = notes[noteIndex];
    if (note === parsed.notes[noteIndex]) return;
    lines[lineIndex] =
      note === undefined ? "" : `- ${note}${parsed.lines[lineIndex]?.ending ?? ""}`;
  });
  const extra = notes.slice(parsed.notes.length);
  if (extra.length === 0) return lines.join("");

  const insertAt = parsed.openFence ?? lines.length;
  const before = lines.slice(0, insertAt).join("");
  const separator = before && !/[\r\n]$/.test(before) ? parsed.newline : "";
  const bullets = extra.map((note) => `- ${note}${parsed.newline}`).join("");
  return before + separator + bullets + lines.slice(insertAt).join("");
}

export function addMemoryNote(markdown: string, note: string): string {
  const trimmed = note.trim();
  if (trimmed.length === 0 || /[\r\n]/.test(note)) return markdown;
  const parsed = parseMemoryNotes(markdown);
  return serializeMemoryNotes(parsed, [...parsed.notes, trimmed]);
}

export function removeMemoryNote(markdown: string, index: number): string {
  const parsed = parseMemoryNotes(markdown);
  const lineIndex = parsed.noteLines[index];
  if (lineIndex === undefined) return markdown;
  return parsed.lines.map((line, at) => (at === lineIndex ? "" : line.text + line.ending)).join("");
}

const SOUL_HEADINGS = {
  purpose: "Purpose",
  howIWork: "How I work",
  rules: "Rules",
  style: "Style",
} as const;

type SoulBodyKey = keyof typeof SOUL_HEADINGS;
type SoulFields = Readonly<Record<"title" | SoulBodyKey, string>>;
const SOUL_BODY_KEYS = Object.keys(SOUL_HEADINGS) as SoulBodyKey[];

interface SoulRange {
  readonly start: number;
  readonly end: number;
}

export interface SoulSections extends SoulFields {
  readonly hasCustomSections: boolean;
  // Keep the source lines so edits only replace the fields that changed.
  readonly source: {
    readonly lines: ReadonlyArray<MarkdownLine>;
    readonly newline: string;
    readonly appendAt: number;
    readonly fields: SoulFields;
    readonly ranges: Partial<Record<keyof SoulFields, SoulRange>>;
  };
}

export function parseSoulSections(markdown: string): SoulSections {
  const { lines, newline, openFence } = scanMarkdown(markdown);
  const fields = { title: "", purpose: "", howIWork: "", rules: "", style: "" };
  const ranges: Partial<Record<keyof SoulFields, SoulRange>> = {};
  const headings = lines.flatMap((line, index) => {
    const heading = line.fenced ? null : /^ {0,3}(#{1,6})(?:[ \t]+(.*)|$)/.exec(line.text);
    if (heading === null) return [];
    const text = (heading[2] ?? "").replace(/(?:^|[ \t]+)#+[ \t]*$/, "").trim();
    return [{ index, level: heading[1]?.length, text }];
  });
  const sections = headings.filter((heading) => heading.level === 1 || heading.level === 2);
  let hasCustomSections =
    headings.length !== sections.length ||
    lines.slice(0, sections[0]?.index ?? lines.length).some((line) => line.text.trim());

  sections.forEach((heading, index) => {
    const key =
      heading.level === 1
        ? "title"
        : SOUL_BODY_KEYS.find(
            (name) => SOUL_HEADINGS[name].toLowerCase() === heading.text.toLowerCase(),
          );
    if (key === undefined || ranges[key] !== undefined) {
      hasCustomSections = true;
      return;
    }

    const nextHeading = sections[index + 1]?.index ?? lines.length;
    const body = lines.slice(heading.index + 1, nextHeading);
    const first = body.findIndex((line) => line.text.trim() !== "");
    if (key === "title") {
      fields.title = heading.text;
      ranges.title = { start: heading.index, end: heading.index + 1 };
      if (first !== -1) hasCustomSections = true;
      return;
    }

    const start = heading.index + 1 + Math.max(first, 0);
    const end =
      first === -1
        ? start
        : heading.index + 2 + body.findLastIndex((line) => line.text.trim() !== "");
    ranges[key] = { start, end };
    fields[key] = lines
      .slice(start, end)
      .map((line) => line.text)
      .join("\n");
  });

  const appendAt =
    openFence === undefined
      ? lines.length
      : (sections.findLast((heading) => heading.index < openFence && heading.level === 2)?.index ??
        openFence);
  return { ...fields, hasCustomSections, source: { lines, newline, appendAt, fields, ranges } };
}

export function serializeSoulSections(
  sections: SoulFields & Partial<Pick<SoulSections, "source">>,
): string {
  const { source } = sections;
  const newline = source?.newline ?? "\n";
  const lines = source?.lines.map((line) => line.text + line.ending) ?? [];
  const additions: string[] = [];
  const edits: Array<SoulRange & { text: string }> = [];

  for (const key of ["title", ...SOUL_BODY_KEYS] as const) {
    const value = sections[key];
    if (value === source?.fields[key]) continue;
    const range = source?.ranges[key];
    if (range === undefined) {
      if (key !== "title" && value.trim() !== "") {
        additions.push(
          `## ${SOUL_HEADINGS[key]}${newline}${newline}${value.replace(/\r\n?|\n/g, newline)}`,
        );
      }
      continue;
    }

    const emptySection = range.start === range.end;
    const text =
      key === "title" && value ? `# ${value.trim()}` : value.replace(/\r\n?|\n/g, newline);
    const prefix = emptySection && source?.lines[range.start - 1]?.ending === "" ? newline : "";
    const suffix = emptySection ? newline : (source?.lines[range.end - 1]?.ending ?? "");
    edits.push({ ...range, text: text ? `${prefix}${text}${suffix}` : "" });
  }

  if (additions.length > 0) {
    const at = source?.appendAt ?? 0;
    const previous = source?.lines[at - 1];
    const prefix =
      previous === undefined ? "" : (previous.ending || newline) + (previous.ending ? "" : newline);
    const suffix = at < lines.length ? newline + newline : newline;
    edits.push({
      start: at,
      end: at,
      text:
        (previous?.ending && !previous.text.trim() ? "" : prefix) +
        additions.join(newline + newline) +
        suffix,
    });
  }

  for (const edit of edits.toReversed().sort((a, b) => b.start - a.start || b.end - a.end)) {
    lines.splice(edit.start, edit.end - edit.start, edit.text);
  }
  const body = lines.join("");
  const newTitle = source?.ranges.title === undefined ? sections.title.trim() : "";
  return newTitle ? `# ${newTitle}${newline}${body ? newline + body : ""}` : body;
}

export function normalizeSkillFileName(input: string): string {
  const lowercase = input.trim().toLowerCase();
  if (isValidSkillFileName(lowercase)) return lowercase;
  const stem = lowercase
    .replace(/\.md$/, "")
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return stem === "" ? "" : `${stem}.md`;
}

export function isValidSkillFileName(name: string): boolean {
  return /^[a-z0-9-]+\.md$/.test(name);
}

export function capabilitySummaryBadges(bot: Pick<Bot, "projectIds" | "tools">) {
  return {
    projectCount: bot.projectIds.length,
    github: bot.tools.github.write ? "write" : bot.tools.github.read ? "read" : "off",
    network: bot.tools.network,
    workers: bot.tools.code.workers,
  } as const;
}
