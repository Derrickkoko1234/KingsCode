/**
 * One bot's runs: each row shows what woke it, how it went, and how long it took, with a way back
 * to the chat it wrote to.
 */
import type { Bot, BotRun, BotRunStatus } from "@kingscode/protocol";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { useEffect, useState } from "react";

import { formatRelativeTime } from "../../timestampFormat";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { runDurationText, runSubjectLabel } from "./botActivity.logic";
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
          <span aria-hidden="true" className="size-1.5 animate-pulse rounded-full bg-current" />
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
}: {
  readonly bot: Bot;
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  readonly bots: ReadonlyArray<Bot>;
}) {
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
    listBotRuns(bot.id)
      .then((result) => {
        if (active) setRuns(result.runs);
      })
      .catch((cause: unknown) => {
        if (active) setError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [bot.id, bots]);

  const openChat = (threadId: string) => {
    void navigate({ to: "/bots", search: { ...search, bot: bot.id, tab: "chat", chat: threadId } });
  };

  if (runs === null) {
    return error === null ? (
      <p className="p-3 text-xs text-muted-foreground" role="status">
        {gt("Loading…")}
      </p>
    ) : (
      <p role="alert" className="p-3 text-xs text-destructive">
        {error}
      </p>
    );
  }

  if (runs.length === 0) {
    return (
      <p className="p-3 text-xs text-muted-foreground">
        {gt("No runs yet. Bots run when a trigger fires or when you press Run now.")}
      </p>
    );
  }

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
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
            <li key={run.id} className="px-3 py-3 sm:px-4">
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
