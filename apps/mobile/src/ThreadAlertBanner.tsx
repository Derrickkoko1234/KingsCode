// Presents one foreground thread alert over the root navigator.
import {
  AndroidHaptics,
  ImpactFeedbackStyle,
  impactAsync,
  performAndroidHapticsAsync,
} from "expo-haptics";
import { useRouter } from "expo-router";
import { useCallback, useEffect, useMemo } from "react";
import {
  AccessibilityInfo,
  AppState,
  PanResponder,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useBrowserColors } from "./browserRows.tsx";
import { useMobileEnvironments } from "./mobileEnvironments.tsx";

const ALERT_DURATION_MS = 5_000;
const SWIPE_DISTANCE = 36;

/** Shows and announces the next alert, with a shortcut to its thread. */
export function ThreadAlertBanner() {
  const { threadAlert: alert, dismissThreadAlert } = useMobileEnvironments();
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const colors = useBrowserColors();

  const dismiss = useCallback(() => {
    if (alert) dismissThreadAlert(alert);
  }, [alert, dismissThreadAlert]);

  useEffect(() => {
    if (!alert || AppState.currentState !== "active") return;
    AccessibilityInfo.announceForAccessibility(
      `${alert.title}. ${alert.environmentLabel}. ${alert.reason}.`,
    );
    let isVisible = true;
    void AccessibilityInfo.isReduceMotionEnabled()
      .then((reduceMotion) => {
        if (reduceMotion || !isVisible || AppState.currentState !== "active") return;
        // Expo maps Light and Soft impacts to the same vibration on Android.
        if (Platform.OS === "android" && !alert.needsAction) {
          return performAndroidHapticsAsync(
            Platform.Version >= 34
              ? AndroidHaptics.Segment_Frequent_Tick
              : AndroidHaptics.Clock_Tick,
          );
        }
        return impactAsync(
          alert.needsAction ? ImpactFeedbackStyle.Light : ImpactFeedbackStyle.Soft,
        );
      })
      .catch(() => {});
    const timer = setTimeout(dismiss, ALERT_DURATION_MS);
    return () => {
      isVisible = false;
      clearTimeout(timer);
    };
  }, [alert, dismiss]);

  const swipe = useMemo(
    () =>
      PanResponder.create({
        onMoveShouldSetPanResponderCapture: (_event, { dx, dy }) => Math.abs(dx) > 10 || dy < -10,
        onPanResponderRelease: (_event, { dx, dy }) => {
          if (Math.abs(dx) >= SWIPE_DISTANCE || dy <= -SWIPE_DISTANCE) dismiss();
        },
      }),
    [dismiss],
  );

  if (!alert || AppState.currentState !== "active") return null;

  const highlight = alert.needsAction ? colors.action : colors.accent;
  return (
    <View
      {...swipe.panHandlers}
      style={[
        styles.banner,
        {
          top: insets.top + 8,
          left: insets.left + 12,
          right: insets.right + 12,
          backgroundColor: colors.background,
          borderColor: colors.line,
          borderStartColor: highlight,
        },
      ]}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityHint="Opens the thread"
        onPress={() => {
          dismiss();
          router.push({
            pathname: "/thread/[environmentId]/[threadId]",
            params: { environmentId: alert.environmentId, threadId: alert.threadId },
          });
        }}
        style={({ pressed }) => [styles.body, { opacity: pressed ? 0.6 : 1 }]}
      >
        <Text numberOfLines={1} style={[styles.title, { color: colors.text }]}>
          {alert.title}
        </Text>
        <Text numberOfLines={1} style={{ color: colors.muted }}>
          {alert.environmentLabel}
        </Text>
        <Text style={[styles.reason, { color: highlight }]}>{alert.reason}</Text>
      </Pressable>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Dismiss alert"
        onPress={dismiss}
        style={({ pressed }) => [styles.close, { opacity: pressed ? 0.6 : 1 }]}
      >
        <Text style={[styles.closeText, { color: colors.muted }]}>×</Text>
      </Pressable>
    </View>
  );
}

const styles = StyleSheet.create({
  banner: {
    position: "absolute",
    flexDirection: "row",
    alignItems: "flex-start",
    zIndex: 1,
    elevation: 4,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    borderStartWidth: 3,
  },
  body: { flex: 1, paddingVertical: 10, paddingStart: 12, gap: 2 },
  title: { fontSize: 16, fontWeight: "700" },
  reason: { fontWeight: "600" },
  close: { width: 44, minHeight: 44, alignItems: "center", justifyContent: "center" },
  closeText: { fontSize: 24 },
});
