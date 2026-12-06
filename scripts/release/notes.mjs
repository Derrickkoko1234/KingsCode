#!/usr/bin/env node
// Writes a release's notes: a tag headline with change and contributor counts, up to seven
// user-facing highlights, a remaining-changes summary, and the full changelog folded into a
// <details> block (GitHub's native Contributors strip handles contributor avatars). Also writes
// the highlights alone, which become the in-app update notes (latest.json).
//
// Highlights come from, in order: a checked-in `release-notes/<version>.md` (bullet lines, written
// ahead of the release, e.g. with Claude in a local session); DeepSeek via DEEPSEEK_API_KEY; or the
// newest commit subjects, so a release is never blocked on either.
//
//   node notes.mjs --repo owner/name --sha <commit> --tag v1.2.3 [--previous-tag v1.2.2]
//     --version 1.2.3 --channel stable|beta --out notes.md --highlights-out highlights.md
//
// Needs `git` (with full history) and an authenticated `gh` (GH_TOKEN) on PATH.

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { buildFullChangelog, formatReleaseNotes, parseAiHighlightsResponse } from "./lib.mjs";

const MAX_HIGHLIGHTS = 7;
const DEEPSEEK_API_URL = "https://api.deepseek.com/chat/completions";
const DEEPSEEK_MODEL = "deepseek-chat";
const DEEPSEEK_TIMEOUT_MS = 60_000;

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

/** GitHub logins of the commit authors in this release (bots excluded), keyed by commit SHA. */
function readCommitAuthors() {
  const endpoint = previousTag
    ? `repos/${args.repo}/compare/${previousTag}...${args.sha}?per_page=100`
    : `repos/${args.repo}/commits?sha=${args.sha}&per_page=100`;
  const jq = previousTag
    ? '.commits[] | "\\(.sha)\\t\\(.author.login // "")"'
    : '.[] | "\\(.sha)\\t\\(.author.login // "")"';
  try {
    const commitAuthors = new Map();
    const logins = new Set();
    for (const line of run("gh", ["api", "--paginate", endpoint, "--jq", jq]).split("\n")) {
      if (line.trim() === "") continue;
      const [sha = "", rawLogin = ""] = line.split("\t");
      const login = rawLogin.trim();
      if (login === "" || login.endsWith("[bot]")) continue;
      if (sha.trim() !== "") commitAuthors.set(sha.trim(), login);
      logins.add(login);
    }
    return {
      contributors: [...logins].sort((left, right) => left.localeCompare(right)),
      commitAuthors,
    };
  } catch (error) {
    console.log(
      `::warning::Could not list contributors: ${error instanceof Error ? error.message : error}`,
    );
    return { contributors: [], commitAuthors: new Map() };
  }
}

/** GitHub's own generated notes (What's Changed, New Contributors, Full Changelog link). */
function readGeneratedNotes() {
  const fields = ["-f", `tag_name=${args.tag}`, "-f", `target_commitish=${args.sha}`];
  if (previousTag) fields.push("-f", `previous_tag_name=${previousTag}`);
  try {
    const response = JSON.parse(
      run("gh", [
        "api",
        "--method",
        "POST",
        `repos/${args.repo}/releases/generate-notes`,
        ...fields,
      ]),
    );
    return typeof response.body === "string" ? response.body.trim() : "";
  } catch (error) {
    console.log(
      `::warning::Could not generate GitHub notes: ${error instanceof Error ? error.message : error}`,
    );
    return "";
  }
}

