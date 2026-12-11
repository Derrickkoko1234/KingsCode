import { useIsFocused, useLocalSearchParams, useNavigation, useRouter } from "expo-router";
import { useHeaderHeight, type NavigationProp } from "expo-router/react-navigation";
import { useEffect, type ReactNode } from "react";
import { Platform, StyleSheet, Text, useWindowDimensions, View } from "react-native";
import { SafeAreaView } from "react-native-screens/experimental";

import { spacing, useBrowserColors } from "./browserRows.tsx";
import { ThreadScreen } from "./ThreadScreen.tsx";
import {
  readThreadSelection,
  threadScreenRoute,
  usesThreadSplit,
  type ThreadSelection,
} from "./threadSplit.ts";

type ThreadSelectionParams = {
  selectedEnvironmentId?: string;
  selectedThreadId?: string;
};

/** Keeps wide selections on the list route and hands the detail back to the stack as it narrows. */
export function useThreadSplitSelection(sourceProjectId?: string) {
  const wide = usesThreadSplit(useWindowDimensions().width);
  const navigation = useNavigation<NavigationProp<Record<string, ThreadSelectionParams>>>();
  const router = useRouter();
  const focused = useIsFocused();
  const { selectedEnvironmentId, selectedThreadId } = useLocalSearchParams<ThreadSelectionParams>();
  const selected = readThreadSelection(selectedEnvironmentId, selectedThreadId);

  useEffect(() => {
    if (wide || !focused) return;
    const thread = readThreadSelection(selectedEnvironmentId, selectedThreadId);
    if (!thread) return;
    // Consume the selection so Back from the narrow detail returns to the list.
    navigation.setParams({ selectedEnvironmentId: undefined, selectedThreadId: undefined });
    router.push(threadScreenRoute(thread, sourceProjectId));
  }, [focused, navigation, router, selectedEnvironmentId, selectedThreadId, sourceProjectId, wide]);

  function select(thread: { readonly environmentId: string; readonly id: string }) {
    navigation.setParams({
      selectedEnvironmentId: thread.environmentId,
      selectedThreadId: thread.id,
    });
  }

  return { wide, selected, select };
}

/** Gives the list and conversation independent scroll surfaces under the existing native header. */
export function ThreadSplitView({
  children,
  wide,
  selected,
}: {
  readonly children: ReactNode;
  readonly wide: boolean;
  readonly selected: ThreadSelection | undefined;
}) {
  const colors = useBrowserColors();
  const headerHeight = useHeaderHeight();

  return (
    <View style={[styles.layout, wide && styles.columns]}>
      <SafeAreaView
        edges={{ left: wide }}
        style={wide ? [styles.list, { borderRightColor: colors.line }] : undefined}
      >
        {children}
      </SafeAreaView>
      {wide && (
        <SafeAreaView
          // The list scroll view insets itself under the glass header and tab bar.
          // Android NativeTabs already insets the whole tab at the bottom.
          edges={{ right: true, bottom: Platform.OS === "ios" }}
          style={{ paddingTop: headerHeight }}
        >
          {selected ? (
            // Keyed so switching threads starts a fresh screen: its stream refs, offline
            // snapshot and composer state all belong to one thread.
            <ThreadScreen
              key={`${selected.environmentId}/${selected.threadId}`}
              {...selected}
              embedded
            />
          ) : (
            <View style={styles.placeholder}>
              <Text style={{ color: colors.muted, fontSize: 17 }}>Select a thread</Text>
            </View>
          )}
        </SafeAreaView>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  layout: { flex: 1 },
  columns: { flexDirection: "row" },
  list: { width: 320, flex: 0, flexShrink: 0, borderRightWidth: StyleSheet.hairlineWidth },
  placeholder: { flex: 1, alignItems: "center", justifyContent: "center", padding: spacing.lg },
});
