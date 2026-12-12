import { KingsBotAvatar } from "../../../../../src/KingsBotAvatar.tsx";
import { httpUrlOrNull } from "@kingscode/client/notificationActions";
import { botItemAnswerIssue } from "@kingscode/client/botStatus";
import type { BotChatsListResult, BotItem, BotRunStatus } from "@kingscode/protocol";
import {
  scheduleLabel,
  scheduledTaskRunStatusLabel,
} from "@t3tools/client-runtime/scheduled-task-presentation";
import { Stack, useLocalSearchParams, useNavigation, useRouter } from "expo-router";
import { useEffect, useRef, useState } from "react";
import { Linking, StyleSheet, TextInput, View } from "react-native";

import { describeNextScheduledRun } from "../../../../../src/automations.ts";
import {
  AutomationCell,
  AutomationGroup,
  AutomationNotice,
  AutomationPill,
  AutomationScroll,
  AutomationText,
  useAutomationClock,
} from "../../../../../src/automationView.tsx";
import {
  botChatHref,
  BotListNotice,
  BotStatus,
  useMachineBots,
} from "../../../../../src/botView.tsx";
import {
  BrowserRow,
  formatRelativeTime,
  useBrowserColors,
} from "../../../../../src/browserRows.tsx";
import type { BotSession } from "../../../../../src/bots.ts";

const RUN_STATUS = {
  queued: { label: "Queued", tone: "working" },
  running: { label: "Running", tone: "working" },
  done: { label: "Done", tone: "done" },
  quiet: { label: "Nothing to report", tone: "quiet" },
  failed: { label: "Failed", tone: "failed" },
  cancelled: { label: "Cancelled", tone: "quiet" },
} as const satisfies Record<BotRunStatus, { label: string; tone: string }>;

type BotRoute = {
  readonly environmentId: string;
  readonly botId: string;
  readonly itemId?: string;
};

export default function BotScreen() {
  const route = useLocalSearchParams<BotRoute>();
  return (
    <BotDetails key={JSON.stringify([route.environmentId, route.botId, route.itemId])} {...route} />
  );
}

