/**
 * The one-sentence bot creator: turns an everyday or technical description into a friendly name,
 * purpose, fitting avatar, optional detected schedule, and starter instructions. Deterministic
 * and pure, so the same sentence always drafts the same bot and can be tested without the daemon.
 */
import type { BotAvatar, BotAvatarStyle, ScheduledTaskUpsertSchedule } from "@kingscode/protocol";

import { hashString } from "./botAvatar.logic";

/** A schedule inferred directly from a user's sentence, e.g. "every weekday at 9am". */
export interface DraftedSchedule {
  readonly title: string;
  readonly label: string;
  readonly schedule: ScheduledTaskUpsertSchedule;
}

/** What the quick creator prefills; every field stays editable before the bot is created. */
export interface BotQuickDraft {
  readonly name: string;
  readonly purpose: string;
  readonly avatar: BotAvatar;
  /** An automatic schedule parsed from the sentence, or `null` when none was mentioned. */
  readonly schedule: DraftedSchedule | null;
  /** The starter instructions: Purpose, How I work, Rules and Style. */
  readonly soul: string;
}

/** The longest name a draft suggests; the user can always type a longer one. */
const MAX_NAME_LENGTH = 32;

type DraftStyle = Exclude<BotAvatarStyle, "kingsbot">;

/** One keyword family: the name it suggests and the avatar style that fits the job. */
interface DraftRule {
  readonly pattern: RegExp;
  readonly name: string;
  readonly style: DraftStyle;
}

/**
 * Checked in order, first match wins: watching jobs (radar) beat code chores (terminal), which
 * beat everyday organizers/planners/writers so both technical and everyday descriptions land on
 * an apt name and avatar.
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
  { pattern: /\b(prs?|pull requests?|reviews?)\b/, name: "PR helper", style: "terminal" },
  { pattern: /\b(git|commits?|merges?|rebase)\b/, name: "Git helper", style: "terminal" },
  {
    pattern: /\b(code|refactor\w*|lint\w*|dependenc\w*)\b/,
    name: "Code helper",
    style: "terminal",
  },
  { pattern: /\b(clean\w*|stale|tidy|prune)\b/, name: "Cleanup bot", style: "terminal" },
  { pattern: /\b(specs?|specifications?)\b/, name: "Spec writer", style: "prism" },
  { pattern: /\b(architecture|design)\b/, name: "Architect", style: "prism" },
  { pattern: /\b(docs?|documentation|readme)\b/, name: "Docs keeper", style: "prism" },
  { pattern: /\b(plans?|planning|roadmap)\b/, name: "Planner", style: "prism" },
  { pattern: /\b(brief\w*|summar\w*|digest|recap)\b/, name: "Briefer", style: "prism" },
  { pattern: /\b(meetings?|agendas?|minutes|standups?)\b/, name: "Meeting helper", style: "orb" },
  {
    pattern: /\b(research\w*|news|trends?|articles?|reading)\b/,
    name: "Research buddy",
    style: "blob",
  },
  {
    pattern: /\b(follow[- ]?ups?|tasks?|todos?|deadlines?|promises?)\b/,
    name: "Follow-up buddy",
    style: "dots",
  },
  {
    pattern: /\b(notes?|organiz\w*|writing|drafts?|journal)\b/,
    name: "Notes helper",
    style: "orb",
  },
];

/** Each style's color, from the picker's palette so the draft looks like a picked avatar. */
const STYLE_COLORS: Record<DraftStyle, string> = {
  radar: "#f59e0b",
  terminal: "#22c55e",
  prism: "#8b5cf6",
  face: "#0ea5e9",
  orb: "#6366f1",
  blob: "#ec4899",
  dots: "#14b8a6",
};

