import type { ChildThreadApproval } from "@t3tools/client-runtime/state/thread-requests";
import { EnvironmentId, RuntimeRequestId, ThreadId } from "@t3tools/contracts";
import { Atom } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";

import { render } from "../../../test/render";
import { type PendingApproval } from "../../session-logic";
import { TimelineRowCtx, type TimelineRowSharedState } from "./timelineRowContext";
import { TimelinePendingApprovalRow } from "./TimelinePendingApprovalRow";

const state = vi.hoisted(() => ({ respond: vi.fn(), approvalsAtom: null as unknown }));

vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => state.respond }));
vi.mock("../../state/threads", () => ({
  childThreadApprovalsAtom: () => state.approvalsAtom,
  threadEnvironment: { respondToApproval: {} },
}));

import { ChildThreadApprovals } from "./ChildThreadApprovals";

it("renders rawInput and ruleCandidate visibly on TimelinePendingApprovalRow", async () => {
  const approval: PendingApproval = {
    requestId: RuntimeRequestId.make("req-timeline-1"),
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

  await using screen = await render(
    <TimelineRowCtx value={ctx}>
      <TimelinePendingApprovalRow approval={approval} />
    </TimelineRowCtx>,
  );

  await expect.element(screen.getByText("Raw input", { exact: true })).toBeVisible();
  await expect.element(screen.getByLabelText("Raw tool input")).toBeVisible();
  await expect.element(screen.getByText(/git status --short/)).toBeVisible();
  await expect.element(screen.getByText("Project rule pattern:")).toBeVisible();
  await expect.element(screen.getByText("execute: git status", { exact: true })).toBeVisible();
});

it("renders rawInput and ruleCandidate visibly on ChildThreadApprovals", async () => {
  const thread = {
    environmentId: EnvironmentId.make("child-env"),
    threadId: ThreadId.make("child"),
  };
  state.approvalsAtom = Atom.make<ReadonlyArray<ChildThreadApproval>>([
    {
      thread,
      title: "Subagent",
      approval: {
        requestId: RuntimeRequestId.make("req-child-1"),
        requestKind: "permission",
        detail: "Read file?",
        rawInput: '{\n  "file_path": "/repo/Cargo.toml"\n}',
        ruleCandidate: { toolKind: "read", pattern: "Cargo.toml" },
        createdAt: "2026-11-01T00:00:00.000Z",
        responseCapability: "live",
      },
    },
  ]);

  await using screen = await render(<ChildThreadApprovals threadRef={thread} />);

  await expect.element(screen.getByText("Raw input", { exact: true })).toBeVisible();
  await expect.element(screen.getByLabelText("Raw tool input")).toBeVisible();
  await expect.element(screen.getByText(/\/repo\/Cargo\.toml/)).toBeVisible();
  await expect.element(screen.getByText("Project rule pattern:")).toBeVisible();
  await expect.element(screen.getByText("read: Cargo.toml", { exact: true })).toBeVisible();
});
