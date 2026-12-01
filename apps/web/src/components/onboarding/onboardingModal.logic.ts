/**
 * Pure step navigation and telemetry-state helpers for the animated onboarding modal.
 */
import type { TelemetryStatusResult } from "@kingscode/protocol";

export const ONBOARDING_STEPS = ["welcome", "agents", "project", "telemetry"] as const;

export type OnboardingStep = (typeof ONBOARDING_STEPS)[number];
export type OnboardingStepDirection = "forward" | "backward";
export type OnboardingModalMode = "first_run" | "replay";

export type TelemetryClassification =
  | "env_do_not_track"
  | "env_disabled"
  | "ci_environment"
  | "opted_in"
  | "opted_out"
  | "unset"
  | "unknown";

/** Returns the zero-based step index inside [`ONBOARDING_STEPS`]. */
export function getOnboardingStepIndex(step: OnboardingStep): number {
  return ONBOARDING_STEPS.indexOf(step);
}

/** Advances to the next onboarding step, clamping at `"telemetry"`. */
export function resolveNextOnboardingStep(step: OnboardingStep): OnboardingStep {
  const index = getOnboardingStepIndex(step);
  return ONBOARDING_STEPS[Math.min(index + 1, ONBOARDING_STEPS.length - 1)] ?? "telemetry";
}

/** Steps back to the previous onboarding step, clamping at `"welcome"`. */
export function resolvePreviousOnboardingStep(step: OnboardingStep): OnboardingStep {
  const index = getOnboardingStepIndex(step);
  return ONBOARDING_STEPS[Math.max(index - 1, 0)] ?? "welcome";
}

/** Determines directional slide animation polarity between two onboarding steps. */
export function resolveOnboardingDirection(
  from: OnboardingStep,
  to: OnboardingStep,
): OnboardingStepDirection {
  return getOnboardingStepIndex(to) >= getOnboardingStepIndex(from) ? "forward" : "backward";
}

/** Computes progress percentage (`25..100`) for the onboarding header bar. */
export function getOnboardingProgressPercent(step: OnboardingStep): number {
  const index = getOnboardingStepIndex(step);
  return Math.round(((index + 1) / ONBOARDING_STEPS.length) * 100);
}

/** Classifies telemetry status for UI messaging and toggle locking. */
export function classifyTelemetryOverride(
  status: TelemetryStatusResult | null,
): TelemetryClassification {
  if (status === null) {
    return "unknown";
  }
  switch (status.disabledReason) {
    case "env_do_not_track":
      return "env_do_not_track";
    case "env_disabled":
      return "env_disabled";
    case "ci_environment":
      return "ci_environment";
    case "consent_opted_out":
      return "opted_out";
    case "consent_unset":
      return "unset";
    case "not_configured":
    case null:
      return status.consent === "opted_in"
        ? "opted_in"
        : status.consent === "opted_out"
          ? "opted_out"
          : "unset";
  }
}

/** True when an environment variable or CI flag forces telemetry off regardless of UI toggle. */
export function isTelemetryLockedByEnvironment(status: TelemetryStatusResult | null): boolean {
  const kind = classifyTelemetryOverride(status);
  return kind === "env_do_not_track" || kind === "env_disabled" || kind === "ci_environment";
}
