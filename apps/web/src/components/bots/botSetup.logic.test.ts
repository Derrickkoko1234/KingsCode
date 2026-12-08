import type { BotTools } from "@kingscode/protocol";
import { describe, expect, it } from "vite-plus/test";

import {
  addMemoryNote,
  capabilitySummaryBadges,
  isValidSkillFileName,
  normalizeSkillFileName,
  parseMemoryNotes,
  parseSoulSections,
  removeMemoryNote,
  serializeMemoryNotes,
  serializeSoulSections,
} from "./botSetup.logic";

describe("Memory notes", () => {
  const markdown =
    "# Memory\r\n\r\n- prefers small PRs  \r\n\r\n## Context\r\nOther notes\r\n- uses tabs";

  it("round-trips headers, prose, whitespace and mixed line endings exactly", () => {
    const mixed = `${markdown}\n\n- \n* other bullet\r\n  - nested\n`;
    const parsed = parseMemoryNotes(mixed);
    expect(parsed.notes).toEqual(["prefers small PRs", "uses tabs"]);
    expect(serializeMemoryNotes(parsed, parsed.notes)).toBe(mixed);
    expect(serializeMemoryNotes(parseMemoryNotes(""), [])).toBe("");
  });

  it("updates note slots without moving intervening Markdown", () => {
    const parsed = parseMemoryNotes(markdown);
    expect(serializeMemoryNotes(parsed, ["prefers small PRs", "uses spaces", "likes tests"])).toBe(
      "# Memory\r\n\r\n- prefers small PRs  \r\n\r\n## Context\r\nOther notes\r\n- uses spaces\r\n- likes tests\r\n",
    );
    expect(serializeMemoryNotes(parsed, [])).toBe(
      "# Memory\r\n\r\n\r\n## Context\r\nOther notes\r\n",
    );
  });

  it("appends a trimmed, single-line note to empty and unterminated files", () => {
    expect(addMemoryNote("", "  likes tests \t")).toBe("- likes tests\n");
    expect(addMemoryNote("# Memory", "likes tests")).toBe("# Memory\n- likes tests\n");
    expect(addMemoryNote(markdown, "likes tests")).toBe(`${markdown}\r\n- likes tests\r\n`);
  });

  it.each(["", "   ", "two\nlines", "two\rlines", "note\r\n"])(
    "leaves the file alone for invalid input %j",
    (note) => expect(addMemoryNote(markdown, note)).toBe(markdown),
  );

  it("removes the indexed occurrence even when different sections repeat the same note", () => {
    const repeated = "# Memory\n- same\n\n## Another\n- same\n- stays";
    expect(removeMemoryNote(repeated, 0)).toBe("# Memory\n\n## Another\n- same\n- stays");
    expect(removeMemoryNote(repeated, 1)).toBe("# Memory\n- same\n\n## Another\n- stays");
    expect(removeMemoryNote(repeated, 2)).toBe("# Memory\n- same\n\n## Another\n- same\n");
  });

  it.each([-1, 2, 0.5, NaN])("ignores an out-of-range note index %s", (index) => {
    expect(removeMemoryNote(markdown, index)).toBe(markdown);
  });

  it("preserves bullets inside code fences, including an unfinished fence", () => {
    const fenced = "# Memory\n- first\n````md\n- example\n```\n- still fenced\n````\n- second\n";
    const unfinished = `${fenced}~~~text\n- another example`;
    expect(parseMemoryNotes(unfinished).notes).toEqual(["first", "second"]);
    expect(addMemoryNote(unfinished, "third")).toBe(`${fenced}- third\n~~~text\n- another example`);
  });
});

