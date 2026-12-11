import type { NotificationAction, NotificationLevel } from "@kingscode/protocol";
import { SymbolView } from "expo-symbols";
import { useMemo, useRef, type ReactNode } from "react";
import { Animated, PanResponder, Pressable, StyleSheet, Text, View } from "react-native";

import { formatRelativeTime, IconTile, spacing, useBrowserColors } from "./browserRows.tsx";
import type { NotificationRowData } from "./notifications.ts";

const LEVELS = {
  info: { icon: "info.circle", color: "accent" },
  success: { icon: "checkmark.circle", color: "online" },
  attention: { icon: "exclamationmark.triangle", color: "action" },
  error: { icon: "exclamationmark.circle", color: "danger" },
} as const satisfies Record<NotificationLevel, { icon: string; color: string }>;

const ACTION_TITLES: Record<NotificationAction["type"], string> = {
  open_thread: "Open thread",
  open_url: "Open link",
  open_bot: "Open bot",
  open_item: "Open item",
};

/** One inset inbox row, with the primary action on tap and mark read on a left swipe. */
export function NotificationRow({
  row,
  nowMs,
  first,
  last,
  disabled,
  busy,
  onAction,
  onMarkRead,
}: {
  readonly row: NotificationRowData;
  readonly nowMs: number;
  readonly first: boolean;
  readonly last: boolean;
  readonly disabled: boolean;
  readonly busy: boolean;
  readonly onAction: (index: number) => void;
  readonly onMarkRead?: (() => void) | undefined;
}) {
  const colors = useBrowserColors();
  const { notification, environmentLabel } = row;
  const unread = notification.readAt === null;
  const markRead = disabled ? undefined : onMarkRead;
  const primaryDisabled = disabled || (!notification.actions.length && !unread);
  const level = LEVELS[notification.level];
  const primary = notification.actions[0];
  const relative = Date.parse(notification.createdAt);
  const content = (
    <View style={{ backgroundColor: colors.card }}>
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ disabled: primaryDisabled, busy }}
        accessibilityLabel={`${unread ? "Unread. " : ""}${notification.title}. ${environmentLabel}${notification.body ? `. ${notification.body}` : ""}`}
        accessibilityHint={primary ? ACTION_TITLES[primary.type] : unread ? "Mark read" : undefined}
        accessibilityActions={markRead ? [{ name: "markRead", label: "Mark read" }] : undefined}
        onAccessibilityAction={(event) => {
          if (event.nativeEvent.actionName === "markRead") markRead?.();
        }}
        disabled={primaryDisabled}
        onPress={() => onAction(0)}
        style={({ pressed }) => [styles.row, pressed && { backgroundColor: colors.raised }]}
      >
        <IconTile name={level.icon} color={colors[level.color]} />
        <View style={styles.body}>
          <View style={styles.titleLine}>
            {unread && <View style={[styles.dot, { backgroundColor: colors.accent }]} />}
            <Text style={[styles.title, { color: colors.text }]}>{notification.title}</Text>
          </View>
          {notification.body && (
            <Text style={[styles.description, { color: colors.text }]}>{notification.body}</Text>
          )}
          <Text style={[styles.caption, { color: colors.muted }]}>
            {environmentLabel}
            {Number.isFinite(relative) && ` · ${formatRelativeTime(relative, nowMs)}`}
          </Text>
        </View>
        {primary && <SymbolView name="chevron.right" size={12} tintColor={colors.muted} />}
      </Pressable>
      {notification.actions.length > 1 && (
        <View style={styles.actions}>
          {notification.actions.slice(1).map((action, index) => (
            <Pressable
              key={index}
              accessibilityRole="button"
              accessibilityState={{ disabled }}
              disabled={disabled}
              onPress={() => onAction(index + 1)}
              style={({ pressed }) => [
                styles.secondary,
                { backgroundColor: colors.raised, opacity: disabled || pressed ? 0.55 : 1 },
              ]}
            >
              <Text style={[styles.caption, { color: colors.accent }]}>
                {ACTION_TITLES[action.type]}
              </Text>
            </Pressable>
          ))}
        </View>
      )}
    </View>
  );

  return (
    <View
      style={[
        styles.clip,
        first && styles.first,
        last && styles.last,
        !last && { borderBottomWidth: StyleSheet.hairlineWidth, borderBottomColor: colors.line },
      ]}
    >
      {markRead ? <SwipeToRead onMarkRead={markRead}>{content}</SwipeToRead> : content}
    </View>
  );
}

