import {
  EnvironmentId,
  type ServerConfig,
  type ServerProviderUsageWindow,
} from "@t3tools/contracts";
import {
  collectHttpQuotaSources,
  collectLimitAccounts,
  collectLimitPools,
  displayLimitWindows,
  type LimitPresentations,
  type LimitPoolWindow,
  nextLimitPoolRefill,
} from "@t3tools/shared/usageLimits";
import {
  collectExternalUsageLinks,
  collectLimitNotices,
  formatDuration,
  formatResetsIn,
} from "@t3tools/shared/usageLimitsCopy";

type UsageMachine = {
  readonly id: string;
  readonly label: string;
  readonly config: Pick<ServerConfig, "providers" | "usageLimitSources"> | null;
};

/** Combines live reports by login and provider using the same quota pools as web. */
export function presentUsage(machines: readonly UsageMachine[], now: number) {
  const presentations: LimitPresentations = new Map(
    machines.map(({ id, label, config }) => [
      EnvironmentId.make(id),
      { entry: { target: { label } }, serverConfig: config },
    ]),
  );
  return {
    pools: collectLimitPools(collectLimitAccounts(presentations), now).map((pool) => ({
      ...pool,
      windows: displayLimitWindows(pool),
    })),
    quotaSources: collectHttpQuotaSources(presentations),
    notices: collectLimitNotices(presentations),
    externalLinks: collectExternalUsageLinks(presentations),
  };
}

export type ProviderLogoKind = "codex" | "claude" | "opencode" | "antigravity";

// Normalized id prefixes, so instance and registry ids such as `codex_work`, `claude-acp`,
// `opencode-go` or `antigravity-acp` keep their brand. Plain `openai` is the Codex brand too,
// but `openaiCompatible` endpoints are unbranded.
const PROVIDER_LOGO_PREFIXES: readonly (readonly [string, ProviderLogoKind])[] = [
  ["codex", "codex"],
  ["claude", "claude"],
  ["opencode", "opencode"],
  ["antigravity", "antigravity"],
];

/** Picks the bundled brand logo for a provider driver or custom id, or null when it has none. */
export function providerLogoKind(driver: string): ProviderLogoKind | null {
  const normalized = driver.toLowerCase().replace(/[^a-z0-9]/g, "");
  if (normalized === "openai") return "codex";
  return PROVIDER_LOGO_PREFIXES.find(([prefix]) => normalized.startsWith(prefix))?.[1] ?? null;
}

/** Shows the next refill of pooled quota even if some accounts still have headroom. */
export function nextUsageRefill(window: LimitPoolWindow, now: number) {
  const refill = nextLimitPoolRefill(window, now);
  if (!refill) return null;
  const delay = refill.at - now;
  return delay < 60_000 ? "in less than 1m" : `in ${formatDuration(delay)}`;
}

/** Shows when the window resets, including when an exhausted provider gives no reset time. */
export function limitWindowResetText(window: ServerProviderUsageWindow, now: number) {
  return (
    formatResetsIn(window, now) ?? (window.usedPercent >= 100 ? "Reset time unavailable" : null)
  );
}
