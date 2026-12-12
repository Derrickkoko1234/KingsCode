/**
 * The daemon's bots: one snapshot from `bots.subscribe`, then the same snapshot pushed on the
 * `"bots"` topic after every change, with the mutation RPCs sent back.
 */
import type {
  Bot,
  BotChatsListInput,
  BotChatsListResult,
  BotChatsNewInput,
  BotChatsNewResult,
  BotCreateInput,
  BotDeleteInput,
  BotDeleteResult,
  BotEventTrigger,
  BotEventTriggerDeleteInput,
  BotEventTriggerDeleteResult,
  BotEventTriggerMutationResult,
  BotEventTriggerRunNowInput,
  BotEventTriggerUpsertInput,
  BotEventTriggersListInput,
  BotEventTriggersListResult,
  BotHomeFile,
  BotItem,
  BotItemAnswerInput,
  BotItemCommentInput,
  BotItemMutationResult,
  BotItemSetStatusInput,
  BotItemShowInput,
  BotItemShowResult,
  BotItemStatus,
  BotItemsListInput,
  BotItemsListResult,
  BotListResult,
  BotMutationResult,
  BotReadHomeInput,
  BotReadHomeResult,
  BotRunNowInput,
  BotRunNowResult,
  BotRunsListInput,
  BotRunsListResult,
  BotSchedule,
  BotScheduleDeleteInput,
  BotScheduleDeleteResult,
  BotScheduleMutationResult,
  BotScheduleRunNowInput,
  BotScheduleUpsertInput,
  BotSchedulesListInput,
  BotSchedulesListResult,
  BotSetPausedInput,
  BotSkill,
  BotSkillDeleteInput,
  BotSkillDeleteResult,
  BotSkillWriteInput,
  BotSkillWriteResult,
  BotSkillsListInput,
  BotSkillsListResult,
  BotTemplate,
  BotTemplatesResult,
  BotUpdateInput,
  BotWriteHomeInput,
  BotWriteHomeResult,
} from "@kingscode/protocol";
import { useCallback, useEffect, useState } from "react";

import { isKingsCodeDaemonActive } from "@kingscode/client/daemonBootstrap";
import { getKingsCodeDaemonClient } from "../../client/webDaemonClient";
import { KINGSCODE_SUPPORTS } from "../../kingsCodeFeatures";

export interface BotsState {
  readonly bots: ReadonlyArray<Bot>;
  /** Whether the daemon's first snapshot has arrived. */
  readonly loaded: boolean;
  readonly offline: boolean;
  /** Why the list could not be read, if it could not. */
  readonly error: string | null;
}

export function useBots(): BotsState {
  const daemonActive = isKingsCodeDaemonActive();
  const [bots, setBots] = useState<ReadonlyArray<Bot>>([]);
  const [offline, setOffline] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const applySnapshot = useCallback((raw: unknown) => {
    const snapshot = raw as BotListResult;
    setBots(snapshot.bots);
    setOffline(false);
    setLoaded(true);
    setError(null);
  }, []);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- daemon topic subscription: the snapshot, then live changes
  useEffect(() => {
    if (!KINGSCODE_SUPPORTS.bots || !daemonActive) {
      setBots([]);
      setLoaded(false);
      setError(null);
      return;
    }
    const client = getKingsCodeDaemonClient();
    let active = true;
    const load = () => {
      client
        .request<BotListResult>("bots.subscribe", {})
        .then((snapshot) => {
          if (active) applySnapshot(snapshot);
        })
        .catch((cause: unknown) => {
          if (!active) return;
          setLoaded(true);
          setError(cause instanceof Error ? cause.message : String(cause));
        });
    };
    const unlisten = client.subscribeTopic("bots", (payload) => {
      if (active) applySnapshot(payload);
    });
    load();
    // A dropped socket misses changes; ask again after it reconnects.
    let dropped = false;
    const unlistenConnection =
      typeof client.onConnectionStateChange === "function"
        ? client.onConnectionStateChange((state) => {
            if (state !== "connected") {
              setOffline(true);
              dropped = true;
              return;
            }
            if (!dropped) return;
            dropped = false;
            load();
          })
        : () => undefined;
    return () => {
      active = false;
      unlisten();
      unlistenConnection();
    };
  }, [daemonActive, applySnapshot]);

  return { bots, loaded, error, offline: loaded && offline };
}

