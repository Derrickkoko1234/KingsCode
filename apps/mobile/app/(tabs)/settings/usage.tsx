import { refreshUsageLimits } from "@t3tools/client-runtime/state/usage";
import { EnvironmentId, PROVIDER_DISPLAY_NAMES, type ServerConfig } from "@t3tools/contracts";
import { remainingPercent } from "@t3tools/shared/usageLimits";
import { useIsFocused } from "expo-router";
import { useCallback, useEffect, useRef, useState } from "react";
import { Linking, RefreshControl, ScrollView, StyleSheet, Text, View } from "react-native";

import {
  BrowserRow,
  browserStyles,
  ConnectionIndicator,
  IconTile,
  spacing,
  useBrowserColors,
} from "../../../src/browserRows.tsx";
import { MeterBar } from "../../../src/meterBar.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";
import { ProviderLogo } from "../../../src/providerLogo.tsx";
import { limitWindowResetText, nextUsageRefill, presentUsage } from "../../../src/usage.ts";
import type { ThreadSession } from "../../../src/watchThread.ts";

type UsageSnapshot = {
  readonly session: ThreadSession;
  readonly config: ServerConfig | null;
};

export default function UsageScreen() {
  const colors = useBrowserColors();
  const focused = useIsFocused();
  const { environments, connections, isLoading, storageError } = useMobileEnvironments();
  const [snapshots, setSnapshots] = useState<ReadonlyMap<string, UsageSnapshot>>(new Map());
  const [now, setNow] = useState(Date.now);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const refreshPending = useRef(false);

  const recordConfig = useCallback((id: string, snapshot: UsageSnapshot | undefined) => {
    setSnapshots((previous) => {
      const next = new Map(previous);
      if (snapshot) next.set(id, snapshot);
      else next.delete(id);
      return next;
    });
  }, []);

  useEffect(() => {
    if (!focused) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 15_000);
    return () => clearInterval(timer);
  }, [focused]);

  const machines = environments.map(({ id, label }) => {
    const connection = connections[id];
    const session = connection?.threadSession;
    const reading = snapshots.get(id);
    return {
      id,
      label,
      status: connection?.status,
      session,
      config: session && reading?.session === session ? reading.config : null,
      failed: session && reading?.session === session && reading.config === null,
    };
  });
  const connected = machines.flatMap((machine) =>
    machine.session ? [{ ...machine, session: machine.session }] : [],
  );
  const { pools, quotaSources, notices, externalLinks } = presentUsage(machines, now);
  const anyReported =
    pools.length > 0 || quotaSources.length > 0 || notices.length > 0 || externalLinks.length > 0;

  async function refresh() {
    if (refreshPending.current || connected.length === 0) return;
    refreshPending.current = true;
    setRefreshing(true);
    setRefreshError(null);
    try {
      const results = await Promise.allSettled(
        connected.map(({ id, session }) =>
          refreshUsageLimits(EnvironmentId.make(id), session.refreshUsageProviders),
        ),
      );
      const failed = connected.filter((_, index) => results[index]?.status === "rejected");
      if (failed.length > 0) {
        setRefreshError(
          `Could not refresh limits on ${failed.map(({ label }) => label).join(", ")}.`,
        );
      }
    } finally {
      refreshPending.current = false;
      setNow(Date.now());
      setRefreshing(false);
    }
  }

  return (
    <ScrollView
      contentInsetAdjustmentBehavior="automatic"
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={browserStyles.content}
      refreshControl={
        connected.length > 0 ? (
          <RefreshControl refreshing={refreshing} onRefresh={() => void refresh()} />
        ) : undefined
      }
    >
      {focused &&
        machines.map(
          ({ id, session }) =>
            session && (
              <UsageSubscription key={id} id={id} session={session} recordConfig={recordConfig} />
            ),
        )}
      {storageError || refreshError ? (
        <Text accessibilityRole="alert" style={[styles.note, { color: colors.danger }]}>
          {storageError ?? refreshError}
        </Text>
      ) : null}
      {!anyReported && (
        <Text style={[browserStyles.empty, { color: colors.muted }]}>
          {isLoading
            ? "Loading paired computers…"
            : environments.length === 0
              ? "Pair a computer to see provider limits."
              : connected.length === 0
                ? "Provider limits will appear when a computer connects."
                : connected.some(({ config, failed }) => config === null && !failed)
                  ? "Loading provider limits…"
                  : connected.some(({ config }) => config !== null)
                    ? "No connected computer reports subscription limits."
                    : "Provider limits are unavailable."}
        </Text>
      )}
      {pools.map(({ driver, accounts, windows }) => (
        <View key={driver} style={[styles.card, { backgroundColor: colors.card }]}>
          <View style={styles.provider}>
            <ProviderLogo driver={driver} />
            <View style={styles.providerText}>
              <Text accessibilityRole="header" style={[styles.title, { color: colors.text }]}>
                {PROVIDER_DISPLAY_NAMES[driver] ?? accounts[0]?.displayName ?? driver}
              </Text>
              <Text style={[styles.note, { color: colors.muted }]}>
                {[
                  ...new Set(
                    accounts.flatMap((account) => account.environments.map(({ label }) => label)),
                  ),
                ].join(" · ")}
              </Text>
            </View>
          </View>
          {windows.map((window) => {
            const single = window.members.length === 1 ? window.members[0] : undefined;
            const refill = single ? null : nextUsageRefill(window, now);
            return (
              <View
                key={JSON.stringify([window.kind, window.id])}
                style={[styles.insetRow, { borderColor: colors.line }]}
              >
                <QuotaBar
                  label={window.label}
                  remaining={window.remainingPercent}
                  reset={
                    single && single.window.usedPercent < 100
                      ? limitWindowResetText(single.window, now)
                      : null
                  }
                />
                {refill && (
                  <Text style={[styles.note, { color: colors.muted }]}>Next refill {refill}</Text>
                )}
                {window.members
                  .filter(({ window }) => window.usedPercent >= 100)
                  .map(({ account, window: limit }) => {
                    const accountName = account.email ?? account.displayName ?? account.sourceLabel;
                    const hostNames = account.environments.map(({ label }) => label).join(", ");
                    const label = single
                      ? "Limit reached"
                      : `${accountName ? `${accountName} · ` : ""}${hostNames}`;
                    return (
                      <Text key={account.key} style={[styles.note, { color: colors.action }]}>
                        {label} · {limitWindowResetText(limit, now)}
                      </Text>
                    );
                  })}
              </View>
            );
          })}
        </View>
      ))}
      {quotaSources.map((source) => (
        <View key={source.key} style={[styles.card, { backgroundColor: colors.card }]}>
          <Text
            accessibilityRole="header"
            style={[styles.title, styles.provider, { color: colors.text }]}
          >
            {source.label}
          </Text>
          {source.quotaAccounts?.map((account) => (
            <View key={account.id} style={[styles.insetRow, { borderColor: colors.line }]}>
              <Text style={[styles.title, { color: colors.text }]}>{account.label}</Text>
              {account.windows.map((window) => (
                <QuotaBar
                  key={window.id}
                  label={window.label}
                  remaining={remainingPercent(window)}
                  reset={limitWindowResetText(window, now)}
                />
              ))}
            </View>
          ))}
        </View>
      ))}
      {externalLinks.map((link) => (
        <BrowserRow
          key={link.url}
          title={link.label}
          icon="arrow.up.right.square"
          disabled={connected.length === 0}
          onPress={() => {
            if (!/^https?:\/\//i.test(link.url)) return;
            void Linking.openURL(link.url).catch(() =>
              setRefreshError("Could not open the provider’s usage page."),
            );
          }}
        >
          <Text style={[styles.note, { color: colors.muted }]}>{link.accounts.join(" · ")}</Text>
        </BrowserRow>
      ))}
      {notices.map((notice) => (
        <Text key={notice} style={[styles.note, { color: colors.muted }]}>
          {notice}
        </Text>
      ))}
      {machines.length > 0 && (
        <>
          <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
            Computers
          </Text>
          <View style={[styles.card, { backgroundColor: colors.card }]}>
            {machines.map(({ id, label, status, failed }, index) => (
              <View
                key={id}
                style={[styles.machine, { borderColor: colors.line }, index > 0 && styles.divider]}
              >
                <IconTile
                  name="desktopcomputer"
                  color={status === "connected" ? colors.online : colors.muted}
                />
                <View style={styles.providerText}>
                  <Text style={[styles.title, { color: colors.text }]}>{label}</Text>
                  <ConnectionIndicator status={status} />
                  {failed && (
                    <Text style={[styles.note, { color: colors.muted }]}>Limits unavailable</Text>
                  )}
                </View>
              </View>
            ))}
          </View>
        </>
      )}
    </ScrollView>
  );
}

