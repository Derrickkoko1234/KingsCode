import { Platform, ScrollView, StyleSheet, Text, View } from "react-native";

import { spacing, useBrowserColors } from "./browserRows.tsx";
import { SyntaxText } from "./syntaxText.tsx";

/** A scrollable monospace block with its language label, like the desktop's code fences. */
export function CodeBlock({
  code,
  language,
}: {
  readonly code: string;
  readonly language?: string;
}) {
  const colors = useBrowserColors();
  return (
    <View style={[styles.codeBlock, { backgroundColor: colors.card, borderColor: colors.line }]}>
      {language ? (
        <Text style={[styles.codeLanguage, { color: colors.muted }]}>{language}</Text>
      ) : null}
      <ScrollView horizontal showsHorizontalScrollIndicator={false}>
        <Text selectable style={[styles.code, { color: colors.text }]}>
          <SyntaxText text={code.replace(/\n$/, "")} hint={language ?? ""} isFence />
        </Text>
      </ScrollView>
    </View>
  );
}

const styles = StyleSheet.create({
  codeBlock: {
    borderRadius: 14,
    borderCurve: "continuous",
    borderWidth: StyleSheet.hairlineWidth,
    paddingVertical: spacing.md,
    paddingHorizontal: spacing.md,
    gap: spacing.xs,
  },
  codeLanguage: { fontSize: 12, fontWeight: "600" },
  code: {
    fontFamily: Platform.select({ ios: "Menlo", default: "monospace" }),
    fontSize: 13,
    lineHeight: 19,
  },
});
