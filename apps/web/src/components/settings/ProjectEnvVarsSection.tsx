/**
 * Project Settings section for per-project environment variables.
 * Variables are persisted on the KingsCode project and injected into terminals,
 * worktree setup scripts, and agent sessions.
 */

import type { ProjectListResult, ProjectUpdateResult } from "@kingscode/protocol";
import { ClipboardPasteIcon, PlusIcon, Trash2Icon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { T, useGT } from "gt-react";

import { isKingsCodeDaemonActive } from "../../client/daemonBootstrap";
import { getKingsCodeDaemonClient } from "../../client/daemonClient";
import type { SidebarProjectGroupMember } from "../../sidebarProjectGrouping";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Textarea } from "../ui/textarea";
import { SettingsSection } from "./settingsLayout";
import {
  envMapsEqual,
  envMapToRows,
  mergeParsedEnvRows,
  parseDotEnvBlock,
  serializeEnvRows,
  type ProjectEnvVarRow,
} from "./projectEnvVars.logic";

let nextRowCounter = 0;
function createRowId(): string {
  nextRowCounter += 1;
  return `project-env-${nextRowCounter}`;
}

export function ProjectEnvVarsSection({
  projectId,
  members,
}: {
  projectId: string;
  members: ReadonlyArray<SidebarProjectGroupMember>;
}) {
  const gt = useGT();
  const daemonActive = isKingsCodeDaemonActive();
  const [rows, setRows] = useState<ReadonlyArray<ProjectEnvVarRow>>([]);
  const [savedEnv, setSavedEnv] = useState<Record<string, string>>({});
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pasteOpen, setPasteOpen] = useState(false);
  const [pasteText, setPasteText] = useState("");
  const keyInputRefs = useRef(new Map<string, HTMLInputElement | null>());
  const valueInputRefs = useRef(new Map<string, HTMLInputElement | null>());

  const memberIdsKey = members.map((m) => m.id).join(",");

  useEffect(() => {
    if (!daemonActive) return;
    let cancelled = false;
    setLoading(true);
    setError(null);
    const client = getKingsCodeDaemonClient();
    client
      .request<ProjectListResult>("project.list", {})
      .then((res) => {
        if (cancelled) return;
        const memberIdSet = new Set(members.map((m) => m.id));
        const matched =
          res.projects.find((p) => p.id === projectId) ??
          res.projects.find((p) => memberIdSet.has(p.id));
        const loaded = matched?.envVars ?? {};
        setSavedEnv(loaded);
        setRows(envMapToRows(loaded, () => createRowId()));
      })
      .catch((err) => {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [daemonActive, memberIdsKey, projectId]);

  if (!daemonActive) {
    return null;
  }

  const serialized = serializeEnvRows(rows);
  const isDirty = !serialized.ok || !envMapsEqual(serialized.envVars, savedEnv);

  const persistEnvVars = async (nextRows: ReadonlyArray<ProjectEnvVarRow>) => {
    if (saving) return;
    const result = serializeEnvRows(nextRows);
    if (!result.ok) {
      setError(result.error);
      return;
    }
    setSaving(true);
    setError(null);
    const targetIds =
      members.length > 0 ? Array.from(new Set(members.map((m) => m.id))) : [projectId];
    try {
      const client = getKingsCodeDaemonClient();
      await Promise.all(
        targetIds.map((id) =>
          client.request<ProjectUpdateResult>("project.update", {
            projectId: id,
            envVars: result.envVars,
          }),
        ),
      );
      setSavedEnv(result.envVars);
      setRows(envMapToRows(result.envVars, () => createRowId()));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    // After catch rather than in `finally`, which React Compiler cannot compile.
    setSaving(false);
  };

  const addEmptyRow = () => {
    const id = createRowId();
    setRows((current) => [...current, { id, key: "", value: "" }]);
    queueMicrotask(() => keyInputRefs.current.get(id)?.focus());
  };

  const updateRow = (id: string, patch: Partial<Pick<ProjectEnvVarRow, "key" | "value">>) => {
    setError(null);
    setRows((current) => current.map((row) => (row.id === id ? { ...row, ...patch } : row)));
  };

  const removeRow = (id: string) => {
    setError(null);
    setRows((current) => current.filter((row) => row.id !== id));
  };

  const handleImportDotEnv = (text: string) => {
    const parsed = parseDotEnvBlock(text);
    if (parsed.length === 0) {
      setError(gt("No valid KEY=VALUE pairs found in pasted .env content."));
      return;
    }
    setError(null);
    setRows((current) => mergeParsedEnvRows(current, parsed, createRowId));
    setPasteText("");
    setPasteOpen(false);
  };

  return (
    <SettingsSection
      id="project-env-vars"
      title={gt("Environment variables")}
      description={gt(
        "Injected into terminals, worktree setup scripts, and agent sessions for this project. Explicit per-command overrides take precedence.",
      )}
    >
      <div className="flex flex-col gap-2.5 p-3">
        {loading ? (
          <p className="text-xs text-muted-foreground">
            <T>Loading environment variables…</T>
          </p>
        ) : rows.length === 0 ? (
          <p className="text-xs text-muted-foreground">
            <T>
              No project environment variables yet. Add variables below or paste a{" "}
              <code className="font-mono text-2xs">.env</code> block.
            </T>
          </p>
        ) : (
          <div className="flex flex-col gap-1.5">
            {rows.map((row) => (
              <div key={row.id} className="flex items-center gap-1.5">
                <Input
                  ref={(node) => {
                    if (node) keyInputRefs.current.set(row.id, node);
                    else keyInputRefs.current.delete(row.id);
                  }}
                  size="sm"
                  className="w-44 shrink-0 font-mono text-xs"
                  placeholder="KEY"
                  aria-label={gt("Environment variable key")}
                  value={row.key}
                  disabled={saving}
                  onChange={(event) => updateRow(row.id, { key: event.target.value })}
                  onPaste={(event) => {
                    const pasted = event.clipboardData.getData("text");
                    if (pasted.includes("\n") || pasted.includes("=")) {
                      const parsed = parseDotEnvBlock(pasted);
                      if (parsed.length > 0) {
                        event.preventDefault();
                        setError(null);
                        setRows((current) =>
                          mergeParsedEnvRows(
                            current.filter((item) => item.id !== row.id || item.key.trim() !== ""),
                            parsed,
                            createRowId,
                          ),
                        );
                      }
                    }
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      valueInputRefs.current.get(row.id)?.focus();
                    }
                  }}
                />
                <span className="text-xs text-muted-foreground select-none">=</span>
                <Input
                  ref={(node) => {
                    if (node) valueInputRefs.current.set(row.id, node);
                    else valueInputRefs.current.delete(row.id);
                  }}
                  size="sm"
                  className="min-w-0 flex-1 font-mono text-xs"
                  placeholder={gt("value")}
                  aria-label={gt("Environment variable value")}
                  value={row.value}
                  disabled={saving}
                  onChange={(event) => updateRow(row.id, { value: event.target.value })}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      addEmptyRow();
                    }
                  }}
                />
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  aria-label={gt("Remove variable")}
                  disabled={saving}
                  onClick={() => removeRow(row.id)}
                >
                  <Trash2Icon className="size-3.5 text-muted-foreground" />
                </Button>
              </div>
            ))}
          </div>
        )}

        {pasteOpen ? (
          <div className="flex flex-col gap-2 rounded-md border border-border/70 bg-muted/20 p-2.5">
            <Textarea
              rows={4}
              className="font-mono text-xs"
              placeholder={"APP_ENV=staging\nLOG_LEVEL=debug"}
              aria-label={gt("Paste .env block")}
              value={pasteText}
              onChange={(event) => setPasteText(event.target.value)}
            />
            <div className="flex items-center justify-end gap-1.5">
              <Button
                type="button"
                size="xs"
                variant="ghost"
                onClick={() => {
                  setPasteOpen(false);
                  setPasteText("");
                }}
              >
                <T>Cancel</T>
              </Button>
              <Button
                type="button"
                size="xs"
                variant="outline"
                disabled={pasteText.trim().length === 0}
                onClick={() => handleImportDotEnv(pasteText)}
              >
                <T>Import</T>
              </Button>
            </div>
          </div>
        ) : null}

        {error !== null ? (
          <p role="alert" className="text-xs text-destructive">
            {error}
          </p>
        ) : null}

        <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
          <div className="flex items-center gap-1.5">
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={loading || saving}
              onClick={addEmptyRow}
            >
              <PlusIcon className="size-3" />
              <T>Add variable</T>
            </Button>
            <Button
              type="button"
              size="xs"
              variant="ghost"
              disabled={loading || saving}
              onClick={() => setPasteOpen((open) => !open)}
            >
              <ClipboardPasteIcon className="size-3" />
              <T>Paste .env</T>
            </Button>
          </div>
          {isDirty ? (
            <div className="flex items-center gap-1.5">
              <Button
                type="button"
                size="xs"
                variant="ghost"
                disabled={saving}
                onClick={() => {
                  setError(null);
                  setRows(envMapToRows(savedEnv, () => createRowId()));
                }}
              >
                <T>Discard</T>
              </Button>
              <Button
                type="button"
                size="xs"
                disabled={saving}
                onClick={() => void persistEnvVars(rows)}
              >
                {saving ? gt("Saving…") : gt("Save variables")}
              </Button>
            </div>
          ) : null}
        </div>
      </div>
    </SettingsSection>
  );
}
