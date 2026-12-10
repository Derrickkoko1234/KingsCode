import { T, msg, useGT, useMessages } from "gt-react";
import { thrownErrorMessage } from "@t3tools/client-runtime/errors";
import { m } from "~/i18n/messages";
import { useStableCallback } from "../../hooks/useStableCallback";
import { type EnvironmentId } from "@t3tools/contracts";
import { type EnvironmentConnectionPresentation } from "@t3tools/client-runtime/connection";
import { useAtomValue } from "@effect/atom-react";
import { useState, useSyncExternalStore } from "react";
import { useNavigate, useParams } from "@tanstack/react-router";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@t3tools/client-runtime/state/runtime";
import { AlertTriangleIcon, WifiOffIcon } from "lucide-react";
import { isKingsCodeDaemonActive } from "@kingscode/client/daemonBootstrap";
import {
  getCachedKingsCodeEnvHealth,
  subscribeKingsCodeEnvHealth,
} from "@kingscode/client/kingsCodeAdapter";
import { useComposerDraftStore } from "../../composerDraftStore";
import { useThreadShell } from "../../state/entities";
import { resolveThreadRouteTarget } from "../../threadRoutes";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { environmentCatalog } from "../../connection/catalog";
import { ConnectionDiagnosisHeadline } from "../settings/ConnectionDiagnosisDetails";
import { isDesktopLocalConnectionTarget } from "../../connection/desktopLocal";
import {
  useEnvironmentDisconnectDelay,
  useEnvironmentStateHeldFor,
} from "../../hooks/useEnvironmentDisconnectDelay";
import { serverEnvironment } from "../../state/server";
import { type EnvironmentPresentation } from "../../state/environments";
import type { ComposerBannerStackItem } from "./ComposerBannerStack";
import { ENVIRONMENT_RECONNECT_WARNING_GRACE_MS } from "../ChatView.logic";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../ui/button";
import { ServerUpdateAction, serverUpdateStageLabel } from "../ServerUpdateAction";
import { useAutoBalanceUpdateBanner } from "./useAutoBalanceUpdateBanner";
import { anthropicBaseUrlLocation } from "../settings/anthropicBaseUrl";
import { ComposerServerUpdateIcon } from "./ComposerServerUpdateStatus";
import {
  dismissServerUpdateFailure,
  isServerUpdateFailureDismissed,
  resolveServerConfigVersionMismatch,
  resolveServerSelfUpdateCapability,
  supportsDesktopAppUpdate,
} from "../../versionSkew";

export type EnvironmentUnavailableState = {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly connection: EnvironmentConnectionPresentation;
};

interface SystemComposerBannersInput {
  readonly activeEnvironment: EnvironmentPresentation | null;
  readonly activeEnvironmentUnavailable: boolean;
  readonly activeEnvironmentUnavailableState: EnvironmentUnavailableState | null;
  readonly activeThreadEnvironmentId: EnvironmentId | null;
  readonly serverConfig: EnvironmentPresentation["serverConfig"] | null;
  readonly hasMultipleRegisteredEnvironments: boolean;
  readonly automaticEnvironment: boolean;
  readonly autoUpdateEnvironments: ReadonlyArray<EnvironmentPresentation>;
}

const subscribeNoop = () => () => {};
const getNullEnvHealth = () => null;

function isClaudeInstanceOrDriver(
  instanceId: string | null | undefined,
  serverConfig: EnvironmentPresentation["serverConfig"] | null,
): boolean {
  const providers = Array.isArray(serverConfig?.providers) ? serverConfig.providers : [];
  if (!instanceId) {
    const firstEnabled = providers.find((provider) => provider.enabled);
    return firstEnabled?.driver === "claudeAgent";
  }
  const matched = providers.find((provider) => provider.instanceId === instanceId);
  if (matched) {
    return matched.driver === "claudeAgent";
  }
  return (
    instanceId === "claudeAgent" ||
    instanceId === "claude-code" ||
    instanceId === "claude-agent-acp"
  );
}

/**
 * The composer banners about the machine itself: offline or reconnecting,
 * a server update, and auto-balanced machines that need one.
 */
