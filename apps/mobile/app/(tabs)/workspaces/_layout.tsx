import { Stack } from "expo-router";

import { useBrowserColors } from "../../../src/browserRows.tsx";
import { glassHeaderOptions, largeTitleHeaderOptions } from "../../../src/navigationOptions.ts";

export default function WorkspacesLayout() {
  const colors = useBrowserColors();
  return (
    <Stack
      screenOptions={{
        ...glassHeaderOptions,
        contentStyle: { backgroundColor: colors.background },
      }}
    >
      <Stack.Screen name="index" options={{ ...largeTitleHeaderOptions, title: "Machines" }} />
    </Stack>
  );
}
