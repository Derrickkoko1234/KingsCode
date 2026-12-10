// Mounts the terminal page and binds its bridge to one daemon attachment at a time.
import {
  chunkTerminalWrite,
  skipTerminalSnapshotContinuation,
  TERMINAL_SEQUENCE_GROUND,
  type TerminalSessionStatus,
  type TerminalSummary,
  type ThreadId,
} from "@t3tools/contracts";
import { Base64 } from "effect/encoding";
import { useEffect, useRef, useState } from "react";
import { ScrollView, StyleSheet, Text, View } from "react-native";
import { WebView, type WebViewMessageEvent } from "react-native-webview";

import { useBrowserColors } from "./browserRows.tsx";
import {
  encodeTerminalControl,
  encodeTerminalOutput,
  encodeTerminalShortcut,
  parseTerminalMessage,
  terminalShortcuts,
  type TerminalGrid,
  type TerminalShortcut,
} from "./terminalBridge.ts";
import { TERMINAL_ORIGIN, terminalPage } from "./terminalPage.ts";
import { ThreadActionButton } from "./threadActionButton.tsx";
import type { ThreadSession } from "./watchThread.ts";

const shortcutKeys = Object.keys(terminalShortcuts) as TerminalShortcut[];
const allowedOrigins = [TERMINAL_ORIGIN];

type AttachmentStatus = {
  readonly kind: TerminalSessionStatus | "attaching" | "closed" | "unavailable";
  readonly message?: string;
};

function exitMessage(exitCode: number | null, exitSignal: number | null) {
  if (exitSignal !== null) return `Process exited on signal ${exitSignal}.`;
  if (exitCode !== null) return `Process exited with code ${exitCode}.`;
  return "Process exited.";
}

