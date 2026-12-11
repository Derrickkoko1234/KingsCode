import { errorDisplayMessage } from "@t3tools/client-runtime/errors";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import {
  AuthSettingsWriteScope,
  DEFAULT_SERVER_SETTINGS,
  type OutboundNotificationSettings as NotificationSettings,
} from "@t3tools/contracts";
import * as Equal from "effect/Equal";
import { msg, T, useMessages } from "gt-react";
import { useId, useState } from "react";

import type { EnvironmentPresentation } from "../../state/environments";
import { serverEnvironment } from "../../state/server";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Switch } from "../ui/switch";
import { isOutboundNotificationUrl } from "./OutboundNotificationSettings.logic";
import { SettingsRow, SettingsSection } from "./settingsLayout";
import { useSearchableSetting } from "./settingsSearch";

const EVENT_LABELS = [
  ["approvalRequested", msg("Approval requested")],
  ["userInputRequested", msg("Input requested")],
  ["secretRequested", msg("Secret requested")],
  ["turnCompleted", msg("Run finished")],
  ["turnFailed", msg("Run failed")],
  ["botNotification", msg("Bot notification")],
] as const;

type SaveState = "idle" | "invalid" | "saving" | "saved" | { error: string };

export function OutboundNotificationSettings({
  environment,
}: {
  environment: EnvironmentPresentation;
}) {
  const messages = useMessages();
  const searchableSetting = useSearchableSetting();
  const formId = useId();
  const { environmentId, serverConfig } = environment;
  const canWrite = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const updateSettings = useAtomCommand(serverEnvironment.updateSettings, { reportFailure: false });
  const [draft, setDraft] = useState<Partial<NotificationSettings>>({});
  const [saveState, setSaveState] = useState<SaveState>("idle");
  const connected = environment.connection.phase === "connected" && serverConfig !== null;
  const disabled = !connected || !canWrite || saveState === "saving";
  const saved =
    serverConfig?.settings.outboundNotifications ?? DEFAULT_SERVER_SETTINGS.outboundNotifications;
  const values = { ...saved, ...draft };
  const next = {
    ...values,
    gatewayUrl: draft.gatewayUrl?.trim() ?? saved.gatewayUrl,
    webhookUrl: draft.webhookUrl?.trim() ?? saved.webhookUrl,
  };
  const validGateway = isOutboundNotificationUrl(next.gatewayUrl, "gateway");
  const validWebhook = isOutboundNotificationUrl(next.webhookUrl, "webhook");
  const gatewayError = saveState === "invalid" && !validGateway;
  const webhookError = saveState === "invalid" && !validWebhook;
  const changed = !Equal.equals(next, saved);

  const edit = <Key extends keyof NotificationSettings>(
    key: Key,
    value: NotificationSettings[Key],
  ) => {
    setDraft((current) => {
      const updated = { ...current, [key]: value };
      if (value === saved[key]) delete updated[key];
      return updated;
    });
    if (saveState !== "invalid") setSaveState("idle");
  };

  const save = async () => {
    if (disabled || !changed) return;
    if (!validGateway || !validWebhook) {
      setSaveState("invalid");
      return;
    }
    setSaveState("saving");
    // The daemon replaces the full notification settings object. Overlay edits on the latest
    // configuration so this form does not submit stale values for untouched fields.
    const result = await updateSettings({
      environmentId,
      input: { patch: { outboundNotifications: next } },
    });
    if (result._tag === "Failure") {
      setSaveState({
        error:
          errorDisplayMessage(squashAtomCommandFailure(result), messages) ??
          messages(msg("Could not save notification settings.")),
      });
    } else if (!Equal.equals(result.value.outboundNotifications, next)) {
      setSaveState({
        error: messages(msg("The environment returned different notification settings.")),
      });
    } else {
      setDraft({});
      setSaveState("saved");
    }
  };

  const gatewayLabel = messages(msg("Phone push (KingsCode gateway)"));
  const webhookLabel = messages(msg("ntfy topic URL"));
  return (
    <SettingsSection {...searchableSetting("outbound-notifications")}>
      <form
        className="divide-y divide-border/50"
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        {!connected ? (
          <p role="status" className="px-4 py-3 text-xs text-muted-foreground">
            <T>Reconnect the selected environment to change notification settings.</T>
          </p>
        ) : !canWrite ? (
          <p role="status" className="px-4 py-3 text-xs text-muted-foreground">
            <T>This connection lacks permission to change settings on the selected environment.</T>
          </p>
        ) : null}
        <SettingsRow
          title={gatewayLabel}
          description={
            <T>
              KingsCode’s gateway sends content-free alerts with a generic title and link through
              Apple or Google. Paired phones register automatically once push alerts are enabled on
              the phone. Leave the URL empty to turn off delivery.
            </T>
          }
          status={
            gatewayError && (
              <span id={`${formId}-gateway-error`} className="text-destructive" role="alert">
                <T>Enter an HTTPS origin without a path, query, fragment, or credentials.</T>
              </span>
            )
          }
          control={
            <Input
              type="url"
              size="sm"
              className="w-full sm:w-64"
              autoComplete="off"
              value={canWrite ? values.gatewayUrl : ""}
              disabled={disabled}
              aria-label={gatewayLabel}
              aria-invalid={gatewayError || undefined}
              aria-describedby={gatewayError ? `${formId}-gateway-error` : undefined}
              placeholder="https://push.example.org"
              onChange={(event) => edit("gatewayUrl", event.target.value)}
            />
          }
        />
        <SettingsRow
          title={webhookLabel}
          description={
            <>
              <code className="block">{"https://ntfy.sh/<your-topic>"}</code>
              <T>
                Anyone who knows the topic can read its alerts. Use a long random topic or a
                self-hosted server. Leave the URL empty to turn off delivery.
              </T>
            </>
          }
          status={
            webhookError && (
              <span id={`${formId}-webhook-error`} className="text-destructive" role="alert">
                <T>Enter an HTTP or HTTPS ntfy topic URL without a fragment or credentials.</T>
              </span>
            )
          }
          control={
            <Input
              type="url"
              size="sm"
              className="w-full sm:w-64"
              autoComplete="off"
              value={canWrite ? values.webhookUrl : ""}
              disabled={disabled}
              aria-label={webhookLabel}
              aria-invalid={webhookError || undefined}
              aria-describedby={webhookError ? `${formId}-webhook-error` : undefined}
              onChange={(event) => edit("webhookUrl", event.target.value)}
            />
          }
        />
        <div
          role="group"
          aria-labelledby={`${formId}-events`}
          className="divide-y divide-border/50"
        >
          <h3 id={`${formId}-events`} className="px-3 py-3 text-sm font-medium sm:px-4">
            <T>Which events</T>
          </h3>
          {EVENT_LABELS.map(([key, label]) => (
            <SettingsRow
              key={key}
              title={messages(label)}
              control={
                <Switch
                  checked={values[key]}
                  disabled={disabled}
                  aria-label={messages(label)}
                  onCheckedChange={(checked) => edit(key, checked)}
                />
              }
            />
          ))}
        </div>
        <div className="flex flex-wrap items-center justify-end gap-3 px-3 py-3 sm:px-4">
          {typeof saveState === "object" ? (
            <p role="alert" className="text-xs text-destructive">
              {saveState.error}
            </p>
          ) : saveState === "saved" ? (
            <p role="status" className="text-xs text-muted-foreground">
              <T>Saved</T>
            </p>
          ) : null}
          <Button type="submit" size="sm" disabled={disabled || !changed}>
            {saveState === "saving" ? <T>Saving…</T> : <T>Save</T>}
          </Button>
        </div>
      </form>
    </SettingsSection>
  );
}
