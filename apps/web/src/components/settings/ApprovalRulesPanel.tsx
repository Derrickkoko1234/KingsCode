/**
 * Displays and manages persisted KingsCode approval rules (`approval_rules.list` /
 * `approval_rules.delete`) inside Chat Settings and Project Settings.
 */
import type {
  ApprovalRuleRecord,
  ApprovalRulesDeleteParams,
  ApprovalRulesDeleteResult,
  ApprovalRulesListParams,
  ApprovalRulesListResult,
  ProjectListResult,
} from "@kingscode/protocol";
import type { EnvironmentId } from "@t3tools/contracts";
import { ShieldCheckIcon, Trash2Icon } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { useGT } from "gt-react";

import { isKingsCodeDaemonActive } from "@kingscode/client/daemonBootstrap";
import { requestKingsCodeEnvironment } from "@kingscode/client/daemonClient";
import { getKingsCodeDaemonClient } from "../../client/webDaemonClient";
import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import { RefreshIcon } from "../ui/refresh-icon";
import { SettingsGroup } from "./SettingsGroup";
import { SettingsSection } from "./settingsLayout";

/**
 * Renders saved approval rules when running against the embedded KingsCode daemon.
 * Returns `null` in non-daemon browser modes.
 */
export function ApprovalRulesPanel({
  projectId,
  projectName,
  environmentId,
}: {
  readonly environmentId?: EnvironmentId;
  readonly projectId?: string;
  readonly projectName?: string;
}) {
  const gt = useGT();
  const [rules, setRules] = useState<ReadonlyArray<ApprovalRuleRecord> | null>(null);
  const [projectNames, setProjectNames] = useState<Readonly<Record<string, string>>>({});
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [deletingIds, setDeletingIds] = useState<ReadonlySet<string>>(() => new Set());

  const daemonActive = isKingsCodeDaemonActive();

  const fetchRules = useCallback(async () => {
    if (!daemonActive) {
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const params: ApprovalRulesListParams = projectId ? { projectId } : {};
      const [rulesResult, projectsResult] = await Promise.all([
        environmentId
          ? requestKingsCodeEnvironment<ApprovalRulesListResult>(
              environmentId,
              "approval_rules.list",
              params,
            )
          : getKingsCodeDaemonClient().request<ApprovalRulesListResult>(
              "approval_rules.list",
              params,
            ),
        projectId
          ? Promise.resolve<ProjectListResult | null>(null)
          : getKingsCodeDaemonClient()
              .request<ProjectListResult>("project.list", {})
              .catch(() => null),
      ]);
      setRules(rulesResult.rules);
      if (projectsResult) {
        setProjectNames(
          Object.fromEntries(projectsResult.projects.map((project) => [project.id, project.name])),
        );
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    // After the catch rather than in a `finally`, which React Compiler cannot compile. The catch
    // never rethrows, so this still runs on every path.
    setLoading(false);
  }, [daemonActive, projectId, environmentId]);

  useEffect(() => {
    void fetchRules();
  }, [fetchRules]);

  const handleDelete = useCallback(
    async (ruleId: string) => {
      setError(null);
      setDeletingIds((prev) => {
        const next = new Set(prev);
        next.add(ruleId);
        return next;
      });
      try {
        const params: ApprovalRulesDeleteParams = { ruleId };
        if (environmentId)
          await requestKingsCodeEnvironment(environmentId, "approval_rules.delete", params);
        else
          await getKingsCodeDaemonClient().request<ApprovalRulesDeleteResult>(
            "approval_rules.delete",
            params,
          );
        setRules((prev) => (prev ? prev.filter((rule) => rule.id !== ruleId) : prev));
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      }
      // After the catch rather than in a `finally`, which React Compiler cannot compile.
      setDeletingIds((prev) => {
        const next = new Set(prev);
        next.delete(ruleId);
        return next;
      });
    },
    [environmentId],
  );

  if (!daemonActive) {
    return null;
  }

  return (
    <SettingsSection
      id="approval-rules"
      title={gt("Approval rules")}
      variant="plain"
      icon={<ShieldCheckIcon className="size-4 text-muted-foreground" />}
      headerAction={
        <Button
          size="sm"
          variant="outline"
          disabled={loading}
          onClick={() => void fetchRules()}
          aria-label={gt("Refresh approval rules")}
        >
          <RefreshIcon className="size-3.5" refreshing={loading} />
          <span>{gt("Refresh")}</span>
        </Button>
      }
    >
      <div className="space-y-3">
        {error ? (
          <div
            role="alert"
            className="rounded-xl border border-destructive/40 bg-destructive/10 px-4 py-3 text-xs text-destructive"
          >
            {error}
          </div>
        ) : null}

        <SettingsGroup>
          {rules === null && !error ? (
            <div className="px-4 py-3 text-xs text-muted-foreground">
              {gt("Loading saved approval rules…")}
            </div>
          ) : rules !== null && rules.length === 0 ? (
            <div className="px-4 py-3 text-xs text-muted-foreground">
              {gt(
                "No saved approval rules yet. Choosing 'Always allow in project' on a permission prompt saves a rule here.",
              )}
            </div>
          ) : (
            (rules ?? []).map((rule) => {
              const isDeleting = deletingIds.has(rule.id);
              const scopeLabel =
                rule.projectId === null
                  ? gt("Global")
                  : (projectName ?? projectNames[rule.projectId] ?? rule.projectId);

              return (
                <div
                  key={rule.id}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 text-xs"
                >
                  <div className="min-w-0 flex-1 space-y-1.5">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="rounded-full bg-muted px-2 py-0.5 text-2xs font-medium text-foreground">
                        {scopeLabel}
                      </span>
                      <span
                        className={cn(
                          "rounded-full px-2 py-0.5 text-2xs font-medium",
                          rule.decision === "allow"
                            ? "bg-emerald-500/12 text-emerald-500"
                            : "bg-destructive/12 text-destructive",
                        )}
                      >
                        {rule.decision === "allow" ? gt("Allow") : gt("Deny")}
                      </span>
                      <span className="text-2xs text-muted-foreground">
                        {rule.providerAgentId} · {rule.toolKind}
                      </span>
                    </div>
                    <code className="block rounded bg-muted/60 px-2 py-1 font-mono text-2xs text-foreground select-text break-all">
                      {rule.pattern}
                    </code>
                  </div>
                  <Button
                    size="sm"
                    variant="destructive-outline"
                    disabled={isDeleting}
                    onClick={() => void handleDelete(rule.id)}
                    aria-label={gt("Delete approval rule {pattern}", { pattern: rule.pattern })}
                  >
                    <Trash2Icon className="size-3.5" />
                    <span>{isDeleting ? gt("Deleting…") : gt("Delete")}</span>
                  </Button>
                </div>
              );
            })
          )}
        </SettingsGroup>
      </div>
    </SettingsSection>
  );
}
