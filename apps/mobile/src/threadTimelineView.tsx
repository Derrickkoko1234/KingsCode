// Renders the chronological timeline and keeps scroll position during live updates and paging.
// Layout follows T3 Code's mobile feed: user messages in right-aligned bubbles, assistant replies
// as full-width markdown, and tool calls as quiet one-line rows that expand to their output.
import {
  deriveUsageLimitNoticeRows,
  withoutUsageLimitNoticeRows,
} from "@t3tools/client-runtime/state/thread-execution";
import { turnItemOutputText } from "@t3tools/client-runtime/work-log/item-detail";
import type {
  OrchestrationV2GetTurnItemInput,
  OrchestrationV2GetTurnItemResult,
  OrchestrationV2ProjectedTurnItem,
  RunId,
  ThreadId,
  EnvironmentId,
  PeerLinkName,
} from "@t3tools/contracts";
import { threadLinkRefs } from "@t3tools/shared/threadLinks";
import { useRouter } from "expo-router";
import { SymbolView, type SFSymbol } from "expo-symbols";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ActivityIndicator,
  FlatList,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
} from "react-native";

import { browserStyles, spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";
import { HtmlRenderView } from "./HtmlRenderView.tsx";
import { MarkdownText } from "./MarkdownText.tsx";
import type { MessageControls, RewindTarget } from "./threadControls.ts";
import { ThreadResponseCard } from "./threadResponseCard.tsx";
import {
  buildTimelineRows,
  expandTimelineRows,
  getToolGroupStatus,
  isNearTimelineBottom,
  type TimelineRow,
  type ToolRow,
} from "./threadTimeline.ts";
import type { ThreadSession, ThreadView } from "./watchThread.ts";

type LoadTurnItem = (
  input: OrchestrationV2GetTurnItemInput,
  signal: AbortSignal,
) => Promise<OrchestrationV2GetTurnItemResult>;

type PeerReferences = {
  readonly viaEnvironmentId: EnvironmentId;
  readonly links: readonly PeerLinkName[];
};

/** Rewind and fork actions for message rows, keyed by row key. */
export type MessageActions = {
  readonly controls: ReadonlyMap<string, MessageControls>;
  readonly isBusy: boolean;
  readonly rewind: (target: RewindTarget) => void;
  readonly fork: (runId: RunId) => void;
};

const MONOSPACE = Platform.select({ ios: "Menlo", default: "monospace" });
const OUTPUT_PREVIEW_CHARACTERS = 4_000;

const TOOL_ICONS: Record<ToolRow["type"], SFSymbol> = {
  command_execution: "terminal",
  dynamic_tool: "wrench.and.screwdriver",
  file_change: "pencil",
  file_search: "magnifyingglass",
  web_search: "globe",
};

/** Shows a thread's loaded rows and requests an older page as the reader approaches the top. */
export function ThreadTimeline({
  view,
  offlineItems,
  threadId,
  session,
  loadEarlier,
  openChanges,
  readOnly = false,
  loadTurnItem,
  childResponses,
  peerReferences,
  showUsageLimitNotice = false,
  messageActions,
}: {
  readonly view: ThreadView;
  readonly offlineItems?: readonly OrchestrationV2ProjectedTurnItem[];
  readonly threadId: ThreadId;
  readonly session: ThreadSession | undefined;
  readonly loadEarlier?: () => void;
  readonly openChanges?: (runId: RunId) => void;
  readonly readOnly?: boolean;
  readonly loadTurnItem?: LoadTurnItem;
  readonly childResponses?: ReactNode;
  readonly peerReferences?: PeerReferences;
  readonly showUsageLimitNotice?: boolean;
  readonly messageActions?: MessageActions;
}) {
  const colors = useBrowserColors();
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const list = useRef<FlatList<TimelineRow>>(null);
  const followsBottom = useRef(true);
  const isScrolling = useRef(false);
  const { projection, historyCursor } = view.stream;
  const groups = useMemo(() => {
    if (projection) {
      const visibleTurnItems = showUsageLimitNotice
        ? withoutUsageLimitNoticeRows(
            projection.visibleTurnItems,
            deriveUsageLimitNoticeRows(projection),
          )
        : projection.visibleTurnItems;
      return buildTimelineRows({ ...projection, visibleTurnItems });
    }
    if (!offlineItems) return [];
    return buildTimelineRows({
      thread: { id: threadId },
      visibleTurnItems: offlineItems,
      runs: [],
      checkpoints: [],
      checkpointScopes: [],
      messages: [],
      runtimeRequests: [],
      turnItems: [],
    });
  }, [projection, offlineItems, threadId, showUsageLimitNotice]);
  const responseRows = useMemo(() => groups.filter((row) => row.kind === "response"), [groups]);
  const rows = useMemo(
    () =>
      expandTimelineRows(
        groups.filter((row) => row.kind !== "response" && (row.kind !== "changes" || openChanges)),
        expanded,
      ),
    [groups, expanded, openChanges],
  );

  function toggle(key: string) {
    setExpanded((current) => {
      const next = new Set(current);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  }

  function followOutput() {
    if (followsBottom.current && !isScrolling.current) {
      list.current?.getNativeScrollRef()?.scrollToEnd({ animated: false });
    }
  }

  function trackScroll({ nativeEvent }: NativeSyntheticEvent<NativeScrollEvent>) {
    if (!isScrolling.current) return;
    const { contentOffset, contentSize, layoutMeasurement } = nativeEvent;
    followsBottom.current = isNearTimelineBottom(
      contentOffset.y,
      layoutMeasurement.height,
      contentSize.height,
    );
    if (
      contentOffset.y <= 48 &&
      !followsBottom.current &&
      loadEarlier &&
      historyCursor !== null &&
      view.historyStatus === "idle"
    ) {
      loadEarlier();
    }
  }

  function endScroll(event: NativeSyntheticEvent<NativeScrollEvent>) {
    trackScroll(event);
    isScrolling.current = false;
  }

  function renderRow(row: TimelineRow) {
    switch (row.kind) {
      case "message": {
        const { item } = row;
        const controls = messageActions?.controls.get(row.key);
        const rewind = controls?.rewind;
        const forkRunId = controls?.forkRunId;
        if (item.type === "user_message") {
          return (
            <View style={styles.userRow}>
              <View style={[styles.userBubble, { backgroundColor: colors.card }]}>
                <MarkdownText text={item.text} />
                {item.attachments?.map(({ id, name }) => (
                  <View key={id} style={styles.attachment}>
                    <SymbolView name="paperclip" size={13} tintColor={colors.muted} />
                    <Text
                      numberOfLines={1}
                      style={[styles.attachmentName, { color: colors.muted }]}
                    >
                      {name}
                    </Text>
                  </View>
                ))}
              </View>
              {messageActions && rewind && (
                <MessageAction
                  icon="arrow.uturn.backward"
                  label="Rewind"
                  accessibilityLabel="Rewind to this message"
                  align="end"
                  disabled={messageActions.isBusy}
                  onPress={() => messageActions.rewind(rewind)}
                />
              )}
            </View>
          );
        }
        return (
          <View style={styles.assistant}>
            <MarkdownText text={item.text} />
            {item.streaming && (
              <ActivityIndicator
                size="small"
                accessibilityLabel="Assistant is writing"
                style={styles.streaming}
              />
            )}
            {peerReferences && <PeerReferenceLinks text={item.text} peers={peerReferences} />}
            {messageActions && forkRunId && (
              <MessageAction
                icon="arrow.triangle.branch"
                label="Fork"
                accessibilityLabel="Fork a new thread from this reply"
                align="start"
                disabled={messageActions.isBusy}
                onPress={() => messageActions.fork(forkRunId)}
              />
            )}
          </View>
        );
      }
      case "sentMessage":
        return (
          <View style={styles.assistant}>
            <MarkdownText text={row.text} />
          </View>
        );
      case "htmlRender":
        return <HtmlRenderView reference={row.reference} session={session} />;
      case "plan":
        return (
          <View style={[styles.card, { backgroundColor: colors.card }]}>
            <View style={styles.cardHeader}>
              <SymbolView name="list.bullet.clipboard" size={15} tintColor={colors.accent} />
              <Text style={[styles.cardTitle, { color: colors.text }]}>Plan</Text>
              {row.streaming && <ActivityIndicator size="small" />}
            </View>
            <MarkdownText text={row.markdown} />
          </View>
        );
      case "todo":
        return (
          <TodoRow row={row} expanded={expanded.has(row.key)} toggle={() => toggle(row.key)} />
        );
      case "notice":
        return <NoticeRow text={row.text} tone={row.tone} />;
      case "response":
        return null;
      case "changes": {
        const text = `${row.count} ${row.count === 1 ? "file" : "files"} changed`;
        return (
          <WorkRow
            icon="plus.forwardslash.minus"
            iconColor={colors.accent}
            title={text}
            titleColor={colors.accent}
            accessibilityRole="link"
            accessibilityHint="Opens the changes for this turn"
            onPress={() => openChanges?.(row.runId)}
            trailing={<Chevron expanded={false} />}
          />
        );
      }
      case "tool":
        return (
          <View style={styles.nestedTool}>
            <ToolCard
              tool={row}
              expanded={expanded.has(row.key)}
              toggle={() => toggle(row.key)}
              loadTurnItem={loadTurnItem}
              peerReferences={peerReferences}
            />
          </View>
        );
      case "toolGroup": {
        const latest = row.tools.at(-1);
        if (!latest) return null;
        const tool =
          row.tools.length === 1
            ? latest
            : {
                ...latest,
                title: `${row.tools.length} tool calls`,
                summary: latest.summary || latest.title,
                status: getToolGroupStatus(row.tools),
                output: undefined,
                detail: undefined,
                referenceText: undefined,
              };
        return (
          <ToolCard
            tool={tool}
            expanded={expanded.has(row.key)}
            toggle={() => toggle(row.key)}
            loadTurnItem={loadTurnItem}
            peerReferences={peerReferences}
          />
        );
      }
    }
  }

  return (
    <FlatList
      ref={list}
      data={rows}
      keyExtractor={(row) => row.key}
      renderItem={({ item }) => renderRow(item)}
      extraData={messageActions}
      contentContainerStyle={[browserStyles.content, styles.listContent]}
      maintainVisibleContentPosition={{ minIndexForVisible: 1 }}
      keyboardShouldPersistTaps="handled"
      keyboardDismissMode="interactive"
      scrollEventThrottle={16}
      onLayout={followOutput}
      onContentSizeChange={followOutput}
      onScroll={trackScroll}
      onScrollBeginDrag={() => {
        isScrolling.current = true;
      }}
      onScrollEndDrag={endScroll}
      onMomentumScrollBegin={() => {
        isScrolling.current = true;
      }}
      onMomentumScrollEnd={endScroll}
      ListHeaderComponent={
        loadEarlier && view.historyStatus === "loading" ? (
          <ActivityIndicator style={styles.history} accessibilityLabel="Loading earlier activity" />
        ) : historyCursor !== null && loadEarlier ? (
          <Pressable accessibilityRole="button" onPress={loadEarlier} style={styles.history}>
            <Text style={[styles.historyLabel, { color: colors.accent }]}>
              {view.historyStatus === "error"
                ? "Retry loading earlier activity"
                : "Load earlier activity"}
            </Text>
          </Pressable>
        ) : undefined
      }
      ListFooterComponent={
        responseRows.length > 0 || childResponses ? (
          // Keep form drafts and submit locks mounted while other timeline rows are virtualized.
          <View style={styles.responses}>
            {responseRows.map((row) => (
              <ThreadResponseCard
                key={row.key}
                row={row}
                threadId={threadId}
                session={session}
                readOnly={readOnly}
                renderPrompt={(prompt) => <MarkdownText text={prompt} />}
              />
            ))}
            {childResponses}
          </View>
        ) : undefined
      }
      ListEmptyComponent={
        responseRows.length === 0 ? (
          <Text style={[browserStyles.empty, { color: colors.muted }]}>
            No messages or activity yet.
          </Text>
        ) : undefined
      }
    />
  );
}

/** A small labeled action under a message, such as Rewind or Fork. */
function MessageAction({
  icon,
  label,
  accessibilityLabel,
  align,
  disabled,
  onPress,
}: {
  readonly icon: SFSymbol;
  readonly label: string;
  readonly accessibilityLabel: string;
  readonly align: "start" | "end";
  readonly disabled: boolean;
  readonly onPress: () => void;
}) {
  const colors = useBrowserColors();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel}
      accessibilityState={{ disabled }}
      disabled={disabled}
      hitSlop={6}
      onPress={onPress}
      // Hug the label on the message's side, so the row is not one wide touch target.
      style={({ pressed }) => [
        styles.messageAction,
        {
          alignSelf: align === "end" ? "flex-end" : "flex-start",
          opacity: disabled ? 0.4 : pressed ? 0.6 : 1,
        },
      ]}
    >
      <SymbolView name={icon} size={12} weight="medium" tintColor={colors.muted} />
      <Text style={[styles.messageActionLabel, { color: colors.muted }]}>{label}</Text>
    </Pressable>
  );
}

/** A disclosure chevron that points right when closed and down when open. */
function Chevron({ expanded }: { readonly expanded: boolean }) {
  const colors = useBrowserColors();
  return (
    <SymbolView
      name={expanded ? "chevron.down" : "chevron.right"}
      size={11}
      weight="semibold"
      tintColor={colors.muted}
      style={styles.chevron}
    />
  );
}

/** The shared one-line row for work items: a small icon, a title, a muted detail, and an end slot. */
function WorkRow({
  icon,
  iconColor,
  title,
  titleColor,
  detail,
  detailLines = 1,
  trailing,
  onPress,
  accessibilityRole = "button",
  accessibilityLabel,
  accessibilityHint,
  expanded,
}: {
  readonly icon: SFSymbol;
  readonly iconColor: string;
  readonly title: string;
  readonly titleColor?: string;
  readonly detail?: string;
  readonly detailLines?: number;
  readonly trailing?: ReactNode;
  readonly onPress: () => void;
  readonly accessibilityRole?: "button" | "link";
  readonly accessibilityLabel?: string;
  readonly accessibilityHint?: string;
  readonly expanded?: boolean;
}) {
  const colors = useBrowserColors();
  return (
    <Pressable
      accessibilityRole={accessibilityRole}
      accessibilityState={expanded === undefined ? undefined : { expanded }}
      accessibilityLabel={accessibilityLabel}
      accessibilityHint={accessibilityHint}
      onPress={onPress}
      style={({ pressed }) => [styles.workRow, pressed && { backgroundColor: colors.raised }]}
    >
      <View style={styles.iconSlot}>
        <SymbolView name={icon} size={14} weight="medium" tintColor={iconColor} />
      </View>
      <View style={styles.workText}>
        <Text numberOfLines={1} style={[styles.workTitle, { color: titleColor ?? colors.text }]}>
          {title}
        </Text>
        {detail ? (
          <Text numberOfLines={detailLines} style={[styles.workDetail, { color: colors.muted }]}>
            {detail}
          </Text>
        ) : null}
      </View>
      {trailing}
    </Pressable>
  );
}

function ToolCard({
  tool,
  expanded,
  toggle,
  loadTurnItem,
  peerReferences,
}: {
  readonly tool: ToolRow;
  readonly expanded: boolean;
  readonly toggle: () => void;
  readonly loadTurnItem?: LoadTurnItem;
  readonly peerReferences?: PeerReferences;
}) {
  const colors = useBrowserColors();
  const summary = tool.summary.trim();
  const output = tool.output?.trim();
  const status = tool.status[0].toUpperCase() + tool.status.slice(1);
  const hasSummary = summary !== "" && summary !== tool.title;
  const isActive = tool.status === "running" || tool.status === "pending";
  const isProblem = tool.status === "failed" || tool.status === "waiting";
  return (
    <View>
      <WorkRow
        icon={isProblem ? "exclamationmark.circle" : TOOL_ICONS[tool.type]}
        iconColor={isProblem ? colors.danger : colors.muted}
        title={tool.title}
        detail={
          hasSummary
            ? summary.length > OUTPUT_PREVIEW_CHARACTERS
              ? `${summary.slice(0, OUTPUT_PREVIEW_CHARACTERS)}…`
              : summary
            : undefined
        }
        detailLines={expanded ? 12 : 1}
        expanded={expanded}
        accessibilityLabel={
          hasSummary
            ? `${tool.title}, ${status}. ${summary.slice(0, 180)}`
            : `${tool.title}, ${status}`
        }
        onPress={toggle}
        trailing={
          <View style={styles.trailing}>
            {isActive ? (
              <ActivityIndicator size="small" />
            ) : isProblem ? (
              <Text style={[styles.status, { color: colors.danger }]}>{status}</Text>
            ) : null}
            <Chevron expanded={expanded} />
          </View>
        }
      />
      {expanded && (
        <View style={styles.indented}>
          {tool.detail && loadTurnItem ? (
            <PeerToolOutput detail={tool.detail} loadTurnItem={loadTurnItem} fallback={output} />
          ) : output ? (
            <ToolOutput text={output} />
          ) : null}
          {peerReferences && (
            <PeerReferenceLinks text={tool.referenceText ?? output ?? ""} peers={peerReferences} />
          )}
        </View>
      )}
    </View>
  );
}

/** A to-do update as one quiet "Tasks 2/5 · current step" row that expands to the checklist. */
function TodoRow({
  row,
  expanded,
  toggle,
}: {
  readonly row: Extract<TimelineRow, { kind: "todo" }>;
  readonly expanded: boolean;
  readonly toggle: () => void;
}) {
  const colors = useBrowserColors();
  const doneCount = row.steps.filter(({ status }) => status === "completed").length;
  const current =
    row.steps.find(({ status }) => status === "running") ??
    row.steps.find(({ status }) => status === "pending");
  return (
    <View>
      <WorkRow
        icon="checklist"
        iconColor={colors.muted}
        title={`Tasks ${doneCount}/${row.steps.length}`}
        detail={current?.text}
        expanded={expanded}
        onPress={toggle}
        trailing={<Chevron expanded={expanded} />}
      />
      {expanded && (
        <View style={[styles.indented, styles.checklist]}>
          {row.explanation ? (
            <Text style={[styles.workDetail, { color: colors.muted }]}>{row.explanation}</Text>
          ) : null}
          {row.steps.map((step) => (
            <View key={step.id} style={styles.step}>
              <SymbolView
                name={
                  step.status === "completed"
                    ? "checkmark.circle.fill"
                    : step.status === "running"
                      ? "circle.dotted"
                      : "circle"
                }
                size={15}
                tintColor={step.status === "completed" ? colors.online : colors.muted}
                style={styles.stepIcon}
              />
              <Text
                selectable
                style={[
                  styles.stepText,
                  { color: step.status === "completed" ? colors.muted : colors.text },
                  step.status === "running" && styles.stepRunning,
                ]}
              >
                {step.text}
              </Text>
            </View>
          ))}
        </View>
      )}
    </View>
  );
}

function NoticeRow({
  text,
  tone,
}: {
  readonly text: string;
  readonly tone: "info" | "warning" | "error";
}) {
  const colors = useBrowserColors();
  const color =
    tone === "error" ? colors.danger : tone === "warning" ? colors.action : colors.muted;
  return (
    <View
      accessibilityRole={tone === "info" ? undefined : "alert"}
      style={[styles.notice, tone !== "info" && { backgroundColor: withAlpha(color, 0.1) }]}
    >
      <SymbolView
        name={tone === "info" ? "info.circle" : "exclamationmark.triangle"}
        size={14}
        tintColor={color}
        style={styles.noticeIcon}
      />
      <Text
        selectable
        style={[styles.noticeText, { color: tone === "info" ? colors.muted : color }]}
      >
        {text}
      </Text>
    </View>
  );
}

// KingsCode's peer launch tool returns a thread reference even when it has no lineage record.
function PeerReferenceLinks({
  text,
  peers,
}: {
  readonly text: string;
  readonly peers: PeerReferences;
}) {
  const colors = useBrowserColors();
  const router = useRouter();
  if (peers.links.length === 0) return null;
  return threadLinkRefs(text, peers.viaEnvironmentId).map(({ environmentId, threadId }) => {
    const label = peers.links.find((link) => link.environmentId === environmentId)?.label;
    return label ? (
      <WorkRow
        key={JSON.stringify([environmentId, threadId])}
        icon="arrow.up.right.square"
        iconColor={colors.accent}
        title={`Open thread on ${label}`}
        titleColor={colors.accent}
        accessibilityRole="link"
        onPress={() =>
          router.push({
            pathname: "/peer-thread/[viaEnvironmentId]/[peerEnvironmentId]/[threadId]",
            params: {
              viaEnvironmentId: peers.viaEnvironmentId,
              peerEnvironmentId: environmentId,
              threadId,
              label,
            },
          })
        }
        trailing={<Chevron expanded={false} />}
      />
    ) : null;
  });
}

function PeerToolOutput({
  detail,
  loadTurnItem,
  fallback,
}: {
  readonly detail: NonNullable<ToolRow["detail"]>;
  readonly loadTurnItem: LoadTurnItem;
  readonly fallback?: string;
}) {
  const colors = useBrowserColors();
  const { threadId, itemId, revision, type } = detail;
  const [result, setResult] = useState<{
    readonly output: string | null;
    readonly revision: string | undefined;
  }>();
  useEffect(() => {
    const controller = new AbortController();
    void loadTurnItem({ threadId, itemId, revision }, controller.signal).then(
      ({ item }) => {
        if (!controller.signal.aborted) {
          setResult({ revision, output: item?.type === type ? turnItemOutputText(item) : null });
        }
      },
      () => {
        if (!controller.signal.aborted) setResult({ revision, output: null });
      },
    );
    return () => controller.abort();
  }, [loadTurnItem, threadId, itemId, revision, type]);

  const current = result?.revision === revision ? result : undefined;
  return (
    <>
      {current?.output ? (
        <ToolOutput text={current.output} full />
      ) : fallback ? (
        <ToolOutput text={fallback} />
      ) : null}
      {!current ? (
        <ActivityIndicator accessibilityLabel="Loading tool output" />
      ) : current.output === null ? (
        <Text accessibilityRole="alert" style={[styles.workDetail, { color: colors.muted }]}>
          Could not load tool output. Reopen this item to try again.
        </Text>
      ) : null}
    </>
  );
}

function ToolOutput({ text, full = false }: { readonly text: string; readonly full?: boolean }) {
  const colors = useBrowserColors();
  return (
    <View style={[styles.output, { backgroundColor: colors.card }]}>
      <ScrollView nestedScrollEnabled style={styles.outputScroll}>
        <Text selectable style={[styles.outputText, { color: colors.text }]}>
          {full || text.length <= OUTPUT_PREVIEW_CHARACTERS
            ? text
            : `${text.slice(0, OUTPUT_PREVIEW_CHARACTERS)}…`}
        </Text>
      </ScrollView>
    </View>
  );
}

/** Space reserved for a work row's icon, so expanded output lines up under the title. */
const ICON_SLOT = 24;

const styles = StyleSheet.create({
  listContent: { gap: spacing.md, paddingTop: spacing.md, paddingBottom: spacing.lg },
  history: { alignSelf: "center", justifyContent: "center", minHeight: 44 },
  historyLabel: { fontSize: 15 },
  userRow: { alignItems: "flex-end", paddingLeft: spacing.xxl },
  userBubble: {
    maxWidth: "100%",
    borderRadius: 20,
    borderCurve: "continuous",
    paddingHorizontal: 14,
    paddingVertical: 10,
    gap: spacing.sm,
  },
  attachment: { flexDirection: "row", alignItems: "center", gap: 6 },
  attachmentName: { flexShrink: 1, fontSize: 14 },
  messageAction: {
    minHeight: 32,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.xs,
    paddingHorizontal: spacing.xs,
  },
  messageActionLabel: { fontSize: 13, fontWeight: "500" },
  assistant: { gap: spacing.sm },
  streaming: { alignSelf: "flex-start" },
  card: {
    borderRadius: 16,
    borderCurve: "continuous",
    padding: spacing.lg,
    gap: spacing.md,
  },
  cardHeader: { flexDirection: "row", alignItems: "center", gap: spacing.sm },
  cardTitle: { flex: 1, fontSize: 15, fontWeight: "600" },
  workRow: {
    minHeight: 40,
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    marginHorizontal: -6,
    paddingHorizontal: 6,
    paddingVertical: spacing.xs,
    borderRadius: 10,
    borderCurve: "continuous",
  },
  iconSlot: { width: ICON_SLOT, height: ICON_SLOT, alignItems: "center", justifyContent: "center" },
  workText: { flex: 1, gap: 1 },
  workTitle: { fontSize: 15, fontWeight: "500" },
  workDetail: { fontSize: 13, lineHeight: 18 },
  trailing: { flexDirection: "row", alignItems: "center", gap: spacing.sm },
  status: { fontSize: 13, fontWeight: "500" },
  chevron: { width: 12, height: 12 },
  nestedTool: { marginLeft: ICON_SLOT },
  indented: { marginLeft: ICON_SLOT + 6, marginTop: spacing.xs, gap: spacing.sm },
  output: { borderRadius: 12, borderCurve: "continuous", overflow: "hidden" },
  outputScroll: { maxHeight: 320 },
  outputText: {
    fontFamily: MONOSPACE,
    fontSize: 12,
    lineHeight: 17,
    padding: spacing.md,
  },
  checklist: { gap: 6 },
  step: { flexDirection: "row", gap: spacing.sm },
  stepIcon: { width: 15, height: 20 },
  stepText: { flex: 1, fontSize: 15, lineHeight: 20 },
  stepRunning: { fontWeight: "600" },
  notice: {
    flexDirection: "row",
    gap: spacing.sm,
    borderRadius: 12,
    borderCurve: "continuous",
    paddingHorizontal: spacing.md,
    paddingVertical: spacing.sm,
  },
  noticeIcon: { width: 14, height: 20 },
  noticeText: { flex: 1, fontSize: 14, lineHeight: 20 },
  responses: { gap: spacing.md, paddingTop: spacing.md },
});
