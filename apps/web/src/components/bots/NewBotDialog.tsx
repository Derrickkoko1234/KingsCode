/**
 * The New bot flow: start by describing what you want in a sentence or picking a ready-made
 * helper (filtered by Everyday, Planning, Coding, Releases, or All). The next step lets you
 * customize the look, name, job, and a one-tap schedule — then create immediately, or open
 * "More options" for AI model, backup, and permissions.
 */
import type {
  BotAvatar as BotAvatarValue,
  BotTemplate,
  BotTemplateCategory,
  ScheduledTaskUpsertSchedule,
} from "@kingscode/protocol";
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
import { draftBotFromPrompt, type DraftedSchedule } from "./botQuickDraft.logic";
import {
  groupBotTemplates,
  TEMPLATE_CATEGORY_ORDER,
  templateCategoryLabel,
} from "./botTemplates.logic";
import { eventTriggerDescription, scheduleDescription } from "./botTriggers.logic";
import { createBot, listBotTemplates, upsertBotSchedule } from "./useBots";

type Step = "pick" | "profile" | "model" | "schedule";
type GalleryFilter = "all" | BotTemplateCategory;
type QuickScheduleChoice = "none" | "drafted" | "weekday_morning" | "friday_afternoon";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

const CARD_CLASS =
  "flex w-full items-start gap-3 rounded-xl border p-3 text-left transition-colors hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";

/** A new blank bot's avatar: a friendly face in a color picked from its seed. */
function blankAvatar(): BotAvatarValue {
  const seed = Math.floor(Math.random() * 10_000);
  return {
    style: "face",
    color: BOT_AVATAR_COLORS[hashString(String(seed)) % BOT_AVATAR_COLORS.length] ?? "#6366f1",
    seed,
  };
}

