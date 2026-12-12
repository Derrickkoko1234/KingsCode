import type { ServerConfig } from "@t3tools/contracts";
import { isRunningInExpoGo } from "expo";
import type { Widget } from "expo-widgets";
import { useCallback, useEffect, useRef, useState } from "react";
import { AppState, Platform } from "react-native";
import type { OfflineShell } from "./offlineSnapshots.ts";
import type { SavedEnvironment } from "./savedEnvironments.ts";
import type { ConnectionSnapshot } from "./watchEnvironment.ts";
import type { ThreadSession } from "./watchThread.ts";
import {
  buildAgentsWidgetSnapshot,
  buildUsageWidgetSnapshot,
  type AgentsWidgetSnapshot,
  type UsageWidgetSnapshot,
} from "./widgetSnapshots.ts";

export const supportsWidgets = Platform.OS === "ios" && !isRunningInExpoGo();

export function WidgetSnapshots({
  environments,
  connections,
  browserShells,
}: {
  readonly environments: readonly SavedEnvironment[];
  readonly connections: Readonly<Record<string, ConnectionSnapshot | undefined>>;
  readonly browserShells: ReadonlyMap<string, { readonly data: OfflineShell | undefined }>;
}) {
  const [configs, setConfigs] = useState<ReadonlyMap<string, ServerConfig>>(new Map());
  const recordConfig = useCallback((id: string, config: ServerConfig) => {
    setConfigs((previous) => new Map(previous).set(id, config));
  }, []);
  const written = useRef({ agents: "", usage: "" });
  const [widgets, setWidgets] = useState<{
    agents: Widget<AgentsWidgetSnapshot>;
    usage: Widget<UsageWidgetSnapshot>;
  }>();

  useEffect(() => {
    let current = true;
    void Promise.all([import("./widgets/Agents.tsx"), import("./widgets/Usage.tsx")])
      .then(([{ default: agents }, { default: usage }]) => {
        if (current) setWidgets({ agents, usage });
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, []);

  useEffect(() => {
    if (!widgets) return;
    const { agents: agentsWidget, usage: usageWidget } = widgets;
    const agents = buildAgentsWidgetSnapshot(
      environments.map(({ id }) => browserShells.get(id)?.data),
    );
    const machines = environments.map(({ id, label }) => ({
      id,
      label,
      config: configs.get(id) ?? null,
    }));
    // Keep the last quota widget timeline until a paired machine reports after launch.
    const hasUsage = machines.length === 0 || machines.some(({ config }) => config !== null);
    function publish(force: boolean) {
      const usage = buildUsageWidgetSnapshot(machines, Date.now());
      const next = { agents: JSON.stringify(agents), usage: JSON.stringify(usage) };
      try {
        if (force || written.current.agents !== next.agents) {
          agentsWidget.updateSnapshot(agents);
          written.current.agents = next.agents;
        }
        if (hasUsage && (force || written.current.usage !== next.usage)) {
          usageWidget.updateSnapshot(usage);
          written.current.usage = next.usage;
        }
      } catch {
        // WidgetKit can be unavailable even when the app is running on iOS.
      }
    }

    publish(false);
    const subscription = AppState.addEventListener("change", (state) => {
      if (state === "background") publish(true);
    });
    return () => subscription.remove();
  }, [browserShells, configs, environments, widgets]);

  return environments.map(({ id }) => {
    const session = connections[id]?.threadSession;
    return (
      session && (
        <WidgetUsageSubscription key={id} id={id} session={session} recordConfig={recordConfig} />
      )
    );
  });
}

function WidgetUsageSubscription({
  id,
  session,
  recordConfig,
}: {
  readonly id: string;
  readonly session: ThreadSession;
  readonly recordConfig: (id: string, config: ServerConfig) => void;
}) {
  useEffect(
    () => session.subscribeServerConfig((config) => recordConfig(id, config)),
    [id, recordConfig, session],
  );
  return null;
}
