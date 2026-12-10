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
          name="peer-thread/[viaEnvironmentId]/[peerEnvironmentId]/[threadId]"
          options={{ title: "Linked thread" }}
        />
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
        <Stack.Screen name="preview/[environmentId]/index" options={{ title: "Dev servers" }} />
        <Stack.Screen name="preview/[environmentId]/[port]" options={{ title: "Preview" }} />
      </Stack>
      <ThreadAlertBanner />
    </MobileEnvironmentsProvider>
  );
}
