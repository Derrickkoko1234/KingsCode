import type { BotSummary } from "@kingscode/client/botStatus";
import type { Bot, BotListResult } from "@kingscode/protocol";
import { useIsFocused, type Href } from "expo-router";
import { useEffect, useState } from "react";

import { AutomationNotice, AutomationPill } from "./automationView.tsx";
import { botStatus } from "./bots.ts";
import { useMobileEnvironments } from "./mobileEnvironments.tsx";

interface BotReading {
  readonly snapshot?: BotListResult;
  readonly failed?: boolean;
}

/** Keeps bot details current while a machine's bot screen is in view. */
export function useMachineBots(environmentId: string, botId?: string) {
  const { environments, connections, refresh, isLoading } = useMobileEnvironments();
  const machine = environments.find(({ id }) => id === environmentId);
  const connection = machine && connections[environmentId];
  const session = connection?.threadSession?.bots;
  const focused = useIsFocused();
  const [reading, setReading] = useState<BotReading>({});
  const [summaries, setSummaries] = useState<ReadonlyMap<string, BotSummary>>(new Map());
  const [summaryFailed, setSummaryFailed] = useState(false);
  const [revision, setRevision] = useState(0);
  const [refreshing, setRefreshing] = useState(false);
  const { snapshot } = reading;

  useEffect(() => {
    if (!focused || !session) return;
    return session.subscribe(
      (snapshot) => {
        setReading({ snapshot });
        setRefreshing(false);
      },
      () => {
        setReading((previous) => ({ ...previous, failed: true }));
        setRefreshing(false);
      },
    );
  }, [focused, session, revision]);

  useEffect(() => {
    if (!focused || !session || !snapshot) return;
    const request = new AbortController();
    const bots = botId ? snapshot.bots.filter(({ id }) => id === botId) : snapshot.bots;
    void Promise.allSettled(
      bots.map(
        async ({ id }) =>
          [id, await session.readSummary(id, botId ? 8 : 3, request.signal)] as const,
      ),
    ).then((results) => {
      if (request.signal.aborted) return;
      setSummaries((previous) => {
        const next = new Map<string, BotSummary>();
        results.forEach((result, index) => {
          if (result.status === "fulfilled") next.set(...result.value);
          else {
            const id = bots[index].id;
            const last = previous.get(id);
            if (last) next.set(id, last);
          }
        });
        return next;
      });
      setSummaryFailed(results.some(({ status }) => status === "rejected"));
    });
    return () => request.abort();
  }, [botId, focused, session, snapshot]);

  async function refreshBots() {
    if (session) {
      setRefreshing(true);
      setRevision((value) => value + 1);
    } else {
      await refresh(environmentId);
    }
  }

  const loading =
    isLoading ||
    (!snapshot &&
      !reading.failed &&
      (session !== undefined || connection?.status === "connecting"));
  return {
    machine,
    status: connection?.status,
    session,
    focused,
    snapshot,
    summaries,
    loading,
    failed: session !== undefined && (reading.failed || summaryFailed),
    refreshing: refreshing && session !== undefined,
    refreshBots,
  };
}

/** Shows bot status once the underlying run and schedule data has arrived. */
export function BotStatus({
  bot,
  summary,
  nowMs,
}: {
  readonly bot: Bot;
  readonly summary?: BotSummary | undefined;
  readonly nowMs: number;
}) {
  if (!summary) {
    if (bot.paused) return <AutomationPill label={bot.disabledReason ?? "Paused"} />;
    return null;
  }
  return <AutomationPill {...botStatus(bot, summary, nowMs)} />;
}

/** Links to the ordinary timeline and composer for a chat on this machine. */
export function botChatHref(environmentId: string, threadId: string): Href {
  return { pathname: "/thread/[environmentId]/[threadId]", params: { environmentId, threadId } };
}

/** Explains why the machine's bot list is empty. */
export function BotListNotice({
  loading,
  paired,
  loaded,
}: {
  readonly loading: boolean;
  readonly paired: boolean;
  readonly loaded: boolean;
}) {
  return (
    <AutomationNotice
      loading={loading}
      message={
        loading
          ? "Loading bots…"
          : !paired
            ? "This machine is no longer paired."
            : loaded
              ? "No bots on this machine."
              : "Connect this machine to see its bots."
      }
    />
  );
}
