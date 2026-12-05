/**
 * The "New bot" dialog: a name, what it is for, and the permissions it starts with.
 */
import type { RuntimeMode } from "@t3tools/contracts";
import { useNavigate } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { useState } from "react";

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
import { createBot } from "./useBots";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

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
  const [name, setName] = useState("");
  const [purpose, setPurpose] = useState("");
  const [runtimeMode, setRuntimeMode] = useState<RuntimeMode>(defaultRuntimeMode);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const RuntimeIcon = runtimeModeConfig[runtimeMode].icon;

  const close = (next: boolean) => {
    if (!next) {
      setName("");
      setPurpose("");
      setError(null);
      setSaving(false);
    }
    onOpenChange(next);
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
        <DialogPanel className="space-y-4">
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
          {error === null ? null : (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          )}
        </DialogPanel>
        <DialogFooter>
          <Button variant="outline" disabled={saving} onClick={() => close(false)}>
            {gt("Cancel")}
          </Button>
          <Button disabled={saving} onClick={() => void create()}>
            {saving ? gt("Creating…") : gt("Create bot")}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
