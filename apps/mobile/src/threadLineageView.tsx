// Shows lineage links, model information and confirmed subagent stops on thread screens.
import {
  deriveProviderSubagentStatus,
  deriveReportedModelSelection,
  formatModelSelectionEffort,
} from "@t3tools/client-runtime/state/thread-execution";
import { resolveSubagentMetadata } from "@t3tools/client-runtime/state/subagent-display";
import {
  CommandId,
  type EnvironmentId,
  type ModelSelection,
  type OrchestrationV2ThreadProjection,
  type PeerLinkName,
  type ServerProvider,
} from "@t3tools/contracts";
import { randomUUID } from "expo-crypto";
import { Link, type Href } from "expo-router";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Alert, Pressable, ScrollView, StyleSheet, Text, View } from "react-native";

import { SymbolView } from "expo-symbols";
import { spacing, useBrowserColors, withAlpha } from "./browserRows.tsx";
import { ThreadActionButton } from "./threadActionButton.tsx";
import {
  type ThreadLineage,
  type ThreadLineageChildRow,
  threadLineageStatusLabel,
} from "./threadLineage.ts";
import type { ThreadSession } from "./watchThread.ts";

/** Shows the parent link, subagent groups and confirmed stop actions for this thread. */
export function ThreadLineageView({
  environmentId,
  lineage,
  peerLinks,
  session,
  actionSession,
  providers,
}: {
  readonly environmentId: EnvironmentId;
  readonly lineage: ThreadLineage;
  readonly peerLinks: readonly PeerLinkName[];
  readonly session?: ThreadSession;
  readonly actionSession?: ThreadSession;
  readonly providers: readonly ServerProvider[];
}) {
  const colors = useBrowserColors();
  const { parent, activeChildren, previousChildren } = lineage;
  const hasChildren = activeChildren.length > 0 || previousChildren.length > 0;
  const [expanded, setExpanded] = useState(false);
  const [previousExpanded, setPreviousExpanded] = useState(false);
  const [stopping, setStopping] = useState<string | null>(null);
  const [error, setError] = useState<string>();
  const stopInProgress = useRef(false);
  const latest = useRef<{
    readonly session?: ThreadSession;
    readonly children: readonly ThreadLineageChildRow[];
  } | null>(null);
  useLayoutEffect(() => {
    latest.current = { session: actionSession, children: activeChildren };
    return () => {
      latest.current = null;
    };
  }, [actionSession, activeChildren]);

  const parentId =
    parent?.target.kind === "thread" && parent.needsTitle ? parent.target.ref.threadId : undefined;
  const [parentTitle, setParentTitle] = useState<{
    readonly id: typeof parentId;
    readonly title: string | undefined;
  }>();
  useEffect(() => {
    if (!session || !parentId) return;
    const controller = new AbortController();
    void session.getThreadTitles([parentId], controller.signal).then(
      (titles) => {
        if (!controller.signal.aborted) setParentTitle({ id: parentId, title: titles[parentId] });
      },
      () => {},
    );
    return () => controller.abort();
  }, [session, parentId]);
  const resolvedParent = parentId && parentTitle?.id === parentId ? parentTitle : undefined;

  function confirmStop(row: ThreadLineageChildRow) {
    if (!row.stopTarget || !actionSession || stopInProgress.current) return;
    stopInProgress.current = true;
    setStopping(row.key);
    setError(undefined);
    function finish() {
      stopInProgress.current = false;
      setStopping(null);
    }
    Alert.alert("Stop subagent?", `Stop ${row.title}?`, [
      { text: "Cancel", style: "cancel", onPress: finish },
      {
        text: "Stop",
        style: "destructive",
        onPress: () => {
          const current = latest.current;
          const target = current?.children.find(({ key }) => key === row.key)?.stopTarget;
          if (current?.session !== actionSession || !target) {
            finish();
            return;
          }
          const dispatch = (
            command: typeof target.command | NonNullable<typeof target.parentCommand>,
          ) => actionSession.dispatch({ ...command, commandId: CommandId.make(randomUUID()) });
          // Web records an app-owned stop on the parent before stopping the child thread.
          void (async () => {
            if (target.parentCommand) await dispatch(target.parentCommand).catch(() => {});
            await dispatch(target.command);
          })()
            .catch(() => setError("Could not stop the subagent."))
            .finally(finish);
        },
      },
    ]);
  }

  function renderChild(row: ThreadLineageChildRow) {
    const { target, status, pendingRequest, modelSelection } = row;
    const peerLabel =
      target?.kind === "linked-thread"
        ? (peerLinks.find((link) => link.environmentId === target.environmentId)?.label ??
          target.label)
        : undefined;
    const href: Href | undefined =
      target?.kind === "thread"
        ? { pathname: "/thread/[environmentId]/[threadId]", params: target.ref }
        : target?.kind === "linked-thread"
          ? {
              pathname: "/peer-thread/[viaEnvironmentId]/[peerEnvironmentId]/[threadId]",
              params: {
                viaEnvironmentId: target.viaEnvironmentId,
                peerEnvironmentId: target.environmentId,
                threadId: target.threadId,
                label: peerLabel,
                title: row.title,
              },
            }
          : undefined;
    const provider =
      modelSelection && target?.kind !== "linked-thread"
        ? providers.find(({ instanceId }) => instanceId === modelSelection.instanceId)
        : undefined;
    const label = threadLineageStatusLabel(status, pendingRequest !== null);
    const metadata = [peerLabel, modelDescription(modelSelection, provider)]
      .filter(Boolean)
      .join(" · ");
    const tint = pendingRequest
      ? colors.action
      : status === "failed"
        ? colors.danger
        : status === "running"
          ? colors.accent
          : colors.muted;
    const content = (
      <>
        <View style={styles.summary}>
          <Text numberOfLines={2} style={[styles.name, styles.grow, { color: colors.text }]}>
            {row.title}
          </Text>
          <Text style={[styles.status, { color: tint, backgroundColor: withAlpha(tint, 0.12) }]}>
            {label}
          </Text>
        </View>
        {metadata && (
          <Text numberOfLines={2} style={{ color: colors.muted }}>
            {metadata}
          </Text>
        )}
      </>
    );
    return (
      <View key={row.key} style={[styles.child, { borderColor: colors.line }]}>
        {href ? (
          <Link href={href} asChild>
            <Pressable accessibilityRole="link" style={styles.childLink}>
              {content}
            </Pressable>
          </Link>
        ) : (
          <View style={styles.childLink}>{content}</View>
        )}
        {row.stopTarget && (
          <ThreadActionButton
            tone="danger"
            label={stopping === row.key ? "Stopping…" : "Stop"}
            accessibilityLabel={`Stop subagent ${row.title}`}
            disabled={!actionSession || stopping !== null}
            onPress={() => confirmStop(row)}
          />
        )}
      </View>
    );
  }

  const parentLabel =
    parent?.target.kind === "peer-parent"
      ? (peerLinks.find((link) => link.environmentId === parent.target.ref.environmentId)?.label ??
        parent.peerLabel ??
        "Linked machine")
      : undefined;

  return (
    <>
      {parent && (!resolvedParent || resolvedParent.title !== undefined) && (
        <Link
          href={
            parent.target.kind === "thread"
              ? { pathname: "/thread/[environmentId]/[threadId]", params: parent.target.ref }
              : {
                  pathname: "/peer-thread/[viaEnvironmentId]/[peerEnvironmentId]/[threadId]",
                  params: {
                    viaEnvironmentId: environmentId,
                    peerEnvironmentId: parent.target.ref.environmentId,
                    threadId: parent.target.ref.threadId,
                    label: parentLabel,
                    title: parent.title,
                  },
                }
          }
          asChild
        >
          <Pressable accessibilityRole="link" style={styles.control}>
            <SymbolView
              name={{ ios: "arrow.turn.up.left", android: "reply" }}
              size={16}
              tintColor={colors.accent}
            />
            <Text numberOfLines={2} style={[styles.grow, { color: colors.accent }]}>
              From {resolvedParent?.title ?? parent.title}
              {parentLabel ? ` on ${parentLabel}` : ""}
            </Text>
          </Pressable>
        </Link>
      )}
      {hasChildren && (
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ expanded }}
          onPress={() => setExpanded(!expanded)}
          style={styles.control}
        >
          <SymbolView
            name={{ ios: "person.2.fill", android: "group" }}
            size={17}
            tintColor={colors.accent}
          />
          <Text style={[styles.name, styles.grow, { color: colors.text }]}>Subagents</Text>
          <Text style={{ color: colors.muted }}>
            {activeChildren.length} active · {previousChildren.length} previous
          </Text>
          <Text style={{ color: colors.muted }}>{expanded ? "⌄" : "›"}</Text>
        </Pressable>
      )}
      {expanded && hasChildren && (
        <ScrollView
          nestedScrollEnabled
          style={[styles.children, { backgroundColor: colors.card }]}
          keyboardShouldPersistTaps="handled"
        >
          {activeChildren.map(renderChild)}
          {previousChildren.length > 0 && (
            <Pressable
              accessibilityRole="button"
              accessibilityState={{ expanded: previousExpanded }}
              onPress={() => setPreviousExpanded(!previousExpanded)}
              style={styles.control}
            >
              <Text style={{ color: colors.accent }}>
                Previous agents ({previousChildren.length}) {previousExpanded ? "▾" : "›"}
              </Text>
            </Pressable>
          )}
          {previousExpanded && previousChildren.map(renderChild)}
        </ScrollView>
      )}
      {error && (
        <Text accessibilityRole="alert" style={{ color: colors.action }}>
          {error}
        </Text>
      )}
    </>
  );
}

