import { AgentSessionImportProjectChangedError, ProjectId } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vite-plus/test";

import {
  AGENT_SESSIONS_PROJECT_CHANGED_CODE,
  agentSessionImportParams,
  mapAgentSessionImportError,
  mapAgentSessionImportResult,
  mapAgentSessionScanResult,
} from "./kingsCodeAgentSessions.ts";

describe("mapAgentSessionScanResult", () => {
  it("maps daemon candidates to the contract shape", () => {
    const scannedAt = DateTime.toDateUtc(DateTime.makeUnsafe("2026-01-02T03:04:05.000Z"));
    const result = mapAgentSessionScanResult(
      {
        candidates: [
          {
            path: "/work/app",
            title: "app",
            projectId: "p-1",
            sources: ["claudeAgent", "codex", "gemini"],
            threadCount: 3,
            lastActiveAtMs: Date.parse("2026-01-01T00:00:00.000Z"),
            alreadyImported: false,
          },
          {
            path: "/work/new",
            title: "new",
            projectId: null,
            sources: ["codex"],
            threadCount: 1,
            lastActiveAtMs: null,
            alreadyImported: false,
          },
          {
            path: " ",
            title: "blank",
            projectId: null,
            sources: [],
            threadCount: 0,
            lastActiveAtMs: null,
            alreadyImported: false,
          },
        ],
      },
      scannedAt,
    );
    expect(result).toEqual({
      candidates: [
        {
          path: "/work/app",
          title: "app",
          projectId: ProjectId.make("p-1"),
          sources: ["claudeAgent", "codex"],
          threadCount: 3,
          lastActiveAt: "2026-01-01T00:00:00.000Z",
          alreadyImported: false,
        },
        {
          path: "/work/new",
          title: "new",
          sources: ["codex"],
          threadCount: 1,
          lastActiveAt: null,
          alreadyImported: false,
        },
      ],
      scannedAt: "2026-01-02T03:04:05.000Z",
    });
  });
});

describe("agent session import", () => {
  const input = { projectId: ProjectId.make("p-1"), expectedWorkspaceRoot: "/work/app" };

  it("sends the project and expected root", () => {
    expect(agentSessionImportParams(input)).toEqual({
      projectId: "p-1",
      expectedWorkspaceRoot: "/work/app",
    });
    expect(agentSessionImportParams({ projectId: ProjectId.make("p-2") })).toEqual({
      projectId: "p-2",
    });
  });

  it("clamps counts", () => {
    expect(mapAgentSessionImportResult({ importedCount: 2, skippedCount: -1 })).toEqual({
      importedCount: 2,
      skippedCount: 0,
    });
  });

  it("maps a moved project to the contract error", () => {
    const moved = Object.assign(new Error("moved"), { code: AGENT_SESSIONS_PROJECT_CHANGED_CODE });
    const mapped = mapAgentSessionImportError(moved, input);
    expect(mapped).toBeInstanceOf(AgentSessionImportProjectChangedError);
    const other = Object.assign(new Error("boom"), { code: "internal_error" });
    expect(mapAgentSessionImportError(other, input)).toBe(other);
  });
});
