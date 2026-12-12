// Binds the preview to the selected port and the machine's foreground session.
import { Stack, useIsFocused, useLocalSearchParams } from "expo-router";
import { ActivityIndicator, Text, View } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import { browserStyles, ConnectionIndicator, useBrowserColors } from "../../../src/browserRows.tsx";
import { parsePreviewPort, previewLoopbackHost } from "../../../src/devServerPreview.ts";
import { DevServerPreview } from "../../../src/devServerPreviewView.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";

export default function DevServerPreviewScreen() {
  const { environmentId, port, host } = useLocalSearchParams<{
    environmentId: string;
    port: string;
    host?: string;
  }>();
  const isFocused = useIsFocused();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const environment = environments.find(({ id }) => id === environmentId);
  const connection = connections[environmentId];
  const session = connection?.threadSession;
  const portNumber = typeof port === "string" ? parsePreviewPort(port) : null;
  const loopbackHost = previewLoopbackHost(host);
  const colors = useBrowserColors();

  return (
    <SafeAreaView
      edges={["bottom", "left", "right"]}
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
    >
      <Stack.Screen
        options={{ title: portNumber === null ? "Preview" : `Preview · ${portNumber}` }}
      />
      {environment && portNumber !== null && session ? (
        isFocused && <DevServerPreview session={session} port={portNumber} host={loopbackHost} />
      ) : (
        <View style={browserStyles.content}>
          {isLoading ? (
            <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading preview" />
          ) : (
            <>
              {environment && !session && <ConnectionIndicator status={connection?.status} />}
              <Text accessibilityRole="alert" style={[browserStyles.empty, { color: colors.text }]}>
                {storageError ??
                  (!environment
                    ? "Machine not found."
                    : portNumber === null
                      ? "This preview port is invalid."
                      : "Connect to this machine to preview its dev server.")}
              </Text>
            </>
          )}
        </View>
      )}
    </SafeAreaView>
  );
}
