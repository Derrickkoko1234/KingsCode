// Subscribe per machine, but request run details only for bots that fit in the shortcut row.
import { type BotSummary } from "@kingscode/client/botStatus";
import type { Bot } from "@kingscode/protocol";
import { useIsFocused, useRouter } from "expo-router";
import { useEffect, useState, type Dispatch, type SetStateAction } from "react";
import { Pressable, StyleSheet, Text, View } from "react-native";

import { botStatus, inboxBots, type BotSession } from "./bots.ts";
import { spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";
import { KingsBotAvatar } from "./KingsBotAvatar.tsx";
import { useMobileEnvironments } from "./mobileEnvironments.tsx";

type Directory = Map<BotSession, readonly Bot[]>;

function MachineBots({
  session,
  update,
}: {
  session: BotSession;
  update: Dispatch<SetStateAction<Directory>>;
}) {
  useEffect(() => {
    const clear = () =>
      update((previous) => {
        if (!previous.has(session)) return previous;
        const next = new Map(previous);
        next.delete(session);
        return next;
      });
    const stop = session.subscribe(
      (snapshot) => update((previous) => new Map(previous).set(session, snapshot.bots)),
      clear,
    );
    return () => {
      stop();
      clear();
    };
  }, [session, update]);
  return null;
}

function Shortcut({
  bot,
  environmentId,
  label,
  session,
  nowMs,
}: {
  bot: Bot;
  environmentId: string;
  label: string;
  session: BotSession;
  nowMs: number;
}) {
  const colors = useBrowserColors();
  const router = useRouter();
  const [summary, setSummary] = useState<BotSummary>();
  useEffect(() => {
    const request = new AbortController();
    void session.readSummary(bot.id, 3, request.signal).then(
      (value) => {
        if (!request.signal.aborted) setSummary(value);
      },
      () => {},
    );
    return () => request.abort();
  }, [bot, session]);
  const status = summary && botStatus(bot, summary, nowMs);
  const tint =
    status?.tone === "failed"
      ? colors.danger
      : status?.tone === "input"
        ? colors.action
        : status?.tone === "working"
          ? colors.accent
          : status?.tone === "done"
            ? colors.online
            : colors.muted;
  return (
    <Pressable
      accessibilityRole="link"
      accessibilityLabel={[bot.name, label, status?.label].filter(Boolean).join(", ")}
      onPress={() =>
        router.push({
          pathname: "/workspaces/[environmentId]/bots/[botId]",
          params: { environmentId, botId: bot.id },
        })
      }
      style={({ pressed }) => [
        styles.tile,
        { backgroundColor: pressed ? colors.raised : colors.card },
      ]}
    >
      <View style={[styles.stage, { backgroundColor: withAlpha(tint, 0.09) }]}>
        <KingsBotAvatar bot={bot} summary={summary} nowMs={nowMs} size={54} />
        {status && status.tone !== "quiet" && (
          <View style={[styles.dot, { backgroundColor: tint, borderColor: colors.card }]} />
        )}
      </View>
      <Text numberOfLines={1} style={[styles.name, { color: colors.text }]}>
        {bot.name}
      </Text>
    </Pressable>
  );
}

/** Up to three bots below search. No placeholders when a machine has fewer. */
export function InboxBots({ nowMs }: { nowMs: number }) {
  const { environments, connections } = useMobileEnvironments();
  const focused = useIsFocused();
  const [directory, update] = useState<Directory>(new Map());
  if (!focused) return null;
  const machines = environments.flatMap(({ id, label }) => {
    const connection = connections[id];
    const session = connection?.status === "connected" && connection.threadSession?.bots;
    return session ? [{ id, label, session, bots: directory.get(session) ?? [] }] : [];
  });
  const entries = inboxBots(machines);
  return (
    <>
      {machines.map(({ id, session }) => (
        <MachineBots key={id} session={session} update={update} />
      ))}
      {entries.length > 0 && (
        <View style={styles.row}>
          {entries.map(({ bot, environmentId }) => {
            const machine = machines.find(({ id }) => id === environmentId);
            return (
              machine && (
                <Shortcut
                  key={JSON.stringify([environmentId, bot.id])}
                  bot={bot}
                  environmentId={environmentId}
                  session={machine.session}
                  label={machine.label}
                  nowMs={nowMs}
                />
              )
            );
          })}
        </View>
      )}
    </>
  );
}

const styles = StyleSheet.create({
  row: { flexDirection: "row", gap: spacing.sm, marginTop: spacing.md },
  tile: {
    flex: 1,
    minWidth: 0,
    alignItems: "center",
    borderRadius: 18,
    borderCurve: "continuous",
    paddingVertical: spacing.sm,
    paddingHorizontal: spacing.xs,
    gap: 4,
  },
  stage: {
    width: 52,
    height: 52,
    borderRadius: 26,
    justifyContent: "center",
    alignItems: "center",
  },
  dot: {
    position: "absolute",
    bottom: 0,
    right: 0,
    width: 12,
    height: 12,
    borderRadius: 6,
    borderWidth: 2,
  },
  name: { fontSize: 13, fontWeight: "600", maxWidth: "100%" },
});
