import * as QuickActions from "expo-quick-actions";
import { DarkTheme, DefaultTheme, Stack, ThemeProvider } from "expo-router";
import { ShareIntentProvider } from "expo-share-intent";
import { useEffect } from "react";
import { Platform, useColorScheme, useWindowDimensions } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";

import { useBrowserColors } from "../src/browserRows.tsx";
import { MobileEnvironmentsProvider } from "../src/mobileEnvironments.tsx";
import { glassHeaderOptions, solidHeaderOptions } from "../src/navigationOptions.ts";
import { quickActions } from "../src/quickActions.ts";
import { ThreadAlertBanner } from "../src/ThreadAlertBanner.tsx";
import { usesThreadSplit } from "../src/threadSplit.ts";

export default function RootLayout() {
  const colors = useBrowserColors();
  const wide = usesThreadSplit(useWindowDimensions().width);
  useEffect(() => {
    const items = quickActions.map(({ id, title, icon }) => ({
      id,
      title,
      icon: Platform.OS === "ios" ? icon : undefined,
    }));
    void QuickActions.setItems(items).catch((error: unknown) => {
      console.warn("Could not register app icon quick actions.", error);
    });
  }, []);

  // Native headers read their title and button colors from this theme; without it a dark
  // appearance draws dark titles on a dark bar.
  const baseTheme = useColorScheme() === "dark" ? DarkTheme : DefaultTheme;
  const theme = {
    ...baseTheme,
    colors: {
      ...baseTheme.colors,
      primary: colors.accent,
      background: colors.background,
      card: colors.background,
      text: colors.text,
      border: colors.line,
    },
  };
  const layout = (
    <ThemeProvider value={theme}>
      <MobileEnvironmentsProvider>
        <Stack
          screenOptions={{
            ...solidHeaderOptions(colors.background),
            contentStyle: { backgroundColor: colors.background },
          }}
        >
          <Stack.Screen name="(tabs)" options={{ title: "Home", headerShown: false }} />
          <Stack.Screen
            name="pair"
            options={{ ...glassHeaderOptions, title: "Connect a computer", presentation: "modal" }}
          />
          <Stack.Screen
            name="new-thread"
            options={{ ...glassHeaderOptions, title: "New thread", presentation: "modal" }}
          />
          <Stack.Screen
            name="diagnostics/[id]"
            options={{ ...glassHeaderOptions, title: "Connection" }}
          />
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
          <Stack.Screen
            name="thread/[environmentId]/[threadId]"
            options={{ title: "Thread", animation: wide ? "none" : "default" }}
          />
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
    </ThemeProvider>
  );
  return (
    <GestureHandlerRootView style={{ flex: 1 }}>
      <ShareIntentProvider options={{ resetOnBackground: false }}>{layout}</ShareIntentProvider>
    </GestureHandlerRootView>
  );
}
