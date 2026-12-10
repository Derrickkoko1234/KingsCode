import { Stack } from "expo-router";

import { MobileEnvironmentsProvider } from "../src/mobileEnvironments.tsx";

export default function RootLayout() {
  return (
    <MobileEnvironmentsProvider>
      <Stack>
        <Stack.Screen name="index" options={{ title: "KingsCode" }} />
        <Stack.Screen name="pair" options={{ title: "Pair a machine" }} />
        <Stack.Screen name="diagnostics/[id]" options={{ title: "Connection Diagnostics" }} />
      </Stack>
    </MobileEnvironmentsProvider>
  );
}