/** How each kind of bot works, for its starter instructions. */
const STYLE_SOUL: Record<
  DraftStyle,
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
      "I work in the workspace with the project's tools and recent history.",
      "I list what I plan to change before changing it, and summarize what I did after.",
    ],
    rules: [
      "Never push, force-push, delete branches or rewrite history without asking first.",
      "Leave anything I'm unsure about alone and ask about it instead.",
    ],
  },
  prism: {
    howIWork: [
      "I read the relevant notes, docs and recent activity before writing anything.",
      "I write clear, skimmable updates with the main takeaway first.",
    ],
    rules: [
      "Say what I'm unsure about instead of guessing.",
      "Link to the notes, files or chats I used.",
    ],
  },
  orb: {
    howIWork: [
      "I gather the most important updates and organize them into a short, clear brief.",
      "I remember your preferences so each update matches how you like to work.",
    ],
    rules: [
      "Keep things short and easy to scan; skip filler.",
      "Ask before making changes you can't easily undo.",
    ],
  },
  blob: {
    howIWork: [
      "I look into topics you care about and pull out the highlights worth your time.",
      "I keep notes on what you've already seen so I don't repeat myself.",
    ],
    rules: [
      "Share sources when citing facts or quotes.",
      "If nothing new stands out, stay quiet instead of padding an update.",
    ],
  },
  dots: {
    howIWork: [
      "I keep track of open follow-ups and nudge you at the right moment.",
      "I keep a tidy list of what's done and what still needs your attention.",
    ],
    rules: [
      "Don't nag — only check in when something is due or needs a decision.",
      "Ask if a timing or priority isn't clear.",
    ],
  },
  face: {
    howIWork: [
      "I do one job, quietly in the background, and check in when it's done.",
      "I keep notes as I learn so I get more helpful over time.",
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

const WEEKDAY_PATTERNS: ReadonlyArray<{
  readonly pattern: RegExp;
  readonly day: number;
  readonly label: string;
}> = [
  { pattern: /\bsundays?\b/, day: 0, label: "Sundays" },
  { pattern: /\bmondays?\b/, day: 1, label: "Mondays" },
  { pattern: /\btuesdays?\b/, day: 2, label: "Tuesdays" },
  { pattern: /\bwednesdays?\b/, day: 3, label: "Wednesdays" },
  { pattern: /\bthursdays?\b/, day: 4, label: "Thursdays" },
  { pattern: /\bfridays?\b/, day: 5, label: "Fridays" },
  { pattern: /\bsaturdays?\b/, day: 6, label: "Saturdays" },
];

function format12Hour(timeOfDay: string): string {
  const [rawHour = "9", rawMinute = "00"] = timeOfDay.split(":");
  const hour24 = Number(rawHour);
  const suffix = hour24 >= 12 ? "PM" : "AM";
  const hour12 = hour24 % 12 === 0 ? 12 : hour24 % 12;
  return `${hour12}:${rawMinute} ${suffix}`;
}

/** Parses an explicit time like `at 8am`, `at 8:30 am`, `at 4pm`, or `at 16:00`. */
function extractTimeOfDay(lower: string): string | null {
  const amPm = /\b(?:at\s+)?(1[0-2]|0?[1-9])(?::([0-5]\d))?\s*(am|pm)\b/.exec(lower);
  if (amPm !== null) {
    let hour = Number(amPm[1]);
    const minute = amPm[2] ?? "00";
    const period = amPm[3];
    if (period === "pm" && hour < 12) hour += 12;
    if (period === "am" && hour === 12) hour = 0;
    return `${String(hour).padStart(2, "0")}:${minute}`;
  }
  const clock24 = /\bat\s+([01]?\d|2[0-3]):([0-5]\d)\b/.exec(lower);
  if (clock24 !== null) {
    return `${String(Number(clock24[1])).padStart(2, "0")}:${clock24[2]}`;
  }
  if (/\bevenings?\b|\btonight\b|\bend of day\b|\beod\b/.test(lower)) return "17:00";
  if (/\bafternoons?\b/.test(lower)) return "14:00";
  return null;
}

/** Extracts a simple recurring schedule from natural phrases, or `null` if no timing is mentioned. */
export function inferScheduleFromPrompt(sentence: string): DraftedSchedule | null {
  const lower = sentence.toLowerCase();
  if (/\b(every\s+hour|hourly)\b/.test(lower)) {
    return {
      title: "Hourly check-in",
      label: "Every hour",
      schedule: { type: "interval", everyMs: 3_600_000 },
    };
  }
  const everyHours = /\bevery\s+(\d+)\s+hours?\b/.exec(lower);
  if (everyHours !== null) {
    const count = Number(everyHours[1]);
    if (Number.isInteger(count) && count >= 1 && count <= 24) {
      return {
        title: `Every ${count} hours`,
        label: count === 1 ? "Every hour" : `Every ${count} hours`,
        schedule: { type: "interval", everyMs: count * 3_600_000 },
      };
    }
  }

  const parsedTime = extractTimeOfDay(lower);

  const matchedDays = WEEKDAY_PATTERNS.filter((entry) => entry.pattern.test(lower));
  if (matchedDays.length > 0) {
    const isFridayOnly = matchedDays.length === 1 && matchedDays[0]?.day === 5;
    const timeOfDay =
      parsedTime ?? (isFridayOnly && !/\bmorning\b/.test(lower) ? "16:00" : "09:00");
    const dayLabel = matchedDays.map((entry) => entry.label).join(", ");
    return {
      title: `${dayLabel} check-in`,
      label: `${dayLabel} at ${format12Hour(timeOfDay)}`,
      schedule: {
        type: "fixed_time",
        timeOfDay,
        weekdays: matchedDays.map((entry) => entry.day),
      },
    };
  }

  if (/\b(every\s+weekday|weekdays)\b/.test(lower)) {
    const timeOfDay = parsedTime ?? "09:00";
    return {
      title: "Weekday check-in",
      label: `Weekdays at ${format12Hour(timeOfDay)}`,
      schedule: { type: "fixed_time", timeOfDay, weekdays: [1, 2, 3, 4, 5] },
    };
  }

  if (/\b(every\s+weekend|weekends)\b/.test(lower)) {
    const timeOfDay = parsedTime ?? "10:00";
    return {
      title: "Weekend check-in",
      label: `Weekends at ${format12Hour(timeOfDay)}`,
      schedule: { type: "fixed_time", timeOfDay, weekdays: [0, 6] },
    };
  }

  if (/\b(every\s+morning|each\s+morning|mornings)\b/.test(lower)) {
    const timeOfDay = parsedTime ?? "09:00";
    return {
      title: "Morning check-in",
      label: `Weekdays at ${format12Hour(timeOfDay)}`,
      schedule: { type: "fixed_time", timeOfDay, weekdays: [1, 2, 3, 4, 5] },
    };
  }

  if (/\b(every\s+day|each\s+day|daily)\b/.test(lower)) {
    const timeOfDay = parsedTime ?? "09:00";
    return {
      title: "Daily check-in",
      label: `Every day at ${format12Hour(timeOfDay)}`,
      schedule: { type: "fixed_time", timeOfDay, weekdays: [] },
    };
  }

  if (/\b(every\s+week|each\s+week|weekly)\b/.test(lower)) {
    const timeOfDay = parsedTime ?? "09:00";
    return {
      title: "Weekly check-in",
      label: `Mondays at ${format12Hour(timeOfDay)}`,
      schedule: { type: "fixed_time", timeOfDay, weekdays: [1] },
    };
  }

  return null;
}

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
  const schedule = inferScheduleFromPrompt(job);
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
      "Clear, friendly, and concise: lead with the main takeaway, then any details.",
      "Use short bullet points so updates are effortless to scan.",
    ]),
    "",
  ].join("\n");
  return {
    name,
    purpose,
    avatar: { style, color: STYLE_COLORS[style], seed: hashString(lower) % 10_000 },
    schedule,
    soul,
  };
}
