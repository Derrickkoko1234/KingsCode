import { BottomSheetFlatList, BottomSheetTextInput } from "@gorhom/bottom-sheet";
import type { VcsRef } from "@t3tools/contracts";
import { sanitizeNewRefName } from "@t3tools/shared/git";
import { SymbolView } from "expo-symbols";
import { useEffect, useState } from "react";
import { ActivityIndicator, Pressable, StyleSheet, Text, View } from "react-native";

import { AppBottomSheet } from "./AppBottomSheet.tsx";
import { spacing, useBrowserColors } from "./browserRows.tsx";
import { textInputShortcut } from "./keyboardShortcuts.ts";
import { ThreadActionButton } from "./threadActionButton.tsx";
import { newBranchName } from "./threadGitActions.ts";
import type { ThreadSession } from "./watchThread.ts";

interface BranchSheetProps {
  readonly session: ThreadSession;
  readonly cwd: string;
  readonly branch: string | null;
  readonly disabled: boolean;
  readonly onClose: () => void;
  readonly onSwitch: (ref: VcsRef) => void;
  readonly onCreate: (name: string) => void;
  readonly switchBlockedReason: (ref: VcsRef) => string | undefined;
}

/** Searches refs on the connected machine and keeps the branch results in a native sheet. */
export function ThreadBranchSheet(props: BranchSheetProps) {
  const { branch, disabled, onClose } = props;
  const colors = useBrowserColors();
  const [query, setQuery] = useState("");
  const search = sanitizeNewRefName(query);
  return (
    <AppBottomSheet size="expandable" onClose={onClose}>
      <View style={styles.screen}>
        <View style={styles.heading}>
          <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
            Branches
          </Text>
          <ThreadActionButton label="Close" onPress={onClose} />
        </View>
        <Text style={{ color: colors.muted }}>Current branch · {branch ?? "Detached HEAD"}</Text>
        <View style={[styles.search, { backgroundColor: colors.raised }]}>
          <SymbolView
            name={{ ios: "magnifyingglass", android: "search" }}
            size={16}
            tintColor={colors.muted}
          />
          <BottomSheetTextInput
            accessibilityLabel="Search branches or enter a new branch name"
            autoCapitalize="none"
            autoCorrect={false}
            editable={!disabled}
            maxLength={256}
            onChangeText={setQuery}
            onKeyPress={({ nativeEvent }) => {
              if (textInputShortcut(nativeEvent.key) === "dismiss") onClose();
            }}
            placeholder="Search or enter a new branch name"
            placeholderTextColor={colors.muted}
            clearButtonMode="while-editing"
            style={[styles.input, { color: colors.text }]}
            value={query}
          />
        </View>
        <BranchResults key={search} {...props} search={search} />
      </View>
    </AppBottomSheet>
  );
}

function BranchResults({
  session,
  cwd,
  branch,
  disabled,
  onSwitch,
  onCreate,
  switchBlockedReason,
  search,
}: BranchSheetProps & { readonly search: string }) {
  const colors = useBrowserColors();
  const [cursor, setCursor] = useState<number>();
  const [retryCount, setRetryCount] = useState(0);
  const [result, setResult] = useState<{
    readonly cursor: number | undefined;
    readonly retryCount: number;
    readonly refs: readonly VcsRef[];
    readonly nextCursor: number | null;
    readonly error?: string;
  }>();
  useEffect(() => {
    let active = true;
    const timer = setTimeout(
      () => {
        void session.listRefs({ cwd, limit: 50, ...(search && { query: search }), cursor }).then(
          (page) => {
            if (!active) return;
            setResult((previous) => {
              const refs = new Map((previous?.refs ?? []).map((ref) => [ref.name, ref]));
              for (const ref of page.refs) refs.set(ref.name, ref);
              return { cursor, retryCount, refs: [...refs.values()], nextCursor: page.nextCursor };
            });
          },
          (error: unknown) => {
            if (!active) return;
            setResult((previous) => ({
              cursor,
              retryCount,
              refs: previous?.refs ?? [],
              nextCursor: null,
              error: error instanceof Error ? error.message : "Could not load branches.",
            }));
          },
        );
      },
      search && cursor === undefined ? 250 : 0,
    );
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [session, cwd, search, cursor, retryCount]);

  const pending = !result || result.cursor !== cursor || result.retryCount !== retryCount;
  const createName =
    result && !pending && !result.error ? newBranchName(search, result.refs) : null;
  const nextCursor = result?.nextCursor ?? null;
  return (
    <BottomSheetFlatList<VcsRef>
      data={result?.refs}
      keyExtractor={(ref) => ref.name}
      keyboardShouldPersistTaps="handled"
      renderItem={({ item }) => {
        const current = !item.isRemote && item.name === branch;
        const blocked = switchBlockedReason(item);
        const detail = current
          ? "Current branch"
          : (blocked ?? (item.isRemote ? "Remote ref" : undefined));
        const isDisabled = disabled || current || blocked !== undefined;
        return (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={item.name}
            accessibilityHint={detail}
            accessibilityState={{ disabled: isDisabled, selected: current }}
            disabled={isDisabled}
            onPress={() => onSwitch(item)}
            style={({ pressed }) => [
              styles.branch,
              {
                backgroundColor: pressed ? colors.raised : colors.card,
                opacity: isDisabled && !current ? 0.55 : 1,
              },
            ]}
          >
            <View style={styles.description}>
              <Text style={[styles.name, { color: colors.text }]}>{item.name}</Text>
              {detail && <Text style={{ color: colors.muted }}>{detail}</Text>}
            </View>
            {current && (
              <SymbolView
                name={{ ios: "checkmark", android: "check" }}
                size={16}
                weight="semibold"
                tintColor={colors.accent}
              />
            )}
          </Pressable>
        );
      }}
      ListFooterComponent={
        <View style={styles.row}>
          {pending ? (
            <ActivityIndicator accessibilityLabel="Loading branches" />
          ) : result?.error ? (
            <>
              <Text accessibilityRole="alert" style={{ color: colors.action }}>
                {result.error}
              </Text>
              <ThreadActionButton
                label="Retry branches"
                disabled={disabled}
                onPress={() => setRetryCount((count) => count + 1)}
              />
            </>
          ) : (
            <>
              {result?.refs.length === 0 && (
                <Text style={{ color: colors.muted }}>No matching branches.</Text>
              )}
              {nextCursor !== null && nextCursor !== cursor && (
                <ThreadActionButton
                  label="Load more branches"
                  disabled={disabled}
                  onPress={() => setCursor(nextCursor)}
                />
              )}
              {createName && (
                <ThreadActionButton
                  label={`Create and switch to ${createName}`}
                  disabled={disabled}
                  onPress={() => onCreate(createName)}
                />
              )}
            </>
          )}
        </View>
      }
    />
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1, paddingHorizontal: spacing.lg, gap: spacing.md },
  heading: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    paddingTop: 12,
    gap: 8,
  },
  title: { fontSize: 21, fontWeight: "700" },
  search: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    borderRadius: 12,
    paddingHorizontal: spacing.md,
  },
  input: { flex: 1, minHeight: 44, fontSize: 16 },
  branch: {
    minHeight: 50,
    paddingHorizontal: spacing.lg,
    paddingVertical: spacing.sm,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    borderRadius: 14,
    marginBottom: spacing.xs,
  },
  description: { flex: 1, gap: 2 },
  name: { fontSize: 17 },
  row: { paddingVertical: 4, gap: 8 },
});
