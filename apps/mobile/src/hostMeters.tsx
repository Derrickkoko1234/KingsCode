import type { HostResourcesSnapshot } from "@t3tools/contracts";
import { RESOURCE_METER_POLL_MS, resourceMeters } from "@t3tools/shared/hostResourceMeters";
import { useEffect, useState } from "react";
import { StyleSheet, Text, View } from "react-native";

import { spacing, useBrowserColors } from "./browserRows.tsx";
import { MeterBar } from "./meterBar.tsx";
import type { ThreadSession } from "./watchThread.ts";

const labels = { cpu: "CPU", memory: "RAM", disk: "Disk" } as const;

/** Samples visible hosts on their existing sessions at the same cadence as web's sidebar. */
export function HostMeters({ session }: { readonly session: ThreadSession }) {
  const colors = useBrowserColors();
  const [reading, setReading] = useState<{
    readonly session: ThreadSession;
    readonly snapshot: HostResourcesSnapshot | null;
  }>();

  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function sample() {
      try {
        const snapshot = await session.getHostResources(controller.signal);
        if (controller.signal.aborted) return;
        setReading({ session, snapshot });
        // Older daemons and clients without the diagnostics scope cannot supply a sample.
        if (snapshot === null) return;
      } catch {
        if (controller.signal.aborted) return;
        setReading({ session, snapshot: null });
      }
      // Schedule after sampling so slow hosts never accumulate overlapping requests.
      timer = setTimeout(() => void sample(), RESOURCE_METER_POLL_MS);
    }
    void sample();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [session]);

  if (reading?.session !== session) return null;
  const { snapshot } = reading;
  if (snapshot === null) {
    return <Text style={[styles.label, { color: colors.muted }]}>Host meters unavailable</Text>;
  }

  return (
    <View style={styles.meters}>
      {resourceMeters(snapshot).map((meter) => {
        if (meter.fraction === null) return null;
        const label = labels[meter.kind];
        const color =
          meter.level === "critical"
            ? colors.danger
            : meter.level === "warning"
              ? colors.action
              : colors.accent;
        return (
          <View key={meter.kind} style={styles.meter}>
            <Text style={[styles.label, { color: colors.muted }]}>{label}</Text>
            <Text style={[styles.value, { color: colors.text }]}>{meter.compactValue}</Text>
            <MeterBar fraction={meter.fraction} color={color} />
          </View>
        );
      })}
    </View>
  );
}

const styles = StyleSheet.create({
  meters: { flexDirection: "row", gap: spacing.md, paddingTop: spacing.xs },
  meter: { flex: 1, gap: spacing.xs },
  label: { fontSize: 12 },
  value: { fontSize: 12, fontVariant: ["tabular-nums"] },
});
