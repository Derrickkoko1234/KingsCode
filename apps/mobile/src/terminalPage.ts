// Hosts xterm in an isolated, inline document with no external resources.
import fitScript from "@xterm/addon-fit/lib/addon-fit.js";
import terminalStyles from "@xterm/xterm/css/xterm.css";
import terminalScript from "@xterm/xterm/lib/xterm.js";

/** The document's local base URL and the sole origin accepted by the terminal bridge. */
export const TERMINAL_ORIGIN = "https://terminal.invalid";

const nonce = "kingscode-terminal";

/** Keeps the HTML source stable when sizes, colors or the daemon connection change. */
export const terminalPage = {
  baseUrl: `${TERMINAL_ORIGIN}/`,
  html: `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1, interactive-widget=resizes-content">
  <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-${nonce}'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
  <style>
    ${terminalStyles}
    html, body { width: 100%; height: 100%; margin: 0; overflow: hidden; }
    #terminal { position: absolute; inset: 6px 8px; }
    #terminal .xterm-helper-textarea { font-size: 16px; }
  </style>
</head>
<body>
  <div id="terminal" aria-label="Interactive terminal"></div>
  <script nonce="${nonce}">${terminalScript.replace(/<\/script/gi, "<\\/script")}</script>
  <script nonce="${nonce}">${fitScript.replace(/<\/script/gi, "<\\/script")}</script>
  <script nonce="${nonce}">
    const mount = document.getElementById("terminal");
    const terminal = new Terminal({
      cursorBlink: true,
      fontSize: 14,
      linkHandler: { activate() {} },
    });
    const fit = new FitAddon.FitAddon();
    terminal.loadAddon(fit);
    terminal.open(mount);
    mount.addEventListener("click", () => terminal.focus());

    const post = (message) => window.ReactNativeWebView.postMessage(JSON.stringify(message));
    let isReplaying = false;
    terminal.onData((data) => {
      if (!isReplaying) post({ type: "input", data, binary: false });
    });
    terminal.onBinary((data) => {
      if (!isReplaying) post({ type: "input", data, binary: true });
    });

    let frame = 0;
    let lastSize = "";
    function measure() {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        if (mount.clientWidth === 0 || mount.clientHeight === 0) return;
        const size = fit.proposeDimensions();
        if (!size || !Number.isInteger(size.cols) || !Number.isInteger(size.rows)) return;
        const cols = Math.min(size.cols, 1000);
        const rows = Math.min(size.rows, 500);
        const sizeKey = cols + ":" + rows;
        if (sizeKey === lastSize) return;
        if (terminal.cols !== cols || terminal.rows !== rows) terminal.resize(cols, rows);
        lastSize = sizeKey;
        post({ type: "resize", cols, rows });
      });
    }
    new ResizeObserver(measure).observe(mount);
    window.visualViewport?.addEventListener("resize", measure);
    window.addEventListener("resize", measure);

    window.kingsCodeTerminal = {
      beginReplay() {
        // Reset in xterm's write queue so pending bytes from the old process land first.
        terminal.write("", () => {
          isReplaying = true;
          terminal.reset();
        });
      },
      write(base64) {
        terminal.write(Uint8Array.from(atob(base64), (character) => character.charCodeAt(0)));
      },
      endReplay() {
        // Replay can contain device queries. Only the live stream should answer them.
        terminal.write("", () => { isReplaying = false; });
      },
      shortcut(key) {
        if (!isReplaying) post({
          type: "shortcut", key, applicationCursorKeys: terminal.modes.applicationCursorKeysMode,
        });
      },
      setTheme(background, foreground, selectionBackground) {
        document.body.style.backgroundColor = background;
        terminal.options.theme = { background, foreground, cursor: foreground, selectionBackground };
      },
    };
    measure();
  </script>
</body>
</html>`,
};
