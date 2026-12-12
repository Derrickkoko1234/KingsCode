import { useRouter, type Href } from "expo-router";
import { SymbolView, type SFSymbol, type SymbolViewProps } from "expo-symbols";
import { useEffect, useState, type ReactNode } from "react";
import { ActivityIndicator, Pressable, StyleSheet, Text, useColorScheme, View } from "react-native";

import { getRowStatus, type ThreadRowData } from "./inbox.ts";
import type { ConnectionStatus } from "./reconnect.ts";
import { threadScreenRoute } from "./threadSplit.ts";

/**
 * The app palette for the current system appearance, matched to iOS system colors.
 * Every value is a 6-digit hex string so `withAlpha` can derive tints from it.
 */
export function useBrowserColors() {
  return useColorScheme() === "dark"
    ? {
        background: "#000000",
        card: "#1c1c1e",
        raised: "#2c2c2e",
        text: "#ffffff",
        muted: "#98989f",
        line: "#38383a",
        accent: "#0a84ff",
        action: "#ff9f0a",
        online: "#30d158",
        danger: "#ff453a",
      }
    : {
        background: "#f2f2f7",
        card: "#ffffff",
        raised: "#e9e9ee",
        text: "#000000",
        muted: "#6c6c70",
        line: "#d1d1d6",
        accent: "#007aff",
        action: "#c56a00",
        online: "#248a3d",
        danger: "#d70015",
      };
}

/** Adds an alpha channel (0–1) to a `#rrggbb` palette color. */
export function withAlpha(hexColor: string, alpha: number) {
  return `${hexColor}${Math.round(alpha * 255)
    .toString(16)
    .padStart(2, "0")}`;
}

/** Spacing steps shared by every screen so margins line up. */
export const spacing = { xs: 4, sm: 8, md: 12, lg: 16, xl: 24, xxl: 32 } as const;

/** Shared list padding and text hierarchy for the thread browsers. */
export const browserStyles = StyleSheet.create({
  screen: { flex: 1 },
  content: {
    paddingHorizontal: spacing.lg,
    paddingTop: spacing.sm,
    paddingBottom: spacing.xxl,
    flexGrow: 1,
  },
  empty: { paddingVertical: spacing.xl, fontSize: 16, textAlign: "center" },
  heading: {
    paddingTop: spacing.xl,
    paddingBottom: spacing.sm,
    paddingHorizontal: spacing.xs,
    fontSize: 13,
    fontWeight: "600",
    letterSpacing: 0.3,
    textTransform: "uppercase",
  },
});

/** A rounded square holding an SF Symbol, used to lead list rows. */
export function IconTile({
  name,
  color,
}: {
  readonly name: SymbolViewProps["name"];
  readonly color: string;
}) {
  return (
    <View style={[styles.iconTile, { backgroundColor: withAlpha(color, 0.14) }]}>
      <SymbolView name={name} size={17} weight="semibold" tintColor={color} />
    </View>
  );
}

/** A full-width capsule button; `prominent` fills it with the accent color. */
export function CapsuleButton({
  title,
  icon,
  onPress,
  prominent = true,
  disabled = false,
  isLoading = false,
  accessibilityLabel,
}: {
  readonly title: string;
  readonly icon?: SFSymbol;
  readonly onPress: () => void;
  readonly prominent?: boolean;
  readonly disabled?: boolean;
  readonly isLoading?: boolean;
  readonly accessibilityLabel?: string;
}) {
  const colors = useBrowserColors();
  const foreground = prominent ? "#ffffff" : colors.accent;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel}
      accessibilityState={{ disabled: disabled || isLoading, busy: isLoading }}
      disabled={disabled || isLoading}
      onPress={onPress}
      style={({ pressed }) => [
        styles.capsule,
        {
          backgroundColor: prominent ? colors.accent : withAlpha(colors.accent, 0.12),
          opacity: disabled ? 0.4 : pressed ? 0.75 : 1,
        },
      ]}
    >
      {isLoading ? (
        <ActivityIndicator color={foreground} />
      ) : (
        icon && <SymbolView name={icon} size={17} weight="semibold" tintColor={foreground} />
      )}
      <Text style={[styles.capsuleLabel, { color: foreground }]}>{title}</Text>
    </Pressable>
  );
}

