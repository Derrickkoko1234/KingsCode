/**
 * Displays KingsCode Rust daemon `EnvHealth` diagnostics inside Settings → Diagnostics:
 * login shell resolution, probed CLI tools (`git >= 2.26`, `claude`, `gh`, `node`,
 * ACP agents), and subscription vs. `ANTHROPIC_API_KEY` billing warnings.
 */
import type { ClaudeSettingsSource, EnvHealth, ToolProbeStatus } from "@kingscode/protocol";
import {
  AlertTriangleIcon,
  CheckCircle2Icon,
  FileCodeIcon,
  TerminalIcon,
  XCircleIcon,
} from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { useGT } from "gt-react";

import { isKingsCodeDaemonActive } from "../../client/daemonBootstrap";
import { getKingsCodeDaemonClient } from "../../client/daemonClient";
import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import { RefreshIcon } from "../ui/refresh-icon";
import { SettingsGroup } from "./SettingsGroup";
import { anthropicBaseUrlLocation } from "./anthropicBaseUrl";
import { SettingsSection } from "./settingsLayout";

function ToolStatusBadge({ tool }: { readonly tool: ToolProbeStatus }) {
  if (!tool.found) {
    return (
      <span className="inline-flex items-center gap-1 rounded-full bg-destructive/12 px-2 py-0.5 text-2xs font-medium text-destructive">
        <XCircleIcon className="size-3" />
        Not found
      </span>
    );
  }
  if (!tool.version && tool.error?.startsWith("timed out")) {
    return (
      <span className="inline-flex items-center gap-1 rounded-full bg-warning/15 px-2 py-0.5 text-2xs font-medium text-warning-foreground">
        <AlertTriangleIcon className="size-3" />
        Timed out
      </span>
    );
  }
  if (!tool.meetsMinimum && !tool.version) {
    return (
      <span className="inline-flex items-center gap-1 rounded-full bg-destructive/12 px-2 py-0.5 text-2xs font-medium text-destructive">
        <XCircleIcon className="size-3" />
        Error
      </span>
    );
  }
  if (!tool.meetsMinimum) {
    return (
      <span className="inline-flex items-center gap-1 rounded-full bg-warning/15 px-2 py-0.5 text-2xs font-medium text-warning-foreground">
        <AlertTriangleIcon className="size-3" />
        Outdated
      </span>
    );
  }
  if (tool.error) {
    return (
      <span className="inline-flex items-center gap-1 rounded-full bg-warning/15 px-2 py-0.5 text-2xs font-medium text-warning-foreground">
        <AlertTriangleIcon className="size-3" />
        Warning
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1 rounded-full bg-emerald-500/12 px-2 py-0.5 text-2xs font-medium text-emerald-500">
      <CheckCircle2Icon className="size-3" />
      Ready
    </span>
  );
}

function claudeScopeLabel(scope: string): string {
  switch (scope) {
    case "user":
      return "User";
    case "user_local":
      return "User local";
    case "project":
      return "Project";
    case "project_local":
      return "Project local";
    default:
      return scope;
  }
}

function ClaudeSettingsSourceRow({ source }: { readonly source: ClaudeSettingsSource }) {
  const gt = useGT();
  const hasRulesOrHooks =
    source.allowRules.length > 0 ||
    source.denyRules.length > 0 ||
    source.askRules.length > 0 ||
    source.hookEvents.length > 0;

  return (
    <div className={cn("space-y-2 px-4 py-2.5 text-xs", !source.exists && "opacity-65")}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0 flex-1 space-y-0.5">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-medium text-foreground">{claudeScopeLabel(source.scope)}</span>
            <span
              className={cn(
                "rounded-full px-2 py-0.5 text-2xs font-medium",
                source.exists
                  ? "bg-emerald-500/12 text-emerald-500"
                  : "bg-muted text-muted-foreground",
              )}
            >
              {source.exists ? gt("Active") : gt("Not found")}
            </span>
          </div>
          <code className="block truncate font-mono text-2xs text-muted-foreground">
            {source.path}
          </code>
        </div>
        {source.exists ? (
          <div className="flex flex-wrap items-center gap-1.5 text-2xs">
            <span
              className={cn(
                "rounded-full px-2 py-0.5 font-medium",
                source.allowRules.length > 0
                  ? "bg-emerald-500/12 text-emerald-500"
                  : "bg-muted text-muted-foreground",
              )}
            >
              {gt("Allow")}: {source.allowRules.length}
            </span>
            <span
              className={cn(
                "rounded-full px-2 py-0.5 font-medium",
                source.denyRules.length > 0
                  ? "bg-destructive/12 text-destructive"
                  : "bg-muted text-muted-foreground",
              )}
            >
              {gt("Deny")}: {source.denyRules.length}
            </span>
            <span
              className={cn(
                "rounded-full px-2 py-0.5 font-medium",
                source.askRules.length > 0
                  ? "bg-amber-500/15 text-amber-500"
                  : "bg-muted text-muted-foreground",
              )}
            >
              {gt("Ask")}: {source.askRules.length}
            </span>
            <span
              className={cn(
                "rounded-full px-2 py-0.5 font-medium",
                source.hookEvents.length > 0
                  ? "bg-blue-500/12 text-blue-400"
                  : "bg-muted text-muted-foreground",
              )}
            >
              {gt("Hooks")}: {source.hookEvents.length}
            </span>
          </div>
        ) : null}
      </div>

      {source.exists && hasRulesOrHooks ? (
        <details open className="rounded-lg border border-border/60 bg-muted/30 px-3 py-2">
          <summary className="cursor-pointer text-2xs font-medium text-muted-foreground select-none">
            {gt("Rules and hook events")}
          </summary>
          <div className="mt-2 space-y-2 text-2xs">
            {source.allowRules.length > 0 ? (
              <div className="space-y-1">
                <div className="font-medium text-emerald-500">{gt("Allow rules")}</div>
                <div className="flex flex-wrap gap-1">
                  {source.allowRules.map((rule) => (
                    <code
                      key={rule}
                      className="rounded bg-background/80 px-1.5 py-0.5 font-mono text-foreground select-text break-all"
                    >
                      {rule}
                    </code>
                  ))}
                </div>
              </div>
            ) : null}
            {source.denyRules.length > 0 ? (
              <div className="space-y-1">
                <div className="font-medium text-destructive">{gt("Deny rules")}</div>
                <div className="flex flex-wrap gap-1">
                  {source.denyRules.map((rule) => (
                    <code
                      key={rule}
                      className="rounded bg-background/80 px-1.5 py-0.5 font-mono text-foreground select-text break-all"
                    >
                      {rule}
                    </code>
                  ))}
                </div>
              </div>
            ) : null}
            {source.askRules.length > 0 ? (
              <div className="space-y-1">
                <div className="font-medium text-amber-500">{gt("Ask rules")}</div>
                <div className="flex flex-wrap gap-1">
                  {source.askRules.map((rule) => (
                    <code
                      key={rule}
                      className="rounded bg-background/80 px-1.5 py-0.5 font-mono text-foreground select-text break-all"
                    >
                      {rule}
                    </code>
                  ))}
                </div>
              </div>
            ) : null}
            {source.hookEvents.length > 0 ? (
              <div className="space-y-1">
                <div className="font-medium text-blue-400">{gt("Hook events")}</div>
                <div className="flex flex-wrap gap-1">
                  {source.hookEvents.map((hookEvent) => (
                    <code
                      key={hookEvent}
                      className="rounded bg-background/80 px-1.5 py-0.5 font-mono text-foreground select-text break-all"
                    >
                      {hookEvent}
                    </code>
                  ))}
                </div>
              </div>
            ) : null}
          </div>
        </details>
      ) : null}
    </div>
  );
}

/**
 * Renders an inline Environment Health section when running against the embedded
 * KingsCode daemon. Returns `null` in non-daemon browser modes.
 */
export function EnvironmentHealthPanel() {
  const gt = useGT();
  const [health, setHealth] = useState<EnvHealth | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const daemonActive = isKingsCodeDaemonActive();

  const fetchHealth = useCallback(
    async (refresh: boolean) => {
      if (!daemonActive) {
        return;
      }
      setLoading(true);
      setError(null);
      try {
        const result = await getKingsCodeDaemonClient().request<EnvHealth>("system.env_health", {
          refresh,
        });
        setHealth(result);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      }
      // After the catch rather than in a `finally`, which React Compiler cannot compile.
      setLoading(false);
    },
    [daemonActive],
  );

  useEffect(() => {
    void fetchHealth(false);
  }, [fetchHealth]);

  if (!daemonActive) {
    return null;
  }

  const tools: ToolProbeStatus[] = health
    ? [health.git, health.claude, health.gh, health.node, ...health.acpAgents]
    : [];

  return (
    <SettingsSection
      id="environment-health"
      title={gt("Environment Health")}
      headerAction={
        <div className="flex items-center gap-2">
          {health ? (
            <span
              className={cn(
                "rounded-full px-2 py-0.5 text-2xs font-medium",
                health.fromCache
                  ? "bg-muted text-muted-foreground"
                  : "bg-emerald-500/12 text-emerald-500",
              )}
            >
              {health.fromCache ? gt("Cached") : gt("Live")}
            </span>
          ) : null}
          <Button
            size="sm"
            variant="outline"
            disabled={loading}
            onClick={() => void fetchHealth(true)}
            aria-label={gt("Refresh environment health")}
          >
            <RefreshIcon className={cn("size-3.5", loading && "animate-spin")} />
            <span>{gt("Refresh")}</span>
          </Button>
        </div>
      }
    >
      <div className="space-y-3">
        {error ? (
          <div className="rounded-xl border border-destructive/40 bg-destructive/10 px-4 py-3 text-xs text-destructive">
            {error}
          </div>
        ) : null}

        {health?.anthropicApiKeySet ? (
          <div
            role="alert"
            className="flex items-start gap-2.5 rounded-xl border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-xs text-amber-200"
          >
            <AlertTriangleIcon className="mt-0.5 size-4 shrink-0 text-amber-400" />
            <div className="space-y-0.5">
              <div className="font-medium text-foreground">
                {gt("ANTHROPIC_API_KEY is set in your login shell")}
              </div>
              <p className="text-muted-foreground">
                {gt(
                  "Claude Code may bill per API token instead of using your subscription while ANTHROPIC_API_KEY is exported.",
                )}
              </p>
            </div>
          </div>
        ) : null}

        {health?.anthropicBaseUrl ? (
          <div
            role="alert"
            className="flex items-start gap-2.5 rounded-xl border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-xs text-amber-200"
          >
            <AlertTriangleIcon className="mt-0.5 size-4 shrink-0 text-amber-400" />
            <div className="space-y-0.5">
              <div className="font-medium text-foreground">
                {health.anthropicBaseUrl.host
                  ? gt("Claude Code is sending requests to {host}", {
                      host: health.anthropicBaseUrl.host,
                    })
                  : gt("ANTHROPIC_BASE_URL is not a valid URL")}
              </div>
              <p className="text-muted-foreground">
                {gt(
                  "ANTHROPIC_BASE_URL is set in {location}, so Claude Code does not talk to Anthropic directly. This is expected with Bedrock, Vertex or a company gateway; otherwise remove it, then refresh.",
                  { location: anthropicBaseUrlLocation(health.anthropicBaseUrl.source, gt) },
                )}
              </p>
            </div>
          </div>
        ) : null}

        {health && health.warnings.length > 0 ? (
          <div className="rounded-xl border border-amber-500/30 bg-amber-500/5 px-4 py-3 text-xs text-muted-foreground">
            <ul className="list-disc space-y-1 pl-4">
              {health.warnings.map((warning) => (
                <li key={warning}>{warning}</li>
              ))}
            </ul>
          </div>
        ) : null}

        <SettingsGroup>
          <div className="flex flex-wrap items-center justify-between gap-2 px-4 py-3 text-xs">
            <div className="flex items-center gap-2 text-muted-foreground">
              <TerminalIcon className="size-3.5" />
              <span>{gt("Login shell")}</span>
            </div>
            <div className="flex items-center gap-3">
              <code className="rounded bg-muted px-1.5 py-0.5 font-mono text-2xs text-foreground">
                {health ? health.loginShell : loading ? gt("Probing…") : "—"}
              </code>
              {health?.refreshedAtMs ? (
                <span className="text-2xs text-muted-foreground">
                  {new Date(health.refreshedAtMs).toLocaleTimeString()}
                </span>
              ) : null}
            </div>
          </div>

          {tools.map((tool) => (
            <div
              key={`${tool.name}:${tool.command}`}
              className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5 text-xs"
            >
              <div className="min-w-0 flex-1 space-y-0.5">
                <div className="flex items-center gap-2">
                  <span className="font-medium text-foreground">{tool.name}</span>
                  <code className="font-mono text-2xs text-muted-foreground">{tool.command}</code>
                </div>
                {tool.path || !tool.error ? (
                  <div className="truncate font-mono text-2xs text-muted-foreground">
                    {tool.path ?? gt("Not detected on login PATH")}
                  </div>
                ) : null}
                {tool.error ? (
                  <div
                    className={cn(
                      "text-2xs break-words",
                      !tool.found || (!tool.meetsMinimum && !tool.version)
                        ? "text-destructive"
                        : "text-warning-foreground",
                    )}
                  >
                    {tool.error}
                  </div>
                ) : null}
              </div>
              <div className="flex items-center gap-2.5">
                {tool.version ? (
                  <span className="font-mono text-2xs text-muted-foreground">{tool.version}</span>
                ) : null}
                <ToolStatusBadge tool={tool} />
              </div>
            </div>
          ))}
        </SettingsGroup>

        {health && health.claudeSettingsSources.length > 0 ? (
          <SettingsGroup>
            <div className="space-y-1 px-4 py-3 text-xs">
              <div className="flex items-center gap-2 font-medium text-foreground">
                <FileCodeIcon className="size-3.5 text-muted-foreground" />
                <span>{gt("Claude Code settings sources")}</span>
              </div>
              <p className="text-muted-foreground">
                {gt(
                  "Claude Code may auto-allow, deny, or run hooks based on these CLI settings files before KingsCode's approval prompt fires.",
                )}
              </p>
            </div>
            {health.claudeSettingsSources.map((source) => (
              <ClaudeSettingsSourceRow key={`${source.scope}:${source.path}`} source={source} />
            ))}
          </SettingsGroup>
        ) : null}
      </div>
    </SettingsSection>
  );
}
