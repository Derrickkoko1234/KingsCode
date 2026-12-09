import { describe, expect, it } from "vite-plus/test";

import {
  consumeRollbackConfirmationOverride,
  isRollbackConfirmationError,
  registerRollbackConfirmationOverride,
  RollbackConfirmationRequiredError,
  unwrapRollbackConfirmationError,
} from "./rollbackConfirmation.ts";

describe("rollbackConfirmation", () => {
  it("detects direct and wrapped RollbackConfirmationRequiredError instances", () => {
    const details = {
      reason: "too_many_deletions",
      warning: "Rolling back would delete 42 files.",
      affectedPaths: ["src/a.ts", "src/b.ts"],
    } as const;
    const direct = new RollbackConfirmationRequiredError("Confirmation required", details);

    expect(isRollbackConfirmationError(direct)).toBe(true);
    expect(unwrapRollbackConfirmationError(direct)?.details).toEqual(details);

    const wrappedCause = new Error("RPC failed", { cause: direct });
    expect(isRollbackConfirmationError(wrappedCause)).toBe(true);
    expect(unwrapRollbackConfirmationError(wrappedCause)?.details).toEqual(details);

    const effectWrapped = { _tag: "UnknownException", error: direct };
    expect(isRollbackConfirmationError(effectWrapped)).toBe(true);
    expect(unwrapRollbackConfirmationError(effectWrapped)?.details).toEqual(details);

    const duckTyped = {
      name: "RollbackConfirmationRequiredError",
      message: "Confirmation required",
      details,
    };
    expect(isRollbackConfirmationError(duckTyped)).toBe(true);
    expect(unwrapRollbackConfirmationError(duckTyped)?.details).toEqual(details);
  });

  it("rejects unrelated errors and handles cyclic cause chains safely", () => {
    expect(isRollbackConfirmationError(new Error("normal error"))).toBe(false);
    expect(isRollbackConfirmationError(null)).toBe(false);
    expect(isRollbackConfirmationError("string error")).toBe(false);

    const cyclic: { cause?: unknown } = {};
    cyclic.cause = cyclic;
    expect(isRollbackConfirmationError(cyclic)).toBe(false);
  });

  it("registers and consumes command-scoped confirmation overrides once", () => {
    registerRollbackConfirmationOverride("cmd-1", { allowLargeDelete: true });
    registerRollbackConfirmationOverride("cmd-2", { allowWithoutSafetySnapshot: true });

    expect(consumeRollbackConfirmationOverride("cmd-1")).toEqual({ allowLargeDelete: true });
    expect(consumeRollbackConfirmationOverride("cmd-1")).toBeUndefined();
    expect(consumeRollbackConfirmationOverride("cmd-2")).toEqual({
      allowWithoutSafetySnapshot: true,
    });
    expect(consumeRollbackConfirmationOverride("cmd-missing")).toBeUndefined();
  });
});
