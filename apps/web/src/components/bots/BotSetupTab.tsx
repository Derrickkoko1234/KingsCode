/**
 * Everything about how a bot works, top to bottom in the order people usually set it up: who it
 * is, its instructions, the model it thinks with (and its backups), when it works, what it may
 * do, how it gets your attention, what it remembers, and its limits.
 */
import type {
  Bot,
  BotAvatar as BotAvatarValue,
  BotHomeFile,
  BotLimits,
  BotNotificationPolicy,
  BotNotificationTone,
} from "@kingscode/protocol";
import type { ModelSelection, RuntimeMode } from "@t3tools/contracts";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { msg, useGT, useMessages } from "gt-react";
import { ArrowDownIcon, ArrowUpIcon, PlusIcon, Volume2Icon, XIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { runtimeModeConfig, runtimeModeOptions } from "../chat/runtimeModeConfig";
import { SettingsSection } from "../settings/settingsLayout";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Switch } from "../ui/switch";
import { Textarea } from "../ui/textarea";
import { BotAvatarPicker } from "./BotAvatarPicker";
import { BotModelPicker, modelSelectionFromTask, taskModelSelection } from "./BotModelPicker";
import { BotTriggersTab } from "./BotTriggersTab";
import { resolveBotAvatar } from "./botAvatar.logic";
import { BOT_NOTIFICATION_TONES, playBotTone, toneLabel } from "./botSounds";
import { deleteBot, readBotHome, setBotPaused, updateBot, writeBotHome } from "./useBots";

/** The most backup models a bot may keep; the daemon refuses more. */
const MAX_BACKUPS = 3;

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function BotSetupTab({
  bot,
  bots,
}: {
  readonly bot: Bot;
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  readonly bots: ReadonlyArray<Bot>;
}) {
  const gt = useGT();
  const search = useSearch({ from: "/_chat/bots" });

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- scrolls to the section a link asked for once the tab is drawn
  useEffect(() => {
    if (search.section === undefined) return;
    document
      .getElementById(`bot-setup-${search.section}`)
      ?.scrollIntoView({ behavior: "smooth", block: "start" });
  }, [search.section]);

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto w-full max-w-3xl space-y-8 px-1 py-5 pb-16 sm:px-2">
        <ProfileSection bot={bot} />
        <HomeFileEditor
          botId={bot.id}
          file="soul"
          sectionId="instructions"
          title={gt("Instructions")}
          description={gt(
            "Tell the bot who it is and how to do its job, like you'd brief a new teammate.",
          )}
        />
        <BrainSection bot={bot} />
        <SettingsSection id="bot-setup-schedule" title={gt("When it works")} variant="plain">
          <p className="px-3 text-xs text-muted-foreground sm:px-4">
            {gt(
              "Wake the bot on a schedule, or when something happens. Without any, it only works when you press Run now.",
            )}
          </p>
          <BotTriggersTab bot={bot} bots={bots} embedded />
        </SettingsSection>
        <PermissionsSection bot={bot} />
        <NotificationsSection bot={bot} />
        <HomeFileEditor
          botId={bot.id}
          file="memory"
          sectionId="memory"
          title={gt("Memory")}
          description={gt(
            "What the bot has learned and keeps in mind. It updates this itself; you can correct it.",
          )}
        />
        <LimitsSection bot={bot} />
        <DangerZoneSection bot={bot} />
        <p className="px-3 text-xs text-muted-foreground sm:px-4">
          {gt("The bot's files are in {path}.", { path: bot.homePath })}
        </p>
      </div>
    </div>
  );
}

function SaveRow({
  saving,
  dirty = true,
  error,
  onSave,
}: {
  readonly saving: boolean;
  readonly dirty?: boolean;
  readonly error: string | null;
  readonly onSave: () => void;
}) {
  const gt = useGT();
  return (
    <div className="flex flex-wrap items-center justify-end gap-3">
      {error === null ? null : (
        <p role="alert" className="mr-auto text-xs text-destructive">
          {error}
        </p>
      )}
      <Button size="sm" disabled={saving || !dirty} onClick={onSave}>
        {saving ? gt("Saving…") : gt("Save")}
      </Button>
    </div>
  );
}

