import type { Bot, BotSkill } from "@kingscode/protocol";
import { useGT } from "gt-react";
import { CheckIcon, ChevronDownIcon, FileTextIcon, PlusIcon, Trash2Icon } from "lucide-react";
import { useEffect, useState } from "react";

import { cn } from "../../lib/utils";
import { SettingsSection } from "../settings/settingsLayout";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Textarea } from "../ui/textarea";
import { isValidSkillFileName, normalizeSkillFileName } from "./botSetup.logic";
import { deleteBotSkill, listBotSkills, writeBotSkill } from "./useBots";

export function BotSkillsSection({
  bot,
  bots,
}: {
  readonly bot: Bot;
  readonly bots: ReadonlyArray<Bot>;
}) {
  const gt = useGT();
  const [skills, setSkills] = useState<ReadonlyArray<BotSkill> | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<ReadonlyMap<string, string>>(() => new Map());
  const [newPlaybook, setNewPlaybook] = useState<{ name: string; content: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState<"saved" | "deleted" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [loadAttempt, setLoadAttempt] = useState(0);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- refreshes playbooks on bot snapshots and after local mutations
  useEffect(() => {
    if (busy) return;
    let active = true;
    listBotSkills(bot.id)
      .then((result) => {
        if (!active) return;
        setSkills(result);
        setLoadError(null);
      })
      .catch((cause: unknown) => {
        if (active) setLoadError(cause instanceof Error ? cause.message : String(cause));
      });
    return () => {
      active = false;
    };
  }, [bot.id, bots, busy, loadAttempt]);

  const fileName = normalizeSkillFileName(newPlaybook?.name ?? "");
  const duplicate = skills?.some((skill) => skill.name === fileName) ?? false;

  const forgetDraft = (name: string) => {
    setDrafts((current) => {
      const next = new Map(current);
      next.delete(name);
      return next;
    });
  };

  const save = async (name: string, content: string, creating = false) => {
    if (busy || !isValidSkillFileName(name)) return;
    setBusy(true);
    setError(null);
    setFeedback(null);
    try {
      // The write RPC also replaces existing files. Check fresh names before creating one.
      if (creating && (await listBotSkills(bot.id)).some((skill) => skill.name === name)) {
        setError(gt("A playbook named {name} already exists.", { name }));
        setBusy(false);
        return;
      }
      const written = await writeBotSkill(bot.id, name, content);
      setSkills((current) =>
        [...(current ?? []).filter((skill) => skill.name !== name), written].sort((a, b) =>
          a.name.localeCompare(b.name),
        ),
      );
      if (creating) {
        setNewPlaybook(null);
        setSelected(written.name);
      }
      forgetDraft(name);
      setFeedback("saved");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(false);
  };

  const remove = async (name: string) => {
    if (busy || !window.confirm(gt('Delete the playbook "{name}"?', { name }))) return;
    setBusy(true);
    setError(null);
    setFeedback(null);
    try {
      await deleteBotSkill(bot.id, name);
      setSkills((current) => current?.filter((skill) => skill.name !== name) ?? null);
      setSelected(null);
      forgetDraft(name);
      setFeedback("deleted");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(false);
  };

  return (
    <SettingsSection
      id="bot-setup-skills"
      title={gt("Skills")}
      headerAction={
        <Button
          size="sm"
          variant="outline"
          disabled={busy || skills === null || newPlaybook !== null}
          onClick={() => setNewPlaybook({ name: "", content: "" })}
        >
          <PlusIcon className="size-3.5" />
          {gt("New playbook")}
        </Button>
      }
    >
      <div className="space-y-3 px-3 py-4 sm:px-4">
        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
          <p className="text-xs text-muted-foreground">
            {gt("Give the bot reusable Markdown playbooks for tasks it does often.")}
          </p>
          <span
            role="status"
            className="inline-flex items-center gap-1.5 text-xs text-muted-foreground"
          >
            {busy ? (
              gt("Working…")
            ) : feedback ? (
              <>
                <CheckIcon className="size-3.5 text-success" />
                {feedback === "saved" ? gt("Saved") : gt("Playbook deleted")}
              </>
            ) : null}
          </span>
        </div>
        {error === null ? null : (
          <p role="alert" className="text-xs text-destructive">
            {error}
          </p>
        )}
        {loadError === null ? null : (
          <div className="flex items-center justify-between gap-2">
            <p role="alert" className="text-xs text-destructive">
              {loadError}
            </p>
            <Button
              size="xs"
              variant="outline"
              onClick={() => {
                setLoadError(null);
                setLoadAttempt((attempt) => attempt + 1);
              }}
            >
              {gt("Retry")}
            </Button>
          </div>
        )}
        {skills === null && loadError === null ? (
          <p role="status" className="text-xs text-muted-foreground">
            {gt("Loading playbooks…")}
          </p>
        ) : null}
        {skills?.length === 0 && newPlaybook === null ? (
          <p className="rounded-xl border border-dashed border-border px-3 py-3 text-sm text-muted-foreground">
            {gt("No playbooks yet.")}
          </p>
        ) : null}

        {newPlaybook === null ? null : (
          <form
            className="space-y-3 rounded-xl border border-border bg-muted/25 p-3"
            onSubmit={(event) => {
              event.preventDefault();
              if (!duplicate) void save(fileName, newPlaybook.content, true);
            }}
          >
            <div className="flex flex-wrap items-end gap-2">
              <label
                className="grid min-w-40 flex-1 gap-1.5 text-sm font-medium"
                htmlFor="bot-setup-skill-name"
              >
                {gt("Playbook name")}
                <Input
                  id="bot-setup-skill-name"
                  value={newPlaybook.name}
                  placeholder={gt("Deploy checklist")}
                  autoComplete="off"
                  disabled={busy}
                  aria-describedby="bot-setup-skill-filename"
                  onChange={(event) => setNewPlaybook({ ...newPlaybook, name: event.target.value })}
                />
              </label>
              <span
                id="bot-setup-skill-filename"
                className="max-w-full rounded-md bg-secondary px-2 py-1.5 font-mono text-xs break-all text-muted-foreground"
              >
                {fileName || gt("Filename preview")}
              </span>
            </div>
            {duplicate ? (
              <p className="text-xs text-destructive">{gt("This filename is already in use.")}</p>
            ) : null}
            <label
              className="grid gap-1.5 text-sm font-medium"
              htmlFor="bot-setup-new-skill-content"
            >
              {gt("Playbook Markdown")}
              <Textarea
                id="bot-setup-new-skill-content"
                className="min-h-32 font-mono text-xs"
                value={newPlaybook.content}
                disabled={busy}
                onChange={(event) =>
                  setNewPlaybook({ ...newPlaybook, content: event.target.value })
                }
              />
            </label>
            <div className="flex justify-end gap-2">
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => setNewPlaybook(null)}
              >
                {gt("Cancel")}
              </Button>
              <Button
                size="sm"
                type="submit"
                disabled={busy || duplicate || !isValidSkillFileName(fileName)}
              >
                {gt("Save playbook")}
              </Button>
            </div>
          </form>
        )}

        {skills?.length ? (
          <ul className="space-y-2">
            {skills.map((skill) => {
              const expanded = selected === skill.name;
              const editorId = `bot-setup-skill-editor-${skill.name}`;
              const draft = drafts.get(skill.name) ?? skill.content;
              const preview = skill.content
                .trimStart()
                .split(/\r\n?|\n/, 1)[0]
                ?.trimEnd();
              return (
                <li key={skill.name} className="rounded-xl border border-border/70">
                  <Button
                    variant="ghost"
                    className="h-auto min-h-12 w-full justify-start gap-2.5 rounded-xl px-3 py-2 text-left"
                    aria-expanded={expanded}
                    aria-controls={expanded ? editorId : undefined}
                    onClick={() => setSelected(expanded ? null : skill.name)}
                  >
                    <FileTextIcon className="size-4 text-muted-foreground" />
                    <span className="grid min-w-0 flex-1 gap-0.5">
                      <span className="truncate font-mono text-xs font-semibold">{skill.name}</span>
                      <span className="truncate text-xs font-normal text-muted-foreground">
                        {preview || gt("Empty playbook")}
                      </span>
                    </span>
                    <ChevronDownIcon
                      className={cn("size-4 text-muted-foreground", expanded && "rotate-180")}
                    />
                  </Button>
                  {expanded ? (
                    <div id={editorId} className="space-y-3 border-t border-border/60 p-3">
                      <Textarea
                        aria-label={gt("Markdown for {name}", { name: skill.name })}
                        className="min-h-36 font-mono text-xs"
                        value={draft}
                        disabled={busy}
                        onChange={(event) => {
                          const content = event.target.value;
                          setDrafts((current) => new Map(current).set(skill.name, content));
                        }}
                      />
                      <div className="flex items-center justify-between gap-2">
                        <Button
                          size="sm"
                          variant="ghost-destructive"
                          disabled={busy}
                          onClick={() => void remove(skill.name)}
                        >
                          <Trash2Icon className="size-3.5" />
                          {gt("Delete")}
                        </Button>
                        <Button
                          size="sm"
                          disabled={busy || draft === skill.content}
                          onClick={() => void save(skill.name, draft)}
                        >
                          {gt("Save")}
                        </Button>
                      </div>
                    </div>
                  ) : null}
                </li>
              );
            })}
          </ul>
        ) : null}
      </div>
    </SettingsSection>
  );
}
