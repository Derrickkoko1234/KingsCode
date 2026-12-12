import assert from "node:assert/strict";
import { test } from "node:test";
import {
  ProviderDriverKind,
  ProviderInstanceId,
  UsageLimitSourceId,
  type ServerProvider,
} from "@t3tools/contracts";
import { limitWindowResetText, nextUsageRefill, presentUsage, providerLogoKind } from "./usage.ts";

const now = Date.parse("2026-12-11T12:00:00Z");
const window = {
  id: "five_hour",
  kind: "session",
  label: "5-hour",
  resetsAt: "2026-12-11T14:05:00Z",
} as const;

function provider(email: string, usedPercent: number, checkedAt: string): ServerProvider {
  return {
    instanceId: ProviderInstanceId.make("codex"),
    driver: ProviderDriverKind.make("codex"),
    enabled: true,
    installed: true,
    version: null,
    status: "ready",
    auth: { status: "authenticated", email },
    checkedAt,
    models: [],
    slashCommands: [],
    skills: [],
    usageLimits: { checkedAt, windows: [{ ...window, usedPercent }] },
  };
}

test("pools distinct accounts and uses the freshest reading for a login shared by two machines", () => {
  const usage = presentUsage(
    [
      {
        id: "laptop",
        label: "Laptop",
        config: { providers: [provider("me@example.test", 20, "2026-12-11T11:00:00Z")] },
      },
      {
        id: "dev",
        label: "Dev VM",
        config: {
          providers: [
            provider("ME@example.test", 100, "2026-12-11T11:50:00Z"),
            provider("other@example.test", 40, "2026-12-11T11:50:00Z"),
          ],
        },
      },
      { id: "offline", label: "Offline", config: null },
    ],
    now,
  );
  assert.equal(usage.pools.length, 1);
  const [pool] = usage.pools;
  assert.equal(pool!.accounts.length, 2);
  const shared = pool!.accounts.find(({ email }) => email?.toLowerCase() === "me@example.test");
  assert.equal(shared?.limits.windows[0]?.usedPercent, 100);
  assert.deepEqual(shared?.environments.map(({ label }) => label).sort(), ["Dev VM", "Laptop"]);

  const [pooled] = pool!.windows;
  assert.equal(pooled?.remainingPercent, 30);
  assert.equal(pooled?.members.filter(({ window }) => window.usedPercent >= 100).length, 1);
  assert.equal(nextUsageRefill(pooled!, now), "in 2h 5m");
  assert.equal(nextUsageRefill(pooled!, Date.parse(window.resetsAt) + 1), null);
});

test("formats the clock for an exhausted limit through its reset", () => {
  const exhausted = { ...window, usedPercent: 100 };
  const reset = Date.parse(window.resetsAt);
  assert.equal(limitWindowResetText(exhausted, now), "resets in 2h 5m");
  assert.equal(limitWindowResetText(exhausted, reset - 30_000), "Resets momentarily");
  assert.equal(limitWindowResetText(exhausted, reset + 1), "resets now");
  assert.equal(
    limitWindowResetText({ ...exhausted, resetsAt: undefined }, now),
    "Reset time unavailable",
  );
});

test("keeps quota sources scoped to their reporting machine", () => {
  const source = {
    id: UsageLimitSourceId.make("quota"),
    kind: "http",
    label: "Shared quota",
    checkedAt: "2026-12-11T11:50:00Z",
    accounts: [],
    quotaAccounts: [
      { id: "account", label: "Account", windows: [{ ...window, usedPercent: 100 }] },
    ],
  } as const;
  const usage = presentUsage(
    [
      { id: "dev", label: "Dev VM", config: { providers: [], usageLimitSources: [source] } },
      { id: "offline", label: "Offline", config: null },
    ],
    now,
  );
  assert.deepEqual(
    usage.quotaSources.map(({ key, label }) => [key, label]),
    [["dev:quota", "Dev VM · Shared quota"]],
  );
});

test("matches provider logos by driver, alias and custom instance or registry id", () => {
  const cases = [
    ["codex", "codex"],
    ["openai", "codex"],
    ["codex_work", "codex"],
    ["codex-acp", "codex"],
    ["claudeAgent", "claude"],
    ["claude", "claude"],
    ["Claude Code", "claude"],
    ["claude-acp", "claude"],
    ["opencode", "opencode"],
    ["opencode-go", "opencode"],
    ["OpenCode_v2", "opencode"],
    ["antigravity", "antigravity"],
    ["antigravity-acp", "antigravity"],
    ["openaiCompatible", null],
    ["cursor", null],
    ["my-codex", null],
    ["", null],
  ] as const;
  for (const [driver, logo] of cases) assert.equal(providerLogoKind(driver), logo, driver);
});
