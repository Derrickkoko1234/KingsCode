import { ProviderInstanceId } from "@t3tools/contracts";
import { describe, expect, it } from "vitest";

import { threadRecordKeepsPick } from "./useApplyThreadModelPick";

const instanceId = ProviderInstanceId.make("claudeAgent");

describe("threadRecordKeepsPick", () => {
  it("releases a pick of only a model", () => {
    expect(threadRecordKeepsPick({ instanceId, model: "claude-opus-5-5" })).toBe(true);
  });

  it("releases a pick whose only option is Fast mode off", () => {
    expect(
      threadRecordKeepsPick({
        instanceId,
        model: "claude-opus-5-5",
        options: [{ id: "fastMode", value: false }],
      }),
    ).toBe(true);
  });

  // The daemon drops options, so releasing would lose the effort the user just picked.
  it("keeps a pick with an effort level in the draft", () => {
    expect(
      threadRecordKeepsPick({
        instanceId,
        model: "claude-opus-5-5",
        options: [{ id: "effort", value: "high" }],
      }),
    ).toBe(false);
  });
});
