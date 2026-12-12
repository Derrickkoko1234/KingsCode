import AsyncStorage from "@react-native-async-storage/async-storage";
import * as Schema from "effect/Schema";
import { requireOptionalNativeModule } from "expo";
import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { AppState, Platform } from "react-native";
import { agentRunEvent, type AgentRunProps } from "./agentRunStatus.ts";
import {
  createAndroidRunFactory,
  type AndroidNotifications,
  type RunActivity,
  type RunFactory,
} from "./androidRunNotifications.ts";
import { updateDaemonLiveActivityRegistration } from "./daemon.ts";
import { subscribeAppActive } from "./mobileKingsCodePlatform.ts";
import type { SavedEnvironment } from "./savedEnvironments.ts";
import { supportsWidgets } from "./useWidgetSnapshots.tsx";
import type { ConnectionSnapshot } from "./watchEnvironment.ts";

const STORAGE_KEY = "kingscode.agent-run-activities.v1";
const ActivityRecords = Schema.Array(
  Schema.Struct({
    id: Schema.String,
    environmentId: Schema.String,
    threadId: Schema.String,
    startedAt: Schema.Int,
    previousTerminalRunId: Schema.optionalKey(Schema.NullOr(Schema.String)),
  }),
);
type ActivityRecord = (typeof ActivityRecords.Type)[number];

const androidNotifications =
  Platform.OS === "android"
    ? requireOptionalNativeModule<AndroidNotifications>("AgentRunNotifications")
    : null;

type TrackedActivity = {
  readonly record: ActivityRecord;
  readonly activity: RunActivity;
  readonly stopListening: () => void;
  status: AgentRunProps["status"] | undefined;
  token?: string;
  mayHaveRegistration: boolean;
  requestedToken: string | null | undefined;
  nativeWrite: Promise<void>;
  ending: boolean;
};

type AppSnapshot = {
  readonly environments: readonly SavedEnvironment[];
  readonly connections: Readonly<Record<string, ConnectionSnapshot | undefined>>;
  readonly pushEnabled: boolean | undefined;
};

function threadUrl(environmentId: string, threadId: string) {
  return `kingscode://thread/${environmentId}/${threadId}`;
}

function findThread(
  connections: AppSnapshot["connections"],
  environmentId: string,
  threadId: string,
) {
  const connection = connections[environmentId];
  if (connection?.status !== "connected") return undefined;
  return (
    connection.shell?.threads.find(({ id }) => id === threadId) ??
    connection.shell?.archivedThreads.find(({ id }) => id === threadId)
  );
}

