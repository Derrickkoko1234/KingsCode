// Browses one workspace root over the paired machine's session.
import type { ProjectEntry, ProjectEntryKind } from "@t3tools/contracts";
import { useIsFocused } from "expo-router";
import { SymbolView } from "expo-symbols";
import { useEffect, useMemo, useState } from "react";
import {
  ActivityIndicator,
  FlatList,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";

import { browserStyles, ConnectionIndicator, spacing, useBrowserColors } from "./browserRows.tsx";
import {
  getRemoteFilePreview,
  isRemoteFilePath,
  readRemoteFilePage,
  sortRemoteDirectory,
} from "./remoteFiles.ts";
import { SyntaxText } from "./syntaxText.tsx";
import { ThreadActionButton } from "./threadActionButton.tsx";
import type { ConnectionSnapshot } from "./watchEnvironment.ts";

// The web project path search waits 120 ms and requests up to 200 entries.
const SEARCH_DEBOUNCE_MS = 120;
const SEARCH_RESULT_LIMIT = 200;

type FileResponse =
  | {
      readonly kind: "entries";
      readonly entries: readonly ProjectEntry[];
      readonly truncated: boolean;
    }
  | ReturnType<typeof getRemoteFilePreview>;

/** Shows a path within the selected worktree or project and aborts reads when it loses focus. */
export function RemoteFilesView({
  rootTitle,
  cwd,
  path,
  kind,
  connection,
  openEntry,
  goUp,
}: {
  readonly rootTitle: string;
  readonly cwd: string;
  readonly path: string;
  readonly kind: ProjectEntryKind;
  readonly connection: ConnectionSnapshot | undefined;
  readonly openEntry: (path: string, kind: ProjectEntryKind) => void;
  readonly goUp: () => void;
}) {
  const colors = useBrowserColors();
  const isFocused = useIsFocused();
  const session = connection?.threadSession;
  const isDirectory = kind === "directory";
  const [searchText, setSearchText] = useState("");
  const [version, setVersion] = useState(0);
  const query = isDirectory
    ? searchText
        .trim()
        .slice(0, 256)
        .replace(/[\uD800-\uDBFF]$/u, "")
    : "";
  const request = useMemo(
    () => ({ session, cwd, path, kind, query }),
    [session, cwd, path, kind, query],
  );
  const [settled, setSettled] = useState<{
    readonly request: typeof request;
    readonly version: number;
    readonly response: FileResponse;
  }>();

  useEffect(() => {
    const { session, cwd, path, kind, query } = request;
    if (!session || !isFocused) return;
    const controller = new AbortController();
    const { signal } = controller;

    const load = async () => {
      let response: FileResponse;
      try {
        if (kind === "file") {
          const data = await session.readFile({ cwd, relativePath: path }, signal);
          response = getRemoteFilePreview(path, { data });
        } else {
          const result = query
            ? await session.searchEntries({ cwd, query, limit: SEARCH_RESULT_LIMIT }, signal)
            : await session.listEntries({ cwd, directoryPath: path }, signal);
          const entries = query
            ? result.entries.filter(({ path }) => path !== "" && isRemoteFilePath(path))
            : sortRemoteDirectory(result.entries, path);
          response = { kind: "entries", entries, truncated: result.truncated };
        }
      } catch (error) {
        response = kind === "file" ? getRemoteFilePreview(path, { error }) : { kind: "error" };
      }
      if (!signal.aborted) setSettled({ request, version, response });
    };

    const timer = query ? setTimeout(() => void load(), SEARCH_DEBOUNCE_MS) : undefined;
    if (timer === undefined) void load();
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [isFocused, request, version]);

  const current = settled?.request === request ? settled : undefined;
  const response = current?.response;
  const listing = response?.kind === "entries" ? response : undefined;
  const isPending = current?.version !== version;
  const isOffline = !session;
  const refresh = () => setVersion((previous) => previous + 1);
  const errorMessage = query
    ? "Could not search files."
    : isDirectory
      ? "Could not load this folder."
      : "Could not read this file.";

  function renderStatus() {
    if (isOffline) {
      return (
        <View style={styles.status}>
          <ConnectionIndicator status={connection?.status} />
          <Text style={{ color: colors.muted }}>Connect to this machine to browse files.</Text>
        </View>
      );
    }
    if (isPending && !listing) {
      return (
        <ActivityIndicator
          style={browserStyles.empty}
          accessibilityLabel={
            query ? "Searching files" : isDirectory ? "Loading folder" : "Loading file"
          }
        />
      );
    }
    if (response?.kind === "error") {
      return (
        <View style={styles.status}>
          <Text accessibilityRole="alert" style={{ color: colors.text }}>
            {errorMessage}
          </Text>
          <ThreadActionButton
            label="Retry"
            accessibilityLabel={`Retry ${query ? "search" : isDirectory ? "folder" : "file"} load`}
            onPress={refresh}
          />
        </View>
      );
    }
    const message =
      response?.kind === "binary"
        ? "Binary file. Text preview unavailable."
        : response?.kind === "large"
          ? "This file is too large to preview."
          : response?.kind === "missing"
            ? "This file no longer exists."
            : query
              ? "No matching files or folders."
              : isDirectory
                ? "This folder is empty."
                : "This file is empty.";
    return <Text style={[browserStyles.empty, { color: colors.muted }]}>{message}</Text>;
  }

  return (
    <>
      <View style={styles.header}>
        <View style={styles.pathRow}>
          {path !== "" && (
            <ThreadActionButton
              label="Up"
              accessibilityLabel="Go to parent folder"
              disabled={isOffline}
              onPress={goUp}
            />
          )}
          <View style={styles.pathText}>
            <Text
              accessibilityRole="header"
              numberOfLines={1}
              style={[styles.title, { color: colors.text }]}
            >
              {rootTitle}
            </Text>
            {path !== "" && (
              <Text
                accessibilityLabel={path}
                numberOfLines={2}
                ellipsizeMode="middle"
                style={[styles.code, { color: colors.muted }]}
              >
                {path}
              </Text>
            )}
          </View>
        </View>
        {isDirectory && (
          <View style={[styles.search, { backgroundColor: colors.raised }]}>
            <SymbolView
              name={{ ios: "magnifyingglass", android: "search" }}
              size={16}
              tintColor={colors.muted}
            />
            <TextInput
              accessibilityRole="search"
              accessibilityLabel={`Search files in ${rootTitle}`}
              accessibilityState={{ disabled: isOffline }}
              autoCapitalize="none"
              autoCorrect={false}
              clearButtonMode="while-editing"
              editable={!isOffline}
              onChangeText={setSearchText}
              placeholder="Search files and folders"
              placeholderTextColor={colors.muted}
              returnKeyType="search"
              style={[styles.input, { color: colors.text }]}
              value={searchText}
            />
          </View>
        )}
      </View>
      {isDirectory ? (
        <FlatList
          style={browserStyles.screen}
          contentContainerStyle={browserStyles.content}
          automaticallyAdjustKeyboardInsets
          keyboardDismissMode="on-drag"
          keyboardShouldPersistTaps="handled"
          data={isOffline ? undefined : listing?.entries}
          keyExtractor={(entry) => entry.path}
          ListEmptyComponent={renderStatus()}
          ListFooterComponent={
            listing?.truncated ? (
              <Text style={[browserStyles.empty, { color: colors.muted }]}>
                {query
                  ? "More matches exist. Narrow your search to see them."
                  : "This folder has more entries than can be shown. Search to find a specific file."}
              </Text>
            ) : undefined
          }
          onRefresh={isOffline ? undefined : refresh}
          refreshing={!isOffline && !!current && isPending}
          renderItem={({ item, index }) => {
            const name = item.path.slice(item.path.lastIndexOf("/") + 1);
            const isFolder = item.kind === "directory";
            return (
              <Pressable
                accessibilityRole="link"
                accessibilityLabel={`${query ? item.path : name}, ${isFolder ? "folder" : "file"}${item.ignored ? ", ignored" : ""}`}
                accessibilityState={{ disabled: isOffline }}
                disabled={isOffline}
                onPress={() => openEntry(item.path, item.kind)}
                style={({ pressed }) => [
                  styles.entry,
                  { backgroundColor: pressed ? colors.raised : colors.card },
                  index === 0 && styles.first,
                  index + 1 === listing?.entries.length && styles.last,
                ]}
              >
                <SymbolView
                  name={
                    isFolder
                      ? { ios: "folder.fill", android: "folder" }
                      : { ios: "doc.text", android: "description" }
                  }
                  size={22}
                  tintColor={item.ignored || !isFolder ? colors.muted : colors.accent}
                />
                <View style={styles.pathText}>
                  <Text
                    numberOfLines={1}
                    ellipsizeMode="middle"
                    style={[styles.entryName, { color: item.ignored ? colors.muted : colors.text }]}
                  >
                    {name}
                  </Text>
                  {(item.ignored || (query !== "" && item.path !== name)) && (
                    <Text numberOfLines={1} ellipsizeMode="middle" style={{ color: colors.muted }}>
                      {item.ignored ? "Ignored" : ""}
                      {query && item.path !== name
                        ? `${item.ignored ? " · " : ""}${item.path.slice(0, item.path.lastIndexOf("/"))}`
                        : ""}
                    </Text>
                  )}
                </View>
                <SymbolView
                  name={{ ios: "chevron.right", android: "chevron_right" }}
                  size={13}
                  weight="semibold"
                  tintColor={colors.muted}
                />
              </Pressable>
            );
          }}
        />
      ) : !isOffline && !isPending && response?.kind === "text" && response.contents ? (
        <>
          {response.truncated && (
            <Text
              style={[
                styles.previewNotice,
                { backgroundColor: colors.raised, color: colors.muted },
              ]}
            >
              Partial preview · Only the beginning of this file is available.
            </Text>
          )}
          <FileTextView key={path} path={path} contents={response.contents} />
        </>
      ) : (
        <View style={browserStyles.content}>{renderStatus()}</View>
      )}
    </>
  );
}

function FileTextView({ contents, path }: { readonly contents: string; readonly path: string }) {
  const colors = useBrowserColors();
  const [pages, setPages] = useState<readonly ReturnType<typeof readRemoteFilePage>["next"][]>([
    undefined,
  ]);
  const cursor = pages.at(-1);
  const { rows, next } = useMemo(() => readRemoteFilePage(contents, cursor), [contents, cursor]);

  return (
    <>
      <FlatList
        key={cursor?.offset ?? 0}
        style={[browserStyles.screen, { backgroundColor: colors.card }]}
        contentContainerStyle={styles.textPage}
        data={rows}
        maxToRenderPerBatch={12}
        windowSize={5}
        keyExtractor={(row) => String(row.offset)}
        renderItem={({ item }) => (
          <View style={styles.codeRow}>
            <Text
              style={[
                styles.code,
                styles.lineNumber,
                { color: colors.muted, borderColor: colors.line },
              ]}
            >
              {item.isContinuation ? "↳" : item.lineNumber}
            </Text>
            <Text selectable style={[styles.code, styles.lineText, { color: colors.text }]}>
              <SyntaxText text={item.text} hint={path} />
            </Text>
          </View>
        )}
      />
      {(pages.length > 1 || next !== undefined) && (
        <View style={[styles.pageControls, { borderColor: colors.line }]}>
          <ThreadActionButton
            label="Previous lines"
            disabled={pages.length === 1}
            onPress={() => setPages(pages.slice(0, -1))}
          />
          <Text style={{ color: colors.muted }}>Page {pages.length}</Text>
          <ThreadActionButton
            label="Next lines"
            disabled={next === undefined}
            onPress={() => setPages([...pages, next])}
          />
        </View>
      )}
    </>
  );
}

const styles = StyleSheet.create({
  header: {
    paddingHorizontal: 16,
    paddingVertical: 12,
    gap: 10,
  },
  pathRow: { flexDirection: "row", alignItems: "center", gap: 12 },
  pathText: { flex: 1, gap: 3 },
  title: { fontSize: 20, fontWeight: "700" },
  search: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    borderRadius: 12,
    paddingHorizontal: spacing.md,
  },
  input: { flex: 1, minHeight: 44, fontSize: 16 },
  first: { borderTopLeftRadius: 16, borderTopRightRadius: 16 },
  last: { borderBottomLeftRadius: 16, borderBottomRightRadius: 16 },
  entry: {
    borderCurve: "continuous",
    paddingHorizontal: spacing.lg,
    minHeight: 52,
    paddingVertical: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
  },
  entryName: { fontSize: 16, fontWeight: "600" },
  status: { alignItems: "flex-start", gap: 10, paddingVertical: 24 },
  previewNotice: { paddingHorizontal: 16, paddingVertical: 8, fontSize: 13 },
  textPage: { paddingHorizontal: 12, paddingVertical: 8 },
  codeRow: { flexDirection: "row", gap: 12, minHeight: 19 },
  code: {
    fontFamily: Platform.select({ ios: "Menlo", default: "monospace" }),
    fontSize: 12,
    lineHeight: 19,
  },
  lineNumber: {
    minWidth: 44,
    paddingRight: spacing.sm,
    borderRightWidth: StyleSheet.hairlineWidth,
    textAlign: "right",
  },
  lineText: { flex: 1 },
  pageControls: {
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
    paddingHorizontal: 16,
    paddingVertical: 8,
    borderTopWidth: StyleSheet.hairlineWidth,
  },
});
