import { Stack } from "expo-router";

import { MobileEnvironmentsProvider } from "../src/mobileEnvironments.tsx";
import { ThreadAlertBanner } from "../src/ThreadAlertBanner.tsx";

export default function RootLayout() {
  return (
    <MobileEnvironmentsProvider>
      <Stack>
        <Stack.Screen name="(tabs)" options={{ headerShown: false }} />
        <Stack.Screen name="pair" options={{ title: "Pair a machine" }} />
        <Stack.Screen name="diagnostics/[id]" options={{ title: "Connection Diagnostics" }} />
        <Stack.Screen
          name="files/[environmentId]"
          options={{ title: "Files" }}
          dangerouslySingular={(_name, params) =>
            JSON.stringify([
              params.environmentId,
              params.projectId,
              params.threadId,
              params.path ?? "",
              params.kind ?? "directory",
            ])
          }
        />
        <Stack.Screen name="thread/[environmentId]/[threadId]" options={{ title: "Thread" }} />
        <Stack.Screen
          name="thread/[environmentId]/[threadId]/changes"
          options={{ title: "Changes" }}
        />
        <Stack.Screen
          name="pull-requests/[environmentId]/[projectId]/index"
          options={{ title: "Pull requests" }}
        />
        <Stack.Screen
          name="pull-requests/[environmentId]/[projectId]/[number]"
          options={{ title: "Pull request" }}
        />
        <Stack.Screen
          name="thread/[environmentId]/[threadId]/terminal"
          options={{ title: "Terminal" }}
        />
      </Stack>
      <ThreadAlertBanner />
    </MobileEnvironmentsProvider>
  );
}
