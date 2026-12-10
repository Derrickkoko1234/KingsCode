import { useRouter } from "expo-router";
import { ActivityIndicator, Button, ScrollView, StyleSheet, Text, View } from "react-native";

import { useMobileEnvironments } from "../../src/mobileEnvironments";

export default function SettingsScreen() {
  const router = useRouter();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();

  return (
    <ScrollView contentContainerStyle={styles.content}>
      <Button title="Pair a machine" onPress={() => router.navigate("/pair")} />
      <Text accessibilityRole="header" style={styles.heading}>
        Machines
      </Text>
      {storageError && <Text accessibilityRole="alert">Could not load saved machines.</Text>}
      {isLoading && <ActivityIndicator accessibilityLabel="Loading saved machines" />}
      {!isLoading && !storageError && environments.length === 0 && (
        <Text>No machines paired yet.</Text>
      )}
      {environments.map((environment) => {
        const connection = connections[environment.id];
        const status = connection?.status ?? (isLoading ? "loading" : "waiting");
        const projectCount =
          connection?.status === "connected" ? connection.shell?.projects.length : undefined;

        return (
          <View key={environment.id} style={styles.machine}>
            <Text accessibilityRole="header" style={styles.heading}>
              {environment.label}
            </Text>
            <Text accessibilityLiveRegion="polite">Status: {status}</Text>
            {projectCount !== undefined && <Text>Projects: {projectCount}</Text>}
            <Button
              title="Diagnostics"
              accessibilityLabel={`Diagnostics for ${environment.label}`}
              onPress={() =>
                router.navigate({ pathname: "/diagnostics/[id]", params: { id: environment.id } })
              }
            />
          </View>
        );
      })}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  content: { padding: 16, gap: 16 },
  heading: { fontSize: 18, fontWeight: "600" },
  machine: { gap: 8 },
});
