/**
 * Bots: helpers with one job each, that work on their own schedule and check in with you. The
 * page opens on every bot as a card; a bot opens on its Overview, with its Chat and its Setup
 * one tab away.
 */
import type { Bot } from "@kingscode/protocol";
import { ThreadId } from "@t3tools/contracts";
import { scopeThreadRef } from "@t3tools/client-runtime/environment";
import { deriveThreadStructureRuntime } from "@t3tools/client-runtime/state/thread-execution";
import { usePrimaryEnvironmentId } from "../../state/environments";
import { useQuietThreadProjection } from "../../state/entities";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { T, useGT, useMessages } from "gt-react";
import {
  CalendarPlusIcon,
  ChevronDownIcon,
  MessageCircleIcon,
  PauseIcon,
  PlayIcon,
  PlusIcon,
} from "lucide-react";
import { type FormEvent, useState } from "react";

import { isKingsCodeDaemonActive } from "@kingscode/client/daemonBootstrap";
import { isElectron } from "~/env";
import { useBotDirectory } from "./BotDirectory";
import { cn } from "../../lib/utils";
import { WorkspaceBreadcrumb, WorkspaceBreadcrumbItem } from "../WorkspaceBreadcrumb";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Group, GroupSeparator } from "../ui/group";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";
import { SidebarInset } from "../ui/sidebar";
import { Textarea } from "../ui/textarea";
import { Toggle, ToggleGroup } from "../ui/toggle-group";
import { BotAvatar } from "./BotAvatar";
import { BotChatTab } from "./BotChatTab";
import { BotOverviewTab } from "./BotOverviewTab";
import { BotSetupTab } from "./BotSetupTab";
import { BotsHome } from "./BotsHome";
import { NewBotDialog } from "./NewBotDialog";
import type { BotAvatarReaction, BotMood } from "./botAvatar.logic";
import {
  activeBotRun,
  botMood,
  botStatusLine,
  hasActiveTriggers,
  needsYouItems,
} from "./botStatus.logic";
import { useBotSummary } from "./useBotSummary";
import { runBotNow, setBotPaused } from "./useBots";

export type BotTab = "overview" | "chat" | "setup";

export interface BotsSearch {
  readonly bot?: string;
  readonly tab?: BotTab;
  readonly chat?: string;
  readonly item?: string;
  /** A Setup section to scroll to. */
  readonly section?: string;
}

/** Longest the header shows "Waking up…" when the run it started never shows up in the summary. */
const WAKE_TIMEOUT_MS = 60_000;

