/**
 * Scheduled tasks, automations, and workflows: the KingsCode adapter's half.
 *
 * The UI's contracts (`@t3tools/contracts`) describe these in camelCase with `IsoDateTime`
 * strings; the daemon answers in the shapes generated from `crates/protocol`. This module maps
 * one to the other and opens the daemon's change streams as Effect streams, so
 * `kingsCodeAdapter.ts` only calls into it.
 */
import type { ScheduledTaskListResult, ScheduledTask } from "@t3tools/contracts";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";

/** The daemon client surface this module needs, so it stays testable without a socket. */
export interface AutomationDaemonClient {
  readonly request: <T>(method: string, params: unknown) => Promise<T>;
  readonly subscribeTopic: (topic: string, listener: (payload: unknown) => void) => () => void;
  readonly onConnectionStateChange?: (
    listener: (state: "connected" | "connecting" | "disconnected") => void,
  ) => () => void;
}

/** The daemon's task shape, as generated from `crates/protocol`. */
export interface DaemonScheduledTask {
  readonly id: string;
  readonly title: string;
  readonly prompt: string;
  readonly enabled: boolean;
  readonly schedule: DaemonSchedule;
  readonly projectId: string;
  readonly threadId: string | null;
  readonly threadMode: "new_thread" | "continue" | "fresh_session";
  readonly modelSelection: { readonly agentId: string; readonly model: string | null };
  readonly runtimeMode: string;
  readonly interactionMode: string;
  readonly createdBy: string;
  readonly creationSource: string;
  readonly createdAt: string;
  readonly updatedAt: string;
  readonly nextRunAt: string | null;
  readonly lastRunAt: string | null;
  readonly lastRunStatus: "never" | "running" | "succeeded" | "failed";
  readonly lastRunError: string | null;
  readonly runCount: number;
  readonly webhook: {
    readonly path: string;
    readonly url: string | null;
    readonly hasSecret: boolean;
  } | null;
  readonly blockedByPolicy: string | null;
  readonly workspaceStrategy?: unknown;
}

export type DaemonSchedule =
  | { readonly type: "interval"; readonly everyMs: number }
  | { readonly type: "fixed_time"; readonly timeOfDay: string; readonly weekdays: Array<number> }
  | { readonly type: "once"; readonly runAt: string }
  | {
      readonly type: "webhook";
      readonly signature?: {
        readonly header: string;
        readonly encoding: string;
        readonly prefix: string;
      } | null;
      readonly maxDeliveryAgeMinutes?: number | null;
      readonly dedupe?: unknown;
      readonly filters?: ReadonlyArray<unknown> | null;
    };

/**
 * The daemon sends unset webhook `dedupe`/`filters` as `null`; the UI's contract has them
 * optional (absent), so drop the nulls.
 */
function mapDaemonSchedule(schedule: DaemonSchedule): ScheduledTask["schedule"] {
  if (schedule.type !== "webhook") return schedule as ScheduledTask["schedule"];
  const { dedupe, filters, signature, maxDeliveryAgeMinutes } = schedule;
  return {
    type: "webhook",
    signature: signature ?? null,
    maxDeliveryAgeMinutes: maxDeliveryAgeMinutes ?? null,
    ...(dedupe === null || dedupe === undefined ? {} : { dedupe }),
    ...(filters === null || filters === undefined ? {} : { filters }),
  } as ScheduledTask["schedule"];
}

export interface DaemonScheduledTaskListResult {
  readonly tasks: ReadonlyArray<DaemonScheduledTask>;
  readonly timeZone?: string | null;
}

/** Maps one daemon task onto the UI's contract. */
export function mapDaemonScheduledTask(task: DaemonScheduledTask): ScheduledTask {
  return {
    id: task.id as ScheduledTask["id"],
    title: task.title,
    prompt: task.prompt,
    enabled: task.enabled,
    schedule: mapDaemonSchedule(task.schedule),
    projectId: task.projectId as ScheduledTask["projectId"],
    threadId: task.threadId as ScheduledTask["threadId"],
    threadMode: task.threadMode,
    workspaceStrategy: (isWorkspaceStrategy(task.workspaceStrategy)
      ? task.workspaceStrategy
      : { type: "root" }) as ScheduledTask["workspaceStrategy"],
    modelSelection: {
      instanceId: task.modelSelection.agentId,
      model: task.modelSelection.model ?? "",
    } as ScheduledTask["modelSelection"],
    runtimeMode: task.runtimeMode as ScheduledTask["runtimeMode"],
    interactionMode: task.interactionMode as ScheduledTask["interactionMode"],
    createdBy: task.createdBy as ScheduledTask["createdBy"],
    creationSource: task.creationSource as ScheduledTask["creationSource"],
    createdAt: task.createdAt as ScheduledTask["createdAt"],
    updatedAt: task.updatedAt as ScheduledTask["updatedAt"],
    nextRunAt: task.nextRunAt as ScheduledTask["nextRunAt"],
    lastRunAt: task.lastRunAt as ScheduledTask["lastRunAt"],
    lastRunStatus: task.lastRunStatus,
    lastRunError: task.lastRunError,
    runCount: task.runCount,
    ...(task.webhook === null ? {} : { webhook: task.webhook }),
  };
}

