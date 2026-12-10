import { useLocalSearchParams, useRouter } from "expo-router";
import { useRef, useState } from "react";
import { ActivityIndicator, Alert, Button, ScrollView, StyleSheet, Text, View } from "react-native";

import { useMobileEnvironments } from "../../src/mobileEnvironments";

export default function DiagnosticsScreen() {
  const { id } = useLocalSearchParams<{ id: string }>();
  const router = useRouter();
  const { environments, connections, isLoading, storageError, forget } = useMobileEnvironments();
  const [isForgetting, setIsForgetting] = useState(false);
  const [error, setError] = useState("");
  const forgetInProgress = useRef(false);
  const environment = environments.find((candidate) => candidate.id === id);
  const diagnostics = connections[id]?.diagnostics ?? [];

  async function forgetEnvironment() {
    if (forgetInProgress.current) return;
    forgetInProgress.current = true;
    setIsForgetting(true);
    setError("");
    try {
      await forget(id);
      router.dismissTo("/settings");
    } catch {
      setError("Could not forget this machine. Try again.");
    } finally {
      forgetInProgress.current = false;
      setIsForgetting(false);
    }
  }

  function confirmForget() {
    Alert.alert("Forget this machine?", "You’ll need to pair it again to reconnect.", [
      { text: "Cancel", style: "cancel" },
      { text: "Forget", style: "destructive", onPress: forgetEnvironment },
    ]);
  }

  return (
    <ScrollView contentContainerStyle={styles.content}>
      {storageError && <Text accessibilityRole="alert">Could not access saved machines.</Text>}
      {environment ? (
        <>
          <Text accessibilityRole="header" style={styles.heading}>
            {environment.label}
          </Text>
          {environment.routes.map((route) => {
            const diagnostic = diagnostics.find((candidate) => candidate.route === route);
            return (
              <View key={route} style={styles.route}>
                <Text accessibilityRole="header" style={styles.heading}>
                  {route}
                </Text>
                <Text accessibilityLiveRegion="polite">
                  Last result: {diagnostic?.result ?? "pending"}
                </Text>
                <Text>
                  Latency:{" "}
                  {diagnostic?.latencyMs === undefined
                    ? "Unavailable"
                    : `${diagnostic.latencyMs} ms`}
                </Text>
                <Text>Last error: {diagnostic?.lastError ?? "None"}</Text>
              </View>
            );
          })}
          <Button
            title={isForgetting ? "Forgetting…" : "Forget machine"}
            onPress={confirmForget}
            disabled={isForgetting}
          />
          {error && <Text accessibilityRole="alert">{error}</Text>}
        </>
      ) : isLoading || isForgetting ? (
        <ActivityIndicator
          accessibilityLabel={isForgetting ? "Forgetting machine" : "Loading machine"}
        />
      ) : (
        !storageError && <Text>Machine not found.</Text>
      )}
      <Button title="Back to machines" onPress={() => router.dismissTo("/settings")} />
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  content: { padding: 16, gap: 16 },
  heading: { fontSize: 18, fontWeight: "600" },
  route: { gap: 4 },
});
