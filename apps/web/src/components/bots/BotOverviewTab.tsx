/**
 * A bot at a glance: the run it is on right now, the questions it is waiting on (answerable
 * right here), its trigger → bot → output pipeline, the tasks it is working on, and its recent
 * activity.
 */
import type { Bot, BotItem, BotRun } from "@kingscode/protocol";
import { formatDuration } from "@t3tools/shared/orchestrationTiming";
import { useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { CheckIcon, CircleHelpIcon, MessageSquareIcon } from "lucide-react";
import { useState } from "react";

import { useNowMinute } from "../../hooks/useNowMinute";
import { useNowSecond } from "../../hooks/useNowSecond";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Textarea } from "../ui/textarea";
import { BotActivityTab } from "./BotActivityTab";
import { BotItemsTab } from "./BotItemsTab";
import { useBotModelChoices } from "./BotModelPicker";
import { BotPipelineStrip } from "./BotPipelineStrip";
import { runSubjectLabel } from "./botActivity.logic";
import type { BotMood } from "./botAvatar.logic";
import { validateItemAnswer } from "./botItems.logic";
import { activeBotRun, type BotSummary, needsYouItems } from "./botStatus.logic";
import { answerBotItem } from "./useBots";

/** How many runs the Overview lists. */
const RECENT_RUNS = 5;

/** How long "Answer sent — waking…" stays up when no new run shows up. */
const ANSWER_NOTICE_MS = 2 * 60_000;

/** Answers sent from this tab, hidden from the questions until the summary catches up. */
interface SentAnswers {
  readonly itemIds: ReadonlySet<string>;
  /** The runs the bot had when the last answer went, so a new one ends the notice. */
  readonly runIdsBefore: ReadonlySet<string>;
  readonly sentAtMs: number;
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function BotOverviewTab({
  bot,
  bots,
  summary,
  mood,
}: {
  readonly bot: Bot;
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  readonly bots: ReadonlyArray<Bot>;
  readonly summary: BotSummary;
  /** The header avatar's mood, including the "waking" moment after Run now. */
  readonly mood: BotMood;
}) {
  const gt = useGT();
  const nowMinute = useNowMinute();
  const nowMs = Date.parse(`${nowMinute}:00.000Z`);
  const [sent, setSent] = useState<SentAnswers | null>(null);
  const questions = needsYouItems(summary).filter((item) => sent?.itemIds.has(item.id) !== true);
  const run = activeBotRun(summary);
  const showSentNotice =
    sent !== null &&
    run === null &&
    nowMs - sent.sentAtMs < ANSWER_NOTICE_MS &&
    !summary.runs.some((candidate) => !sent.runIdsBefore.has(candidate.id));

  const recordAnswer = (itemId: string) =>
    setSent((current) => ({
      itemIds: new Set([...(current?.itemIds ?? []), itemId]),
      runIdsBefore: new Set(summary.runs.map((candidate) => candidate.id)),
      sentAtMs: Date.now(),
    }));

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto w-full max-w-3xl space-y-6 px-4 py-5 sm:px-6">
        {run === null ? null : <LiveRunCard bot={bot} run={run} />}
        {showSentNotice ? (
          <p
            role="status"
            className="flex items-center gap-2 rounded-xl border border-success/30 bg-success/5 px-3 py-2 text-sm"
          >
            <CheckIcon aria-hidden="true" className="size-4 shrink-0 text-success-foreground" />
            {gt("Answer sent — waking {bot}…", { bot: bot.name })}
          </p>
        ) : null}
        {questions.length === 0 ? null : (
          <section className="space-y-2">
            {questions.map((item) => (
              <QuestionCard
                key={item.id}
                bot={bot}
                item={item}
                onAnswered={() => recordAnswer(item.id)}
              />
            ))}
          </section>
        )}
        <BotPipelineStrip mode="live" bot={bot} summary={summary} mood={mood} />
        <section className="space-y-2">
          <h2 className="text-sm font-semibold">{gt("Tasks")}</h2>
          <BotItemsTab bot={bot} bots={bots} embedded />
        </section>
        <section className="space-y-1">
          <h2 className="text-sm font-semibold">{gt("Recent activity")}</h2>
          <BotActivityTab bot={bot} bots={bots} embedded limit={RECENT_RUNS} />
        </section>
      </div>
    </div>
  );
}

