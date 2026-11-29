import {
  NodeId,
  RuntimeRequestId,
  TurnItemId,
  type OrchestrationV2ThreadProjection,
} from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";
import { v2Now, v2Projection } from "./orchestrationV2TestFixtures.ts";
import { derivePendingThreadRequests } from "./threadRequests.ts";

describe("derivePendingThreadRequests approval rawInput and ruleCandidate", () => {
  it("threads rawInput and ruleCandidate from approval_request turn items", () => {
    const requestId = RuntimeRequestId.make("req-approval-1");
    const nodeId = NodeId.make("node-approval-1");
    const projection: Pick<OrchestrationV2ThreadProjection, "runtimeRequests" | "turnItems"> = {
      runtimeRequests: [
        {
          id: requestId,
          nodeId,
          providerTurnId: null,
          nativeRequestRef: null,
          kind: "permission",
          status: "pending",
          responseCapability: { type: "message" },
          createdAt: v2Now,
          resolvedAt: null,
        },
      ],
      turnItems: [
        {
          id: TurnItemId.make("item-approval-1"),
          threadId: v2Projection.thread.id,
          runId: null,
          nodeId,
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 0,
          status: "waiting",
          title: "Bash",
          startedAt: v2Now,
          completedAt: null,
          updatedAt: v2Now,
          type: "approval_request",
          requestId,
          requestKind: "permission",
          prompt: "Run git status?",
          rawInput: '{\n  "command": "git status"\n}',
          ruleCandidate: { toolKind: "execute", pattern: "git status" },
        },
      ],
    };

    const { approvals } = derivePendingThreadRequests(projection);
    expect(approvals).toHaveLength(1);
    expect(approvals[0]).toMatchObject({
      requestId,
      detail: "Run git status?",
      rawInput: '{\n  "command": "git status"\n}',
      ruleCandidate: { toolKind: "execute", pattern: "git status" },
    });
  });
});
