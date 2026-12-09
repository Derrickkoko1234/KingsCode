import type {
  ComposerContextId,
  ComposerContextRecord,
  KnownComposerContextRecord,
} from "@t3tools/contracts";
import type { ComposerContextInlineContent } from "@t3tools/shared/composerContextReferences";

/** Newest messages kept from an @-mentioned thread. */
export const THREAD_TRANSCRIPT_MAX_MESSAGES = 20;
/** Total characters of transcript inlined per referenced thread. */
export const THREAD_TRANSCRIPT_MAX_CHARS = 12_000;
/** Longest single message kept in a transcript before it is cut. */
export const THREAD_TRANSCRIPT_MAX_MESSAGE_CHARS = 3_000;
/** Longest quoted response inlined for Reply/Cite. */
export const RESPONSE_MAX_CHARS = 30_000;

export interface InlineableMessage {
  readonly id: string;
  readonly role: "user" | "assistant" | "system";
  readonly text: string;
}

function truncate(text: string, max: number): string {
  return text.length <= max ? text : `${text.slice(0, max)}\n[... truncated]`;
}

/**
 * The newest user and assistant messages of a thread, oldest first, within a character budget.
 * Returns null when the thread has no such message.
 */
export function buildThreadTranscript(messages: ReadonlyArray<InlineableMessage>): string | null {
  const conversation = messages.filter(
    (message) => message.role !== "system" && message.text.trim().length > 0,
  );
  const picked: string[] = [];
  let used = 0;
  let omitted = 0;
  for (let index = conversation.length - 1; index >= 0; index -= 1) {
    const message = conversation[index]!;
    const entry = `${message.role}: ${truncate(message.text.trim(), THREAD_TRANSCRIPT_MAX_MESSAGE_CHARS)}`;
    if (
      picked.length >= THREAD_TRANSCRIPT_MAX_MESSAGES ||
      used + entry.length > THREAD_TRANSCRIPT_MAX_CHARS
    ) {
      omitted = index + 1;
      break;
    }
    picked.unshift(entry);
    used += entry.length;
  }
  if (picked.length === 0) return null;
  if (omitted > 0) picked.unshift(`[${omitted} earlier message(s) omitted]`);
  return picked.join("\n\n");
}

/**
 * Resolves the text of referenced threads and replied-to responses, which KingsCode agents cannot
 * read back themselves. `loadMessages` may throw or return null for a thread that is gone.
 */
export async function resolveComposerContextInline(
  records: ReadonlyArray<ComposerContextRecord>,
  loadMessages: (threadId: string) => Promise<ReadonlyArray<InlineableMessage> | null>,
): Promise<ComposerContextInlineContent> {
  const inline = new Map<ComposerContextId, string>();
  const loaded = new Map<string, Promise<ReadonlyArray<InlineableMessage> | null>>();
  const load = (threadId: string) => {
    let pending = loaded.get(threadId);
    if (!pending) {
      pending = loadMessages(threadId).catch(() => null);
      loaded.set(threadId, pending);
    }
    return pending;
  };
  await Promise.all(
    records.map(async (unchecked) => {
      // Unknown (forward-compatible) records share the `kind` string type, so narrow by cast.
      const record = unchecked as KnownComposerContextRecord;
      if (record.kind === "thread") {
        const messages = await load(record.threadId);
        const transcript = messages ? buildThreadTranscript(messages) : null;
        if (transcript) inline.set(record.contextId, transcript);
      } else if (record.kind === "response") {
        const messages = await load(record.citation.threadId);
        const text = messages?.find((message) => message.id === record.citation.messageId)?.text;
        if (text?.trim()) inline.set(record.contextId, truncate(text.trim(), RESPONSE_MAX_CHARS));
      }
    }),
  );
  return inline;
}
