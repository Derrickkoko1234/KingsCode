/**
 * One bot's items: the commitments it tracks. The bot's questions come first, then the open
 * work, then — behind a toggle — what it finished. A row opens the item's history, its links,
 * a comment box, its status, and, when the bot is waiting, the question to answer.
 */
import type { Bot, BotItem, BotItemShowResult, BotItemStatus } from "@kingscode/protocol";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useGT, useMessages } from "gt-react";
import { useEffect, useState } from "react";

import { cn } from "../../lib/utils";
import { formatRelativeTime } from "../../timestampFormat";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Dialog, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../ui/dialog";
import { Label } from "../ui/label";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Switch } from "../ui/switch";
import { Textarea } from "../ui/textarea";
import {
  groupBotItems,
  ITEM_STATUS_CHOICES,
  itemEventActorLabel,
  itemEventKindLabel,
  itemStatusLabel,
  validateItemAnswer,
} from "./botItems.logic";
import {
  answerBotItem,
  commentBotItem,
  listBotItems,
  setBotItemStatus,
  showBotItem,
} from "./useBots";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** How each status reads on a badge: the tone, with the words coming from the logic module. */
const STATUS_VARIANTS: Readonly<
  Record<BotItemStatus, "warning" | "info" | "success" | "secondary" | "outline">
> = {
  planned: "outline",
  working: "info",
  waiting: "secondary",
  needs_you: "warning",
  done: "success",
  canceled: "secondary",
};

/** The item's status as a colored badge in plain words. */
function ItemStatusBadge({ status }: { readonly status: BotItemStatus }) {
  const messages = useMessages();
  return (
    <Badge size="sm" variant={STATUS_VARIANTS[status]}>
      {itemStatusLabel(status, messages)}
    </Badge>
  );
}

/** One row in the list: its number, title, status and when it last changed. */
function ItemRow({ item, onOpen }: { readonly item: BotItem; readonly onOpen: () => void }) {
  const relative = formatRelativeTime(item.updatedAt);
  return (
    <li
      className={cn(
        "rounded-lg",
        item.status === "needs_you" && "border border-warning/40 bg-warning/5",
      )}
    >
      <button
        type="button"
        className="flex w-full items-start gap-2 rounded-lg px-3 py-2.5 text-left transition-colors hover:bg-sidebar-row-hover"
        onClick={onOpen}
      >
        <span className="w-9 shrink-0 pt-0.5 text-xs text-muted-foreground tabular-nums">
          #{item.number}
        </span>
        <span className="min-w-0 flex-1">
          <span className="flex flex-wrap items-center gap-2">
            <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
              {item.title}
            </span>
            <ItemStatusBadge status={item.status} />
          </span>
          <span className="mt-0.5 block text-2xs text-muted-foreground">
            {relative === null ? "" : relative.label}
          </span>
        </span>
      </button>
    </li>
  );
}

/** A titled group of rows; nothing is drawn when the group is empty. */
function ItemSection({
  title,
  items,
  onOpen,
}: {
  readonly title: string;
  readonly items: ReadonlyArray<BotItem>;
  readonly onOpen: (item: BotItem) => void;
}) {
  if (items.length === 0) return null;
  return (
    <section className="space-y-1.5">
      <h3 className="px-1 text-xs font-medium text-muted-foreground">{title}</h3>
      <ul className="space-y-1">
        {items.map((item) => (
          <ItemRow key={item.id} item={item} onOpen={() => onOpen(item)} />
        ))}
      </ul>
    </section>
  );
}

/**
 * The open item's detail dialog: the bot's question when it is waiting on the user, then the
 * item's facts, links, history, a comment box and the status menu.
 */
