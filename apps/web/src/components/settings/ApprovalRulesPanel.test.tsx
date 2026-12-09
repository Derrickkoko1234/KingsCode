import type { ChildThreadApproval } from "@t3tools/client-runtime/state/thread-requests";
import { EnvironmentId, RuntimeRequestId, ThreadId } from "@t3tools/contracts";
import { Atom } from "effect/reactivity";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mockState = vi.hoisted(() => ({
  daemonActive: false,
  request: vi.fn(),
  approvalsAtom: null as unknown,
}));

vi.mock("@kingscode/client/daemonBootstrap", () => ({
  isKingsCodeDaemonActive: () => mockState.daemonActive,
}));

vi.mock("../../client/webDaemonClient", () => ({
  getKingsCodeDaemonClient: () => ({
    request: mockState.request,
  }),
}));

vi.mock("../../state/session", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../state/session")>();
  return {
    ...actual,
    useEnvironmentScope: () => true,
  };
});

vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(),
}));

vi.mock("../../state/threads", () => ({
  childThreadApprovalsAtom: () => mockState.approvalsAtom,
  threadEnvironment: { respondToApproval: {} },
}));

vi.mock("gt-react", async (importOriginal) => {
  const actual = await importOriginal<typeof import("gt-react")>();
  const interpolate = (template: string, vars?: Record<string, unknown>) =>
    vars ? template.replace(/\{(\w+)\}/g, (_, key: string) => String(vars[key] ?? "")) : template;
  return {
    ...actual,
    useGT: () => interpolate,
    useMessages: () => (message: string) => message,
    T: ({ children }: { children?: unknown }) => children,
    Var: ({ children }: { children?: unknown }) => children,
  };
});

import { ChildThreadApprovals } from "../chat/ChildThreadApprovals";
import { TimelinePendingApprovalRow } from "../chat/TimelinePendingApprovalRow";
import { TimelineRowCtx, type TimelineRowSharedState } from "../chat/timelineRowContext";
import { type PendingApproval } from "../../session-logic";
import { ApprovalRulesPanel } from "./ApprovalRulesPanel";
import { EnvironmentHealthPanel } from "./EnvironmentHealthPanel";
import { searchSettings } from "./settingsSearch";

beforeEach(() => {
  mockState.daemonActive = false;
  mockState.request.mockReset();
  mockState.approvalsAtom = Atom.make<ReadonlyArray<ChildThreadApproval>>([]);
});

describe("Wave 4A unit checks", () => {
  it("finds Approval rules in settings search", () => {
    for (const query of ["approval rules", "always allow", "deny", "permissions"]) {
      const results = searchSettings(query);
      expect(results.some((item) => item.id === "approval-rules")).toBe(true);
    }
    expect(searchSettings("approval rules")[0]).toMatchObject({
      id: "approval-rules",
      to: "/settings/chat",
      targetId: "approval-rules",
    });
  });

  it("renders null for ApprovalRulesPanel and EnvironmentHealthPanel when daemon is inactive", () => {
    expect(renderToStaticMarkup(<ApprovalRulesPanel />)).toBe("");
    expect(renderToStaticMarkup(<EnvironmentHealthPanel />)).toBe("");
    mockState.daemonActive = true;
    const html = renderToStaticMarkup(<ApprovalRulesPanel />);
    expect(html).toContain('id="approval-rules"');
    expect(html).toContain("Approval rules");
    expect(html).toContain("Loading saved approval rules");
  });

  it("renders rawInput and ruleCandidate on TimelinePendingApprovalRow and ChildThreadApprovals", () => {
    const approval: PendingApproval = {
      requestId: RuntimeRequestId.make("req-unit-1"),
      requestKind: "permission",
      createdAt: "2026-11-01T00:00:00.000Z",
      detail: "Run bash command?",
      rawInput: '{\n  "command": "git status --short"\n}',
      ruleCandidate: { toolKind: "execute", pattern: "git status" },
      responseCapability: "live",
    };
    const ctx = {
      respondingRequestIds: [],
      canOperateThread: true,
      onRespondToApproval: vi.fn(async () => undefined),
    } as unknown as TimelineRowSharedState;

    const timelineHtml = renderToStaticMarkup(
      <TimelineRowCtx value={ctx}>
        <TimelinePendingApprovalRow approval={approval} />
      </TimelineRowCtx>,
    );
    expect(timelineHtml).toContain("Raw input");
    expect(timelineHtml).toContain("git status --short");
    expect(timelineHtml).toContain("Project rule pattern:");
    expect(timelineHtml).toContain("execute: git status");

    const thread = {
      environmentId: EnvironmentId.make("child-env"),
      threadId: ThreadId.make("child"),
    };
    mockState.approvalsAtom = Atom.make<ReadonlyArray<ChildThreadApproval>>([
      { thread, title: "Subagent", approval },
    ]);
    const childHtml = renderToStaticMarkup(<ChildThreadApprovals threadRef={thread} />);
    expect(childHtml).toContain("Raw input");
    expect(childHtml).toContain("git status --short");
    expect(childHtml).toContain("Project rule pattern:");
    expect(childHtml).toContain("execute: git status");
  });
});
