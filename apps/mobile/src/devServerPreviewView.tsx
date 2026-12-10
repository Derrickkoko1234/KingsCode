// Hosts one ephemeral, path-restricted WebView for a paired dev server.
import { useEffect, useMemo, useRef, useState } from "react";
import { ActivityIndicator, StyleSheet, Text, View } from "react-native";
import { WebView } from "react-native-webview";

import { useBrowserColors } from "./browserRows.tsx";
import {
  getDisplayedPreviewPath,
  isPreviewNavigationAllowed,
  watchPreviewTunnel,
  type PreviewProxy,
} from "./devServerPreview.ts";
import { ThreadActionButton } from "./threadActionButton.tsx";
import type { ThreadSession } from "./watchThread.ts";

// The package's origin filter hands rejected URLs to Linking before calling our callback.
const delegatedOrigins = ["*"];
const desktopUserAgent =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

/** Opens a preview while its session, target, and retry attempt are current. */
export function DevServerPreview({
  session,
  port,
  host,
}: {
  readonly session: ThreadSession;
  readonly port: number;
  readonly host: string | undefined;
}) {
  const [attempt, setAttempt] = useState(0);
  const [desktop, setDesktop] = useState(false);
  const [result, setResult] = useState<{
    readonly session: ThreadSession;
    readonly port: number;
    readonly host: string | undefined;
    readonly attempt: number;
    readonly proxy?: PreviewProxy;
  }>();

  useEffect(() => {
    const request = { port, ...(host ? { host } : {}) };
    return watchPreviewTunnel(
      () => session.openPreviewTunnel(request),
      (proxy) => setResult({ session, port, host, attempt, proxy }),
      () => setResult({ session, port, host, attempt }),
    );
  }, [session, port, host, attempt]);

  const current =
    result?.session === session &&
    result.port === port &&
    result.host === host &&
    result.attempt === attempt
      ? result
      : undefined;

  function retry() {
    setAttempt((count) => count + 1);
  }

  if (!current) {
    return <ActivityIndicator style={styles.status} accessibilityLabel="Opening preview tunnel" />;
  }
  if (!current.proxy) return <PreviewUnreachable port={port} retry={retry} />;
  return (
    <PreviewWebView
      proxy={current.proxy}
      port={port}
      desktop={desktop}
      toggleDesktop={() => setDesktop((value) => !value)}
      retry={retry}
    />
  );
}

function PreviewWebView({
  proxy,
  port,
  desktop,
  toggleDesktop,
  retry,
}: {
  readonly proxy: PreviewProxy;
  readonly port: number;
  readonly desktop: boolean;
  readonly toggleDesktop: () => void;
  readonly retry: () => void;
}) {
  const colors = useBrowserColors();
  const webView = useRef<WebView<unknown>>(null);
  const previousDesktop = useRef(desktop);
  const source = useMemo(() => ({ uri: proxy.url }), [proxy]);
  const [failed, setFailed] = useState(false);
  const [navigation, setNavigation] = useState({
    path: "/",
    canGoBack: false,
    canGoForward: false,
  });

  useEffect(() => {
    if (previousDesktop.current === desktop) return;
    previousDesktop.current = desktop;
    webView.current?.reload();
  }, [desktop]);

  if (failed) return <PreviewUnreachable port={port} retry={retry} />;

  return (
    <View style={styles.surface}>
      <View style={[styles.toolbar, { borderColor: colors.line }]}>
        <Text
          accessibilityLabel={`Preview path ${navigation.path}`}
          numberOfLines={1}
          ellipsizeMode="middle"
          style={[styles.address, { color: colors.text, borderColor: colors.line }]}
        >
          {navigation.path}
        </Text>
        <View style={styles.actions}>
          <ThreadActionButton
            label="Back"
            accessibilityLabel="Go back in preview"
            disabled={!navigation.canGoBack}
            onPress={() => webView.current?.goBack()}
          />
          <ThreadActionButton
            label="Forward"
            accessibilityLabel="Go forward in preview"
            disabled={!navigation.canGoForward}
            onPress={() => webView.current?.goForward()}
          />
          <ThreadActionButton
            label="Reload"
            accessibilityLabel="Reload preview"
            onPress={() => webView.current?.reload()}
          />
          <ThreadActionButton
            label={desktop ? "Desktop" : "Mobile"}
            accessibilityLabel="Desktop user agent"
            role="checkbox"
            checked={desktop}
            onPress={toggleDesktop}
          />
        </View>
      </View>
      <WebView<unknown>
        ref={webView}
        source={source}
        style={{ backgroundColor: colors.background }}
        accessibilityLabel={`Dev server on port ${port}`}
        originWhitelist={delegatedOrigins}
        onShouldStartLoadWithRequest={({ url }) => isPreviewNavigationAllowed(proxy, url)}
        onNavigationStateChange={({ url, canGoBack, canGoForward }) => {
          const path = getDisplayedPreviewPath(proxy, url);
          if (path !== null) setNavigation({ path, canGoBack, canGoForward });
        }}
        incognito
        userAgent={desktop ? desktopUserAgent : undefined}
        webviewDebuggingEnabled={false}
        cacheEnabled={false}
        sharedCookiesEnabled={false}
        thirdPartyCookiesEnabled={false}
        useSharedProcessPool={false}
        javaScriptEnabled
        javaScriptCanOpenWindowsAutomatically={false}
        onOpenWindow={() => {}}
        onFileDownload={() => setFailed(true)}
        allowFileAccess={false}
        allowFileAccessFromFileURLs={false}
        allowUniversalAccessFromFileURLs={false}
        allowsLinkPreview={false}
        suppressMenuItems={["share"]}
        // Dev apps commonly need localStorage; incognito keeps it in memory for this preview.
        domStorageEnabled
        mixedContentMode="never"
        dataDetectorTypes="none"
        onError={(event) => {
          event.preventDefault();
          setFailed(true);
        }}
        onHttpError={({ nativeEvent: { statusCode, url } }) => {
          if ((statusCode === 401 || statusCode >= 500) && isPreviewNavigationAllowed(proxy, url))
            setFailed(true);
        }}
        onContentProcessDidTerminate={() => setFailed(true)}
        onRenderProcessGone={() => setFailed(true)}
      />
    </View>
  );
}

function PreviewUnreachable({
  port,
  retry,
}: {
  readonly port: number;
  readonly retry: () => void;
}) {
  const colors = useBrowserColors();
  return (
    <View style={styles.status}>
      <Text accessibilityRole="alert" style={[styles.errorTitle, { color: colors.text }]}>
        This site can’t be reached
      </Text>
      <Text style={{ color: colors.muted }}>
        Check that the dev server is running on port {port} and that the machine is connected.
      </Text>
      <ThreadActionButton label="Retry" accessibilityLabel="Retry preview" onPress={retry} />
    </View>
  );
}

const styles = StyleSheet.create({
  surface: { flex: 1 },
  toolbar: { padding: 12, gap: 8, borderBottomWidth: StyleSheet.hairlineWidth },
  address: { padding: 8, borderWidth: StyleSheet.hairlineWidth, borderRadius: 6 },
  actions: { flexDirection: "row", flexWrap: "wrap", gap: 6 },
  status: { padding: 20, gap: 12, alignItems: "flex-start" },
  errorTitle: { fontSize: 20, fontWeight: "700" },
});
