// Mounts the terminal page and binds its bridge to one daemon attachment at a time.
import AsyncStorage from "@react-native-async-storage/async-storage";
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

import { spacing, useBrowserColors } from "./browserRows.tsx";
import {
  encodeTerminalControl,
  encodeTerminalOutput,
  encodeTerminalShortcut,
  parseHiddenShortcuts,
  parseTerminalMessage,
  terminalShortcuts,
  type TerminalGrid,
  type TerminalShortcut,
  type TerminalToolbarKey,
} from "./terminalBridge.ts";
import { TERMINAL_ORIGIN, terminalPage } from "./terminalPage.ts";
import { ThreadActionButton } from "./threadActionButton.tsx";
import type { ThreadSession } from "./watchThread.ts";

const shortcutKeys = Object.keys(terminalShortcuts) as TerminalShortcut[];
const toolbarKeys: TerminalToolbarKey[] = [
  ...shortcutKeys.slice(0, 2),
  "Control",
  ...shortcutKeys.slice(2),
];
const hiddenShortcutsKey = "kingscode.terminal.hidden-shortcuts.v1";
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
  const [hidden, setHidden] = useState<TerminalToolbarKey[]>();
  const [isEditing, setIsEditing] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [preferenceError, setPreferenceError] = useState<string>();

  useEffect(() => {
    let active = true;
    void AsyncStorage.getItem(hiddenShortcutsKey).then(
      (value) => {
        if (active) setHidden(parseHiddenShortcuts(value));
      },
      () => {
        if (!active) return;
        setHidden([]);
        setPreferenceError("Could not load shortcut preferences.");
      },
    );
    return () => {
      active = false;
    };
  }, []);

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

  const { card: background, text, line } = colors;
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

  async function editShortcuts() {
    if (!hidden || isSaving) return;
    setPreferenceError(undefined);
    if (!isEditing) {
      updateControl(false);
      setIsEditing(true);
      return;
    }
    setIsSaving(true);
    try {
      await AsyncStorage.setItem(hiddenShortcutsKey, JSON.stringify(hidden));
    } catch {
      setPreferenceError(
        "Shortcut changes apply only to this terminal. Could not save preferences.",
      );
    } finally {
      setIsEditing(false);
      setIsSaving(false);
    }
  }

  function renderShortcut(key: TerminalToolbarKey) {
    const { label, name } =
      key === "Control" ? { label: "Ctrl", name: "Control" } : terminalShortcuts[key];
    if (isEditing && hidden) {
      const visible = !hidden.includes(key);
      return (
        <ThreadActionButton
          key={key}
          label={label}
          accessibilityLabel={`Show ${name}`}
          role="checkbox"
          checked={visible}
          disabled={isSaving}
          onPress={() =>
            setHidden(visible ? [...hidden, key] : hidden.filter((item) => item !== key))
          }
        />
      );
    }
    if (hidden?.includes(key)) return null;
    if (key === "Control") {
      return (
        <ThreadActionButton
          key={key}
          label={label}
          accessibilityLabel="Control for next key"
          role="checkbox"
          checked={hasControl}
          disabled={!canWrite}
          onPress={() => updateControl(!stickyControl.current)}
        />
      );
    }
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
          style={{ backgroundColor: background }}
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
        <View style={[styles.status, { backgroundColor: colors.card, borderColor: colors.line }]}>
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
      {preferenceError && (
        <Text accessibilityRole="alert" style={{ color: colors.danger }}>
          {preferenceError}
        </Text>
      )}
      <View style={styles.toolbar}>
        <ScrollView
          horizontal
          style={styles.shortcutScroll}
          contentContainerStyle={styles.shortcuts}
          keyboardShouldPersistTaps="always"
        >
          {toolbarKeys.map(renderShortcut)}
        </ScrollView>
        <ThreadActionButton
          label={isEditing ? "Done" : "Edit"}
          accessibilityLabel={isEditing ? "Save visible shortcuts" : "Edit visible shortcuts"}
          disabled={!hidden || isSaving}
          onPress={() => void editShortcuts()}
        />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  surface: { flex: 1 },
  toolbar: { flexDirection: "row", alignItems: "center", paddingRight: spacing.sm },
  shortcutScroll: { flex: 1 },
  shortcuts: { gap: spacing.sm, paddingHorizontal: spacing.md, paddingVertical: spacing.sm },
  status: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    padding: spacing.md,
    borderTopWidth: StyleSheet.hairlineWidth,
  },
  statusText: { flex: 1, fontSize: 15, fontWeight: "500" },
});
