// Shows an agent's `html_render` page (charts, dashboards, mockups) from the daemon, sized to
// its content like the desktop's inline frame. Links leave for the system browser.
import {
  htmlRenderFileName,
  htmlRenderFrameHeight,
  type HtmlRenderReference,
} from "@t3tools/shared/htmlRender";
import { useEffect, useState } from "react";
import { ActivityIndicator, Linking, Pressable, StyleSheet, Text, View } from "react-native";
import { WebView } from "react-native-webview";

import { spacing, useBrowserColors } from "./browserRows.tsx";
import type { ThreadSession } from "./watchThread.ts";

// Reports the page's own height so the frame fits it instead of scrolling inside the timeline.
const MEASURE_HEIGHT_SCRIPT = `(function () {
  function send() {
    var height = Math.max(document.documentElement.scrollHeight, document.body ? document.body.scrollHeight : 0);
    window.ReactNativeWebView.postMessage(JSON.stringify({ height: height }));
  }
  if (window.ResizeObserver) new ResizeObserver(send).observe(document.documentElement);
  window.addEventListener("load", send);
  send();
})(); true;`;

/** Loads one HTML render through a freshly signed asset URL. */
export function HtmlRenderView({
  reference,
  session,
}: {
  readonly reference: HtmlRenderReference;
  readonly session: ThreadSession | undefined;
}) {
  const colors = useBrowserColors();
  const [widthPx, setWidthPx] = useState(0);
  const [contentHeightPx, setContentHeightPx] = useState<number>();
  const [url, setUrl] = useState<string | null>(null);
  const [hasFailed, setHasFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const { attachmentId, title } = reference;

  useEffect(() => {
    if (!session) return;
    const controller = new AbortController();
    setHasFailed(false);
    session
      .createAssetUrl(
        {
          resource: {
            _tag: "attachment",
            attachmentId,
            fileName: htmlRenderFileName(title),
            mimeType: "text/html",
            disposition: "inline",
          },
        },
        controller.signal,
      )
      .then(
        (signedUrl) => {
          if (!controller.signal.aborted) setUrl(signedUrl);
        },
        () => {
          if (!controller.signal.aborted) setHasFailed(true);
        },
      );
    return () => controller.abort();
  }, [session, attachmentId, title, attempt]);

  const heightPx = htmlRenderFrameHeight(reference, widthPx || 375, contentHeightPx);
  return (
    <View
      onLayout={({ nativeEvent }) => setWidthPx(nativeEvent.layout.width)}
      style={[styles.frame, { backgroundColor: colors.card, borderColor: colors.line }]}
    >
      <Text numberOfLines={1} style={[styles.title, { color: colors.muted }]}>
        {title}
      </Text>
      {hasFailed ? (
        <Pressable
          accessibilityRole="button"
          onPress={() => setAttempt((count) => count + 1)}
          style={styles.status}
        >
          <Text style={{ color: colors.muted }}>Couldn’t load this page.</Text>
          <Text style={{ color: colors.accent }}>Try again</Text>
        </Pressable>
      ) : url ? (
        <WebView<unknown>
          source={{ uri: url }}
          style={[styles.webView, { height: heightPx }]}
          scrollEnabled={false}
          injectedJavaScript={MEASURE_HEIGHT_SCRIPT}
          onMessage={({ nativeEvent }) => {
            try {
              const message: unknown = JSON.parse(nativeEvent.data);
              if (
                typeof message === "object" &&
                message !== null &&
                "height" in message &&
                typeof message.height === "number"
              ) {
                setContentHeightPx(message.height);
              }
            } catch {
              // Pages may post their own messages; only height reports matter here.
            }
          }}
          onShouldStartLoadWithRequest={({ url: target, isTopFrame }) => {
            if (!isTopFrame || target === url || target === "about:blank") return true;
            if (/^https?:\/\//i.test(target)) void Linking.openURL(target).catch(() => {});
            return false;
          }}
          javaScriptCanOpenWindowsAutomatically={false}
          allowFileAccess={false}
          allowFileAccessFromFileURLs={false}
          allowUniversalAccessFromFileURLs={false}
          dataDetectorTypes="none"
          onError={() => setHasFailed(true)}
          onContentProcessDidTerminate={() => setHasFailed(true)}
          onRenderProcessGone={() => setHasFailed(true)}
        />
      ) : (
        <View style={[styles.status, { height: heightPx }]}>
          {session ? (
            <ActivityIndicator accessibilityLabel={`Loading ${title}`} />
          ) : (
            <Text style={{ color: colors.muted }}>Connect to this machine to view this page.</Text>
          )}
        </View>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  frame: {
    overflow: "hidden",
    borderRadius: 16,
    borderCurve: "continuous",
    borderWidth: StyleSheet.hairlineWidth,
  },
  title: {
    fontSize: 13,
    fontWeight: "600",
    paddingHorizontal: spacing.md,
    paddingVertical: spacing.sm,
  },
  webView: { backgroundColor: "transparent" },
  status: { alignItems: "center", justifyContent: "center", gap: spacing.xs, padding: spacing.lg },
});
