/**
 * Bots: named helpers with a home folder, their own chats, and notifications. The page lists
 * them, shows the selected bot's chats, and edits its settings.
 */
import type { Bot } from "@kingscode/protocol";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { T, useGT } from "gt-react";
import { BotIcon, PauseIcon, PlayIcon, PlusIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { isKingsCodeDaemonActive } from "../../client/daemonBootstrap";
import { isElectron } from "~/env";
import { cn } from "../../lib/utils";
import { WorkspaceBreadcrumb, WorkspaceBreadcrumbItem } from "../WorkspaceBreadcrumb";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { SidebarInset } from "../ui/sidebar";
import { Toggle, ToggleGroup } from "../ui/toggle-group";
import { BotActivityTab } from "./BotActivityTab";
import { BotChatTab } from "./BotChatTab";
import { BotItemsTab } from "./BotItemsTab";
import { BotSettingsTab } from "./BotSettingsTab";
import { BotTriggersTab } from "./BotTriggersTab";
import { NewBotDialog } from "./NewBotDialog";
import { groupBotItems } from "./botItems.logic";
import { listBotItems, runBotNow, setBotPaused, useBots } from "./useBots";

export interface BotsSearch {
  readonly bot?: string;
  readonly tab?: "chat" | "items" | "activity" | "triggers" | "settings";
  readonly chat?: string;
  readonly item?: string;
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function botStatus(bot: Bot, gt: ReturnType<typeof useGT>): string | null {
  if (bot.paused) return gt("Paused");
  if (bot.firstRun) return gt("Setting up");
  return null;
}

/** The bot's emoji on a rounded square tinted with its color; a neutral robot when it has none. */
function BotAvatarBadge({
  avatar,
  size = "sm",
}: {
  readonly avatar: Bot["avatar"];
  readonly size?: "sm" | "lg";
}) {
  const emoji = avatar?.emoji ?? "🤖";
  const color = avatar?.color ?? null;
  // A plain hex color gets a quiet tint behind the emoji; anything else falls back to the theme.
  const tint = color !== null && /^#[0-9a-fA-F]{6}$/.test(color) ? `${color}26` : null;
  return (
    <span
      aria-hidden="true"
      className={cn(
        "flex shrink-0 items-center justify-center rounded-lg bg-muted",
        size === "lg" ? "size-11 text-2xl" : "size-8 text-base",
      )}
      style={tint === null ? undefined : { backgroundColor: tint }}
    >
      {emoji}
    </span>
  );
}

export function BotsPage() {
  const search = useSearch({ from: "/_chat/bots" });
  const navigate = useNavigate();
  const gt = useGT();
  const { bots, loaded, error } = useBots();
  const daemonActive = isKingsCodeDaemonActive();
  const [newBotOpen, setNewBotOpen] = useState(false);
  const [pausing, setPausing] = useState(false);
  const [pauseError, setPauseError] = useState<string | null>(null);
  const [runningNow, setRunningNow] = useState(false);
  const [runError, setRunError] = useState<string | null>(null);
  const [needsYouCount, setNeedsYouCount] = useState(0);

  const selected = bots.find((bot) => bot.id === search.bot) ?? bots[0] ?? null;
  const selectedId = selected?.id ?? null;
  const tab = search.tab ?? "chat";

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the selected bot's needs-you count for the Items tab badge whenever the bots topic pushes
  useEffect(() => {
    if (selectedId === null) {
      setNeedsYouCount(0);
      return;
    }
    let active = true;
    listBotItems(selectedId)
      .then((result) => {
        if (active) setNeedsYouCount(groupBotItems(result.items).needsYou.length);
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [selectedId, bots]);

  const select = (next: BotsSearch) => void navigate({ to: "/bots", search: next });

  const togglePaused = async () => {
    if (selected === null) return;
    setPausing(true);
    setPauseError(null);
    try {
      await setBotPaused(selected.id, !selected.paused);
    } catch (cause) {
      setPauseError(errorText(cause));
    }
    setPausing(false);
  };

  const runNow = async () => {
    if (selected === null) return;
    setRunningNow(true);
    setRunError(null);
    try {
      await runBotNow(selected.id);
      select({ ...search, bot: selected.id, tab: "activity" });
    } catch (cause) {
      setRunError(errorText(cause));
    }
    setRunningNow(false);
  };

  return (
    <SidebarInset className="h-dvh min-h-0 overflow-hidden overscroll-y-none">
      <div className="flex min-h-0 flex-1 flex-col">
        <WorkspacePageHeader electron={isElectron} className="border-b">
          <WorkspaceBreadcrumb ariaLabel={gt("Bots breadcrumb")}>
            <WorkspaceBreadcrumbItem current>
              <h1 className="truncate">
                <T>Bots</T>
              </h1>
            </WorkspaceBreadcrumbItem>
          </WorkspaceBreadcrumb>
          <div className="min-w-0 flex-1" />
        </WorkspacePageHeader>
        <div className="flex min-h-0 flex-1 flex-col md:flex-row">
          <aside
            aria-label={gt("Bot list")}
            className="flex max-h-64 w-full shrink-0 flex-col border-b bg-muted/20 md:max-h-none md:w-64 md:border-e md:border-b-0"
          >
            <div className="p-2">
              <Button
                size="sm"
                variant="outline"
                className="w-full justify-start"
                onClick={() => setNewBotOpen(true)}
              >
                <PlusIcon className="size-3.5" />
                {gt("New bot")}
              </Button>
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-2">
              {!daemonActive ? (
                <p className="px-2 py-3 text-xs text-muted-foreground">
                  {gt("Bots run in the KingsCode app.")}
                </p>
              ) : error !== null ? (
                <p role="alert" className="px-2 py-3 text-xs text-destructive">
                  {error}
                </p>
              ) : !loaded ? (
                <p className="px-2 py-3 text-xs text-muted-foreground" role="status">
                  {gt("Loading bots…")}
                </p>
              ) : bots.length === 0 ? (
                <p className="px-2 py-3 text-xs text-muted-foreground">{gt("No bots yet.")}</p>
              ) : (
                <ul className="space-y-0.5">
                  {bots.map((bot) => {
                    const status = botStatus(bot, gt);
                    const current = selected?.id === bot.id;
                    return (
                      <li key={bot.id}>
                        <button
                          type="button"
                          aria-current={current ? "true" : undefined}
                          className={cn(
                            "flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left transition-colors hover:bg-sidebar-row-hover",
                            current && "bg-sidebar-row-hover",
                          )}
                          onClick={() =>
                            select({
                              ...(search.tab === undefined ? {} : { tab: search.tab }),
                              bot: bot.id,
                            })
                          }
                        >
                          <BotAvatarBadge avatar={bot.avatar} />
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-sm font-medium">{bot.name}</span>
                            {status === null ? null : (
                              <span className="block truncate text-xs text-muted-foreground">
                                {status}
                              </span>
                            )}
                          </span>
                        </button>
                      </li>
                    );
                  })}
                </ul>
              )}
            </div>
          </aside>
          <div className="flex min-h-0 min-w-0 flex-1 flex-col">
            {!daemonActive || error !== null ? null : !loaded ? (
              <p className="p-4 text-xs text-muted-foreground" role="status">
                {gt("Loading bots…")}
              </p>
            ) : selected === null ? (
              <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 p-8 text-center">
                <BotIcon aria-hidden="true" className="size-8 text-muted-foreground" />
                <p className="max-w-sm text-sm text-muted-foreground">
                  {gt(
                    "Bots are named helpers with their own chats, memory, and notifications. Make one to take on a recurring job.",
                  )}
                </p>
                <Button onClick={() => setNewBotOpen(true)}>
                  <PlusIcon className="size-3.5" />
                  {gt("New bot")}
                </Button>
              </div>
            ) : (
              <>
                <div className="flex flex-wrap items-center gap-3 border-b px-3 py-3 sm:px-4">
                  <BotAvatarBadge avatar={selected.avatar} size="lg" />
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <h2 className="truncate text-base font-semibold">{selected.name}</h2>
                      {botStatus(selected, gt) === null ? null : (
                        <span className="shrink-0 rounded-full bg-muted px-2 py-0.5 text-2xs text-muted-foreground">
                          {botStatus(selected, gt)}
                        </span>
                      )}
                    </div>
                    {selected.purpose.length === 0 ? null : (
                      <p className="truncate text-xs text-muted-foreground">{selected.purpose}</p>
                    )}
                    {pauseError === null ? null : (
                      <p role="alert" className="mt-1 text-xs text-destructive">
                        {pauseError}
                      </p>
                    )}
                    {runError === null ? null : (
                      <p role="alert" className="mt-1 text-xs text-destructive">
                        {runError}
                      </p>
                    )}
                  </div>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={selected.paused || runningNow}
                    onClick={() => void runNow()}
                  >
                    <PlayIcon className="size-3.5" />
                    {gt("Run now")}
                  </Button>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={pausing}
                    onClick={() => void togglePaused()}
                  >
                    {selected.paused ? (
                      <PlayIcon className="size-3.5" />
                    ) : (
                      <PauseIcon className="size-3.5" />
                    )}
                    {selected.paused ? gt("Resume") : gt("Pause")}
                  </Button>
                </div>
                <div className="flex items-center gap-2 border-b px-3 py-2 sm:px-4">
                  <ToggleGroup
                    aria-label={gt("Bot sections")}
                    variant="segmented"
                    value={[tab]}
                    onValueChange={(next) => {
                      const chosen = next[0];
                      if (
                        chosen === "chat" ||
                        chosen === "items" ||
                        chosen === "activity" ||
                        chosen === "triggers" ||
                        chosen === "settings"
                      ) {
                        select({ ...search, bot: selected.id, tab: chosen });
                      }
                    }}
                  >
                    <Toggle value="chat">{gt("Chat")}</Toggle>
                    <Toggle value="items">
                      {gt("Items")}
                      {needsYouCount > 0 ? (
                        <Badge size="sm" variant="warning" className="tabular-nums">
                          {needsYouCount}
                        </Badge>
                      ) : null}
                    </Toggle>
                    <Toggle value="activity">{gt("Activity")}</Toggle>
                    <Toggle value="triggers">{gt("Triggers")}</Toggle>
                    <Toggle value="settings">{gt("Settings")}</Toggle>
                  </ToggleGroup>
                </div>
                {tab === "chat" ? (
                  <BotChatTab key={selected.id} bot={selected} />
                ) : tab === "items" ? (
                  <BotItemsTab key={selected.id} bot={selected} bots={bots} />
                ) : tab === "activity" ? (
                  <BotActivityTab key={selected.id} bot={selected} bots={bots} />
                ) : tab === "triggers" ? (
                  <BotTriggersTab key={selected.id} bot={selected} bots={bots} />
                ) : (
                  <div className="min-h-0 flex-1 overflow-y-auto pt-4">
                    <BotSettingsTab key={selected.id} bot={selected} />
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      </div>
      <NewBotDialog open={newBotOpen} onOpenChange={setNewBotOpen} />
    </SidebarInset>
  );
}
