import { StyleSheet, View } from "react-native";

import { useBrowserColors } from "./browserRows.tsx";

/** A compact bar with its meaning and reading supplied by the surrounding row. */
export function MeterBar({
  fraction,
  color,
}: {
  readonly fraction: number;
  readonly color: string;
}) {
  const colors = useBrowserColors();
  return (
    <View style={[styles.track, { backgroundColor: colors.raised }]}>
      <View style={[styles.fill, { backgroundColor: color, width: `${fraction * 100}%` }]} />
    </View>
  );
}

const styles = StyleSheet.create({
  track: { height: 5, borderRadius: 3, overflow: "hidden" },
  fill: { height: "100%", borderRadius: 3 },
});
