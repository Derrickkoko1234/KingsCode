// Keeps only visible file cards and one page of the expanded patch mounted.
import { SymbolView } from "expo-symbols";
import { useMemo, useState, type ReactElement } from "react";
import {
  FlatList,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  useColorScheme,
  View,
} from "react-native";

import { browserStyles, spacing, useBrowserColors } from "./browserRows.tsx";
import { SyntaxText } from "./syntaxText.tsx";
import { ThreadActionButton } from "./threadActionButton.tsx";
import { readDiffPage, type ChangedFile } from "./threadChanges.ts";

/** Shows the file list with at most one inline diff open. */
export function ThreadChangesList({
  files,
  header,
  refreshing,
  onRefresh,
}: {
  readonly files: readonly ChangedFile[] | undefined;
  readonly header: ReactElement;
  readonly refreshing?: boolean;
  readonly onRefresh?: () => void;
}) {
  const colors = useBrowserColors();
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  return (
    <FlatList
      style={browserStyles.screen}
      contentContainerStyle={browserStyles.content}
      data={files}
      automaticallyAdjustKeyboardInsets
      keyboardShouldPersistTaps="handled"
      refreshing={refreshing}
      onRefresh={onRefresh}
      ListHeaderComponent={header}
      keyExtractor={(file) => file.key}
      renderItem={({ item }) => {
        const expanded = item.key === expandedKey;
        return (
          <View style={[styles.file, { backgroundColor: colors.card }]}>
            <Pressable
              accessibilityRole="button"
              accessibilityState={{ expanded }}
              accessibilityLabel={`${item.path}, ${item.kind}${item.previousPath ? ` from ${item.previousPath}` : ""}, ${item.additions} additions, ${item.deletions} deletions`}
              onPress={() => setExpandedKey(expanded ? null : item.key)}
              style={({ pressed }) => [
                styles.fileButton,
                pressed && { backgroundColor: colors.raised },
              ]}
            >
              <View style={styles.fileDescription}>
                <Text style={[styles.path, { color: colors.text }]}>{item.path}</Text>
                <View style={styles.metadata}>
                  <Text style={[styles.kind, { color: colors.muted }]}>
                    {item.kind}
                    {item.previousPath ? ` from ${item.previousPath}` : ""}
                  </Text>
                  <DiffCounts additions={item.additions} deletions={item.deletions} />
                </View>
              </View>
              <SymbolView
                name={
                  expanded
                    ? { ios: "chevron.down", android: "expand_more" }
                    : { ios: "chevron.right", android: "chevron_right" }
                }
                size={13}
                weight="semibold"
                tintColor={colors.muted}
              />
            </Pressable>
            {expanded && <FileDiff path={item.path} patch={item.patch} />}
          </View>
        );
      }}
    />
  );
}

/** Keeps Git totals and individual file counts aligned and readable without color. */
export function DiffCounts({ additions, deletions }: Pick<ChangedFile, "additions" | "deletions">) {
  const colors = useBrowserColors();
  return (
    <Text
      accessibilityLabel={`${additions} additions, ${deletions} deletions`}
      style={styles.counts}
    >
      <Text style={{ color: colors.online }}>+{additions}</Text>
      {"  "}
      <Text style={{ color: colors.danger }}>−{deletions}</Text>
    </Text>
  );
}

function FileDiff({ patch, path }: Pick<ChangedFile, "patch" | "path">) {
  const colors = useBrowserColors();
  const isDark = useColorScheme() === "dark";
  const palette = {
    added: isDark
      ? { color: "#a6e8bb", backgroundColor: "#173828" }
      : { color: "#155d36", backgroundColor: "#e5f7ec" },
    removed: isDark
      ? { color: "#ffc2c2", backgroundColor: "#462529" }
      : { color: "#92232b", backgroundColor: "#ffebed" },
    context: { color: colors.text, backgroundColor: colors.card },
    header: { color: colors.muted, backgroundColor: colors.background },
  };
  const [pagination, setPagination] = useState<{
    readonly patch: string;
    readonly pages: readonly ReturnType<typeof readDiffPage>["next"][];
  }>({ patch, pages: [undefined] });
  const pages = pagination.patch === patch ? pagination.pages : [undefined];
  if (pagination.patch !== patch) setPagination({ patch, pages });
  const cursor = pages.at(-1);
  const { rows, next } = useMemo(() => readDiffPage(patch, cursor), [patch, cursor]);
  if (rows.length === 0) {
    return <Text style={[styles.noPatch, { color: colors.muted }]}>No patch text available.</Text>;
  }

  return (
    <View style={styles.diff}>
      <ScrollView
        horizontal
        directionalLockEnabled
        nestedScrollEnabled
        style={{ borderTopWidth: StyleSheet.hairlineWidth, borderColor: colors.line }}
        contentContainerStyle={styles.diffContent}
      >
        {rows.map((row) => {
          const oldLine = (row.oldLine?.toString() ?? "").padStart(6);
          const newLine = (row.newLine?.toString() ?? "").padStart(6);
          return (
            <Text key={row.offset} style={[styles.code, palette[row.kind]]} numberOfLines={1}>
              {`${oldLine} ${newLine} ${row.isContinuation ? "↪" : " "} `}
              {row.kind === "header" || row.isContinuation ? (
                row.text
              ) : (
                <>
                  {row.text[0]}
                  <SyntaxText text={row.text.slice(1)} hint={path} />
                </>
              )}
            </Text>
          );
        })}
      </ScrollView>
      {(pages.length > 1 || next !== undefined) && (
        <View style={styles.pageControls}>
          <ThreadActionButton
            label="Previous lines"
            disabled={pages.length === 1}
            onPress={() => setPagination({ patch, pages: pages.slice(0, -1) })}
          />
          <Text style={{ color: colors.muted }}>Page {pages.length}</Text>
          <ThreadActionButton
            label="Next lines"
            disabled={next === undefined}
            onPress={() => setPagination({ patch, pages: [...pages, next] })}
          />
        </View>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  file: {
    marginBottom: spacing.sm,
    borderRadius: 18,
    borderCurve: "continuous",
    overflow: "hidden",
  },
  fileButton: {
    paddingVertical: spacing.md,
    paddingHorizontal: spacing.lg,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.md,
  },
  fileDescription: { gap: spacing.xs, flex: 1 },
  path: { fontSize: 16, fontWeight: "600" },
  metadata: { flexDirection: "row", flexWrap: "wrap", gap: spacing.sm, alignItems: "center" },
  kind: { fontSize: 14 },
  counts: { fontSize: 14, fontWeight: "600", fontVariant: ["tabular-nums"] },
  diff: { gap: spacing.sm, paddingBottom: spacing.sm },
  diffContent: { flexDirection: "column", flexGrow: 1, paddingVertical: 6 },
  code: {
    fontFamily: Platform.select({ ios: "Menlo", default: "monospace" }),
    fontSize: 12,
    paddingHorizontal: 8,
    lineHeight: 19,
  },
  pageControls: {
    paddingHorizontal: spacing.md,
    flexDirection: "row",
    alignItems: "center",
    flexWrap: "wrap",
    gap: 8,
  },
  noPatch: { paddingHorizontal: spacing.lg, paddingBottom: spacing.md },
});
