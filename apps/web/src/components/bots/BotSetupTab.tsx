import type {
  Bot,
  BotAvatar as BotAvatarValue,
  BotHomeFile,
  BotLimits,
  BotNotificationPolicy,
  BotNotificationTone,
} from "@kingscode/protocol";
import type { ModelSelection } from "@t3tools/contracts";
import { Link, useNavigate, useSearch } from "@tanstack/react-router";
import { msg, useGT, useMessages } from "gt-react";
import {
  ArrowDownIcon,
  ArrowUpIcon,
  CheckIcon,
  CopyIcon,
  PlusIcon,
  Volume2Icon,
  XIcon,
} from "lucide-react";
import { useEffect, useState } from "react";

import { useCopyToClipboard } from "../../hooks/useCopyToClipboard";
import { SettingsSection } from "../settings/settingsLayout";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Switch } from "../ui/switch";
import { Textarea } from "../ui/textarea";
import { ToggleGroup, ToggleGroupItem } from "../ui/toggle-group";
import { BotAvatarPicker } from "./BotAvatarPicker";
import { BotCapabilityMatrix } from "./BotCapabilityMatrix";
import { BotModelPicker, modelSelectionFromTask, taskModelSelection } from "./BotModelPicker";
import { BotSkillsSection } from "./BotSkillsSection";
import { BotTriggersTab } from "./BotTriggersTab";
import { type BotAvatarReaction, resolveBotAvatar } from "./botAvatar.logic";
import {
  addMemoryNote,
  parseMemoryNotes,
  parseSoulSections,
  removeMemoryNote,
  serializeSoulSections,
  type SoulSections,
} from "./botSetup.logic";
import { BOT_NOTIFICATION_TONES, playBotTone, toneLabel } from "./botSounds";
import { deleteBot, readBotHome, setBotPaused, updateBot, writeBotHome } from "./useBots";

/** The most backup models a bot may keep; the daemon refuses more. */
const MAX_BACKUPS = 3;

const SETUP_SECTIONS = [
  { id: "profile", label: msg("Profile") },
  { id: "instructions", label: msg("Instructions") },
  { id: "schedule", label: msg("Schedule") },
  { id: "notifications", label: msg("Notifications") },
  { id: "memory", label: msg("Memory") },
  { id: "skills", label: msg("Guides") },
  { id: "permissions", label: msg("Access") },
  { id: "brain", label: msg("AI model") },
  { id: "limits", label: msg("Safety") },
] as const;

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function scrollToSetupSection(section: string) {
  document
    .getElementById(`bot-setup-${section}`)
    ?.scrollIntoView({ behavior: "smooth", block: "start" });
}

export function BotSetupTab({
  onReaction,
  bot,
  bots,
}: {
  readonly bot: Bot;
  readonly onReaction: (reaction: BotAvatarReaction) => void;
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  readonly bots: ReadonlyArray<Bot>;
}) {
  const gt = useGT();
  const messages = useMessages();
  const search = useSearch({ from: "/_chat/bots" });

  useEffect(() => {
    if (search.section !== undefined) scrollToSetupSection(search.section);
  }, [search.section]);

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto w-full max-w-3xl space-y-8 px-1 pb-16 sm:px-2 [&>section]:scroll-mt-16">
        <nav
          aria-label={gt("Setup sections")}
          className="sticky top-0 z-10 flex gap-1.5 overflow-x-auto border-b border-border/60 bg-background/95 px-2 py-2.5 backdrop-blur supports-[backdrop-filter]:bg-background/85"
        >
          {SETUP_SECTIONS.map((section) => (
            <Button
              key={section.id}
              render={
                <Link
                  to="/bots"
                  search={{ bot: bot.id, tab: "setup", section: section.id }}
                  resetScroll={false}
                  onClick={() => {
                    if (search.section === section.id) scrollToSetupSection(section.id);
                  }}
                  activeProps={{ "aria-current": "location" }}
                />
              }
              size="xs"
              variant="ghost-muted"
              className="rounded-full border-border/60 bg-muted/35 px-2.5 data-[status=active]:border-primary/30 data-[status=active]:text-foreground"
            >
              {messages(section.label)}
            </Button>
          ))}
        </nav>
        <ProfileSection bot={bot} />
        <InstructionsSection botId={bot.id} />
        <SettingsSection id="bot-setup-schedule" title={gt("When it works")} variant="plain">
          <p className="px-3 text-xs text-muted-foreground sm:px-4">
            {gt(
              "Pick a schedule or event so this bot checks in automatically. Without one, it only works when you ask.",
            )}
          </p>
          <BotTriggersTab bot={bot} bots={bots} embedded />
        </SettingsSection>
        <NotificationsSection bot={bot} />
        <MemorySection botId={bot.id} />
        <BotSkillsSection bot={bot} bots={bots} />
        <BotCapabilityMatrix bot={bot} />
        <BrainSection bot={bot} />
        <LimitsSection bot={bot} />
        <DangerZoneSection bot={bot} onReaction={onReaction} />
        <BotHomeFooter path={bot.homePath} />
      </div>
    </div>
  );
}