function BotItemDetail({
  itemId,
  botId,
  botName,
  bots,
  onClose,
}: {
  readonly itemId: string;
  readonly botId: string;
  readonly botName: string;
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  readonly bots: ReadonlyArray<Bot>;
  readonly onClose: () => void;
}) {
  const gt = useGT();
  const messages = useMessages();
  const navigate = useNavigate();
  const [detail, setDetail] = useState<BotItemShowResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [answer, setAnswer] = useState("");
  const [comment, setComment] = useState("");
  const [sent, setSent] = useState<string | null>(null);
  const [reloadToken, setReloadToken] = useState(0);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the item and its history from the daemon when it changes or the bots topic pushes
  useEffect(() => {
    let active = true;
    setError(null);
    showBotItem(itemId)
      .then((result) => {
        if (active) setDetail(result);
      })
      .catch((cause: unknown) => {
        if (active) setError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [itemId, bots, reloadToken]);

  const run = async (work: () => Promise<unknown>, after?: () => void) => {
    setBusy(true);
    setError(null);
    try {
      await work();
      if (after !== undefined) after();
      setReloadToken((token) => token + 1);
    } catch (cause) {
      setError(errorText(cause));
    }
    // After the catch rather than in a `finally`, which React Compiler cannot compile.
    setBusy(false);
  };

  const sendAnswer = (value: string) => {
    const problem = validateItemAnswer(value);
    if (problem !== null) {
      setError(problem);
      return;
    }
    void run(
      () => answerBotItem(itemId, value.trim()),
      () => {
        setAnswer("");
        setSent(gt("Sent — {bot} is on it.", { bot: botName }));
      },
    );
  };

  const sendComment = () => {
    if (comment.trim().length === 0) return;
    void run(
      () => commentBotItem(itemId, comment.trim()),
      () => setComment(""),
    );
  };

  const openThread = (threadId: string) => {
    void navigate({
      to: "/bots",
      search: { bot: botId, tab: "chat", chat: threadId },
    });
  };

  if (detail === null) {
    return (
      <Dialog
        open
        onOpenChange={(open) => {
          if (!open) onClose();
        }}
      >
        <DialogPopup>
          <DialogHeader>
            <DialogTitle>{gt("Item")}</DialogTitle>
          </DialogHeader>
          <DialogPanel>
            {error === null ? (
              <p className="text-xs text-muted-foreground" role="status">
                {gt("Loading…")}
              </p>
            ) : (
              <p role="alert" className="text-xs text-destructive">
                {error}
              </p>
            )}
          </DialogPanel>
        </DialogPopup>
      </Dialog>
    );
  }

  const item = detail.item;
  const question = item.question;
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogPopup>
        <DialogHeader>
          <DialogTitle className="min-w-0">
            <span className="text-muted-foreground tabular-nums">#{item.number}</span>{" "}
            <span className="[overflow-wrap:anywhere]">{item.title}</span>
          </DialogTitle>
        </DialogHeader>
        <DialogPanel className="space-y-4">
          {error === null ? null : (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          )}

          {sent === null ? null : (
            <p role="status" className="text-xs text-success-foreground">
              {sent}
            </p>
          )}

          {item.status === "needs_you" && question !== null ? (
            <div className="space-y-2 rounded-xl border border-warning/40 bg-warning/5 px-3 py-3">
              <p className="text-xs font-medium text-warning-foreground">{gt("Needs you")}</p>
              <p className="text-sm text-foreground [overflow-wrap:anywhere]">{question.ask}</p>
              {question.options.length === 0 ? null : (
                <div className="flex flex-wrap gap-2">
                  {question.options.map((option) => {
                    const recommended = option === question.recommended;
                    return (
                      <Button
                        key={option}
                        size="xs"
                        variant={recommended ? "default" : "outline"}
                        disabled={busy}
                        onClick={() => sendAnswer(option)}
                      >
                        <span>{option}</span>
                        {recommended ? (
                          <span className="text-2xs opacity-80">{gt("Recommended")}</span>
                        ) : null}
                      </Button>
                    );
                  })}
                </div>
              )}
              <div className="grid gap-1.5">
                <Label htmlFor="bot-item-answer">{gt("Or write your own answer")}</Label>
                <Textarea
                  id="bot-item-answer"
                  size="sm"
                  rows={2}
                  value={answer}
                  onChange={(event) => {
                    setAnswer(event.target.value);
                    setSent(null);
                  }}
                />
                <Button
                  size="xs"
                  variant="outline"
                  className="justify-self-start"
                  disabled={busy || answer.trim().length === 0}
                  onClick={() => sendAnswer(answer)}
                >
                  {gt("Send answer")}
                </Button>
              </div>
            </div>
          ) : null}

          <div className="flex flex-wrap items-center gap-2">
            <ItemStatusBadge status={item.status} />
            <Select
              value={item.status}
              onValueChange={(value) => {
                if (typeof value !== "string" || value === item.status) return;
                void run(() => setBotItemStatus(itemId, value as BotItemStatus));
              }}
            >
              <SelectTrigger size="sm" className="w-48" aria-label={gt("Status")} disabled={busy}>
                <SelectValue>
                  {(value: string | null) =>
                    itemStatusLabel((value ?? item.status) as BotItemStatus, messages)
                  }
                </SelectValue>
              </SelectTrigger>
              <SelectPopup alignItemWithTrigger={false}>
                {ITEM_STATUS_CHOICES.map((choice) => (
                  <SelectItem key={choice} value={choice}>
                    {itemStatusLabel(choice, messages)}
                  </SelectItem>
                ))}
              </SelectPopup>
            </Select>
          </div>

          {item.doneMeans === null ? null : (
            <p className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
              <span className="font-medium text-foreground">{gt("Done means:")}</span>{" "}
              {item.doneMeans}
            </p>
          )}

          {item.links.length === 0 ? null : (
            <div className="grid gap-1">
              <p className="text-xs font-medium text-muted-foreground">{gt("Links")}</p>
              <ul className="grid gap-1">
                {item.links.map((link, index) => (
                  <li key={index} className="text-xs">
                    {link.type === "thread" ? (
                      <button
                        type="button"
                        className="text-foreground underline-offset-2 hover:underline"
                        onClick={() => openThread(link.threadId)}
                      >
                        {gt("Open chat")}
                      </button>
                    ) : !/^https?:\/\//i.test(link.url) ? (
                      // Only web links are clickable; anything else (e.g. `javascript:`) shows as text.
                      <span className="[overflow-wrap:anywhere]">{link.url}</span>
                    ) : (
                      <a
                        href={link.url}
                        target="_blank"
                        rel="noreferrer"
                        className="text-foreground underline-offset-2 [overflow-wrap:anywhere] hover:underline"
                      >
                        {link.url}
                      </a>
                    )}
                  </li>
                ))}
              </ul>
            </div>
          )}

          <div className="grid gap-1">
            <p className="text-xs font-medium text-muted-foreground">{gt("History")}</p>
            {detail.events.length === 0 ? (
              <p className="text-xs text-muted-foreground">{gt("Nothing yet.")}</p>
            ) : (
              <ul className="grid gap-2">
                {detail.events.map((event) => {
                  const relative = formatRelativeTime(event.createdAt, Date.now(), messages);
                  return (
                    <li key={event.id} className="text-xs">
                      <div className="flex flex-wrap items-center gap-2 text-muted-foreground">
                        <span className="font-medium text-foreground">
                          {itemEventActorLabel(event.actor, messages)}
                        </span>
                        <span>{itemEventKindLabel(event.kind, messages)}</span>
                        <span>{relative === null ? "" : relative.label}</span>
                      </div>
                      {event.body === null ? null : (
                        <p className="mt-0.5 whitespace-pre-wrap text-foreground [overflow-wrap:anywhere]">
                          {event.body}
                        </p>
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
          </div>

          <div className="grid gap-1.5">
            <Label htmlFor="bot-item-comment">{gt("Add a comment")}</Label>
            <Textarea
              id="bot-item-comment"
              size="sm"
              rows={2}
              value={comment}
              placeholder={gt("Anything the bot should know?")}
              onChange={(event) => setComment(event.target.value)}
            />
            <Button
              size="xs"
              variant="outline"
              className="justify-self-start"
              disabled={busy || comment.trim().length === 0}
              onClick={sendComment}
            >
              {gt("Comment")}
            </Button>
          </div>
        </DialogPanel>
      </DialogPopup>
    </Dialog>
  );
}

export function BotItemsTab({
  bot,
  bots,
  embedded = false,
}: {
  readonly bot: Bot;
  /** The `useBots` snapshot; its identity changes whenever the daemon pushes on the `bots` topic. */
  readonly bots: ReadonlyArray<Bot>;
  /** Drawn inside another page's scroll area, without its own, and without the questions the
   * page already shows. */
  readonly embedded?: boolean;
}) {
  const gt = useGT();
  const navigate = useNavigate();
  const search = useSearch({ from: "/_chat/bots" });
  const [items, setItems] = useState<ReadonlyArray<BotItem> | null>(null);
  const [includeClosed, setIncludeClosed] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- reads the bot's items from the daemon when the bot changes, the toggle moves, or the bots topic pushes
  useEffect(() => {
    let active = true;
    setError(null);
    listBotItems(bot.id, includeClosed)
      .then((result) => {
        if (active) setItems(result.items);
      })
      .catch((cause: unknown) => {
        if (active) setError(errorText(cause));
      });
    return () => {
      active = false;
    };
  }, [bot.id, bots, includeClosed]);

  const groups = items === null ? null : groupBotItems(items);
  const openItem = (item: BotItem) => {
    void navigate({ to: "/bots", search: { ...search, bot: bot.id, item: item.id } });
  };
  const closeItem = () => {
    const { item: _, ...rest } = search;
    void navigate({ to: "/bots", search: rest });
  };

  return (
    <div className={embedded ? undefined : "min-h-0 flex-1 overflow-y-auto"}>
      <div
        className={cn(
          "flex flex-wrap items-center justify-between gap-2",
          embedded ? "pb-2" : "border-b px-3 py-3 sm:px-4",
        )}
      >
        <label className="flex items-center gap-2 text-xs text-muted-foreground">
          <Switch
            size="sm"
            checked={includeClosed}
            onCheckedChange={(checked) => setIncludeClosed(Boolean(checked))}
          />
          {gt("Show finished")}
        </label>
      </div>
      {error === null ? null : (
        <p role="alert" className="px-3 pt-3 text-xs text-destructive sm:px-4">
          {error}
        </p>
      )}
      {groups === null ? (
        error === null ? (
          <p className="p-3 text-xs text-muted-foreground" role="status">
            {gt("Loading…")}
          </p>
        ) : null
      ) : (embedded || groups.needsYou.length === 0) &&
        groups.open.length === 0 &&
        groups.finished.length === 0 ? (
        <p className={cn("text-xs text-muted-foreground", embedded ? "py-1" : "p-3")}>
          {gt("No tasks yet. When {bot} takes something on, it shows up here.", {
            bot: bot.name,
          })}
        </p>
      ) : (
        <div className={cn("space-y-5", !embedded && "px-3 py-4 sm:px-4")}>
          {embedded ? null : (
            <ItemSection title={gt("Needs you")} items={groups.needsYou} onOpen={openItem} />
          )}
          <ItemSection title={gt("Open")} items={groups.open} onOpen={openItem} />
          <ItemSection title={gt("Finished")} items={groups.finished} onOpen={openItem} />
        </div>
      )}

      {search.item === undefined ? null : (
        <BotItemDetail
          key={search.item}
          itemId={search.item}
          botId={bot.id}
          botName={bot.name}
          bots={bots}
          onClose={closeItem}
        />
      )}
    </div>
  );
}