function isWorkspaceStrategy(value: unknown): value is { readonly type: string } {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { readonly type?: unknown }).type === "string"
  );
}

/** Maps the daemon's list result onto the UI's. */
export function mapDaemonScheduledTasks(
  result: DaemonScheduledTaskListResult,
): ScheduledTaskListResult {
  return {
    tasks: result.tasks.map(mapDaemonScheduledTask),
    ...(result.timeZone === null || result.timeZone === undefined
      ? {}
      : { timeZone: result.timeZone }),
  };
}

/**
 * The daemon's change stream for a topic, as an Effect stream. The daemon answers the first
 * request with a snapshot and then pushes changes on the topic; a reconnect re-requests the
 * snapshot, since a socket that dropped may have missed changes.
 */
export function daemonTopicStream<A>(options: {
  readonly client: AutomationDaemonClient;
  readonly topic: string;
  readonly method: string;
  readonly params: unknown;
  readonly mapSnapshot: (raw: unknown) => A;
  readonly mapUpdate: (raw: unknown) => A | null;
  /** A full topic snapshot received during the request supersedes its initial response. */
  readonly fullSnapshotUpdates?: boolean;
}): Stream.Stream<A, Error> {
  return Stream.callback<A, Error>((queue) => {
    let active = true;
    let updateCount = 0;
    const fail = (error: unknown) => {
      if (!active) return;
      active = false;
      Queue.failCauseUnsafe(
        queue,
        Cause.fail(error instanceof Error ? error : new Error(String(error))),
      );
    };
    const listen = () =>
      options.client.subscribeTopic(options.topic, (raw) => {
        if (!active) return;
        const mapped = options.mapUpdate(raw);
        if (mapped !== null) {
          updateCount += 1;
          Queue.offerUnsafe(queue, mapped);
        }
      });
    let unlisten = listen();
    const requestSnapshot = () => {
      const updatesAtRequest = updateCount;
      void options.client
        .request<unknown>(options.method, options.params)
        .then((raw) => {
          if (!active || (options.fullSnapshotUpdates && updateCount !== updatesAtRequest)) return;
          Queue.offerUnsafe(queue, options.mapSnapshot(raw));
        })
        .catch(fail);
    };
    requestSnapshot();
    // A dropped socket misses changes, so ask again on reconnect. The listener also hears the
    // current state at once; only a "connected" after a drop is a reconnect.
    let dropped = false;
    const unlistenConnection =
      options.client.onConnectionStateChange?.((state) => {
        if (!active) return;
        if (state !== "connected") {
          dropped = true;
          return;
        }
        if (!dropped) return;
        dropped = false;
        unlisten();
        unlisten = listen();
        requestSnapshot();
      }) ?? (() => undefined);
    // Stream.callback runs the returned effect at startup. Register cleanup with its scope.
    return Effect.addFinalizer(() =>
      Effect.sync(() => {
        active = false;
        unlisten();
        unlistenConnection();
      }),
    );
  });
}

/** The daemon's upsert payload, as generated from `crates/protocol`. */
export interface DaemonScheduledTaskUpsertInput {
  readonly id?: string;
  readonly requireExisting?: boolean;
  readonly title: string;
  readonly prompt: string;
  readonly enabled: boolean;
  readonly schedule: DaemonSchedule;
  readonly projectId: string;
  readonly threadId?: string | null;
  readonly unbindThread?: boolean;
  readonly threadMode?: "new_thread" | "continue" | "fresh_session";
  readonly workspaceStrategy?: unknown;
  readonly modelSelection: {
    readonly agentId: string;
    readonly model: string | null;
    readonly instanceId?: string;
  };
  readonly runtimeMode: string;
  readonly interactionMode: string;
  readonly creationSource?: string;
}

/** The UI's upsert input, loosely typed so this module does not depend on every contract. */
export interface UiScheduledTaskUpsertInput {
  readonly id?: string;
  readonly requireExisting?: boolean;
  readonly title: string;
  readonly prompt: string;
  readonly enabled: boolean;
  readonly schedule: {
    readonly type: "interval" | "fixed_time" | "once" | "webhook";
    readonly everyMs?: number;
    readonly timeOfDay?: string;
    readonly weekdays?: ReadonlyArray<number>;
    readonly runAt?: string;
  };
  readonly projectId: string;
  readonly threadId?: string | null;
  readonly unbindThread?: boolean;
  readonly threadMode?: "new_thread" | "continue" | "fresh_session";
  readonly workspaceStrategy?: unknown;
  readonly modelSelection: {
    readonly instanceId: string;
    readonly model: string;
    readonly options?: unknown;
  };
  readonly runtimeMode: string;
  readonly interactionMode: string;
  readonly creationSource?: string;
}

