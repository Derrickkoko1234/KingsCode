// A native page sheet listing choices in grouped rounded cards, with optional search, like the
// context pickers in T3 Code's new-task screen. Used for machine, project, model, effort and branch.
import { SymbolView, type SFSymbol } from "expo-symbols";
import { useMemo, useState } from "react";
import { Modal, Pressable, SectionList, StyleSheet, Text, TextInput, View } from "react-native";

import { browserStyles, IconTile, spacing, useBrowserColors } from "./browserRows.tsx";
import { textInputShortcut } from "./keyboardShortcuts.ts";

export interface PickerOption {
  readonly id: string;
  readonly title: string;
  readonly subtitle?: string;
  readonly icon?: SFSymbol;
  readonly disabled?: boolean;
}

export interface PickerSection {
  readonly title?: string;
  readonly options: readonly PickerOption[];
}

/** Shows `sections` in a sheet; tapping an enabled row calls `onSelect` and closes the sheet. */
export function PickerSheet({
  title,
  sections,
  selectedId,
  searchPlaceholder,
  emptyMessage = "Nothing to choose from.",
  onSelect,
  onClose,
}: {
  readonly title: string;
  readonly sections: readonly PickerSection[];
  readonly selectedId?: string;
  /** Shows a search field that filters rows by title and subtitle. */
  readonly searchPlaceholder?: string;
  readonly emptyMessage?: string;
  readonly onSelect: (id: string) => void;
  readonly onClose: () => void;
}) {
  const colors = useBrowserColors();
  const [query, setQuery] = useState("");
  const visibleSections = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return sections
      .map((section) => ({
        title: section.title,
        data: needle
          ? section.options.filter((option) =>
              `${option.title} ${option.subtitle ?? ""}`.toLowerCase().includes(needle),
            )
          : [...section.options],
      }))
      .filter((section) => section.data.length > 0);
  }, [sections, query]);

  return (
    <Modal animationType="slide" presentationStyle="pageSheet" onRequestClose={onClose}>
      <View style={[styles.screen, { backgroundColor: colors.background }]}>
        <View style={styles.header}>
          <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
            {title}
          </Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Close"
            hitSlop={10}
            onPress={onClose}
            style={[styles.close, { backgroundColor: colors.raised }]}
          >
            <SymbolView name="xmark" size={13} weight="bold" tintColor={colors.muted} />
          </Pressable>
        </View>
        {searchPlaceholder && (
          <View style={[styles.search, { backgroundColor: colors.raised }]}>
            <SymbolView name="magnifyingglass" size={15} tintColor={colors.muted} />
            <TextInput
              accessibilityLabel={searchPlaceholder}
              autoCapitalize="none"
              autoCorrect={false}
              clearButtonMode="while-editing"
              placeholder={searchPlaceholder}
              placeholderTextColor={colors.muted}
              value={query}
              onChangeText={setQuery}
              onKeyPress={({ nativeEvent }) => {
                if (textInputShortcut(nativeEvent.key) === "dismiss") onClose();
              }}
              style={[styles.searchInput, { color: colors.text }]}
            />
          </View>
        )}
        <SectionList
          sections={visibleSections}
          keyExtractor={(option) => option.id}
          keyboardShouldPersistTaps="handled"
          keyboardDismissMode="on-drag"
          stickySectionHeadersEnabled={false}
          contentContainerStyle={browserStyles.content}
          renderSectionHeader={({ section }) =>
            section.title ? (
              <Text
                accessibilityRole="header"
                style={[browserStyles.heading, styles.sectionHeading, { color: colors.muted }]}
              >
                {section.title}
              </Text>
            ) : null
          }
          renderItem={({ item, index, section }) => {
            const isSelected = item.id === selectedId;
            const isFirst = index === 0;
            const isLast = index === section.data.length - 1;
            return (
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ selected: isSelected, disabled: item.disabled }}
                disabled={item.disabled}
                onPress={() => {
                  onSelect(item.id);
                  onClose();
                }}
                style={({ pressed }) => [
                  styles.row,
                  { backgroundColor: pressed ? colors.raised : colors.card },
                  isFirst && styles.firstRow,
                  isLast && styles.lastRow,
                  item.disabled && styles.disabled,
                ]}
              >
                {item.icon && <IconTile name={item.icon} color={colors.accent} />}
                <View
                  style={[
                    styles.rowBody,
                    !isLast && {
                      borderBottomColor: colors.line,
                      borderBottomWidth: StyleSheet.hairlineWidth,
                    },
                  ]}
                >
                  <View style={styles.rowText}>
                    <Text numberOfLines={1} style={[styles.rowTitle, { color: colors.text }]}>
                      {item.title}
                    </Text>
                    {item.subtitle ? (
                      <Text numberOfLines={2} style={[styles.rowSubtitle, { color: colors.muted }]}>
                        {item.subtitle}
                      </Text>
                    ) : null}
                  </View>
                  {isSelected && (
                    <SymbolView
                      name="checkmark"
                      size={15}
                      weight="semibold"
                      tintColor={colors.accent}
                      style={styles.check}
                    />
                  )}
                </View>
              </Pressable>
            );
          }}
          ListEmptyComponent={
            <Text style={[browserStyles.empty, { color: colors.muted }]}>
              {query.trim() ? "No matches." : emptyMessage}
            </Text>
          }
        />
      </View>
    </Modal>
  );
}

const ROW_RADIUS = 14;

const styles = StyleSheet.create({
  screen: { flex: 1 },
  header: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: spacing.lg,
    paddingTop: spacing.lg,
    paddingBottom: spacing.sm,
  },
  title: { flex: 1, fontSize: 20, fontWeight: "700" },
  close: {
    width: 30,
    height: 30,
    borderRadius: 15,
    alignItems: "center",
    justifyContent: "center",
  },
  search: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    marginHorizontal: spacing.lg,
    marginBottom: spacing.xs,
    paddingHorizontal: spacing.md,
    borderRadius: 12,
    borderCurve: "continuous",
  },
  searchInput: { flex: 1, minHeight: 40, fontSize: 16 },
  sectionHeading: { paddingTop: spacing.lg },
  row: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.md,
    paddingLeft: spacing.lg,
  },
  firstRow: {
    borderTopLeftRadius: ROW_RADIUS,
    borderTopRightRadius: ROW_RADIUS,
    borderCurve: "continuous",
  },
  lastRow: {
    borderBottomLeftRadius: ROW_RADIUS,
    borderBottomRightRadius: ROW_RADIUS,
    borderCurve: "continuous",
  },
  disabled: { opacity: 0.45 },
  rowBody: {
    flex: 1,
    minHeight: 50,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    paddingVertical: spacing.sm,
    paddingRight: spacing.lg,
  },
  rowText: { flex: 1, gap: 2 },
  rowTitle: { fontSize: 17 },
  rowSubtitle: { fontSize: 13, lineHeight: 18 },
  check: { width: 15, height: 15 },
});
