import type { Bot, BotTools, BotUpdateInput, ProjectListResult } from "@kingscode/protocol";
import { msg, useGT, useMessages } from "gt-react";
import { CheckIcon, PlusIcon, XIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { getKingsCodeDaemonClient } from "../../client/daemonClient";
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

const TOOL_ACCESS = [
  {
    id: "github-read",
    label: msg("GitHub Read"),
    description: msg("Inspect pull requests, issues, and CI checks."),
    enabled: (tools: BotTools) => tools.github.read,
    patch: (tools: BotTools, read: boolean) => ({ ...tools, github: { ...tools.github, read } }),
  },
  {
    id: "github-write",
    label: msg("GitHub Write"),
    description: msg("Post comments, open pull requests, and apply labels."),
    enabled: (tools: BotTools) => tools.github.write,
    patch: (tools: BotTools, write: boolean) => ({ ...tools, github: { ...tools.github, write } }),
  },
  {
    id: "network",
    label: msg("Network access"),
    description: msg("Let the bot's processes fetch URLs and call APIs."),
    enabled: (tools: BotTools) => tools.network,
    patch: (tools: BotTools, network: boolean) => ({ ...tools, network }),
  },
  {
    id: "workers",
    label: msg("Sub-workers"),
    description: msg("Spawn parallel coding workers during a run."),
    enabled: (tools: BotTools) => tools.code.workers,
    patch: (tools: BotTools, workers: boolean) => ({ ...tools, code: { ...tools.code, workers } }),
  },
  {
    id: "host-mcp",
    label: msg("Host MCP servers"),
    description: msg("Use MCP servers configured on the daemon host."),
    enabled: (tools: BotTools) => tools.hostMcpServers,
    patch: (tools: BotTools, hostMcpServers: boolean) => ({ ...tools, hostMcpServers }),
  },
] as const;

const GITHUB_SUMMARY = {
  off: msg("GitHub off"),
  read: msg("Read-only GitHub"),
  write: msg("Write GitHub"),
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
    // An empty list widens access. Only the explicit All projects control can set it.
    if (selected && projectIds.length === 1) return;
    const next = selected
      ? projectIds.filter((projectId) => projectId !== id)
      : [...projectIds, id];
    if (await save({ projectIds: next })) setChoosingProjects(false);
  };

  return (
    <SettingsSection
      id="bot-setup-permissions"
      title={gt("Capability & Scope Matrix")}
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
          <Badge variant="secondary" className="rounded-full px-2">
            {summary.projectCount === 0
              ? gt("All projects")
              : gt("{count, plural, one {# project} other {# projects}}", {
                  count: summary.projectCount,
                })}
          </Badge>
          <Badge
            variant={summary.github === "write" ? "warning" : "secondary"}
            className="rounded-full px-2"
          >
            {messages(GITHUB_SUMMARY[summary.github])}
          </Badge>
          <Badge variant={summary.network ? "info" : "secondary"} className="rounded-full px-2">
            {summary.network ? gt("Network on") : gt("Network off")}
          </Badge>
          <Badge variant={summary.workers ? "info" : "secondary"} className="rounded-full px-2">
            {summary.workers ? gt("Workers on") : gt("Workers off")}
          </Badge>
        </div>

        {error === null ? null : (
          <p role="alert" className="px-3 py-2 text-xs text-destructive sm:px-4">
            {error}
          </p>
        )}

        <div className="space-y-3 px-3 py-4 sm:px-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h3 className="text-sm font-medium">{gt("Project scope")}</h3>
              <p className="text-xs text-muted-foreground">
                {gt("Choose which workspace projects this bot can work in.")}
              </p>
            </div>
            <ToggleGroup
              aria-label={gt("Project scope")}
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
              <ToggleGroupItem value="all">{gt("All projects")}</ToggleGroupItem>
              <ToggleGroupItem value="specific">{gt("Specific projects")}</ToggleGroupItem>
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
                  {gt("Loading projects…")}
                </p>
              ) : null}
              {projects?.length === 0 ? (
                <p className="text-xs text-muted-foreground">
                  {gt("There are no workspace projects yet.")}
                </p>
              ) : null}
              <div
                className="flex flex-wrap gap-1.5"
                role="group"
                aria-label={gt("Allowed projects")}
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
                        {missing ? gt("Unavailable project ({id})", { id }) : name}
                      </span>
                    </Button>
                  );
                })}
              </div>
              {projectIds.length <= 1 ? (
                <p className="text-xs text-muted-foreground">
                  {scoped
                    ? gt("Keep at least one project selected, or switch to All projects.")
                    : gt("Select a project to limit this bot's scope.")}
                </p>
              ) : null}
            </div>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 px-3 py-4 sm:px-4">
          <div>
            <h3 className="text-sm font-medium">{gt("Execution permission")}</h3>
            <p className="text-xs text-muted-foreground">
              {gt("Choose when commands and file changes require approval.")}
            </p>
          </div>
          <Select
            value={runtimeMode}
            onValueChange={(value) => {
              const mode = runtimeModeOptions.find((candidate) => candidate === value);
              if (mode !== undefined && mode !== runtimeMode) void save({ runtimeMode: mode });
            }}
          >
            <SelectTrigger size="sm" aria-label={gt("Execution permission")} disabled={saving}>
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
          <h3 className="text-sm font-medium">{gt("Tool access")}</h3>
          <div className="grid gap-2 sm:grid-cols-2">
            {TOOL_ACCESS.map((tool) => {
              const checked = tool.enabled(tools);
              const descriptionId = `bot-setup-tool-${tool.id}`;
              return (
                <div
                  key={tool.id}
                  className={cn(
                    "flex items-start justify-between gap-3 rounded-xl border border-border/60 px-3 py-2.5",
                    checked && "bg-muted/35",
                    tool.id === "host-mcp" && "sm:col-span-2",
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

          <div className="space-y-2 rounded-xl border border-border/60 px-3 py-2.5">
            <label htmlFor="bot-setup-mcp-server" className="text-sm font-medium">
              {gt("Allowed MCP servers")}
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
                void save({ tools: { ...tools, mcpServers: [...tools.mcpServers, server] } }).then(
                  (ok) => {
                    if (ok) setServerName("");
                  },
                );
              }}
            >
              <Input
                id="bot-setup-mcp-server"
                size="sm"
                className="max-w-xs min-w-32 flex-1 font-mono"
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
      </div>
    </SettingsSection>
  );
}