/** One question the bot is waiting on, with its suggested answers and a box for your own. */
function QuestionCard({
  bot,
  item,
  onAnswered,
}: {
  readonly bot: Bot;
  readonly item: BotItem;
  /** Called once the daemon has the answer, so the tab can confirm it and hide the card. */
  readonly onAnswered: () => void;
}) {
  const gt = useGT();
  const navigate = useNavigate();
  const [answer, setAnswer] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const question = item.question;
  if (question === null) return null;

  const send = async (value: string) => {
    const problem = validateItemAnswer(value);
    if (problem !== null) {
      setError(problem);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await answerBotItem(item.id, value.trim());
      setAnswer("");
      onAnswered();
    } catch (cause) {
      setError(errorText(cause));
    }
    setBusy(false);
  };

  return (
    <div className="space-y-3 rounded-2xl border border-warning/40 bg-warning/5 p-4">
      <div className="flex items-start gap-2">
        <CircleHelpIcon
          aria-hidden="true"
          className="mt-0.5 size-4 shrink-0 text-warning-foreground"
        />
        <div className="min-w-0 flex-1 space-y-0.5">
          <p className="text-xs font-medium text-warning-foreground">
            {gt("{bot} needs your answer", { bot: bot.name })}
          </p>
          <p className="text-sm text-foreground [overflow-wrap:anywhere]">{question.ask}</p>
        </div>
        <Button
          size="xs"
          variant="ghost"
          onClick={() =>
            void navigate({
              to: "/bots",
              search: { bot: bot.id, tab: "overview", item: item.id },
            })
          }
        >
          {gt("Details")}
        </Button>
      </div>
      {question.options.length === 0 ? null : (
        <div className="flex flex-wrap gap-2">
          {question.options.map((option) => (
            <Button
              key={option}
              size="sm"
              variant={option === question.recommended ? "default" : "outline"}
              disabled={busy}
              onClick={() => void send(option)}
            >
              {option}
              {option === question.recommended ? (
                <span className="text-2xs opacity-80">{gt("Recommended")}</span>
              ) : null}
            </Button>
          ))}
        </div>
      )}
      <div className="flex items-end gap-2">
        <Textarea
          size="sm"
          rows={1}
          className="flex-1"
          aria-label={gt("Your answer")}
          placeholder={gt("Or write your own answer…")}
          value={answer}
          onChange={(event) => setAnswer(event.target.value)}
        />
        <Button
          size="sm"
          variant="outline"
          disabled={busy || answer.trim().length === 0}
          onClick={() => void send(answer)}
        >
          {gt("Send")}
        </Button>
      </div>
      {error === null ? null : (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

/** The run the bot is on right now, with a way into the chat it is writing to. */
function LiveRunCard({ bot, run }: { readonly bot: Bot; readonly run: BotRun }) {
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const nowMs = useNowSecond();
  const { namer } = useBotModelChoices();
  const startedMs = Date.parse(run.startedAt);
  const agent = run.agentId === null ? null : (namer.agentName(run.agentId) ?? run.agentId);
  const model =
    run.agentId === null || run.model === null
      ? null
      : (namer.modelName(run.agentId, run.model) ?? run.model);
  const threadId = run.threadId;
  return (
    <section className="space-y-2 rounded-2xl border border-primary/30 bg-primary/5 p-4">
      <div className="flex flex-wrap items-center gap-2">
        <span
          aria-hidden="true"
          className="size-2 shrink-0 rounded-full bg-primary motion-safe:visible-animate-pulse"
        />
        <h2 className="text-sm font-semibold">
          {run.status === "queued"
            ? gt("{bot} is queued to run", { bot: bot.name })
            : gt("{bot} is working", { bot: bot.name })}
        </h2>
        {Number.isFinite(startedMs) ? (
          <span className="font-mono text-xs text-muted-foreground tabular-nums">
            {formatDuration(Math.max(0, nowMs - startedMs))}
          </span>
        ) : null}
        <div className="min-w-0 flex-1" />
        <Button
          size="xs"
          disabled={threadId === null}
          onClick={() => {
            if (threadId === null) return;
            void navigate({ to: "/bots", search: { bot: bot.id, tab: "chat", chat: threadId } });
          }}
        >
          <MessageSquareIcon className="size-3.5" />
          {gt("Open live chat")}
        </Button>
      </div>
      <p className="truncate font-mono text-xs text-foreground">
        {run.subject === null ? gt("Run now") : runSubjectLabel(run.subject, messages)}
      </p>
      {agent === null ? null : (
        <p className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <span>{model === null ? agent : `${agent} · ${model}`}</span>
          {run.usedBackup ? (
            <Badge size="sm" variant="warning">
              {gt("Backup model")}
            </Badge>
          ) : null}
        </p>
      )}
    </section>
  );
}
