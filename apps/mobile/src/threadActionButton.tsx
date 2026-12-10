import { Pressable, StyleSheet, Text } from "react-native";

import { useBrowserColors } from "./browserRows.tsx";

/** Gives thread actions a common touch target and exposes choice selection to screen readers. */
export function ThreadActionButton({
  label,
  accessibilityLabel = label,
  detail,
  disabled = false,
  role = "button",
  checked,
  onPress,
}: {
  readonly label: string;
  readonly accessibilityLabel?: string;
  readonly detail?: string;
  readonly disabled?: boolean;
  readonly role?: "button" | "radio" | "checkbox" | "link";
  readonly checked?: boolean;
  readonly onPress: () => void;
}) {
  const colors = useBrowserColors();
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
          borderColor: checked ? colors.accent : colors.line,
          opacity: pressed || disabled ? 0.5 : 1,
        },
      ]}
    >
      <Text style={{ color: colors.accent }}>{checked ? `✓ ${label}` : label}</Text>
      {detail && <Text style={{ color: colors.muted }}>{detail}</Text>}
    </Pressable>
  );
}

const styles = StyleSheet.create({
  button: {
    borderWidth: 1,
    borderRadius: 8,
    minHeight: 44,
    paddingHorizontal: 12,
    paddingVertical: 6,
    justifyContent: "center",
    flexShrink: 1,
  },
});
