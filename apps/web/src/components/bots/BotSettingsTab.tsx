/**
 * One bot's settings: who it is, its home files (`SOUL.md` and `MEMORY.md`), the agent it runs
 * on, when it notifies, and what can be done to it.
 */
import type { Bot, BotHomeFile, BotNotificationPolicy } from "@kingscode/protocol";
import { type ModelSelection, type ProviderInstanceId, type RuntimeMode } from "@t3tools/contracts";
import { useNavigate } from "@tanstack/react-router";
import { msg, T, useGT, useMessages } from "gt-react";
import { useEffect, useState } from "react";

import { usePrimarySettings } from "../../hooks/useSettings";
import { getCustomModelOptionsByInstance } from "../../modelSelection";
import { providerInstanceEntriesFor } from "../../providerInstances";
import { useEnvironmentProviders, usePrimaryEnvironmentId } from "../../state/environments";
import { EMPTY_SERVER_PROVIDERS } from "../../state/server";
import { ProviderModelPicker } from "../chat/ProviderModelPicker";
import { runtimeModeConfig, runtimeModeOptions } from "../chat/runtimeModeConfig";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { SETTINGS_PICKER_TRIGGER_CLASSNAME, SettingsSection } from "../settings/settingsLayout";
import { Switch } from "../ui/switch";
import { Textarea } from "../ui/textarea";
import { deleteBot, readBotHome, setBotPaused, updateBot, writeBotHome } from "./useBots";

const AVATAR_COLORS = [
  { value: "#64748b", label: msg("Slate", { $context: "avatar background color" }) },
  { value: "#ef4444", label: msg("Red", { $context: "avatar background color" }) },
  { value: "#f59e0b", label: msg("Amber", { $context: "avatar background color" }) },
  { value: "#22c55e", label: msg("Green", { $context: "avatar background color" }) },
  { value: "#14b8a6", label: msg("Teal", { $context: "avatar background color" }) },
  { value: "#3b82f6", label: msg("Blue", { $context: "avatar background color" }) },
  { value: "#8b5cf6", label: msg("Violet", { $context: "avatar background color" }) },
  { value: "#ec4899", label: msg("Pink", { $context: "avatar background color" }) },
];

const DEFAULT_AVATAR_COLOR = "#64748b";
const DEFAULT_AVATAR_EMOJI = "🤖";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** Why: the daemon keeps a task selection's agent under `agentId` while the UI uses `instanceId`. */
function taskModelSelection(selection: ModelSelection) {
  return {
    agentId: selection.instanceId,
    instanceId: selection.instanceId,
    model: selection.model,
    options: selection.options === undefined ? null : [...selection.options],
  };
}

