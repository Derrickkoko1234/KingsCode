import { Stack } from "expo-router";

export default function WorkspacesLayout() {
  return (
    <Stack>
      <Stack.Screen name="index" options={{ title: "Workspaces" }} />
    </Stack>
  );
}
