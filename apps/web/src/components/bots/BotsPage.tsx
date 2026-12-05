/**
 * Bots: helpers with one job each, that work on their own schedule and check in with you. The
 * page opens on every bot as a card; a bot opens on its Overview, with its Chat and its Setup
 * one tab away.
 */
import type { Bot } from "@kingscode/protocol";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { T, useGT, useMessages } from "gt-react";
import { CalendarPlusIcon, PauseIcon, PlayIcon, PlusIcon } from "lucide-react";
import { useState } from "react";

import { isKingsCodeDaemonActive } from "../../client/daemonBootstrap";
import { isElectron } from "~/env";
import { useNowMinute } from "../../hooks/useNowMinute";
import { cn } from "../../lib/utils";
import { WorkspaceBreadcrumb, WorkspaceBreadcrumbItem } from "../WorkspaceBreadcrumb";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { SidebarInset } from "../ui/sidebar";
import { Toggle, ToggleGroup } from "../ui/toggle-group";
import { BotAvatar } from "./BotAvatar";
import { BotChatTab } from "./BotChatTab";
import { BotOverviewTab } from "./BotOverviewTab";
import { BotSetupTab } from "./BotSetupTab";
import { BotsHome } from "./BotsHome";
import { NewBotDialog } from "./NewBotDialog";
import { botMood, botStatusLine, hasActiveTriggers, needsYouItems } from "./botStatus.logic";
import { useBotSummary } from "./useBotSummary";
import { runBotNow, setBotPaused, useBots } from "./useBots";

export type BotTab = "overview" | "chat" | "setup";

