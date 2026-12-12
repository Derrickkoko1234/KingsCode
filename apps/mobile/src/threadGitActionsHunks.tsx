// Lists one changed file's hunks in the commit file picker so each can be staged on its own.
import { useEffect, useState } from "react";
import { Platform, ScrollView, StyleSheet, Text, View } from "react-native";

import { spacing, useBrowserColors } from "./browserRows.tsx";
import { readStageableHunks, type GitHunk } from "./gitHunks.ts";
import { ThreadActionButton } from "./threadActionButton.tsx";
import type { ThreadSession } from "./watchThread.ts";

// Bounds native text layout for long hunks and minified lines.
const MAX_PREVIEW_LINES = 80;
const MAX_PREVIEW_LINE_LENGTH = 300;

type Loaded = ReturnType<typeof readStageableHunks> | { readonly error: string };

/** Reads the file's diff when shown. Re-open it to read the file again. */
export function ThreadGitHunks({
  session,
  cwd,
  path,
  disabled,
  isStaged,
  onStage,
}: {
  readonly session: ThreadSession;
  readonly cwd: string;
  readonly path: string;
  readonly disabled: boolean;
  readonly isStaged: (hunk: GitHunk) => boolean;
  readonly onStage: (hunk: GitHunk) => void;
}) {
  const colors = useBrowserColors();
  const request = JSON.stringify([cwd, path]);
  const [loaded, setLoaded] = useState<{ readonly request: string; readonly value: Loaded }>();

  useEffect(() => {
    const controller = new AbortController();
    session.readWorkingTreeFileDiff(cwd, path, controller.signal).then(
      (result) => {
        if (controller.signal.aborted) return;
        setLoaded({ request, value: readStageableHunks(result.sources, path) });
      },
      (error: unknown) => {
        if (controller.signal.aborted) return;
        setLoaded({
          request,
          value: { error: error instanceof Error ? error.message : "Could not read the diff." },
        });
      },
    );
    return () => controller.abort();
  }, [session, cwd, path, request]);

  const value = loaded?.request === request ? loaded.value : undefined;
  if (!value) return <Text style={{ color: colors.muted }}>Loading hunks…</Text>;
  if ("error" in value || "reason" in value) {
    return (
      <Text
        accessibilityRole={"error" in value ? "alert" : undefined}
        style={{ color: colors.muted }}
      >
        {"error" in value ? value.error : value.reason}
      </Text>
    );
  }

  return (
    <View style={styles.hunks}>
      {value.hunks.map((hunk, index) => {
        const lines = hunk.text.replace(/\n$/u, "").split("\n");
        const hidden = lines.length - MAX_PREVIEW_LINES;
        const staged = isStaged(hunk);
        return (
          <View key={hunk.text} style={[styles.hunk, { backgroundColor: colors.background }]}>
            <ScrollView horizontal directionalLockEnabled nestedScrollEnabled>
              <View>
                {lines.slice(0, MAX_PREVIEW_LINES).map((line, lineIndex) => (
                  <Text
                    key={lineIndex}
                    numberOfLines={1}
                    style={[
                      styles.code,
                      {
                        color:
                          lineIndex === 0
                            ? colors.muted
                            : line.startsWith("+")
                              ? colors.online
                              : line.startsWith("-")
                                ? colors.danger
                                : colors.text,
                      },
                    ]}
                  >
                    {line.slice(0, MAX_PREVIEW_LINE_LENGTH)}
                  </Text>
                ))}
              </View>
            </ScrollView>
            {hidden > 0 && (
              <Text style={{ color: colors.muted }}>
                {hidden} more {hidden === 1 ? "line" : "lines"} not shown
              </Text>
            )}
            <ThreadActionButton
              label={staged ? "Staged" : "Stage hunk"}
              accessibilityLabel={`${staged ? "Staged" : "Stage"} hunk ${index + 1} of ${value.hunks.length}, ${hunk.additions} additions, ${hunk.deletions} deletions`}
              disabled={disabled || staged}
              onPress={() => onStage(hunk)}
            />
          </View>
        );
      })}
    </View>
  );
}

const styles = StyleSheet.create({
  hunks: { gap: spacing.sm },
  hunk: { gap: spacing.sm, padding: spacing.sm, borderRadius: 12, borderCurve: "continuous" },
  code: {
    fontFamily: Platform.select({ ios: "Menlo", default: "monospace" }),
    fontSize: 12,
    lineHeight: 18,
  },
});
