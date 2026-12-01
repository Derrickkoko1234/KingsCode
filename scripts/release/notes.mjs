#!/usr/bin/env node
// Writes a release's notes in the style of T3 Code's releases: a headline with change and
// contributor counts, up to seven user-facing highlights, the contributors, and GitHub's generated
// changelog folded into a <details> block. Also writes the highlights alone, which become the
// in-app update notes (latest.json).
//
// Highlights are written by Claude when ANTHROPIC_API_KEY is set; otherwise (or if that call fails)
// they fall back to the newest commit subjects, so a release is never blocked on it.
//
//   node notes.mjs --repo owner/name --sha <commit> --tag v1.2.3 [--previous-tag v1.2.2]
//     --version 1.2.3 --channel stable|beta --out notes.md --highlights-out highlights.md
//
// Needs `git` (with full history) and an authenticated `gh` (GH_TOKEN) on PATH.

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import { parseArgs } from "node:util";

import Anthropic from "@anthropic-ai/sdk";
import { zodOutputFormat } from "@anthropic-ai/sdk/helpers/zod";
import { z } from "zod";

const MAX_HIGHLIGHTS = 7;

const { values: args } = parseArgs({
  options: {
    repo: { type: "string" },
    sha: { type: "string" },
    tag: { type: "string" },
    "previous-tag": { type: "string", default: "" },
    version: { type: "string" },
    channel: { type: "string" },
    out: { type: "string" },
    "highlights-out": { type: "string" },
  },
});
for (const required of ["repo", "sha", "tag", "version", "channel", "out", "highlights-out"]) {
  if (!args[required]) {
    console.error(`error: --${required} is required`);
    process.exit(1);
  }
}
const previousTag = args["previous-tag"] || null;

function run(command, commandArgs) {
  return execFileSync(command, commandArgs, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
}

/** Commits in this release, newest first, without merge commits. */
function readCommits() {
  const range = previousTag ? `${previousTag}..${args.sha}` : args.sha;
  return run("git", ["log", "--no-merges", "--format=%H%x1f%s%x1f%b%x1e", range])
    .split("\x1e")
    .map((record) => record.trim())
    .filter(Boolean)
    .map((record) => {
      const [hash = "", subject = "", body = ""] = record.split("\x1f");
      return { hash, subject: subject.trim(), body: body.trim() };
    });
}

/** GitHub logins of the commit authors in this release (bots excluded). */
function readContributors() {
  const endpoint = previousTag
    ? `repos/${args.repo}/compare/${previousTag}...${args.sha}?per_page=100`
    : `repos/${args.repo}/commits?sha=${args.sha}&per_page=100`;
  const jq = previousTag ? ".commits[].author.login // empty" : ".[].author.login // empty";
  try {
    const logins = run("gh", ["api", "--paginate", endpoint, "--jq", jq])
      .split("\n")
      .map((login) => login.trim())
      .filter((login) => login !== "" && !login.endsWith("[bot]"));
    return [...new Set(logins)].sort((left, right) => left.localeCompare(right));
  } catch (error) {
    console.log(`::warning::Could not list contributors: ${error instanceof Error ? error.message : error}`);
    return [];
  }
}

/** GitHub's own generated notes (What's Changed, New Contributors, Full Changelog link). */
function readGeneratedNotes() {
  const fields = ["-f", `tag_name=${args.tag}`, "-f", `target_commitish=${args.sha}`];
  if (previousTag) fields.push("-f", `previous_tag_name=${previousTag}`);
  try {
    const response = JSON.parse(
      run("gh", ["api", "--method", "POST", `repos/${args.repo}/releases/generate-notes`, ...fields]),
    );
    return typeof response.body === "string" ? response.body.trim() : "";
  } catch (error) {
    console.log(`::warning::Could not generate GitHub notes: ${error instanceof Error ? error.message : error}`);
    return "";
  }
}

const HighlightsSchema = z.object({
  highlights: z
    .array(
      z.object({
        title: z.string().describe("A short feature name, 2-6 words, no trailing period."),
        description: z.string().describe("One sentence on what users can now do or what improved."),
      }),
    )
    .describe(`At most ${MAX_HIGHLIGHTS} highlights, most important first.`),
});

/** Up to seven user-facing highlights written by Claude, or null when unavailable. */
async function writeHighlightsWithClaude(commits) {
  if ((process.env.ANTHROPIC_API_KEY?.trim() ?? "") === "") return null;
  const changes = commits
    .map((commit) => {
      const body = commit.body.length > 600 ? `${commit.body.slice(0, 600)}…` : commit.body;
      return body ? `- ${commit.subject}\n  ${body.replaceAll("\n", "\n  ")}` : `- ${commit.subject}`;
    })
    .join("\n");
  const client = new Anthropic();
  try {
    const response = await client.messages.parse({
      model: "claude-opus-5-5",
      max_tokens: 16000,
      output_config: { effort: "medium", format: zodOutputFormat(HighlightsSchema) },
      system:
        "You write release notes for KingsCode, a desktop app for running AI coding agents. " +
        "Given the commits in a release, pick the changes a user would notice and describe each as " +
        "a highlight: a short feature name and one plain sentence about the user-visible outcome. " +
        "Merge related commits into one highlight. Skip internal refactors, tests, CI and " +
        `dependency bumps. Return at most ${MAX_HIGHLIGHTS} highlights, most important first; ` +
        "return fewer when the release is small. Do not invent features that the commits do not describe.",
      messages: [
        {
          role: "user",
          content: `KingsCode ${args.version} contains these ${commits.length} commits:\n\n${changes}`,
        },
      ],
    });
    if (response.stop_reason !== "end_turn" || response.parsed_output === null) {
      console.log(`::warning::Claude returned no highlights (stop reason: ${response.stop_reason}).`);
      return null;
    }
    return response.parsed_output.highlights.slice(0, MAX_HIGHLIGHTS);
  } catch (error) {
    if (error instanceof Anthropic.AuthenticationError) {
      console.log("::warning::ANTHROPIC_API_KEY was rejected; using commit subjects as highlights.");
    } else if (error instanceof Anthropic.APIError) {
      console.log(`::warning::Claude API error ${error.status}; using commit subjects as highlights.`);
    } else {
      console.log(`::warning::Could not reach Claude (${error instanceof Error ? error.message : error}).`);
    }
    return null;
  }
}

/** Fallback highlights: the newest commit subjects, Conventional Commit prefixes removed. */
function highlightsFromCommits(commits) {
  return commits.slice(0, MAX_HIGHLIGHTS).map((commit) => ({
    title: "",
    description: commit.subject.replace(/^[a-z]+(\([^)]*\))?!?:\s*/i, ""),
  }));
}

