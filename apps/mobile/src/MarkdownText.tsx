// Renders chat markdown natively with the same parser the desktop uses (remark + GFM), so
// headings, lists, tables, code and Mermaid diagrams read the same on both.
import type { PhrasingContent, RootContent, Table } from "mdast";
import { SymbolView } from "expo-symbols";
import { useMemo, type ReactNode } from "react";
import { Linking, Platform, ScrollView, StyleSheet, Text, View } from "react-native";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import { unified } from "unified";

import { spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";
import { CodeBlock } from "./CodeBlock.tsx";
import { MermaidDiagram } from "./MermaidDiagram.tsx";

const markdownParser = unified().use(remarkParse).use(remarkGfm).freeze();
const MONOSPACE = Platform.select({ ios: "Menlo", default: "monospace" });

type Colors = ReturnType<typeof useBrowserColors>;

/** Renders a message's markdown as native, selectable text and blocks. */
export function MarkdownText({ text }: { readonly text: string }) {
  const colors = useBrowserColors();
  const tree = useMemo(() => markdownParser.parse(text), [text]);
  return <View style={styles.root}>{renderBlocks(tree.children, colors, "root")}</View>;
}

function renderBlocks(nodes: readonly RootContent[], colors: Colors, keyPrefix: string) {
  return nodes.map((node, index) => renderBlock(node, colors, `${keyPrefix}.${index}`));
}

function renderBlock(node: RootContent, colors: Colors, key: string): ReactNode {
  switch (node.type) {
    case "paragraph":
      return (
        <Text key={key} selectable style={[styles.body, { color: colors.text }]}>
          {renderInline(node.children, colors, key)}
        </Text>
      );
    case "heading":
      return (
        <Text
          key={key}
          selectable
          accessibilityRole="header"
          style={[styles.heading, HEADING_SIZES[node.depth - 1], { color: colors.text }]}
        >
          {renderInline(node.children, colors, key)}
        </Text>
      );
    case "list":
      return (
        <View key={key} style={styles.list}>
          {node.children.map((item, index) => (
            <View key={`${key}.${index}`} style={styles.listItem}>
              {item.checked === true || item.checked === false ? (
                <SymbolView
                  name={item.checked ? "checkmark.square.fill" : "square"}
                  size={17}
                  tintColor={item.checked ? colors.online : colors.muted}
                  style={styles.taskBox}
                />
              ) : (
                <Text style={[styles.body, styles.marker, { color: colors.muted }]}>
                  {node.ordered ? `${(node.start ?? 1) + index}.` : "•"}
                </Text>
              )}
              <View style={styles.listBody}>
                {renderBlocks(item.children, colors, `${key}.${index}`)}
              </View>
            </View>
          ))}
        </View>
      );
    case "code":
      return node.lang?.toLowerCase() === "mermaid" ? (
        <MermaidDiagram key={key} source={node.value} />
      ) : (
        <CodeBlock key={key} code={node.value} language={node.lang ?? undefined} />
      );
    case "blockquote":
      return (
        <View key={key} style={[styles.quote, { borderColor: colors.line }]}>
          {renderBlocks(node.children, colors, key)}
        </View>
      );
    case "thematicBreak":
      return <View key={key} style={[styles.rule, { backgroundColor: colors.line }]} />;
    case "table":
      return <MarkdownTable key={key} table={node} colors={colors} tableKey={key} />;
    case "html":
      return (
        <Text key={key} selectable style={[styles.body, { color: colors.muted }]}>
          {node.value}
        </Text>
      );
    default:
      // Definitions and footnote bodies have no visible block of their own.
      return null;
  }
}

function renderInline(nodes: readonly PhrasingContent[], colors: Colors, key: string): ReactNode {
  return nodes.map((node, index) => {
    const childKey = `${key}.${index}`;
    switch (node.type) {
      case "text":
        return node.value;
      case "strong":
        return (
          <Text key={childKey} style={styles.strong}>
            {renderInline(node.children, colors, childKey)}
          </Text>
        );
      case "emphasis":
        return (
          <Text key={childKey} style={styles.emphasis}>
            {renderInline(node.children, colors, childKey)}
          </Text>
        );
      case "delete":
        return (
          <Text key={childKey} style={styles.strike}>
            {renderInline(node.children, colors, childKey)}
          </Text>
        );
      case "inlineCode":
        return (
          <Text
            key={childKey}
            style={[styles.inlineCode, { backgroundColor: colors.raised, color: colors.text }]}
          >
            {node.value}
          </Text>
        );
      case "break":
        return "\n";
      case "link":
        return (
          <Text
            key={childKey}
            accessibilityRole="link"
            style={{ color: colors.accent }}
            onPress={() => openLink(node.url)}
          >
            {renderInline(node.children, colors, childKey)}
          </Text>
        );
      case "image":
        return (
          <Text
            key={childKey}
            accessibilityRole="link"
            style={{ color: colors.accent }}
            onPress={() => openLink(node.url)}
          >
            {node.alt || "Image"}
          </Text>
        );
      case "html":
        return node.value;
      default:
        return "children" in node
          ? renderInline(node.children as PhrasingContent[], colors, childKey)
          : null;
    }
  });
}

/** Opens web links outside the app; local file links from agents have no meaning on the phone. */
function openLink(url: string) {
  if (/^https?:\/\//i.test(url) || /^mailto:/i.test(url)) void Linking.openURL(url).catch(() => {});
}

function MarkdownTable({
  table,
  colors,
  tableKey,
}: {
  readonly table: Table;
  readonly colors: Colors;
  readonly tableKey: string;
}) {
  return (
    <ScrollView horizontal showsHorizontalScrollIndicator={false}>
      <View style={[styles.table, { borderColor: colors.line }]}>
        {table.children.map((row, rowIndex) => (
          <View
            key={`${tableKey}.${rowIndex}`}
            style={[
              styles.tableRow,
              { borderColor: colors.line },
              rowIndex === 0 && { backgroundColor: withAlpha(colors.muted, 0.12) },
            ]}
          >
            {row.children.map((cell, cellIndex) => (
              <Text
                key={`${tableKey}.${rowIndex}.${cellIndex}`}
                selectable
                style={[
                  styles.tableCell,
                  { color: colors.text, borderColor: colors.line },
                  rowIndex === 0 && styles.strong,
                  { textAlign: table.align?.[cellIndex] ?? "left" },
                ]}
              >
                {renderInline(cell.children, colors, `${tableKey}.${rowIndex}.${cellIndex}`)}
              </Text>
            ))}
          </View>
        ))}
      </View>
    </ScrollView>
  );
}

const HEADING_SIZES = [
  { fontSize: 22, lineHeight: 28 },
  { fontSize: 20, lineHeight: 26 },
  { fontSize: 18, lineHeight: 24 },
  { fontSize: 17, lineHeight: 23 },
  { fontSize: 16, lineHeight: 22 },
  { fontSize: 15, lineHeight: 21 },
];

const styles = StyleSheet.create({
  root: { gap: spacing.md },
  body: { fontSize: 16, lineHeight: 23 },
  heading: { fontWeight: "700", marginTop: spacing.xs },
  strong: { fontWeight: "700" },
  emphasis: { fontStyle: "italic" },
  strike: { textDecorationLine: "line-through" },
  inlineCode: { fontFamily: MONOSPACE, fontSize: 14 },
  list: { gap: spacing.xs },
  listItem: { flexDirection: "row", gap: spacing.sm },
  marker: { minWidth: 18, textAlign: "right" },
  taskBox: { width: 18, height: 23 },
  listBody: { flex: 1, gap: spacing.xs },
  quote: { borderLeftWidth: 3, paddingLeft: spacing.md, gap: spacing.sm },
  rule: { height: StyleSheet.hairlineWidth, marginVertical: spacing.xs },
  table: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 10,
    overflow: "hidden",
  },
  tableRow: { flexDirection: "row", borderTopWidth: StyleSheet.hairlineWidth },
  tableCell: {
    minWidth: 90,
    maxWidth: 260,
    paddingHorizontal: spacing.sm,
    paddingVertical: 6,
    fontSize: 14,
    lineHeight: 20,
    borderLeftWidth: StyleSheet.hairlineWidth,
  },
});
