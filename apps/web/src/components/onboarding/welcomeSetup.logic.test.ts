import { ProviderDriverKind, ProviderInstanceId, type ServerProvider } from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  classifyWelcomeProvider,
  getWelcomeStepIndex,
  resolveNextWelcomeStep,
  resolvePreviousWelcomeStep,
  resolveWelcomeOnboardingDecision,
  summarizeWelcomeProviders,
  WELCOME_STEPS,
} from "./welcomeSetup.logic";

const baseInput = {
  enabled: true,
  hydrated: true,
  completed: false,
  bootstrapped: true,
  authoritative: true,
  workspaceAuthoritative: true,
  workspaceProvenanceAuthoritative: true,
  catalogReady: true,
  serverConfigAvailable: true,
  workspaceFresh: true,
  projectCount: 0,
  threadCount: 0,
  hasDaemonWorkspace: true,
} as const;

function makeProvider(id: string, overrides: Partial<ServerProvider> = {}): ServerProvider {
  return {
    instanceId: ProviderInstanceId.make(id),
    driver: ProviderDriverKind.make("claudeAgent"),
    displayName: id,
    enabled: true,
    installed: true,
    version: "1.0.0",
    status: "ready",
    availability: "available",
    auth: { status: "authenticated" },
    checkedAt: "2026-01-01T00:00:00.000Z",
    models: [],
    slashCommands: [],
    skills: [],
    ...overrides,
  };
}

describe("resolveWelcomeOnboardingDecision", () => {
  it("shows onboarding when KingsCode has no projects, no threads, and is not completed", () => {
    expect(resolveWelcomeOnboardingDecision(baseInput)).toEqual({
      decision: "wizard",
      persistCompletion: false,
    });
  });

  it("skips onboarding and backfills completion when the user already has a project", () => {
    expect(
      resolveWelcomeOnboardingDecision({
        ...baseInput,
        projectCount: 1,
      }),
    ).toEqual({
      decision: "app",
      persistCompletion: true,
    });
  });

  it("skips onboarding without persisting completion before server evidence is authoritative", () => {
    expect(
      resolveWelcomeOnboardingDecision({
        ...baseInput,
        projectCount: 1,
        authoritative: false,
      }),
    ).toEqual({
      decision: "app",
      persistCompletion: false,
    });
  });

  it("skips onboarding and backfills completion when the user already has a thread", () => {
    expect(
      resolveWelcomeOnboardingDecision({
        ...baseInput,
        threadCount: 1,
      }),
    ).toEqual({
      decision: "app",
      persistCompletion: true,
    });
  });

  it("skips onboarding immediately when onboardingCompletedAt is already recorded", () => {
    expect(
      resolveWelcomeOnboardingDecision({
        ...baseInput,
        completed: true,
        bootstrapped: false,
        authoritative: false,
      }),
    ).toEqual({
      decision: "app",
      persistCompletion: false,
    });
  });

  it("waits in pending when settings are not hydrated or daemon evidence is incomplete", () => {
    expect(
      resolveWelcomeOnboardingDecision({
        ...baseInput,
        hydrated: false,
      }),
    ).toEqual({
      decision: "pending",
      persistCompletion: false,
    });

    expect(
      resolveWelcomeOnboardingDecision({
        ...baseInput,
        serverConfigAvailable: false,
      }),
    ).toEqual({
      decision: "pending",
      persistCompletion: false,
    });
  });

  it("delegates to T3 first-run decision when running without the KingsCode daemon", () => {
    expect(
      resolveWelcomeOnboardingDecision({
        ...baseInput,
        hasDaemonWorkspace: false,
        projectCount: 1,
        workspaceFresh: true,
      }),
    ).toEqual({
      decision: "wizard",
      persistCompletion: false,
    });
  });
});

describe("welcome step navigation", () => {
  it("moves forward and backward across the four steps and clamps at bounds", () => {
    expect(WELCOME_STEPS).toEqual(["welcome", "agents", "project", "finish"]);
    expect(getWelcomeStepIndex("welcome")).toBe(0);
    expect(resolvePreviousWelcomeStep("welcome")).toBe("welcome");
    expect(resolveNextWelcomeStep("welcome")).toBe("agents");
    expect(resolveNextWelcomeStep("agents")).toBe("project");
    expect(resolveNextWelcomeStep("project")).toBe("finish");
    expect(resolveNextWelcomeStep("finish")).toBe("finish");
    expect(resolvePreviousWelcomeStep("finish")).toBe("project");
  });
});

describe("summarizeWelcomeProviders", () => {
  it("counts ready, installed, install-needed, and sign-in-needed providers and sorts by readiness", () => {
    const missing = makeProvider("codex", {
      driver: ProviderDriverKind.make("codex"),
      displayName: "Codex",
      installed: false,
      status: "warning",
      availability: "unavailable",
      auth: { status: "unknown" },
    });
    const unauth = makeProvider("opencode", {
      driver: ProviderDriverKind.make("opencode"),
      displayName: "OpenCode",
      installed: true,
      status: "warning",
      auth: { status: "unauthenticated" },
    });
    const ready = makeProvider("claude-agent-acp", {
      displayName: "Claude Code",
    });
    const disallowed = makeProvider("disallowed", {
      displayName: "Disallowed",
    });

    const summary = summarizeWelcomeProviders(
      [missing, unauth, ready, disallowed],
      (provider) => provider.instanceId !== disallowed.instanceId,
      (provider) => provider.displayName ?? provider.instanceId,
    );

    expect(summary.checking).toBe(false);
    expect(summary.readyCount).toBe(1);
    expect(summary.installedCount).toBe(2);
    expect(summary.needsInstallCount).toBe(1);
    expect(summary.needsSignInCount).toBe(1);
    expect(summary.providers.map((provider) => provider.displayName)).toEqual([
      "Claude Code",
      "OpenCode",
      "Codex",
    ]);
    expect(classifyWelcomeProvider(missing)).toBe("install");
    expect(classifyWelcomeProvider(unauth)).toBe("signIn");
    expect(classifyWelcomeProvider(ready)).toBe("ready");
  });
});