/** A rounded card row for navigation or a local action, with room for supporting status. */
export function BrowserRow({
  href,
  onPress,
  title,
  icon,
  iconColor,
  leading,
  children,
  disabled = false,
  grouped = false,
  selected,
}: (
  | { readonly href: Href; readonly onPress?: never }
  | { readonly href?: never; readonly onPress: () => void }
) & {
  readonly title: string;
  /** Optional SF Symbol shown in a tinted tile before the title. */
  readonly icon?: SFSymbol;
  readonly iconColor?: string;
  readonly leading?: ReactNode;
  readonly children?: ReactNode;
  readonly disabled?: boolean;
  /** Indicates the current detail in a split list. */
  readonly selected?: boolean;
  /** Fits inside a clipped inset group with its own row separators. */
  readonly grouped?: boolean;
}) {
  const colors = useBrowserColors();
  const router = useRouter();
  // Navigates in onPress rather than through `<Link asChild>`: Link's slot drops a function
  // style, which removed the row's background and layout and pushed the chevron to a new line.
  return (
    <Pressable
      accessibilityRole={href === undefined ? "button" : "link"}
      accessibilityState={{ disabled, selected }}
      disabled={disabled}
      onPress={href === undefined ? onPress : () => router.push(href)}
      style={({ pressed }) => [
        styles.row,
        grouped && styles.groupedRow,
        {
          backgroundColor: pressed
            ? colors.raised
            : selected
              ? withAlpha(colors.accent, 0.16)
              : colors.card,
          opacity: disabled ? 0.5 : 1,
        },
      ]}
    >
      {leading}
      {icon && <IconTile name={icon} color={iconColor ?? colors.accent} />}
      <View style={styles.rowBody}>
        <Text numberOfLines={2} style={[styles.title, { color: colors.text }]}>
          {title}
        </Text>
        {children}
      </View>
      {href !== undefined && (
        <SymbolView
          name="chevron.right"
          size={13}
          weight="semibold"
          tintColor={colors.muted}
          style={styles.chevron}
        />
      )}
    </Pressable>
  );
}

/** Names the connection state in text as well as color. */
export function ConnectionIndicator({ status }: { readonly status?: ConnectionStatus }) {
  const colors = useBrowserColors();
  const label =
    status === "connected"
      ? "Online"
      : status === "connecting" || status === "waiting"
        ? "Reconnecting"
        : status === "auth rejected"
          ? "Offline · Pair again"
          : "Offline";
  const color =
    status === "connected"
      ? colors.online
      : label === "Reconnecting"
        ? colors.action
        : colors.muted;
  return (
    <View style={styles.connection}>
      <View style={[styles.dot, { backgroundColor: color }]} />
      <Text style={[styles.connectionLabel, { color }]}>{label}</Text>
    </View>
  );
}

/** Shows a projected thread status consistently in lists and details. */
export function ThreadStatusPill({
  activity,
  childNeedsAction,
}: {
  readonly activity: ThreadRowData["activity"];
  readonly childNeedsAction?: boolean;
}) {
  const colors = useBrowserColors();
  const { section, label } = getRowStatus({ activity, childNeedsAction });
  const color =
    section === "Needs Action"
      ? colors.action
      : section === "Active Now"
        ? colors.accent
        : colors.muted;
  return (
    <Text style={[styles.pill, { color, backgroundColor: withAlpha(color, 0.14) }]}>{label}</Text>
  );
}

/** Formats an update timestamp relative to the time the list was rendered. */
export function formatRelativeTime(updatedAtMs: number, nowMs: number) {
  const minutes = Math.floor((nowMs - updatedAtMs) / 60_000);
  if (minutes < 1) return "Just now";
  if (minutes < 60) return `${minutes}m ago`;
  if (minutes < 1_440) return `${Math.floor(minutes / 60)}h ago`;
  return `${Math.floor(minutes / 1_440)}d ago`;
}

