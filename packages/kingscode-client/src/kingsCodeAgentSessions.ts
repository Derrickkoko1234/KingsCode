import {
  AgentSessionImportProjectChangedError,
  type AgentSessionImportInput,
  type AgentSessionImportResult,
  type AgentSessionScanResult,
  type AgentSessionSource,
  ProjectId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";

/** Daemon `agent_sessions.scan` candidate: a workspace where a CLI recorded sessions. */
export interface DaemonAgentSessionCandidate {
  readonly path: string;
  readonly title: string;
  readonly projectId: string | null;
  readonly sources: ReadonlyArray<string>;
  readonly threadCount: number;
  readonly lastActiveAtMs: number | null;
  readonly alreadyImported: boolean;
}

export interface DaemonAgentSessionScanResult {
  readonly candidates: ReadonlyArray<DaemonAgentSessionCandidate>;
}

export interface DaemonAgentSessionImportResult {
  readonly importedCount: number;
  readonly skippedCount: number;
}

/** Error code the daemon returns when the project's folder no longer matches the scan. */
export const AGENT_SESSIONS_PROJECT_CHANGED_CODE = "agent_sessions_project_changed";

const KNOWN_SOURCES = new Set<string>(["claudeAgent", "codex", "pi"]);

function isAgentSessionSource(source: string): source is AgentSessionSource {
  return KNOWN_SOURCES.has(source);
}

function isoFromMs(ms: number | null): string | null {
  if (ms === null || !Number.isFinite(ms)) return null;
  return Option.getOrNull(Option.map(DateTime.make(ms), DateTime.formatIso));
}

export function mapAgentSessionScanResult(
  result: DaemonAgentSessionScanResult,
  scannedAt: Date = DateTime.toDateUtc(DateTime.nowUnsafe()),
): AgentSessionScanResult {
  return {
    candidates: result.candidates
      .filter((candidate) => candidate.path.trim() !== "" && candidate.title.trim() !== "")
      .map((candidate) => ({
        path: candidate.path,
        title: candidate.title,
        ...(candidate.projectId ? { projectId: ProjectId.make(candidate.projectId) } : {}),
        sources: candidate.sources.filter(isAgentSessionSource),
        threadCount: Math.max(0, Math.trunc(candidate.threadCount)),
        lastActiveAt: isoFromMs(candidate.lastActiveAtMs),
        alreadyImported: candidate.alreadyImported,
      })),
    scannedAt: scannedAt.toISOString(),
  };
}

export function agentSessionImportParams(input: AgentSessionImportInput) {
  return {
    projectId: input.projectId,
    ...(input.expectedWorkspaceRoot ? { expectedWorkspaceRoot: input.expectedWorkspaceRoot } : {}),
  };
}

export function mapAgentSessionImportResult(
  result: DaemonAgentSessionImportResult,
): AgentSessionImportResult {
  return {
    importedCount: Math.max(0, Math.trunc(result.importedCount)),
    skippedCount: Math.max(0, Math.trunc(result.skippedCount)),
  };
}

/** The contract error for a daemon failure, keeping other errors as they are. */
export function mapAgentSessionImportError(
  error: Error & { readonly code?: string },
  input: AgentSessionImportInput,
): Error {
  return error.code === AGENT_SESSIONS_PROJECT_CHANGED_CODE
    ? new AgentSessionImportProjectChangedError({ projectId: input.projectId })
    : error;
}
