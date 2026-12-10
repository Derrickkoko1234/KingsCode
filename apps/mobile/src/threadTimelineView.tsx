// Renders the chronological timeline and keeps scroll position during live updates and paging.
import { turnItemOutputText } from "@t3tools/client-runtime/work-log/item-detail";
import type {
  OrchestrationV2GetTurnItemInput,
  OrchestrationV2GetTurnItemResult,
  RunId,
  ThreadId,
  EnvironmentId,
  PeerLinkName,
} from "@t3tools/contracts";
import { threadLinkRefs } from "@t3tools/shared/threadLinks";
import { Link } from "expo-router";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ActivityIndicator,
  FlatList,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
} from "react-native";

import { browserStyles, useBrowserColors } from "./browserRows.tsx";
import { ThreadResponseCard } from "./threadResponseCard.tsx";
import {
  buildTimelineRows,
  expandTimelineRows,
  getToolGroupStatus,
  isNearTimelineBottom,
  splitMessageText,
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

/** Shows a thread's loaded rows and requests an older page as the reader approaches the top. */
export function ThreadTimeline({
  view,
  threadId,
  session,
  loadEarlier,
  openChanges,
  readOnly = false,
  loadTurnItem,
  childResponses,
  peerReferences,
}: {
  readonly view: ThreadView;
  readonly threadId: ThreadId;
  readonly session: ThreadSession | undefined;
  readonly loadEarlier?: () => void;
  readonly openChanges?: (runId: RunId) => void;
  readonly readOnly?: boolean;
  readonly loadTurnItem?: LoadTurnItem;
  readonly childResponses?: ReactNode;
  readonly peerReferences?: PeerReferences;
}) {
  const colors = useBrowserColors();
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const list = useRef<FlatList<TimelineRow>>(null);
  const followsBottom = useRef(true);
  const isScrolling = useRef(false);
  const { projection, historyCursor } = view.stream;
  const groups = useMemo(() => (projection ? buildTimelineRows(projection) : []), [projection]);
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
        const isUser = item.type === "user_message";
        return (
          <View
            style={[styles.message, isUser && [styles.userMessage, { borderColor: colors.accent }]]}
          >
            <Text
              accessibilityRole="header"
              style={[styles.label, { color: isUser ? colors.accent : colors.muted }]}
            >
              {isUser ? "You" : item.streaming ? "Assistant · Streaming" : "Assistant"}
            </Text>
            <MessageText text={item.text} />
            {peerReferences && <PeerReferenceLinks text={item.text} peers={peerReferences} />}
            {item.attachments?.map(({ id, name }) => (
              <Text key={id} style={{ color: colors.muted }}>
                Attachment • {name}
              </Text>
            ))}
          </View>
        );
      }
      case "response":
        return null;
      case "changes": {
        const text = `${row.count} ${row.count === 1 ? "file" : "files"} changed`;
        return (
          <Pressable
            accessibilityRole="link"
            accessibilityHint="Opens the changes for this turn"
            onPress={() => openChanges?.(row.runId)}
            style={styles.changesLink}
          >
            <Text style={[styles.label, { color: colors.accent }]}>{text} ›</Text>
          </Pressable>
        );
      }
      case "tool":
        return (
          <ToolCard
            tool={row}
            nested
            expanded={expanded.has(row.key)}
            toggle={() => toggle(row.key)}
            loadTurnItem={loadTurnItem}
            peerReferences={peerReferences}
          />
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
      contentContainerStyle={[browserStyles.content, styles.listContent]}
      maintainVisibleContentPosition={{ minIndexForVisible: 1 }}
      keyboardShouldPersistTaps="handled"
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
        <View>
          {loadEarlier && view.historyStatus === "loading" ? (
            <ActivityIndicator accessibilityLabel="Loading earlier activity" />
          ) : historyCursor !== null && loadEarlier ? (
            <Pressable
              accessibilityRole="button"
              onPress={loadEarlier}
              style={styles.historyButton}
            >
              <Text style={{ color: colors.accent }}>
                {view.historyStatus === "error"
                  ? "Retry loading earlier activity"
                  : "Load earlier activity"}
              </Text>
            </Pressable>
          ) : null}
        </View>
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
                renderPrompt={(prompt) => <MessageText text={prompt} />}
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

/** Renders selectable prose and fenced code in timeline messages and response prompts. */
export function MessageText({ text }: { readonly text: string }) {
  const colors = useBrowserColors();
  const parts = useMemo(() => splitMessageText(text), [text]);
  return parts.map((part, index) => (
    <Text
      key={index}
      selectable
      style={[
        styles.body,
        { color: colors.text },
        part.kind === "code" && [styles.code, { borderColor: colors.line }],
      ]}
    >
      {part.text}
    </Text>
  ));
}

function ToolCard({
  tool,
  nested,
  expanded,
  toggle,
  loadTurnItem,
  peerReferences,
}: {
  readonly tool: ToolRow;
  readonly nested?: boolean;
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
  const statusColor =
    tool.status === "failed" || tool.status === "waiting"
      ? colors.action
      : tool.status === "running"
        ? colors.accent
        : colors.muted;
  return (
    <View style={[styles.tool, nested && styles.nestedTool, { borderColor: colors.line }]}>
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded }}
        accessibilityLabel={
          hasSummary
            ? `${tool.title}, ${status}. ${summary.slice(0, 180)}`
            : `${tool.title}, ${status}`
        }
        onPress={toggle}
        style={styles.toolButton}
      >
        <View style={styles.toolTitle}>
          <Text
            style={[styles.label, styles.toolName, { color: colors.text }]}
            numberOfLines={expanded ? undefined : 1}
          >
            {tool.title}
          </Text>
          <Text style={{ color: statusColor }}>{status}</Text>
          <Text
            importantForAccessibility="no"
            accessibilityElementsHidden
            style={{ color: colors.muted }}
          >
            {expanded ? "▾" : "▸"}
          </Text>
        </View>
        {hasSummary ? (
          <Text numberOfLines={expanded ? undefined : 2} style={{ color: colors.muted }}>
            {summary.length > 4_000 ? `${summary.slice(0, 4_000)}…` : summary}
          </Text>
        ) : null}
      </Pressable>
      {expanded &&
        (tool.detail && loadTurnItem ? (
          <PeerToolOutput detail={tool.detail} loadTurnItem={loadTurnItem} fallback={output} />
        ) : output ? (
          <ToolOutput text={output} />
        ) : null)}
      {expanded && peerReferences && (
        <PeerReferenceLinks text={tool.referenceText ?? output ?? ""} peers={peerReferences} />
      )}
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
  if (peers.links.length === 0) return null;
  return threadLinkRefs(text, peers.viaEnvironmentId).map(({ environmentId, threadId }) => {
    const label = peers.links.find((link) => link.environmentId === environmentId)?.label;
    return label ? (
      <Link
        key={JSON.stringify([environmentId, threadId])}
        href={{
          pathname: "/peer-thread/[viaEnvironmentId]/[peerEnvironmentId]/[threadId]",
          params: {
            viaEnvironmentId: peers.viaEnvironmentId,
            peerEnvironmentId: environmentId,
            threadId,
            label,
          },
        }}
        asChild
      >
        <Pressable accessibilityRole="link" style={styles.referenceLink}>
          <Text style={[styles.label, { color: colors.accent }]}>Open thread on {label} ›</Text>
        </Pressable>
      </Link>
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
        <Text accessibilityRole="alert" style={[styles.toolOutput, { color: colors.muted }]}>
          Could not load tool output. Reopen this item to try again.
        </Text>
      ) : null}
    </>
  );
}

function ToolOutput({ text, full = false }: { readonly text: string; readonly full?: boolean }) {
  const colors = useBrowserColors();
  return (
    <Text
      selectable
      style={[styles.code, styles.toolOutput, { color: colors.text, borderColor: colors.line }]}
    >
      {full || text.length <= 4_000 ? text : `${text.slice(0, 4_000)}…`}
    </Text>
  );
}

const styles = StyleSheet.create({
  listContent: { gap: 12, paddingVertical: 12 },
  historyButton: { alignSelf: "center", justifyContent: "center", minHeight: 44 },
  message: { gap: 4, paddingVertical: 5 },
  userMessage: { borderLeftWidth: 2, paddingLeft: 12 },
  label: { fontSize: 14, fontWeight: "600" },
  changesLink: { alignSelf: "flex-start", minHeight: 44, justifyContent: "center" },
  referenceLink: { minHeight: 44, justifyContent: "center", paddingHorizontal: 10 },
  body: { fontSize: 16, lineHeight: 23 },
  code: {
    fontFamily: Platform.select({ ios: "Menlo", default: "monospace" }),
    fontSize: 13,
    lineHeight: 19,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 6,
    padding: 10,
  },
  responses: { gap: 12 },
  tool: { borderWidth: StyleSheet.hairlineWidth, borderRadius: 8 },
  nestedTool: { marginLeft: 12 },
  toolButton: { minHeight: 44, justifyContent: "center", padding: 10, gap: 4 },
  toolTitle: { flexDirection: "row", alignItems: "center", gap: 8 },
  toolName: { flex: 1 },
  toolOutput: { marginHorizontal: 10, marginBottom: 10 },
});
