// Draws a Mermaid diagram with pele, the renderer the desktop uses, inside an isolated offline
// WebView. Falls back to the diagram source when it cannot be rendered.
import peleScript from "pele/global";
import { useMemo, useState } from "react";
import { StyleSheet, Text, useColorScheme, View } from "react-native";
import { WebView } from "react-native-webview";

import { spacing, useBrowserColors } from "./browserRows.tsx";
import { CodeBlock } from "./CodeBlock.tsx";

const DIAGRAM_ORIGIN = "https://diagram.invalid";
const DIAGRAM_URL = `${DIAGRAM_ORIGIN}/`;
const MIN_HEIGHT_PX = 80;
const MAX_HEIGHT_PX = 1_200;
const nonce = "kingscode-diagram";

/** Keeps `</script>` and similar sequences in embedded text from closing the script element. */
function scriptLiteral(value: string) {
  return JSON.stringify(value).replace(/</g, "\\u003c");
}

/** Renders `source` as a diagram sized to its content. */
export function MermaidDiagram({ source }: { readonly source: string }) {
  const colors = useBrowserColors();
  const isDark = useColorScheme() === "dark";
  const [heightPx, setHeightPx] = useState<number | null>(null);
  const [hasFailed, setHasFailed] = useState(false);
  const html = useMemo(
    () => `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-${nonce}'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'">
<style>
  html, body { margin: 0; padding: 0; background: transparent; }
  body { color-scheme: ${isDark ? "dark" : "light"}; font: 14px -apple-system, system-ui, sans-serif; }
  #diagram {
    --pele-bg: ${colors.card};
    --pele-fg: ${colors.text};
    --pele-muted: ${colors.muted};
    --pele-line: ${colors.muted};
    --pele-surface: ${colors.raised};
    --pele-surface-alt: ${colors.background};
    --pele-border: ${colors.line};
    --pele-accent: ${colors.accent};
    --pele-critical: ${colors.danger};
  }
  svg { display: block; max-width: 100%; height: auto; margin: 0 auto; }
</style>
</head>
<body>
<div id="diagram"></div>
<script nonce="${nonce}">${peleScript}</script>
<script nonce="${nonce}">
  (function () {
    function send(message) { window.ReactNativeWebView.postMessage(JSON.stringify(message)); }
    try {
      var element = document.getElementById("diagram");
      pele.mount(element, ${scriptLiteral(source)}, {
        zoom: false,
        onRender: function () {
          requestAnimationFrame(function () {
            send({ height: Math.ceil(element.getBoundingClientRect().height) });
          });
        },
        onError: function () { send({ error: true }); },
      });
    } catch (error) {
      send({ error: true });
    }
  })();
</script>
</body>
</html>`,
    [source, isDark, colors],
  );

  if (hasFailed) {
    return (
      <View style={styles.fallback}>
        <Text style={[styles.note, { color: colors.muted }]}>Couldn’t draw this diagram.</Text>
        <CodeBlock code={source} language="mermaid" />
      </View>
    );
  }

  return (
    <View
      accessibilityRole="image"
      accessibilityLabel="Diagram"
      style={[
        styles.frame,
        { backgroundColor: colors.card, borderColor: colors.line, height: heightPx ?? 160 },
      ]}
    >
      <WebView<unknown>
        source={{ html, baseUrl: DIAGRAM_URL }}
        originWhitelist={[DIAGRAM_ORIGIN]}
        onShouldStartLoadWithRequest={({ url }) => url === DIAGRAM_URL || url === "about:blank"}
        style={styles.webView}
        scrollEnabled={false}
        javaScriptEnabled
        javaScriptCanOpenWindowsAutomatically={false}
        allowFileAccess={false}
        allowFileAccessFromFileURLs={false}
        allowUniversalAccessFromFileURLs={false}
        domStorageEnabled={false}
        mixedContentMode="never"
        dataDetectorTypes="none"
        onMessage={({ nativeEvent }) => {
          try {
            const message: unknown = JSON.parse(nativeEvent.data);
            if (typeof message !== "object" || message === null) return;
            if ("error" in message) setHasFailed(true);
            else if ("height" in message && typeof message.height === "number") {
              setHeightPx(Math.min(MAX_HEIGHT_PX, Math.max(MIN_HEIGHT_PX, message.height + 24)));
            }
          } catch {
            setHasFailed(true);
          }
        }}
        onError={() => setHasFailed(true)}
        onContentProcessDidTerminate={() => setHasFailed(true)}
        onRenderProcessGone={() => setHasFailed(true)}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  frame: {
    overflow: "hidden",
    borderRadius: 14,
    borderCurve: "continuous",
    borderWidth: StyleSheet.hairlineWidth,
    paddingVertical: spacing.md,
  },
  webView: { flex: 1, backgroundColor: "transparent" },
  fallback: { gap: spacing.xs },
  note: { fontSize: 13 },
});
