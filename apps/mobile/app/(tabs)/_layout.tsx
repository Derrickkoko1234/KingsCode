import { Tabs } from "expo-router";
import { StyleSheet, Text, View } from "react-native";

import { useBrowserColors } from "../../src/browserRows.tsx";
import { countNeedsActionThreads } from "../../src/inbox.ts";
import { useMobileEnvironments } from "../../src/mobileEnvironments.tsx";

export default function TabLayout() {
  const { environments, connections } = useMobileEnvironments();
  const colors = useBrowserColors();
  const needsActionCount = environments.reduce(
    (count, { id }) => count + countNeedsActionThreads(connections[id]?.shell),
    0,
  );

  return (
    <Tabs
      screenOptions={{
        tabBarIcon: () => null,
        tabBarIconStyle: { display: "none" },
        tabBarLabelPosition: "beside-icon",
        tabBarLabelStyle: { fontSize: 13, marginStart: 0, marginEnd: 0 },
      }}
    >
      <Tabs.Screen
        name="index"
        options={{
          title: "Inbox",
          // The built-in badge lives inside the icon, which these text-only tabs hide.
          tabBarLabel: needsActionCount
            ? ({ color, children }) => (
                <View style={styles.label}>
                  <Text style={[styles.title, { color }]}>{children}</Text>
                  <View style={[styles.badge, { backgroundColor: colors.action }]}>
                    <Text style={[styles.count, { color: colors.background }]}>
                      {needsActionCount}
                    </Text>
                  </View>
                </View>
              )
            : undefined,
          tabBarAccessibilityLabel: needsActionCount
            ? `Inbox, ${needsActionCount} ${needsActionCount === 1 ? "thread needs" : "threads need"} action`
            : undefined,
        }}
      />
      <Tabs.Screen name="workspaces" options={{ title: "Workspaces", headerShown: false }} />
      <Tabs.Screen name="settings" options={{ title: "Settings" }} />
    </Tabs>
  );
}

const styles = StyleSheet.create({
  label: { flexDirection: "row", alignItems: "center", gap: 5 },
  title: { fontSize: 13, fontWeight: "500" },
  badge: { minWidth: 18, borderRadius: 999, paddingHorizontal: 4, alignItems: "center" },
  count: { fontSize: 11, fontWeight: "700", lineHeight: 18 },
});