function request<TResult>(method: string, params: unknown): Promise<TResult> {
  return getKingsCodeDaemonClient().request<TResult>(method, params);
}

/** The starter bots the gallery offers, in catalog order. */
export async function listBotTemplates(): Promise<ReadonlyArray<BotTemplate>> {
  const result = await request<BotTemplatesResult>("bots.templates", {});
  return result.templates;
}

/** Create a bot; the daemon also creates its home chat. */
export async function createBot(input: BotCreateInput): Promise<Bot> {
  const result = await request<BotMutationResult>("bots.create", input);
  return result.bot;
}

/** Change some of a bot's settings; omitted fields keep their stored value. */
export async function updateBot(input: BotUpdateInput): Promise<Bot> {
  const result = await request<BotMutationResult>("bots.update", input);
  return result.bot;
}

/** Pause or resume a bot. */
export async function setBotPaused(id: string, paused: boolean): Promise<Bot> {
  const input: BotSetPausedInput = { id, paused };
  const result = await request<BotMutationResult>("bots.setPaused", input);
  return result.bot;
}

/** Delete a bot; its chats are archived and its files kept aside. */
export function deleteBot(id: string): Promise<BotDeleteResult> {
  const input: BotDeleteInput = { id };
  return request<BotDeleteResult>("bots.delete", input);
}

/** Read one of a bot's home files: its `SOUL.md` or `MEMORY.md`. */
export function readBotHome(id: string, file: BotHomeFile): Promise<BotReadHomeResult> {
  const input: BotReadHomeInput = { id, file };
  return request<BotReadHomeResult>("bots.readHome", input);
}

/** Replace one of a bot's home files (at most 64 KB of content). */
export function writeBotHome(
  id: string,
  file: BotHomeFile,
  content: string,
): Promise<BotWriteHomeResult> {
  const input: BotWriteHomeInput = { id, file, content };
  return request<BotWriteHomeResult>("bots.writeHome", input);
}

/** List every `.md` playbook in a bot's `skills/` folder. */
export async function listBotSkills(id: string): Promise<ReadonlyArray<BotSkill>> {
  const input: BotSkillsListInput = { id };
  const result = await request<BotSkillsListResult>("bots.skills.list", input);
  return result.skills;
}

/** Create or replace one `.md` playbook in a bot's `skills/` folder. */
export async function writeBotSkill(id: string, name: string, content: string): Promise<BotSkill> {
  const input: BotSkillWriteInput = { id, name, content };
  const result = await request<BotSkillWriteResult>("bots.skills.write", input);
  return result.skill;
}

/** Delete one `.md` playbook from a bot's `skills/` folder. */
export function deleteBotSkill(id: string, name: string): Promise<BotSkillDeleteResult> {
  const input: BotSkillDeleteInput = { id, name };
  return request<BotSkillDeleteResult>("bots.skills.delete", input);
}

/** A bot's chats and its home chat, which may not exist yet. */
export function listBotChats(id: string): Promise<BotChatsListResult> {
  const input: BotChatsListInput = { id };
  return request<BotChatsListResult>("bots.chats.list", input);
}

/** A bot's runs, newest first; `limit` caps how many come back. */
export function listBotRuns(id: string, limit?: number): Promise<BotRunsListResult> {
  const input: BotRunsListInput = limit === undefined ? { id } : { id, limit };
  return request<BotRunsListResult>("bots.runs.list", input);
}

/** Start a run of a bot in a new chat; the daemon refuses while it is paused or over its limits. */
export function runBotNow(id: string, prompt?: string): Promise<BotRunNowResult> {
  const input: BotRunNowInput = prompt === undefined ? { id } : { id, prompt };
  return request<BotRunNowResult>("bots.runNow", input);
}