/**
 * Maps the UI's upsert input onto the daemon's. The daemon names the agent `agentId` and knows
 * only the four schedule kinds; a webhook save keeps its signature fields daemon-side, which
 * this daemon ignores.
 */
export function toDaemonUpsertInput(
  input: UiScheduledTaskUpsertInput,
): DaemonScheduledTaskUpsertInput {
  return {
    ...(input.id === undefined ? {} : { id: input.id }),
    ...(input.requireExisting === undefined ? {} : { requireExisting: input.requireExisting }),
    title: input.title,
    prompt: input.prompt,
    enabled: input.enabled,
    schedule: input.schedule as DaemonSchedule,
    projectId: input.projectId,
    ...(input.threadId === undefined ? {} : { threadId: input.threadId }),
    ...(input.unbindThread === undefined ? {} : { unbindThread: input.unbindThread }),
    ...(input.threadMode === undefined ? {} : { threadMode: input.threadMode }),
    ...(input.workspaceStrategy === undefined
      ? {}
      : { workspaceStrategy: input.workspaceStrategy }),
    modelSelection: {
      agentId: input.modelSelection.instanceId,
      model: input.modelSelection.model === "" ? null : input.modelSelection.model,
      instanceId: input.modelSelection.instanceId,
    },
    runtimeMode: input.runtimeMode,
    interactionMode: input.interactionMode,
    ...(input.creationSource === undefined ? {} : { creationSource: input.creationSource }),
  };
}

/** Which RPC methods this module answers, for `WIRED_RPC_METHODS`. */
export const AUTOMATION_RPC_METHODS: ReadonlyArray<string> = [
  "scheduledTasks.subscribe",
  "scheduledTasks.upsert",
  "scheduledTasks.setEnabled",
  "scheduledTasks.delete",
  "scheduledTasks.runNow",
  "scheduledTasks.rotateWebhookToken",
  "scheduledTasks.listWebhookDeliveries",
  "scheduledTasks.getWebhookDelivery",
  "workflows.subscribe",
  "workflows.counts",
  "workflows.get",
  "workflows.about",
  "workflows.answer",
  "workflows.resume",
  "workflows.cancel",
  "workflows.getDefinition",
  "workflows.saveDefinition",
  "workflows.deleteDefinition",
];

/** The daemon topic each stream method listens on; every topic payload is a full snapshot. */
const STREAM_TOPICS: ReadonlyMap<string, string> = new Map([
  ["scheduledTasks.subscribe", "scheduledTasks"],
  ["workflows.subscribe", "workflows"],
  ["workflows.counts", "workflowCounts"],
]);

/** Scheduled-task methods whose result is `{ task }` in the daemon's shape. */
const TASK_RESULT_METHODS: ReadonlySet<string> = new Set([
  "scheduledTasks.upsert",
  "scheduledTasks.setEnabled",
  "scheduledTasks.runNow",
  "scheduledTasks.rotateWebhookToken",
]);

function toError(cause: unknown): Error {
  return cause instanceof Error ? cause : new Error(String(cause));
}

class AutomationRequestError extends Schema.TaggedError<
  AutomationRequestError,
  { readonly brand: unique symbol }
>()("AutomationRequestError", { cause: Schema.Unknown }) {}

/**
 * Answers one of {@link AUTOMATION_RPC_METHODS}: a stream for the subscription methods, an
 * Effect for the rest, with payloads and results mapped between the UI's contracts and the
 * daemon's shapes.
 */
export function invokeAutomationRpc(
  client: AutomationDaemonClient,
  method: string,
  payload: unknown,
): Stream.Stream<unknown, Error> | Effect.Effect<unknown, Error> {
  const topic = STREAM_TOPICS.get(method);
  if (topic !== undefined) {
    const map =
      method === "scheduledTasks.subscribe"
        ? (raw: unknown): unknown => mapDaemonScheduledTasks(raw as DaemonScheduledTaskListResult)
        : (raw: unknown): unknown => raw;
    return daemonTopicStream<unknown>({
      client,
      topic,
      method,
      params: payload ?? {},
      mapSnapshot: map,
      mapUpdate: map,
    });
  }
  const params =
    method === "scheduledTasks.upsert"
      ? toDaemonUpsertInput(payload as UiScheduledTaskUpsertInput)
      : payload;
  return Effect.tryPromise({
    try: () => client.request<unknown>(method, params),
    catch: (cause) => new AutomationRequestError({ cause }),
  }).pipe(
    // Preserve the original daemon error at the adapter boundary.
    Effect.mapError((error) => toError(error.cause)),
    Effect.map((result) =>
      TASK_RESULT_METHODS.has(method)
        ? { task: mapDaemonScheduledTask((result as { readonly task: DaemonScheduledTask }).task) }
        : result,
    ),
  );
}
