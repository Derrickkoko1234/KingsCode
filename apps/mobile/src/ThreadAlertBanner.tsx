// Presents one foreground thread alert over the root navigator.
import {
  AndroidHaptics,
  ImpactFeedbackStyle,
  impactAsync,
  performAndroidHapticsAsync,
} from "expo-haptics";
import { useRouter } from "expo-router";
import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AccessibilityInfo,
  AppState,
  Keyboard,
  PanResponder,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  useWindowDimensions,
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
  const { height } = useWindowDimensions();
  const [keyboardTop, setKeyboardTop] = useState<number>();
  useEffect(() => {
    const shown = Keyboard.addListener("keyboardDidShow", (event) =>
      setKeyboardTop(event.endCoordinates.screenY),
    );
    const hidden = Keyboard.addListener("keyboardDidHide", () => setKeyboardTop(undefined));
    return () => {
      shown.remove();
      hidden.remove();
    };
  }, []);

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
        onMoveShouldSetPanResponderCapture: (_event, { dx, dy }) =>
          Math.abs(dx) > 10 || Math.abs(dy) > 10,
        onPanResponderRelease: (_event, { dx, dy }) => {
          if (Math.abs(dx) >= SWIPE_DISTANCE || Math.abs(dy) >= SWIPE_DISTANCE) dismiss();
        },
      }),
    [dismiss],
  );

  if (!alert || AppState.currentState !== "active") return null;

  const highlight = alert.needsAction ? colors.action : colors.accent;
  return (
    <View
      pointerEvents="box-none"
      style={[
        styles.anchor,
        {
          bottom: Math.max(insets.bottom, height - (keyboardTop ?? height)) + 76,
          left: insets.left + 16,
          right: insets.right + 16,
        },
      ]}
    >
      <View
        {...swipe.panHandlers}
        style={[
          styles.banner,
          {
            backgroundColor: colors.card,
            borderColor: colors.line,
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
          <Text numberOfLines={1} style={[styles.reason, { color: highlight }]}>
            {alert.reason}
            <Text style={{ color: colors.muted }}> · {alert.environmentLabel}</Text>
          </Text>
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
    </View>
  );
}

const styles = StyleSheet.create({
  anchor: { position: "absolute", zIndex: 1, alignItems: "center" },
  banner: {
    flexDirection: "row",
    alignItems: "center",
    width: "100%",
    maxWidth: 360,
    shadowColor: "#000",
    shadowOpacity: 0.15,
    shadowRadius: 12,
    shadowOffset: { width: 0, height: 4 },
    elevation: 4,
    borderRadius: 18,
    borderWidth: StyleSheet.hairlineWidth,
  },
  body: { flex: 1, paddingVertical: 8, paddingStart: 16, gap: 2 },
  title: { fontSize: 14, fontWeight: "600" },
  reason: { fontSize: 12, fontWeight: "500" },
  close: { width: 44, minHeight: 44, alignItems: "center", justifyContent: "center" },
  closeText: { fontSize: 24 },
});
