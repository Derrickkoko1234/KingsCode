/**
 * The Automations editor's form state and its conversion to and from the daemon's
 * `automations.upsert` input, kept apart from the React component so it is unit-tested.
 */
import type {
  Automation,
  AutomationAction,
  AutomationCondition,
  AutomationTrigger,
} from "@kingscode/protocol";

/** The trigger choices the editor offers, in plain words. */
export type TriggerChoice =
  | "turn_ended"
  | "pull_request"
  | "scheduled_task_ran"
  | "thread_settled"
  | "manual";

/** The actions the editor offers; each carries one text (the prompt, or the note). */
export interface DraftAction {
  readonly type: "send_prompt" | "launch_thread" | "notify";
  readonly text: string;
  readonly worktree: boolean;
}

export interface AutomationDraft {
  readonly id: string | null;
  readonly name: string;
  readonly enabled: boolean;
  readonly trigger: TriggerChoice;
  /** `turn_ended`: `completed`, `failed`, `interrupted`, or `null` for any. */
  readonly outcome: string | null;
  /** `pull_request`: `merged`, `closed`, `open`, or `any`. */
  readonly prState: string;
  /** `scheduled_task_ran`: one task, or `null` for any. */
  readonly taskId: string | null;
  readonly projectId: string | null;
  readonly titleContains: string;
  readonly actions: ReadonlyArray<DraftAction>;
  /** Text from a number field; empty for no limit. */
  readonly maxRuns: string;
  /** Actions the editor cannot show (such as `create_scheduled_task`), kept on save. */
  readonly keptActions: ReadonlyArray<AutomationAction>;
  /** Conditions the editor cannot show, kept on save. */
  readonly keptConditions: ReadonlyArray<AutomationCondition>;
}

export function emptyAutomationDraft(): AutomationDraft {
  return {
    id: null,
    name: "",
    enabled: true,
    trigger: "turn_ended",
    outcome: null,
    prState: "merged",
    taskId: null,
    projectId: null,
    titleContains: "",
    actions: [{ type: "send_prompt", text: "", worktree: false }],
    maxRuns: "",
    keptActions: [],
    keptConditions: [],
  };
}

export function automationDraftFromRecord(automation: Automation): AutomationDraft {
  const base = emptyAutomationDraft();
  const trigger = automation.trigger;
  const fromTrigger: Partial<AutomationDraft> =
    trigger.type === "turn_ended"
      ? { trigger: "turn_ended", outcome: trigger.outcome }
      : trigger.type === "pull_request_state"
        ? { trigger: "pull_request", prState: trigger.state ?? "merged" }
        : trigger.type === "scheduled_task_ran"
          ? { trigger: "scheduled_task_ran", taskId: trigger.taskId }
          : trigger.type === "thread_status"
            ? { trigger: "thread_settled" }
            : { trigger: "manual" };
  let titleContains = "";
  const keptConditions: AutomationCondition[] = [];
  for (const condition of automation.conditions) {
    if (condition.type === "thread_title_contains" && titleContains === "") {
      titleContains = condition.text;
    } else {
      keptConditions.push(condition);
    }
  }
  const actions: DraftAction[] = [];
  const keptActions: AutomationAction[] = [];
  for (const action of automation.actions) {
    switch (action.type) {
      case "send_prompt":
        actions.push({ type: "send_prompt", text: action.prompt, worktree: false });
        break;
      case "launch_thread":
        actions.push({
          type: "launch_thread",
          text: action.prompt,
          worktree: action.worktree === true,
        });
        break;
      case "notify":
        actions.push({ type: "notify", text: action.message, worktree: false });
        break;
      default:
        keptActions.push(action);
    }
  }
  return {
    ...base,
    ...fromTrigger,
    id: automation.id,
    name: automation.name,
    enabled: automation.enabled,
    projectId: automation.projectId,
    titleContains,
    actions: actions.length > 0 || keptActions.length > 0 ? actions : base.actions,
    maxRuns:
      automation.maxIterations === null || automation.maxIterations === undefined
        ? ""
        : String(automation.maxIterations),
    keptActions,
    keptConditions,
  };
}

function draftTrigger(draft: AutomationDraft): AutomationTrigger {
  switch (draft.trigger) {
    case "turn_ended":
      return { type: "turn_ended", outcome: draft.outcome };
    case "pull_request":
      return { type: "pull_request_state", state: draft.prState };
    case "scheduled_task_ran":
      return { type: "scheduled_task_ran", taskId: draft.taskId };
    case "thread_settled":
      return { type: "thread_status", status: "settled" };
    case "manual":
      return { type: "manual" };
  }
}

function draftAction(action: DraftAction, projectId: string | null): AutomationAction {
  const text = action.text.trim();
  switch (action.type) {
    case "send_prompt":
      return { type: "send_prompt", prompt: text };
    case "launch_thread":
      return { type: "launch_thread", prompt: text, projectId, worktree: action.worktree };
    case "notify":
      return { type: "notify", message: text };
  }
}

/** The limit as a whole number of runs, or `null` for none (and for anything unreadable). */
function maxRuns(text: string): number | null {
  const trimmed = text.trim();
  if (trimmed === "") return null;
  const value = Number(trimmed);
  return Number.isInteger(value) && value > 0 ? value : null;
}

/** What is wrong with the draft, in words for the user; `null` when it can be saved. */
export function validateAutomationDraft(draft: AutomationDraft): string | null {
  if (draft.name.trim() === "") return "Give the automation a name.";
  if (draft.actions.length === 0 && draft.keptActions.length === 0) {
    return "Add at least one action.";
  }
  if (draft.actions.some((action) => action.text.trim() === "")) {
    return "Every action needs its message filled in.";
  }
  if (draft.maxRuns.trim() !== "" && maxRuns(draft.maxRuns) === null) {
    return "The run limit must be a whole number above zero.";
  }
  return null;
}

/** The `automations.upsert` input for the draft. */
export function draftToUpsertInput(draft: AutomationDraft) {
  const manual = draft.trigger === "manual";
  // A manual automation has no event to filter, so its filters are dropped.
  const projectId = manual ? null : draft.projectId;
  const conditions: AutomationCondition[] = manual ? [] : [...draft.keptConditions];
  const title = draft.titleContains.trim();
  if (!manual && title !== "") {
    conditions.push({ type: "thread_title_contains", text: title });
  }
  return {
    id: draft.id,
    projectId,
    name: draft.name.trim(),
    enabled: draft.enabled,
    trigger: draftTrigger(draft),
    conditions,
    actions: [
      ...draft.actions.map((action) => draftAction(action, projectId)),
      ...draft.keptActions,
    ],
    maxIterations: maxRuns(draft.maxRuns),
  };
}
