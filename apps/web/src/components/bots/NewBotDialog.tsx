/**
 * The New bot flow, one question per step: what to start from, who the bot is, what it thinks
 * with, and when it works. One sentence or a template prefills every step; a template's
 * triggers are listed with switches, so the owner decides right here which of them start on.
 * Quick create on the profile step skips the rest with the default model and permissions.
 */
import type { BotAvatar as BotAvatarValue, BotTemplate } from "@kingscode/protocol";
import type { ModelSelection, RuntimeMode } from "@t3tools/contracts";
import { useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { CalendarClockIcon, CheckIcon, PlusIcon, SparklesIcon, ZapIcon } from "lucide-react";
import { type FormEvent, useCallback, useEffect, useState } from "react";

import { usePrimarySettings } from "../../hooks/useSettings";
import { cn } from "../../lib/utils";
import { runtimeModeConfig, runtimeModeOptions } from "../chat/runtimeModeConfig";
import { scheduledTaskDefaultModel } from "../settings/scheduledTasksSettings.logic";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Switch } from "../ui/switch";
import { Textarea } from "../ui/textarea";
import { BotAvatar } from "./BotAvatar";
import { BotAvatarPicker } from "./BotAvatarPicker";
import { BotModelPicker, taskModelSelection, useBotModelChoices } from "./BotModelPicker";
import { BOT_AVATAR_COLORS, hashString } from "./botAvatar.logic";
import { draftBotFromPrompt } from "./botQuickDraft.logic";
import { groupBotTemplates, templateCategoryLabel } from "./botTemplates.logic";
import { eventTriggerDescription, scheduleDescription } from "./botTriggers.logic";
import { createBot, listBotTemplates } from "./useBots";

type Step = "pick" | "profile" | "model" | "schedule";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

const CARD_CLASS =
  "flex w-full items-start gap-3 rounded-xl border p-3 text-left transition-colors hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";

/** A new blank bot's avatar: a face in a color picked from its name, so it isn't always the same. */
function blankAvatar(): BotAvatarValue {
  const seed = Math.floor(Math.random() * 10_000);
  return {
    style: "face",
    color: BOT_AVATAR_COLORS[hashString(String(seed)) % BOT_AVATAR_COLORS.length] ?? "#6366f1",
    seed,
  };
}

