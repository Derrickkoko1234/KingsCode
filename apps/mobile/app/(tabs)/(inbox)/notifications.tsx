import { httpUrlOrNull } from "@kingscode/client/notificationActions";
import { Stack, useNavigation, useRouter } from "expo-router";
import { useRef, useState } from "react";
import { FlatList, Linking, Text } from "react-native";

import { browserStyles, useBrowserColors } from "../../../src/browserRows.tsx";
import { useMobileEnvironments } from "../../../src/mobileEnvironments.tsx";
import { listNotifications, type NotificationRowData } from "../../../src/notifications.ts";
import { NotificationRow } from "../../../src/notificationView.tsx";
import { AutomationNotice, useAutomationClock } from "../../../src/automationView.tsx";

export default function NotificationsScreen() {
  const router = useRouter();
  const navigation = useNavigation();
  const colors = useBrowserColors();
  const nowMs = useAutomationClock();
  const { environments, connections, refresh, isLoading } = useMobileEnvironments();
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState<string>();
  const operation = useRef<string | undefined>(undefined);
  const machines = environments.map((machine) => ({
    ...machine,
    snapshot: connections[machine.id]?.notifications,
  }));
  const rows = listNotifications(machines);
  const markable = machines.filter(
    ({ id, snapshot }) => connections[id]?.notificationStatus === "ready" && !!snapshot?.unread,
  );
  const unavailable = machines.filter(({ id }) => connections[id]?.notificationStatus !== "ready");
  const syncing =
    isLoading ||
    machines.some(({ id }) => {
      const connection = connections[id];
      return connection?.status === "connecting" || connection?.notificationStatus === "loading";
    });

  async function perform(key: string, message: string, action: () => Promise<void>) {
    if (operation.current !== undefined) return;
    operation.current = key;
    setBusy(key);
    setError(undefined);
    try {
      await action();
    } catch {
      setError(message);
    } finally {
      operation.current = undefined;
      setBusy(undefined);
    }
  }

  function act({ environmentId, notification }: NotificationRowData, index: number, key: string) {
    const connection = connections[environmentId];
    const session = connection?.threadSession?.notifications;
    if (!session || connection.notificationStatus !== "ready") return;
    void perform(key, "Could not complete this notification action.", async () => {
      const { action } = await session.act(notification.id, index);
      if (!navigation.isFocused()) return;
      switch (action?.type) {
        case "open_thread":
          router.push({
            pathname: "/thread/[environmentId]/[threadId]",
            params: { environmentId, threadId: action.threadId },
          });
          break;
        case "open_bot":
        case "open_item":
          router.push({
            pathname: "/workspaces/[environmentId]/bots/[botId]",
            params: {
              environmentId,
              botId: action.botId,
              ...(action.type === "open_item" ? { itemId: action.itemId } : {}),
            },
          });
          break;
        case "open_url": {
          const url = httpUrlOrNull(action.url);
          if (url === null) {
            setError("This notification has an invalid web link.");
            return;
          }
          await Linking.openURL(url);
          break;
        }
      }
    });
  }

  function markAllRead() {
    void perform(
      "all",
      "Could not mark notifications read on every connected machine.",
      async () => {
        const results = await Promise.allSettled(
          markable.map(({ id }) => connections[id]?.threadSession?.notifications.markRead([])),
        );
        if (results.some(({ status }) => status === "rejected")) {
          throw new Error("One or more machines could not mark notifications read.");
        }
      },
    );
  }

  async function refreshInbox() {
    setRefreshing(true);
    setError(undefined);
    try {
      await refresh();
    } finally {
      setRefreshing(false);
    }
  }

  return (
    <>
      <Stack.Toolbar placement="right">
        <Stack.Toolbar.Button
          accessibilityLabel={
            unavailable.length ? "Mark all read on online machines" : "Mark all read"
          }
          disabled={markable.length === 0 || busy !== undefined}
          onPress={markAllRead}
        >
          Mark all read
        </Stack.Toolbar.Button>
      </Stack.Toolbar>
      <FlatList
        data={rows}
        keyExtractor={({ environmentId, notification }) =>
          JSON.stringify([environmentId, notification.id])
        }
        contentInsetAdjustmentBehavior="automatic"
        contentContainerStyle={browserStyles.content}
        style={browserStyles.screen}
        alwaysBounceVertical
        refreshing={refreshing || (syncing && rows.length > 0)}
        onRefresh={() => void refreshInbox()}
        ListHeaderComponent={
          <>
            {error && <AutomationNotice message={error} error />}
            {rows.length > 0 && unavailable.length > 0 && !syncing && (
              <Text style={[browserStyles.heading, { color: colors.muted }]}>
                Some machines are unavailable
              </Text>
            )}
          </>
        }
        ListEmptyComponent={
          <AutomationNotice
            loading={syncing}
            message={
              syncing
                ? "Loading notifications…"
                : unavailable.length > 0
                  ? "Notifications are unavailable on some machines. Pull to retry."
                  : "No notifications yet."
            }
          />
        }
        renderItem={({ item, index }) => {
          const { environmentId, notification } = item;
          const connection = connections[environmentId];
          const session = connection?.threadSession?.notifications;
          const key = JSON.stringify([environmentId, notification.id]);
          const enabled = !!session && connection.notificationStatus === "ready";
          return (
            <NotificationRow
              row={item}
              nowMs={nowMs}
              first={index === 0}
              last={index === rows.length - 1}
              disabled={!enabled || busy !== undefined}
              busy={key === busy}
              onAction={(actionIndex) => act(item, actionIndex, key)}
              onMarkRead={
                enabled && session && notification.readAt === null
                  ? () =>
                      void perform(key, "Could not mark this notification read.", () =>
                        session.markRead([notification.id]),
                      )
                  : undefined
              }
            />
          );
        }}
      />
    </>
  );
}
