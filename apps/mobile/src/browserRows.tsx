import { Link, type Href } from "expo-router";
import type { ReactNode } from "react";
import { Pressable, StyleSheet, Text, useColorScheme, View } from "react-native";

import { getThreadStatus, type ThreadRowData } from "./inbox.ts";
import type { ConnectionStatus } from "./reconnect.ts";

/** Colors shared by the Inbox and Workspaces in the current system appearance. */
export function useBrowserColors() {
  return useColorScheme() === "dark"
    ? {
        background: "#14171c",
        text: "#f0f2f5",
        muted: "#adb7c5",
        line: "#363d47",
        accent: "#9cc4ff",
        action: "#ffcf82",
        online: "#83d6a8",
      }
    : {
        background: "#ffffff",
        text: "#192535",
        muted: "#526172",
        line: "#dce2e9",
        accent: "#205ba6",
        action: "#845109",
        online: "#187849",
      };
}

/** Shared list padding and text hierarchy for the thread browsers. */
export const browserStyles = StyleSheet.create({
  screen: { flex: 1 },
  content: { paddingHorizontal: 16, flexGrow: 1 },
  empty: { paddingVertical: 24, fontSize: 16 },
  heading: { paddingTop: 20, paddingBottom: 8, fontSize: 17, fontWeight: "700" },
});

/** A full-width link with room for supporting text or status. */
export function BrowserRow({
  href,
  title,
  children,
  disabled = false,
}: {
  readonly href: Href;
  readonly title: string;
  readonly children?: ReactNode;
  readonly disabled?: boolean;
}) {
  const colors = useBrowserColors();
  const row = (
    <Pressable
      accessibilityRole="link"
      accessibilityState={{ disabled }}
      disabled={disabled}
      style={({ pressed }) => [
        styles.row,
        { borderColor: colors.line, opacity: pressed || disabled ? 0.6 : 1 },
      ]}
    >
      <View style={styles.rowBody}>
        <Text style={[styles.title, { color: colors.text }]}>{title}</Text>
        {children}
      </View>
      <Text
        importantForAccessibility="no"
        accessibilityElementsHidden
        style={[styles.chevron, { color: colors.muted }]}
      >
        ›
      </Text>
    </Pressable>
  );
  return disabled ? (
    row
  ) : (
    <Link href={href} asChild>
      {row}
    </Link>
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
      <Text style={{ color }}>{label}</Text>
    </View>
  );
}

/** Shows a projected thread status consistently in lists and details. */
export function ThreadStatusPill({ activity }: { readonly activity: ThreadRowData["activity"] }) {
  const colors = useBrowserColors();
  const { section, label } = getThreadStatus(activity);
  const color =
    section === "Needs Action"
      ? colors.action
      : section === "Active Now"
        ? colors.accent
        : colors.muted;
  return <Text style={[styles.pill, { color, borderColor: color }]}>{label}</Text>;
}

/** Formats an update timestamp relative to the time the list was rendered. */
export function formatRelativeTime(updatedAtMs: number, nowMs: number) {
  const minutes = Math.floor((nowMs - updatedAtMs) / 60_000);
  if (minutes < 1) return "Just now";
  if (minutes < 60) return `${minutes}m ago`;
  if (minutes < 1_440) return `${Math.floor(minutes / 60)}h ago`;
  return `${Math.floor(minutes / 1_440)}d ago`;
}

/** Links a thread to its machine-scoped details route. */
export function ThreadRow({
  thread,
  nowMs,
}: {
  readonly thread: ThreadRowData;
  readonly nowMs: number;
}) {
  const colors = useBrowserColors();
  return (
    <BrowserRow
      href={{
        pathname: "/thread/[environmentId]/[threadId]",
        params: { environmentId: thread.environmentId, threadId: thread.id },
      }}
      title={thread.title}
    >
      <Text style={{ color: colors.muted }}>
        {thread.projectTitle} / {thread.environmentLabel}
      </Text>
      <View style={styles.threadMetadata}>
        <ThreadStatusPill activity={thread.activity} />
        <Text style={{ color: colors.muted }}>{formatRelativeTime(thread.updatedAtMs, nowMs)}</Text>
      </View>
    </BrowserRow>
  );
}

const styles = StyleSheet.create({
  row: {
    minHeight: 52,
    borderBottomWidth: StyleSheet.hairlineWidth,
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingVertical: 12,
  },
  rowBody: { flex: 1, gap: 5 },
  title: { fontSize: 16, fontWeight: "600" },
  chevron: { fontSize: 23, paddingRight: 2 },
  connection: { flexDirection: "row", alignItems: "center", gap: 6 },
  dot: { width: 8, height: 8, borderRadius: 4 },
  pill: {
    alignSelf: "flex-start",
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 10,
    paddingHorizontal: 7,
    paddingVertical: 2,
    fontWeight: "600",
  },
  threadMetadata: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 8 },
});
