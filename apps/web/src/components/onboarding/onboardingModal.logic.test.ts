import type { TelemetryStatusResult } from "@kingscode/protocol";
import { describe, expect, it } from "vite-plus/test";

import {
  classifyTelemetryOverride,
  getOnboardingProgressPercent,
  getOnboardingStepIndex,
  isTelemetryLockedByEnvironment,
  ONBOARDING_STEPS,
  resolveNextOnboardingStep,
  resolveOnboardingDirection,
  resolvePreviousOnboardingStep,
} from "./onboardingModal.logic";

function telemetryStatus(overrides: Partial<TelemetryStatusResult> = {}): TelemetryStatusResult {
  return {
    consent: "unset",
    effectiveEnabled: false,
    disabledReason: "consent_unset",
    installIdHash: "a".repeat(64),
    endpointConfigured: true,
    ...overrides,
  };
}

describe("onboardingModal step helpers", () => {
  it("exposes the four essential onboarding steps in order", () => {
    expect(ONBOARDING_STEPS).toEqual(["welcome", "agents", "project", "telemetry"]);
    expect(getOnboardingStepIndex("welcome")).toBe(0);
    expect(getOnboardingStepIndex("telemetry")).toBe(3);
  });

  it("navigates forward and backward while clamping at bounds", () => {
    expect(resolvePreviousOnboardingStep("welcome")).toBe("welcome");
    expect(resolveNextOnboardingStep("welcome")).toBe("agents");
    expect(resolveNextOnboardingStep("agents")).toBe("project");
    expect(resolveNextOnboardingStep("project")).toBe("telemetry");
    expect(resolveNextOnboardingStep("telemetry")).toBe("telemetry");
    expect(resolvePreviousOnboardingStep("telemetry")).toBe("project");
  });

  it("computes directional transitions and step progress percentages", () => {
    expect(resolveOnboardingDirection("welcome", "agents")).toBe("forward");
    expect(resolveOnboardingDirection("agents", "agents")).toBe("forward");
    expect(resolveOnboardingDirection("telemetry", "project")).toBe("backward");

    expect(getOnboardingProgressPercent("welcome")).toBe(25);
    expect(getOnboardingProgressPercent("agents")).toBe(50);
    expect(getOnboardingProgressPercent("project")).toBe(75);
    expect(getOnboardingProgressPercent("telemetry")).toBe(100);
  });
});

describe("telemetry status classification", () => {
  it("classifies consent and environment lock reasons accurately", () => {
    expect(classifyTelemetryOverride(null)).toBe("unknown");
    expect(isTelemetryLockedByEnvironment(null)).toBe(false);

    expect(classifyTelemetryOverride(telemetryStatus())).toBe("unset");
    expect(isTelemetryLockedByEnvironment(telemetryStatus())).toBe(false);

    const optedOut = telemetryStatus({
      consent: "opted_out",
      disabledReason: "consent_opted_out",
    });
    expect(classifyTelemetryOverride(optedOut)).toBe("opted_out");
    expect(isTelemetryLockedByEnvironment(optedOut)).toBe(false);

    const optedIn = telemetryStatus({
      consent: "opted_in",
      effectiveEnabled: true,
      disabledReason: null,
    });
    expect(classifyTelemetryOverride(optedIn)).toBe("opted_in");
    expect(isTelemetryLockedByEnvironment(optedIn)).toBe(false);

    const doNotTrack = telemetryStatus({
      consent: "opted_in",
      disabledReason: "env_do_not_track",
    });
    expect(classifyTelemetryOverride(doNotTrack)).toBe("env_do_not_track");
    expect(isTelemetryLockedByEnvironment(doNotTrack)).toBe(true);

    const envDisabled = telemetryStatus({
      disabledReason: "env_disabled",
    });
    expect(classifyTelemetryOverride(envDisabled)).toBe("env_disabled");
    expect(isTelemetryLockedByEnvironment(envDisabled)).toBe(true);

    const ciDisabled = telemetryStatus({
      disabledReason: "ci_environment",
    });
    expect(classifyTelemetryOverride(ciDisabled)).toBe("ci_environment");
    expect(isTelemetryLockedByEnvironment(ciDisabled)).toBe(true);
  });
});
