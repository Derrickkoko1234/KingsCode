/**
 * Displays KingsCode Rust daemon `EnvHealth` diagnostics inside Settings → Diagnostics:
 * login shell resolution, probed CLI tools (`git >= 2.26`, `claude`, `gh`, `node`,
 * ACP agents), and subscription vs. `ANTHROPIC_API_KEY` billing warnings.
 */
import type { EnvHealth, ToolProbeStatus } from "@kingscode/protocol";
import { AlertTriangleIcon, CheckCircle2Icon, TerminalIcon, XCircleIcon } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { useGT } from "gt-react";

import { isKingsCodeDaemonActive } from "../../client/daemonBootstrap";
import { getKingsCodeDaemonClient } from "../../client/daemonClient";
import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import { RefreshIcon } from "../ui/refresh-icon";
import { SettingsGroup } from "./SettingsGroup";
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
  if (!tool.meetsMinimum) {
    return (
      <span className="inline-flex items-center gap-1 rounded-full bg-warning/15 px-2 py-0.5 text-2xs font-medium text-warning-foreground">
        <AlertTriangleIcon className="size-3" />
        Outdated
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
      } finally {
        setLoading(false);
      }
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
              <div className="min-w-0 space-y-0.5">
                <div className="flex items-center gap-2">
                  <span className="font-medium text-foreground">{tool.name}</span>
                  <code className="font-mono text-2xs text-muted-foreground">{tool.command}</code>
                </div>
                <div className="truncate font-mono text-2xs text-muted-foreground">
                  {tool.path ?? tool.error ?? gt("Not detected on login PATH")}
                </div>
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
      </div>
    </SettingsSection>
  );
}