function trackActivities(
  factory: RunFactory,
  records: readonly ActivityRecord[],
  current: () => AppSnapshot,
) {
  const tracked = new Map<string, TrackedActivity>();
  const daemonWrites = new Map<string, Promise<void>>();
  let storageWrite = Promise.resolve();

  function save() {
    const records = JSON.stringify([...tracked.values()].map(({ record }) => record));
    storageWrite = storageWrite
      .then(() => AsyncStorage.setItem(STORAGE_KEY, records))
      .catch(() => {});
  }

  function writeToken(
    url: string,
    entry: TrackedActivity,
    environment: SavedEnvironment,
    token: string | null,
  ) {
    entry.requestedToken = token;
    // The daemon keys registration by thread, so DELETE and replacement POST must stay in order.
    const write = (daemonWrites.get(url) ?? Promise.resolve()).then(async () => {
      if (token !== null) {
        if (entry.ending || !current().pushEnabled || entry.token !== token) {
          if (entry.requestedToken === token) entry.requestedToken = undefined;
          return;
        }
        entry.mayHaveRegistration = true;
      }
      if (
        await updateDaemonLiveActivityRegistration(environment, entry.record.threadId, token).catch(
          () => false,
        )
      ) {
        if (token === null) entry.mayHaveRegistration = false;
        return;
      }
      if (entry.requestedToken === token) entry.requestedToken = undefined;
    });
    daemonWrites.set(url, write);
    void write.then(() => {
      if (daemonWrites.get(url) === write) daemonWrites.delete(url);
    });
  }

  function syncToken(url: string, entry: TrackedActivity, environment: SavedEnvironment) {
    const { pushEnabled } = current();
    const token = pushEnabled
      ? entry.token
      : pushEnabled === false && entry.mayHaveRegistration
        ? null
        : undefined;
    if (token !== undefined && token !== entry.requestedToken)
      writeToken(url, entry, environment, token);
  }

  function attach(record: ActivityRecord, activity: RunActivity, restored: boolean) {
    const url = threadUrl(record.environmentId, record.threadId);
    function acceptToken(token: string) {
      if (tracked.get(url) !== entry || entry.ending) return;
      entry.token = token;
      const environment = current().environments.find(({ id }) => id === record.environmentId);
      if (environment) syncToken(url, entry, environment);
    }
    const listener = activity.addPushTokenListener?.(({ pushToken }) => acceptToken(pushToken));
    const entry: TrackedActivity = {
      record,
      activity,
      stopListening: () => listener?.remove(),
      status: restored ? undefined : "running",
      mayHaveRegistration: restored,
      requestedToken: undefined,
      nativeWrite: Promise.resolve(),
      ending: false,
    };
    tracked.set(url, entry);
    // The initial token can arrive before JavaScript has attached its listener.
    void activity
      .getPushToken()
      .then((token) => {
        if (entry.token === undefined && token) acceptToken(token);
      })
      .catch(() => {});
    return entry;
  }

  function remove(url: string, entry: TrackedActivity) {
    entry.stopListening();
    tracked.delete(url);
    save();
  }

  function reconcile() {
    if (AppState.currentState !== "active") return;
    const { environments, connections } = current();
    for (const [url, entry] of tracked) {
      if (entry.ending) continue;
      const { environmentId, threadId, startedAt, previousTerminalRunId } = entry.record;
      const environment = environments.find(({ id }) => id === environmentId);
      const thread = findThread(connections, environmentId, threadId);
      const event = thread && agentRunEvent(thread);
      if (
        !environment ||
        (event?.event === "end" && thread?.latestRunId !== previousTerminalRunId)
      ) {
        entry.ending = true;
        const now = new Date();
        entry.nativeWrite = entry.nativeWrite
          .then(() =>
            entry.activity.end(
              environment ? { after: new Date(now.getTime() + 900_000) } : "immediate",
              { status: event?.status === "completed" ? "completed" : "failed", startedAt },
              now,
            ),
          )
          .catch(() => {})
          .then(() => {
            if (environment) writeToken(url, entry, environment, null);
            remove(url, entry);
          });
        continue;
      }
      if (event?.event === "update" && entry.status !== event.status) {
        entry.status = event.status;
        entry.nativeWrite = entry.nativeWrite
          .then(() => entry.activity.update({ status: event.status, startedAt }))
          .catch(() => {
            if (entry.status === event.status) entry.status = undefined;
          });
      }
      syncToken(url, entry, environment);
    }
  }

  function prune() {
    const ids = new Set(factory.getInstances().map((activity) => activity.getId()));
    for (const [url, entry] of tracked) {
      if (!entry.ending && !ids.has(entry.record.id)) remove(url, entry);
    }
  }

  const byId = new Map(records.map((record) => [record.id, record]));
  for (const activity of factory.getInstances()) {
    const record = byId.get(activity.getId());
    if (record) attach(record, activity, true);
  }
  reconcile();

  return {
    start(
      environmentId: string,
      threadId: string,
      previousTerminalRunId: string | null | undefined,
    ) {
      if (
        AppState.currentState !== "active" ||
        !current().environments.some(({ id }) => id === environmentId)
      )
        return;
      prune();
      const url = threadUrl(environmentId, threadId);
      if (tracked.has(url)) return;
      const startedAt = Math.floor(Date.now() / 1_000);
      // Native surfaces check OS permission before starting.
      const activity = factory.start({ status: "running", startedAt }, url);
      if (!activity) return;
      attach(
        {
          id: activity.getId(),
          environmentId,
          threadId,
          startedAt,
          ...(previousTerminalRunId === undefined ? {} : { previousTerminalRunId }),
        },
        activity,
        false,
      );
      save();
      reconcile();
    },
    reconcile,
    resume() {
      prune();
      reconcile();
    },
  };
}

export function useAgentRunActivities(
  { environments, connections, pushEnabled }: AppSnapshot,
  loaded: boolean,
) {
  const latest = useRef({ environments, connections, pushEnabled });
  const tracker = useRef<Promise<ReturnType<typeof trackActivities>>>(undefined);
  useLayoutEffect(() => {
    latest.current = { environments, connections, pushEnabled };
    void tracker.current?.then((activities) => activities.reconcile()).catch(() => {});
  }, [environments, connections, pushEnabled]);

  useEffect(() => {
    if ((!supportsWidgets && !androidNotifications) || !loaded) return;
    tracker.current ??= Promise.all([
      androidNotifications
        ? createAndroidRunFactory(androidNotifications)
        : import("./widgets/AgentRun.tsx").then(({ default: factory }) => factory),
      AsyncStorage.getItem(STORAGE_KEY)
        .then((value) =>
          value ? Schema.decodeUnknownSync(ActivityRecords)(JSON.parse(value)) : [],
        )
        .catch(() => []),
    ]).then(([factory, records]) => trackActivities(factory, records, () => latest.current));
    void tracker.current.catch(() => {});
    return subscribeAppActive((active) => {
      if (active) void tracker.current?.then((activities) => activities.resume()).catch(() => {});
    });
  }, [loaded]);

  return useCallback((environmentId: string, threadId: string) => {
    // An acknowledged send can precede its shell update. Ignore the previous run's terminal state.
    const thread = findThread(latest.current.connections, environmentId, threadId);
    const previousTerminalRunId =
      thread && agentRunEvent(thread)?.event === "end" ? thread.latestRunId : undefined;
    return () => {
      void tracker.current
        ?.then((activities) => activities.start(environmentId, threadId, previousTerminalRunId))
        .catch(() => {});
    };
  }, []);
}