export function useSystemComposerBanners(input: SystemComposerBannersInput) {
  const {
    activeEnvironment,
    activeEnvironmentUnavailable,
    activeEnvironmentUnavailableState,
    activeThreadEnvironmentId,
    serverConfig,
    hasMultipleRegisteredEnvironments,
    automaticEnvironment,
    autoUpdateEnvironments,
  } = input;
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const retryEnvironment = useAtomCommand(environmentCatalog.retryNow, { reportFailure: false });
  const setEnvironmentEnabled = useAtomCommand(environmentCatalog.setEnabled, {
    reportFailure: false,
  });
  const activeEnvironmentConnectionPhase = activeEnvironment?.connection.phase ?? "available";
  const activeReconnectingEnvironmentId =
    activeEnvironmentConnectionPhase === "connecting" ||
    activeEnvironmentConnectionPhase === "reconnecting"
      ? (activeEnvironment?.environmentId ?? null)
      : null;
  // Each reconnect attempt gets its own grace period, including a later one to
  // the same environment.
  const reconnectWarningGraceElapsed = useEnvironmentStateHeldFor(
    activeReconnectingEnvironmentId,
    ENVIRONMENT_RECONNECT_WARNING_GRACE_MS,
  );
  const handleReconnectActiveEnvironment = async (environmentId: EnvironmentId) => {
    // A retry does nothing while the environment is switched off.
    const result =
      activeEnvironment?.entry.enabled === false
        ? await setEnvironmentEnabled({ environmentId, enabled: true })
        : await retryEnvironment(environmentId);
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      const error = squashAtomCommandFailure(result);
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: m(msg("Could not reconnect environment")),
          description: thrownErrorMessage(error, m) ?? m(msg("Failed to reconnect.")),
        }),
      );
    }
  };
  const handleReconnectActiveEnvironmentStable = useStableCallback(
    handleReconnectActiveEnvironment,
  );
  const disconnectDelayElapsed = useEnvironmentDisconnectDelay(
    activeEnvironmentUnavailable && activeEnvironment ? activeEnvironment.environmentId : null,
  );
  const canDisconnectActiveEnvironment =
    disconnectDelayElapsed &&
    activeEnvironment !== null &&
    activeEnvironment.entry.target._tag !== "PrimaryConnectionTarget" &&
    !isDesktopLocalConnectionTarget(activeEnvironment.entry.target);
  const [disconnectingEnvironment, setDisconnectingEnvironment] = useState(false);
  const handleDisconnectActiveEnvironment = async (environmentId: EnvironmentId) => {
    setDisconnectingEnvironment(true);
    const result = await setEnvironmentEnabled({ environmentId, enabled: false });
    setDisconnectingEnvironment(false);
    if (result._tag === "Failure") {
      if (!isAtomCommandInterrupted(result)) {
        const error = squashAtomCommandFailure(result);
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: m(msg("Could not disconnect server")),
            description: thrownErrorMessage(error, m) ?? m(msg("Failed to disconnect.")),
          }),
        );
      }
      return;
    }
    void navigate({ to: "/", replace: true });
  };
  const handleDisconnectActiveEnvironmentStable = useStableCallback(
    handleDisconnectActiveEnvironment,
  );
  const autoBalanceUpdateBanner = useAutoBalanceUpdateBanner(autoUpdateEnvironments);
  const versionMismatch = resolveServerConfigVersionMismatch(serverConfig, messages);
  const versionMismatchServerName =
    hasMultipleRegisteredEnvironments && activeThreadEnvironmentId !== null
      ? (activeEnvironment?.label ?? serverConfig?.environment.label ?? activeThreadEnvironmentId)
      : null;
  const versionMismatchServerLabel =
    versionMismatchServerName !== null
      ? gt("{environment} server", { environment: versionMismatchServerName })
      : gt("server", { $context: "noun, the KingsCode server" });
  const serverUpdateEnvironmentId = activeThreadEnvironmentId;
  const versionMismatchSelfUpdate = resolveServerSelfUpdateCapability(serverConfig);
  const versionMismatchInstallation = serverConfig?.environment.capabilities.serverInstallation;
  const versionMismatchDesktopAppUpdate = supportsDesktopAppUpdate(serverConfig);
  const serverUpdateState = useAtomValue(
    serverEnvironment.updateStateAtom(serverUpdateEnvironmentId),
  );
  const [dismissedServerUpdateState, setDismissedServerUpdateState] = useState<
    typeof serverUpdateState | null
  >(null);
  const serverUpdateFailureDismissed =
    serverUpdateState === dismissedServerUpdateState ||
    isServerUpdateFailureDismissed(serverUpdateState);
  const kingsCodeDaemonActive = isKingsCodeDaemonActive();
  const readActiveKingsCodeEnvHealth = () => getCachedKingsCodeEnvHealth(activeThreadEnvironmentId);
  const kingsCodeEnvHealth = useSyncExternalStore(
    kingsCodeDaemonActive ? subscribeKingsCodeEnvHealth : subscribeNoop,
    kingsCodeDaemonActive ? readActiveKingsCodeEnvHealth : getNullEnvHealth,
    getNullEnvHealth,
  );
  const [dismissedAnthropicKeyWarning, setDismissedAnthropicKeyWarning] = useState(false);
  const [dismissedAnthropicBaseUrlWarning, setDismissedAnthropicBaseUrlWarning] = useState(false);
  const routeTarget = resolveThreadRouteTarget(useParams({ strict: false }));
  const draftTarget =
    routeTarget?.kind === "server"
      ? routeTarget.threadRef
      : routeTarget?.kind === "draft"
        ? routeTarget.draftId
        : null;
  const composerActiveProvider = useComposerDraftStore((store) =>
    draftTarget ? (store.getComposerDraft(draftTarget)?.activeProvider ?? null) : null,
  );
  const composerDraftModelInstanceId = useComposerDraftStore((store) => {
    const draft = draftTarget ? store.getComposerDraft(draftTarget) : null;
    return draft?.activeProvider
      ? (draft.modelSelectionByProvider[draft.activeProvider]?.instanceId ?? null)
      : null;
  });
  const routeThread = useThreadShell(routeTarget?.kind === "server" ? routeTarget.threadRef : null);
  const activeComposerInstanceId =
    composerActiveProvider ??
    composerDraftModelInstanceId ??
    routeThread?.modelSelection.instanceId ??
    routeThread?.providerInstanceId ??
    null;
  const isClaudeActiveInComposer = isClaudeInstanceOrDriver(activeComposerInstanceId, serverConfig);
  return (() => {
    const items: ComposerBannerStackItem[] = [];
    const updateRunning = serverUpdateState.status === "running";
    const unavailableConnection = activeEnvironmentUnavailableState?.connection ?? null;
    const disconnectAction =
      canDisconnectActiveEnvironment && activeEnvironmentUnavailableState ? (
        <Button
          size="xs"
          variant="ghost"
          disabled={disconnectingEnvironment}
          title={gt("Hide this server's threads. Switch it on again in Environments.")}
          onClick={() =>
            void handleDisconnectActiveEnvironmentStable(
              activeEnvironmentUnavailableState.environmentId,
            )
          }
        >
          <T>Disconnect server</T>
        </Button>
      ) : undefined;
    const environmentReconnecting =
      unavailableConnection !== null &&
      (unavailableConnection.phase === "connecting" ||
        unavailableConnection.phase === "reconnecting");
    const awaitingApproval = unavailableConnection?.awaitingApproval === true;
    const suppressUnavailableBanner =
      environmentReconnecting &&
      !awaitingApproval &&
      (updateRunning || !reconnectWarningGraceElapsed);
    const showUnavailableBanner =
      activeEnvironmentUnavailableState !== null &&
      unavailableConnection !== null &&
      !suppressUnavailableBanner;
    if (showUnavailableBanner) {
      items.push({
        id: `environment-unavailable:${activeEnvironmentUnavailableState.environmentId}`,
        variant: unavailableConnection.phase === "error" ? "error" : "warning",
        group: "environment",
        icon: <WifiOffIcon />,
        title: awaitingApproval
          ? gt("{environment} is waiting to approve this device", {
              environment: activeEnvironmentUnavailableState.label,
            })
          : environmentReconnecting
            ? gt("{environment} is reconnecting", {
                environment: activeEnvironmentUnavailableState.label,
              })
            : gt("{environment} is offline", {
                environment: activeEnvironmentUnavailableState.label,
              }),
        description: awaitingApproval ? (
          (unavailableConnection.error ?? undefined)
        ) : activeEnvironment ? (
          <ConnectionDiagnosisHeadline environment={activeEnvironment} />
        ) : undefined,
        actions: (
          <>
            {unavailableConnection.phase !== "connecting" ? (
              <Button
                size="xs"
                variant="ghost"
                onClick={() =>
                  void handleReconnectActiveEnvironmentStable(
                    activeEnvironmentUnavailableState.environmentId,
                  )
                }
              >
                {environmentReconnecting ? gt("Retry now") : gt("Reconnect")}
              </Button>
            ) : null}
            {disconnectAction}
          </>
        ),
      });
    }
    // An available update is offered by the sidebar's update pill; the composer only shows one
    // that is running or failed, since either explains what this thread's server is doing.
    if (
      !automaticEnvironment &&
      serverUpdateEnvironmentId &&
      serverUpdateState.status !== "idle" &&
      !serverUpdateFailureDismissed
    ) {
      const updateFailed = serverUpdateState.status === "failed";
      items.push({
        id: `server-version:${serverUpdateEnvironmentId}`,
        variant: updateFailed ? "error" : "default",
        group: "environment",
        icon: <ComposerServerUpdateIcon status={serverUpdateState.status} />,
        title:
          versionMismatchServerName !== null
            ? updateFailed
              ? gt("Could not update {environment} server", {
                  environment: versionMismatchServerName,
                })
              : gt("Updating {environment} server", { environment: versionMismatchServerName })
            : updateFailed
              ? gt("Could not update server")
              : gt("Updating server"),
        description:
          serverUpdateState.status === "failed"
            ? serverUpdateState.message
            : serverUpdateStageLabel(serverUpdateState.stage, messages),
        actions: !updateFailed ? (
          disconnectAction
        ) : !versionMismatch ||
          (versionMismatchSelfUpdate === "desktop-managed" &&
            !versionMismatchDesktopAppUpdate) ? undefined : (
          <ServerUpdateAction
            environmentId={serverUpdateEnvironmentId}
            serverLabel={versionMismatchServerLabel}
            selfUpdate={versionMismatchSelfUpdate}
            installation={versionMismatchInstallation}
            desktopAppUpdate={versionMismatchDesktopAppUpdate}
            targetVersion={versionMismatch.clientVersion}
            label={gt("Retry", { $context: "verb, retries the server update" })}
            variant="ghost"
          />
        ),
        ...(updateFailed
          ? {
              dismissLabel: gt("Dismiss update notice"),
              onDismiss: () => {
                dismissServerUpdateFailure(serverUpdateState);
                setDismissedServerUpdateState(serverUpdateState);
              },
            }
          : {}),
      });
    }
    if (autoBalanceUpdateBanner) items.push(autoBalanceUpdateBanner);
    if (
      kingsCodeDaemonActive &&
      kingsCodeEnvHealth?.anthropicApiKeySet &&
      !dismissedAnthropicKeyWarning &&
      isClaudeActiveInComposer
    ) {
      items.push({
        id: "kingscode-anthropic-api-key-warning",
        variant: "warning",
        group: "attention",
        icon: <AlertTriangleIcon />,
        title: gt("ANTHROPIC_API_KEY is set in your login environment"),
        description: gt("Claude Code will use API billing instead of your subscription."),
        dismissLabel: gt("Dismiss billing warning"),
        onDismiss: () => setDismissedAnthropicKeyWarning(true),
      });
    }
    const anthropicBaseUrl = kingsCodeEnvHealth?.anthropicBaseUrl ?? null;
    if (
      kingsCodeDaemonActive &&
      anthropicBaseUrl &&
      !dismissedAnthropicBaseUrlWarning &&
      isClaudeActiveInComposer
    ) {
      const location = anthropicBaseUrlLocation(anthropicBaseUrl.source, gt);
      items.push({
        id: "kingscode-anthropic-base-url-warning",
        variant: "warning",
        group: "attention",
        icon: <AlertTriangleIcon />,
        title: anthropicBaseUrl.host
          ? gt("Claude Code is sending requests to {host}", { host: anthropicBaseUrl.host })
          : gt("ANTHROPIC_BASE_URL is not a valid URL"),
        description: gt(
          "ANTHROPIC_BASE_URL is set in {location}, so Claude Code does not talk to Anthropic directly. If you don't use a proxy or gateway, remove it.",
          { location },
        ),
        dismissLabel: gt("Dismiss ANTHROPIC_BASE_URL warning"),
        onDismiss: () => setDismissedAnthropicBaseUrlWarning(true),
      });
    }
    return items;
  })() as ComposerBannerStackItem[];
}
