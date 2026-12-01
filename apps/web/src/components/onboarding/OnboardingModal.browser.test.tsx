import type {
  TelemetryConsent,
  TelemetryStatusResult,
  TelemetryTrackParams,
} from "@kingscode/protocol";
import { RegistryContext } from "@effect/atom-react";
import {
  AuthOrchestrationReadScope,
  EnvironmentId,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  type AuthEnvironmentScope,
  type AuthSessionState,
  type ServerConfig,
  type ServerProvider,
} from "@t3tools/contracts";
import { AsyncResult, Atom } from "effect/reactivity";
import { page, userEvent } from "vite-plus/test/browser";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import "~/index.css";
import { render } from "../../../test/render";
import {
  resetTelemetryClientForTests,
  setTelemetryTransportForTests,
} from "../../client/telemetryClient";

type Project = {
  id: ProjectId;
  environmentId: EnvironmentId;
  title: string;
  workspaceRoot: string;
};

const state = vi.hoisted(() => ({
  sessions: new Map<string, Atom.Writable<AsyncResult.AsyncResult<AuthSessionState, Error>>>(),
  providers: null as unknown,
  config: null as unknown,
  projects: null as unknown,
  refreshProviders: vi.fn(async () => AsyncResult.success(undefined)),
  createProject: vi.fn(async () => AsyncResult.success(undefined)),
  completeOnboarding: vi.fn(async () => undefined),
  onClose: vi.fn(),
  onCompleted: vi.fn(async () => undefined),
}));

vi.mock(import("@t3tools/client-runtime/state/session"), async (original) => {
  const actual = await original();
  return {
    ...actual,
    createEnvironmentSessionAtoms: ((runtime: never) => ({
      ...actual.createEnvironmentSessionAtoms(runtime),
      sessionStateAtom: (id: EnvironmentId) => state.sessions.get(id),
    })) as never,
  };
});
vi.mock(import("../../onboarding/firstRun"), async (original) => ({
  ...(await original()),
  completeOnboarding: state.completeOnboarding,
}));
vi.mock(import("../../state/environments"), async (original) => ({
  ...(await original()),
  useEnvironments: (() => ({
    environments: [{ environmentId: "primary", label: "MacBook Pro" }],
  })) as never,
  usePrimaryEnvironmentId: (() => "primary") as never,
}));
vi.mock(import("../../state/server"), async (original) => {
  const actual = await original();
  return {
    ...actual,
    serverEnvironment: {
      ...actual.serverEnvironment,
      providersValueAtom: (() => state.providers) as never,
      configValueAtom: (() => state.config) as never,
      refreshProviders: "refreshProviders" as never,
    },
    providersIgnoringCheckedAtAtom: (() => state.providers) as never,
  };
});
vi.mock(import("../../state/entities"), async (original) => {
  const { useAtomValue } = await import("@effect/atom-react");
  return {
    ...(await original()),
    useProjects: (() => useAtomValue(state.projects as Atom.Atom<Project[]>)) as never,
  };
});
vi.mock(import("../../state/projects"), async (original) => ({
  ...(await original()),
  projectEnvironment: { create: "createProject" } as never,
}));
vi.mock(import("../../state/use-atom-command"), async (original) => ({
  ...(await original()),
  useAtomCommand: ((command: "refreshProviders" | "createProject") => state[command]) as never,
}));

import { appAtomRegistry } from "../../rpc/atomRegistry";
import { ToastProvider } from "../ui/toast";
import { OnboardingModal } from "./OnboardingModal";

const primaryId = EnvironmentId.make("primary");

const readyClaude: ServerProvider = {
  instanceId: ProviderInstanceId.make("claude-code"),
  driver: ProviderDriverKind.make("claudeAgent"),
  displayName: "Claude Code",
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
};

function makeSession(scopes: ReadonlyArray<AuthEnvironmentScope> = []): AuthSessionState {
  return {
    authenticated: true,
    scopes: [AuthOrchestrationReadScope, ...scopes],
    auth: {
      policy: "remote-reachable",
      bootstrapMethods: ["one-time-token"],
      sessionMethods: ["bearer-access-token"],
      sessionCookieName: "t3_session",
    },
  };
}

function setupModalState(initialTelemetry: TelemetryStatusResult) {
  state.refreshProviders.mockClear();
  state.createProject.mockClear();
  state.completeOnboarding.mockClear();
  state.onClose.mockClear();
  state.onCompleted.mockClear();

  state.sessions.set(primaryId, Atom.make(AsyncResult.success(makeSession())));
  state.providers = Atom.make([readyClaude]);
  state.config = Atom.make({
    settings: { providerInstances: {} },
  } as unknown as ServerConfig);
  state.projects = Atom.make<Project[]>([]);

  let currentStatus = initialTelemetry;
  const setConsentCalls: TelemetryConsent[] = [];
  const trackCalls: TelemetryTrackParams[] = [];

  setTelemetryTransportForTests({
    isActive: () => true,
    request: async <TResult,>(method: string, params?: unknown): Promise<TResult> => {
      if (method === "telemetry.status") {
        return currentStatus as TResult;
      }
      if (method === "telemetry.set_consent") {
        const nextConsent = (params as { consent: TelemetryConsent }).consent;
        setConsentCalls.push(nextConsent);
        currentStatus = {
          ...currentStatus,
          consent: nextConsent,
          effectiveEnabled: nextConsent === "opted_in" && currentStatus.endpointConfigured,
          disabledReason: nextConsent === "opted_in" ? null : "consent_opted_out",
        };
        return { status: currentStatus } as TResult;
      }
      if (method === "telemetry.track") {
        trackCalls.push(params as TelemetryTrackParams);
        return { accepted: currentStatus.effectiveEnabled } as TResult;
      }
      throw new Error(`Unexpected RPC: ${method}`);
    },
  });

  return { setConsentCalls, trackCalls };
}

