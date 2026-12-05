/**
 * A bot at a glance: the questions it is waiting on (answerable right here), what it does and
 * when, the model it runs on, the tasks it is working on, and its recent activity.
 */
import type { Bot, BotItem } from "@kingscode/protocol";
import { useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { BrainIcon, CalendarClockIcon, CircleHelpIcon } from "lucide-react";
import { useState } from "react";

import { Button } from "../ui/button";
import { Textarea } from "../ui/textarea";
import { BotActivityTab } from "./BotActivityTab";
import { BotItemsTab } from "./BotItemsTab";
import { useBotModelChoices } from "./BotModelPicker";
import { validateItemAnswer } from "./botItems.logic";
import {
  type BotSummary,
  modelSelectionLabel,
  needsYouItems,
  selectionEffort,
  wakeDescriptions,
} from "./botStatus.logic";
import { answerBotItem } from "./useBots";

/** How many runs the Overview lists. */
const RECENT_RUNS = 5;

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function BotOverviewTab({
  bot,
  bots,
  summary,
}: {
  readonly bot: Bot;
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  readonly bots: ReadonlyArray<Bot>;
  readonly summary: BotSummary;
}) {
  const gt = useGT();
  const questions = needsYouItems(summary);
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto w-full max-w-3xl space-y-6 px-4 py-5 sm:px-6">
        {questions.length === 0 ? null : (
          <section className="space-y-2">
            {questions.map((item) => (
              <QuestionCard key={item.id} bot={bot} item={item} />
            ))}
          </section>
        )}
        <AboutCard bot={bot} summary={summary} />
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
function QuestionCard({ bot, item }: { readonly bot: Bot; readonly item: BotItem }) {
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

/** What the bot does, when it works, and the model it thinks with. */
function AboutCard({ bot, summary }: { readonly bot: Bot; readonly summary: BotSummary }) {
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const { namer } = useBotModelChoices();
  const wakes = wakeDescriptions(summary, messages);
  const effort = selectionEffort(bot.modelSelection);
  const backups = bot.fallback.models.map((model) => modelSelectionLabel(model, namer));
  const openSetup = (section: string) =>
    void navigate({ to: "/bots", search: { bot: bot.id, tab: "setup", section } });

  return (
    <section className="grid gap-4 rounded-2xl border bg-card p-4 sm:grid-cols-2">
      <div className="space-y-1.5">
        <h2 className="flex items-center gap-1.5 text-xs font-semibold text-muted-foreground">
          <CalendarClockIcon aria-hidden="true" className="size-3.5" />
          {gt("When it works")}
        </h2>
        {wakes.length === 0 ? (
          <div className="space-y-1.5">
            <p className="text-sm text-foreground">{gt("Only when you press Run now.")}</p>
            <Button size="xs" variant="outline" onClick={() => openSetup("schedule")}>
              {gt("Set a schedule")}
            </Button>
          </div>
        ) : (
          <ul className="space-y-0.5 text-sm text-foreground">
            {wakes.map((wake, index) => (
              <li key={index}>{wake}</li>
            ))}
          </ul>
        )}
      </div>
      <div className="space-y-1.5">
        <h2 className="flex items-center gap-1.5 text-xs font-semibold text-muted-foreground">
          <BrainIcon aria-hidden="true" className="size-3.5" />
          {gt("Thinks with")}
        </h2>
        <p className="text-sm text-foreground">
          {modelSelectionLabel(bot.modelSelection, namer)}
          {effort === null ? null : (
            <span className="text-muted-foreground">
              {" "}
              · {gt("{level} reasoning", { level: effort })}
            </span>
          )}
        </p>
        {backups.length === 0 ? (
          <button
            type="button"
            className="text-xs text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
            onClick={() => openSetup("brain")}
          >
            {gt("No backup model. Add one so limits don't stop it.")}
          </button>
        ) : (
          <p className="text-xs text-muted-foreground">
            {gt("If it hits a limit: {models}", { models: backups.join(" → ") })}
          </p>
        )}
      </div>
    </section>
  );
}
