/**
 * The one-sentence bot creator: turns "Clean stale git branches on Fridays" into a name, a
 * purpose, an avatar that fits the job and a starter `SOUL.md`. Deterministic and pure, so the
 * same sentence always drafts the same bot and the rules can be tested without the daemon.
 */
import type { BotAvatar, BotAvatarStyle } from "@kingscode/protocol";

import { hashString } from "./botAvatar.logic";

/** What the quick creator prefills; every field stays editable before the bot is created. */
export interface BotQuickDraft {
  readonly name: string;
  readonly purpose: string;
  readonly avatar: BotAvatar;
  /** The starter `SOUL.md`: Purpose, How I work, Rules and Style. */
  readonly soul: string;
}

/** The longest name a draft suggests; the user can always type a longer one. */
const MAX_NAME_LENGTH = 32;

/** One keyword family: the name it suggests and the avatar style that fits the job. */
interface DraftRule {
  readonly pattern: RegExp;
  readonly name: string;
  readonly style: Exclude<BotAvatarStyle, "orb" | "blob" | "dots">;
}

/**
 * Checked in order, first match wins: watching jobs (radar) beat code chores (terminal), which
 * beat writing jobs (prism), so "Summarize yesterday's PRs" is a code bot, not a writer.
 */
const DRAFT_RULES: ReadonlyArray<DraftRule> = [
  {
    pattern: /\b(security|secure|auth\w*|vulnerab\w*|cve|secrets?|leaks?)\b/,
    name: "Security sentinel",
    style: "radar",
  },
  {
    pattern: /\b(deploy\w*|staging|production|prod|rollouts?)\b/,
    name: "Deploy watcher",
    style: "radar",
  },
  {
    pattern: /\b(alert\w*|monitor\w*|watch\w*|uptime|incidents?|outages?|errors?)\b/,
    name: "Watchdog",
    style: "radar",
  },
  { pattern: /\b(branch|branches)\b/, name: "Branch janitor", style: "terminal" },
  { pattern: /\b(tests?|testing|ci|flaky)\b/, name: "Test runner", style: "terminal" },
  { pattern: /\b(clean\w*|stale|tidy|prune)\b/, name: "Cleanup bot", style: "terminal" },
  { pattern: /\b(prs?|pull requests?|reviews?)\b/, name: "PR helper", style: "terminal" },
  { pattern: /\b(git|commits?|merges?|rebase)\b/, name: "Git helper", style: "terminal" },
  {
    pattern: /\b(code|refactor\w*|lint\w*|dependenc\w*)\b/,
    name: "Code helper",
    style: "terminal",
  },
  { pattern: /\b(specs?|specifications?)\b/, name: "Spec writer", style: "prism" },
  { pattern: /\b(architecture|design)\b/, name: "Architect", style: "prism" },
  { pattern: /\b(docs?|documentation|readme)\b/, name: "Docs keeper", style: "prism" },
  { pattern: /\b(plans?|planning|roadmap)\b/, name: "Planner", style: "prism" },
  { pattern: /\b(brief\w*|summar\w*|digest|recap)\b/, name: "Briefer", style: "prism" },
];

/** Each style's color, from the picker's palette so the draft looks like a picked avatar. */
const STYLE_COLORS: Record<DraftRule["style"], string> = {
  radar: "#f59e0b",
  terminal: "#22c55e",
  prism: "#8b5cf6",
  face: "#0ea5e9",
};

/** How each kind of bot works, for its starter `SOUL.md`. */
const STYLE_SOUL: Record<
  DraftRule["style"],
  { readonly howIWork: ReadonlyArray<string>; readonly rules: ReadonlyArray<string> }
