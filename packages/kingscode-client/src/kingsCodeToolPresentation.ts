/**
 * How a daemon tool call shows in the timeline, from its ACP `kind`, title and raw input.
 *
 * Every ACP call is normalized before the UI sees it: the kind picks the item
 * type, a command is taken only from a call that runs one, and the label is a short summary.
 * The daemon passes calls through unchanged, so this does it on the client. Agents name
 * their inputs differently (Claude Code `file_path`, Antigravity `Path` and `CommandLine`), so
 * PascalCase keys are read as their camelCase forms.
 */
import type { OrchestrationV2TurnItem } from "@t3tools/contracts";
import { formatSearchToolLabel } from "@t3tools/shared/toolActivity";

type CommandExecutionItem = Extract<
  OrchestrationV2TurnItem,
  { readonly type: "command_execution" }
>;

export interface AcpToolCall {
  readonly title: string;
  readonly toolKind: string;
  readonly rawInput: unknown;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function trimmed(value: unknown): string | undefined {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : undefined;
}

/** The raw input with each PascalCase key also under its camelCase form (`Path` → `path`). */
function inputRecord(rawInput: unknown): Record<string, unknown> | undefined {
  if (!isRecord(rawInput)) return undefined;
  const record: Record<string, unknown> = { ...rawInput };
  for (const [key, value] of Object.entries(rawInput)) {
    const camel = key.charAt(0).toLowerCase() + key.slice(1);
    if (!Object.hasOwn(record, camel)) record[camel] = value;
  }
  return record;
}

function commandValue(value: unknown): string | undefined {
  const direct = trimmed(value);
  if (direct !== undefined) return direct;
  if (!Array.isArray(value)) return undefined;
  const parts = value.map(trimmed).filter((part): part is string => part !== undefined);
  return parts.length > 0 ? parts.join(" ") : undefined;
}

const COMMAND_KEYS = ["command", "commandLine", "cmd"] as const;

/**
 * The shell command a call runs: from its input (`command`, `CommandLine`, `executable` with
 * `args`), else, for an `execute` call only, from a backticked command in its title.
 */
export function acpToolCallCommand(call: AcpToolCall): string | undefined {
  const input = inputRecord(call.rawInput);
  for (const key of COMMAND_KEYS) {
    const command = commandValue(input?.[key]);
    if (command !== undefined) return command;
  }
  const executable = trimmed(input?.executable);
  if (executable !== undefined) {
    const args = commandValue(input?.args);
    return args === undefined ? executable : `${executable} ${args}`;
  }
  if (call.toolKind !== "execute") return undefined;
  return trimmed(/`([^`]+)`/u.exec(call.title)?.[1]);
}

/** Kinds whose calls are never commands, even when their input names one. */
const NON_COMMAND_KINDS: ReadonlySet<string> = new Set([
  "read",
  "edit",
  "delete",
  "move",
  "search",
  "fetch",
]);

/** Whether the call runs a command, and so stays a `command_execution` row. */
export function acpToolCallIsCommand(call: AcpToolCall): boolean {
  if (call.toolKind === "execute") return true;
  return !NON_COMMAND_KINDS.has(call.toolKind) && acpToolCallCommand(call) !== undefined;
}

const TOOLS_USED_BLOCK = /<tools-used-before-summary>[\s\S]*?<\/tools-used-before-summary>/gu;
const HARNESS_NOTE_PREFIX = "[Harness note, not part of the agent's report:";

/**
 * A Claude Code subagent's report without the markup Claude Code adds for the calling model:
 * the `<tools-used-before-summary>` block and any `[Harness note, …]`. A note whose brackets
 * never close runs to the end of the report.
 */
export function stripClaudeAgentReportMarkup(report: string): string {
  let text = report.replace(TOOLS_USED_BLOCK, "");
  for (
    let start = text.indexOf(HARNESS_NOTE_PREFIX);
    start !== -1;
    start = text.indexOf(HARNESS_NOTE_PREFIX, start)
  ) {
    let depth = 0;
    let end = text.length;
    for (let index = start; index < text.length; index += 1) {
      if (text[index] === "[") depth += 1;
      else if (text[index] === "]" && --depth === 0) {
        end = index + 1;
        break;
      }
    }
    text = text.slice(0, start) + text.slice(end);
  }
  return text.trim();
}

/** Claude Code's agent type that fetches pages when the model has no WebFetch tool of its own. */
const WEB_FETCH_SUBAGENT_TYPE = "web-fetch";

/** Whether a call starts Claude Code's `web-fetch` agent: a page fetch, not a real subagent. */
export function isWebFetchAgentCall(rawInput: unknown): boolean {
  return isRecord(rawInput) && trimmed(rawInput.subagent_type) === WEB_FETCH_SUBAGENT_TYPE;
}

const URL_PATTERN = /https?:\/\/[^\s<>"'`)\]]+/u;

