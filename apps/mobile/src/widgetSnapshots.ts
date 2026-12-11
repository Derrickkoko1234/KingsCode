import { PROVIDER_DISPLAY_NAMES } from "@t3tools/contracts";
import { getThreadStatus, isLiveThread } from "./inbox.ts";
import type { OfflineShell } from "./offlineSnapshots.ts";
import { presentUsage } from "./usage.ts";

export type AgentsWidgetSnapshot = {
  readonly running: number;
  readonly needsAction: number;
  readonly titles: readonly string[];
};

export function buildAgentsWidgetSnapshot(
  shells: readonly (Pick<OfflineShell, "threads"> | undefined)[],
): AgentsWidgetSnapshot {
  let running = 0;
  const needsAction: OfflineShell["threads"][number][] = [];
  for (const shell of shells) {
    for (const thread of shell?.threads ?? []) {
      if (!isLiveThread(thread)) continue;
      const { section } = getThreadStatus(thread);
      if (section === "Active Now") running += 1;
      if (section === "Needs Action") needsAction.push(thread);
    }
  }
  needsAction.sort(
    (left, right) => right.updatedAt.epochMilliseconds - left.updatedAt.epochMilliseconds,
  );
  return {
    running,
    needsAction: needsAction.length,
    titles: needsAction.slice(0, 3).map(({ title }) => title),
  };
}

export type UsageWidgetSnapshot = {
  readonly limits: readonly {
    readonly driver: string;
    readonly provider: string;
    readonly window: string;
    readonly remaining: number;
  }[];
};

export function buildUsageWidgetSnapshot(
  machines: Parameters<typeof presentUsage>[0],
  now: number,
): UsageWidgetSnapshot {
  const { pools } = presentUsage(machines, now);
  const limits = pools.flatMap(({ driver, accounts, windows }) => {
    // Show each provider's tightest window so one provider cannot fill the widget.
    const window = windows.reduce<(typeof windows)[number] | undefined>(
      (tightest, candidate) =>
        !tightest || candidate.remainingPercent < tightest.remainingPercent ? candidate : tightest,
      undefined,
    );
    return window
      ? [
          {
            driver,
            provider: PROVIDER_DISPLAY_NAMES[driver] ?? accounts[0]?.displayName ?? driver,
            window: window.label,
            remaining: window.remainingPercent,
          },
        ]
      : [];
  });
  limits.sort((left, right) => left.remaining - right.remaining);
  return { limits: limits.slice(0, 6) };
}
