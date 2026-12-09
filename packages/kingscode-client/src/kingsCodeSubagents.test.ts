import {
  NodeId,
  OrchestrationV2Subagent,
  ProviderDriverKind,
  ProviderInstanceId,
  ThreadId,
  TurnItemId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Schema from "effect/Schema";
import { expect, it } from "vite-plus/test";

import {
  buildProviderNativeSubagentRecord,
  makeNativeSubagentThreadId,
} from "./kingsCodeSubagents.ts";

it("encodes a provider-native subagent with a conversation ID against the contract", () => {
  const threadId = ThreadId.make("parent");
  const title = "Review changes";
  const prompt = "Review this patch";
  const subagent = buildProviderNativeSubagentRecord({
    item: {
      id: TurnItemId.make("item-tool-review"),
      threadId,
      runId: null,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 0,
      status: "idle",
      title,
      startedAt: null,
      completedAt: null,
      updatedAt: DateTime.makeUnsafe(0),
      type: "subagent",
      subagentId: NodeId.make("node-tool-review"),
      origin: "provider_native",
      driver: ProviderDriverKind.make("claudeAgent"),
      providerInstanceId: ProviderInstanceId.make("claudeAgent"),
      childThreadId: makeNativeSubagentThreadId(threadId, "review"),
      prompt,
      result: null,
    },
    info: { title, prompt, model: null, isAntigravity: false },
    nativeConversationId: "native-review",
  });

  expect(Schema.encodeSync(OrchestrationV2Subagent)(subagent)).toMatchObject({
    parentNodeId: "node-tool-review",
    status: "idle",
    nativeTaskRef: { driver: "claudeAgent", nativeId: "native-review", strength: "weak" },
  });
});
