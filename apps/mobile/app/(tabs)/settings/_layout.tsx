import { Stack } from "expo-router";

import { useBrowserColors } from "../../../src/browserRows.tsx";
import { largeTitleHeaderOptions } from "../../../src/navigationOptions.ts";

export default function SettingsLayout() {
  const colors = useBrowserColors();
  return (
    <Stack
      screenOptions={{
        ...largeTitleHeaderOptions,
        contentStyle: { backgroundColor: colors.background },
      }}
    >
      <Stack.Screen name="index" options={{ title: "Settings" }} />
    </Stack>
  );
}