function quickSchedulePayload(
  choice: QuickScheduleChoice,
  drafted: DraftedSchedule | null,
): { readonly title: string; readonly schedule: ScheduledTaskUpsertSchedule } | null {
  switch (choice) {
    case "none":
      return null;
    case "drafted":
      return drafted === null ? null : { title: drafted.title, schedule: drafted.schedule };
    case "weekday_morning":
      return {
        title: "Morning check-in",
        schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] },
      };
    case "friday_afternoon":
      return {
        title: "Friday check-in",
        schedule: { type: "fixed_time", timeOfDay: "16:00", weekdays: [5] },
      };
  }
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
  const [galleryFilter, setGalleryFilter] = useState<GalleryFilter>("personal");
  const [template, setTemplate] = useState<BotTemplate | null>(null);
  const [templates, setTemplates] = useState<ReadonlyArray<BotTemplate> | null>(null);
  const [templatesError, setTemplatesError] = useState<string | null>(null);
  const [templatesAttempt, setTemplatesAttempt] = useState(0);
  const [name, setName] = useState("");
  const [purpose, setPurpose] = useState("");
  const [avatar, setAvatar] = useState<BotAvatarValue>(blankAvatar);
  /** The starter instructions a drafted bot brings; null leaves the daemon's default. */
  const [soul, setSoul] = useState<string | null>(null);
  const [draftedSchedule, setDraftedSchedule] = useState<DraftedSchedule | null>(null);
  const [quickSchedule, setQuickSchedule] = useState<QuickScheduleChoice>("none");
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
    setDraftedSchedule(null);
    setQuickSchedule("none");
    // Everything a template brings starts on so the bot works right away.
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

  /** Moves on from the gallery with a bot prefilled from one sentence, including detected timing. */
  const draft = (description: string) => {
    const drafted = draftBotFromPrompt(description);
    if (drafted === null) {
      setError(gt("Describe what you need help with in a sentence first."));
      return;
    }
    setSentence(description);
    setTemplate(null);
    setName(drafted.name);
    setPurpose(drafted.purpose);
    setAvatar(drafted.avatar);
    setSoul(drafted.soul);
    setDraftedSchedule(drafted.schedule);
    setQuickSchedule(drafted.schedule === null ? "none" : "drafted");
    setEnabledTriggers(new Set());
    setError(null);
    setStep("profile");
  };

  const submitSentence = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    draft(sentence);
  };

  const examples = [
    gt("Send me a short morning summary every weekday"),
    gt("Remind me to follow up on open tasks every Friday"),
    gt("Keep my notes and docs organized and up to date"),
  ];

  const close = (next: boolean) => {
    if (!next) {
      setStep("pick");
      setGalleryFilter("personal");
      setTemplate(null);
      setName("");
      setPurpose("");
      setAvatar(blankAvatar());
      setSoul(null);
      setDraftedSchedule(null);
      setQuickSchedule("none");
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
      const trimmedPurpose = purpose.trim();
      const bot = await createBot({
        name: trimmedName,
        avatar,
        runtimeMode,
        ...(trimmedPurpose.length === 0 ? {} : { purpose: trimmedPurpose }),
        ...(soul === null || soul.trim().length === 0 ? {} : { soul }),
        ...(shownModel === null ? {} : { modelSelection: taskModelSelection(shownModel) }),
        ...(backup === null
          ? {}
          : { fallback: { models: [taskModelSelection(backup)], waitForReset: true } }),
        ...(template === null
          ? {}
          : { templateId: template.id, enabledTemplateTriggers: [...enabledTriggers] }),
      });
      // When the user drafted or chose a quick schedule for a custom bot, wire it up right away
      // so "every weekday" actually runs on weekdays instead of landing unscheduled.
      const customSchedule =
        template === null ? quickSchedulePayload(quickSchedule, draftedSchedule) : null;
      if (customSchedule !== null) {
        const taskPrompt =
          trimmedPurpose.length > 0
            ? `${trimmedPurpose}\n\nIf there is nothing worth telling the owner, reply with [[kingscode:quiet]].`
            : "Do your regular check-in and share a short update. If there is nothing worth telling the owner, reply with [[kingscode:quiet]].";
        await upsertBotSchedule({
          botId: bot.id,
          title: customSchedule.title,
          prompt: taskPrompt,
          enabled: true,
          schedule: customSchedule.schedule,
          runsIn: "new_chat",
          resultsTo: "notification",
        }).catch(() => undefined);
      }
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

  const groupedTemplates = templates === null ? [] : groupBotTemplates(templates);
  const visibleGroups =
    galleryFilter === "all"
      ? groupedTemplates
      : groupedTemplates.filter((group) => group.category === galleryFilter);

  const filterLabel = (filter: GalleryFilter) => {
    if (filter === "all") return gt("All");
    if (filter === "personal") return gt("Everyday");
    return templateCategoryLabel(filter, messages);
  };

  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogPopup className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>
            {step === "pick"
              ? gt("New bot")
              : step === "profile"
                ? gt("Meet your new bot")
                : step === "model"
                  ? gt("AI model & permissions")
                  : gt("When should it work?")}
          </DialogTitle>
          <DialogDescription>
            {step === "pick"
              ? gt("Describe what you need in a sentence, or pick a ready-made helper.")
              : step === "profile"
                ? gt("Give it a look, a name, and a job. You can adjust anything later.")
                : step === "model"
                  ? gt("Choose which AI model powers it and how much it can do on its own.")
                  : gt("Choose which automatic schedules start turned on.")}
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
                  {gt("What would you like help with?")}
                </span>
              </label>
              <div className="flex gap-2">
                <Input
                  id="new-bot-sentence"
                  className="flex-1"
                  value={sentence}
                  placeholder={gt("e.g. Send me a short morning recap every weekday at 9am")}
                  autoComplete="off"
                  onChange={(event) => setSentence(event.target.value)}
                />
                <Button type="submit" disabled={sentence.trim().length === 0}>
                  {gt("Continue")}
                </Button>
              </div>
              <div className="flex flex-wrap gap-1.5">
                {examples.map((example) => (
                  <button
                    key={example}
                    type="button"
                    className="rounded-full border bg-card px-2.5 py-0.5 text-2xs text-muted-foreground transition-colors hover:border-foreground/20 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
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
                  {gt("Pick a look and describe the job in your own words.")}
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
                  {gt("Loading helpers…")}
                </p>
              ) : null
            ) : (
              <div className="space-y-3">
                <div
                  className="flex flex-wrap gap-1.5"
                  role="tablist"
                  aria-label={gt("Helper categories")}
                >
                  {(["personal", "planning", "coding", "releases", "all"] as const).map(
                    (filter) => {
                      const active = galleryFilter === filter;
                      const exists =
                        filter === "all" ||
                        (TEMPLATE_CATEGORY_ORDER.includes(filter) &&
                          groupedTemplates.some((group) => group.category === filter));
                      if (!exists) return null;
                      return (
                        <button
                          key={filter}
                          type="button"
                          role="tab"
                          aria-selected={active}
                          className={cn(
                            "rounded-full px-3 py-1 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                            active
                              ? "bg-primary text-primary-foreground"
                              : "bg-muted text-muted-foreground hover:text-foreground",
                          )}
                          onClick={() => setGalleryFilter(filter)}
                        >
                          {filterLabel(filter)}
                        </button>
                      );
                    },
                  )}
                </div>
                {visibleGroups.map((group) => (
                  <section key={group.category} className="space-y-2">
                    {galleryFilter === "all" ? (
                      <h3 className="text-xs font-semibold text-muted-foreground">
                        {filterLabel(group.category)}
                      </h3>
                    ) : null}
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
                ))}
              </div>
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
                placeholder={gt("e.g. Morning recap")}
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
                  "e.g. Every weekday morning, summarize what happened yesterday and highlight anything I should follow up on.",
                )}
                onChange={(event) => setPurpose(event.target.value)}
              />
            </label>
            {template === null ? (
              <div className="grid gap-1.5">
                <span className="text-sm font-medium">{gt("When should it check in?")}</span>
                <div
                  className="flex flex-wrap gap-1.5"
                  role="radiogroup"
                  aria-label={gt("Starting schedule")}
                >
                  {(
                    [
                      ...(draftedSchedule === null
                        ? []
                        : [{ value: "drafted" as const, label: draftedSchedule.label }]),
                      { value: "none" as const, label: gt("Only when I ask") },
                      {
                        value: "weekday_morning" as const,
                        label: gt("Weekday mornings (9:00 AM)"),
                      },
                      { value: "friday_afternoon" as const, label: gt("Fridays at 4:00 PM") },
                    ] as const
                  ).map((option) => {
                    const active = quickSchedule === option.value;
                    return (
                      <button
                        key={option.value}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        disabled={saving}
                        className={cn(
                          "inline-flex items-center gap-1.5 rounded-full border px-3 py-1 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                          active
                            ? "border-primary bg-primary/10 font-medium text-foreground"
                            : "bg-card text-muted-foreground hover:border-foreground/20 hover:text-foreground",
                        )}
                        onClick={() => setQuickSchedule(option.value)}
                      >
                        <CalendarClockIcon aria-hidden="true" className="size-3" />
                        {option.label}
                      </button>
                    );
                  })}
                </div>
              </div>
            ) : (
              <p className="flex items-center gap-1.5 rounded-xl bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
                <CalendarClockIcon aria-hidden="true" className="size-3.5 shrink-0" />
                {gt("Schedule included: {when}", { when: template.wakesOn })}
              </p>
            )}
            {soul === null ? null : (
              <details className="rounded-xl border border-border/70 bg-muted/20 px-3 py-2">
                <summary className="cursor-pointer text-xs font-medium text-muted-foreground hover:text-foreground">
                  {gt("Customize starting instructions (optional)")}
                </summary>
                <div className="mt-2.5 grid gap-1.5">
                  <span className="text-xs text-muted-foreground">
                    {gt(
                      "Drafted automatically from your description. Your bot will also learn as you chat.",
                    )}
                  </span>
                  <Textarea
                    id="new-bot-soul"
                    aria-label={gt("Starting instructions")}
                    rows={6}
                    className="text-xs"
                    value={soul}
                    onChange={(event) => setSoul(event.target.value)}
                  />
                </div>
              </details>
            )}
          </DialogPanel>
        ) : step === "model" ? (
          <DialogPanel className="space-y-5">
            <div className="grid gap-1.5">
              <span className="text-sm font-medium">{gt("AI model")}</span>
              {shownModel === null ? (
                <p className="text-xs text-muted-foreground">
                  {gt("No model is ready yet. The bot uses your default assistant.")}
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
                {gt("Optional — steps in automatically if your main model hits a usage limit.")}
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
              <span className="text-sm font-medium">{gt("Independence")}</span>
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
                    ? gt("When another app sends an update")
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
              {gt("You can change these any time in Setup.")}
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
            <>
              <Button variant="outline" disabled={saving} onClick={next}>
                {gt("More options")}
              </Button>
              <Button disabled={saving} onClick={() => void create()}>
                <CheckIcon className="size-3.5" />
                {saving ? gt("Creating…") : gt("Create bot")}
              </Button>
            </>
          ) : step === "pick" ? null : isLast ? (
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