describe("Soul sections", () => {
  it("builds idiomatic Markdown with the standard headings in order", () => {
    const markdown = serializeSoulSections({
      title: "Reviewer",
      purpose: "Review pull requests.",
      howIWork: "Read the diff.",
      rules: "- Never merge.\n- Explain blocking issues.",
      style: "Be brief.",
    });
    expect(markdown).toBe(
      "# Reviewer\n\n## Purpose\n\nReview pull requests.\n\n## How I work\n\nRead the diff.\n\n## Rules\n\n- Never merge.\n- Explain blocking issues.\n\n## Style\n\nBe brief.\n",
    );
    expect(parseSoulSections(markdown)).toMatchObject({
      title: "Reviewer",
      purpose: "Review pull requests.",
      howIWork: "Read the diff.",
      rules: "- Never merge.\n- Explain blocking issues.",
      style: "Be brief.",
      hasCustomSections: false,
    });
  });

  it("round-trips files with reordered, custom and duplicate headings and a preamble", () => {
    const markdown =
      "<!-- preamble -->\r\n# Reviewer #\r\n\r\n## Style\nBrief.  \n## References\r\n1. The docs\r\n## PURPOSE\r\nRead the diff.\r\n## Purpose\nDuplicate purpose\n# Appendix\nMore notes";
    const parsed = parseSoulSections(markdown);
    expect(parsed).toMatchObject({
      title: "Reviewer",
      purpose: "Read the diff.",
      style: "Brief.  ",
      hasCustomSections: true,
    });
    expect(serializeSoulSections(parsed)).toBe(markdown);
    expect(serializeSoulSections({ ...parsed, style: "Short.\nUse bullets." })).toBe(
      markdown.replace("Brief.  ", "Short.\r\nUse bullets."),
    );
  });

  it("keeps fenced headings and nested sections in the surrounding field", () => {
    const rules = "```md\n## Example\n```\n\n### Exceptions\nAsk first.";
    const markdown = `# Tester\n\n## Rules\n\n${rules}\n\n## Style\nPlain."`;
    const parsed = parseSoulSections(markdown);
    expect(parsed.rules).toBe(rules);
    expect(parsed.hasCustomSections).toBe(true);
    expect(serializeSoulSections(parsed)).toBe(markdown);
  });

  it("writes into empty sections and appends missing headings without altering existing ones", () => {
    const parsed = parseSoulSections("# Reviewer\n\n## Rules\n\n## Style");
    expect(
      serializeSoulSections({ ...parsed, rules: "Ask first.", howIWork: "Read the diff." }),
    ).toBe("# Reviewer\n\n## Rules\nAsk first.\n\n## Style\n\n## How I work\n\nRead the diff.\n");
    expect(serializeSoulSections({ ...parsed, style: "Keep it short." })).toBe(
      "# Reviewer\n\n## Rules\n\n## Style\nKeep it short.\n",
    );
  });

  it("keeps non-section prose and empty files intact and lets structured edits extend them", () => {
    const notes = "<!-- preamble -->\nUnstructured instructions";
    expect(serializeSoulSections(parseSoulSections(""))).toBe("");
    expect(parseSoulSections(notes).hasCustomSections).toBe(true);
    expect(serializeSoulSections(parseSoulSections(notes))).toBe(notes);
    expect(serializeSoulSections({ ...parseSoulSections(notes), purpose: "Review tests." })).toBe(
      `${notes}\n\n## Purpose\n\nReview tests.\n`,
    );
  });

  it("places new fields before an unfinished code fence", () => {
    const markdown = "# Reviewer\n\n## Rules\n```md\n## Example";
    const parsed = parseSoulSections(markdown);
    expect(serializeSoulSections(parsed)).toBe(markdown);
    expect(serializeSoulSections({ ...parsed, purpose: "Review tests." })).toBe(
      "# Reviewer\n\n## Purpose\n\nReview tests.\n\n## Rules\n```md\n## Example",
    );
  });
});

describe("Skill filenames", () => {
  it.each([
    ["PR Review", "pr-review.md"],
    [" deploy CHECKLIST.MD  ", "deploy-checklist.md"],
    ["Ship v2 / CI_checks!", "ship-v2-ci-checks.md"],
    ["already-valid-123.md", "already-valid-123.md"],
    ["---.md", "---.md"],
    ["...", ""],
    ["  .md ", ""],
    ["", ""],
  ])("normalizes %j into %j", (input, output) => {
    expect(normalizeSkillFileName(input)).toBe(output);
    if (output) expect(isValidSkillFileName(output)).toBe(true);
  });

  it.each(["a.md", "123.md", "long-name.md", "-.md"])("accepts daemon-valid name %j", (name) => {
    expect(isValidSkillFileName(name)).toBe(true);
  });

  it.each([
    "",
    ".md",
    "..md",
    "../review.md",
    "/review.md",
    "review\\file.md",
    "review",
    "review.MD",
    "Review.md",
    "with space.md",
    "with_underscore.md",
    "café.md",
    "review.md.txt",
    "review.md\n",
  ])("rejects daemon-invalid name %j", (name) => expect(isValidSkillFileName(name)).toBe(false));
});

describe("Capability summary badges", () => {
  const tools: BotTools = {
    github: { read: false, write: false },
    code: { workers: false },
    mcpServers: [],
    hostMcpServers: false,
    network: false,
  };

  it("shows unrestricted project scope and disabled tools", () => {
    expect(capabilitySummaryBadges({ projectIds: [], tools })).toEqual({
      projectCount: 0,
      github: "off",
      network: false,
      workers: false,
    });
  });

  it("shows read-only GitHub and the size of scoped access", () => {
    const bot = {
      projectIds: ["a", "b"],
      tools: { ...tools, github: { read: true, write: false } },
    };
    expect(capabilitySummaryBadges(bot)).toMatchObject({ projectCount: 2, github: "read" });
  });

  it("surfaces GitHub write access regardless of the read flag", () => {
    const bot = {
      projectIds: ["a"],
      tools: {
        ...tools,
        github: { read: false, write: true },
        code: { workers: true },
        network: true,
      },
    };
    expect(capabilitySummaryBadges(bot)).toEqual({
      projectCount: 1,
      github: "write",
      network: true,
      workers: true,
    });
  });
});