export interface BotsSearch {
  readonly bot?: string;
  readonly tab?: BotTab;
  readonly chat?: string;
  readonly item?: string;
  /** A Setup section to scroll to. */
  readonly section?: string;
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function BotsPage() {
  const search = useSearch({ from: "/_chat/bots" });
  const navigate = useNavigate();
  const gt = useGT();
  const { bots, loaded, error } = useBots();
  const daemonActive = isKingsCodeDaemonActive();
  const [newBot, setNewBot] = useState<{ readonly templateId?: string } | null>(null);
  const selected =
    search.bot === undefined ? null : (bots.find((bot) => bot.id === search.bot) ?? null);

  return (
    <SidebarInset className="h-dvh min-h-0 overflow-hidden overscroll-y-none">
      <div className="flex min-h-0 flex-1 flex-col">
        <WorkspacePageHeader electron={isElectron} className="border-b">
          <WorkspaceBreadcrumb ariaLabel={gt("Bots breadcrumb")}>
            {selected === null ? (
              <WorkspaceBreadcrumbItem current>
                <h1 className="truncate">
                  <T>Bots</T>
                </h1>
              </WorkspaceBreadcrumbItem>
            ) : (
              <>
                <WorkspaceBreadcrumbItem>
                  <button
                    type="button"
                    className="truncate hover:text-foreground"
                    onClick={() => void navigate({ to: "/bots", search: {} })}
                  >
                    {gt("Bots")}
                  </button>
                </WorkspaceBreadcrumbItem>
                <WorkspaceBreadcrumbItem current>
                  <h1 className="truncate">{selected.name}</h1>
                </WorkspaceBreadcrumbItem>
              </>
            )}
          </WorkspaceBreadcrumb>
          <div className="min-w-0 flex-1" />
          {selected === null && daemonActive && bots.length > 0 ? (
            <Button size="sm" onClick={() => setNewBot({})}>
              <PlusIcon className="size-3.5" />
              {gt("New bot")}
            </Button>
          ) : null}
        </WorkspacePageHeader>
        {!daemonActive ? (
          <p className="p-6 text-sm text-muted-foreground">
            {gt("Bots run in the KingsCode app.")}
          </p>
        ) : error !== null ? (
          <p role="alert" className="p-6 text-sm text-destructive">
            {error}
          </p>
        ) : !loaded ? (
          <p className="p-6 text-sm text-muted-foreground" role="status">
            {gt("Loading bots…")}
          </p>
        ) : selected === null ? (
          <BotsHome
            bots={bots}
            onNewBot={(templateId) => setNewBot(templateId === undefined ? {} : { templateId })}
          />
        ) : (
          <BotDetail key={selected.id} bot={selected} bots={bots} />
        )}
      </div>
      <NewBotDialog
        open={newBot !== null}
        {...(newBot?.templateId === undefined ? {} : { initialTemplateId: newBot.templateId })}
        onOpenChange={(open) => {
          if (!open) setNewBot(null);
        }}
      />
    </SidebarInset>
  );
}

/** One bot: its live avatar and status, what to do about it, and its three tabs. */
function BotDetail({ bot, bots }: { readonly bot: Bot; readonly bots: ReadonlyArray<Bot> }) {
  const gt = useGT();
  const messages = useMessages();
  const search = useSearch({ from: "/_chat/bots" });
  const navigate = useNavigate();
  const nowMinute = useNowMinute();
  const nowMs = Date.parse(`${nowMinute}:00.000Z`);
  const { summary, loaded } = useBotSummary(bot.id, bots);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const tab: BotTab = search.tab ?? "overview";
  const mood = botMood(bot, summary);
  const questions = needsYouItems(summary).length;
  const unscheduled = loaded && !bot.paused && !hasActiveTriggers(summary);

  const select = (next: BotTab) =>
    void navigate({ to: "/bots", search: { bot: bot.id, tab: next } });

  const act = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setActionError(null);
    try {
      await work();
    } catch (cause) {
      setActionError(errorText(cause));
    }
    setBusy(false);
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="border-b">
        <div className="mx-auto flex w-full max-w-5xl flex-wrap items-center gap-4 px-4 py-4 sm:px-6">
          <BotAvatar avatar={bot.avatar} avatarKey={bot.id} size="xl" mood={mood} />
          <div className="min-w-0 flex-1 space-y-0.5">
            <h2 className="truncate text-lg font-semibold">{bot.name}</h2>
            <p
              className={cn(
                "text-sm",
                mood === "needs-you"
                  ? "text-warning-foreground"
                  : mood === "failing"
                    ? "text-destructive"
                    : "text-muted-foreground",
              )}
            >
              {botStatusLine(bot, summary, nowMs, messages)}
            </p>
            {bot.purpose.length === 0 ? null : (
              <p className="line-clamp-2 text-xs text-muted-foreground">{bot.purpose}</p>
            )}
            {actionError === null ? null : (
              <p role="alert" className="text-xs text-destructive">
                {actionError}
              </p>
            )}
          </div>
          <div className="flex items-center gap-2">
            <Button
              size="sm"
              disabled={bot.paused || busy || mood === "working"}
              onClick={() =>
                void act(async () => {
                  await runBotNow(bot.id);
                })
              }
            >
              <PlayIcon className="size-3.5" />
              {gt("Run now")}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => void act(() => setBotPaused(bot.id, !bot.paused))}
            >
              {bot.paused ? <PlayIcon className="size-3.5" /> : <PauseIcon className="size-3.5" />}
              {bot.paused ? gt("Resume") : gt("Pause")}
            </Button>
          </div>
        </div>
        {unscheduled ? (
          <div className="mx-auto flex w-full max-w-5xl flex-wrap items-center gap-2 px-4 pb-3 text-xs text-muted-foreground sm:px-6">
            <CalendarPlusIcon aria-hidden="true" className="size-3.5" />
            <span className="min-w-0 flex-1">
              {gt("Nothing wakes {bot} yet, so it only works when you press Run now.", {
                bot: bot.name,
              })}
            </span>
            <Button
              size="xs"
              variant="outline"
              onClick={() =>
                void navigate({
                  to: "/bots",
                  search: { bot: bot.id, tab: "setup", section: "schedule" },
                })
              }
            >
              {gt("Choose when it works")}
            </Button>
          </div>
        ) : null}
        <div className="mx-auto w-full max-w-5xl px-4 pb-2 sm:px-6">
          <ToggleGroup
            aria-label={gt("Bot sections")}
            variant="segmented"
            value={[tab]}
            onValueChange={(next) => {
              const chosen = next[0];
              if (chosen === "overview" || chosen === "chat" || chosen === "setup") select(chosen);
            }}
          >
            <Toggle value="overview">
              {gt("Overview")}
              {questions > 0 ? (
                <Badge size="sm" variant="warning" className="tabular-nums">
                  {questions}
                </Badge>
              ) : null}
            </Toggle>
            <Toggle value="chat">{gt("Chat")}</Toggle>
            <Toggle value="setup">{gt("Setup")}</Toggle>
          </ToggleGroup>
        </div>
      </div>
      {tab === "overview" ? (
        <BotOverviewTab bot={bot} bots={bots} summary={summary} />
      ) : tab === "chat" ? (
        <BotChatTab bot={bot} />
      ) : (
        <BotSetupTab bot={bot} bots={bots} />
      )}
    </div>
  );
}
