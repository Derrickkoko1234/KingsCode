// Lists the paired machine's live dev servers and accepts a port to preview.
import type { DiscoveredLocalServer } from "@t3tools/contracts";
import { useLocalSearchParams, useRouter } from "expo-router";
import { useEffect, useState } from "react";
import { ActivityIndicator, FlatList, StyleSheet, Text, TextInput, View } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { parsePreviewPort, previewLoopbackHost } from "../../../src/devServerPreview.ts";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";
import { ThreadActionButton } from "../../../src/threadActionButton.tsx";
import type { ThreadSession } from "../../../src/watchThread.ts";

export default function DevServersScreen() {
  const { environmentId } = useLocalSearchParams<{ environmentId: string }>();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = connections[environmentId];
  const session = environment ? connection?.threadSession : undefined;
  const colors = useBrowserColors();
  const router = useRouter();
  const [manualPort, setManualPort] = useState("");
  const [showPortError, setShowPortError] = useState(false);
  const [retryCount, setRetryCount] = useState(0);
  const [listing, setListing] = useState<{
    readonly session: ThreadSession;
    readonly retryCount: number;
    readonly servers?: readonly DiscoveredLocalServer[];
  }>();

  useEffect(() => {
    if (!session) return;
    return session.subscribeDevServers(
      (servers) => setListing({ session, retryCount, servers }),
      () => setListing({ session, retryCount }),
    );
  }, [session, retryCount]);

  const currentListing =
    listing?.session === session && listing?.retryCount === retryCount ? listing : undefined;

  function previewHref(port: number, discoveredHost?: string) {
    const host = previewLoopbackHost(discoveredHost);
    return {
      pathname: "/preview/[environmentId]/[port]" as const,
      params: { environmentId, port: String(port), ...(host ? { host } : {}) },
    };
  }

  function openManualPort() {
    if (!session) return;
    const port = parsePreviewPort(manualPort);
    if (port === null) {
      setShowPortError(true);
      return;
    }
    router.push(previewHref(port));
  }

  return (
    <SafeAreaView
      edges={["bottom", "left", "right"]}
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
    >
      <FlatList
        contentContainerStyle={browserStyles.content}
        keyboardShouldPersistTaps="handled"
        data={currentListing?.servers}
        keyExtractor={({ host, port }) => `${host}:${port}`}
        renderItem={({ item }) => (
          <BrowserRow href={previewHref(item.port, item.host)} title={`Port ${item.port}`}>
            {item.processName && <Text style={{ color: colors.text }}>{item.processName}</Text>}
            <Text style={{ color: colors.muted }}>{item.host}</Text>
          </BrowserRow>
        )}
        ListHeaderComponent={
          environment ? (
            <View style={styles.header}>
              <Text accessibilityRole="header" style={[styles.machine, { color: colors.text }]}>
                {environment.label}
              </Text>
              {!session && <ConnectionIndicator status={connection?.status} />}
              <Text style={{ color: colors.text }}>Open a port manually</Text>
              <View style={styles.portRow}>
                <TextInput
                  accessibilityLabel="Dev server port"
                  placeholder="3000"
                  placeholderTextColor={colors.muted}
                  inputMode="numeric"
                  returnKeyType="go"
                  editable={session !== undefined}
                  style={[styles.portInput, { color: colors.text, borderColor: colors.line }]}
                  value={manualPort}
                  onChangeText={(value) => {
                    setManualPort(value);
                    setShowPortError(false);
                  }}
                  onSubmitEditing={openManualPort}
                />
                <ThreadActionButton
                  label="Open port"
                  disabled={!session}
                  onPress={openManualPort}
                />
              </View>
              {showPortError && (
                <Text accessibilityRole="alert" style={{ color: colors.text }}>
                  Enter a whole port number from 1 to 65535.
                </Text>
              )}
            </View>
          ) : undefined
        }
        ListEmptyComponent={
          isLoading || (session && !currentListing) ? (
            <ActivityIndicator
              style={browserStyles.empty}
              accessibilityLabel="Looking for dev servers"
            />
          ) : (
            <View style={styles.empty}>
              <Text
                accessibilityRole={
                  storageError || (session && !currentListing?.servers) ? "alert" : undefined
                }
                style={{ color: colors.text }}
              >
                {storageError ??
                  (!environment
                    ? "Machine not found."
                    : !session
                      ? "Dev servers will appear when this machine connects."
                      : currentListing?.servers
                        ? "No running dev servers were found."
                        : "Could not load dev servers.")}
              </Text>
              {session && !currentListing?.servers && (
                <ThreadActionButton
                  label="Retry"
                  onPress={() => setRetryCount((count) => count + 1)}
                />
              )}
            </View>
          )
        }
      />
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  header: { paddingVertical: 16, gap: 10 },
  machine: { fontSize: 18, fontWeight: "700" },
  portRow: { flexDirection: "row", gap: 8 },
  portInput: {
    flex: 1,
    minHeight: 44,
    borderWidth: 1,
    borderRadius: 8,
    paddingHorizontal: 12,
  },
  empty: { paddingVertical: 24, alignItems: "flex-start", gap: 12 },
});
