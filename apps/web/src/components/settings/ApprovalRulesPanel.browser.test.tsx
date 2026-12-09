import type { ApprovalRulesListResult, ProjectListResult } from "@kingscode/protocol";
import { beforeEach, expect, it, vi } from "vite-plus/test";

import { render } from "../../../test/render";

const mockState = vi.hoisted(() => ({
  daemonActive: true,
  request: vi.fn(),
}));

vi.mock("@kingscode/client/daemonBootstrap", () => ({
  isKingsCodeDaemonActive: () => mockState.daemonActive,
}));

vi.mock("../../client/webDaemonClient", () => ({
  getKingsCodeDaemonClient: () => ({
    request: mockState.request,
  }),
}));

import { ApprovalRulesPanel } from "./ApprovalRulesPanel";

beforeEach(() => {
  mockState.daemonActive = true;
  mockState.request.mockReset();
});

it("renders nothing when the KingsCode daemon is inactive", async () => {
  mockState.daemonActive = false;
  await using screen = await render(<ApprovalRulesPanel />);
  expect(screen.container.innerHTML).toBe("");
  expect(mockState.request).not.toHaveBeenCalled();
});

it("lists saved approval rules with project names and deletes a rule", async () => {
  const rulesResult: ApprovalRulesListResult = {
    rules: [
      {
        id: "rule-global",
        projectId: null,
        providerAgentId: "claude",
        toolKind: "read",
        pattern: "README.md",
        decision: "allow",
        createdAtMs: 1_700_000_000_000,
      },
      {
        id: "rule-project",
        projectId: "proj-1",
        providerAgentId: "codex",
        toolKind: "execute",
        pattern: "cargo test",
        decision: "deny",
        createdAtMs: 1_700_000_001_000,
      },
    ],
  };
  const projectsResult: ProjectListResult = {
    projects: [
      {
        id: "proj-1",
        name: "KingsCode",
        rootPath: "/repo",
        defaultBranch: "main",
        setupScript: null,
        createdAtMs: 1_700_000_000_000,
        updatedAtMs: 1_700_000_000_000,
      },
    ],
  };

  mockState.request.mockImplementation(async (method: string) => {
    if (method === "approval_rules.list") return rulesResult;
    if (method === "project.list") return projectsResult;
    if (method === "approval_rules.delete") return { deleted: true };
    throw new Error(`Unexpected RPC method: ${method}`);
  });

  await using screen = await render(<ApprovalRulesPanel />);

  await expect.element(screen.getByText("Global", { exact: true })).toBeVisible();
  await expect.element(screen.getByText("KingsCode", { exact: true })).toBeVisible();
  await expect.element(screen.getByText("Allow", { exact: true })).toBeVisible();
  await expect.element(screen.getByText("Deny", { exact: true })).toBeVisible();
  await expect.element(screen.getByText("claude · read")).toBeVisible();
  await expect.element(screen.getByText("codex · execute")).toBeVisible();
  await expect.element(screen.getByText("README.md")).toBeVisible();
  await expect.element(screen.getByText("cargo test")).toBeVisible();

  await screen.getByRole("button", { name: "Delete approval rule cargo test" }).click();

  expect(mockState.request).toHaveBeenCalledWith("approval_rules.delete", {
    ruleId: "rule-project",
  });
  await expect.element(screen.getByText("cargo test")).not.toBeInTheDocument();
  await expect.element(screen.getByText("README.md")).toBeVisible();
});

it("shows empty state and surfaces delete errors inline", async () => {
  mockState.request.mockResolvedValueOnce({ rules: [] }).mockResolvedValueOnce({ projects: [] });

  await using screen = await render(<ApprovalRulesPanel />);
  await expect
    .element(
      screen.getByText(
        "No saved approval rules yet. Choosing 'Always allow in project' on a permission prompt saves a rule here.",
      ),
    )
    .toBeVisible();
});

it("passes projectId filter when mounted in project settings and surfaces delete errors", async () => {
  mockState.request.mockImplementation(async (method: string) => {
    if (method === "approval_rules.list") {
      return {
        rules: [
          {
            id: "rule-1",
            projectId: "proj-42",
            providerAgentId: "claude",
            toolKind: "execute",
            pattern: "pnpm test",
            decision: "allow",
            createdAtMs: 1_700_000_000_000,
          },
        ],
      };
    }
    if (method === "approval_rules.delete") {
      throw new Error("Delete failed");
    }
    throw new Error(`Unexpected RPC method: ${method}`);
  });

  await using screen = await render(
    <ApprovalRulesPanel projectId="proj-42" projectName="My Repo" />,
  );

  expect(mockState.request).toHaveBeenCalledWith("approval_rules.list", { projectId: "proj-42" });
  expect(mockState.request).not.toHaveBeenCalledWith("project.list", expect.anything());
  await expect.element(screen.getByText("My Repo", { exact: true })).toBeVisible();

  await screen.getByRole("button", { name: "Delete approval rule pnpm test" }).click();
  await expect.element(screen.getByRole("alert")).toHaveTextContent("Delete failed");
  await expect.element(screen.getByText("pnpm test")).toBeVisible();
});