/** A Run now the page is waiting to see: `runId` is null until the daemon answers. */
interface PendingWake {
  readonly runId: string | null;
  readonly requestedAtMs: number;
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function BotsPage() {
  const search = useSearch({ from: "/_chat/bots" });
  const navigate = useNavigate();
  const gt = useGT();
  const { bots, loaded, error } = useBotDirectory();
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
  const { nowMs, offline } = useBotDirectory();
  const { summary, loaded } = useBotSummary(bot.id, bots);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [reaction, setReaction] = useState<BotAvatarReaction>("none");
  const [wake, setWake] = useState<PendingWake | null>(null);
  const [promptOpen, setPromptOpen] = useState(false);
  const [customPrompt, setCustomPrompt] = useState("");
  const tab: BotTab = search.tab ?? "overview";
  const mood = botMood(bot, summary, nowMs);
  // "Waking up…" bridges the gap between pressing Run now and the run reaching the summary.
  const waking =
    wake !== null &&
    !bot.paused &&
    activeBotRun(summary) === null &&
    nowMs - wake.requestedAtMs < WAKE_TIMEOUT_MS &&
    (wake.runId === null || !summary.runs.some((run) => run.id === wake.runId));
  const effectiveMood: BotMood = waking ? "waking" : mood;
  const environmentId = usePrimaryEnvironmentId();
  const chat = tab === "chat" ? (search.chat ?? bot.homeThreadId) : null;
  const projection = useQuietThreadProjection(
    chat && environmentId ? scopeThreadRef(environmentId, ThreadId.make(chat)) : null,
  )?.projection;
  const runtime = projection && deriveThreadStructureRuntime(projection);
  const speaking =
    runtime?.activeRunId &&
    projection?.turnItems.some(
      (item) =>
        item.runId === runtime.activeRunId && item.type === "assistant_message" && item.streaming,
    );
  const activity = offline
    ? "Offline"
    : bot.paused || waking
      ? undefined
      : runtime?.status === "waiting" || promptOpen
        ? "Listening"
        : speaking
          ? "Speaking"
          : runtime?.activeRunId ||
              (mood === "working" && activeBotRun(summary)?.status === "queued")
            ? "Thinking"
            : undefined;
  const questions = needsYouItems(summary).length;
  const unscheduled = loaded && !bot.paused && !hasActiveTriggers(summary);
  const canRun = !bot.paused && !busy && mood !== "working" && mood !== "backup" && !waking;

  const select = (next: BotTab) => {
    setReaction("none");
    void navigate({ to: "/bots", search: { bot: bot.id, tab: next } });
  };

  /** Runs `work`, showing its error under the status line; resolves to whether it worked. */
  const act = async (work: () => Promise<unknown>): Promise<boolean> => {
    setBusy(true);
    setActionError(null);
    let succeeded = true;
    try {
      await work();
    } catch (cause) {
      succeeded = false;
      setActionError(errorText(cause));
    }
    setBusy(false);
    return succeeded;
  };

  const runNow = async (prompt?: string): Promise<boolean> => {
    setReaction("none");
    setWake({ runId: null, requestedAtMs: Date.now() });
    const succeeded = await act(async () => {
      const result = await runBotNow(bot.id, prompt);
      setWake((current) => (current === null ? null : { ...current, runId: result.run.id }));
    });
    if (!succeeded) setWake(null);
    return succeeded;
  };

  const submitCustomPrompt = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const prompt = customPrompt.trim();
    if (prompt.length === 0) return;
    setPromptOpen(false);
    if (await runNow(prompt)) setCustomPrompt("");
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="border-b">
        <div className="mx-auto flex w-full max-w-5xl flex-wrap items-center gap-4 px-4 py-4 sm:px-6">
          <BotAvatar
            avatar={bot.avatar}
            avatarKey={bot.id}
            size="xl"
            className={bot.avatar?.style === "kingsbot" ? "size-24" : ""}
            activity={activity}
            mood={effectiveMood}
            reaction={reaction}
            interactive
          />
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
              {offline
                ? gt("Offline")
                : waking
                  ? gt("Waking up…")
                  : botStatusLine(bot, summary, nowMs, messages)}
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
            <Group aria-label={gt("Run {bot}", { bot: bot.name })}>
              <Button
                size="sm"
                disabled={!canRun}
                onPointerEnter={() => setReaction("eager")}
                onPointerLeave={() => setReaction("none")}
                onFocus={() => setReaction("eager")}
                onBlur={() => setReaction("none")}
                onClick={() => void runNow()}
              >
                <PlayIcon className="size-3.5" />
                {gt("Run now")}
              </Button>
              <GroupSeparator />
              <Popover open={promptOpen} onOpenChange={setPromptOpen}>
                <PopoverTrigger
                  disabled={!canRun}
                  render={
                    <Button
                      size="icon-sm"
                      aria-label={gt("Give a one-time task…")}
                      title={gt("Give a one-time task…")}
                    />
                  }
                >
                  <ChevronDownIcon className="size-3.5" />
                </PopoverTrigger>
                <PopoverPopup align="end" width="md">
                  <form className="grid gap-2" onSubmit={(event) => void submitCustomPrompt(event)}>
                    <label className="grid gap-1.5" htmlFor="bot-run-prompt">
                      <span className="text-sm font-medium">{gt("Give a one-time task")}</span>
                      <span className="text-xs text-muted-foreground">
                        {gt(
                          "Ask for something specific right now. Its regular routine stays the same.",
                        )}
                      </span>
                    </label>
                    <Textarea
                      id="bot-run-prompt"
                      rows={3}
                      autoFocus
                      value={customPrompt}
                      placeholder={gt(
                        "e.g. Give me a quick summary of what's most important today",
                      )}
                      onChange={(event) => setCustomPrompt(event.target.value)}
                      onKeyDown={(event) => {
                        if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                          event.preventDefault();
                          event.currentTarget.form?.requestSubmit();
                        }
                      }}
                    />
                    <Button
                      type="submit"
                      size="sm"
                      className="justify-self-end"
                      disabled={customPrompt.trim().length === 0}
                    >
                      <PlayIcon className="size-3.5" />
                      {gt("Run")}
                    </Button>
                  </form>
                </PopoverPopup>
              </Popover>
            </Group>
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onPointerEnter={() => setReaction(bot.paused ? "eager" : "sleepy")}
              onPointerLeave={() => setReaction("none")}
              onFocus={() => setReaction(bot.paused ? "eager" : "sleepy")}
              onBlur={() => setReaction("none")}
              onClick={() => {
                setReaction("none");
                void act(() => setBotPaused(bot.id, !bot.paused));
              }}
            >
              {bot.paused ? <PlayIcon className="size-3.5" /> : <PauseIcon className="size-3.5" />}
              {bot.paused ? gt("Resume") : gt("Pause")}
            </Button>
          </div>
        </div>
        {bot.firstRun && tab !== "chat" ? (
          <div className="mx-auto w-full max-w-5xl px-4 pb-3 sm:px-6">
            <div className="flex flex-wrap items-center gap-3 rounded-xl border border-primary/30 bg-primary/5 px-3 py-2.5">
              <MessageCircleIcon aria-hidden="true" className="size-4 shrink-0 text-primary" />
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium">{gt("Say hello to {bot}", { bot: bot.name })}</p>
                <p className="text-xs text-muted-foreground">
                  {gt(
                    "Have a quick chat so it learns what you want and how you like your updates.",
                  )}
                </p>
              </div>
              <Button size="xs" onClick={() => select("chat")}>
                {gt("Open chat")}
              </Button>
            </div>
          </div>
        ) : null}
        {unscheduled ? (
          <div className="mx-auto flex w-full max-w-5xl flex-wrap items-center gap-2 px-4 pb-3 text-xs text-muted-foreground sm:px-6">
            <CalendarPlusIcon aria-hidden="true" className="size-3.5" />
            <span className="min-w-0 flex-1">
              {gt("{bot} only checks in when you ask. Want it to run on a schedule?", {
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
              {gt("Set a schedule")}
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
        <BotOverviewTab bot={bot} bots={bots} summary={summary} mood={effectiveMood} />
      ) : tab === "chat" ? (
        <BotChatTab bot={bot} />
      ) : (
        <BotSetupTab bot={bot} bots={bots} onReaction={setReaction} />
      )}
    </div>
  );
}