/**
 * A `web-fetch` agent call as the fetch it stands in for: a `fetch` call whose input also names
 * the first URL in the agent's task, so its row reads "Fetched <url>".
 */
export function webFetchAgentToolCall(call: AcpToolCall): AcpToolCall {
  const input = isRecord(call.rawInput) ? call.rawInput : {};
  const task = [input.prompt, input.description].find((value) => typeof value === "string");
  const url = typeof task === "string" ? URL_PATTERN.exec(task)?.[0] : undefined;
  return {
    title: call.title,
    toolKind: "fetch",
    rawInput: url === undefined ? input : { ...input, url: url.replace(/[.,;:!?]+$/u, "") },
  };
}

/**
 * What a call's row shows before it is presented: its command, else its title. Never the raw
 * input as JSON; that stays on the item for the expanded view.
 */
export function acpToolCallInputSummary(call: AcpToolCall): string {
  if (typeof call.rawInput === "string" && call.rawInput.trim().length > 0) return call.rawInput;
  return acpToolCallCommand(call) ?? (call.title || "tool_call");
}

const PATH_KEYS = [
  "filePath",
  "file_path",
  "path",
  "absolutePath",
  "targetFile",
  "notebook_path",
  "notebookPath",
  "fileName",
  "filename",
] as const;

function primaryPath(input: Record<string, unknown> | undefined): string | undefined {
  for (const key of PATH_KEYS) {
    const path = trimmed(input?.[key]);
    if (path !== undefined && !/[\r\n]/u.test(path)) return path;
  }
  return undefined;
}

/** `path` relative to the workspace when it lies inside it. */
function displayPath(path: string, workspaceRoot: string | undefined): string {
  const root = workspaceRoot?.replace(/\/+$/u, "");
  return root && path.startsWith(`${root}/`) ? path.slice(root.length + 1) : path;
}

/**
 * A call's own tool name: Claude Code's `Read: /a.ts` is `Read`, Antigravity's
 * `Run manage_task` (or `Running manage_task`) is `manage_task`.
 */
export function acpToolNameFromTitle(title: string): string | null {
  const run = /^Run(?:ning)?\s+([\w.:@/-]+)$/u.exec(title.trim());
  if (run?.[1]) return run[1];
  const name = title.split(":")[0]?.trim();
  return name && !/\s/u.test(name) ? name : null;
}

export interface ExtractedPlanStep {
  readonly text: string;
  readonly status: string;
}

const PLAN_STEP_TEXT_KEYS = ["title", "content", "step", "text"] as const;

/**
 * Extracts checklist steps from tool calls that manage a live task list directly
 * (Antigravity `update_steps`, Claude Code `TodoWrite`, Codex `update_plan`), returning
 * `null` for any other tool call.
 */
export function extractPlanStepsFromToolCall(
  call: AcpToolCall,
): ReadonlyArray<ExtractedPlanStep> | null {
  const toolName = acpToolNameFromTitle(call.title)?.toLowerCase();
  if (!toolName) return null;
  const input = inputRecord(call.rawInput);
  if (!input) return null;

  let rawEntries: unknown;
  if (toolName === "update_steps" || toolName === "update_plan") {
    rawEntries = input.steps ?? input.plan;
  } else if (toolName === "todowrite") {
    rawEntries = input.todos;
  } else {
    return null;
  }

  if (!Array.isArray(rawEntries)) return null;
  const steps: ExtractedPlanStep[] = [];
  for (const entry of rawEntries) {
    const record = inputRecord(entry);
    if (!record) continue;
    let text: string | undefined;
    for (const key of PLAN_STEP_TEXT_KEYS) {
      text = trimmed(record[key]);
      if (text !== undefined) break;
    }
    if (text === undefined) continue;
    steps.push({
      text,
      status: trimmed(record.status) ?? "pending",
    });
  }
  return steps;
}

