import { describe, expect, it, vi } from "vitest";

import { pastePlainText, readClipboardText } from "./pasteAsText";

describe("pastePlainText", () => {
  it("leaves insertion to the page when a paste handler takes the event", () => {
    const target = { dispatchPaste: vi.fn(() => false), insertText: vi.fn(() => true) };
    expect(pastePlainText("hello", target)).toBe(true);
    expect(target.dispatchPaste).toHaveBeenCalledWith("hello");
    expect(target.insertText).not.toHaveBeenCalled();
  });

  it("inserts the text itself when nothing prevented the paste event", () => {
    const target = { dispatchPaste: vi.fn(() => true), insertText: vi.fn(() => true) };
    expect(pastePlainText("hello", target)).toBe(true);
    expect(target.insertText).toHaveBeenCalledWith("hello");
  });

  it("reports failure when neither route inserts", () => {
    const target = { dispatchPaste: () => true, insertText: () => false };
    expect(pastePlainText("hello", target)).toBe(false);
  });

  it("does nothing for an empty clipboard", () => {
    const target = { dispatchPaste: vi.fn(() => true), insertText: vi.fn(() => true) };
    expect(pastePlainText("", target)).toBe(false);
    expect(pastePlainText(null, target)).toBe(false);
    expect(target.dispatchPaste).not.toHaveBeenCalled();
  });
});

describe("readClipboardText", () => {
  it("prefers the native clipboard", async () => {
    const readWeb = vi.fn(async () => "web");
    await expect(readClipboardText({ readNative: async () => "native", readWeb })).resolves.toBe(
      "native",
    );
    expect(readWeb).not.toHaveBeenCalled();
  });

  it("falls back to the web clipboard when the native one has no text or fails", async () => {
    await expect(
      readClipboardText({ readNative: async () => null, readWeb: async () => "web" }),
    ).resolves.toBe("web");
    await expect(
      readClipboardText({
        readNative: async () => {
          throw new Error("no command");
        },
        readWeb: async () => "web",
      }),
    ).resolves.toBe("web");
  });

  it("returns null when no clipboard can be read", async () => {
    await expect(
      readClipboardText({
        readNative: async () => null,
        readWeb: async () => {
          throw new Error("denied");
        },
      }),
    ).resolves.toBeNull();
  });
});