function BotHomeFooter({ path }: { readonly path: string }) {
  const gt = useGT();
  const [error, setError] = useState<string | null>(null);
  const { copyToClipboard, isCopied } = useCopyToClipboard({
    onError: (cause) => setError(cause.message),
  });
  return (
    <footer className="px-3 sm:px-4">
      <details className="rounded-xl border border-border/60 bg-muted/20 px-3 py-2.5">
        <summary className="cursor-pointer list-none text-xs font-medium text-muted-foreground hover:text-foreground">
          {gt("Files on your computer")}
        </summary>
        <div className="mt-2.5 space-y-2">
          <p className="text-xs text-muted-foreground">
            {gt("Your bot's instructions, guides, and notes are stored in this folder.")}
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <code className="max-w-full rounded-full border border-border/70 bg-muted/45 px-3 py-1 font-mono text-xs break-all">
              {path}
            </code>
            <Button
              size="xs"
              variant="outline"
              className="rounded-full"
              onClick={() => {
                setError(null);
                copyToClipboard(path);
              }}
            >
              {isCopied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
              {isCopied ? gt("Copied") : gt("Copy path")}
            </Button>
          </div>
          {error === null ? null : (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          )}
        </div>
      </details>
    </footer>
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

function useBotHomeFile(botId: string, file: BotHomeFile) {
  const gt = useGT();
  const [savedContent, setSavedContent] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the bot's home file when the editor opens
  useEffect(() => {
    let active = true;
    readBotHome(botId, file)
      .then((result) => {
        if (active) setSavedContent(result.content);
      })
      .catch((cause: unknown) => {
        if (active) setError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [botId, file, attempt]);

  const retry = () => {
    setError(null);
    setAttempt((current) => current + 1);
  };

  const save = async (edit: string | ((latest: string) => string | null)) => {
    if (savedContent === null || saving) return false;
    setSaving(true);
    setSaved(false);
    setError(null);
    try {
      let next: string;
      if (typeof edit === "string") {
        next = edit;
      } else {
        const { content: latest } = await readBotHome(botId, file);
        const updated = edit(latest);
        if (updated === null) {
          setSavedContent(latest);
          setError(gt("Memory changed on disk. Review it before trying again."));
          setSaving(false);
          return false;
        }
        next = updated;
      }
      await writeBotHome(botId, file, next);
      setSavedContent(next);
      setSaved(true);
    } catch (cause) {
      setError(errorText(cause));
      setSaving(false);
      return false;
    }
    setSaving(false);
    return true;
  };

  return { savedContent, saving, saved, error, retry, save };
}

function HomeFileStatus({ dirty, saved }: { readonly dirty: boolean; readonly saved: boolean }) {
  const gt = useGT();
  return (
    <span
      role="status"
      className="ml-1.5 inline-flex items-center gap-1 text-xs text-muted-foreground"
    >
      {dirty ? (
        gt("Unsaved changes")
      ) : saved ? (
        <>
          <CheckIcon className="size-3.5 text-success" />
          {gt("Saved")}
        </>
      ) : null}
    </span>
  );
}

function HomeFileLoading({
  error,
  onRetry,
}: {
  readonly error: string | null;
  readonly onRetry: () => void;
}) {
  const gt = useGT();
  return error === null ? (
    <p role="status" className="text-xs text-muted-foreground">
      {gt("Loading…")}
    </p>
  ) : (
    <div className="flex items-center justify-between gap-2">
      <p role="alert" className="text-xs text-destructive">
        {error}
      </p>
      <Button size="xs" variant="outline" onClick={onRetry}>
        {gt("Retry")}
      </Button>
    </div>
  );
}

const SOUL_FIELDS = [
  { key: "purpose", label: msg("What it does") },
  { key: "howIWork", label: msg("How it works") },
  { key: "rules", label: msg("Boundaries (what not to do)") },
  { key: "style", label: msg("Tone & style") },
] as const;

function InstructionsSection({ botId }: { readonly botId: string }) {
  const gt = useGT();
  const messages = useMessages();
  const file = useBotHomeFile(botId, "soul");
  const [mode, setMode] = useState<"structured" | "raw">("structured");
  const [draft, setDraft] = useState<{ raw: string } | { sections: SoulSections } | null>(null);
  const sections =
    draft && "sections" in draft
      ? draft.sections
      : parseSoulSections(draft?.raw ?? file.savedContent ?? "");
  const content = draft && "raw" in draft ? draft.raw : serializeSoulSections(sections);
  const dirty = file.savedContent !== null && content !== file.savedContent;

  return (
    <SettingsSection
      id="bot-setup-instructions"
      title={gt("Instructions")}
      titleAction={<HomeFileStatus dirty={dirty} saved={file.saved} />}
      headerAction={
        <ToggleGroup
          aria-label={gt("Instructions editor")}
          value={[mode]}
          onValueChange={([next]) => {
            if (next === "raw" || next === "structured") setMode(next);
          }}
        >
          <ToggleGroupItem value="structured">{gt("Simple")}</ToggleGroupItem>
          <ToggleGroupItem value="raw">{gt("Markdown")}</ToggleGroupItem>
        </ToggleGroup>
      }
    >
      <div className="space-y-3 px-3 py-4 sm:px-4">
        <p className="text-xs text-muted-foreground">
          {gt("Tell the bot who it is, how it should help, and any rules to follow.")}
        </p>
        {file.savedContent === null ? (
          <HomeFileLoading error={file.error} onRetry={file.retry} />
        ) : (
          <>
            {mode === "raw" ? (
              <Textarea
                aria-label={gt("Instructions Markdown")}
                className="min-h-48 font-mono text-xs"
                value={content}
                disabled={file.saving}
                onChange={(event) => setDraft({ raw: event.target.value })}
              />
            ) : (
              <div className="space-y-3">
                {sections.hasCustomSections ? (
                  <p className="rounded-lg border border-border/60 bg-muted/35 px-3 py-2 text-xs text-muted-foreground">
                    {gt(
                      "Extra custom notes are preserved. Switch to Markdown to edit the full file.",
                    )}
                  </p>
                ) : null}
                {SOUL_FIELDS.map((field) => (
                  <label key={field.key} className="grid gap-1.5 text-sm font-medium">
                    {messages(field.label)}
                    <Textarea
                      rows={2}
                      value={sections[field.key]}
                      disabled={file.saving}
                      onChange={(event) =>
                        setDraft({ sections: { ...sections, [field.key]: event.target.value } })
                      }
                    />
                  </label>
                ))}
              </div>
            )}
            <SaveRow
              saving={file.saving}
              dirty={dirty}
              error={file.error}
              onSave={() => {
                void file.save(content).then((ok) => {
                  if (ok) setDraft(null);
                });
              }}
            />
          </>
        )}
      </div>
    </SettingsSection>
  );
}

function MemorySection({ botId }: { readonly botId: string }) {
  const gt = useGT();
  const file = useBotHomeFile(botId, "memory");
  const [mode, setMode] = useState<"notes" | "raw">("notes");
  const [draft, setDraft] = useState<string | null>(null);
  const [note, setNote] = useState("");
  const content = draft ?? file.savedContent ?? "";
  const parsed = parseMemoryNotes(content);
  const dirty = file.savedContent !== null && content !== file.savedContent;

  const remember = async () => {
    if (!note.trim()) return;
    const saved = await file.save((latest) => {
      if (dirty && latest !== file.savedContent) return null;
      return addMemoryNote(dirty ? content : latest, note);
    });
    if (saved) {
      setDraft(null);
      setNote("");
    }
  };

  const forget = async (index: number) => {
    const saved = await file.save((latest) => {
      if (dirty && latest !== file.savedContent) return null;
      if (!dirty && latest !== file.savedContent) {
        const latestNotes = parseMemoryNotes(latest).notes;
        if (
          latestNotes.length !== parsed.notes.length ||
          latestNotes.some((entry, at) => entry !== parsed.notes[at])
        )
          return null;
      }
      return removeMemoryNote(dirty ? content : latest, index);
    });
    if (saved) setDraft(null);
  };

  return (
    <SettingsSection
      id="bot-setup-memory"
      title={gt("Memory")}
      titleAction={<HomeFileStatus dirty={dirty} saved={file.saved} />}
      headerAction={
        <ToggleGroup
          aria-label={gt("Memory editor")}
          value={[mode]}
          onValueChange={([next]) => {
            if (next === "raw" || next === "notes") setMode(next);
          }}
        >
          <ToggleGroupItem value="notes">{gt("List")}</ToggleGroupItem>
          <ToggleGroupItem value="raw">{gt("Markdown")}</ToggleGroupItem>
        </ToggleGroup>
      }
    >
      <div className="space-y-3 px-3 py-4 sm:px-4">
        <p className="text-xs text-muted-foreground">
          {gt(
            "Notes your bot remembers between conversations so you don't have to repeat yourself.",
          )}
        </p>
        {file.savedContent === null ? (
          <HomeFileLoading error={file.error} onRetry={file.retry} />
        ) : (
          <>
            {mode === "raw" ? (
              <Textarea
                aria-label={gt("Memory Markdown")}
                className="min-h-40 font-mono text-xs"
                value={content}
                disabled={file.saving}
                onChange={(event) => setDraft(event.target.value)}
              />
            ) : (
              <>
                {parsed.notes.length > 0 ? (
                  <ul className="space-y-1.5">
                    {parsed.notes.map((entry, index) => (
                      <li
                        key={`${parsed.noteLines[index]}:${entry}`}
                        className="flex items-center justify-between gap-3 rounded-xl border border-border/65 bg-muted/30 py-1 pr-1.5 pl-3 text-sm"
                      >
                        <span className="min-w-0 break-words">{entry}</span>
                        <Button
                          size="icon-xs"
                          variant="ghost-muted"
                          aria-label={gt("Remove note: {note}", { note: entry })}
                          disabled={file.saving}
                          onClick={() => void forget(index)}
                        >
                          <XIcon className="size-3.5" />
                        </Button>
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p className="text-sm text-muted-foreground">{gt("No notes yet.")}</p>
                )}
                {dirty ? (
                  <p className="text-xs text-muted-foreground">
                    {gt("Adding or removing a note also saves your Markdown changes.")}
                  </p>
                ) : null}
                <form
                  className="flex flex-wrap gap-2"
                  onSubmit={(event) => {
                    event.preventDefault();
                    void remember();
                  }}
                >
                  <Input
                    aria-label={gt("New memory note")}
                    className="min-w-40 flex-1"
                    value={note}
                    autoComplete="off"
                    placeholder={gt("Add something to remember…")}
                    readOnly={file.saving}
                    onChange={(event) => setNote(event.target.value)}
                  />
                  <Button
                    type="submit"
                    size="sm"
                    variant="outline"
                    disabled={file.saving || !note.trim()}
                    className="self-center"
                  >
                    <PlusIcon className="size-3.5" />
                    {file.saving ? gt("Saving…") : gt("Remember")}
                  </Button>
                </form>
              </>
            )}
            {mode === "raw" || dirty ? (
              <SaveRow
                saving={file.saving}
                dirty={dirty}
                error={file.error}
                onSave={() => {
                  void file
                    .save((latest) => (latest === file.savedContent ? content : null))
                    .then((ok) => {
                      if (ok) setDraft(null);
                    });
                }}
              />
            ) : file.error === null ? null : (
              <p role="alert" className="text-xs text-destructive">
                {file.error}
              </p>
            )}
          </>
        )}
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
    <SettingsSection id="bot-setup-brain" title={gt("AI model")}>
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

function DangerZoneSection({
  bot,
  onReaction,
}: {
  readonly bot: Bot;
  readonly onReaction: (reaction: BotAvatarReaction) => void;
}) {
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
            onPointerEnter={() => onReaction("worried")}
            onPointerLeave={() => onReaction("none")}
            onFocus={() => onReaction("worried")}
            onBlur={() => onReaction("none")}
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