/** Renders the selected PTY and detaches it when the view or machine session changes. */
export function TerminalSurface({
  session,
  threadId,
  terminal,
  isChanging,
  onReopen,
}: {
  readonly session: ThreadSession | undefined;
  readonly threadId: ThreadId;
  readonly terminal: TerminalSummary;
  readonly isChanging: boolean;
  readonly onReopen: (size: TerminalGrid | null) => void;
}) {
  const colors = useBrowserColors();
  const webView = useRef<WebView<unknown>>(null);
  const grid = useRef<TerminalGrid | null>(null);
  const actions = useRef<{ write: (data: string, binary: boolean) => void; resize: () => void }>(
    null,
  );
  const stickyControl = useRef(false);
  const [hasControl, setHasControl] = useState(false);
  const [isReady, setIsReady] = useState(false);
  const [pageFailed, setPageFailed] = useState(false);
  const [pageVersion, setPageVersion] = useState(0);
  const [retryCount, setRetryCount] = useState(0);
  const [status, setStatus] = useState<AttachmentStatus>({ kind: "attaching" });
  const [commandError, setCommandError] = useState<string>();
  const { terminalId, pid } = terminal;
  const canWrite = isReady && !pageFailed && session !== undefined && status.kind === "running";

  useEffect(() => {
    if (canWrite) return;
    stickyControl.current = false;
    setHasControl(false);
  }, [canWrite]);

  const { background, text, line } = colors;
  useEffect(() => {
    if (!isReady) return;
    webView.current?.injectJavaScript(
      `window.kingsCodeTerminal.setTheme(${JSON.stringify(background)},${JSON.stringify(text)},${JSON.stringify(line)}); true;`,
    );
  }, [isReady, background, text, line]);

  useEffect(() => {
    const size = grid.current;
    if (!session || !isReady || pageFailed || !size) return;
    const target = { threadId, terminalId };
    let isRunning = false;
    let isDisposed = false;
    let processVersion = 0;
    let sequenceState = TERMINAL_SEQUENCE_GROUND;
    let pendingWrite = Promise.resolve();
    let isResizing = false;
    let sentSize: TerminalGrid | null = null;
    setStatus({ kind: "attaching" });
    setCommandError(undefined);

    const inject = (code: string) => webView.current?.injectJavaScript(`${code}; true;`);

    function writeOutput(data: string, dataBase64?: string) {
      const bytes = dataBase64 === undefined ? undefined : Base64.decode(dataBase64);
      for (const encoded of encodeTerminalOutput(
        bytes?._tag === "Success" ? bytes.success : data,
      )) {
        inject(`window.kingsCodeTerminal.write(${JSON.stringify(encoded)})`);
      }
    }

    function replay(data: string, dataBase64?: string) {
      inject("window.kingsCodeTerminal.beginReplay()");
      writeOutput(data, dataBase64);
      inject("window.kingsCodeTerminal.endReplay()");
    }

    async function resize() {
      if (!session || !isRunning || isResizing || isDisposed) return;
      isResizing = true;
      try {
        // Keep only the newest measurement while the previous resize is in flight.
        while (isRunning && !isDisposed && grid.current && sentSize !== grid.current) {
          const current = grid.current;
          const version = processVersion;
          sentSize = current;
          try {
            await session.resizeTerminal({ ...target, ...current });
          } catch {
            if (!isDisposed && version === processVersion)
              setCommandError("Could not resize the terminal.");
          }
        }
      } finally {
        isResizing = false;
      }
    }

    actions.current = {
      resize: () => void resize(),
      write(data, binary) {
        if (!isRunning || isDisposed) return;
        const version = processVersion;
        pendingWrite = pendingWrite
          .then(async () => {
            for (const chunk of chunkTerminalWrite(data)) {
              if (!isRunning || isDisposed || version !== processVersion) return;
              await session.writeTerminal({
                ...target,
                data: chunk,
                ...(binary ? { binary } : {}),
              });
            }
          })
          .catch(() => {
            if (!isDisposed && version === processVersion)
              setCommandError("Could not send terminal input.");
          });
      },
    };

    const unsubscribe = session.attachTerminal(
      { ...target, ...size },
      (event) => {
        switch (event.type) {
          case "snapshot":
          case "restarted": {
            const { snapshot } = event;
            processVersion += 1;
            isRunning = snapshot.status === "running";
            sentSize = null;
            sequenceState = snapshot.historySequenceState ?? TERMINAL_SEQUENCE_GROUND;
            replay(snapshot.history, snapshot.historyBase64);
            setStatus({
              kind: snapshot.status,
              message:
                snapshot.status === "exited"
                  ? exitMessage(snapshot.exitCode, snapshot.exitSignal)
                  : snapshot.error,
            });
            void resize();
            break;
          }
          case "output": {
            const next = skipTerminalSnapshotContinuation(sequenceState, event.data);
            sequenceState = next.state;
            writeOutput(next.data, event.dataBase64);
            break;
          }
          case "cleared":
            sequenceState = TERMINAL_SEQUENCE_GROUND;
            replay(event.pendingControlSequence ?? "");
            break;
          case "exited":
            isRunning = false;
            setStatus({ kind: "exited", message: exitMessage(event.exitCode, event.exitSignal) });
            break;
          case "error":
            isRunning = false;
            setStatus({ kind: "error", message: event.message });
            break;
          case "closed":
            isRunning = false;
            setStatus({ kind: "closed", message: "Terminal closed." });
            break;
          case "activity":
            break;
        }
      },
      () => {
        isRunning = false;
        setStatus({ kind: "unavailable", message: "Could not attach to the terminal." });
      },
    );

    return () => {
      isDisposed = true;
      actions.current = null;
      unsubscribe();
    };
    // The daemon creates a new PTY on reopen, even when the terminal ID is unchanged.
  }, [isReady, pageFailed, pid, retryCount, session, terminalId, threadId]);

  function updateControl(value: boolean) {
    stickyControl.current = value;
    setHasControl(value);
  }

  function receiveMessage({ nativeEvent }: WebViewMessageEvent) {
    if (
      nativeEvent.url !== TERMINAL_ORIGIN &&
      nativeEvent.url !== terminalPage.baseUrl &&
      nativeEvent.url !== "about:blank"
    )
      return;
    const message = parseTerminalMessage(nativeEvent.data);
    if (!message) return;
    if (message.type === "resize") {
      if (grid.current?.cols === message.cols && grid.current?.rows === message.rows) return;
      grid.current = { cols: message.cols, rows: message.rows };
      setIsReady(true);
      actions.current?.resize();
      return;
    }
    if (!canWrite || !actions.current) return;
    const control = stickyControl.current;
    if (message.type === "shortcut") {
      updateControl(false);
      actions.current.write(
        encodeTerminalShortcut(message.key, control, message.applicationCursorKeys),
        false,
      );
    } else {
      if (!message.binary) updateControl(false);
      actions.current.write(
        control && !message.binary ? encodeTerminalControl(message.data) : message.data,
        message.binary,
      );
    }
  }

  function renderShortcut(key: TerminalShortcut) {
    const { label, name } = terminalShortcuts[key];
    return (
      <ThreadActionButton
        key={key}
        label={label}
        accessibilityLabel={name}
        disabled={!canWrite}
        onPress={() =>
          webView.current?.injectJavaScript(
            `window.kingsCodeTerminal.shortcut(${JSON.stringify(key)}); true;`,
          )
        }
      />
    );
  }

  function retryPage() {
    grid.current = null;
    setIsReady(false);
    setPageFailed(false);
    setPageVersion((version) => version + 1);
  }

  const canReopen = status.kind === "exited" || status.kind === "error" || status.kind === "closed";
  const statusMessage =
    commandError ??
    status.message ??
    (session && isReady && (status.kind === "attaching" || status.kind === "starting")
      ? "Attaching to terminal…"
      : undefined);
  return (
    <View style={styles.surface}>
      {pageFailed ? (
        <View style={styles.status}>
          <Text accessibilityRole="alert" style={{ color: colors.text }}>
            Could not load the terminal display.
          </Text>
          <ThreadActionButton label="Retry display" onPress={retryPage} />
        </View>
      ) : (
        <WebView<unknown>
          key={pageVersion}
          ref={webView}
          source={terminalPage}
          style={{ backgroundColor: colors.background }}
          accessibilityLabel={`Interactive terminal ${terminal.terminalId}`}
          originWhitelist={allowedOrigins}
          onShouldStartLoadWithRequest={({ url }) =>
            url === terminalPage.baseUrl || url === "about:blank"
          }
          javaScriptEnabled
          javaScriptCanOpenWindowsAutomatically={false}
          onOpenWindow={() => {}}
          allowFileAccess={false}
          allowFileAccessFromFileURLs={false}
          allowUniversalAccessFromFileURLs={false}
          domStorageEnabled={false}
          mixedContentMode="never"
          dataDetectorTypes="none"
          onMessage={receiveMessage}
          onError={() => setPageFailed(true)}
          onContentProcessDidTerminate={() => setPageFailed(true)}
          onRenderProcessGone={() => setPageFailed(true)}
        />
      )}
      {!pageFailed && statusMessage && (
        <View style={[styles.status, { borderColor: colors.line }]}>
          <Text
            accessibilityLiveRegion="polite"
            style={[styles.statusText, { color: colors.text }]}
          >
            {statusMessage}
          </Text>
          {canReopen && (
            <ThreadActionButton
              label="Reopen"
              disabled={!session || isChanging}
              onPress={() => onReopen(grid.current)}
            />
          )}
          {status.kind === "unavailable" && (
            <ThreadActionButton
              label="Retry attachment"
              disabled={!session}
              onPress={() => setRetryCount((count) => count + 1)}
            />
          )}
        </View>
      )}
      <ScrollView
        horizontal
        style={[styles.toolbar, { borderColor: colors.line }]}
        contentContainerStyle={styles.shortcuts}
        keyboardShouldPersistTaps="always"
      >
        {shortcutKeys.slice(0, 2).map(renderShortcut)}
        <ThreadActionButton
          label="Ctrl"
          accessibilityLabel="Control for next key"
          role="checkbox"
          checked={hasControl}
          disabled={!canWrite}
          onPress={() => updateControl(!stickyControl.current)}
        />
        {shortcutKeys.slice(2).map(renderShortcut)}
      </ScrollView>
    </View>
  );
}

const styles = StyleSheet.create({
  surface: { flex: 1 },
  toolbar: { flexGrow: 0, borderTopWidth: StyleSheet.hairlineWidth },
  shortcuts: { gap: 6, paddingHorizontal: 8, paddingVertical: 6 },
  status: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    padding: 8,
    borderTopWidth: StyleSheet.hairlineWidth,
  },
  statusText: { flex: 1 },
});