function modelDescription(
  selection: ModelSelection | undefined,
  provider: ServerProvider | undefined,
) {
  if (!selection) return undefined;
  const { modelLabel } = resolveSubagentMetadata({
    model: null,
    modelSelection: selection,
    provider,
  });
  return [provider?.displayName ?? selection.instanceId, modelLabel].join(" · ");
}

/** Reads the machine's model catalog for lineage metadata. */
export function useLineageProviders(session: ThreadSession | undefined, enabled: boolean) {
  const [providers, setProviders] = useState<readonly ServerProvider[]>([]);
  useEffect(() => {
    if (!session || !enabled) return;
    let active = true;
    void session.pullRequests.getServerConfig().then(
      ({ providers }) => {
        if (active) setProviders(providers);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [session, enabled]);
  return providers;
}

/** Replaces the message composer on provider-native subagent threads, as on web. */
export function ProviderSubagentBar({
  projection,
  modelSelection,
  fallbackStatus,
  providers,
}: {
  readonly projection: OrchestrationV2ThreadProjection | null;
  readonly modelSelection: ModelSelection;
  readonly fallbackStatus: string;
  readonly providers: readonly ServerProvider[];
}) {
  const colors = useBrowserColors();
  const provider = providers.find(({ instanceId }) => instanceId === modelSelection.instanceId);
  const status = projection ? deriveProviderSubagentStatus(projection)?.status : undefined;
  const effort = formatModelSelectionEffort(
    modelSelection,
    provider?.models,
    projection ? deriveReportedModelSelection(projection) : null,
  );
  return (
    <View style={[styles.providerBar, { borderColor: colors.line, backgroundColor: colors.card }]}>
      <Text style={[styles.name, { color: colors.text }]}>
        {[modelDescription(modelSelection, provider), effort].filter(Boolean).join(" · ")}
      </Text>
      <Text accessibilityLiveRegion="polite" style={{ color: colors.muted }}>
        Runs on its own · {threadLineageStatusLabel(status ?? fallbackStatus)}
      </Text>
    </View>
  );
}

const styles = StyleSheet.create({
  control: {
    minHeight: 44,
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    gap: spacing.sm,
  },
  children: { maxHeight: 220, paddingHorizontal: spacing.md, borderRadius: 16 },
  grow: { flex: 1 },
  summary: { flexDirection: "row", alignItems: "center", gap: spacing.sm },
  status: {
    fontSize: 12,
    fontWeight: "600",
    paddingHorizontal: spacing.sm,
    paddingVertical: 3,
    borderRadius: 10,
    overflow: "hidden",
  },
  child: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    borderBottomWidth: StyleSheet.hairlineWidth,
    paddingVertical: spacing.sm,
  },
  childLink: { flex: 1, minHeight: 44, justifyContent: "center", gap: 3 },
  name: { fontSize: 15, fontWeight: "600" },
  providerBar: { padding: 16, gap: 4, borderTopWidth: StyleSheet.hairlineWidth },
});