/** Up to seven user-facing highlights written by DeepSeek, or null when unavailable. */
async function writeHighlightsWithDeepSeek(commits) {
  const apiKey = process.env.DEEPSEEK_API_KEY?.trim() ?? "";
  if (apiKey === "" || commits.length === 0) return null;
  const maxForRelease = Math.min(MAX_HIGHLIGHTS, commits.length);
  const changes = commits
    .map((commit) => {
      const body = commit.body.length > 600 ? `${commit.body.slice(0, 600)}…` : commit.body;
      return body
        ? `- ${commit.subject}\n  ${body.replaceAll("\n", "\n  ")}`
        : `- ${commit.subject}`;
    })
    .join("\n");
  try {
    const response = await fetch(DEEPSEEK_API_URL, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${apiKey}`,
        "Content-Type": "application/json",
      },
      signal: AbortSignal.timeout(DEEPSEEK_TIMEOUT_MS),
      body: JSON.stringify({
        model: DEEPSEEK_MODEL,
        max_tokens: 2048,
        temperature: 0.2,
        response_format: { type: "json_object" },
        stream: false,
        messages: [
          {
            role: "system",
            content:
              "You write release notes for KingsCode, a desktop app for running AI coding agents. " +
              "Given the commits in a release, pick the changes a user would notice and describe each as " +
              "a highlight: a short feature name (2-4 words, no trailing period) and one brief, plain-English " +
              "sentence (10-20 words) about the user-visible outcome—avoid code identifiers, file paths, " +
              "and multi-clause explanations. Merge related commits into one highlight. Skip internal " +
              `refactors, tests, CI and dependency bumps. Return at most ${maxForRelease} highlights, ` +
              "most important first; return fewer when the release is small. Do not invent features that " +
              "the commits do not describe. Respond with a JSON object matching " +
              '{"highlights":[{"title":"Short feature name","description":"One brief sentence about the user-visible outcome."}]}.',
          },
          {
            role: "user",
            content: `KingsCode ${args.version} contains these ${commits.length} commits:\n\n${changes}`,
          },
        ],
      }),
    });
    if (!response.ok) {
      if (response.status === 401 || response.status === 403) {
        console.log(
          "::warning::DEEPSEEK_API_KEY was rejected; using commit subjects as highlights.",
        );
      } else {
        console.log(
          `::warning::DeepSeek API error ${response.status}; using commit subjects as highlights.`,
        );
      }
      return null;
    }
    const payload = await response.json();
    const choice = payload?.choices?.[0];
    if (choice?.finish_reason !== "stop") {
      console.log(
        `::warning::DeepSeek returned incomplete highlights (finish reason: ${choice?.finish_reason ?? "unknown"}).`,
      );
      return null;
    }
    const highlights = parseAiHighlightsResponse(choice?.message?.content, maxForRelease);
    if (highlights === null) {
      console.log(
        "::warning::DeepSeek returned no valid highlights; using commit subjects as highlights.",
      );
      return null;
    }
    return highlights;
  } catch (error) {
    console.log(
      `::warning::Could not reach DeepSeek (${error instanceof Error ? error.message : error}).`,
    );
    return null;
  }
}

/**
 * Highlights written ahead of time in `release-notes/<version>.md`: its `- ` bullet lines, as
 * `**Title.** Description.` or plain text. Null when the file doesn't exist or has no bullets.
 */
function readHighlightsFile() {
  const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
  const file = path.join(repoRoot, "release-notes", `${args.version}.md`);
  if (!fs.existsSync(file)) return null;
  const highlights = fs
    .readFileSync(file, "utf8")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.startsWith("- "))
    .map((line) => {
      const bullet = line.slice(2).trim();
      const titled = /^\*\*(.+?)\.?\*\*\s*(.*)$/.exec(bullet);
      return titled
        ? { title: titled[1], description: titled[2] }
        : { title: "", description: bullet };
    })
    .slice(0, MAX_HIGHLIGHTS);
  if (highlights.length === 0) return null;
  console.log(`Using highlights from ${path.relative(repoRoot, file)}`);
  return highlights;
}

/** Fallback highlights: the newest commit subjects, Conventional Commit prefixes removed. */
function highlightsFromCommits(commits) {
  return commits.slice(0, MAX_HIGHLIGHTS).map((commit) => ({
    title: "",
    description: commit.subject.replace(/^[a-z]+(\([^)]*\))?!?:\s*/i, ""),
  }));
}

const commits = readCommits();
const { contributors, commitAuthors } = readCommitAuthors();
const generatedNotes = readGeneratedNotes();
const highlights =
  readHighlightsFile() ??
  (await writeHighlightsWithDeepSeek(commits)) ??
  highlightsFromCommits(commits);
const fullChangelog = buildFullChangelog({
  repo: args.repo,
  tag: args.tag,
  previousTag,
  generatedNotes,
  commits,
  commitAuthors,
});
const { body, highlightsText } = formatReleaseNotes({
  tag: args.tag,
  commitsCount: commits.length,
  contributorsCount: contributors.length,
  highlights,
  fullChangelog,
});

fs.writeFileSync(args.out, body);
fs.writeFileSync(args["highlights-out"], highlightsText);
console.log(body);
