import { ActivityIndicator, ScrollView, Text } from "react-native";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";

export default function WorkspacesScreen() {
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const colors = useBrowserColors();
  return (
    <ScrollView
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={browserStyles.content}
    >
      {isLoading && (
        <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading machines" />
      )}
      {!isLoading && environments.length === 0 && (
        <Text
          accessibilityRole={storageError ? "alert" : undefined}
          style={[browserStyles.empty, { color: colors.text }]}
        >
          {storageError ?? "No machines paired yet."}
        </Text>
      )}
      {environments.map((environment) => (
        <BrowserRow
          key={environment.id}
          title={environment.label}
          href={{
            pathname: "/workspaces/[environmentId]",
            params: { environmentId: environment.id },
          }}
        >
          <ConnectionIndicator status={connections[environment.id]?.status} />
        </BrowserRow>
      ))}
    </ScrollView>
  );
}
