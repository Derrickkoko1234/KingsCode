import type { Bot, BotTools, BotUpdateInput, ProjectListResult } from "@kingscode/protocol";
import { msg, useGT, useMessages } from "gt-react";
import { CheckIcon, ChevronDownIcon, PlusIcon, XIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { getKingsCodeDaemonClient } from "../../client/webDaemonClient";
import { cn } from "../../lib/utils";
import { runtimeModeConfig, runtimeModeOptions } from "../chat/runtimeModeConfig";
import { SettingsSection } from "../settings/settingsLayout";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Switch } from "../ui/switch";
import { ToggleGroup, ToggleGroupItem } from "../ui/toggle-group";
import { capabilitySummaryBadges } from "./botSetup.logic";
import { updateBot } from "./useBots";

const EVERYDAY_TOOLS = [
  {
    id: "network",
    label: msg("Internet access"),
    description: msg("Look up web pages and online information."),
    enabled: (tools: BotTools) => tools.network,
    patch: (tools: BotTools, network: boolean) => ({ ...tools, network }),
  },
  {
    id: "github-read",
    label: msg("Read GitHub"),
    description: msg("View repositories, issues, and pull requests."),
    enabled: (tools: BotTools) => tools.github.read,
    patch: (tools: BotTools, read: boolean) => ({ ...tools, github: { ...tools.github, read } }),
  },
  {
    id: "github-write",
    label: msg("Write on GitHub"),
    description: msg("Post comments, open pull requests, and add labels."),
    enabled: (tools: BotTools) => tools.github.write,
    patch: (tools: BotTools, write: boolean) => ({ ...tools, github: { ...tools.github, write } }),
  },
] as const;

const ADVANCED_TOOLS = [
  {
    id: "workers",
    label: msg("Background helpers"),
    description: msg("Start extra parallel workers during big tasks."),
    enabled: (tools: BotTools) => tools.code.workers,
    patch: (tools: BotTools, workers: boolean) => ({ ...tools, code: { ...tools.code, workers } }),
  },
  {
    id: "host-mcp",
    label: msg("Host MCP servers"),
    description: msg("Use developer MCP tools configured on this computer."),
    enabled: (tools: BotTools) => tools.hostMcpServers,
    patch: (tools: BotTools, hostMcpServers: boolean) => ({ ...tools, hostMcpServers }),
  },
] as const;

const GITHUB_SUMMARY = {
  off: msg("GitHub off"),
  read: msg("GitHub read-only"),
  write: msg("GitHub can edit"),
};

type CapabilityPatch = Pick<BotUpdateInput, "projectIds" | "runtimeMode" | "tools">;

