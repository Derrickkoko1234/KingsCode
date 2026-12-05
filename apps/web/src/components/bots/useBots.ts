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
  BotHomeFile,
  BotListResult,
  BotMutationResult,
  BotReadHomeInput,
  BotReadHomeResult,
  BotRunNowInput,
  BotRunNowResult,
  BotRunsListInput,
  BotRunsListResult,
  BotSetPausedInput,
  BotUpdateInput,
  BotWriteHomeInput,
  BotWriteHomeResult,
} from "@kingscode/protocol";
import { useCallback, useEffect, useState } from "react";

import { isKingsCodeDaemonActive } from "../../client/daemonBootstrap";
import { getKingsCodeDaemonClient } from "../../client/daemonClient";
import { KINGSCODE_SUPPORTS } from "../../kingsCodeFeatures";

export interface BotsState {
  readonly bots: ReadonlyArray<Bot>;
  /** Whether the daemon's first snapshot has arrived. */
  readonly loaded: boolean;
  /** Why the list could not be read, if it could not. */
  readonly error: string | null;
}

export function useBots(): BotsState {
  const daemonActive = isKingsCodeDaemonActive();
  const [bots, setBots] = useState<ReadonlyArray<Bot>>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const applySnapshot = useCallback((raw: unknown) => {
    const snapshot = raw as BotListResult;
    setBots(snapshot.bots);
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

  return { bots, loaded, error };
}

function request<TResult>(method: string, params: unknown): Promise<TResult> {
  return getKingsCodeDaemonClient().request<TResult>(method, params);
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