const SWIPE_WIDTH = 92;

function SwipeToRead({
  onMarkRead,
  children,
}: {
  readonly onMarkRead: () => void;
  readonly children: ReactNode;
}) {
  const colors = useBrowserColors();
  const offsetRef = useRef<Animated.Value>(null);
  const offset = (offsetRef.current ??= new Animated.Value(0));
  const open = useRef(false);
  const { panHandlers } = useMemo(() => {
    function settle(isOpen: boolean) {
      open.current = isOpen;
      Animated.timing(offset, {
        toValue: isOpen ? -SWIPE_WIDTH : 0,
        duration: 160,
        useNativeDriver: true,
      }).start();
    }

    return PanResponder.create({
      // Give vertical scrolling and taps priority. Only a clear horizontal drag reveals the action.
      onMoveShouldSetPanResponder: (_, { dx, dy }) =>
        (open.current ? Math.abs(dx) : -dx) > 12 && Math.abs(dx) > Math.abs(dy) * 1.5,
      onPanResponderGrant: () => offset.stopAnimation(),
      onPanResponderMove: (_, { dx }) =>
        offset.setValue(
          Math.max(-SWIPE_WIDTH, Math.min(0, (open.current ? -SWIPE_WIDTH : 0) + dx)),
        ),
      onPanResponderRelease: (_, { dx }) => settle(open.current ? dx < 30 : dx < -30),
      onPanResponderTerminate: () => settle(open.current),
    });
  }, [offset]);

  return (
    <View>
      <Pressable
        accessible={false}
        importantForAccessibility="no-hide-descendants"
        style={[styles.swipeAction, { backgroundColor: colors.accent }]}
        onPress={onMarkRead}
      >
        <SymbolView name="envelope.open" size={18} tintColor="#ffffff" />
        <Text style={[styles.caption, { color: "#ffffff" }]}>Mark read</Text>
      </Pressable>
      <Animated.View {...panHandlers} style={{ transform: [{ translateX: offset }] }}>
        {children}
      </Animated.View>
    </View>
  );
}

const styles = StyleSheet.create({
  clip: { overflow: "hidden", borderCurve: "continuous" },
  first: { borderTopLeftRadius: 16, borderTopRightRadius: 16 },
  last: { borderBottomLeftRadius: 16, borderBottomRightRadius: 16 },
  row: { flexDirection: "row", alignItems: "center", gap: spacing.md, padding: spacing.md },
  body: { flex: 1, gap: spacing.xs },
  titleLine: { flexDirection: "row", alignItems: "center", gap: 6 },
  title: { flexShrink: 1, fontSize: 16, fontWeight: "600" },
  dot: { width: 7, height: 7, borderRadius: 4 },
  description: { fontSize: 14, lineHeight: 19 },
  caption: { fontSize: 13 },
  actions: {
    flexDirection: "row",
    flexWrap: "wrap",
    gap: spacing.sm,
    paddingHorizontal: spacing.md,
    paddingBottom: spacing.md,
  },
  secondary: {
    minHeight: 36,
    justifyContent: "center",
    borderRadius: 10,
    paddingHorizontal: spacing.md,
  },
  swipeAction: {
    position: "absolute",
    right: 0,
    top: 0,
    bottom: 0,
    width: SWIPE_WIDTH,
    alignItems: "center",
    justifyContent: "center",
    gap: spacing.xs,
  },
});
