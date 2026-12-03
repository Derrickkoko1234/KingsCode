/**
 * Text selection that paints only the selected text in WebKit.
 *
 * The desktop app runs in WebKit on macOS and Linux (Tauri's webview). WebKit fills the space
 * between selected lines and blocks with the selection color, so a selection across a few rows
 * paints whole panels, paddings and line ends. Chromium paints only the glyphs. WebKit fills
 * those gaps with each block's `::selection` background, so index.css makes that background
 * transparent while this module is active, and the selected text is painted again through the
 * CSS Custom Highlight API, which never fills gaps.
 *
 * Only painting changes: what is selected, copied or dragged stays the browser's own selection.
 */

export const SELECTION_HIGHLIGHT_NAME = "kc-text-selection";

/** Set on the root element while the overlay paints selections. index.css keys on it. */
export const SELECTION_HIGHLIGHT_ROOT_ATTRIBUTE = "data-selection-highlight";

/**
 * Regions that keep the native selection: form fields and editors draw their own caret and
 * selection, and the PDF text layer has its own selection color. Keep in sync with the
 * `[data-selection-highlight]` rule in index.css.
 */
export const NATIVE_SELECTION_SELECTOR =
  'input, textarea, [contenteditable]:not([contenteditable="false"]), [data-pdf-text-layer]';

/** Painted above find and citation highlights, as the native selection is. */
const SELECTION_HIGHLIGHT_PRIORITY = 100;

/** True for WebKit engines (Safari, WKWebView, WebKitGTK), which fill selection gaps. */
export function paintsSelectionGaps(userAgent: string): boolean {
  return (
    /AppleWebKit\//.test(userAgent) && !/(?:Chrome|Chromium|CriOS|EdgiOS|Edg)\//.test(userAgent)
  );
}

type HighlightWindow = Window & typeof globalThis;

/**
 * Starts painting the document's selection through a custom highlight. Does nothing outside
 * WebKit unless `enabled` is passed, or where custom highlights are unsupported. Returns a
 * function that restores the native selection painting.
 */
export function installWebKitSelectionHighlight(
  win: HighlightWindow = window,
  options: { readonly enabled?: boolean } = {},
): (() => void) | undefined {
  const enabled = options.enabled ?? paintsSelectionGaps(win.navigator.userAgent);
  if (!enabled) return undefined;
  const highlights = win.CSS?.highlights;
  const HighlightCtor = win.Highlight;
  if (!highlights || typeof HighlightCtor !== "function") return undefined;

  const doc = win.document;
  const root = doc.documentElement;
  let frame = 0;

  const paint = () => {
    frame = 0;
    const ranges = selectedTextRanges(win.getSelection(), win);
    if (ranges.length === 0) {
      highlights.delete(SELECTION_HIGHLIGHT_NAME);
      return;
    }
    const highlight = new HighlightCtor(...ranges);
    highlight.priority = SELECTION_HIGHLIGHT_PRIORITY;
    highlights.set(SELECTION_HIGHLIGHT_NAME, highlight);
  };
  // A drag fires selectionchange on every pointer move; paint at most once per frame.
  const schedule = () => {
    if (frame === 0) frame = win.requestAnimationFrame(paint);
  };

  root.setAttribute(SELECTION_HIGHLIGHT_ROOT_ATTRIBUTE, "");
  doc.addEventListener("selectionchange", schedule);
  schedule();

  return () => {
    doc.removeEventListener("selectionchange", schedule);
    if (frame !== 0) win.cancelAnimationFrame(frame);
    frame = 0;
    highlights.delete(SELECTION_HIGHLIGHT_NAME);
    root.removeAttribute(SELECTION_HIGHLIGHT_ROOT_ATTRIBUTE);
  };
}

/**
 * One range per selected text node, leaving out text the native selection would not paint
 * (`user-select: none`) and text in regions that keep the native selection.
 */
export function selectedTextRanges(
  selection: Selection | null,
  win: HighlightWindow = window,
): Range[] {
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return [];
  const paintsElement = createPaintedElementCheck(win);
  const ranges: Range[] = [];
  for (let index = 0; index < selection.rangeCount; index += 1) {
    collectTextRanges(selection.getRangeAt(index), paintsElement, win.document, ranges);
  }
  return ranges;
}

function collectTextRanges(
  range: Range,
  paintsElement: (element: Element) => boolean,
  doc: Document,
  into: Range[],
): void {
  if (range.collapsed) return;
  const start = firstNodeAtOrAfter(range.startContainer, range.startOffset);
  if (!start) return;
  const walker = doc.createTreeWalker(range.commonAncestorContainer, NodeFilter.SHOW_TEXT);
  walker.currentNode = start;
  let node: Node | null = start.nodeType === Node.TEXT_NODE ? start : walker.nextNode();
  while (node) {
    if (!range.intersectsNode(node)) {
      // Past the end of the range; anything before its start was skipped by the walker start.
      if (range.comparePoint(node, 0) > 0) break;
    } else {
      const text = node as Text;
      const from = text === range.startContainer ? range.startOffset : 0;
      const to = text === range.endContainer ? range.endOffset : text.length;
      const parent = text.parentElement;
      if (to > from && parent && paintsElement(parent)) {
        const textRange = doc.createRange();
        textRange.setStart(text, from);
        textRange.setEnd(text, to);
        into.push(textRange);
      }
    }
    if (node === range.endContainer) break;
    node = walker.nextNode();
  }
}

/** The node a range boundary point sits before, in document order. */
function firstNodeAtOrAfter(container: Node, offset: number): Node | null {
  if (container.nodeType === Node.TEXT_NODE || !container.hasChildNodes()) return container;
  const child = container.childNodes[offset];
  if (child) return child;
  let node: Node | null = container;
  while (node && !node.nextSibling) node = node.parentNode;
  return node?.nextSibling ?? null;
}

/** Per-paint check, cached per element, of whether selected text in an element is painted. */
function createPaintedElementCheck(win: HighlightWindow): (element: Element) => boolean {
  const usedUserSelect = new Map<Element, string>();
  const resolveUserSelect = (element: Element): string => {
    const cached = usedUserSelect.get(element);
    if (cached !== undefined) return cached;
    const style = win.getComputedStyle(element);
    let value =
      style.getPropertyValue("user-select") || style.getPropertyValue("-webkit-user-select");
    // `auto` takes `none` or `all` from the parent (WebKit also inherits the property itself).
    if (value === "" || value === "auto") {
      const parent = element.parentElement;
      const parentValue = parent ? resolveUserSelect(parent) : "text";
      value = parentValue === "none" || parentValue === "all" ? parentValue : "text";
    }
    usedUserSelect.set(element, value);
    return value;
  };
  const painted = new Map<Element, boolean>();
  return (element) => {
    const cached = painted.get(element);
    if (cached !== undefined) return cached;
    const result =
      element.closest(NATIVE_SELECTION_SELECTOR) === null && resolveUserSelect(element) !== "none";
    painted.set(element, result);
    return result;
  };
}
