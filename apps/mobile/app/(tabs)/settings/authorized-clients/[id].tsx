import type { AuthClientSession } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import { useIsFocused, useLocalSearchParams, useRouter } from "expo-router";
import { useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Platform,
  Pressable,
  RefreshControl,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";

import {
  buildClientRevocation,
  hasAuthorizedClientsWriteAccess,
  isAuthorizedClientsReadDenied,
  presentAuthorizedClient,
  sortAuthorizedClients,
  type AuthorizedClientsSession,
} from "../../../../src/authorizedClients.ts";
import {
  BrowserRow,
  browserStyles,
  formatRelativeTime,
  IconTile,
  spacing,
  useBrowserColors,
} from "../../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../../src/mobileEnvironments.tsx";
import type { SavedEnvironment } from "../../../../src/savedEnvironments.ts";

interface ClientListResult {
  readonly session: AuthorizedClientsSession;
  readonly version: number;
  readonly clients: readonly AuthClientSession[];
  readonly error?: string;
}

/** Shows and manages the client sessions of one paired computer. */
export default function AuthorizedClientsScreen() {
  const { id } = useLocalSearchParams<{ id: string }>();
  const router = useRouter();
  const colors = useBrowserColors();
  const isFocused = useIsFocused();
  const { environments, connections, isLoading, storageError, forget } = useMobileEnvironments();
  const environment = environments.find((candidate) => candidate.id === id);
  const session = environment ? connections[id]?.threadSession?.authorizedClients : undefined;
  const [result, setResult] = useState<ClientListResult>();
  const [version, setVersion] = useState(0);
  const [nowMs, setNowMs] = useState(Date.now);
  const [mutationError, setMutationError] = useState("");
  const [isRevoking, setIsRevoking] = useState(false);
  const [revokedEnvironment, setRevokedEnvironment] = useState<SavedEnvironment>();
  const revokeInProgress = useRef(false);
  const needsLocalForget = environment !== undefined && revokedEnvironment === environment;

  useEffect(() => {
    if (!session || !isFocused || needsLocalForget) return;
    const request = new AbortController();
    void session.list(request.signal).then(
      (clients) => {
        if (request.signal.aborted) return;
        setResult({ session, version, clients: sortAuthorizedClients(clients) });
        setNowMs(Date.now());
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        setResult({
          session,
          version,
          clients: [],
          error: isAuthorizedClientsReadDenied(error)
            ? "This pairing does not have permission to view authorized clients."
            : "Could not load authorized clients. Pull to refresh to try again.",
        });
      },
    );
    return () => request.abort();
  }, [session, version, isFocused, needsLocalForget]);

  useEffect(() => {
    if (!isFocused) return;
    const interval = setInterval(() => setNowMs(Date.now()), 60_000);
    return () => clearInterval(interval);
  }, [isFocused]);

  const clients = needsLocalForget ? [] : (result?.clients ?? []);
  const currentResult =
    result?.session === session && result?.version === version ? result : undefined;
  const isLoadingClients = session !== undefined && !currentResult && !needsLocalForget;
  const canManage = session !== undefined && !!currentResult && !currentResult.error && !isRevoking;
  const hasWriteAccess = hasAuthorizedClientsWriteAccess(clients);
  const hasOtherClients = clients.some((client) => !client.current);

  async function revoke(client: AuthClientSession | null | undefined) {
    const target = client === undefined ? revokedEnvironment : environment;
    if (!target || revokeInProgress.current || (client !== undefined && (!session || !canManage)))
      return;
    revokeInProgress.current = true;
    setIsRevoking(true);
    setMutationError("");
    let isForgetting = client === undefined;
    try {
      if (session && client !== undefined) {
        const revocation = buildClientRevocation(client);
        await session.revoke(revocation);
        isForgetting = revocation.kind === "current";
      }
      if (isForgetting) {
        setRevokedEnvironment(target);
        await forget(id, target);
        router.dismissTo("/settings");
      }
    } catch {
      setMutationError(
        isForgetting
          ? "This device was revoked. Could not remove the saved computer."
          : client?.current
            ? "Could not confirm that this device was revoked."
            : "Could not confirm revocation. Check the refreshed list and try again.",
      );
    } finally {
      if (!isForgetting) setVersion((previous) => previous + 1);
      revokeInProgress.current = false;
      setIsRevoking(false);
    }
  }

  function confirmRevocation(client: AuthClientSession | null) {
    if (!canManage || (!client?.current && !hasWriteAccess)) return;
    const title = client
      ? `Revoke ${client.current ? "this device" : presentAuthorizedClient(client, Platform.OS).name}?`
      : "Revoke all other devices?";
    const message = client?.current
      ? "This app will lose access to this computer and remove its saved data. You’ll need to pair again."
      : client
        ? "This device will lose access to this computer and need to pair again."
        : "All other authorized clients will lose access to this computer. This device will stay paired.";
    Alert.alert(title, message, [
      { text: "Cancel", style: "cancel" },
      { text: "Revoke", style: "destructive", onPress: () => void revoke(client) },
    ]);
  }

  return (
    <ScrollView
      contentInsetAdjustmentBehavior="automatic"
      style={[browserStyles.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={browserStyles.content}
      refreshControl={
        session && !isRevoking && !needsLocalForget ? (
          <RefreshControl
            refreshing={isLoadingClients && result !== undefined}
            tintColor={colors.muted}
            onRefresh={() => {
              if (!isLoadingClients) setVersion((previous) => previous + 1);
            }}
          />
        ) : undefined
      }
    >
      {environment && (
        <>
          <Text accessibilityRole="header" style={[browserStyles.heading, { color: colors.muted }]}>
            {environment.label}
          </Text>
          {!session && !needsLocalForget && (
            <Text style={[styles.note, { color: colors.muted }]}>
              {connections[id]?.status === "auth rejected"
                ? "Pair this computer again to manage its authorized clients."
                : "Connect to this computer to manage its authorized clients."}
            </Text>
          )}
          {isLoadingClients && !result && (
            <ActivityIndicator
              style={browserStyles.empty}
              accessibilityLabel="Loading authorized clients"
            />
          )}
          {currentResult?.error && (
            <Text accessibilityRole="alert" style={[styles.note, { color: colors.danger }]}>
              {currentResult.error}
            </Text>
          )}
          {!needsLocalForget && currentResult && !currentResult.error && clients.length === 0 && (
            <Text style={[styles.note, { color: colors.muted }]}>No authorized clients.</Text>
          )}
          {clients.length > 0 && (
            <View style={[styles.group, { backgroundColor: colors.card }]}>
              {clients.map((client, index) => {
                const { name, surfaceLabel, icon } = presentAuthorizedClient(client, Platform.OS);
                const disabled = !canManage || (!client.current && !hasWriteAccess);
                const lastSeen =
                  client.lastConnectedAt === null
                    ? "Never connected"
                    : `Last seen ${formatRelativeTime(DateTime.toEpochMillis(client.lastConnectedAt), nowMs).toLowerCase()}`;
                const created = new Date(
                  DateTime.toEpochMillis(client.issuedAt),
                ).toLocaleDateString();
                return (
                  <View
                    key={client.sessionId}
                    style={[
                      styles.row,
                      index > 0 && {
                        borderColor: colors.line,
                        borderTopWidth: StyleSheet.hairlineWidth,
                      },
                    ]}
                  >
                    <IconTile name={icon} color={client.current ? colors.accent : colors.muted} />
                    <View style={styles.device}>
                      <Text style={[styles.title, { color: colors.text }]}>{name}</Text>
                      {client.current && (
                        <Text style={[styles.detail, { color: colors.accent }]}>This device</Text>
                      )}
                      <Text style={[styles.detail, { color: colors.muted }]}>
                        {name === surfaceLabel ? lastSeen : `${surfaceLabel} · ${lastSeen}`}
                      </Text>
                      <Text style={[styles.detail, { color: colors.muted }]}>
                        Created {created}
                      </Text>
                    </View>
                    <Pressable
                      accessibilityRole="button"
                      accessibilityLabel={client.current ? "Revoke this device" : `Revoke ${name}`}
                      accessibilityState={{ disabled }}
                      disabled={disabled}
                      onPress={() => confirmRevocation(client)}
                      style={({ pressed }) => [
                        styles.action,
                        pressed && { backgroundColor: colors.raised },
                      ]}
                    >
                      <Text
                        style={[styles.detail, { color: disabled ? colors.muted : colors.danger }]}
                      >
                        Revoke
                      </Text>
                    </Pressable>
                  </View>
                );
              })}
            </View>
          )}
          {hasWriteAccess && hasOtherClients && (
            <BrowserRow
              title="Revoke all other devices"
              icon="person.2.slash"
              iconColor={colors.danger}
              disabled={!canManage}
              onPress={() => confirmRevocation(null)}
            />
          )}
          {currentResult && !currentResult.error && hasOtherClients && !hasWriteAccess && (
            <Text style={[styles.note, { color: colors.muted }]}>
              This pairing can only view other devices.
            </Text>
          )}
          {isRevoking && (
            <ActivityIndicator
              accessibilityLabel={needsLocalForget ? "Forgetting computer" : "Revoking access"}
            />
          )}
          {mutationError && (!revokedEnvironment || needsLocalForget) && (
            <Text accessibilityRole="alert" style={[styles.note, { color: colors.danger }]}>
              {mutationError}
            </Text>
          )}
          {needsLocalForget ? (
            <BrowserRow
              title="Forget this computer"
              icon="trash"
              iconColor={colors.danger}
              disabled={isRevoking}
              onPress={() => void revoke(undefined)}
            />
          ) : (
            <BrowserRow
              title="Connection details"
              icon="network"
              href={{ pathname: "/diagnostics/[id]", params: { id } }}
              disabled={isRevoking}
            />
          )}
        </>
      )}
      {storageError ? (
        <Text accessibilityRole="alert" style={[styles.note, { color: colors.danger }]}>
          Could not access saved computers.
        </Text>
      ) : isLoading ? (
        <ActivityIndicator style={browserStyles.empty} accessibilityLabel="Loading computer" />
      ) : !environment && !isRevoking ? (
        <Text style={[browserStyles.empty, { color: colors.muted }]}>Computer not found.</Text>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  group: { borderRadius: 18, borderCurve: "continuous", marginBottom: spacing.lg },
  row: { flexDirection: "row", alignItems: "center", gap: spacing.md, padding: spacing.md },
  device: { flex: 1, gap: spacing.xs },
  title: { fontSize: 17, fontWeight: "600" },
  detail: { fontSize: 14 },
  action: {
    minHeight: 44,
    justifyContent: "center",
    borderRadius: 8,
    paddingHorizontal: spacing.sm,
  },
  note: { fontSize: 14, marginBottom: spacing.md, paddingHorizontal: spacing.xs },
});
