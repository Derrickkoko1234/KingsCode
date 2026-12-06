/**
 * One bot's runs: each row shows what woke it, how it went, and how long it took, with a way back
 * to the chat it wrote to.
 */
import type { Bot, BotRun, BotRunStatus } from "@kingscode/protocol";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { useEffect, useState } from "react";

import { observeVisibleAnimation } from "~/lib/visibleAnimation";
import { formatRelativeTime } from "../../timestampFormat";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { runDurationText, runSubjectLabel } from "./botActivity.logic";
import { useBotModelChoices } from "./BotModelPicker";
import { modelSelectionLabel } from "./botStatus.logic";
import { listBotRuns } from "./useBots";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** The run's outcome as a colored badge; a running one pulses to show it is still going. */
function RunStatusBadge({ status }: { readonly status: BotRunStatus }) {
  const gt = useGT();
  switch (status) {
    case "queued":
      return (
        <Badge size="sm" variant="secondary">
          {gt("Queued")}
        </Badge>
      );
    case "running":
      return (
        <Badge size="sm" variant="secondary">
          <span
            ref={observeVisibleAnimation}
            aria-hidden="true"
            className="size-1.5 motion-safe:visible-animate-pulse rounded-full bg-current"
          />
          {gt("Running")}
        </Badge>
      );
    case "done":
      return (
        <Badge size="sm" variant="success">
          {gt("Done")}
        </Badge>
      );
    case "quiet":
      return (
        <Badge size="sm" variant="secondary">
          {gt("Nothing to report")}
        </Badge>
      );
    case "failed":
      return (
        <Badge size="sm" variant="error">
          {gt("Failed")}
        </Badge>
      );
    case "cancelled":
      return (
        <Badge size="sm" variant="secondary">
          {gt("Cancelled")}
        </Badge>
      );
  }
}

export function BotActivityTab({
  bot,
  bots,
  embedded = false,
  limit,
}: {
  readonly bot: Bot;
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  readonly bots: ReadonlyArray<Bot>;
  /** Drawn inside another page's scroll area, without its own. */
  readonly embedded?: boolean;
  /** At most this many runs. */
  readonly limit?: number;
}) {
  const { namer } = useBotModelChoices();
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const search = useSearch({ from: "/_chat/bots" });
  const [runs, setRuns] = useState<ReadonlyArray<BotRun> | null>(null);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the bot's runs from the daemon when the bot changes or the bots topic pushes
  useEffect(() => {
    let active = true;
    setError(null);
    listBotRuns(bot.id, limit)
      .then((result) => {
        if (active) setRuns(result.runs);
      })
      .catch((cause: unknown) => {
        if (active) setError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [bot.id, bots, limit]);

  const openChat = (threadId: string) => {
    void navigate({ to: "/bots", search: { ...search, bot: bot.id, tab: "chat", chat: threadId } });
  };

  const pad = embedded ? "py-1" : "p-3";
  if (runs === null) {
    return error === null ? (
      <p className={`${pad} text-xs text-muted-foreground`} role="status">
        {gt("Loading…")}
      </p>
    ) : (
      <p role="alert" className={`${pad} text-xs text-destructive`}>
        {error}
      </p>
    );
  }

  if (runs.length === 0) {
    return (
      <p className={`${pad} text-xs text-muted-foreground`}>
        {gt("Nothing yet. The bot's work shows up here each time it runs.")}
      </p>
    );
  }

  return (
    <div className={embedded ? undefined : "min-h-0 flex-1 overflow-y-auto"}>
      {error === null ? null : (
        <p role="alert" className="px-3 pt-3 text-xs text-destructive sm:px-4">
          {error}
        </p>
      )}
      <ul className="divide-y divide-border/50">
        {runs.map((run) => {
          const duration = runDurationText(run.startedAt, run.finishedAt);
          const threadId = run.threadId;
          return (
            <li key={run.id} className={embedded ? "py-2.5" : "px-3 py-3 sm:px-4"}>
              <div className="flex flex-wrap items-center gap-2">
                <RunStatusBadge status={run.status} />
                <span className="text-xs text-muted-foreground">
                  {runSubjectLabel(run.subject, messages)}
                </span>
                <span className="text-xs text-muted-foreground">
                  {formatRelativeTime(run.startedAt)?.label ?? ""}
                </span>
                {duration === null ? null : (
                  <span className="text-xs text-muted-foreground">{duration}</span>
                )}
                {run.usedBackup && run.agentId !== null ? (
                  <Badge size="sm" variant="outline">
                    {gt("On backup: {model}", {
                      model: modelSelectionLabel(
                        {
                          agentId: run.agentId,
                          instanceId: run.agentId,
                          model: run.model,
                          options: null,
                        },
                        namer,
                      ),
                    })}
                  </Badge>
                ) : null}
                {threadId === null ? null : (
                  <Button
                    size="xs"
                    variant="link"
                    className="ml-auto"
                    onClick={() => openChat(threadId)}
                  >
                    {gt("Open chat")}
                  </Button>
                )}
              </div>
              {run.status === "failed" ? (
                <p className="mt-1 line-clamp-2 text-xs text-destructive [overflow-wrap:anywhere]">
                  {run.error ?? run.summary ?? gt("The run failed.")}
                </p>
              ) : run.summary === null ? null : (
                <p className="mt-1 line-clamp-2 text-xs text-muted-foreground [overflow-wrap:anywhere]">
                  {run.summary}
                </p>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}
