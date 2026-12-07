import { Dialog as DialogPrimitive } from "@base-ui/react/dialog";
import { useAtomValue } from "@effect/atom-react";
import { scopeProjectRef } from "@t3tools/client-runtime/environment";
import {
  findProjectByPath,
  inferProjectTitleFromPath,
} from "@t3tools/client-runtime/state/projects";
import { resolveProviderInstanceDisplayName as agentName } from "@t3tools/client-runtime/state/provider-instance-display";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@t3tools/client-runtime/state/runtime";
import {
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthProvidersManageScope,
  isManagedDriverAllowed,
  type EnvironmentId,
  type ScopedProjectRef,
  type ServerProvider,
} from "@t3tools/contracts";
import { Link } from "@tanstack/react-router";
import { T, useGT, useMessages, Var } from "gt-react";
import {
  ArrowLeftIcon,
  ArrowRightIcon,
  BotIcon,
  CheckCircle2Icon,
  CheckIcon,
  FolderOpenIcon,
  FolderPlusIcon,
  LockIcon,
  SettingsIcon,
  ShieldCheckIcon,
  SparklesIcon,
  XIcon,
} from "lucide-react";
import { useEffect, useId, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";

import { APP_BASE_NAME } from "../../branding";
import { trackTelemetryEvent, useTelemetryStatus } from "../../client/telemetryClient";
import { openCommandPalette } from "../../commandPaletteBus";
import { useNewThreadHandler } from "../../hooks/useHandleNewThread";
import { usePersistEnvironmentProviderInstanceMutation } from "../../hooks/useSettings";
import { cn, newProjectId } from "../../lib/utils";
import { ensureLocalApi } from "../../localApi";
import { completeOnboarding } from "../../onboarding/firstRun";
import {
  closeOnboardingModal,
  useOnboardingModalState,
} from "../../onboarding/onboardingModalStore";
import { useProjects } from "../../state/entities";
import { useEnvironments, usePrimaryEnvironmentId } from "../../state/environments";
import { localEnvironmentIdAtom } from "../../state/primaryEnvironment";
import { projectEnvironment } from "../../state/projects";
import { providersIgnoringCheckedAtAtom, serverEnvironment } from "../../state/server";
import { readEnvironmentScope, useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { T3AppIcon } from "../T3AppIcon";
import { ProviderInstanceIcon } from "../chat/ProviderInstanceIcon";
import { ManagedProviderInstallRow } from "../settings/ManagedProviderInstallRow";
import { ProviderAuthenticationSection } from "../settings/ProviderAuthenticationSection";
import {
  getProviderStatusKey,
  getProviderSummary,
  PROVIDER_STATUS_STYLES,
} from "../settings/providerStatus";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogBackdrop,
  DialogDescription,
  DialogFooter,
  DialogPortal,
  DialogTitle,
  DialogViewport,
  renderRetainedPopup,
  useDialogActionInitialFocus,
} from "../ui/dialog";
import { DIALOG_POPUP_CLASS } from "../ui/dialog-styles";
import { RefreshIcon } from "../ui/refresh-icon";
import { ScrollArea } from "../ui/scroll-area";
import { toastManager } from "../ui/toast";
import {
  classifyTelemetryOverride,
  getOnboardingProgressPercent,
  getOnboardingStepIndex,
  isTelemetryLockedByEnvironment,
  ONBOARDING_STEPS,
  resolveNextOnboardingStep,
  resolveOnboardingDirection,
  resolvePreviousOnboardingStep,
  type OnboardingModalMode,
  type OnboardingStep,
  type OnboardingStepDirection,
} from "./onboardingModal.logic";
import { classifyWelcomeProvider, summarizeWelcomeProviders } from "./welcomeSetup.logic";

export interface OnboardingModalProps {
  readonly open: boolean;
  readonly mode: OnboardingModalMode;
  readonly initialStep?: OnboardingStep;
  readonly environmentId: EnvironmentId;
  readonly onClose: () => void;
  readonly onCompleted?: (landingProjectRef?: ScopedProjectRef) => void | Promise<void>;
}

/**
 * Animated floating onboarding popup shown on first launch (or replayed from Settings → About).
 * Walks users through only the essentials—welcome, ready agents, opening a project folder,
 * and an explicit strict opt-in choice for anonymous telemetry.
 */
export function OnboardingModal({
  open,
  mode,
  initialStep = "welcome",
  environmentId,
  onClose,
  onCompleted,
}: OnboardingModalProps) {
  const gt = useGT();
  const messages = useMessages();
  const titleId = useId();
  const { popupRef, initialFocus } = useDialogActionInitialFocus();

  const [step, setStep] = useState<OnboardingStep>(initialStep);
  const [direction, setDirection] = useState<OnboardingStepDirection>("forward");
  const [maxVisitedIndex, setMaxVisitedIndex] = useState(() => getOnboardingStepIndex(initialStep));
  const [isFinishing, setIsFinishing] = useState(false);
  const [isRefreshingProviders, setIsRefreshingProviders] = useState(false);
  const [isAddingProject, setIsAddingProject] = useState(false);

  const finishingRef = useRef(false);
  const refreshingRef = useRef(false);
  const trackedStartRef = useRef(false);
  const lastTrackedStepRef = useRef<string | null>(null);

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
  const createProject = useAtomCommand(projectEnvironment.create, { reportFailure: false });

  const {
    status: telemetryStatus,
    loading: telemetryLoading,
    setConsent: setTelemetryConsentChoice,
  } = useTelemetryStatus();

  const telemetryClassification = classifyTelemetryOverride(telemetryStatus);
  const telemetryLockedByEnv = isTelemetryLockedByEnvironment(telemetryStatus);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- refreshes provider status once when the onboarding modal opens
  useEffect(() => {
    if (!open) return;
    void refreshServerProviders({ environmentId, input: {} });
  }, [environmentId, open, refreshServerProviders]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- emits allowlisted onboarding start and step-view telemetry markers (dropped by daemon unless opted in)
  useEffect(() => {
    if (!open) return;
    if (!trackedStartRef.current) {
      trackedStartRef.current = true;
      trackTelemetryEvent({
        event: "onboarding_started",
        step,
        mode,
      });
    }
    const trackingKey = `${mode}:${step}`;
    if (lastTrackedStepRef.current !== trackingKey) {
      lastTrackedStepRef.current = trackingKey;
      trackTelemetryEvent({
        event: "onboarding_step_viewed",
        step,
        mode,
      });
    }
  }, [mode, open, step]);

  const navigateStep = (nextStep: OnboardingStep) => {
    if (nextStep === step || isFinishing) return;
    setDirection(resolveOnboardingDirection(step, nextStep));
    setStep(nextStep);
    setMaxVisitedIndex((current) => Math.max(current, getOnboardingStepIndex(nextStep)));
  };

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

  const localEnvironmentId = useAtomValue(localEnvironmentIdAtom);
  const handleOpenProjectFolder = () => {
    if (isAddingProject || isFinishing) return;

    const hasDesktopBridge =
      typeof window !== "undefined" &&
      Boolean((window as { desktopBridge?: unknown }).desktopBridge);
    const isLocalTarget = localEnvironmentId !== null && environmentId === localEnvironmentId;
    if (!hasDesktopBridge || !isLocalTarget) {
      openCommandPalette({ open: "add-project" });
      return;
    }

    setIsAddingProject(true);
    void (async () => {
      const pickedPath = await ensureLocalApi().dialogs.pickFolder({
        targetEnvironmentId: environmentId,
      });
      if (!pickedPath) return;

      const existing = findProjectByPath(projects, pickedPath);
      if (existing) {
        toastManager.add({
          type: "info",
          title: gt("Project already added"),
          description: existing.title,
        });
        return;
      }

      if (!readEnvironmentScope(environmentId, AuthOrchestrationOperateScope)) {
        toastManager.add({
          type: "error",
          title: gt("Cannot add project"),
          description: gt("This connection cannot add projects."),
        });
        return;
      }

      const result = await createProject({
        environmentId,
        input: {
          projectId: newProjectId(),
          title: inferProjectTitleFromPath(pickedPath),
          workspaceRoot: pickedPath,
          createWorkspaceRootIfMissing: true,
          defaultModelSelection: null,
        },
      });
      if (result._tag === "Failure") {
        if (!isAtomCommandInterrupted(result)) {
          const cause = squashAtomCommandFailure(result);
          toastManager.add({
            type: "error",
            title: gt("Could not add project"),
            ...(cause instanceof Error ? { description: cause.message } : {}),
          });
        }
      }
    })()
      .catch(() => {
        toastManager.add({
          type: "error",
          title: gt("Could not open project folder"),
        });
      })
      .finally(() => {
        setIsAddingProject(false);
      });
  };

  const firstProject = projects[0];
  const landingProjectRef = firstProject
    ? scopeProjectRef(firstProject.environmentId, firstProject.id)
    : undefined;

  const handleSkip = async () => {
    if (finishingRef.current) return;
    if (mode === "replay") {
      onClose();
      return;
    }

    finishingRef.current = true;
    setIsFinishing(true);
    try {
      trackTelemetryEvent({
        event: "onboarding_skipped",
        step,
        mode,
      });
      await completeOnboarding();
      onClose();
      await onCompleted?.(landingProjectRef);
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

  const handleCompleteWithTelemetry = async (choice: "opted_in" | "opted_out" | null) => {
    if (finishingRef.current) return;
    finishingRef.current = true;
    setIsFinishing(true);
    try {
      if (choice !== null && !telemetryLockedByEnv) {
        const updated = await setTelemetryConsentChoice(choice);
        if (updated === null) {
          finishingRef.current = false;
          setIsFinishing(false);
          toastManager.add({
            type: "error",
            title: gt("Could not save setup"),
            description: gt("Your preferences could not be saved. Try again."),
          });
          return;
        }
      }
      if (mode === "first_run") {
        await completeOnboarding();
      }
      trackTelemetryEvent({
        event: "onboarding_completed",
        step: "telemetry",
        mode,
      });
      onClose();
      if (mode === "first_run") {
        await onCompleted?.(landingProjectRef);
      }
    } catch {
      finishingRef.current = false;
      setIsFinishing(false);
      toastManager.add({
        type: "error",
        title: gt("Could not save setup"),
        description: gt("Your preferences could not be saved. Try again."),
      });
    }
  };

  const currentStepIndex = getOnboardingStepIndex(step);
  const progressPercent = getOnboardingProgressPercent(step);
  const stepMotionClass =
    direction === "forward" ? "kc-onboarding-step-forward" : "kc-onboarding-step-backward";

  const stepLabels: Record<OnboardingStep, string> = {
    welcome: gt("Essentials"),
    agents: gt("Agents"),
    project: gt("Project"),
    telemetry: gt("Telemetry"),
  };

  const handlePopupKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented || event.isComposing || isFinishing) return;
    const target = event.target;
    if (
      target instanceof HTMLElement &&
      target.closest('input, textarea, select, button, a, [contenteditable="true"]') !== null
    ) {
      return;
    }
    if (event.key === "ArrowLeft" && currentStepIndex > 0) {
      event.preventDefault();
      navigateStep(resolvePreviousOnboardingStep(step));
    } else if (event.key === "ArrowRight" && currentStepIndex < ONBOARDING_STEPS.length - 1) {
      event.preventDefault();
      navigateStep(resolveNextOnboardingStep(step));
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen && !isFinishing) {
          void handleSkip();
        }
      }}
    >
      <DialogPortal>
        <DialogBackdrop className="kc-onboarding-backdrop" />
        <DialogViewport>
          <DialogPrimitive.Popup
            ref={popupRef}
            initialFocus={initialFocus}
            render={renderRetainedPopup}
            aria-labelledby={titleId}
            onKeyDown={handlePopupKeyDown}
            data-slot="dialog-popup"
            className={cn(
              DIALOG_POPUP_CLASS,
              "kc-onboarding-card row-start-2 max-h-[min(88dvh,42rem)] w-full max-w-[540px] overflow-hidden text-popover-foreground",
            )}
          >
            {/* Subtle top accent gradient inside the glass popup */}
            <div
              aria-hidden
              className="pointer-events-none absolute inset-x-0 top-0 h-28 bg-[radial-gradient(ellipse_at_top,color-mix(in_srgb,var(--color-primary)_14%,transparent),transparent_72%)]"
            />

            {/* Header: step progress bar & close */}
            <div className="relative z-10 flex flex-col gap-3 border-b border-border/60 px-6 pt-5 pb-4">
              <div className="flex items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  <Badge size="sm" variant="secondary" className="gap-1 font-medium">
                    <SparklesIcon className="size-3" aria-hidden />
                    <span>{environmentLabel}</span>
                  </Badge>
                  <span className="text-xs text-muted-foreground tabular-nums">
                    {gt("Step {current} of {total}", {
                      current: currentStepIndex + 1,
                      total: ONBOARDING_STEPS.length,
                    })}
                  </span>
                </div>
                <Button
                  type="button"
                  size="icon-xs"
                  variant="ghost-muted"
                  disabled={isFinishing}
                  aria-label={gt("Close onboarding")}
                  onClick={() => void handleSkip()}
                >
                  <XIcon className="size-3.5" />
                </Button>
              </div>

              <div className="h-1 w-full overflow-hidden rounded-full bg-border/60" aria-hidden>
                <div
                  className="h-full rounded-full bg-primary transition-[width] duration-300 ease-out"
                  style={{ width: `${progressPercent}%` }}
                />
              </div>

              <nav aria-label={gt("Onboarding steps")}>
                <ol className="grid grid-cols-4 gap-1.5">
                  {ONBOARDING_STEPS.map((candidateStep, index) => {
                    const isCurrent = candidateStep === step;
                    const isCompleted = index < currentStepIndex;
                    const isReachable = index <= maxVisitedIndex;
                    return (
                      <li key={candidateStep}>
                        <button
                          type="button"
                          disabled={!isReachable || isFinishing}
                          aria-current={isCurrent ? "step" : undefined}
                          onClick={() => navigateStep(candidateStep)}
                          className={cn(
                            "flex w-full items-center gap-1.5 rounded-md px-2 py-1 text-left text-2xs font-medium transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring",
                            isReachable ? "cursor-pointer" : "cursor-default opacity-55",
                            isCurrent
                              ? "bg-accent/80 text-foreground"
                              : isCompleted
                                ? "text-foreground/80 hover:bg-accent/40"
                                : "text-muted-foreground hover:bg-accent/25",
                          )}
                        >
                          <span
                            className={cn(
                              "flex size-4 shrink-0 items-center justify-center rounded-full border text-3xs tabular-nums transition-colors",
                              isCurrent
                                ? "border-primary bg-primary text-primary-foreground"
                                : isCompleted
                                  ? "border-success/60 bg-success/15 text-success-foreground"
                                  : "border-border text-muted-foreground",
                            )}
                          >
                            {isCompleted ? (
                              <CheckIcon className="size-2.5" aria-hidden />
                            ) : (
                              index + 1
                            )}
                          </span>
                          <span className="truncate">{stepLabels[candidateStep]}</span>
                        </button>
                      </li>
                    );
                  })}
                </ol>
              </nav>
            </div>

            {/* Scrollable step content */}
            <ScrollArea scrollFade className="min-h-0 flex-1">
              <div key={step} className={cn("px-6 py-5", stepMotionClass)}>
                {step === "welcome" ? (
                  <div className="space-y-5">
                    <div className="flex flex-col items-center text-center">
                      <div className="relative mb-3 flex size-14 items-center justify-center">
                        <div
                          aria-hidden
                          className="kc-onboarding-glow absolute inset-0 rounded-2xl bg-primary/20 blur-md"
                        />
                        <T3AppIcon className="relative size-12 rounded-2xl border border-border/70 shadow-sm" />
                      </div>
                      <DialogTitle id={titleId} className="text-xl font-semibold tracking-tight">
                        <T>
                          Welcome to <Var>{APP_BASE_NAME}</Var>
                        </T>
                      </DialogTitle>
                      <DialogDescription className="mt-1.5 max-w-md text-sm leading-relaxed">
                        <T>
                          We'll only show you the essentials so you can start coding with your local
                          agents in under a minute.
                        </T>
                      </DialogDescription>
                    </div>

                    <div className="space-y-2.5">
                      <div
                        style={{ "--stagger-index": 0 } as CSSProperties}
                        className="kc-onboarding-stagger flex items-start gap-3 rounded-xl border border-border/70 bg-background/55 px-3.5 py-3"
                      >
                        <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-lg border border-border/70 bg-muted/40 text-foreground">
                          <BotIcon className="size-3.5" aria-hidden />
                        </span>
                        <div className="min-w-0 space-y-0.5">
                          <p className="text-sm font-medium text-foreground">
                            <T>Connect an agent</T>
                          </p>
                          <p className="text-xs text-muted-foreground">
                            <T>
                              Check install and sign-in status for Claude Code, Codex, Antigravity,
                              or OpenCode.
                            </T>
                          </p>
                        </div>
                      </div>

                      <div
                        style={{ "--stagger-index": 1 } as CSSProperties}
                        className="kc-onboarding-stagger flex items-start gap-3 rounded-xl border border-border/70 bg-background/55 px-3.5 py-3"
                      >
                        <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-lg border border-border/70 bg-muted/40 text-foreground">
                          <FolderOpenIcon className="size-3.5" aria-hidden />
                        </span>
                        <div className="min-w-0 space-y-0.5">
                          <p className="text-sm font-medium text-foreground">
                            <T>Open a project folder</T>
                          </p>
                          <p className="text-xs text-muted-foreground">
                            <T>Pick a local repository or skip and add one later.</T>
                          </p>
                        </div>
                      </div>

                      <div
                        style={{ "--stagger-index": 2 } as CSSProperties}
                        className="kc-onboarding-stagger flex items-start gap-3 rounded-xl border border-border/70 bg-background/55 px-3.5 py-3"
                      >
                        <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-lg border border-border/70 bg-muted/40 text-foreground">
                          <ShieldCheckIcon className="size-3.5" aria-hidden />
                        </span>
                        <div className="min-w-0 space-y-0.5">
                          <p className="text-sm font-medium text-foreground">
                            <T>Your telemetry choice</T>
                          </p>
                          <p className="text-xs text-muted-foreground">
                            <T>
                              Choose whether to share anonymous usage stats—strictly off unless you
                              opt in.
                            </T>
                          </p>
                        </div>
                      </div>
                    </div>
                  </div>
                ) : null}

                {step === "agents" ? (
                  <div className="space-y-4">
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <div className="space-y-1">
                        <DialogTitle id={titleId} className="text-lg font-semibold tracking-tight">
                          <T>Set up your agents</T>
                        </DialogTitle>
                        <DialogDescription className="text-xs leading-relaxed">
                          <T>
                            Check which local agents are ready, or continue and configure anytime in
                            Settings.
                          </T>
                        </DialogDescription>
                      </div>
                      <div className="flex items-center gap-1.5">
                        <Button
                          type="button"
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
                          onClick={onClose}
                          render={<Link to="/settings/providers" search={{ environmentId }} />}
                        >
                          <SettingsIcon className="size-3" aria-hidden />
                          <T>Providers</T>
                        </Button>
                      </div>
                    </div>

                    {agentSummary.providers.length === 0 ? (
                      <div className="rounded-xl border border-border/70 bg-background/50 px-4 py-5 text-center text-xs text-muted-foreground">
                        {agentSummary.checking
                          ? gt("Checking installed agents…")
                          : gt("No agents configured yet. Open Settings → Providers to add one.")}
                      </div>
                    ) : (
                      <div className="space-y-2.5">
                        {agentSummary.providers.map((provider, index) => {
                          const displayName = agentName(provider);
                          const statusKey = getProviderStatusKey(provider);
                          const summary = getProviderSummary(provider, messages);
                          const readiness = classifyWelcomeProvider(provider);
                          const showInstallRow = provider.setup?.canInstall === true;
                          const showAuthRow =
                            provider.setup?.canAuthenticate === true ||
                            (provider.driver === "acpRegistry" && provider.installed);

                          return (
                            <div
                              key={provider.instanceId}
                              style={{ "--stagger-index": Math.min(index, 5) } as CSSProperties}
                              className="kc-onboarding-stagger @container/setup overflow-hidden rounded-xl border border-border/70 bg-background/55"
                            >
                              <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                                <div className="flex min-w-0 items-center gap-2.5">
                                  <ProviderInstanceIcon
                                    driverKind={provider.driver}
                                    displayName={displayName}
                                    iconClassName="size-4.5"
                                  />
                                  <div className="min-w-0">
                                    <div className="flex items-center gap-2">
                                      <span className="truncate text-sm font-medium text-foreground">
                                        {displayName}
                                      </span>
                                      <span className="inline-flex items-center gap-1.5 text-2xs text-muted-foreground">
                                        <span
                                          className={cn(
                                            "size-1.5 shrink-0 rounded-full",
                                            PROVIDER_STATUS_STYLES[statusKey].dot,
                                          )}
                                          aria-hidden
                                        />
                                        <span className="truncate">{summary.headline}</span>
                                      </span>
                                    </div>
                                    {summary.detail && !showInstallRow && !showAuthRow ? (
                                      <p className="mt-0.5 truncate text-2xs text-muted-foreground">
                                        {summary.detail}
                                      </p>
                                    ) : null}
                                  </div>
                                </div>
                                <div className="shrink-0">
                                  {readiness === "disabled" ? (
                                    <Button
                                      type="button"
                                      size="xs"
                                      variant="outline"
                                      disabled={!canManageProviders || serverConfig === null}
                                      onClick={() => void enableProvider(provider)}
                                    >
                                      <T>Enable</T>
                                    </Button>
                                  ) : readiness === "ready" ? (
                                    <span className="kc-onboarding-check-pop inline-flex items-center gap-1 rounded-full bg-success/12 px-2 py-0.5 text-2xs font-medium text-success-foreground">
                                      <CheckIcon className="size-3" aria-hidden />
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
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
                ) : null}

                {step === "project" ? (
                  <div className="space-y-4">
                    <div className="space-y-1">
                      <DialogTitle id={titleId} className="text-lg font-semibold tracking-tight">
                        <T>Open a project folder</T>
                      </DialogTitle>
                      <DialogDescription className="text-xs leading-relaxed">
                        <T>
                          Pick a repository or folder on your computer so you can start your first
                          thread right away.
                        </T>
                      </DialogDescription>
                    </div>

                    <div className="kc-onboarding-stagger rounded-xl border border-dashed border-border/80 bg-background/50 p-4">
                      <div className="flex flex-wrap items-center justify-between gap-3">
                        <div className="flex min-w-0 items-center gap-3">
                          <span className="flex size-10 shrink-0 items-center justify-center rounded-xl border border-border/70 bg-muted/45 text-foreground">
                            <FolderPlusIcon className="size-4.5" aria-hidden />
                          </span>
                          <div className="min-w-0 space-y-0.5">
                            <p className="text-sm font-medium text-foreground">
                              {projects.length > 0
                                ? gt(
                                    "{count, plural, one {{count} project ready} other {{count} projects ready}}",
                                    { count: projects.length },
                                  )
                                : gt("No project folder added yet")}
                            </p>
                            <p className="text-xs text-muted-foreground">
                              <T>You can also add or switch projects anytime from the sidebar.</T>
                            </p>
                          </div>
                        </div>
                        <Button
                          type="button"
                          size="sm"
                          disabled={isAddingProject}
                          onClick={() => void handleOpenProjectFolder()}
                        >
                          <FolderPlusIcon className="size-4" aria-hidden />
                          {isAddingProject
                            ? gt("Opening…")
                            : projects.length > 0
                              ? gt("Add another folder")
                              : gt("Open a project folder")}
                        </Button>
                      </div>

                      {projects.length > 0 ? (
                        <ul className="mt-3.5 divide-y divide-border/50 rounded-lg border border-border/60 bg-background/70 px-3">
                          {projects.map((project) => (
                            <li
                              key={project.id}
                              className="kc-onboarding-check-pop flex items-center justify-between gap-3 py-2 text-xs"
                            >
                              <span className="flex min-w-0 items-center gap-2 font-medium text-foreground">
                                <CheckCircle2Icon
                                  className="size-3.5 shrink-0 text-success-foreground"
                                  aria-hidden
                                />
                                <span className="truncate">{project.title}</span>
                              </span>
                              <span className="max-w-[55%] truncate font-mono text-2xs text-muted-foreground">
                                {project.workspaceRoot}
                              </span>
                            </li>
                          ))}
                        </ul>
                      ) : null}
                    </div>
                  </div>
                ) : null}

                {step === "telemetry" ? (
                  <div className="space-y-4">
                    <div className="space-y-1.5">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <DialogTitle id={titleId} className="text-lg font-semibold tracking-tight">
                          <T>
                            Help improve <Var>{APP_BASE_NAME}</Var>?
                          </T>
                        </DialogTitle>
                        {telemetryLockedByEnv ? (
                          <Badge size="sm" variant="secondary" className="gap-1">
                            <LockIcon className="size-3" aria-hidden />
                            {telemetryClassification === "env_do_not_track"
                              ? gt("Disabled via DO_NOT_TRACK")
                              : telemetryClassification === "ci_environment"
                                ? gt("Disabled in CI")
                                : gt("Disabled via env var")}
                          </Badge>
                        ) : mode === "replay" && telemetryStatus !== null ? (
                          <Badge
                            size="sm"
                            variant={
                              telemetryStatus.consent === "opted_in" ? "success" : "secondary"
                            }
                          >
                            {telemetryStatus.consent === "opted_in"
                              ? gt("Currently opted in")
                              : gt("Currently off")}
                          </Badge>
                        ) : null}
                      </div>
                      <DialogDescription className="text-xs leading-relaxed">
                        {telemetryLockedByEnv ? (
                          <T>
                            Your environment already disables telemetry, so nothing will be sent.
                            You can review what's normally collected below.
                          </T>
                        ) : (
                          <T>
                            Anonymous product telemetry is strictly off by default. Choose whether
                            to share lightweight usage counts so we know which agents and features
                            to focus on.
                          </T>
                        )}
                      </DialogDescription>
                    </div>

                    <div className="grid gap-3 text-xs sm:grid-cols-2">
                      <div
                        style={{ "--stagger-index": 0 } as CSSProperties}
                        className="kc-onboarding-stagger space-y-2 rounded-xl border border-border/70 bg-background/55 p-3.5"
                      >
                        <p className="flex items-center gap-1.5 font-medium text-foreground">
                          <CheckIcon className="size-3.5 text-success-foreground" aria-hidden />
                          <T>Shared if you opt in</T>
                        </p>
                        <ul className="space-y-1.5 text-muted-foreground">
                          <li>
                            <T>• App version, OS, and CPU architecture</T>
                          </li>
                          <li>
                            <T>• Agent & model name, turn outcome, duration, and token totals</T>
                          </li>
                          <li>
                            <T>• High-level feature usage (git, previews, terminals)</T>
                          </li>
                          <li>
                            <T>• A random SHA-256 install ID (never tied to an account)</T>
                          </li>
                        </ul>
                      </div>

                      <div
                        style={{ "--stagger-index": 1 } as CSSProperties}
                        className="kc-onboarding-stagger space-y-2 rounded-xl border border-border/70 bg-background/55 p-3.5"
                      >
                        <p className="flex items-center gap-1.5 font-medium text-foreground">
                          <ShieldCheckIcon className="size-3.5 text-foreground/80" aria-hidden />
                          <T>Never collected</T>
                        </p>
                        <ul className="space-y-1.5 text-muted-foreground">
                          <li>
                            <T>• Prompts, replies, code, diffs, or terminal output</T>
                          </li>
                          <li>
                            <T>• File paths, repo or branch names, or custom agent commands</T>
                          </li>
                          <li>
                            <T>• Secrets, tokens, or raw error messages</T>
                          </li>
                          <li>
                            <T>• Anything when off, opted out, or DO_NOT_TRACK=1</T>
                          </li>
                        </ul>
                      </div>
                    </div>

                    <p className="text-2xs text-muted-foreground">
                      <T>You can change this anytime in Settings → About → Privacy & Telemetry.</T>
                    </p>
                  </div>
                ) : null}
              </div>
            </ScrollArea>

            {/* Footer */}
            <DialogFooter
              variant="default"
              className="relative z-10 flex-col-reverse gap-2 bg-muted/45 px-6 py-4 sm:flex-row sm:items-center sm:justify-between"
            >
              {step === "welcome" ? (
                <>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost-muted"
                    disabled={isFinishing}
                    onClick={() => void handleSkip()}
                  >
                    {mode === "replay" ? gt("Close") : gt("Skip for now")}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    data-slot="dialog-action"
                    disabled={isFinishing}
                    onClick={() => navigateStep("agents")}
                  >
                    <T>Get started</T>
                    <ArrowRightIcon className="size-3.5" aria-hidden />
                  </Button>
                </>
              ) : null}

              {step === "agents" ? (
                <>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={isFinishing}
                    onClick={() => navigateStep("welcome")}
                  >
                    <ArrowLeftIcon className="size-3.5" aria-hidden />
                    <T>Back</T>
                  </Button>
                  <div className="flex flex-wrap items-center justify-end gap-3">
                    {agentSummary.readyCount === 0 ? (
                      <span className="text-2xs text-muted-foreground">
                        <T>You can finish agent setup later.</T>
                      </span>
                    ) : null}
                    <Button
                      type="button"
                      size="sm"
                      data-slot="dialog-action"
                      disabled={isFinishing}
                      onClick={() => navigateStep("project")}
                    >
                      <T>Continue</T>
                      <ArrowRightIcon className="size-3.5" aria-hidden />
                    </Button>
                  </div>
                </>
              ) : null}

              {step === "project" ? (
                <>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={isFinishing}
                    onClick={() => navigateStep("agents")}
                  >
                    <ArrowLeftIcon className="size-3.5" aria-hidden />
                    <T>Back</T>
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    data-slot="dialog-action"
                    disabled={isFinishing}
                    onClick={() => navigateStep("telemetry")}
                  >
                    {projects.length > 0 ? gt("Continue") : gt("Skip for now")}
                    <ArrowRightIcon className="size-3.5" aria-hidden />
                  </Button>
                </>
              ) : null}

              {step === "telemetry" ? (
                <>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={isFinishing}
                    onClick={() => navigateStep("project")}
                  >
                    <ArrowLeftIcon className="size-3.5" aria-hidden />
                    <T>Back</T>
                  </Button>
                  <div className="flex flex-col-reverse gap-2 sm:flex-row sm:items-center">
                    {telemetryLockedByEnv ? (
                      <Button
                        type="button"
                        size="sm"
                        data-slot="dialog-action"
                        disabled={isFinishing || telemetryLoading}
                        onClick={() => void handleCompleteWithTelemetry(null)}
                      >
                        {isFinishing
                          ? gt("Finishing…")
                          : mode === "replay"
                            ? gt("Done")
                            : gt("Start using {app}", { app: APP_BASE_NAME })}
                      </Button>
                    ) : (
                      <>
                        <Button
                          type="button"
                          size="sm"
                          variant="outline"
                          disabled={isFinishing}
                          onClick={() => void handleCompleteWithTelemetry("opted_out")}
                        >
                          <T>No thanks, keep it off</T>
                        </Button>
                        <Button
                          type="button"
                          size="sm"
                          data-slot="dialog-action"
                          disabled={isFinishing}
                          onClick={() => void handleCompleteWithTelemetry("opted_in")}
                        >
                          {isFinishing
                            ? gt("Saving…")
                            : mode === "replay"
                              ? gt("Opt in & save")
                              : gt("Opt in & start coding")}
                        </Button>
                      </>
                    )}
                  </div>
                </>
              ) : null}
            </DialogFooter>
          </DialogPrimitive.Popup>
        </DialogViewport>
      </DialogPortal>
    </Dialog>
  );
}

/**
 * Root-mounted host connecting [`OnboardingModal`] to the global modal store,
 * primary environment, and new-thread landing navigation.
 */
export function OnboardingModalHost() {
  const modalState = useOnboardingModalState();
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  const openNewThread = useNewThreadHandler();

  if (primaryEnvironmentId === null || modalState.sessionId === 0) {
    return null;
  }

  return (
    <OnboardingModal
      key={modalState.sessionId}
      open={modalState.open}
      mode={modalState.mode}
      initialStep={modalState.initialStep}
      environmentId={primaryEnvironmentId}
      onClose={closeOnboardingModal}
      onCompleted={async (projectRef) => {
        if (projectRef !== undefined) {
          await openNewThread(projectRef, { replace: true }).catch(() => undefined);
        }
      }}
    />
  );
}