export function NewBotDialog({
  open,
  initialTemplateId,
  onOpenChange,
}: {
  readonly open: boolean;
  /** Opens at this template's details instead of the gallery. */
  readonly initialTemplateId?: string;
  readonly onOpenChange: (open: boolean) => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const defaultRuntimeMode = usePrimarySettings((settings) => settings.defaultRuntimeMode);
  const { settings, entries } = useBotModelChoices();
  const [step, setStep] = useState<Step>("pick");
  const [template, setTemplate] = useState<BotTemplate | null>(null);
  const [templates, setTemplates] = useState<ReadonlyArray<BotTemplate> | null>(null);
  const [templatesError, setTemplatesError] = useState<string | null>(null);
  const [templatesAttempt, setTemplatesAttempt] = useState(0);
  const [name, setName] = useState("");
  const [purpose, setPurpose] = useState("");
  const [avatar, setAvatar] = useState<BotAvatarValue>(blankAvatar);
  /** The starter `SOUL.md` a drafted bot brings; null leaves the daemon's default. */
  const [soul, setSoul] = useState<string | null>(null);
  const [sentence, setSentence] = useState("");
  const [model, setModel] = useState<ModelSelection | null>(null);
  const [backup, setBackup] = useState<ModelSelection | null>(null);
  const [runtimeMode, setRuntimeMode] = useState<RuntimeMode>(defaultRuntimeMode);
  const [enabledTriggers, setEnabledTriggers] = useState<ReadonlySet<string>>(() => new Set());
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const RuntimeIcon = runtimeModeConfig[runtimeMode].icon;
  const defaultModel = scheduledTaskDefaultModel(settings, null, entries);
  const shownModel = model ?? defaultModel;

  /** Moves on from the gallery, prefilled from the template or emptied for a blank bot. */
  const pick = useCallback((picked: BotTemplate | null) => {
    setTemplate(picked);
    setName(picked?.name ?? "");
    setPurpose(picked?.summary ?? "");
    setAvatar(picked?.avatar ?? blankAvatar());
    setSoul(null);
    // Everything a template brings starts on: the owner sees each one in the last step.
    setEnabledTriggers(
      new Set([
        ...(picked?.schedules.map((schedule) => schedule.title) ?? []),
        ...(picked?.eventTriggers.map((trigger) => trigger.name) ?? []),
      ]),
    );
    setError(null);
    setStep("profile");
  }, []);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the gallery from the daemon each time the dialog opens or Retry is pressed
  useEffect(() => {
    if (!open) return;
    let active = true;
    setTemplatesError(null);
    listBotTemplates()
      .then((result) => {
        if (!active) return;
        setTemplates(result);
        const initial =
          initialTemplateId === undefined
            ? undefined
            : result.find((candidate) => candidate.id === initialTemplateId);
        if (initial !== undefined) pick(initial);
      })
      .catch((cause: unknown) => {
        if (active) setTemplatesError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [open, templatesAttempt, initialTemplateId, pick]);

  /** Moves on from the gallery with a blank bot prefilled from one sentence. */
  const draft = (description: string) => {
    const drafted = draftBotFromPrompt(description);
    if (drafted === null) {
      setError(gt("Describe the bot in a sentence first."));
      return;
    }
    setSentence(description);
    setTemplate(null);
    setName(drafted.name);
    setPurpose(drafted.purpose);
    setAvatar(drafted.avatar);
    setSoul(drafted.soul);
    setEnabledTriggers(new Set());
    setError(null);
    setStep("profile");
  };

  const submitSentence = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    draft(sentence);
  };

  const examples = [
    gt("Watch main for risky auth changes"),
    gt("Summarize yesterday's PRs every morning"),
    gt("Clean stale git branches on Fridays"),
  ];

  const close = (next: boolean) => {
    if (!next) {
      setStep("pick");
      setTemplate(null);
      setName("");
      setPurpose("");
      setAvatar(blankAvatar());
      setSoul(null);
      setSentence("");
      setModel(null);
      setBackup(null);
      setEnabledTriggers(new Set());
      setError(null);
      setSaving(false);
    }
    onOpenChange(next);
  };

  const triggerCount =
    template === null ? 0 : template.schedules.length + template.eventTriggers.length;
  const steps: ReadonlyArray<Step> =
    triggerCount === 0 ? ["pick", "profile", "model"] : ["pick", "profile", "model", "schedule"];
  const stepIndex = steps.indexOf(step);
  const isLast = stepIndex === steps.length - 1;

  const next = () => {
    if (step === "profile" && name.trim().length === 0) {
      setError(gt("Give the bot a name."));
      return;
    }
    setError(null);
    const following = steps[stepIndex + 1];
    if (following !== undefined) setStep(following);
  };

  const back = () => {
    setError(null);
    const previous = steps[stepIndex - 1];
    if (previous !== undefined) setStep(previous);
  };

  const create = async () => {
    const trimmedName = name.trim();
    if (trimmedName.length === 0) {
      setStep("profile");
      setError(gt("Give the bot a name."));
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const bot = await createBot({
        name: trimmedName,
        avatar,
        runtimeMode,
        ...(purpose.trim().length === 0 ? {} : { purpose: purpose.trim() }),
        ...(soul === null || soul.trim().length === 0 ? {} : { soul }),
        ...(shownModel === null ? {} : { modelSelection: taskModelSelection(shownModel) }),
        ...(backup === null
          ? {}
          : { fallback: { models: [taskModelSelection(backup)], waitForReset: true } }),
        ...(template === null
          ? {}
          : { templateId: template.id, enabledTemplateTriggers: [...enabledTriggers] }),
      });
      close(false);
      void navigate({ to: "/bots", search: { bot: bot.id, tab: "overview" } });
    } catch (cause) {
      setError(errorText(cause));
      setSaving(false);
    }
  };

  const toggleTrigger = (triggerName: string, on: boolean) =>
    setEnabledTriggers((current) => {
      const updated = new Set(current);
      if (on) updated.add(triggerName);
      else updated.delete(triggerName);
      return updated;
    });

  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogPopup className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>
            {step === "pick"
              ? gt("New bot")
              : step === "profile"
                ? gt("Who is it?")
                : step === "model"
                  ? gt("How does it think?")
                  : gt("When should it work?")}
          </DialogTitle>
          <DialogDescription>
            {step === "pick"
              ? gt("Describe it in a sentence, start from a ready-made bot, or from scratch.")
              : step === "profile"
                ? gt("A name, a face, and what it's for.")
                : step === "model"
                  ? gt("Pick its model, and a backup for when that one hits its limit.")
                  : gt("These come with the template. Turn off any you don't want.")}
          </DialogDescription>
          {step === "pick" ? null : (
            <ol className="flex items-center gap-1.5 pt-1" aria-label={gt("Steps")}>
              {steps.slice(1).map((entry, index) => (
                <li
                  key={entry}
                  aria-current={entry === step ? "step" : undefined}
                  className={cn(
                    "h-1 flex-1 rounded-full bg-muted transition-colors",
                    index + 1 <= stepIndex && "bg-primary",
                  )}
                />
              ))}
            </ol>
          )}
        </DialogHeader>

        {step === "pick" ? (
          <DialogPanel className="space-y-5">
            <form
              className="space-y-2 rounded-xl border border-primary/30 bg-primary/5 p-3"
              onSubmit={submitSentence}
            >
              <label className="grid gap-1.5" htmlFor="new-bot-sentence">
                <span className="flex items-center gap-1.5 text-sm font-medium">
                  <SparklesIcon aria-hidden="true" className="size-3.5 text-primary" />
                  {gt("Describe a bot in one sentence")}
                </span>
              </label>
              <div className="flex gap-2">
                <Input
                  id="new-bot-sentence"
                  className="flex-1"
                  value={sentence}
                  placeholder={gt("e.g. Tell me when a deploy to staging fails")}
                  autoComplete="off"
                  onChange={(event) => setSentence(event.target.value)}
                />
                <Button type="submit" disabled={sentence.trim().length === 0}>
                  {gt("Draft bot")}
                </Button>
              </div>
              <div className="flex flex-wrap gap-1.5">
                {examples.map((example) => (
                  <button
                    key={example}
                    type="button"
                    className="rounded-full border bg-card px-2 py-0.5 text-2xs text-muted-foreground transition-colors hover:border-foreground/20 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    onClick={() => draft(example)}
                  >
                    {example}
                  </button>
                ))}
              </div>
            </form>
            <button type="button" className={CARD_CLASS} onClick={() => pick(null)}>
              <span className="flex size-10 shrink-0 items-center justify-center rounded-full border border-dashed">
                <PlusIcon aria-hidden="true" className="size-4 text-muted-foreground" />
              </span>
              <span className="min-w-0 flex-1">
                <span className="block text-sm font-medium">{gt("Start from scratch")}</span>
                <span className="block text-xs text-muted-foreground">
                  {gt("Describe the job in your own words.")}
                </span>
              </span>
            </button>
            {templatesError === null ? null : (
              <div
                className="flex flex-wrap items-center gap-2 text-xs text-destructive"
                role="alert"
              >
                <span>{templatesError}</span>
                <Button
                  size="xs"
                  variant="outline"
                  onClick={() => setTemplatesAttempt((attempt) => attempt + 1)}
                >
                  {gt("Retry")}
                </Button>
              </div>
            )}
            {templates === null ? (
              templatesError === null ? (
                <p className="text-xs text-muted-foreground" role="status">
                  {gt("Loading templates…")}
                </p>
              ) : null
            ) : (
              groupBotTemplates(templates).map((group) => (
                <section key={group.category} className="space-y-2">
                  <h3 className="text-xs font-semibold text-muted-foreground">
                    {templateCategoryLabel(group.category, messages)}
                  </h3>
                  <div className="grid gap-2 sm:grid-cols-2">
                    {group.templates.map((entry) => (
                      <button
                        key={entry.id}
                        type="button"
                        className={CARD_CLASS}
                        onClick={() => pick(entry)}
                      >
                        <BotAvatar avatar={entry.avatar} size="md" still />
                        <span className="min-w-0 flex-1">
                          <span className="block text-sm font-medium">{entry.name}</span>
                          <span className="line-clamp-2 block text-xs text-muted-foreground">
                            {entry.summary}
                          </span>
                          <span className="mt-1 flex items-center gap-1 text-2xs text-muted-foreground">
                            <CalendarClockIcon aria-hidden="true" className="size-3" />
                            {entry.wakesOn}
                          </span>
                        </span>
                      </button>
                    ))}
                  </div>
                </section>
              ))
            )}
          </DialogPanel>
        ) : step === "profile" ? (
          <DialogPanel className="space-y-4">
            <BotAvatarPicker value={avatar} onChange={setAvatar} disabled={saving} />
            <label className="grid gap-1.5" htmlFor="new-bot-name">
              <span className="text-sm font-medium">{gt("Name")}</span>
              <Input
                id="new-bot-name"
                value={name}
                placeholder={gt("e.g. Deploy watcher")}
                autoComplete="off"
                autoFocus
                onChange={(event) => setName(event.target.value)}
              />
            </label>
            <label className="grid gap-1.5" htmlFor="new-bot-purpose">
              <span className="text-sm font-medium">{gt("What's its job?")}</span>
              <Textarea
                id="new-bot-purpose"
                rows={3}
                value={purpose}
                placeholder={gt(
                  "e.g. Every morning, check last night's deploys and tell me if anything broke.",
                )}
                onChange={(event) => setPurpose(event.target.value)}
              />
            </label>
            {soul === null ? null : (
              <label className="grid gap-1.5" htmlFor="new-bot-soul">
                <span className="text-sm font-medium">{gt("Starter SOUL.md")}</span>
                <span className="text-xs text-muted-foreground">
                  {gt("Drafted from your sentence. The bot keeps refining it as it learns.")}
                </span>
                <Textarea
                  id="new-bot-soul"
                  rows={6}
                  className="font-mono text-xs"
                  value={soul}
                  onChange={(event) => setSoul(event.target.value)}
                />
              </label>
            )}
          </DialogPanel>
        ) : step === "model" ? (
          <DialogPanel className="space-y-5">
            <div className="grid gap-1.5">
              <span className="text-sm font-medium">{gt("Model and reasoning")}</span>
              {shownModel === null ? (
                <p className="text-xs text-muted-foreground">
                  {gt("No model is ready yet. The bot uses your default agent.")}
                </p>
              ) : (
                <BotModelPicker
                  value={shownModel}
                  onChange={setModel}
                  ariaLabel={gt("Bot model")}
                />
              )}
            </div>
            <div className="grid gap-1.5">
              <span className="text-sm font-medium">{gt("Backup model")}</span>
              <p className="text-xs text-muted-foreground">
                {gt("Used when the main model hits its usage limit, so the bot keeps working.")}
              </p>
              {backup === null ? (
                <Button
                  size="sm"
                  variant="outline"
                  className="justify-self-start"
                  disabled={shownModel === null}
                  onClick={() => setBackup(shownModel)}
                >
                  <PlusIcon className="size-3.5" />
                  {gt("Add a backup")}
                </Button>
              ) : (
                <div className="flex flex-wrap items-center gap-2">
                  <BotModelPicker
                    value={backup}
                    onChange={setBackup}
                    ariaLabel={gt("Backup model")}
                  />
                  <Button size="xs" variant="ghost" onClick={() => setBackup(null)}>
                    {gt("Remove")}
                  </Button>
                </div>
              )}
            </div>
            <div className="grid gap-1.5">
              <span className="text-sm font-medium">{gt("Permissions")}</span>
              <Select
                value={runtimeMode}
                onValueChange={(value) => {
                  const mode = runtimeModeOptions.find((candidate) => candidate === value);
                  if (mode !== undefined) setRuntimeMode(mode);
                }}
              >
                <SelectTrigger aria-label={gt("New bot permissions")}>
                  <RuntimeIcon className="size-3.5 shrink-0 text-muted-foreground" />
                  <SelectValue>{messages(runtimeModeConfig[runtimeMode].label)}</SelectValue>
                </SelectTrigger>
                <SelectPopup alignItemWithTrigger={false}>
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
          </DialogPanel>
        ) : (
          <DialogPanel className="space-y-2">
            {template?.schedules.map((schedule) => (
              <TriggerChoice
                key={schedule.title}
                icon="schedule"
                title={schedule.title}
                when={
                  schedule.schedule.type === "webhook"
                    ? gt("When its webhook is called")
                    : scheduleDescription(
                        schedule.schedule.type === "fixed_time"
                          ? {
                              type: "fixed_time",
                              weekdays: schedule.schedule.weekdays,
                              timeOfDay: schedule.schedule.timeOfDay,
                            }
                          : schedule.schedule.type === "interval"
                            ? { type: "interval", everyMs: schedule.schedule.everyMs }
                            : { type: "once", runAt: schedule.schedule.runAt },
                        messages,
                      )
                }
                on={enabledTriggers.has(schedule.title)}
                onChange={(on) => toggleTrigger(schedule.title, on)}
              />
            ))}
            {template?.eventTriggers.map((trigger) => (
              <TriggerChoice
                key={trigger.name}
                icon="event"
                title={trigger.name}
                when={eventTriggerDescription(trigger.trigger, messages)}
                on={enabledTriggers.has(trigger.name)}
                onChange={(on) => toggleTrigger(trigger.name, on)}
              />
            ))}
            <p className="pt-1 text-xs text-muted-foreground">
              {gt("You can change these any time in the bot's Setup.")}
            </p>
          </DialogPanel>
        )}

        {error === null ? null : (
          <p role="alert" className="px-6 text-xs text-destructive">
            {error}
          </p>
        )}
        <DialogFooter>
          {step === "pick" ? (
            <Button variant="outline" onClick={() => close(false)}>
              {gt("Cancel")}
            </Button>
          ) : (
            <Button variant="outline" disabled={saving} onClick={back}>
              {gt("Back")}
            </Button>
          )}
          {step === "profile" && !isLast ? (
            <Button
              variant="outline"
              disabled={saving}
              title={gt("Create it now with the default model and permissions")}
              onClick={() => void create()}
            >
              <ZapIcon className="size-3.5" />
              {saving ? gt("Creating…") : gt("Quick create")}
            </Button>
          ) : null}
          {step === "pick" ? null : isLast ? (
            <Button disabled={saving} onClick={() => void create()}>
              <CheckIcon className="size-3.5" />
              {saving ? gt("Creating…") : gt("Create bot")}
            </Button>
          ) : (
            <Button onClick={next}>{gt("Next")}</Button>
          )}
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}

function TriggerChoice({
  icon,
  title,
  when,
  on,
  onChange,
}: {
  readonly icon: "schedule" | "event";
  readonly title: string;
  readonly when: string;
  readonly on: boolean;
  readonly onChange: (on: boolean) => void;
}) {
  const Icon = icon === "schedule" ? CalendarClockIcon : ZapIcon;
  return (
    <label className="flex items-center gap-3 rounded-xl border px-3 py-2.5">
      <Icon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1">
        <span className="block text-sm font-medium">{title}</span>
        <span className="block text-xs text-muted-foreground">{when}</span>
      </span>
      <Switch
        checked={on}
        onCheckedChange={(checked) => onChange(Boolean(checked))}
        aria-label={title}
      />
    </label>
  );
}
