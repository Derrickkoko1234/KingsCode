import { useIsFocused, useRouter, Stack } from "expo-router";
import { ActivityIndicator, ScrollView, Text } from "react-native";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  OfflineCacheIndicator,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { ConnectComputerCard } from "../../../src/ConnectComputerCard.tsx";
import { HostMeters } from "../../../src/hostMeters.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";

export default function WorkspacesScreen() {
  const router = useRouter();
  const isFocused = useIsFocused();
  const { environments, connections, browserShells, isLoading, storageError } =
    useMobileEnvironments();
  const colors = useBrowserColors();
  return (
    <>
      {environments.length > 0 && (
        <Stack.Toolbar placement="right">
          <Stack.Toolbar.Button
            icon="plus"
            accessibilityLabel="Connect a computer"
            onPress={() => router.navigate("/pair")}
          />
        </Stack.Toolbar>
      )}
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        style={[browserStyles.screen, { backgroundColor: colors.background }]}
        contentContainerStyle={browserStyles.content}
      >
        {isLoading && (
          <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading machines" />
        )}
        {!isLoading &&
          environments.length === 0 &&
          (storageError ? (
            <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
              {storageError}
            </Text>
          ) : (
            <ConnectComputerCard />
          ))}
        {environments.map((environment) => {
          const connection = connections[environment.id];
          const cachedAtMs = browserShells.get(environment.id)?.cachedAtMs;
          return (
            <BrowserRow
              key={environment.id}
              icon="desktopcomputer"
              iconColor={connection?.status === "connected" ? colors.online : colors.muted}
              title={environment.label}
              href={{
                pathname: "/workspaces/[environmentId]",
                params: { environmentId: environment.id },
              }}
            >
              {cachedAtMs === undefined ? (
                <ConnectionIndicator status={connection?.status} />
              ) : (
                <OfflineCacheIndicator updatedAtMs={cachedAtMs} />
              )}
              {isFocused && connection?.threadSession && (
                <HostMeters session={connection.threadSession} />
              )}
            </BrowserRow>
          );
        })}
      </ScrollView>
    </>
  );
}
