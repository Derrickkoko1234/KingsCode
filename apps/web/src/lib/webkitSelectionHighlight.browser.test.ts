import { afterEach, describe, expect, it } from "vite-plus/test";

import "~/index.css";
import {
  SELECTION_HIGHLIGHT_NAME,
  SELECTION_HIGHLIGHT_ROOT_ATTRIBUTE,
  installWebKitSelectionHighlight,
  paintsSelectionGaps,
  selectedTextRanges,
} from "./webkitSelectionHighlight";

const SAFARI =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
const WKWEBVIEW =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const WEBKITGTK =
  "Mozilla/5.0 (X11; Ubuntu; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";
const CHROME =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const EDGE_WEBVIEW2 = `${CHROME} Edg/140.0.0.0`;
const FIREFOX =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 14.0; rv:140.0) Gecko/20100101 Firefox/140.0";

let cleanup: (() => void) | undefined;

afterEach(() => {
  cleanup?.();
  cleanup = undefined;
  window.getSelection()?.removeAllRanges();
  document.body.replaceChildren();
});

function mount(html: string): HTMLElement {
  const container = document.createElement("div");
  container.innerHTML = html;
  document.body.append(container);
  return container;
}

function selectContents(node: Node): Selection {
  const selection = window.getSelection()!;
  const range = document.createRange();
  range.selectNodeContents(node);
  selection.removeAllRanges();
  selection.addRange(range);
  return selection;
}

const texts = (ranges: readonly AbstractRange[]) =>
  ranges.map((range) => (range as Range).toString());

describe("paintsSelectionGaps", () => {
  it("is true for WebKit engines", () => {
    expect(paintsSelectionGaps(SAFARI)).toBe(true);
    expect(paintsSelectionGaps(WKWEBVIEW)).toBe(true);
    expect(paintsSelectionGaps(WEBKITGTK)).toBe(true);
  });

  it("is false for Chromium and Gecko", () => {
    expect(paintsSelectionGaps(CHROME)).toBe(false);
    expect(paintsSelectionGaps(EDGE_WEBVIEW2)).toBe(false);
    expect(paintsSelectionGaps(FIREFOX)).toBe(false);
  });
});

describe("selectedTextRanges", () => {
  it("returns one range per selected text node across blocks", () => {
    const container = mount("<h2>Setup</h2><p>Account <b>signed</b> in</p><p>Runtime</p>");
    expect(texts(selectedTextRanges(selectContents(container)))).toEqual([
      "Setup",
      "Account ",
      "signed",
      " in",
      "Runtime",
    ]);
  });

  it("trims the first and last text nodes to the selection offsets", () => {
    const container = mount("<p>Binary path</p><p>Path to the binary</p>");
    const [first, second] = container.querySelectorAll("p");
    const range = document.createRange();
    range.setStart(first!.firstChild!, 7);
    range.setEnd(second!.firstChild!, 4);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    expect(texts(selectedTextRanges(selection))).toEqual(["path", "Path"]);
  });

  it("skips unselectable text and regions that keep the native selection", () => {
    const container = mount(
      [
        "<p>before</p>",
        '<p class="select-none">line <span>numbers</span></p>',
        '<div contenteditable="true">editor <span contenteditable="false">chip</span></div>',
        '<div data-pdf-text-layer=""><span>pdf</span></div>',
        "<p>after</p>",
      ].join(""),
    );
    expect(texts(selectedTextRanges(selectContents(container)))).toEqual(["before", "after"]);
  });

  it("returns nothing for a collapsed selection", () => {
    const container = mount("<p>text</p>");
    const selection = window.getSelection()!;
    selection.collapse(container.querySelector("p")!.firstChild!, 2);
    expect(selectedTextRanges(selection)).toEqual([]);
  });
});

describe("installWebKitSelectionHighlight", () => {
  it("does nothing outside WebKit unless enabled", () => {
    expect(installWebKitSelectionHighlight(window)).toBeUndefined();
    expect(document.documentElement.hasAttribute(SELECTION_HIGHLIGHT_ROOT_ATTRIBUTE)).toBe(false);
  });

  it("hides the native selection background and paints the selected text", async () => {
    const container = mount("<h2>Setup</h2><p>Account</p>");
    cleanup = installWebKitSelectionHighlight(window, { enabled: true });
    expect(document.documentElement.hasAttribute(SELECTION_HIGHLIGHT_ROOT_ATTRIBUTE)).toBe(true);
    expect(getComputedStyle(container.querySelector("p")!, "::selection").backgroundColor).toBe(
      "rgba(0, 0, 0, 0)",
    );

    selectContents(container);
    await expect
      .poll(() => texts([...(CSS.highlights.get(SELECTION_HIGHLIGHT_NAME) ?? [])]))
      .toEqual(["Setup", "Account"]);

    window.getSelection()!.removeAllRanges();
    await expect.poll(() => CSS.highlights.has(SELECTION_HIGHLIGHT_NAME)).toBe(false);
  });

  it("keeps a selection background in fields and editors", () => {
    const container = mount(
      '<input value="field"><textarea>area</textarea><div contenteditable="true"><p>editor</p></div><p>page</p>',
    );
    cleanup = installWebKitSelectionHighlight(window, { enabled: true });
    const selectionBackground = (selector: string) =>
      getComputedStyle(container.querySelector(selector)!, "::selection").backgroundColor;
    expect(selectionBackground("input")).not.toBe("rgba(0, 0, 0, 0)");
    expect(selectionBackground("textarea")).not.toBe("rgba(0, 0, 0, 0)");
    expect(selectionBackground("[contenteditable] p")).not.toBe("rgba(0, 0, 0, 0)");
    expect(selectionBackground(":scope > p")).toBe("rgba(0, 0, 0, 0)");
  });

  it("restores native painting on cleanup", async () => {
    const container = mount("<p>text</p>");
    const dispose = installWebKitSelectionHighlight(window, { enabled: true })!;
    selectContents(container);
    await expect.poll(() => CSS.highlights.has(SELECTION_HIGHLIGHT_NAME)).toBe(true);
    dispose();
    expect(CSS.highlights.has(SELECTION_HIGHLIGHT_NAME)).toBe(false);
    expect(document.documentElement.hasAttribute(SELECTION_HIGHLIGHT_ROOT_ATTRIBUTE)).toBe(false);
  });
});
