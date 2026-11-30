import { isProviderAvailable, type ServerProvider } from "@t3tools/contracts";

import { resolveFirstRunDecision, type FirstRunDecision } from "../../onboarding/firstRun.logic";
import { getOnboardingProviderState } from "../../onboarding/providerReadiness.logic";

/** Ordered step identifiers for KingsCode's first-run onboarding flow. */
export const WELCOME_STEPS = ["welcome", "agents", "project", "finish"] as const;

export type WelcomeStep = (typeof WELCOME_STEPS)[number];

export type WelcomeProviderReadiness = ReturnType<typeof getOnboardingProviderState>;

export interface WelcomeProviderSummary {
  readonly providers: ReadonlyArray<ServerProvider>;
  readonly checking: boolean;
  readonly readyCount: number;
  readonly installedCount: number;
  readonly needsInstallCount: number;
  readonly needsSignInCount: number;
}

export interface WelcomeOnboardingDecisionInput {
  readonly enabled: boolean;
  readonly hydrated: boolean;
  readonly completed: boolean;
  readonly bootstrapped: boolean;
  readonly authoritative: boolean;
  readonly workspaceAuthoritative: boolean;
  readonly workspaceProvenanceAuthoritative: boolean;
  readonly catalogReady: boolean;
  readonly serverConfigAvailable: boolean;
  readonly workspaceFresh: boolean;
  readonly projectCount: number;
  readonly threadCount: number;
  readonly hasDaemonWorkspace: boolean;
}

const READINESS_ORDER: Record<WelcomeProviderReadiness, number> = {
  ready: 0,
  signIn: 1,
  install: 2,
  attention: 3,
  checking: 4,
  disabled: 5,
};

/** Returns the zero-based position of a welcome step. */
export function getWelcomeStepIndex(step: WelcomeStep): number {
  return WELCOME_STEPS.indexOf(step);
}

/** Returns the next step in the welcome flow, clamping at the final step. */
export function resolveNextWelcomeStep(step: WelcomeStep): WelcomeStep {
  const index = getWelcomeStepIndex(step);
  return WELCOME_STEPS[Math.min(index + 1, WELCOME_STEPS.length - 1)] ?? "finish";
}

/** Returns the previous step in the welcome flow, clamping at the first step. */
export function resolvePreviousWelcomeStep(step: WelcomeStep): WelcomeStep {
  const index = getWelcomeStepIndex(step);
  return WELCOME_STEPS[Math.max(index - 1, 0)] ?? "welcome";
}

/**
 * Resolves whether first-run onboarding should show the wizard, skip to the app, or wait.
 *
 * When running against the KingsCode daemon, any existing project or thread skips onboarding
 * immediately and backfills completion once server workspace state is authoritative.
 */
export function resolveWelcomeOnboardingDecision(input: WelcomeOnboardingDecisionInput): {
  readonly decision: FirstRunDecision;
  readonly persistCompletion: boolean;
} {
  if (!input.hasDaemonWorkspace) {
    return resolveFirstRunDecision(input);
  }

  if (!input.enabled || (input.hydrated && input.completed)) {
    return { decision: "app", persistCompletion: false };
  }

  if (!input.hydrated) {
    return { decision: "pending", persistCompletion: false };
  }

  const evidenceReady =
    input.bootstrapped &&
    input.authoritative &&
    input.workspaceAuthoritative &&
    input.catalogReady &&
    input.serverConfigAvailable;

  if (input.projectCount > 0 || input.threadCount > 0) {
    return { decision: "app", persistCompletion: evidenceReady };
  }

  if (!evidenceReady || !input.workspaceProvenanceAuthoritative) {
    return { decision: "pending", persistCompletion: false };
  }

  return { decision: "wizard", persistCompletion: false };
}

/** Classifies one provider's onboarding readiness using the same status fields as Settings. */
export function classifyWelcomeProvider(provider: ServerProvider): WelcomeProviderReadiness {
  if (!provider.enabled || provider.status === "disabled") {
    return "disabled";
  }
  if (provider.availability === "unavailable" && !provider.installed) {
    return "install";
  }
  if (!isProviderAvailable(provider) && provider.installed) {
    return "attention";
  }
  return getOnboardingProviderState(provider);
}

/**
 * Summarizes and sorts allowed providers for the onboarding Agents step.
 * Ready providers come first, followed by sign-in, install, attention, checking, and disabled.
 */
export function summarizeWelcomeProviders(
  providers: ReadonlyArray<ServerProvider> | null | undefined,
  isAllowed: (provider: ServerProvider) => boolean,
  nameOf: (provider: ServerProvider) => string,
): WelcomeProviderSummary {
  const entries: Array<{
    readonly provider: ServerProvider;
    readonly readiness: WelcomeProviderReadiness;
  }> = [];
  let checking = providers == null;
  let readyCount = 0;
  let installedCount = 0;
  let needsInstallCount = 0;
  let needsSignInCount = 0;

  for (const provider of providers ?? []) {
    if (!isAllowed(provider)) continue;
    const readiness = classifyWelcomeProvider(provider);
    if (readiness === "checking") checking = true;
    if (readiness === "ready") readyCount += 1;
    if (provider.installed) installedCount += 1;
    if (readiness === "install") needsInstallCount += 1;
    if (readiness === "signIn") needsSignInCount += 1;
    entries.push({ provider, readiness });
  }

  entries.sort(
    (left, right) =>
      READINESS_ORDER[left.readiness] - READINESS_ORDER[right.readiness] ||
      nameOf(left.provider).localeCompare(nameOf(right.provider)),
  );

  return {
    providers: entries.map((entry) => entry.provider),
    checking,
    readyCount,
    installedCount,
    needsInstallCount,
    needsSignInCount,
  };
}
