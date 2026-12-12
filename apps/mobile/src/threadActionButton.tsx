import { Pressable, StyleSheet, Text, View } from "react-native";

import { spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";

/** Gives thread actions a common touch target and exposes choice selection to screen readers. */
export function ThreadActionButton({
  label,
  accessibilityLabel = label,
  detail,
  tone = "normal",
  disabled = false,
  role = "button",
  checked,
  onPress,
}: {
  readonly label: string;
  readonly accessibilityLabel?: string;
  readonly detail?: string;
  readonly tone?: "normal" | "primary" | "danger";
  readonly disabled?: boolean;
  readonly role?: "button" | "radio" | "checkbox" | "link";
  readonly checked?: boolean;
  readonly onPress: () => void;
}) {
  const colors = useBrowserColors();
  const choice = role === "radio" || role === "checkbox";
  const tint = tone === "danger" ? colors.danger : colors.accent;
  const filled = tone === "primary";
  return (
    <Pressable
      accessibilityRole={role}
      accessibilityLabel={accessibilityLabel}
      accessibilityHint={detail}
      accessibilityState={{ disabled, checked }}
      disabled={disabled}
      onPress={onPress}
      style={({ pressed }) => [
        styles.button,
        {
          backgroundColor: filled
            ? tint
            : choice && !checked
              ? colors.raised
              : withAlpha(tint, 0.12),
          justifyContent: choice ? "flex-start" : "center",
          borderRadius: choice || detail ? 14 : 24,
          opacity: disabled ? 0.45 : pressed ? 0.7 : 1,
        },
      ]}
    >
      {choice && (
        <View
          accessible={false}
          style={[
            styles.mark,
            {
              borderRadius: role === "radio" ? 11 : 6,
              borderColor: checked ? tint : colors.muted,
              backgroundColor: checked ? tint : "transparent",
            },
          ]}
        >
          {checked && <Text style={styles.check}>✓</Text>}
        </View>
      )}
      <View style={styles.copy}>
        <Text style={[styles.label, { color: filled ? "#ffffff" : choice ? colors.text : tint }]}>
          {label}
        </Text>
        {detail && (
          <Text style={[styles.detail, { color: filled ? "#ffffff" : colors.muted }]}>
            {detail}
          </Text>
        )}
      </View>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  button: {
    minHeight: 44,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    paddingHorizontal: spacing.md,
    paddingVertical: spacing.sm,
    flexShrink: 1,
  },
  mark: { width: 21, height: 21, borderWidth: 1.5, alignItems: "center", justifyContent: "center" },
  check: { color: "#ffffff", fontSize: 13, fontWeight: "700" },
  copy: { flexShrink: 1, gap: 2 },
  label: { fontSize: 15, fontWeight: "600" },
  detail: { fontSize: 13, lineHeight: 18 },
});
