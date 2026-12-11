import Constants from "expo-constants";
import { useState } from "react";
import { ActivityIndicator, ScrollView, StyleSheet, Text, View } from "react-native";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  spacing,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";

export default function SettingsScreen() {
  const colors = useBrowserColors();
  const { environments, connections, isLoading, storageError, clearCache, pushAlerts } =
    useMobileEnvironments();
  const pushEnabled = pushAlerts.preference === "enabled";
  const [cacheStatus, setCacheStatus] = useState<"idle" | "clearing" | "cleared" | "error">("idle");

  async function clearSnapshots() {
    setCacheStatus("clearing");
    try {
      await clearCache();
      setCacheStatus("cleared");
    } catch {
      setCacheStatus("error");
    }
  }

  return (
    <ScrollView
      contentInsetAdjustmentBehavior="automatic"
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={browserStyles.content}
    >
      <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
        Computers
      </Text>
      {storageError && (
        <Text accessibilityRole="alert" style={[styles.note, { color: colors.danger }]}>
          Could not load saved machines.
        </Text>
      )}
      {isLoading && <ActivityIndicator accessibilityLabel="Loading saved machines" />}
      {environments.map((environment) => {
        const connection = connections[environment.id];
        const projectCount =
          connection?.status === "connected" ? connection.shell?.projects.length : undefined;
        return (
          <BrowserRow
            key={environment.id}
            icon="desktopcomputer"
            title={environment.label}
            href={{ pathname: "/settings/authorized-clients/[id]", params: { id: environment.id } }}
          >
            <View style={styles.status}>
              <ConnectionIndicator status={connection?.status} />
              {projectCount !== undefined && (
                <Text style={[styles.detail, { color: colors.muted }]}>
                  · {projectCount} {projectCount === 1 ? "project" : "projects"}
                </Text>
              )}
            </View>
          </BrowserRow>
        );
      })}
      <BrowserRow
        icon="plus"
        title="Connect a computer"
        href="/pair"
        disabled={isLoading || storageError !== null}
      />
      <Text style={[styles.note, { color: colors.muted }]}>
        Tap a computer to manage its authorized devices or see connection details.
      </Text>

      {pushAlerts.available && (
        <>
          <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
            Notifications
          </Text>
          <View style={[styles.notificationRows, { backgroundColor: colors.line }]}>
            <BrowserRow
              grouped
              icon={pushEnabled ? "bell.slash" : "bell"}
              title={pushEnabled ? "Turn off push alerts" : "Enable push alerts"}
              disabled={pushAlerts.busy || pushAlerts.preference === undefined}
              onPress={() => void pushAlerts.changePreference(pushEnabled ? "disabled" : "enabled")}
            />
            {pushEnabled && pushAlerts.blocked && (
              <BrowserRow
                grouped
                icon="gearshape"
                title="Open system notification settings"
                disabled={pushAlerts.busy}
                onPress={() => void pushAlerts.changePreference("enabled")}
              />
            )}
          </View>
          {pushAlerts.error && (
            <Text accessibilityRole="alert" style={[styles.note, { color: colors.danger }]}>
              {pushAlerts.error}
            </Text>
          )}
        </>
      )}

      <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
        Providers
      </Text>
      <BrowserRow
        icon="gauge.with.dots.needle.50percent"
        title="Usage & rate limits"
        href="/settings/usage"
      />

      <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
        Automations
      </Text>
      <BrowserRow icon="clock" title="Scheduled tasks" href="/settings/scheduled-tasks" />
      <BrowserRow
        icon="point.3.connected.trianglepath.dotted"
        title="Workflows"
        href="/settings/workflows"
      />

      <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
        Storage
      </Text>
      <BrowserRow
        icon="trash"
        iconColor={colors.danger}
        title="Clear offline cache"
        onPress={() => void clearSnapshots()}
        disabled={isLoading || cacheStatus === "clearing"}
      >
        {cacheStatus === "clearing" && (
          <ActivityIndicator accessibilityLabel="Clearing offline cache" />
        )}
        {(cacheStatus === "cleared" || cacheStatus === "error") && (
          <Text
            accessibilityLiveRegion="polite"
            style={[
              styles.detail,
              { color: cacheStatus === "error" ? colors.danger : colors.muted },
            ]}
          >
            {cacheStatus === "cleared"
              ? "Offline cache cleared."
              : "Could not clear offline cache. Try again."}
          </Text>
        )}
      </BrowserRow>

      <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
        About
      </Text>
      <View style={[styles.aboutRow, { backgroundColor: colors.card }]}>
        <Text style={[styles.aboutLabel, { color: colors.text }]}>Version</Text>
        <Text style={[styles.detail, { color: colors.muted }]}>
          {Constants.expoConfig?.version ?? "Unknown"}
        </Text>
      </View>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  status: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6 },
  detail: { fontSize: 14 },
  note: { fontSize: 13, paddingHorizontal: spacing.xs, paddingTop: spacing.xs },
  notificationRows: {
    borderRadius: 18,
    borderCurve: "continuous",
    overflow: "hidden",
    gap: StyleSheet.hairlineWidth,
  },
  aboutRow: {
    minHeight: 52,
    borderRadius: 18,
    borderCurve: "continuous",
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: spacing.lg,
  },
  aboutLabel: { fontSize: 17 },
});