function BotDetails({ environmentId, botId, itemId }: BotRoute) {
  const router = useRouter();
  const navigation = useNavigation();
  const nowMs = useAutomationClock();
  const {
    machine,
    status,
    session,
    focused,
    snapshot,
    summaries,
    loading,
    failed,
    refreshing,
    refreshBots,
  } = useMachineBots(environmentId, botId);
  const bot = snapshot?.bots.find(({ id }) => id === botId);
  const summary = summaries.get(botId);
  const [chats, setChats] = useState<BotChatsListResult>();
  const [item, setItem] = useState<BotItem>();
  const [chatFailed, setChatFailed] = useState(false);
  const [itemFailed, setItemFailed] = useState(false);
  const [starting, setStarting] = useState(false);
  const startingChat = useRef(false);
  const [startFailed, setStartFailed] = useState(false);
  const hasBot = bot !== undefined;

  useEffect(() => {
    if (!focused || !session || !hasBot) return;
    const request = new AbortController();
    void session.listChats(botId, request.signal).then(
      (data) => {
        if (request.signal.aborted) return;
        setChats(data);
        setChatFailed(false);
      },
      () => {
        if (!request.signal.aborted) setChatFailed(true);
      },
    );
    if (itemId) {
      void session.showItem(itemId, request.signal).then(
        ({ item }) => {
          if (request.signal.aborted) return;
          setItem(item.botId === botId ? item : undefined);
          setItemFailed(item.botId !== botId);
        },
        () => {
          if (!request.signal.aborted) setItemFailed(true);
        },
      );
    }
    return () => request.abort();
  }, [botId, itemId, focused, session, hasBot, snapshot]);

  async function startChat() {
    if (startingChat.current || !session) return;
    startingChat.current = true;
    setStarting(true);
    setStartFailed(false);
    try {
      const threadId = await session.startChat(botId);
      if (navigation.isFocused()) router.push(botChatHref(environmentId, threadId));
    } catch {
      setStartFailed(true);
    } finally {
      startingChat.current = false;
      setStarting(false);
    }
  }

  const homeThreadId = chats?.homeThreadId ?? bot?.homeThreadId;
  const otherChats = chats?.threads.filter(({ id }) => id !== homeThreadId) ?? [];

  return (
    <AutomationScroll refreshing={refreshing} onRefresh={() => void refreshBots()}>
      <Stack.Screen options={{ title: bot?.name ?? "Bot" }} />
      {failed && (
        <AutomationNotice message="Could not load all bot information. Pull to retry." error />
      )}
      {bot && machine ? (
        <>
          <AutomationGroup title={machine.label} machine={{ status }}>
            <AutomationCell>
              <View style={{ alignSelf: "center" }}>
                <KingsBotAvatar bot={bot} summary={summary} nowMs={nowMs} size={112} />
              </View>
              {bot.purpose.length > 0 && <AutomationText>{bot.purpose}</AutomationText>}
              <BotStatus bot={bot} summary={summary} nowMs={nowMs} />
            </AutomationCell>
          </AutomationGroup>
          {itemId && (
            <AutomationGroup title="Notification item">
              {item && (
                <BotItemRow
                  key={item.id}
                  item={item}
                  environmentId={environmentId}
                  session={session}
                />
              )}
              {itemFailed && (
                <AutomationNotice message="This bot item could not be opened." error />
              )}
              {!item && !itemFailed && (
                <AutomationNotice
                  loading={!!session}
                  message={session ? "Loading item…" : "Connect this machine to open the item."}
                />
              )}
            </AutomationGroup>
          )}
          <AutomationGroup title="Chats">
            {homeThreadId && (
              <BrowserRow
                grouped
                icon="house"
                title="Home chat"
                href={botChatHref(environmentId, homeThreadId)}
              />
            )}
            {otherChats.map((chat) => (
              <BrowserRow
                key={chat.id}
                grouped
                icon="bubble.left"
                title={chat.title.trim() || "Untitled chat"}
                href={botChatHref(environmentId, chat.id)}
              />
            ))}
            {chatFailed && (
              <AutomationNotice message="Could not load chats. Pull to retry." error />
            )}
            {startFailed && <AutomationNotice message="Could not start the chat." error />}
            <BrowserRow
              grouped
              icon="plus.bubble"
              title={starting ? "Starting chat…" : "New chat"}
              disabled={!session || starting}
              onPress={() => void startChat()}
            />
          </AutomationGroup>
          {summary && (
            <>
              <AutomationGroup title="Schedules and triggers">
                {summary.schedules.map(({ task }) => {
                  const schedule =
                    task.schedule.type === "webhook"
                      ? { type: "webhook" as const, signature: null, maxDeliveryAgeMinutes: null }
                      : task.schedule;
                  return (
                    <AutomationCell key={task.id}>
                      <AutomationText variant="title">{task.title}</AutomationText>
                      <AutomationText>{scheduleLabel(schedule)}</AutomationText>
                      <AutomationText>
                        {describeNextScheduledRun(
                          { ...task, schedule, nextRunAt: task.nextRunAt ?? null },
                          nowMs,
                        )}
                      </AutomationText>
                      <AutomationText>
                        {scheduledTaskRunStatusLabel(task.lastRunStatus)}
                      </AutomationText>
                    </AutomationCell>
                  );
                })}
                {summary.triggers.map(({ automation }) => (
                  <AutomationCell key={automation.id}>
                    <AutomationText variant="title">{automation.name}</AutomationText>
                    <AutomationPill label={automation.enabled ? "Enabled" : "Paused"} />
                  </AutomationCell>
                ))}
                {summary.schedules.length === 0 && summary.triggers.length === 0 && (
                  <AutomationNotice message="No schedules or event triggers." />
                )}
              </AutomationGroup>
              <AutomationGroup title="Recent runs">
                {summary.runs.map((run) => (
                  <AutomationCell key={run.id}>
                    <AutomationPill {...RUN_STATUS[run.status]} />
                    <AutomationText>
                      {formatRelativeTime(Date.parse(run.startedAt), nowMs)}
                    </AutomationText>
                    {run.summary && <AutomationText>{run.summary}</AutomationText>}
                    {run.error && <AutomationText variant="error">{run.error}</AutomationText>}
                    {run.threadId && (
                      <BrowserRow
                        grouped
                        icon="bubble.left"
                        title="Open run chat"
                        href={botChatHref(environmentId, run.threadId)}
                      />
                    )}
                  </AutomationCell>
                ))}
                {summary.runs.length === 0 && <AutomationNotice message="No runs yet." />}
              </AutomationGroup>
            </>
          )}
        </>
      ) : (
        !failed &&
        (snapshot && machine ? (
          <AutomationNotice message="This bot is no longer available on this machine." />
        ) : (
          <BotListNotice loading={loading} paired={!!machine} loaded={!!snapshot} />
        ))
      )}
    </AutomationScroll>
  );
}

