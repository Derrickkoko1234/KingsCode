// First-run prompt shown wherever the app has no paired machine yet.
import { useRouter } from "expo-router";
import { SymbolView } from "expo-symbols";
import { StyleSheet, Text, View } from "react-native";

import { CapsuleButton, spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";

/** Explains what pairing does and opens the scanner. */
export function ConnectComputerCard() {
  const router = useRouter();
  const colors = useBrowserColors();
  return (
    <View style={[styles.card, { backgroundColor: colors.card }]}>
      <View style={[styles.badge, { backgroundColor: withAlpha(colors.accent, 0.12) }]}>
        <SymbolView name="qrcode.viewfinder" size={34} weight="medium" tintColor={colors.accent} />
      </View>
      <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
        Connect your computer
      </Text>
      <Text style={[styles.body, { color: colors.muted }]}>
        On your computer, open KingsCode → Settings → Connections and scan the pairing code. Its
        threads, projects and agents will show up here.
      </Text>
      <View style={styles.action}>
        <CapsuleButton
          title="Scan pairing code"
          icon="qrcode.viewfinder"
          onPress={() => router.navigate("/pair")}
        />
      </View>
      <View style={styles.note}>
        <SymbolView name="lock.fill" size={12} tintColor={colors.muted} />
        <Text style={[styles.noteText, { color: colors.muted }]}>
          Code, agents and credentials stay on your computer.
        </Text>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  card: {
    alignItems: "center",
    gap: spacing.md,
    borderRadius: 26,
    borderCurve: "continuous",
    paddingHorizontal: spacing.xl,
    paddingTop: spacing.xxl,
    paddingBottom: spacing.xl,
    marginTop: spacing.lg,
  },
  badge: {
    width: 72,
    height: 72,
    borderRadius: 22,
    borderCurve: "continuous",
    alignItems: "center",
    justifyContent: "center",
    marginBottom: spacing.xs,
  },
  title: { fontSize: 22, fontWeight: "700", textAlign: "center" },
  body: { fontSize: 15, lineHeight: 21, textAlign: "center" },
  action: { alignSelf: "stretch", marginTop: spacing.sm },
  note: { flexDirection: "row", alignItems: "center", gap: 6 },
  noteText: { fontSize: 13 },
});
