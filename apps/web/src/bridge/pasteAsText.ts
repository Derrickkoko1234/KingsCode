/**
 * "Paste as Plain Text" (the macOS Edit menu item, which emits the `paste-as-text` menu action).
 *
 * The menu item swallows Cmd+Alt+Shift+V, so nothing pastes by itself. The bridge reads the
 * clipboard's text natively (NSPasteboard on macOS; `navigator.clipboard` elsewhere) and hands it
 * to the focused element as a `paste` event carrying only `text/plain`. The composer's own paste
 * handler sees it exactly like a real paste (and `desktopPasteAsText` has already armed its
 * "bypass auto-attachment" flag). When nothing handles the event, the text is inserted directly.
 */

export interface PasteTarget {
  dispatchPaste: (text: string) => boolean;
  insertText: (text: string) => boolean;
}

/** Inserts `text` as a plain-text paste into the focused element; false when there is nothing to do. */
export function pastePlainText(text: string | null | undefined, target: PasteTarget): boolean {
  if (text === null || text === undefined || text.length === 0) return false;
  // `dispatchEvent` returns false when a handler called preventDefault, i.e. it took the paste.
  const handled = !target.dispatchPaste(text);
  if (handled) return true;
  return target.insertText(text);
}

/** Pastes into the focused element of `doc`. */
export function createDocumentPasteTarget(doc: Document = document): PasteTarget {
  return {
    dispatchPaste: (text) => {
      const element = doc.activeElement ?? doc.body;
      const clipboardData = new DataTransfer();
      clipboardData.setData("text/plain", text);
      return element.dispatchEvent(
        new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true }),
      );
    },
    insertText: (text) => doc.execCommand("insertText", false, text),
  };
}

export async function readClipboardText(options: {
  readonly readNative: () => Promise<string | null>;
  readonly readWeb: () => Promise<string>;
}): Promise<string | null> {
  try {
    const native = await options.readNative();
    if (native !== null) return native;
  } catch {
    // Fall through to the web clipboard.
  }
  try {
    return await options.readWeb();
  } catch {
    return null;
  }
}