function renderOnboardingModal(mode: "first_run" | "replay" = "first_run") {
  return render(
    <RegistryContext.Provider value={appAtomRegistry}>
      <ToastProvider>
        <OnboardingModal
          open
          mode={mode}
          environmentId={primaryId}
          onClose={state.onClose}
          onCompleted={state.onCompleted}
        />
      </ToastProvider>
    </RegistryContext.Provider>,
  );
}

describe("OnboardingModal", () => {
  afterEach(() => {
    resetTelemetryClientForTests();
  });

  it("walks through essentials, navigates backward, and opts in to telemetry", async () => {
    const { setConsentCalls, trackCalls } = setupModalState({
      consent: "unset",
      effectiveEnabled: false,
      disabledReason: "consent_unset",
      installIdHash: "a".repeat(64),
      endpointConfigured: true,
    });

    await using _view = await renderOnboardingModal("first_run");

    await expect.element(page.getByText("Welcome to KingsCode")).toBeInTheDocument();
    await expect.element(page.getByText(/only show you the essentials/i)).toBeInTheDocument();

    // Step 1 -> Step 2 (Agents)
    await userEvent.click(page.getByRole("button", { name: /Get started/i }));
    await expect.element(page.getByText("Set up your agents")).toBeInTheDocument();
    await expect.element(page.getByText("Claude Code")).toBeInTheDocument();

    // Step 2 -> Step 3 (Project) -> Back to Step 2 -> Forward to Step 4 (Telemetry)
    await userEvent.click(page.getByRole("button", { name: /Continue/i }));
    await expect.element(page.getByText("Open a project folder").first()).toBeInTheDocument();

    await userEvent.click(page.getByRole("button", { name: /Back/i }));
    await expect.element(page.getByText("Set up your agents")).toBeInTheDocument();

    await userEvent.click(page.getByRole("button", { name: /Continue/i }));
    await userEvent.click(page.getByRole("button", { name: /Skip for now/i }));

    await expect.element(page.getByText("Help improve KingsCode?")).toBeInTheDocument();
    await expect.element(page.getByText("Shared if you opt in")).toBeInTheDocument();
    await expect.element(page.getByText("Never collected")).toBeInTheDocument();

    await userEvent.click(page.getByRole("button", { name: /Opt in & start coding/i }));

    expect(setConsentCalls).toEqual(["opted_in"]);
    expect(state.completeOnboarding).toHaveBeenCalledTimes(1);
    expect(state.onClose).toHaveBeenCalledTimes(1);
    expect(state.onCompleted).toHaveBeenCalledTimes(1);
    expect(trackCalls.some((call) => call.event === "onboarding_completed")).toBe(true);
  });

  it("persists explicit opt-out when the user declines telemetry", async () => {
    const { setConsentCalls } = setupModalState({
      consent: "unset",
      effectiveEnabled: false,
      disabledReason: "consent_unset",
      installIdHash: "b".repeat(64),
      endpointConfigured: true,
    });

    await using _view = await renderOnboardingModal("first_run");

    await userEvent.click(page.getByRole("button", { name: /Get started/i }));
    await userEvent.click(page.getByRole("button", { name: /Continue/i }));
    await userEvent.click(page.getByRole("button", { name: /Skip for now/i }));

    await userEvent.click(page.getByRole("button", { name: /No thanks, keep it off/i }));

    expect(setConsentCalls).toEqual(["opted_out"]);
    expect(state.completeOnboarding).toHaveBeenCalledTimes(1);
    expect(state.onClose).toHaveBeenCalledTimes(1);
  });

  it("respects DO_NOT_TRACK environment override without changing consent", async () => {
    const { setConsentCalls } = setupModalState({
      consent: "unset",
      effectiveEnabled: false,
      disabledReason: "env_do_not_track",
      installIdHash: "c".repeat(64),
      endpointConfigured: true,
    });

    await using _view = await renderOnboardingModal("first_run");

    await userEvent.click(page.getByRole("button", { name: /Get started/i }));
    await userEvent.click(page.getByRole("button", { name: /Continue/i }));
    await userEvent.click(page.getByRole("button", { name: /Skip for now/i }));

    await expect.element(page.getByText("Disabled via DO_NOT_TRACK")).toBeInTheDocument();
    await expect
      .element(page.getByRole("button", { name: /Opt in & start coding/i }))
      .not.toBeInTheDocument();

    await userEvent.click(page.getByRole("button", { name: /Start using KingsCode/i }));

    expect(setConsentCalls).toEqual([]);
    expect(state.completeOnboarding).toHaveBeenCalledTimes(1);
    expect(state.onClose).toHaveBeenCalledTimes(1);
  });
});