/** Start another chat with a bot. */
export function createBotChat(id: string, title?: string): Promise<BotChatsNewResult> {
  const input: BotChatsNewInput = title === undefined ? { id } : { id, title };
  return request<BotChatsNewResult>("bots.chats.new", input);
}

/** A bot's time, reminder and webhook triggers, newest first. */
export function listBotSchedules(id: string): Promise<BotSchedulesListResult> {
  const input: BotSchedulesListInput = { id };
  return request<BotSchedulesListResult>("bots.schedules.list", input);
}

/** Create a schedule, or edit one of the bot's own when `input.id` is set. */
export async function upsertBotSchedule(input: BotScheduleUpsertInput): Promise<BotSchedule> {
  const result = await request<BotScheduleMutationResult>("bots.schedules.upsert", input);
  return result.schedule;
}

/** Delete one of a bot's schedules. */
export function deleteBotSchedule(id: string): Promise<BotScheduleDeleteResult> {
  const input: BotScheduleDeleteInput = { id };
  return request<BotScheduleDeleteResult>("bots.schedules.delete", input);
}

/** Wake the bot for one of its schedules at once, leaving the schedule itself alone. */
export async function runBotScheduleNow(id: string): Promise<BotSchedule> {
  const input: BotScheduleRunNowInput = { id };
  const result = await request<BotScheduleMutationResult>("bots.schedules.runNow", input);
  return result.schedule;
}

/** A bot's KingsCode event triggers, oldest first. */
export function listBotEventTriggers(id: string): Promise<BotEventTriggersListResult> {
  const input: BotEventTriggersListInput = { id };
  return request<BotEventTriggersListResult>("bots.eventTriggers.list", input);
}

/** Create an event trigger, or edit one of the bot's own when `input.id` is set. */
export async function upsertBotEventTrigger(
  input: BotEventTriggerUpsertInput,
): Promise<BotEventTrigger> {
  const result = await request<BotEventTriggerMutationResult>("bots.eventTriggers.upsert", input);
  return result.trigger;
}

/** Delete one of a bot's event triggers. */
export function deleteBotEventTrigger(id: string): Promise<BotEventTriggerDeleteResult> {
  const input: BotEventTriggerDeleteInput = { id };
  return request<BotEventTriggerDeleteResult>("bots.eventTriggers.delete", input);
}

/** Run an event trigger's prompt now, as if its event had just happened. */
export async function runBotEventTriggerNow(id: string): Promise<BotEventTrigger> {
  const input: BotEventTriggerRunNowInput = { id };
  const result = await request<BotEventTriggerMutationResult>("bots.eventTriggers.runNow", input);
  return result.trigger;
}

/** A bot's items, open first; `includeClosed` adds the done and canceled ones. */
export function listBotItems(id: string, includeClosed = false): Promise<BotItemsListResult> {
  const input: BotItemsListInput = includeClosed ? { id, includeClosed } : { id };
  return request<BotItemsListResult>("bots.items.list", input);
}

/** One item with its history, oldest first. */
export function showBotItem(id: string): Promise<BotItemShowResult> {
  const input: BotItemShowInput = { id };
  return request<BotItemShowResult>("bots.items.show", input);
}

/** Move an item to another status. */
export async function setBotItemStatus(id: string, status: BotItemStatus): Promise<BotItem> {
  const input: BotItemSetStatusInput = { id, status };
  const result = await request<BotItemMutationResult>("bots.items.setStatus", input);
  return result.item;
}

/** Add a comment to an item's history. */
export async function commentBotItem(id: string, body: string): Promise<BotItem> {
  const input: BotItemCommentInput = { id, body };
  const result = await request<BotItemMutationResult>("bots.items.comment", input);
  return result.item;
}

/** Answer a `needs_you` item's question, which wakes its bot. */
export async function answerBotItem(id: string, answer: string): Promise<BotItem> {
  const input: BotItemAnswerInput = { id, answer };
  const result = await request<BotItemMutationResult>("bots.items.answer", input);
  return result.item;
}