/** Marks a visible last-known snapshot, using the list's clock when one is available. */
export function OfflineCacheIndicator({
  updatedAtMs,
  nowMs,
}: {
  readonly updatedAtMs: number;
  readonly nowMs?: number;
}) {
  const colors = useBrowserColors();
  const [currentTime, setCurrentTime] = useState(Date.now);
  useEffect(() => {
    if (nowMs !== undefined) return;
    const timer = setInterval(() => setCurrentTime(Date.now()), 60_000);
    return () => clearInterval(timer);
  }, [nowMs]);
  return (
    <View style={styles.connection}>
      <SymbolView name="clock.arrow.circlepath" size={12} tintColor={colors.muted} />
      <Text style={[styles.connectionLabel, { color: colors.muted }]}>
        Offline · updated {formatRelativeTime(updatedAtMs, nowMs ?? currentTime).toLowerCase()}
      </Text>
    </View>
  );
}

/** Shows a thread and lets its list present it in the stack or the split detail. */
export function ThreadRow({
  thread,
  nowMs,
  cachedAtMs,
  selected,
  onPress,
  sourceProjectId,
}: {
  readonly thread: ThreadRowData;
  readonly nowMs: number;
  readonly cachedAtMs?: number;
  readonly selected?: boolean;
  readonly onPress?: () => void;
  readonly sourceProjectId?: string;
}) {
  const colors = useBrowserColors();
  const target = onPress
    ? { onPress }
    : {
        href: threadScreenRoute(
          { environmentId: thread.environmentId, threadId: thread.id },
          sourceProjectId,
        ),
      };
  return (
    <BrowserRow {...target} title={thread.title} selected={selected}>
      <Text numberOfLines={1} style={[styles.subtitle, { color: colors.muted }]}>
        {thread.projectTitle} · {thread.environmentLabel}
      </Text>
      <View style={styles.threadMetadata}>
        <ThreadStatusPill activity={thread.activity} childNeedsAction={thread.childNeedsAction} />
        <Text style={[styles.subtitle, { color: colors.muted }]}>
          {formatRelativeTime(thread.updatedAtMs, nowMs)}
        </Text>
      </View>
      {cachedAtMs !== undefined && <OfflineCacheIndicator updatedAtMs={cachedAtMs} nowMs={nowMs} />}
    </BrowserRow>
  );
}

const styles = StyleSheet.create({
  row: {
    minHeight: 56,
    marginBottom: spacing.sm,
    borderRadius: 18,
    borderCurve: "continuous",
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.md,
    paddingVertical: spacing.md,
    paddingHorizontal: spacing.lg,
  },
  rowBody: { flex: 1, gap: spacing.xs },
  groupedRow: { marginBottom: 0, borderRadius: 0 },
  title: { fontSize: 17, fontWeight: "600" },
  subtitle: { fontSize: 14 },
  chevron: { width: 13, height: 13 },
  iconTile: {
    width: 34,
    height: 34,
    borderRadius: 10,
    borderCurve: "continuous",
    alignItems: "center",
    justifyContent: "center",
  },
  capsule: {
    minHeight: 50,
    borderRadius: 999,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: spacing.sm,
    paddingHorizontal: spacing.xl,
  },
  capsuleLabel: { fontSize: 17, fontWeight: "600" },
  connection: { flexDirection: "row", alignItems: "center", gap: 6 },
  connectionLabel: { fontSize: 14, fontWeight: "500" },
  dot: { width: 8, height: 8, borderRadius: 4 },
  pill: {
    alignSelf: "flex-start",
    overflow: "hidden",
    borderRadius: 999,
    paddingHorizontal: spacing.sm,
    paddingVertical: 2,
    fontSize: 12,
    fontWeight: "600",
  },
  threadMetadata: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: spacing.sm },
});
