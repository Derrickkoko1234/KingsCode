import { thrownErrorMessage } from "@t3tools/client-runtime/errors";
import { m } from "~/i18n/messages";
import {
  isAtomCommandInterrupted,
  settlePromise,
  squashAtomCommandFailure,
  type AtomCommandResult,
} from "@t3tools/client-runtime/state/runtime";
import type {
  EnvironmentId,
  ProviderInstanceId,
  ServerProvider,
} from "@t3tools/contracts";
import { T, useGT, useMessages } from "gt-react";
import { Trash2Icon } from "lucide-react";
import { useRef, useState } from "react";

import { ensureLocalApi } from "../../localApi";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../ui/button";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { SettingsRow } from "./settingsLayout";

/**
 * Runtime installation row for built-in ACP providers managed by KingsCode
 * (download, progress, cancel, reinstall, and remove).
 */
export function ManagedProviderInstallRow({
  environmentId,
  environmentLabel,
  instanceId,
  provider,
  readOnly,
}: {
  readonly environmentId: EnvironmentId;
  readonly environmentLabel: string;
  readonly instanceId: ProviderInstanceId;
  readonly provider: ServerProvider;
  readonly readOnly: boolean;
}) {
  const gt = useGT();
  const messages = useMessages();
  const providerName = provider.displayName ?? provider.driver;
  const target = { environmentId, input: { instanceId } };
  const authQuery = useEnvironmentQuery(serverEnvironment.providerAuthState(target), messages);
  const installQuery = useEnvironmentQuery(
    serverEnvironment.providerInstallState(target),
    messages,
  );
  const auth = authQuery.data;
  const installation = installQuery.data;
  const commandOptions = { reportFailure: false, reportDefect: false };
  const startInstall = useAtomCommand(serverEnvironment.startProviderInstall, commandOptions);
  const cancelInstall = useAtomCommand(serverEnvironment.cancelProviderInstall, commandOptions);
  const removeInstall = useAtomCommand(
    serverEnvironment.removeProviderInstallation,
    commandOptions,
  );
  const [pendingLabel, setPendingLabel] = useState<string | null>(null);
  const pendingRef = useRef(false);
  const [error, setError] = useState<string | null>(null);

  const authActive =
    auth?.phase === "starting" || auth?.phase === "waiting" || auth?.phase === "verifying";
  const installActive =
    installation?.phase === "downloading" ||
    installation?.phase === "extracting" ||
    installation?.phase === "verifying";
  const installed = provider.installed || installation?.installedVersion != null;
  const queryError = installQuery.error;
  const actionsDisabled = readOnly || pendingLabel !== null || queryError !== null;

  const installationStatusMessage =
    installation === null
      ? gt("Checking runtime…")
      : installation.phase === "downloading"
        ? installation.totalBytes === null
          ? gt("Downloading {downloaded} MB.", {
              downloaded: (installation.downloadedBytes / 1_000_000).toFixed(1),
            })
          : gt("Downloading {downloaded} MB of {total} MB.", {
              downloaded: (installation.downloadedBytes / 1_000_000).toFixed(1),
              total: (installation.totalBytes / 1_000_000).toFixed(1),
            })
        : installation.phase === "extracting"
          ? gt("Extracting {provider}…", { provider: providerName })
          : installation.phase === "verifying"
            ? gt("Checking the downloaded runtime.")
            : installed
              ? gt("Installed.")
              : gt("Not installed.");

  async function runCommand<A, E>(
    label: string,
    request: () => Promise<AtomCommandResult<A, E>>,
  ): Promise<boolean> {
    if (pendingRef.current) return false;
    pendingRef.current = true;
    setPendingLabel(label);
    setError(null);
    const settled = await settlePromise(request);
    pendingRef.current = false;
    setPendingLabel(null);
    if (settled._tag === "Failure") {
      setError(gt("Provider setup failed. Try again."));
      return false;
    }
    const result = settled.value;
    if (result._tag === "Failure") {
      if (!isAtomCommandInterrupted(result)) {
        const failure = squashAtomCommandFailure(result);
        setError(
          failure instanceof Error
            ? (thrownErrorMessage(failure, m) ?? failure.message)
            : gt("Provider setup failed."),
        );
      }
      return false;
    }
    return true;
  }

  async function removeRuntime() {
    const confirmed = await ensureLocalApi().dialogs.confirm(
      gt(
        "Remove the downloaded {provider} runtime from {environment}? Account sign-in and thread history are kept.",
        { provider: providerName, environment: environmentLabel },
      ),
    );
    if (confirmed) {
      await runCommand(gt("Removing runtime"), () => removeInstall(target));
    }
  }

  return (
    <SettingsRow
      title={gt("Runtime")}
      className="@max-lg/setup:[&>div:first-child]:flex @max-lg/setup:[&>div:first-child]:items-stretch @max-lg/setup:[&>div:first-child]:gap-3"
      description={gt("Install and manage {provider}.", { provider: providerName })}
      status={
        error || queryError ? (
          <p role="alert" className="text-destructive [overflow-wrap:anywhere]">
            {error ?? queryError}
          </p>
        ) : undefined
      }
      control={
        <div className="flex w-full min-w-0 flex-col gap-2 @min-[32rem]/settings-row:w-56 @min-[32rem]/settings-row:text-right">
          <p role="status" className="min-h-4 text-muted-foreground tabular-nums">
            {installationStatusMessage}
          </p>
          <div className="h-1">
            {installation?.phase === "downloading" &&
            installation.totalBytes !== null &&
            installation.totalBytes > 0 ? (
              <progress
                aria-label={gt("{provider} download", { provider: providerName })}
                className="block h-1 w-full appearance-none overflow-hidden rounded-full bg-muted forced-colors:border [&::-moz-progress-bar]:rounded-full [&::-moz-progress-bar]:bg-primary forced-colors:[&::-moz-progress-bar]:bg-[Highlight] [&::-webkit-progress-bar]:rounded-full [&::-webkit-progress-bar]:bg-muted [&::-webkit-progress-value]:rounded-full [&::-webkit-progress-value]:bg-primary forced-colors:[&::-webkit-progress-value]:bg-[Highlight]"
                value={installation.downloadedBytes}
                max={installation.totalBytes}
              />
            ) : null}
          </div>
          {!installActive &&
          installation?.message &&
          installation.message !== installationStatusMessage ? (
            <p className="text-muted-foreground [overflow-wrap:anywhere]">
              {installation.message}
            </p>
          ) : null}
          <div className="grid min-h-7 grid-cols-[1.75rem_minmax(0,1fr)] gap-2">
            <div className="col-start-2 row-start-1 grid">
              {installActive && installation.operationId ? (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={actionsDisabled}
                  onClick={() => {
                    const operationId = installation.operationId;
                    if (!operationId) return;
                    void runCommand(gt("Cancelling installation"), () =>
                      cancelInstall({ environmentId, input: { instanceId, operationId } }),
                    );
                  }}
                >
                  <T>Cancel installation</T>
                </Button>
              ) : !installActive && provider.setup?.canInstall ? (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={actionsDisabled || authActive}
                  onClick={() =>
                    void runCommand(gt("Starting installation"), () => startInstall(target))
                  }
                >
                  {installation?.installedVersion
                    ? installation.version &&
                      installation.version !== installation.installedVersion
                      ? gt("Update")
                      : gt("Reinstall")
                    : installation?.phase === "failed" || installation?.phase === "cancelled"
                      ? gt("Retry installation")
                      : installed
                        ? gt("Install managed runtime")
                        : gt("Install")}
                </Button>
              ) : null}
            </div>
            {installation?.canRemove && !installActive ? (
              <SharedTooltipTrigger
                render={
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    className="col-start-1 row-start-1"
                    aria-label={gt("Remove downloaded runtime")}
                    disabled={actionsDisabled || authActive}
                    onClick={() => void removeRuntime()}
                  />
                }
                label={
                  <>
                    <T>Remove downloaded runtime</T>
                  </>
                }
              >
                <Trash2Icon className="size-3.5" />
              </SharedTooltipTrigger>
            ) : null}
          </div>
        </div>
      }
    />
  );
}