export function BotSettingsTab({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  return (
    <div className="space-y-6 px-3 pb-10 sm:px-4">
      <IdentitySection bot={bot} />
      <HomeFileEditor
        botId={bot.id}
        file="soul"
        title={gt("Instructions")}
        description={gt("Who the bot is and how it should work: SOUL.md.")}
        fileName="SOUL.md"
      />
      <HomeFileEditor
        botId={bot.id}
        file="memory"
        title={gt("Memory")}
        description={gt("What the bot has learned and should remember: MEMORY.md.")}
        fileName="MEMORY.md"
      />
      <AgentSection bot={bot} />
      <NotificationsSection bot={bot} />
      <DangerZoneSection bot={bot} />
      <p className="px-3 text-xs text-muted-foreground sm:px-4">
        <T>Files live in {bot.homePath}.</T>
      </p>
    </div>
  );
}

function IdentitySection({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const m = useMessages();
  const [name, setName] = useState(bot.name);
  const [purpose, setPurpose] = useState(bot.purpose);
  const [emoji, setEmoji] = useState(bot.avatar?.emoji ?? DEFAULT_AVATAR_EMOJI);
  const [color, setColor] = useState(bot.avatar?.color ?? DEFAULT_AVATAR_COLOR);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async () => {
    const trimmedName = name.trim();
    if (trimmedName.length === 0) {
      setError(gt("Give the bot a name."));
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await updateBot({
        id: bot.id,
        name: trimmedName,
        purpose: purpose.trim(),
        avatar: {
          emoji: emoji.trim().slice(0, 4) || DEFAULT_AVATAR_EMOJI,
          color,
        },
      });
    } catch (cause) {
      setError(errorText(cause));
    }
    setSaving(false);
  };

  return (
    <SettingsSection title={gt("Identity")}>
      <div className="space-y-4 px-3 py-4 sm:px-4">
        <label className="grid gap-1.5" htmlFor="bot-settings-name">
          <span className="text-sm font-medium">{gt("Name")}</span>
          <Input
            id="bot-settings-name"
            value={name}
            onChange={(event) => setName(event.target.value)}
            autoComplete="off"
          />
        </label>
        <label className="grid gap-1.5" htmlFor="bot-settings-purpose">
          <span className="text-sm font-medium">{gt("Purpose")}</span>
          <Textarea
            id="bot-settings-purpose"
            rows={2}
            value={purpose}
            placeholder={gt("What this bot is for.")}
            onChange={(event) => setPurpose(event.target.value)}
          />
        </label>
        <div className="grid gap-1.5">
          <label className="text-sm font-medium" htmlFor="bot-settings-emoji">
            {gt("Avatar")}
          </label>
          <div className="flex items-center gap-2">
            <Input
              id="bot-settings-emoji"
              className="w-20 text-center text-lg"
              maxLength={4}
              value={emoji}
              onChange={(event) => setEmoji(event.target.value)}
            />
            <div className="flex flex-wrap gap-1.5" role="group" aria-label={gt("Avatar color")}>
              {AVATAR_COLORS.map((swatch) => (
                <button
                  key={swatch.value}
                  type="button"
                  aria-label={m(swatch.label)}
                  aria-pressed={color === swatch.value}
                  className={
                    color === swatch.value
                      ? "size-6 rounded-md ring-2 ring-ring ring-offset-2 ring-offset-background"
                      : "size-6 rounded-md"
                  }
                  style={{ backgroundColor: swatch.value }}
                  onClick={() => setColor(swatch.value)}
                />
              ))}
            </div>
          </div>
        </div>
        {error === null ? null : (
          <p role="alert" className="text-xs text-destructive">
            {error}
          </p>
        )}
        <div className="flex justify-end">
          <Button size="sm" disabled={saving} onClick={() => void save()}>
            {saving ? gt("Saving…") : gt("Save")}
          </Button>
        </div>
      </div>
    </SettingsSection>
  );
}

function HomeFileEditor({
  botId,
  file,
  title,
  description,
  fileName,
}: {
  readonly botId: string;
  readonly file: BotHomeFile;
  readonly title: string;
  readonly description: string;
  readonly fileName: string;
}) {
  const gt = useGT();
  const [content, setContent] = useState<string | null>(null);
  const [savedContent, setSavedContent] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the file named by the bot when the editor opens
  useEffect(() => {
    let active = true;
    setContent(null);
    setSavedContent(null);
    setError(null);
    readBotHome(botId, file)
      .then((result) => {
        if (!active) return;
        setContent(result.content);
        setSavedContent(result.content);
      })
      .catch((cause: unknown) => {
        if (active) setError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [botId, file]);

  const save = async () => {
    if (content === null) return;
    setSaving(true);
    setError(null);
    try {
      await writeBotHome(botId, file, content);
      setSavedContent(content);
    } catch (cause) {
      setError(errorText(cause));
    }
    setSaving(false);
  };

  const dirty = content !== null && content !== savedContent;

  return (
    <SettingsSection title={title}>
      <div className="space-y-2 px-3 py-4 sm:px-4">
        <p className="text-xs text-muted-foreground">{description}</p>
        <label className="sr-only" htmlFor={`bot-settings-${file}`}>
          {fileName}
        </label>
        {content === null && error === null ? (
          <p className="text-xs text-muted-foreground" role="status">
            {gt("Loading…")}
          </p>
        ) : (
          <Textarea
            id={`bot-settings-${file}`}
            className="min-h-40 font-mono text-xs"
            value={content ?? ""}
            disabled={content === null}
            onChange={(event) => setContent(event.target.value)}
          />
        )}
        {error === null ? null : (
          <p role="alert" className="text-xs text-destructive">
            {error}
          </p>
        )}
        <div className="flex justify-end">
          <Button
            size="sm"
            variant="outline"
            disabled={saving || content === null || !dirty}
            onClick={() => void save()}
          >
            {saving ? gt("Saving…") : gt("Save")}
          </Button>
        </div>
      </div>
    </SettingsSection>
  );
}

function AgentSection({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const m = useMessages();
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  const providersByEnvironment = useEnvironmentProviders();
  const settings = usePrimarySettings();
  const providers =
    primaryEnvironmentId === null
      ? EMPTY_SERVER_PROVIDERS
      : (providersByEnvironment.get(primaryEnvironmentId) ?? EMPTY_SERVER_PROVIDERS);
  const entries = providerInstanceEntriesFor(providers, settings, null);
  const [selection, setSelection] = useState<ModelSelection>(() => ({
    instanceId: (bot.modelSelection.instanceId ?? bot.modelSelection.agentId) as ProviderInstanceId,
    model: bot.modelSelection.model ?? "",
  }));
  const [runtimeMode, setRuntimeMode] = useState<RuntimeMode>(bot.runtimeMode);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const modelOptionsByInstance = getCustomModelOptionsByInstance(
    settings,
    providers,
    selection.instanceId,
    selection.model,
  );
  const RuntimeIcon = runtimeModeConfig[runtimeMode].icon;

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      await updateBot({
        id: bot.id,
        modelSelection: taskModelSelection(selection),
        runtimeMode,
      });
    } catch (cause) {
      setError(errorText(cause));
    }
    setSaving(false);
  };

  return (
    <SettingsSection title={gt("Agent")}>
      <div className="space-y-4 px-3 py-4 sm:px-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <span className="text-sm font-medium">{gt("Model")}</span>
          <ProviderModelPicker
            environmentId={primaryEnvironmentId}
            activeInstanceId={selection.instanceId}
            model={selection.model}
            lockedProvider={null}
            instanceEntries={entries}
            modelOptionsByInstance={modelOptionsByInstance}
            isComposerOwned={false}
            triggerClassName={SETTINGS_PICKER_TRIGGER_CLASSNAME}
            triggerAriaLabel={gt("Bot model")}
            onInstanceModelChange={(instanceId, model) => setSelection({ instanceId, model })}
          />
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <span className="text-sm font-medium">{gt("Permissions")}</span>
          <Select
            value={runtimeMode}
            onValueChange={(value) => {
              const mode = runtimeModeOptions.find((candidate) => candidate === value);
              if (mode !== undefined) setRuntimeMode(mode);
            }}
          >
            <SelectTrigger size="sm" aria-label={gt("Bot permissions")}>
              <RuntimeIcon className="size-3.5 shrink-0 text-muted-foreground" />
              <SelectValue>{m(runtimeModeConfig[runtimeMode].label)}</SelectValue>
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {runtimeModeOptions.map((mode) => {
                const option = runtimeModeConfig[mode];
                const Icon = option.icon;
                return (
                  <SelectItem key={mode} value={mode} className="min-w-64">
                    <div className="grid gap-0.5">
                      <span className="inline-flex items-center gap-1.5 font-medium">
                        <Icon className="size-3.5 shrink-0 text-muted-foreground" />
                        {m(option.label)}
                      </span>
                      <span className="text-xs leading-4 text-muted-foreground">
                        {m(option.description)}
                      </span>
                    </div>
                  </SelectItem>
                );
              })}
            </SelectPopup>
          </Select>
        </div>
        {error === null ? null : (
          <p role="alert" className="text-xs text-destructive">
            {error}
          </p>
        )}
        <div className="flex justify-end">
          <Button size="sm" disabled={saving} onClick={() => void save()}>
            {saving ? gt("Saving…") : gt("Save")}
          </Button>
        </div>
      </div>
    </SettingsSection>
  );
}

const NOTIFICATION_FIELDS = [
  {
    key: "taskComplete",
    label: msg("Task complete"),
    description: msg("When a run finishes what it set out to do."),
  },
  {
    key: "needsYou",
    label: msg("Needs you"),
    description: msg("When the bot needs you before it can continue."),
  },
  {
    key: "couldNotFinish",
    label: msg("Could not finish"),
    description: msg("When a run fails or stops short."),
  },
  {
    key: "native",
    label: msg("Desktop notifications"),
    description: msg("Show these notifications with the desktop's own."),
  },
] as const;

function NotificationsSection({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const m = useMessages();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async (notifications: BotNotificationPolicy) => {
    setSaving(true);
    setError(null);
    try {
      await updateBot({ id: bot.id, notifications });
    } catch (cause) {
      setError(errorText(cause));
    }
    setSaving(false);
  };

  return (
    <SettingsSection title={gt("Notifications")}>
      <div className="divide-y divide-border/50">
        {NOTIFICATION_FIELDS.map((field) => (
          <div
            key={field.key}
            className="flex items-center justify-between gap-4 px-3 py-3 sm:px-4"
          >
            <div className="min-w-0">
              <p className="text-sm font-medium">{m(field.label)}</p>
              <p className="text-xs text-muted-foreground">{m(field.description)}</p>
            </div>
            <Switch
              aria-label={m(field.label)}
              checked={bot.notifications[field.key]}
              disabled={saving}
              onCheckedChange={(checked) =>
                void save({ ...bot.notifications, [field.key]: checked })
              }
            />
          </div>
        ))}
      </div>
      {error === null ? null : (
        <p role="alert" className="px-3 pt-2 text-xs text-destructive sm:px-4">
          {error}
        </p>
      )}
    </SettingsSection>
  );
}

function DangerZoneSection({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const navigate = useNavigate();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const togglePaused = async () => {
    setBusy(true);
    setError(null);
    try {
      await setBotPaused(bot.id, !bot.paused);
    } catch (cause) {
      setError(errorText(cause));
    }
    setBusy(false);
  };

  const remove = async () => {
    if (
      !window.confirm(
        gt('Delete the bot "{name}"? Its chats are archived and its files are kept aside.', {
          name: bot.name,
        }),
      )
    ) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await deleteBot(bot.id);
      void navigate({ to: "/bots", search: {} });
    } catch (cause) {
      setError(errorText(cause));
      setBusy(false);
    }
  };

  return (
    <SettingsSection title={gt("Danger zone")}>
      <div className="space-y-3 px-3 py-4 sm:px-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-xs text-muted-foreground">
            {bot.paused
              ? gt("Paused bots keep their chats but start no new runs.")
              : gt("Pausing keeps its chats but starts no new runs.")}
          </p>
          <Button size="sm" variant="outline" disabled={busy} onClick={() => void togglePaused()}>
            {bot.paused ? gt("Resume") : gt("Pause")}
          </Button>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-xs text-muted-foreground">
            {gt("Deleting archives the bot's chats. Its files are kept aside.")}
          </p>
          <Button
            size="sm"
            variant="destructive-outline"
            disabled={busy}
            onClick={() => void remove()}
          >
            {gt("Delete bot")}
          </Button>
        </div>
        {error === null ? null : (
          <p role="alert" className="text-xs text-destructive">
            {error}
          </p>
        )}
      </div>
    </SettingsSection>
  );
}
