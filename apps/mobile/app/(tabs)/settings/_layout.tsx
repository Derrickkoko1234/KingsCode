import { Stack } from "expo-router";

import { AutomationSnapshotsProvider } from "../../../src/automationView.tsx";
import { useBrowserColors } from "../../../src/browserRows.tsx";
import { largeTitleHeaderOptions } from "../../../src/navigationOptions.ts";

export default function SettingsLayout() {
  const colors = useBrowserColors();
  return (
    <AutomationSnapshotsProvider>
      <Stack
        screenOptions={{
          ...largeTitleHeaderOptions,
          contentStyle: { backgroundColor: colors.background },
        }}
      >
        <Stack.Screen name="index" options={{ title: "Settings" }} />
        <Stack.Screen name="usage" options={{ title: "Usage" }} />
        <Stack.Screen name="scheduled-tasks/index" options={{ title: "Scheduled tasks" }} />
        <Stack.Screen
          name="scheduled-tasks/[environmentId]/[taskId]"
          options={{ title: "Scheduled task" }}
        />
        <Stack.Screen name="workflows/index" options={{ title: "Workflows" }} />
        <Stack.Screen name="workflows/[environmentId]/[workflow]" options={{ title: "Workflow" }} />
        <Stack.Screen
          name="workflows/[environmentId]/run/[runId]"
          options={{ title: "Workflow run" }}
        />
        <Stack.Screen name="authorized-clients/[id]" options={{ title: "Authorized clients" }} />
      </Stack>
    </AutomationSnapshotsProvider>
  );
}