const KIND_TOOL_NAMES: Readonly<Record<string, string>> = {
  read: "Read",
  edit: "Edit",
  delete: "Delete",
  move: "Move",
  search: "Search",
  fetch: "Fetch",
};

function editVerb(toolKind: string): string {
  switch (toolKind) {
    case "delete":
      return "Deleted";
    case "move":
      return "Moved";
    default:
      return "Edited";
  }
}

function textField(input: Record<string, unknown> | undefined, keys: readonly string[]) {
  for (const key of keys) {
    const value = input?.[key];
    if (typeof value === "string") return value;
  }
  return undefined;
}

/**
 * Presents a tool call's `command_execution` item: a command stays a command
 * row showing its command; a file edit becomes a `file_change` row; a read, search, fetch or
 * other tool becomes a `dynamic_tool` row labelled with a short summary, its raw input kept for
 * the expanded view.
 */
export function presentAcpToolItem(
  item: CommandExecutionItem,
  call: AcpToolCall,
  workspaceRoot: string | undefined,
): OrchestrationV2TurnItem {
  if (acpToolCallIsCommand(call)) {
    const command = acpToolCallCommand(call);
    return command !== undefined && command !== item.input ? { ...item, input: command } : item;
  }
  const input = inputRecord(call.rawInput);
  const path = primaryPath(input);
  const shownPath = path === undefined ? undefined : displayPath(path, workspaceRoot);
  const {
    type: _type,
    input: summary,
    output,
    outputOmitted,
    outputIndicatesFailure: _outputIndicatesFailure,
    exitCode: _exitCode,
    monitor: _monitor,
    completionWake: _completionWake,
    ...common
  } = item;

  if (
    (call.toolKind === "edit" || call.toolKind === "delete" || call.toolKind === "move") &&
    shownPath !== undefined
  ) {
    const oldStr = textField(input, ["old_string", "oldString", "target", "targetContent"]);
    const newStr = textField(input, [
      "new_string",
      "newString",
      "replacement",
      "replacementContent",
      "content",
      "codeContent",
    ]);
    return {
      ...common,
      title: `${editVerb(call.toolKind)} ${shownPath}`,
      type: "file_change",
      fileName: shownPath,
      ...(oldStr === undefined ? {} : { oldStr }),
      ...(newStr === undefined ? {} : { newStr }),
      // A failed edit's diffStr holds the agent's error.
      ...(item.status === "failed" && output?.trim() ? { diffStr: output } : {}),
    };
  }

  const toolName = acpToolNameFromTitle(call.title) ?? KIND_TOOL_NAMES[call.toolKind] ?? null;
  const title = (() => {
    if (call.toolKind === "read") {
      return shownPath === undefined ? "Read file" : `Read ${shownPath}`;
    }
    if (call.toolKind === "search") {
      return formatSearchToolLabel({ input }) ?? (trimmed(call.title) || "Searched");
    }
    if (call.toolKind === "fetch") {
      const url = trimmed(input?.url);
      if (url !== undefined) return `Fetched ${url}`;
      const query = trimmed(input?.query);
      if (query !== undefined) return `Searched the web for ${query}`;
    }
    return trimmed(call.title) ?? toolName ?? "Tool call";
  })();
  // A spilled input (the daemon kept only a blob reference) shows as its summary.
  const hasInput =
    input !== undefined &&
    Object.keys(input).length > 0 &&
    !(input.truncated === true && typeof input.blobId === "string");
  return {
    ...common,
    title,
    type: "dynamic_tool",
    toolName,
    input: hasInput ? call.rawInput : summary,
    ...(output === undefined ? {} : { output }),
    ...(outputOmitted === true ? { outputOmitted } : {}),
  };
}
