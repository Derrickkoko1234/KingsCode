// Compact two-line conversation rows shared by the phone inbox and split sidebar.
import { useRouter } from "expo-router";
import { SymbolView, type SymbolViewProps } from "expo-symbols";
import { ActivityIndicator, Pressable, StyleSheet, Text, View } from "react-native";

import {
  formatRelativeTime,
  OfflineCacheIndicator,
  spacing,
  useBrowserColors,
  withAlpha,
} from "./browserRows.tsx";
import { getRowStatus, getThreadRunStatus, type ThreadRowData } from "./inbox.ts";
import { threadScreenRoute } from "./threadSplit.ts";

export function InboxThreadRow({
  thread,
  nowMs,
  first,
  last,
  cachedAtMs,
  selected,
  onPress,
}: {
  thread: ThreadRowData;
  nowMs: number;
  first: boolean;
  last: boolean;
  cachedAtMs?: number;
  selected?: boolean;
  onPress?: () => void;
}) {
  const colors = useBrowserColors();
  const router = useRouter();
  const { section, label } = getRowStatus(thread);
  const needsAction = section === "Needs Action";
  const running = section === "Active Now";
  const status = getThreadRunStatus(thread.activity);
  const failed = status === "failed";
  const tint = needsAction
    ? colors.action
    : running
      ? colors.accent
      : failed
        ? colors.danger
        : status === "completed"
          ? colors.online
          : colors.muted;
  const icon: SymbolViewProps["name"] = needsAction
    ? { ios: "hand.raised.fill", android: "pan_tool" }
    : failed
      ? { ios: "exclamationmark.circle", android: "error" }
      : status === "completed"
        ? { ios: "checkmark.circle", android: "check_circle" }
        : status === "queued" || status === "waiting"
          ? { ios: "clock", android: "schedule" }
          : { ios: "bubble.left", android: "chat_bubble_outline" };
  return (
    <Pressable
      accessibilityRole="link"
      accessibilityState={{ selected }}
      accessibilityLabel={[
        thread.title,
        label,
        thread.projectTitle,
        thread.environmentLabel,
        formatRelativeTime(thread.updatedAtMs, nowMs),
        cachedAtMs !== undefined ? "Offline" : "",
      ]
        .filter(Boolean)
        .join(", ")}
      onPress={
        onPress ??
        (() =>
          router.push(
            threadScreenRoute({ threadId: thread.id, environmentId: thread.environmentId }),
          ))
      }
      style={({ pressed }) => [
        styles.row,
        first && styles.first,
        last && styles.last,
        {
          backgroundColor: pressed
            ? colors.raised
            : selected
              ? withAlpha(colors.accent, 0.16)
              : colors.card,
        },
      ]}
    >
      <View style={[styles.icon, { backgroundColor: withAlpha(tint, 0.11) }]}>
        {running && cachedAtMs === undefined ? (
          <ActivityIndicator size="small" color={tint} />
        ) : (
          <SymbolView name={icon} size={17} tintColor={tint} weight="medium" />
        )}
      </View>
      <View
        style={[
          styles.body,
          !last && { borderBottomWidth: StyleSheet.hairlineWidth, borderBottomColor: colors.line },
        ]}
      >
        <View style={styles.line}>
          <Text numberOfLines={1} style={[styles.title, { color: colors.text }]}>
            {thread.title}
          </Text>
          <Text style={[styles.time, { color: colors.muted }]}>
            {formatRelativeTime(thread.updatedAtMs, nowMs)}
          </Text>
        </View>
        <View style={styles.line}>
          <Text style={[styles.subtitle, { color: colors.muted }]} numberOfLines={1}>
            {thread.projectTitle} · {thread.environmentLabel}
          </Text>
          {(needsAction || running || failed || status === "waiting" || status === "queued") && (
            <Text numberOfLines={1} style={[styles.status, { color: tint }]}>
              {label}
            </Text>
          )}
        </View>
        {cachedAtMs !== undefined && (
          <OfflineCacheIndicator updatedAtMs={cachedAtMs} nowMs={nowMs} />
        )}
      </View>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  row: {
    flexDirection: "row",
    alignItems: "center",
    paddingLeft: spacing.md,
    gap: 10,
    borderCurve: "continuous",
  },
  first: { borderTopLeftRadius: 18, borderTopRightRadius: 18 },
  last: { borderBottomLeftRadius: 18, borderBottomRightRadius: 18 },
  icon: { width: 32, height: 32, borderRadius: 12, alignItems: "center", justifyContent: "center" },
  body: { flex: 1, paddingRight: spacing.md, paddingVertical: 13, gap: 5 },
  line: { flexDirection: "row", alignItems: "center", gap: spacing.sm },
  title: { flex: 1, fontWeight: "600", fontSize: 16, letterSpacing: -0.2 },
  time: { fontSize: 12, fontVariant: ["tabular-nums"] },
  subtitle: { fontSize: 13, flex: 1 },
  status: { fontSize: 12, fontWeight: "600", flexShrink: 1 },
});
