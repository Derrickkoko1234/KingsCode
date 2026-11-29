/**
 * Shared state and error types for interactive file-rollback confirmation retries.
 *
 * When the KingsCode daemon rejects a checkpoint rollback with `needs_confirmation`,
 * the adapter throws `RollbackConfirmationRequiredError` so the chat UI can prompt
 * the user and retry with command-scoped confirmation overrides.
 */

export type RollbackConfirmationReason =
  | "too_many_deletions"
  | "safety_snapshot_aborted"
  | (string & {});

export interface RollbackConfirmationDetails {
  readonly reason: RollbackConfirmationReason;
  readonly warning: string | null;
  readonly affectedPaths: ReadonlyArray<string>;
}

export interface RollbackConfirmationOverrides {
  readonly allowLargeDelete?: boolean;
  readonly allowWithoutSafetySnapshot?: boolean;
}

export class RollbackConfirmationRequiredError extends Error {
  readonly details: RollbackConfirmationDetails;

  constructor(message: string, details: RollbackConfirmationDetails) {
    super(message);
    this.name = "RollbackConfirmationRequiredError";
    this.details = details;
  }
}

function isRollbackConfirmationDetails(value: unknown): value is RollbackConfirmationDetails {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate["reason"] === "string" &&
    (candidate["warning"] === null || typeof candidate["warning"] === "string") &&
    Array.isArray(candidate["affectedPaths"]) &&
    candidate["affectedPaths"].every((entry) => typeof entry === "string")
  );
}

/**
 * Unwraps Effect/RPC error wrappers (`cause`, `error`) to locate a
 * `RollbackConfirmationRequiredError` or structurally equivalent object.
 */
export function unwrapRollbackConfirmationError(
  error: unknown,
): RollbackConfirmationRequiredError | null {
  const visited = new Set<unknown>();
  let current: unknown = error;
  while (typeof current === "object" && current !== null && !visited.has(current)) {
    visited.add(current);
    if (current instanceof RollbackConfirmationRequiredError) {
      return current;
    }
    const candidate = current as {
      readonly name?: unknown;
      readonly message?: unknown;
      readonly details?: unknown;
      readonly cause?: unknown;
      readonly error?: unknown;
    };
    if (
      candidate.name === "RollbackConfirmationRequiredError" &&
      isRollbackConfirmationDetails(candidate.details)
    ) {
      return new RollbackConfirmationRequiredError(
        typeof candidate.message === "string"
          ? candidate.message
          : "Rollback confirmation required.",
        candidate.details,
      );
    }
    current = candidate.cause ?? candidate.error;
  }
  return null;
}

export function isRollbackConfirmationError(
  error: unknown,
): error is RollbackConfirmationRequiredError {
  return unwrapRollbackConfirmationError(error) !== null;
}

const pendingOverrides = new Map<string, RollbackConfirmationOverrides>();

export function registerRollbackConfirmationOverride(
  commandId: string,
  overrides: RollbackConfirmationOverrides,
): void {
  pendingOverrides.set(commandId, { ...overrides });
}

export function consumeRollbackConfirmationOverride(
  commandId: string,
): RollbackConfirmationOverrides | undefined {
  const overrides = pendingOverrides.get(commandId);
  if (overrides !== undefined) {
    pendingOverrides.delete(commandId);
  }
  return overrides;
}