> = {
  radar: {
    howIWork: [
      "I check what I watch each time I wake up and compare it with what I saw last time.",
      "If everything looks fine I finish quietly; I only notify when something needs attention.",
    ],
    rules: [
      "Never change code, settings or infrastructure; I report, the owner decides.",
      "Every alert says what I saw, where, and how sure I am.",
    ],
  },
  terminal: {
    howIWork: [
      "I work in the repository with git and the project's own scripts.",
      "I list what I plan to change before changing it, and summarize what I did after.",
    ],
    rules: [
      "Never push, force-push, delete branches or rewrite history without asking first.",
      "Leave anything I'm unsure about alone and ask about it instead.",
    ],
  },
  prism: {
    howIWork: [
      "I read the relevant code, docs and recent history before writing anything.",
      "I write clear, skimmable Markdown with the decision or summary first.",
    ],
    rules: [
      "Say what I'm unsure about instead of guessing.",
      "Link to the files, PRs or threads I used.",
    ],
  },
  face: {
    howIWork: [
      "I do one job, in the background, and check in when it's done.",
      "I keep notes in MEMORY.md so I get better at this over time.",
    ],
    rules: [
      "Ask before doing anything that can't be undone.",
      "When the job is unclear, ask the owner instead of guessing.",
    ],
  },
};

/** Lead-ins people type that say nothing about the job itself. */
const FILLER_PREFIX =
  /^(please\s+)?((i\s+want|i'd\s+like|i\s+need|make|create|build)\s+(me\s+)?)?(an?\s+)?(bot|helper|assistant)\s+((that|to|which|who)\s+)?/i;

/** Words a fallback name should not end on. */
const TRAILING_STOPWORDS = new Set(["a", "an", "the", "to", "for", "of", "on", "in", "and", "my"]);

function collapseWhitespace(value: string): string {
  return value.trim().replace(/\s+/g, " ");
}

function capitalize(value: string): string {
  return value.charAt(0).toUpperCase() + value.slice(1);
}

/** A name for a sentence no keyword matched: its first few words, without a dangling "to". */
function fallbackName(job: string): string {
  const words = job
    .replace(/[^\p{L}\p{N}\s'-]/gu, "")
    .split(" ")
    .filter(Boolean)
    .slice(0, 3);
  while (words.length > 1 && TRAILING_STOPWORDS.has((words.at(-1) ?? "").toLowerCase())) {
    words.pop();
  }
  const name = capitalize(words.join(" ")).slice(0, MAX_NAME_LENGTH).trim();
  return name.length === 0 ? "Helper" : name;
}

function bulletList(lines: ReadonlyArray<string>): string {
  return lines.map((line) => `- ${line}`).join("\n");
}

/**
 * Draft a bot from one sentence describing its job. Returns `null` when the sentence is empty,
 * so callers can ask for one instead of creating a blank bot.
 */
export function draftBotFromPrompt(sentence: string): BotQuickDraft | null {
  const cleaned = collapseWhitespace(sentence);
  if (cleaned.length === 0) return null;
  const job = collapseWhitespace(cleaned.replace(FILLER_PREFIX, "")) || cleaned;
  const lower = job.toLowerCase();
  const rule = DRAFT_RULES.find((candidate) => candidate.pattern.test(lower));
  const style = rule?.style ?? "face";
  const name = rule?.name ?? fallbackName(job);
  const purpose = /[.!?]$/.test(job) ? capitalize(job) : `${capitalize(job)}.`;
  const soulParts = STYLE_SOUL[style];
  const soul = [
    `# ${name}`,
    "",
    "## Purpose",
    purpose,
    "",
    "## How I work",
    bulletList(soulParts.howIWork),
    "",
    "## Rules",
    bulletList(soulParts.rules),
    "",
    "## Style",
    bulletList([
      "Short and concrete: lead with the result, then the details.",
      "Use code blocks for commands, paths and diffs.",
    ]),
    "",
  ].join("\n");
  return {
    name,
    purpose,
    avatar: { style, color: STYLE_COLORS[style], seed: hashString(lower) % 10_000 },
    soul,
  };
}