function BotItemRow({
  item,
  environmentId,
  session,
}: {
  readonly item: BotItem;
  readonly environmentId: string;
  readonly session: BotSession | undefined;
}) {
  const colors = useBrowserColors();
  const [answer, setAnswer] = useState("");
  const [answeredVersion, setAnsweredVersion] = useState<number>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const pending = useRef(false);
  const question = answeredVersion !== item.version ? item.question : null;

  async function send(value: string) {
    if (!session || pending.current || botItemAnswerIssue(value) !== null) return;
    pending.current = true;
    setBusy(true);
    setError(undefined);
    try {
      await session.answerItem(item.id, value.trim());
      setAnsweredVersion(item.version);
      setAnswer("");
    } catch {
      setError("Could not send your answer.");
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  return (
    <AutomationCell>
      <AutomationText variant="title">{item.title}</AutomationText>
      {item.doneMeans && <AutomationText>{item.doneMeans}</AutomationText>}
      {question && (
        <>
          <AutomationText>{question.ask}</AutomationText>
          {question.options.map((option, index) => (
            <BrowserRow
              key={index}
              grouped
              title={option}
              icon="arrowshape.turn.up.left"
              onPress={() => void send(option)}
              disabled={!session || busy}
            >
              {option === question.recommended && <AutomationText>Recommended</AutomationText>}
            </BrowserRow>
          ))}
          <TextInput
            accessibilityLabel="Your answer"
            placeholder="Your answer"
            placeholderTextColor={colors.muted}
            multiline
            maxLength={4000}
            editable={!!session && !busy}
            value={answer}
            onChangeText={setAnswer}
            style={[styles.answer, { color: colors.text, backgroundColor: colors.raised }]}
          />
          <BrowserRow
            grouped
            icon="paperplane"
            title="Send answer"
            disabled={!session || busy || botItemAnswerIssue(answer) !== null}
            onPress={() => void send(answer)}
          />
        </>
      )}
      {answeredVersion === item.version && <AutomationPill label="Answer sent" tone="done" />}
      {item.links.map((link, index) => {
        if (link.type === "thread") {
          return (
            <BrowserRow
              key={index}
              grouped
              icon="bubble.left"
              title="Open related chat"
              href={botChatHref(environmentId, link.threadId)}
            />
          );
        }
        const url = httpUrlOrNull(link.url);
        return (
          url && (
            <BrowserRow
              key={index}
              grouped
              icon="link"
              title="Open related link"
              onPress={() =>
                void Linking.openURL(url).catch(() => setError("Could not open the link."))
              }
            />
          )
        );
      })}
      {error && <AutomationText variant="error">{error}</AutomationText>}
    </AutomationCell>
  );
}

const styles = StyleSheet.create({
  answer: { minHeight: 56, borderRadius: 10, padding: 12, fontSize: 16 },
});
