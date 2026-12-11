// Native header presets. iOS 26 makes stack headers transparent by default, so every screen
// either opts into that (and lets its scroll view inset content) or asks for an opaque bar.
import type { NativeStackNavigationOptions } from "expo-router/native-stack";

/** Hides the previous screen's title, which for the tab root would read "(tabs)". */
const sharedOptions: NativeStackNavigationOptions = {
  headerBackButtonDisplayMode: "minimal",
  headerShadowVisible: false,
};

/**
 * Liquid Glass header with a large title that collapses on scroll. The screen's first scroll
 * view must set `contentInsetAdjustmentBehavior="automatic"` so content starts below the bar.
 */
export const largeTitleHeaderOptions: NativeStackNavigationOptions = {
  ...sharedOptions,
  headerTransparent: true,
  headerLargeTitleEnabled: true,
  headerLargeTitleShadowVisible: false,
  scrollEdgeEffects: { top: "soft" },
};

/** Transparent glass header with a standard title, for list screens pushed inside a tab. */
export const glassHeaderOptions: NativeStackNavigationOptions = {
  ...sharedOptions,
  headerTransparent: true,
  scrollEdgeEffects: { top: "soft" },
};

/**
 * Opaque header for detail screens whose layout (composers, terminals, web views) is not a
 * single inset-adjusting scroll view; content is laid out below the bar.
 */
export function solidHeaderOptions(backgroundColor: string): NativeStackNavigationOptions {
  return { ...sharedOptions, headerTransparent: false, headerStyle: { backgroundColor } };
}
