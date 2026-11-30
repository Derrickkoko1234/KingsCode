import { useAtomValue } from "@effect/atom-react";
import { resolveProviderInstanceDisplayName as agentName } from "@t3tools/client-runtime/state/provider-instance-display";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@t3tools/client-runtime/state/runtime";
import {
  AuthOrchestrationReadScope,
  AuthProvidersManageScope,
  type EnvironmentId,
  type ScopedProjectRef,
  type ServerProvider,
  isManagedDriverAllowed,
} from "@t3tools/contracts";
import { scopeProjectRef } from "@t3tools/client-runtime/environment";
import { Link } from "@tanstack/react-router";
import {
  ArrowLeftIcon,
  ArrowRightIcon,
  CheckIcon,
  FolderPlusIcon,
  SettingsIcon,
  SparklesIcon,
} from "lucide-react";
import { T, useGT, useMessages, Var } from "gt-react";
import { useEffect, useId, useRef, useState } from "react";

import { APP_BASE_NAME } from "../../branding";
import { openCommandPalette } from "../../commandPaletteBus";
import { isElectron } from "../../env";
import { usePersistEnvironmentProviderInstanceMutation } from "../../hooks/useSettings";
import { workspaceAreaProps } from "../../lib/workspaceFocus";
import { cn } from "../../lib/utils";
import { completeOnboarding } from "../../onboarding/firstRun";
import { useProjects } from "../../state/entities";
import { useEnvironments } from "../../state/environments";
import { providersIgnoringCheckedAtAtom, serverEnvironment } from "../../state/server";
import { readEnvironmentScope, useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import { ProviderInstanceIcon } from "../chat/ProviderInstanceIcon";
import { ManagedProviderInstallRow } from "../settings/ManagedProviderInstallRow";
import { ProviderAuthenticationSection } from "../settings/ProviderAuthenticationSection";
import { SettingsGroup } from "../settings/SettingsGroup";
import {
  getProviderStatusKey,
  getProviderSummary,
  PROVIDER_STATUS_STYLES,
} from "../settings/providerStatus";
import { Button } from "../ui/button";
import { RefreshIcon } from "../ui/refresh-icon";
import { SidebarInset } from "../ui/sidebar";
import { toastManager } from "../ui/toast";
import {
  classifyWelcomeProvider,
  getWelcomeStepIndex,
  resolveNextWelcomeStep,
  resolvePreviousWelcomeStep,
  summarizeWelcomeProviders,
  WELCOME_STEPS,
  type WelcomeStep,
} from "./welcomeSetup.logic";

/**
 * First-run onboarding page for KingsCode: introduces the workspace, shows real ACP provider
 * install and sign-in status/actions, lets the user open a project folder, and finishes setup.
 */
export function KingsCodeWelcomePage({
  environmentId,
  onDone,
}: {
  readonly environmentId: EnvironmentId;
  readonly onDone: (projectRef?: ScopedProjectRef) => void | Promise<void>;
}) {
  const gt = useGT();
  const messages = useMessages();
  const headingId = useId();
  const [step, setStep] = useState<WelcomeStep>("welcome");
  const [isFinishing, setIsFinishing] = useState(false);
  const finishingRef = useRef(false);

  const { environments } = useEnvironments();
  const environmentLabel =
    environments.find((environment) => environment.environmentId === environmentId)?.label ??
    gt("This device");
  const serverConfig = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const rawProviders = useAtomValue(providersIgnoringCheckedAtAtom(environmentId));
  const projects = useProjects().filter((project) => project.environmentId === environmentId);

  const canRefreshProviders = useEnvironmentScope(environmentId, AuthOrchestrationReadScope);
  const canManageProviders = useEnvironmentScope(environmentId, AuthProvidersManageScope);
  const refreshServerProviders = useAtomCommand(serverEnvironment.refreshProviders, {
    reportFailure: false,
  });
  const persistProviderInstance = usePersistEnvironmentProviderInstanceMutation(environmentId);
  const [isRefreshingProviders, setIsRefreshingProviders] = useState(false);
  const refreshingRef = useRef(false);

  const refreshProviders = () => {
    if (refreshingRef.current || !readEnvironmentScope(environmentId, AuthOrchestrationReadScope)) {
      return;
    }
    refreshingRef.current = true;
    setIsRefreshingProviders(true);
    void refreshServerProviders({
      environmentId,
      input: { refreshModels: true, reloadSecrets: true },
    }).finally(() => {
      refreshingRef.current = false;
      setIsRefreshingProviders(false);
    });
  };

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- refreshes provider install and auth status when opening onboarding for an environment
  useEffect(() => {
    void refreshServerProviders({ environmentId, input: {} });
  }, [environmentId, refreshServerProviders]);

  const agentSummary = summarizeWelcomeProviders(
    rawProviders,
    (provider) => isManagedDriverAllowed(serverConfig?.managedPolicy, provider.driver),
    agentName,
  );

  const enableProvider = async (provider: ServerProvider) => {
    if (serverConfig === null) return;
    const existing = serverConfig.settings.providerInstances[provider.instanceId] ?? {
      driver: provider.driver,
    };
    const result = await persistProviderInstance({
      operation: "upsert",
      instanceId: provider.instanceId,
      instance: { ...existing, enabled: true },
    });
    if (result._tag === "Failure") {
      if (!isAtomCommandInterrupted(result)) {
        const cause = squashAtomCommandFailure(result);
        toastManager.add({
          type: "error",
          title: gt("Could not enable {agent}", { agent: agentName(provider) }),
          ...(cause instanceof Error ? { description: cause.message } : {}),
        });
      }
      return;
    }
    void refreshServerProviders({ environmentId, input: { instanceId: provider.instanceId } });
  };

  const finishOnboarding = async (landingProjectRef?: ScopedProjectRef) => {
    if (finishingRef.current) return;
    finishingRef.current = true;
    setIsFinishing(true);
    try {
      await completeOnboarding();
      await onDone(landingProjectRef);
    } catch {
      finishingRef.current = false;
      setIsFinishing(false);
      toastManager.add({
        type: "error",
        title: gt("Could not finish setup"),
        description: gt("Your settings could not be saved. Try again."),
      });
    }
  };

  const stepLabels: Record<WelcomeStep, string> = {
    welcome: gt("Welcome"),
    agents: gt("Agents"),
    project: gt("Project"),
    finish: gt("Finish"),
  };

  const currentStepIndex = getWelcomeStepIndex(step);
  const firstProject = projects[0];
  const landingProjectRef = firstProject
    ? scopeProjectRef(firstProject.environmentId, firstProject.id)
    : undefined;

  return (
    <SidebarInset
      {...workspaceAreaProps("home", 1, gt("Welcome"))}
      role="main"
      className="h-dvh min-h-0 overflow-hidden overscroll-y-none"
    >
      <div className="flex min-h-0 min-w-0 flex-1 flex-col bg-background">
        {isElectron ? <WorkspacePageHeader electron /> : null}
        <div className="min-h-0 flex-1 overflow-y-auto scrollbar-gutter-both">
          <div className="mx-auto flex min-h-full w-full max-w-3xl flex-col px-6 pt-10 pb-10 sm:pt-16">
            <nav aria-label={gt("Onboarding steps")} className="mb-8">
              <ol className="grid grid-cols-4 gap-2">
                {WELCOME_STEPS.map((candidateStep, index) => {
                  const isCurrent = candidateStep === step;
                  const isVisited = index < currentStepIndex;
                  return (
                    <li key={candidateStep}>
                      <button
                        type="button"
                        aria-current={isCurrent ? "step" : undefined}
                        onClick={() => setStep(candidateStep)}
                        className={cn(
                          "flex w-full cursor-pointer items-center gap-2 rounded-lg border px-3 py-2 text-left text-xs font-medium transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring",
                          isCurrent
                            ? "border-foreground/25 bg-accent/60 text-foreground"
                            : isVisited
                              ? "border-border/60 bg-card/30 text-foreground/85 hover:bg-accent/35"
                              : "border-border/50 bg-transparent text-muted-foreground hover:bg-accent/25 hover:text-foreground",
                        )}
                      >
                        <span
                          className={cn(
                            "flex size-5 shrink-0 items-center justify-center rounded-full border text-2xs tabular-nums",
                            isCurrent
                              ? "border-foreground bg-foreground text-background"
                              : isVisited
                                ? "border-success/60 bg-success/15 text-success-foreground"
                                : "border-border text-muted-foreground",
                          )}
                        >
                          {isVisited ? <CheckIcon className="size-3" aria-hidden /> : index + 1}
                        </span>
                        <span className="truncate">{stepLabels[candidateStep]}</span>
                      </button>
                    </li>
                  );
                })}
              </ol>
            </nav>

            <section aria-labelledby={headingId} className="flex flex-1 flex-col">
              {step === "welcome" ? (
                <div className="flex flex-1 flex-col justify-between gap-8">
                  <div className="space-y-6">
                    <div className="space-y-2">
                      <div className="inline-flex items-center gap-1.5 rounded-full border border-border/70 bg-card/50 px-2.5 py-1 text-2xs font-medium text-muted-foreground">
                        <SparklesIcon className="size-3" aria-hidden />
                        <span>{environmentLabel}</span>
                      </div>
                      <h1
                        id={headingId}
                        className="text-2xl font-semibold tracking-tight text-foreground"
                      >
                        <T>
                          Welcome to <Var>{APP_BASE_NAME}</Var>
                        </T>
                      </h1>
                      <p className="max-w-xl text-sm leading-relaxed text-muted-foreground">
                        <T>
                          <Var>{APP_BASE_NAME}</Var> is a local desktop workspace for coding with
                          ACP agents right on your machine. Run threads against your repositories,
                          review diffs, and manage agent approvals in one place.
                        </T>
                      </p>
                    </div>

                    <SettingsGroup className="divide-y divide-border/50">
                      <div className="flex items-start gap-3 px-4 py-3.5">
                        <span className="flex size-5 shrink-0 items-center justify-center rounded-full border border-border text-2xs font-medium text-muted-foreground">
                          1
                        </span>
                        <div className="min-w-0 space-y-0.5">
                          <p className="text-sm font-medium text-foreground">
                            <T>Connect an ACP agent</T>
                          </p>
                          <p className="text-xs text-muted-foreground">
                            <T>
                              Check install and sign-in status for Claude Code, Codex, Antigravity,
                              or OpenCode.
                            </T>
                          </p>
                        </div>
                      </div>
                      <div className="flex items-start gap-3 px-4 py-3.5">
                        <span className="flex size-5 shrink-0 items-center justify-center rounded-full border border-border text-2xs font-medium text-muted-foreground">
                          2
                        </span>
                        <div className="min-w-0 space-y-0.5">
                          <p className="text-sm font-medium text-foreground">
                            <T>Open a project folder</T>
                          </p>
                          <p className="text-xs text-muted-foreground">
                            <T>Pick a local directory so agents have repository context.</T>
                          </p>
                        </div>
                      </div>
                      <div className="flex items-start gap-3 px-4 py-3.5">
                        <span className="flex size-5 shrink-0 items-center justify-center rounded-full border border-border text-2xs font-medium text-muted-foreground">
                          3
                        </span>
                        <div className="min-w-0 space-y-0.5">
                          <p className="text-sm font-medium text-foreground">
                            <T>Start coding</T>
                          </p>
                          <p className="text-xs text-muted-foreground">
                            <T>Launch a thread and keep full control over edits and commands.</T>
                          </p>
                        </div>
                      </div>
                    </SettingsGroup>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border/60 pt-5">
                    <Button
                      variant="ghost-muted"
                      disabled={isFinishing}
                      onClick={() => void finishOnboarding()}
                    >
                      <T>Skip setup</T>
                    </Button>
                    <Button onClick={() => setStep(resolveNextWelcomeStep(step))}>
                      <T>Get started</T>
                      <ArrowRightIcon className="size-4" aria-hidden />
                    </Button>
                  </div>
                </div>
              ) : null}

              {step === "agents" ? (
                <div className="flex flex-1 flex-col justify-between gap-8">
                  <div className="space-y-5">
                    <div className="flex flex-wrap items-start justify-between gap-3">
                      <div className="space-y-1">
                        <h1
                          id={headingId}
                          className="text-xl font-semibold tracking-tight text-foreground"
                        >
                          <T>Set up your agents</T>
                        </h1>
                        <p className="text-sm text-muted-foreground">
                          <T>
                            Install an ACP agent and sign in so you can start threads right away.
                          </T>
                        </p>
                      </div>
                      <div className="flex items-center gap-2">
                        <Button
                          size="xs"
                          variant="ghost-muted"
                          disabled={isRefreshingProviders || !canRefreshProviders}
                          aria-busy={isRefreshingProviders}
                          onClick={refreshProviders}
                        >
                          <RefreshIcon refreshing={isRefreshingProviders} />
                          {isRefreshingProviders ? gt("Refreshing…") : gt("Refresh")}
                        </Button>
                        <Button
                          size="xs"
                          variant="outline"
                          render={<Link to="/settings/providers" search={{ environmentId }} />}
                        >
                          <SettingsIcon className="size-3.5" aria-hidden />
                          <T>Settings → Providers</T>
                        </Button>
                      </div>
                    </div>

                    {agentSummary.providers.length === 0 ? (
                      <SettingsGroup>
                        <p className="px-4 py-4 text-sm text-muted-foreground">
                          {agentSummary.checking
                            ? gt("Checking installed agents…")
                            : gt("No agents configured yet. Open Settings → Providers to add one.")}
                        </p>
                      </SettingsGroup>
                    ) : (
                      <div className="space-y-4">
                        {agentSummary.providers.map((provider) => {
                          const displayName = agentName(provider);
                          const statusKey = getProviderStatusKey(provider);
                          const summary = getProviderSummary(provider, messages);
                          const readiness = classifyWelcomeProvider(provider);
                          const showInstallRow = provider.setup?.canInstall === true;
                          const showAuthRow =
                            provider.setup?.canAuthenticate === true ||
                            (provider.driver === "acpRegistry" && provider.installed);

                          return (
                            <SettingsGroup key={provider.instanceId} className="@container/setup">
                              <div className="flex items-center justify-between gap-3 px-4 py-3">
                                <div className="flex min-w-0 items-center gap-3">
                                  <ProviderInstanceIcon
                                    driverKind={provider.driver}
                                    displayName={displayName}
                                    iconClassName="size-5"
                                  />
                                  <div className="min-w-0">
                                    <div className="flex items-center gap-2">
                                      <span className="truncate text-sm font-medium text-foreground">
                                        {displayName}
                                      </span>
                                      <span className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                                        <span
                                          className={cn(
                                            "size-1.5 shrink-0 rounded-full",
                                            PROVIDER_STATUS_STYLES[statusKey].dot,
                                          )}
                                          aria-hidden
                                        />
                                        <span>{summary.headline}</span>
                                      </span>
                                    </div>
                                    {summary.detail && !showInstallRow && !showAuthRow ? (
                                      <p className="mt-0.5 text-xs text-muted-foreground">
                                        {summary.detail}
                                      </p>
                                    ) : null}
                                  </div>
                                </div>
                                <div className="shrink-0">
                                  {readiness === "disabled" ? (
                                    <Button
                                      size="xs"
                                      variant="outline"
                                      disabled={!canManageProviders || serverConfig === null}
                                      onClick={() => void enableProvider(provider)}
                                    >
                                      <T>Enable</T>
                                    </Button>
                                  ) : readiness === "ready" ? (
                                    <span className="inline-flex items-center gap-1 text-xs font-medium text-success-foreground">
                                      <CheckIcon className="size-3.5" aria-hidden />
                                      <T context="agent status">Ready</T>
                                    </span>
                                  ) : null}
                                </div>
                              </div>
                              {showInstallRow ? (
                                <ManagedProviderInstallRow
                                  key={`${environmentId}:${provider.instanceId}:install`}
                                  environmentId={environmentId}
                                  environmentLabel={environmentLabel}
                                  instanceId={provider.instanceId}
                                  provider={provider}
                                  readOnly={!canManageProviders}
                                />
                              ) : null}
                              {showAuthRow ? (
                                <ProviderAuthenticationSection
                                  key={`${environmentId}:${provider.instanceId}:auth`}
                                  environmentId={environmentId}
                                  environmentLabel={environmentLabel}
                                  instanceId={provider.instanceId}
                                  provider={provider}
                                  readOnly={!canManageProviders}
                                />
                              ) : null}
                            </SettingsGroup>
                          );
                        })}
                      </div>
                    )}
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border/60 pt-5">
                    <Button
                      variant="outline"
                      onClick={() => setStep(resolvePreviousWelcomeStep(step))}
                    >
                      <ArrowLeftIcon className="size-4" aria-hidden />
                      <T>Back</T>
                    </Button>
                    <div className="flex items-center gap-3">
                      {agentSummary.readyCount === 0 ? (
                        <span className="text-xs text-muted-foreground">
                          <T>You can also finish agent setup later in Settings.</T>
                        </span>
                      ) : null}
                      <Button onClick={() => setStep(resolveNextWelcomeStep(step))}>
                        <T>Continue</T>
                        <ArrowRightIcon className="size-4" aria-hidden />
                      </Button>
                    </div>
                  </div>
                </div>
              ) : null}

              {step === "project" ? (
                <div className="flex flex-1 flex-col justify-between gap-8">
                  <div className="space-y-5">
                    <div className="space-y-1">
                      <h1
                        id={headingId}
                        className="text-xl font-semibold tracking-tight text-foreground"
                      >
                        <T>Open a project folder</T>
                      </h1>
                      <p className="text-sm text-muted-foreground">
                        <T>
                          Choose a folder on your computer to add as a project in{" "}
                          <Var>{APP_BASE_NAME}</Var>.
                        </T>
                      </p>
                    </div>

                    <SettingsGroup>
                      <div className="flex flex-wrap items-center justify-between gap-4 px-4 py-4">
                        <div className="flex min-w-0 items-center gap-3">
                          <span className="flex size-9 shrink-0 items-center justify-center rounded-lg border border-border/70 bg-muted/40 text-foreground">
                            <FolderPlusIcon className="size-4" aria-hidden />
                          </span>
                          <div className="min-w-0 space-y-0.5">
                            <p className="text-sm font-medium text-foreground">
                              {projects.length > 0
                                ? gt(
                                    "{count, plural, one {{count} project added} other {{count} projects added}}",
                                    { count: projects.length },
                                  )
                                : gt("No project folder opened yet")}
                            </p>
                            <p className="text-xs text-muted-foreground">
                              <T>
                                Selecting a folder opens it in the sidebar so you can start threads
                                there.
                              </T>
                            </p>
                          </div>
                        </div>
                        <Button
                          size="sm"
                          onClick={() => openCommandPalette({ open: "add-project" })}
                        >
                          <FolderPlusIcon className="size-4" aria-hidden />
                          {projects.length > 0 ? gt("Add another project") : gt("Add project")}
                        </Button>
                      </div>
                      {projects.length > 0 ? (
                        <ul className="divide-y divide-border/50 px-4 py-1">
                          {projects.map((project) => (
                            <li
                              key={project.id}
                              className="flex items-center justify-between gap-3 py-2.5 text-sm"
                            >
                              <span className="truncate font-medium text-foreground">
                                {project.title}
                              </span>
                              <span className="truncate font-mono text-xs text-muted-foreground">
                                {project.workspaceRoot}
                              </span>
                            </li>
                          ))}
                        </ul>
                      ) : null}
                    </SettingsGroup>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border/60 pt-5">
                    <Button
                      variant="outline"
                      onClick={() => setStep(resolvePreviousWelcomeStep(step))}
                    >
                      <ArrowLeftIcon className="size-4" aria-hidden />
                      <T>Back</T>
                    </Button>
                    <Button onClick={() => setStep(resolveNextWelcomeStep(step))}>
                      {projects.length > 0 ? gt("Continue") : gt("Skip for now")}
                      <ArrowRightIcon className="size-4" aria-hidden />
                    </Button>
                  </div>
                </div>
              ) : null}

              {step === "finish" ? (
                <div className="flex flex-1 flex-col justify-between gap-8">
                  <div className="space-y-5">
                    <div className="space-y-1">
                      <h1
                        id={headingId}
                        className="text-xl font-semibold tracking-tight text-foreground"
                      >
                        <T>Ready to start</T>
                      </h1>
                      <p className="text-sm text-muted-foreground">
                        <T>
                          You can adjust agents, open more projects, or revisit this guide anytime
                          from Settings.
                        </T>
                      </p>
                    </div>

                    <SettingsGroup className="divide-y divide-border/50">
                      <div className="flex items-center justify-between gap-3 px-4 py-3.5">
                        <div className="min-w-0 space-y-0.5">
                          <p className="text-sm font-medium text-foreground">
                            <T>Agents</T>
                          </p>
                          <p className="text-xs text-muted-foreground">
                            {agentSummary.readyCount > 0
                              ? gt(
                                  "{count, plural, one {{count} agent ready} other {{count} agents ready}}",
                                  { count: agentSummary.readyCount },
                                )
                              : gt("No agents ready yet — configure one in Settings → Providers.")}
                          </p>
                        </div>
                        <Button size="xs" variant="ghost-muted" onClick={() => setStep("agents")}>
                          <T>Review</T>
                        </Button>
                      </div>
                      <div className="flex items-center justify-between gap-3 px-4 py-3.5">
                        <div className="min-w-0 space-y-0.5">
                          <p className="text-sm font-medium text-foreground">
                            <T>Projects</T>
                          </p>
                          <p className="text-xs text-muted-foreground">
                            {projects.length > 0
                              ? gt(
                                  "{count, plural, one {{count} project folder added} other {{count} project folders added}}",
                                  { count: projects.length },
                                )
                              : gt("No project added yet — open one from the sidebar anytime.")}
                          </p>
                        </div>
                        <Button size="xs" variant="ghost-muted" onClick={() => setStep("project")}>
                          <T>Review</T>
                        </Button>
                      </div>
                    </SettingsGroup>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border/60 pt-5">
                    <Button
                      variant="outline"
                      disabled={isFinishing}
                      onClick={() => setStep(resolvePreviousWelcomeStep(step))}
                    >
                      <ArrowLeftIcon className="size-4" aria-hidden />
                      <T>Back</T>
                    </Button>
                    <Button
                      disabled={isFinishing}
                      onClick={() => void finishOnboarding(landingProjectRef)}
                    >
                      {isFinishing
                        ? gt("Finishing…")
                        : gt("Start using {app}", { app: APP_BASE_NAME })}
                    </Button>
                  </div>
                </div>
              ) : null}
            </section>
          </div>
        </div>
      </div>
    </SidebarInset>
  );
}
