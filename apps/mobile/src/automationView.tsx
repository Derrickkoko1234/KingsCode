// Shares one live snapshot per machine between an automation list and its detail screens.
import type { ScheduledTaskListResult, WorkflowRunsSnapshot } from "@t3tools/contracts";
import { useIsFocused, usePathname } from "expo-router";
import {
  createContext,
  useContext,
  useEffect,
  useState,
  type Dispatch,
  type ReactNode,
  type SetStateAction,
} from "react";
import {
  ActivityIndicator,
  RefreshControl,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";

import type { AutomationSession } from "./automations.ts";
import {
  browserStyles,
  ConnectionIndicator,
  spacing,
  useBrowserColors,
  withAlpha,
} from "./browserRows.tsx";
import { useMobileEnvironments } from "./mobileEnvironments.tsx";
import type { ConnectionStatus } from "./reconnect.ts";

type AutomationTopic = "scheduledTasks" | "workflows";
type AutomationData =
  | { scheduledTasks: ScheduledTaskListResult }
  | { workflows: WorkflowRunsSnapshot };
type AutomationReading = {
  readonly session: AutomationSession;
  readonly revision: number;
  readonly data?: AutomationData;
  readonly failed?: boolean;
};

interface AutomationSnapshots {
  readonly readMachine: (id: string) => AutomationReading | undefined;
  readonly revision: number;
  readonly refreshing: boolean;
  readonly refresh: () => void;
}

const AutomationSnapshotsContext = createContext<AutomationSnapshots | null>(null);

/** Keeps one live topic subscription per paired machine across the related Settings routes. */
export function AutomationSnapshotsProvider({ children }: { readonly children: ReactNode }) {
  const { environments, connections } = useMobileEnvironments();
  const focused = useIsFocused();
  const pathname = usePathname();
  const [, tab, section] = pathname.split("/");
  const topic =
    section === "scheduled-tasks" ? "scheduledTasks" : section === "workflows" ? "workflows" : null;
  const [readings, setReadings] = useState<ReadonlyMap<string, AutomationReading>>(new Map());
  const [revisions, setRevisions] = useState({ scheduledTasks: 0, workflows: 0 });
  const revision = topic === null ? 0 : revisions[topic];
  const readMachine = (id: string) => readings.get(JSON.stringify([topic, id]));

  const refreshing =
    revision > 0 &&
    focused &&
    environments.some(({ id }) => {
      const session = connections[id]?.threadSession?.automations;
      if (!session) return false;
      const reading = readMachine(id);
      return reading?.session !== session || reading.revision !== revision;
    });

  return (
    <AutomationSnapshotsContext.Provider
      value={{
        readMachine,
        revision,
        refreshing,
        refresh: () => {
          if (topic) setRevisions((previous) => ({ ...previous, [topic]: previous[topic] + 1 }));
        },
      }}
    >
      {focused &&
        tab === "settings" &&
        topic &&
        environments.map(({ id }) => {
          const session = connections[id]?.threadSession?.automations;
          return (
            session && (
              <AutomationSubscription
                key={id}
                id={id}
                session={session}
                topic={topic}
                revision={revision}
                setReadings={setReadings}
              />
            )
          );
        })}
      {children}
    </AutomationSnapshotsContext.Provider>
  );
}

function AutomationSubscription({
  id,
  session,
  revision,
  topic,
  setReadings,
}: {
  readonly id: string;
  readonly session: AutomationSession;
  readonly revision: number;
  readonly topic: AutomationTopic;
  readonly setReadings: Dispatch<SetStateAction<ReadonlyMap<string, AutomationReading>>>;
}) {
  useEffect(() => {
    const key = JSON.stringify([topic, id]);
    let isActive = true;
    function record(data?: AutomationData) {
      if (!isActive) return;
      setReadings((previous) => {
        const next = new Map(previous);
        next.set(key, { session, revision, data: data ?? previous.get(key)?.data, failed: !data });
        return next;
      });
    }
    const unsubscribe =
      topic === "scheduledTasks"
        ? session.subscribeScheduledTasks(
            (scheduledTasks) => record({ scheduledTasks }),
            () => record(),
          )
        : session.subscribeWorkflows(
            (workflows) => record({ workflows }),
            () => record(),
          );
    return () => {
      isActive = false;
      unsubscribe();
    };
  }, [id, session, revision, topic, setReadings]);
  return null;
}

/** Reads the current topic's machine snapshots and refresh trigger. */
export function useAutomationSnapshots(): AutomationSnapshots {
  const snapshots = useContext(AutomationSnapshotsContext);
  if (!snapshots) throw new Error("AutomationSnapshotsProvider is missing.");
  return snapshots;
}

/** Reads a screen's paired machine and its last snapshot, even during a reconnect. */
export function useAutomationMachine(environmentId: string) {
  const snapshots = useAutomationSnapshots();
  const { environments, connections, isLoading } = useMobileEnvironments();
  const machine = environments.find(({ id }) => id === environmentId);
  const connection = machine ? connections[machine.id] : undefined;
  const session = connection?.threadSession?.automations;
  const reading = machine ? snapshots.readMachine(machine.id) : undefined;
  return {
    ...snapshots,
    machine,
    connection,
    session,
    data: reading?.data,
    failed: session !== undefined && reading?.session === session && reading.failed === true,
    loading: isLoading || (session !== undefined && reading?.session !== session),
    isCurrent: session !== undefined && reading?.session === session && !reading.failed,
  };
}

/** Wraps an overview of the paired computers in the topic's refresh control. */
export function AutomationMachines({ render }: { readonly render: (id: string) => ReactNode }) {
  const { environments, isLoading, storageError } = useMobileEnvironments();
  const { refresh, refreshing } = useAutomationSnapshots();
  return (
    <AutomationScroll refreshing={refreshing} onRefresh={refresh}>
      {storageError ? (
        <AutomationNotice message="Could not load saved computers." error />
      ) : isLoading ? (
        <AutomationNotice message="Loading paired computers…" loading />
      ) : environments.length === 0 ? (
        <AutomationNotice message="Pair a computer to view its automations." />
      ) : (
        environments.map(({ id }) => render(id))
      )}
    </AutomationScroll>
  );
}

/** Refreshes relative labels while an automation screen has focus. */
export function useAutomationClock() {
  const focused = useIsFocused();
  const [nowMs, setNowMs] = useState(Date.now);
  useEffect(() => {
    if (!focused) return;
    setNowMs(Date.now());
    const timer = setInterval(() => setNowMs(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, [focused]);
  return nowMs;
}

/** Provides the inset layout and pull-to-refresh used across automation screens. */
export function AutomationScroll({
  refreshing,
  onRefresh,
  children,
}: {
  readonly refreshing: boolean;
  readonly onRefresh?: () => void;
  readonly children: ReactNode;
}) {
  const colors = useBrowserColors();
  return (
    <ScrollView
      contentInsetAdjustmentBehavior="automatic"
      style={browserStyles.screen}
      contentContainerStyle={browserStyles.content}
      refreshControl={
        onRefresh && (
          <RefreshControl refreshing={refreshing} onRefresh={onRefresh} tintColor={colors.muted} />
        )
      }
    >
      {children}
    </ScrollView>
  );
}

/** An inset group with an optional machine connection indicator. */
export function AutomationGroup({
  title,
  machine,
  children,
}: {
  readonly title: string;
  readonly machine?: { readonly status?: ConnectionStatus };
  readonly children: ReactNode;
}) {
  const colors = useBrowserColors();
  return (
    <View>
      <View style={styles.groupHeading}>
        <Text
          accessibilityRole="header"
          style={[browserStyles.heading, styles.heading, { color: colors.muted }]}
        >
          {title}
        </Text>
        {machine && <ConnectionIndicator status={machine.status} />}
      </View>
      <View style={[styles.group, { backgroundColor: colors.line }]}>{children}</View>
    </View>
  );
}

/** Formats status, captions and selectable diagnostic output consistently. */
export function AutomationText({
  children,
  variant = "caption",
}: {
  readonly children: ReactNode;
  readonly variant?: "caption" | "title" | "error" | "log";
}) {
  const colors = useBrowserColors();
  return (
    <Text
      selectable={variant === "error" || variant === "log"}
      accessibilityRole={variant === "error" ? "alert" : undefined}
      style={[
        styles.caption,
        {
          color:
            variant === "error"
              ? colors.danger
              : variant === "caption"
                ? colors.muted
                : colors.text,
        },
        variant === "title" && styles.title,
        variant === "log" && styles.log,
      ]}
    >
      {children}
    </Text>
  );
}

/** Shows status with both a readable label and a semantic tint. */
export function AutomationPill({
  label,
  tone = "quiet",
}: {
  readonly label: string;
  readonly tone?: "input" | "failed" | "working" | "quiet" | "done";
}) {
  const colors = useBrowserColors();
  const color = {
    input: colors.action,
    failed: colors.danger,
    working: colors.accent,
    quiet: colors.muted,
    done: colors.online,
  }[tone];
  return (
    <Text style={[styles.pill, { color, backgroundColor: withAlpha(color, 0.14) }]}>{label}</Text>
  );
}

/** Shows a loading, empty or failure state inside an inset group. */
export function AutomationNotice({
  message,
  loading = false,
  error = false,
}: {
  readonly message: string;
  readonly loading?: boolean;
  readonly error?: boolean;
}) {
  const colors = useBrowserColors();
  return (
    <View style={[styles.cell, styles.notice, { backgroundColor: colors.card }]}>
      {loading && <ActivityIndicator accessibilityLabel={message} />}
      <AutomationText variant={error ? "error" : "caption"}>{message}</AutomationText>
    </View>
  );
}

/** Contains the read-only fields or output of a run or step. */
export function AutomationCell({ children }: { readonly children: ReactNode }) {
  const colors = useBrowserColors();
  return <View style={[styles.cell, { backgroundColor: colors.card }]}>{children}</View>;
}

const styles = StyleSheet.create({
  groupHeading: {
    flexDirection: "row",
    alignItems: "baseline",
    justifyContent: "space-between",
    gap: spacing.md,
    paddingTop: spacing.lg,
    paddingBottom: spacing.sm,
  },
  heading: { flexShrink: 1, paddingVertical: 0, paddingTop: 0, paddingBottom: 0 },
  group: {
    borderRadius: 18,
    borderCurve: "continuous",
    overflow: "hidden",
    gap: StyleSheet.hairlineWidth,
  },
  cell: { gap: spacing.sm, paddingVertical: spacing.md, paddingHorizontal: spacing.lg },
  notice: { flexDirection: "row", alignItems: "center" },
  caption: { fontSize: 14, flexShrink: 1 },
  title: { fontSize: 17, fontWeight: "600" },
  log: { fontFamily: "Menlo", fontSize: 13 },
  pill: {
    alignSelf: "flex-start",
    overflow: "hidden",
    borderRadius: 999,
    paddingHorizontal: spacing.sm,
    paddingVertical: 2,
    fontSize: 12,
    fontWeight: "600",
  },
});
