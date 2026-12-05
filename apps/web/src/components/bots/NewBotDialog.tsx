/**
 * The "New bot" dialog: pick a starting point from the template gallery, then give the bot a
 * name, what it is for, and the permissions it starts with. A template only prefills the form and
 * sends its id to `bots.create`; the triggers it brings are created switched off.
 */
import type { BotTemplate } from "@kingscode/protocol";
import type { RuntimeMode } from "@t3tools/contracts";
import { useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { useEffect, useState } from "react";

import { usePrimarySettings } from "../../hooks/useSettings";
import { runtimeModeConfig, runtimeModeOptions } from "../chat/runtimeModeConfig";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Textarea } from "../ui/textarea";
import {
  groupBotTemplates,
  templateCategoryLabel,
  templateTriggerCount,
} from "./botTemplates.logic";
import { createBot, listBotTemplates } from "./useBots";
import { BotAvatarBadge } from "./BotAvatarBadge";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** A template card, or the blank bot above the gallery, as one keyboard-reachable button. */
const CARD_CLASS =
  "flex w-full items-start gap-3 rounded-xl border p-3 text-left transition-colors hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";

export function NewBotDialog({
  open,
  onOpenChange,
}: {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const navigate = useNavigate();
  const defaultRuntimeMode = usePrimarySettings((settings) => settings.defaultRuntimeMode);
  const [step, setStep] = useState<"pick" | "details">("pick");
  const [template, setTemplate] = useState<BotTemplate | null>(null);
  const [templates, setTemplates] = useState<ReadonlyArray<BotTemplate> | null>(null);
  const [templatesError, setTemplatesError] = useState<string | null>(null);
  const [templatesAttempt, setTemplatesAttempt] = useState(0);
  const [name, setName] = useState("");
  const [purpose, setPurpose] = useState("");
  const [runtimeMode, setRuntimeMode] = useState<RuntimeMode>(defaultRuntimeMode);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const RuntimeIcon = runtimeModeConfig[runtimeMode].icon;
  const triggerCount = template === null ? 0 : templateTriggerCount(template);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the gallery from the daemon each time the dialog opens or Retry is pressed
  useEffect(() => {
    if (!open) return;
    let active = true;
    setTemplatesError(null);
    listBotTemplates()
      .then((result) => {
        if (active) setTemplates(result);
      })
      .catch((cause: unknown) => {
        if (active) setTemplatesError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [open, templatesAttempt]);

  const close = (next: boolean) => {
    if (!next) {
      setStep("pick");
      setTemplate(null);
      setName("");
      setPurpose("");
      setError(null);
      setSaving(false);
    }
    onOpenChange(next);
  };

  /** Move on to the details, prefilled from the template or emptied for a blank bot. */
  const pick = (picked: BotTemplate | null) => {
    setTemplate(picked);
    setName(picked?.name ?? "");
    setPurpose(picked?.summary ?? "");
    setError(null);
    setStep("details");
  };

  const create = async () => {
    const trimmedName = name.trim();
    if (trimmedName.length === 0) {
      setError(gt("Give the bot a name."));
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const bot = await createBot({
        name: trimmedName,
        ...(purpose.trim().length === 0 ? {} : { purpose: purpose.trim() }),
        runtimeMode,
        ...(template === null ? {} : { templateId: template.id }),
      });
      close(false);
      void navigate({ to: "/bots", search: { bot: bot.id, tab: "chat" } });
    } catch (cause) {
      setError(errorText(cause));
      setSaving(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogPopup>
        <DialogHeader>
          <DialogTitle>{gt("New bot")}</DialogTitle>
        </DialogHeader>
        {step === "pick" ? (
          <DialogPanel className="space-y-5">
            <button type="button" className={CARD_CLASS} onClick={() => pick(null)}>
              <BotAvatarBadge avatar={null} size="lg" />
              <span className="min-w-0 flex-1">
                <span className="block text-sm font-medium">{gt("Blank bot")}</span>
                <span className="block text-xs text-muted-foreground">
                  {gt("Start with an empty bot and tell it what to do.")}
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
                    {templateCategoryLabel(group.category, m)}
                  </h3>
                  <div className="space-y-2">
                    {group.templates.map((entry) => (
                      <button
                        key={entry.id}
                        type="button"
                        className={CARD_CLASS}
                        onClick={() => pick(entry)}
                      >
                        <BotAvatarBadge avatar={entry.avatar} size="lg" />
                        <span className="min-w-0 flex-1">
                          <span className="block text-sm font-medium">{entry.name}</span>
                          <span className="block text-xs text-muted-foreground">
                            {entry.summary}
                          </span>
                          <span className="mt-1 block text-xs text-muted-foreground">
                            {gt("Wakes: {wakesOn}", { wakesOn: entry.wakesOn })}
                          </span>
                        </span>
                      </button>
                    ))}
                  </div>
                </section>
              ))
            )}
          </DialogPanel>
        ) : (
          <DialogPanel className="space-y-4">
            {template === null ? null : (
              <p className="text-xs text-muted-foreground">
                {gt("From template: {name}", { name: template.name })}
                {" · "}
                <button
                  type="button"
                  className="rounded-sm underline underline-offset-2 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                  onClick={() => setStep("pick")}
                >
                  {gt("Change")}
                </button>
              </p>
            )}
            <label className="grid gap-1.5" htmlFor="new-bot-name">
              <span className="text-sm font-medium">{gt("Name")}</span>
              <Input
                id="new-bot-name"
                value={name}
                placeholder={gt("e.g. Researcher")}
                autoComplete="off"
                onChange={(event) => setName(event.target.value)}
              />
            </label>
            <label className="grid gap-1.5" htmlFor="new-bot-purpose">
              <span className="text-sm font-medium">{gt("Purpose")}</span>
              <Textarea
                id="new-bot-purpose"
                rows={2}
                value={purpose}
                placeholder={gt("What should this bot do?")}
                onChange={(event) => setPurpose(event.target.value)}
              />
            </label>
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
                  <SelectValue>{m(runtimeModeConfig[runtimeMode].label)}</SelectValue>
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
            <p className="text-xs text-muted-foreground">
              {gt("Your bot's first chat will ask what it should do.")}
            </p>
            {triggerCount === 0 ? null : (
              <p className="text-xs text-muted-foreground">
                {gt(
                  "Its {count, plural, one {{count} trigger is} other {{count} triggers are}} created switched off. Your bot will walk you through them.",
                  { count: triggerCount },
                )}
              </p>
            )}
            {error === null ? null : (
              <p role="alert" className="text-xs text-destructive">
                {error}
              </p>
            )}
          </DialogPanel>
        )}
        <DialogFooter>
          <Button variant="outline" disabled={saving} onClick={() => close(false)}>
            {gt("Cancel")}
          </Button>
          {step === "details" ? (
            <Button disabled={saving} onClick={() => void create()}>
              {saving ? gt("Creating…") : gt("Create bot")}
            </Button>
          ) : null}
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