function formatHighlight({ title, description }) {
  const sentence = description.trim().replace(/\.?$/, ".");
  return title.trim() ? `- **${title.trim().replace(/\.$/, "")}.** ${sentence}` : `- ${sentence}`;
}

const commits = readCommits();
const contributors = readContributors();
const generatedNotes = readGeneratedNotes();
const highlights = (await writeHighlightsWithClaude(commits)) ?? highlightsFromCommits(commits);
const highlightLines = highlights.map(formatHighlight);
const remaining = Math.max(0, commits.length - highlights.length);

const plural = (count, word) => `${count} ${word}${count === 1 ? "" : "s"}`;
const sections = [
  `**KingsCode ${args.version}** · ${plural(commits.length, "change")}` +
    (contributors.length > 0 ? ` from ${plural(contributors.length, "contributor")}` : ""),
];
if (args.channel === "beta") {
  sections.push(
    "> [!NOTE]\n> This is a **Beta** release built from `main`. Choose **Beta** in Settings → Update track to get these builds automatically.",
  );
}
if (highlightLines.length > 0) {
  sections.push(`## Highlights\n\n${highlightLines.join("\n")}`);
}
if (remaining > 0) {
  sections.push(`Plus ${plural(remaining, "more change")}.`);
}
if (contributors.length > 0) {
  sections.push(`## Contributors\n\n${contributors.map((login) => `@${login}`).join(" ")}`);
}
if (generatedNotes) {
  sections.push(`<details>\n<summary>Full changelog</summary>\n\n${generatedNotes}\n\n</details>`);
}

fs.writeFileSync(args.out, `${sections.join("\n\n")}\n`);
fs.writeFileSync(args["highlights-out"], `${highlightLines.join("\n")}\n`);
console.log(fs.readFileSync(args.out, "utf8"));
