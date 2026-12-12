// Map Android notifications to the shared foreground run tracker.
import type { LiveActivity } from "expo-widgets";
import type { AgentRunProps } from "./agentRunStatus.ts";

export type RunActivity = Pick<
  LiveActivity<AgentRunProps>,
  "getId" | "update" | "end" | "getPushToken"
> &
  Partial<Pick<LiveActivity<AgentRunProps>, "addPushTokenListener">>;

export type RunFactory = {
  start(props: AgentRunProps, url: string): RunActivity | null;
  getInstances(): RunActivity[];
};

export type AndroidNotifications = {
  start(url: string, startedAtSeconds: number): string | null;
  activeIds(): string[];
  update(id: string, status: AgentRunProps["status"] | "dismiss"): Promise<void>;
};

/** Adapt system tray entries to the same lifecycle and registration queue as ActivityKit. */
export function createAndroidRunFactory(native: AndroidNotifications): RunFactory {
  function activity(id: string): RunActivity {
    return {
      getId: () => id,
      // This is a per-run routing ID. Only usePushAlerts handles the device credential.
      getPushToken: async () => `fcm:${id}`,
      update: ({ status }) => native.update(id, status),
      end: (policy, props) =>
        native.update(id, policy === "immediate" || !props ? "dismiss" : props.status),
    };
  }
  return {
    start({ startedAt }, url) {
      const id = native.start(url, startedAt);
      return id ? activity(id) : null;
    },
    getInstances: () => native.activeIds().map(activity),
  };
}