function ProfileSection({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const [name, setName] = useState(bot.name);
  const [purpose, setPurpose] = useState(bot.purpose);
  const [avatar, setAvatar] = useState<BotAvatarValue>(() => resolveBotAvatar(bot.avatar, bot.id));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async () => {
    const trimmed = name.trim();
    if (trimmed.length === 0) {
      setError(gt("Give the bot a name."));
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await updateBot({ id: bot.id, name: trimmed, purpose: purpose.trim(), avatar });
    } catch (cause) {
      setError(errorText(cause));
    }
    setSaving(false);
  };

  return (
    <SettingsSection id="bot-setup-profile" title={gt("Profile")}>
      <div className="space-y-4 px-3 py-4 sm:px-4">
        <BotAvatarPicker value={avatar} onChange={setAvatar} disabled={saving} />
        <label className="grid gap-1.5" htmlFor="bot-setup-name">
          <span className="text-sm font-medium">{gt("Name")}</span>
          <Input
            id="bot-setup-name"
            value={name}
            autoComplete="off"
            onChange={(event) => setName(event.target.value)}
          />
        </label>
        <label className="grid gap-1.5" htmlFor="bot-setup-purpose">
          <span className="text-sm font-medium">{gt("What it's for")}</span>
          <Textarea
            id="bot-setup-purpose"
            rows={2}
            value={purpose}
            placeholder={gt("One sentence, shown on its card.")}
            onChange={(event) => setPurpose(event.target.value)}
          />
        </label>
        <SaveRow saving={saving} error={error} onSave={() => void save()} />
      </div>
    </SettingsSection>
  );
}

function HomeFileEditor({
  botId,
  file,
  sectionId,
  title,
  description,
}: {
  readonly botId: string;
  readonly file: BotHomeFile;
  readonly sectionId: string;
  readonly title: string;
  readonly description: string;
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

  return (
    <SettingsSection id={`bot-setup-${sectionId}`} title={title}>
      <div className="space-y-2 px-3 py-4 sm:px-4">
        <p className="text-xs text-muted-foreground">{description}</p>
        <label className="sr-only" htmlFor={`bot-setup-file-${file}`}>
          {title}
        </label>
        {content === null && error === null ? (
          <p className="text-xs text-muted-foreground" role="status">
            {gt("Loading…")}
          </p>
        ) : (
          <Textarea
            id={`bot-setup-file-${file}`}
            className="min-h-40 font-mono text-xs"
            value={content ?? ""}
            disabled={content === null}
            onChange={(event) => setContent(event.target.value)}
          />
        )}
        <SaveRow
          saving={saving}
          dirty={content !== null && content !== savedContent}
          error={error}
          onSave={() => void save()}
        />
      </div>
    </SettingsSection>
  );
}

/** The bot's main model with its reasoning level, and the backups it switches to at a limit. */
function BrainSection({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const [main, setMain] = useState<ModelSelection>(() =>
    modelSelectionFromTask(bot.modelSelection),
  );
  const [backups, setBackups] = useState<ReadonlyArray<ModelSelection>>(() =>
    bot.fallback.models.map(modelSelectionFromTask),
  );
  const [waitForReset, setWaitForReset] = useState(bot.fallback.waitForReset);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      await updateBot({
        id: bot.id,
        modelSelection: taskModelSelection(main),
        fallback: { models: backups.map(taskModelSelection), waitForReset },
      });
    } catch (cause) {
      setError(errorText(cause));
    }
    setSaving(false);
  };

  const move = (index: number, by: -1 | 1) =>
    setBackups((current) => {
      const target = index + by;
      const moving = current[index];
      const other = current[target];
      if (moving === undefined || other === undefined) return current;
      const next = [...current];
      next[index] = other;
      next[target] = moving;
      return next;
    });

  return (
    <SettingsSection id="bot-setup-brain" title={gt("Model")}>
      <div className="space-y-5 px-3 py-4 sm:px-4">
        <div className="grid gap-1.5">
          <span className="text-sm font-medium">{gt("Main model")}</span>
          <p className="text-xs text-muted-foreground">
            {gt("The model the bot thinks with, and how hard it thinks.")}
          </p>
          <BotModelPicker value={main} onChange={setMain} ariaLabel={gt("Main model")} />
        </div>

        <div className="grid gap-2">
          <span className="text-sm font-medium">{gt("Backup models")}</span>
          <p className="text-xs text-muted-foreground">
            {gt(
              "When a model reaches its usage limit, the bot carries on with the next one here, then goes back to its main model once the limit resets.",
            )}
          </p>
          {backups.length === 0 ? null : (
            <ol className="grid gap-2">
              {backups.map((backup, index) => (
                <li
                  key={index}
                  className="flex flex-wrap items-center gap-2 rounded-xl border px-2.5 py-2"
                >
                  <span className="w-5 text-xs text-muted-foreground tabular-nums">
                    {index + 1}
                  </span>
                  <div className="min-w-0 flex-1">
                    <BotModelPicker
                      value={backup}
                      ariaLabel={gt("Backup model {number}", { number: index + 1 })}
                      onChange={(next) =>
                        setBackups((current) =>
                          current.map((entry, at) => (at === index ? next : entry)),
                        )
                      }
                    />
                  </div>
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={gt("Move up")}
                    disabled={index === 0}
                    onClick={() => move(index, -1)}
                  >
                    <ArrowUpIcon className="size-3.5" />
                  </Button>
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={gt("Move down")}
                    disabled={index === backups.length - 1}
                    onClick={() => move(index, 1)}
                  >
                    <ArrowDownIcon className="size-3.5" />
                  </Button>
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={gt("Remove backup")}
                    onClick={() => setBackups((current) => current.filter((_, at) => at !== index))}
                  >
                    <XIcon className="size-3.5" />
                  </Button>
                </li>
              ))}
            </ol>
          )}
          {backups.length >= MAX_BACKUPS ? null : (
            <Button
              size="sm"
              variant="outline"
              className="justify-self-start"
              onClick={() => setBackups((current) => [...current, main])}
            >
              <PlusIcon className="size-3.5" />
              {gt("Add a backup model")}
            </Button>
          )}
        </div>

        <div className="flex items-center justify-between gap-4">
          <div className="min-w-0">
            <p className="text-sm font-medium">{gt("Wait when every model is out")}</p>
            <p className="text-xs text-muted-foreground">
              {gt(
                "If all of them hit their limits, wait for the first one to reset (up to 6 hours) and finish the job, instead of stopping.",
              )}
            </p>
          </div>
          <Switch
            aria-label={gt("Wait when every model is out")}
            checked={waitForReset}
            onCheckedChange={(checked) => setWaitForReset(Boolean(checked))}
          />
        </div>
        <SaveRow saving={saving} error={error} onSave={() => void save()} />
      </div>
    </SettingsSection>
  );
}

function PermissionsSection({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const messages = useMessages();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const RuntimeIcon = runtimeModeConfig[bot.runtimeMode].icon;

  const save = async (runtimeMode: RuntimeMode) => {
    setSaving(true);
    setError(null);
    try {
      await updateBot({ id: bot.id, runtimeMode });
    } catch (cause) {
      setError(errorText(cause));
    }
    setSaving(false);
  };

  return (
    <SettingsSection id="bot-setup-permissions" title={gt("What it's allowed to do")}>
      <div className="space-y-2 px-3 py-4 sm:px-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0">
            <p className="text-sm font-medium">{gt("Permissions")}</p>
            <p className="text-xs text-muted-foreground">
              {gt("How much the bot may do on its own before it asks you.")}
            </p>
          </div>
          <Select
            value={bot.runtimeMode}
            onValueChange={(value) => {
              const mode = runtimeModeOptions.find((candidate) => candidate === value);
              if (mode !== undefined && mode !== bot.runtimeMode) void save(mode);
            }}
          >
            <SelectTrigger size="sm" aria-label={gt("Bot permissions")} disabled={saving}>
              <RuntimeIcon className="size-3.5 shrink-0 text-muted-foreground" />
              <SelectValue>{messages(runtimeModeConfig[bot.runtimeMode].label)}</SelectValue>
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
                        {messages(option.label)}
                      </span>
                      <span className="text-xs leading-4 text-muted-foreground">
                        {messages(option.description)}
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
      </div>
    </SettingsSection>
  );
}

const NOTIFICATION_FIELDS = [
  {
    key: "taskComplete",
    label: msg("When it finishes a job"),
    description: msg("It tells you what it did."),
  },
  {
    key: "needsYou",
    label: msg("When it needs you"),
    description: msg("It has a question it can't answer itself."),
  },
  {
    key: "couldNotFinish",
    label: msg("When it can't finish"),
    description: msg("A run failed or stopped short."),
  },
  {
    key: "native",
    label: msg("Desktop notifications"),
    description: msg("Also show them with your computer's own notifications."),
  },
] as const;

function NotificationsSection({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const messages = useMessages();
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
    <SettingsSection id="bot-setup-notifications" title={gt("Notifications")}>
      <div className="divide-y divide-border/50">
        {NOTIFICATION_FIELDS.map((field) => (
          <div
            key={field.key}
            className="flex items-center justify-between gap-4 px-3 py-3 sm:px-4"
          >
            <div className="min-w-0">
              <p className="text-sm font-medium">{messages(field.label)}</p>
              <p className="text-xs text-muted-foreground">{messages(field.description)}</p>
            </div>
            <Switch
              aria-label={messages(field.label)}
              checked={bot.notifications[field.key]}
              disabled={saving}
              onCheckedChange={(checked) =>
                void save({ ...bot.notifications, [field.key]: Boolean(checked) })
              }
            />
          </div>
        ))}
        <div className="flex flex-wrap items-center justify-between gap-4 px-3 py-3 sm:px-4">
          <div className="min-w-0">
            <p className="text-sm font-medium">{gt("Sound")}</p>
            <p className="text-xs text-muted-foreground">
              {gt("Play a sound when this bot notifies you.")}
            </p>
          </div>
          <div className="flex items-center gap-2">
            {bot.notifications.sound ? (
              <>
                <Select
                  value={bot.notifications.tone}
                  onValueChange={(value) => {
                    const tone = BOT_NOTIFICATION_TONES.find((candidate) => candidate === value);
                    if (tone === undefined) return;
                    playBotTone(tone);
                    void save({ ...bot.notifications, tone });
                  }}
                >
                  <SelectTrigger size="sm" aria-label={gt("Notification sound")} disabled={saving}>
                    <SelectValue>
                      {(value: string | null) =>
                        toneLabel(
                          (value ?? bot.notifications.tone) as BotNotificationTone,
                          messages,
                        )
                      }
                    </SelectValue>
                  </SelectTrigger>
                  <SelectPopup align="end" alignItemWithTrigger={false}>
                    {BOT_NOTIFICATION_TONES.map((tone) => (
                      <SelectItem key={tone} value={tone}>
                        {toneLabel(tone, messages)}
                      </SelectItem>
                    ))}
                  </SelectPopup>
                </Select>
                <Button
                  size="icon-sm"
                  variant="ghost"
                  aria-label={gt("Play sound")}
                  onClick={() => playBotTone(bot.notifications.tone)}
                >
                  <Volume2Icon className="size-4" />
                </Button>
              </>
            ) : null}
            <Switch
              aria-label={gt("Sound")}
              checked={bot.notifications.sound}
              disabled={saving}
              onCheckedChange={(checked) => {
                if (checked) playBotTone(bot.notifications.tone);
                void save({ ...bot.notifications, sound: Boolean(checked) });
              }}
            />
          </div>
        </div>
      </div>
      {error === null ? null : (
        <p role="alert" className="px-3 pt-2 text-xs text-destructive sm:px-4">
          {error}
        </p>
      )}
    </SettingsSection>
  );
}

const LIMIT_FIELDS = [
  {
    key: "maxRunsPerHour",
    label: msg("Runs per hour"),
    description: msg("Stops a busy trigger from running it over and over. 0 means no limit."),
    toInput: (value: number) => value,
    fromInput: (value: number) => value,
  },
  {
    key: "maxRuntimeSeconds",
    label: msg("Longest run, in minutes"),
    description: msg("A run that takes longer is stopped."),
    toInput: (value: number) => Math.round(value / 60),
    fromInput: (value: number) => value * 60,
  },
  {
    key: "maxConcurrentRuns",
    label: msg("Runs at the same time"),
    description: msg("0 means no limit."),
    toInput: (value: number) => value,
    fromInput: (value: number) => value,
  },
  {
    key: "stopAfterConsecutiveFailures",
    label: msg("Pause after this many failures in a row"),
    description: msg("0 never pauses it."),
    toInput: (value: number) => value,
    fromInput: (value: number) => value,
  },
] as const;

function LimitsSection({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const messages = useMessages();
  const [drafts, setDrafts] = useState<Readonly<Record<string, string>>>(() =>
    Object.fromEntries(
      LIMIT_FIELDS.map((field) => [field.key, String(field.toInput(bot.limits[field.key]))]),
    ),
  );
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async () => {
    const next: { -readonly [K in keyof BotLimits]: number } = { ...bot.limits };
    for (const field of LIMIT_FIELDS) {
      const value = Number(drafts[field.key]);
      if (!Number.isInteger(value) || value < 0) {
        setError(gt("Use whole numbers, 0 or more."));
        return;
      }
      next[field.key] = field.fromInput(value);
    }
    setSaving(true);
    setError(null);
    try {
      await updateBot({ id: bot.id, limits: next });
    } catch (cause) {
      setError(errorText(cause));
    }
    setSaving(false);
  };

  return (
    <SettingsSection id="bot-setup-limits" title={gt("Limits")}>
      <details className="group">
        <summary className="cursor-pointer list-none px-3 py-3 text-sm text-muted-foreground hover:text-foreground sm:px-4">
          {gt("Safety limits on how often and how long it runs")}
        </summary>
        <div className="space-y-3 px-3 pb-4 sm:px-4">
          {LIMIT_FIELDS.map((field) => (
            <label
              key={field.key}
              htmlFor={`bot-limit-${field.key}`}
              className="flex flex-wrap items-center justify-between gap-3"
            >
              <span className="min-w-0">
                <span className="block text-sm font-medium">{messages(field.label)}</span>
                <span className="block text-xs text-muted-foreground">
                  {messages(field.description)}
                </span>
              </span>
              <Input
                id={`bot-limit-${field.key}`}
                type="number"
                min={0}
                className="w-24"
                value={drafts[field.key] ?? ""}
                onChange={(event) =>
                  setDrafts((current) => ({ ...current, [field.key]: event.target.value }))
                }
              />
            </label>
          ))}
          <SaveRow saving={saving} error={error} onSave={() => void save()} />
        </div>
      </details>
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
    <SettingsSection id="bot-setup-danger" title={gt("Pause or delete")}>
      <div className="space-y-3 px-3 py-4 sm:px-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-xs text-muted-foreground">
            {bot.paused
              ? gt("Paused bots keep their chats and memory but don't run.")
              : gt("Pausing keeps its chats and memory but stops it from running.")}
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
