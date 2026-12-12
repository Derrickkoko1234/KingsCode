import { Stack, useLocalSearchParams, useRouter } from "expo-router";
import { useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";

import {
  browserStyles,
  ConnectionIndicator,
  IconTile,
  spacing,
  useBrowserColors,
  withAlpha,
} from "../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../src/mobileEnvironments.tsx";

export default function DiagnosticsScreen() {
  const { id } = useLocalSearchParams<{ id: string }>();
  const router = useRouter();
  const colors = useBrowserColors();
  const { environments, connections, isLoading, storageError, forget } = useMobileEnvironments();
  const [isForgetting, setIsForgetting] = useState(false);
  const [error, setError] = useState("");
  const forgetInProgress = useRef(false);
  const environment = environments.find((candidate) => candidate.id === id);
  const diagnostics = connections[id]?.diagnostics ?? [];

  async function forgetEnvironment() {
    if (forgetInProgress.current) return;
    forgetInProgress.current = true;
    setIsForgetting(true);
    setError("");
    try {
      await forget(id);
      router.dismissTo("/settings");
    } catch {
      setError("Could not forget this computer. Try again.");
    } finally {
      forgetInProgress.current = false;
      setIsForgetting(false);
    }
  }

  function confirmForget() {
    Alert.alert("Forget this computer?", "You’ll need to pair it again to reconnect.", [
      { text: "Cancel", style: "cancel" },
      { text: "Forget", style: "destructive", onPress: forgetEnvironment },
    ]);
  }

  return (
    <ScrollView
      contentInsetAdjustmentBehavior="automatic"
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={browserStyles.content}
    >
      <Stack.Screen options={{ title: environment?.label ?? "Connection" }} />
      {storageError && (
        <Text accessibilityRole="alert" style={[styles.note, { color: colors.danger }]}>
          Could not access saved machines.
        </Text>
      )}
      {environment ? (
        <>
          <View style={[styles.card, styles.summary, { backgroundColor: colors.card }]}>
            <IconTile name="desktopcomputer" color={colors.accent} />
            <View style={styles.summaryText}>
              <Text style={[styles.title, { color: colors.text }]}>{environment.label}</Text>
              <ConnectionIndicator status={connections[id]?.status} />
            </View>
          </View>

          <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
            Routes
          </Text>
          {environment.routes.map((route) => {
            const diagnostic = diagnostics.find((candidate) => candidate.route === route);
            const result = diagnostic?.result ?? "pending";
            const resultColor =
              result === "connected"
                ? colors.online
                : result === "pending"
                  ? colors.muted
                  : colors.danger;
            return (
              <View
                key={route}
                style={[styles.card, styles.route, { backgroundColor: colors.card }]}
              >
                <View style={styles.routeHeader}>
                  <Text
                    selectable
                    numberOfLines={1}
                    style={[styles.routeName, { color: colors.text }]}
                  >
                    {route}
                  </Text>
                  <Text
                    accessibilityLiveRegion="polite"
                    style={[
                      styles.result,
                      { color: resultColor, backgroundColor: withAlpha(resultColor, 0.14) },
                    ]}
                  >
                    {result}
                  </Text>
                </View>
                <Text style={[styles.detail, { color: colors.muted }]}>
                  Latency{" "}
                  {diagnostic?.latencyMs === undefined
                    ? "unavailable"
                    : `${diagnostic.latencyMs} ms`}
                </Text>
                {diagnostic?.lastError && (
                  <Text style={[styles.detail, { color: colors.danger }]}>
                    {diagnostic.lastError}
                  </Text>
                )}
              </View>
            );
          })}

          <Pressable
            accessibilityRole="button"
            accessibilityState={{ disabled: isForgetting, busy: isForgetting }}
            disabled={isForgetting}
            onPress={confirmForget}
            style={({ pressed }) => [
              styles.card,
              styles.forget,
              { backgroundColor: pressed ? colors.raised : colors.card },
            ]}
          >
            {isForgetting ? (
              <ActivityIndicator color={colors.danger} accessibilityLabel="Forgetting computer" />
            ) : (
              <Text style={[styles.forgetLabel, { color: colors.danger }]}>
                Forget this computer
              </Text>
            )}
          </Pressable>
          {error && (
            <Text accessibilityRole="alert" style={[styles.note, { color: colors.danger }]}>
              {error}
            </Text>
          )}
        </>
      ) : isLoading || isForgetting ? (
        <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading computer" />
      ) : (
        !storageError && (
          <Text style={[browserStyles.empty, { color: colors.muted }]}>Computer not found.</Text>
        )
      )}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  card: { borderRadius: 18, borderCurve: "continuous", marginBottom: spacing.sm },
  summary: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.md,
    padding: spacing.lg,
    marginTop: spacing.sm,
  },
  summaryText: { flex: 1, gap: spacing.xs },
  title: { fontSize: 20, fontWeight: "700" },
  route: { gap: 6, padding: spacing.lg },
  routeHeader: { flexDirection: "row", alignItems: "center", gap: spacing.sm },
  routeName: { flex: 1, fontSize: 16, fontWeight: "600" },
  result: {
    overflow: "hidden",
    borderRadius: 999,
    paddingHorizontal: spacing.sm,
    paddingVertical: 2,
    fontSize: 12,
    fontWeight: "600",
  },
  detail: { fontSize: 14 },
  forget: { minHeight: 52, alignItems: "center", justifyContent: "center", marginTop: spacing.xl },
  forgetLabel: { fontSize: 17, fontWeight: "600" },
  note: { fontSize: 13, paddingHorizontal: spacing.xs, paddingTop: spacing.xs },
});