function UsageSubscription({
  id,
  session,
  recordConfig,
}: {
  readonly id: string;
  readonly session: ThreadSession;
  readonly recordConfig: (id: string, snapshot: UsageSnapshot | undefined) => void;
}) {
  useEffect(() => {
    const stop = session.subscribeServerConfig(
      (config) => recordConfig(id, { session, config }),
      () => recordConfig(id, { session, config: null }),
    );
    // Match web's on-open refresh cadence. The companion session still skips housekeeping.
    void refreshUsageLimits(EnvironmentId.make(id), session.refreshUsageProviders, true).catch(
      () => {},
    );
    return () => {
      stop();
      recordConfig(id, undefined);
    };
  }, [id, recordConfig, session]);
  return null;
}

function QuotaBar({
  label,
  remaining,
  reset,
}: {
  readonly label: string;
  readonly remaining: number;
  readonly reset?: string | null;
}) {
  const colors = useBrowserColors();
  const color = remaining === 0 ? colors.action : colors.accent;
  return (
    <>
      <View style={styles.windowHeading}>
        <Text style={[styles.windowLabel, { color: colors.text }]}>{label}</Text>
        <Text style={[styles.value, { color: remaining === 0 ? color : colors.muted }]}>
          {remaining}% left
        </Text>
      </View>
      <MeterBar fraction={1 - remaining / 100} color={color} />
      {reset && <Text style={[styles.note, { color: colors.muted }]}>{reset}</Text>}
    </>
  );
}

const styles = StyleSheet.create({
  card: { borderRadius: 18, borderCurve: "continuous", marginBottom: spacing.sm },
  provider: { flexDirection: "row", alignItems: "center", gap: spacing.md, padding: spacing.lg },
  providerText: { flex: 1, gap: spacing.xs },
  title: { fontSize: 16, fontWeight: "600" },
  insetRow: {
    borderTopWidth: StyleSheet.hairlineWidth,
    marginHorizontal: spacing.lg,
    paddingVertical: spacing.md,
    gap: spacing.xs,
  },
  windowHeading: {
    flexDirection: "row",
    alignItems: "baseline",
    justifyContent: "space-between",
    gap: spacing.sm,
  },
  windowLabel: { flexShrink: 1, fontSize: 14 },
  value: { fontSize: 14, fontVariant: ["tabular-nums"] },
  note: { fontSize: 13 },
  machine: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.md,
    marginHorizontal: spacing.lg,
    paddingVertical: spacing.md,
  },
  divider: { borderTopWidth: StyleSheet.hairlineWidth },
});
