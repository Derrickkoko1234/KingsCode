import { describe, expect, it } from "vite-plus/test";

import {
  buildThreadTranscript,
  resolveComposerContextInline,
  THREAD_TRANSCRIPT_MAX_CHARS,
  THREAD_TRANSCRIPT_MAX_MESSAGES,
} from "./kingsCodeContextInline.ts";

const message = (id: string, role: "user" | "assistant" | "system", text: string) => ({
  id,
  role,
  text,
});

describe("buildThreadTranscript", () => {
  it("keeps user and assistant messages in order and skips system and empty ones", () => {
    expect(
      buildThreadTranscript([
        message("1", "user", "hi"),
        message("2", "system", "ignored"),
        message("3", "assistant", "  "),
        message("4", "assistant", "hello"),
      ]),
    ).toBe("user: hi\n\nassistant: hello");
  });

  it("returns null for a thread with no conversation", () => {
    expect(buildThreadTranscript([message("1", "system", "x")])).toBeNull();
  });

  it("keeps only the newest messages within budget", () => {
    const many = Array.from({ length: THREAD_TRANSCRIPT_MAX_MESSAGES + 5 }, (_, i) =>
      message(String(i), "user", `m${i}`),
    );
    const transcript = buildThreadTranscript(many)!;
    expect(transcript).toContain("[5 earlier message(s) omitted]");
    expect(transcript).toContain(`m${THREAD_TRANSCRIPT_MAX_MESSAGES + 4}`);
    expect(transcript).not.toContain("user: m0\n");
    const big = Array.from({ length: 10 }, (_, i) => message(String(i), "user", "x".repeat(2_900)));
    expect(buildThreadTranscript(big)!.length).toBeLessThan(THREAD_TRANSCRIPT_MAX_CHARS + 200);
  });
});

describe("resolveComposerContextInline", () => {
  const records = [
    { kind: "thread", contextId: "ctx_t", threadId: "t1" },
    {
      kind: "response",
      contextId: "ctx_r",
      citation: { threadId: "t2", messageId: "m2", text: "snip" },
    },
    { kind: "thread", contextId: "ctx_gone", threadId: "gone" },
  ] as never;

  it("inlines threads and the full replied-to response, skipping unreadable threads", async () => {
    const inline = await resolveComposerContextInline(records, async (threadId) => {
      if (threadId === "t1") return [message("a", "user", "question")];
      if (threadId === "t2") return [message("m2", "assistant", "the full response text")];
      throw new Error("missing");
    });
    expect(inline.get("ctx_t" as never)).toBe("user: question");
    expect(inline.get("ctx_r" as never)).toBe("the full response text");
    expect(inline.has("ctx_gone" as never)).toBe(false);
  });
});
