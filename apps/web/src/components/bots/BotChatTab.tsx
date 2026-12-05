/**
 * One bot's chats: a compact switcher with its home chat first, a button to start another, and
 * the selected chat embedded as the usual conversation.
 */
import type { Bot, BotChatsListResult } from "@kingscode/protocol";
import { ThreadId } from "@t3tools/contracts";
import { scopeThreadRef } from "@t3tools/client-runtime/environment";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useGT } from "gt-react";
import { MessageSquarePlusIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { usePrimaryEnvironmentId } from "../../state/environments";
import { Button } from "../ui/button";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import WorkflowThreadPane from "../workflows/WorkflowThreadPane";
import { createBotChat, listBotChats } from "./useBots";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

interface ChatChoice {
  readonly id: string;
  readonly label: string;
}

export function BotChatTab({ bot }: { readonly bot: Bot }) {
  const gt = useGT();
  const navigate = useNavigate();
  const search = useSearch({ from: "/_chat/bots" });
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  const [chats, setChats] = useState<BotChatsListResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reloadToken, setReloadToken] = useState(0);
  const [creating, setCreating] = useState(false);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the bot's chats from the daemon when the bot changes or a new chat is made
  useEffect(() => {
    let active = true;
    setError(null);
    listBotChats(bot.id)
      .then((result) => {
        if (active) setChats(result);
      })
      .catch((cause: unknown) => {
        if (active) setError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [bot.id, reloadToken]);

  const homeThreadId = chats?.homeThreadId ?? null;
  const threads = chats?.threads ?? [];
  const choices: ReadonlyArray<ChatChoice> = [
    ...(homeThreadId === null ? [] : [{ id: homeThreadId, label: gt("Home") }]),
    ...threads
      .filter((thread) => thread.id !== homeThreadId)
      .map((thread) => ({
        id: thread.id,
        label: thread.title.trim().length === 0 ? gt("Untitled chat") : thread.title,
      })),
  ];
  const threadId = search.chat ?? homeThreadId ?? threads[0]?.id ?? null;

  const selectChat = (id: string) => {
    void navigate({ to: "/bots", search: { ...search, bot: bot.id, tab: "chat", chat: id } });
  };

  const startChat = async () => {
    setCreating(true);
    setError(null);
    try {
      const result = await createBotChat(bot.id);
      setReloadToken((token) => token + 1);
      void navigate({
        to: "/bots",
        search: { ...search, bot: bot.id, tab: "chat", chat: result.thread.id },
      });
    } catch (cause) {
      setError(errorText(cause));
    }
    setCreating(false);
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-wrap items-center gap-2 border-b px-3 py-2 sm:px-4">
        {choices.length === 0 ? (
          <span className="text-xs text-muted-foreground">{gt("No chat yet")}</span>
        ) : (
          <Select
            value={threadId ?? ""}
            onValueChange={(value) => {
              if (typeof value === "string" && value.length > 0) selectChat(value);
            }}
          >
            <SelectTrigger size="sm" className="w-56" aria-label={gt("Chat")}>
              <SelectValue>
                {(value: string | null) =>
                  choices.find((choice) => choice.id === value)?.label ?? gt("Home")
                }
              </SelectValue>
            </SelectTrigger>
            <SelectPopup align="start" alignItemWithTrigger={false}>
              {choices.map((choice) => (
                <SelectItem key={choice.id} value={choice.id}>
                  {choice.label}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        )}
        <Button size="sm" variant="outline" disabled={creating} onClick={() => void startChat()}>
          <MessageSquarePlusIcon className="size-3.5" />
          {creating ? gt("Starting…") : gt("New chat")}
        </Button>
        {error === null ? null : (
          <p role="alert" className="min-w-0 basis-full text-xs text-destructive">
            {error}
          </p>
        )}
      </div>
      <div className="flex min-h-0 flex-1 flex-col">
        {chats === null ? (
          error === null ? (
            <p className="p-3 text-xs text-muted-foreground" role="status">
              {gt("Loading…")}
            </p>
          ) : null
        ) : threadId === null ? (
          <p className="p-3 text-xs text-muted-foreground">
            {gt("No chat yet. Start one to talk to this bot.")}
          </p>
        ) : primaryEnvironmentId === null ? (
          <p className="p-3 text-xs text-muted-foreground">
            {gt("Connect this bot's machine to read its chats.")}
          </p>
        ) : (
          <WorkflowThreadPane
            key={threadId}
            viaEnvironmentId={primaryEnvironmentId}
            threadRef={scopeThreadRef(primaryEnvironmentId, ThreadId.make(threadId))}
          />
        )}
      </div>
    </div>
  );
}
