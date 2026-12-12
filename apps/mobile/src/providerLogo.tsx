// Provider brand logos for mobile, drawn from the desktop artwork in
// apps/web/src/components/Icons.tsx and packages/provider-opencode/src/client.ts.
// Mobile has no SVG renderer, so path logos ship as PNGs rendered from those SVGs.
import { Image, StyleSheet, useColorScheme, View } from "react-native";

import { IconTile, useBrowserColors } from "./browserRows.tsx";
import { providerLogoKind } from "./usage.ts";

const LOGO_SIZE = 20;

/**
 * Leads a provider row with its brand logo, adapting to light and dark mode. Drivers without a
 * bundled logo fall back to a generic gauge tile.
 */
export function ProviderLogo({ driver }: { readonly driver: string }) {
  const colors = useBrowserColors();
  const isDark = useColorScheme() === "dark";
  const kind = providerLogoKind(driver);
  if (!kind) return <IconTile name="gauge.with.dots.needle.50percent" color={colors.accent} />;
  return (
    <View
      style={[styles.tile, { backgroundColor: isDark ? "#ffffff14" : "#0000000a" }]}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
    >
      {kind === "opencode" ? (
        <OpenCodeLogo isDark={isDark} />
      ) : kind === "codex" ? (
        <Image
          source={require("../assets/providers/codex.png")}
          // Desktop draws this mark black or white per theme; tint the white template to match.
          style={[styles.image, { tintColor: colors.text }]}
        />
      ) : kind === "claude" ? (
        <Image source={require("../assets/providers/claude.png")} style={styles.image} />
      ) : (
        <Image source={require("../assets/providers/antigravity.png")} style={styles.image} />
      )}
    </View>
  );
}

// OpenCode's mark is rectangles (viewBox 0 0 32 40): a frame with an 8-unit border whose
// lower window half is shaded. Colors match the provider package's light/dark fills.
function OpenCodeLogo({ isDark }: { readonly isDark: boolean }) {
  const unit = LOGO_SIZE / 40;
  const frame = isDark ? "#F1ECEC" : "#211E1E";
  const shade = isDark ? "#4B4646" : "#CFCECD";
  return (
    <View
      style={{
        width: 32 * unit,
        height: 40 * unit,
        borderColor: frame,
        borderWidth: 8 * unit,
        justifyContent: "flex-end",
      }}
    >
      <View style={{ height: 16 * unit, backgroundColor: shade }} />
    </View>
  );
}

const styles = StyleSheet.create({
  tile: {
    width: 34,
    height: 34,
    borderRadius: 10,
    borderCurve: "continuous",
    alignItems: "center",
    justifyContent: "center",
  },
  image: { width: LOGO_SIZE, height: LOGO_SIZE },
});