export function BotCapabilityMatrix({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const messages = useMessages();
  const [projects, setProjects] = useState<ProjectListResult["projects"] | null>(null);
  const [projectError, setProjectError] = useState<string | null>(null);
  const [choosingProjects, setChoosingProjects] = useState(false);
  const [serverName, setServerName] = useState("");
  const [pending, setPending] = useState<CapabilityPatch | null>(null);
  const [saved, setSaved] = useState<{ previous: Bot; updated: Bot } | null>(null);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the daemon's project list for the scope picker
  useEffect(() => {
    let active = true;
    getKingsCodeDaemonClient()
      .request<ProjectListResult>("project.list", {})
      .then((result) => {
        if (active) setProjects(result.projects);
      })
      .catch((cause: unknown) => {
        if (active) setProjectError(cause instanceof Error ? cause.message : String(cause));
      });
    return () => {
      active = false;
    };
  }, []);

  // Use the RPC result while the bot subscription catches up, including for the next tool patch.
  const current =
    saved &&
    (saved.previous === bot || Date.parse(saved.updated.updatedAt) > Date.parse(bot.updatedAt))
      ? saved.updated
      : bot;
  const tools = pending?.tools ?? current.tools;
  const projectIds = pending?.projectIds ?? current.projectIds;
  const runtimeMode = pending?.runtimeMode ?? current.runtimeMode;
  const summary = capabilitySummaryBadges(current);
  const saving = pending !== null;
  const scoped = projectIds.length > 0;
  const showProjects = scoped || choosingProjects;
  const unavailable = projectIds.filter((id) => !projects?.some((project) => project.id === id));
  const RuntimeIcon = runtimeModeConfig[runtimeMode].icon;
  const server = serverName.trim();
  const duplicateServer = tools.mcpServers.includes(server);
  const advancedEnabledCount =
    Number(tools.code.workers) + Number(tools.hostMcpServers) + tools.mcpServers.length;

  const save = async (patch: CapabilityPatch): Promise<boolean> => {
    if (saving) return false;
    setPending(patch);
    setError(null);
    try {
      const updated = await updateBot({ id: bot.id, ...patch });
      setSaved({ previous: bot, updated });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setPending(null);
      return false;
    }
    setPending(null);
    return true;
  };

  const toggleProject = async (id: string) => {
    const selected = projectIds.includes(id);
    // An empty list widens access. Only the explicit All workspaces control can set it.
    if (selected && projectIds.length === 1) return;
    const next = selected
      ? projectIds.filter((projectId) => projectId !== id)
      : [...projectIds, id];
    if (await save({ projectIds: next })) setChoosingProjects(false);
  };

  return (
    <SettingsSection
      id="bot-setup-permissions"
      title={gt("What it can access")}
      headerAction={
        <span
          role="status"
          className="inline-flex items-center gap-1.5 text-xs text-muted-foreground"
        >
          {saving ? (
            gt("Saving…")
          ) : saved && error === null ? (
            <>
              <CheckIcon className="size-3.5 text-success" />
              {gt("Saved")}
            </>
          ) : null}
        </span>
      }
    >
      <div className="divide-y divide-border/60">
        <div className="flex flex-wrap items-center gap-1.5 px-3 py-3 sm:px-4">
          <Badge variant="secondary" className="rounded-full px-2.5">
            {summary.projectCount === 0
              ? gt("All workspaces")
              : gt("{count, plural, one {# workspace} other {# workspaces}}", {
                  count: summary.projectCount,
                })}
          </Badge>
          <Badge variant={summary.network ? "info" : "secondary"} className="rounded-full px-2.5">
            {summary.network ? gt("Internet on") : gt("Internet off")}
          </Badge>
          <Badge
            variant={summary.github === "write" ? "warning" : "secondary"}
            className="rounded-full px-2.5"
          >
            {messages(GITHUB_SUMMARY[summary.github])}
          </Badge>
          {advancedEnabledCount > 0 ? (
            <Badge variant="secondary" className="rounded-full px-2.5">
              {gt("{count, plural, one {# advanced tool} other {# advanced tools}}", {
                count: advancedEnabledCount,
              })}
            </Badge>
          ) : null}
        </div>

        {error === null ? null : (
          <p role="alert" className="px-3 py-2 text-xs text-destructive sm:px-4">
            {error}
          </p>
        )}

        <div className="space-y-3 px-3 py-4 sm:px-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h3 className="text-sm font-medium">{gt("Workspaces")}</h3>
              <p className="text-xs text-muted-foreground">
                {gt("Choose which folders or projects this bot is allowed to look at.")}
              </p>
            </div>
            <ToggleGroup
              aria-label={gt("Workspace scope")}
              value={[showProjects ? "specific" : "all"]}
              disabled={saving}
              onValueChange={([value]) => {
                if (value === "specific") setChoosingProjects(true);
                if (value === "all") {
                  setChoosingProjects(false);
                  if (scoped) void save({ projectIds: [] });
                }
              }}
            >
              <ToggleGroupItem value="all">{gt("All workspaces")}</ToggleGroupItem>
              <ToggleGroupItem value="specific">{gt("Selected")}</ToggleGroupItem>
            </ToggleGroup>
          </div>
          {showProjects ? (
            <div className="space-y-2">
              {projectError === null ? null : (
                <p role="alert" className="text-xs text-destructive">
                  {projectError}
                </p>
              )}
              {projects === null && projectError === null ? (
                <p role="status" className="text-xs text-muted-foreground">
                  {gt("Loading workspaces…")}
                </p>
              ) : null}
              {projects?.length === 0 ? (
                <p className="text-xs text-muted-foreground">{gt("No workspaces added yet.")}</p>
              ) : null}
              <div
                className="flex flex-wrap gap-1.5"
                role="group"
                aria-label={gt("Allowed workspaces")}
              >
                {[
                  ...(projects ?? []).map(({ id, name }) => ({ id, name, missing: false })),
                  ...(projects === null
                    ? []
                    : unavailable.map((id) => ({ id, name: id, missing: true }))),
                ].map(({ id, name, missing }) => {
                  const selected = projectIds.includes(id);
                  return (
                    <Button
                      key={id}
                      size="xs"
                      variant={selected ? "secondary" : "outline"}
                      className={cn(
                        "h-auto min-h-7 max-w-full rounded-full px-2.5",
                        selected && "border border-primary/30",
                      )}
                      aria-pressed={selected}
                      disabled={saving}
                      onClick={() => void toggleProject(id)}
                      aria-disabled={saving || (selected && projectIds.length === 1)}
                    >
                      {selected ? <CheckIcon className="size-3" /> : null}
                      <span className="break-all whitespace-normal">
                        {missing ? gt("Unavailable workspace ({id})", { id }) : name}
                      </span>
                    </Button>
                  );
                })}
              </div>
              {projectIds.length <= 1 ? (
                <p className="text-xs text-muted-foreground">
                  {scoped
                    ? gt("Keep at least one workspace selected, or switch to All workspaces.")
                    : gt("Pick one or more workspaces to limit where this bot works.")}
                </p>
              ) : null}
            </div>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 px-3 py-4 sm:px-4">
          <div>
            <h3 className="text-sm font-medium">{gt("Independence")}</h3>
            <p className="text-xs text-muted-foreground">
              {gt("How much the bot can do on its own before asking for your approval.")}
            </p>
          </div>
          <Select
            value={runtimeMode}
            onValueChange={(value) => {
              const mode = runtimeModeOptions.find((candidate) => candidate === value);
              if (mode !== undefined && mode !== runtimeMode) void save({ runtimeMode: mode });
            }}
          >
            <SelectTrigger size="sm" aria-label={gt("Independence")} disabled={saving}>
              <RuntimeIcon className="size-3.5 shrink-0 text-muted-foreground" />
              <SelectValue>{messages(runtimeModeConfig[runtimeMode].label)}</SelectValue>
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {runtimeModeOptions.map((mode) => {
                const option = runtimeModeConfig[mode];
                const Icon = option.icon;
                return (
                  <SelectItem key={mode} value={mode} className="min-w-64">
                    <div className="grid gap-0.5">
                      <span className="inline-flex items-center gap-1.5 font-medium">
                        <Icon className="size-3.5 shrink-0 text-muted-foreground" />
                        {messages(option.label)}
                      </span>
                      <span className="text-xs leading-4 text-muted-foreground">
                        {messages(option.description)}
                      </span>
                    </div>
                  </SelectItem>
                );
              })}
            </SelectPopup>
          </Select>
        </div>

        <div className="space-y-3 px-3 py-4 sm:px-4">
          <h3 className="text-sm font-medium">{gt("Connected tools")}</h3>
          <div className="grid gap-2 sm:grid-cols-2">
            {EVERYDAY_TOOLS.map((tool) => {
              const checked = tool.enabled(tools);
              const descriptionId = `bot-setup-tool-${tool.id}`;
              return (
                <div
                  key={tool.id}
                  className={cn(
                    "flex items-start justify-between gap-3 rounded-xl border border-border/60 px-3 py-2.5",
                    checked && "bg-muted/35",
                    tool.id === "network" && "sm:col-span-2",
                  )}
                >
                  <div className="min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="text-sm font-medium">{messages(tool.label)}</span>
                      {tool.id === "github-write" && checked ? (
                        <Badge variant="warning" size="sm">
                          {gt("Can make changes")}
                        </Badge>
                      ) : null}
                    </div>
                    <p id={descriptionId} className="text-xs text-muted-foreground">
                      {messages(tool.description)}
                    </p>
                  </div>
                  <Switch
                    className="mt-0.5"
                    aria-label={messages(tool.label)}
                    aria-describedby={descriptionId}
                    checked={checked}
                    disabled={saving}
                    onCheckedChange={(enabled) => void save({ tools: tool.patch(tools, enabled) })}
                  />
                </div>
              );
            })}
          </div>

          <details className="group rounded-xl border border-border/60 bg-muted/15">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-2 px-3 py-2.5 text-xs font-medium text-muted-foreground hover:text-foreground">
              <span>{gt("Advanced developer tools")}</span>
              <span className="inline-flex items-center gap-1.5">
                {advancedEnabledCount > 0 ? (
                  <Badge variant="secondary" size="sm" className="rounded-full">
                    {advancedEnabledCount}
                  </Badge>
                ) : null}
                <ChevronDownIcon className="size-3.5 transition-transform group-open:rotate-180" />
              </span>
            </summary>
            <div className="space-y-3 border-t border-border/50 px-3 py-3">
              <div className="grid gap-2 sm:grid-cols-2">
                {ADVANCED_TOOLS.map((tool) => {
                  const checked = tool.enabled(tools);
                  const descriptionId = `bot-setup-tool-${tool.id}`;
                  return (
                    <div
                      key={tool.id}
                      className={cn(
                        "flex items-start justify-between gap-3 rounded-xl border border-border/60 bg-card px-3 py-2.5",
                        checked && "bg-muted/35",
                      )}
                    >
                      <div className="min-w-0 space-y-1">
                        <span className="block text-sm font-medium">{messages(tool.label)}</span>
                        <p id={descriptionId} className="text-xs text-muted-foreground">
                          {messages(tool.description)}
                        </p>
                      </div>
                      <Switch
                        className="mt-0.5"
                        aria-label={messages(tool.label)}
                        aria-describedby={descriptionId}
                        checked={checked}
                        disabled={saving}
                        onCheckedChange={(enabled) =>
                          void save({ tools: tool.patch(tools, enabled) })
                        }
                      />
                    </div>
                  );
                })}
              </div>

              <div className="space-y-2 rounded-xl border border-border/60 bg-card px-3 py-2.5">
                <label htmlFor="bot-setup-mcp-server" className="text-sm font-medium">
                  {gt("Custom MCP servers")}
                </label>
                {tools.mcpServers.length > 0 ? (
                  <ul className="flex flex-wrap gap-1.5">
                    {tools.mcpServers.map((name) => (
                      <li
                        key={name}
                        className="inline-flex max-w-full items-center gap-0.5 rounded-lg bg-secondary pl-2 text-xs"
                      >
                        <span className="font-mono break-all">{name}</span>
                        <Button
                          size="icon-xs"
                          variant="ghost"
                          aria-label={gt("Remove server {name}", { name })}
                          disabled={saving}
                          onClick={() =>
                            void save({
                              tools: {
                                ...tools,
                                mcpServers: tools.mcpServers.filter((entry) => entry !== name),
                              },
                            })
                          }
                        >
                          <XIcon className="size-3" />
                        </Button>
                      </li>
                    ))}
                  </ul>
                ) : null}
                <form
                  className="flex flex-wrap items-center gap-2"
                  onSubmit={(event) => {
                    event.preventDefault();
                    if (!server || duplicateServer || saving) return;
                    void save({
                      tools: { ...tools, mcpServers: [...tools.mcpServers, server] },
                    }).then((ok) => {
                      if (ok) setServerName("");
                    });
                  }}
                >
                  <Input
                    id="bot-setup-mcp-server"
                    size="sm"
                    className="max-w-xs min-w-32 flex-1"
                    placeholder={gt("Server name")}
                    autoComplete="off"
                    value={serverName}
                    disabled={saving}
                    onChange={(event) => setServerName(event.target.value)}
                  />
                  <Button
                    type="submit"
                    size="sm"
                    variant="outline"
                    disabled={!server || duplicateServer || saving}
                  >
                    <PlusIcon className="size-3.5" />
                    {gt("Add server")}
                  </Button>
                </form>
                {duplicateServer ? (
                  <p className="text-xs text-muted-foreground">
                    {gt("This server is already allowed.")}
                  </p>
                ) : null}
              </div>
            </div>
          </details>
        </div>
      </div>
    </SettingsSection>
  );
}
