import { NativeTabs } from "expo-router/unstable-native-tabs";

import { useBrowserColors } from "../../src/browserRows.tsx";
import { collectLiveThreadKeys, getNeedsActionBadge } from "../../src/inbox.ts";
import { useMobileEnvironments } from "../../src/mobileEnvironments.tsx";
import { countAdditionalUnread } from "../../src/notifications.ts";

/** The system tab bar (UITabBarController on iOS, so it renders in Liquid Glass). */
export default function TabLayout() {
  const { environments, connections } = useMobileEnvironments();
  const colors = useBrowserColors();
  const liveThreadKeys = collectLiveThreadKeys(
    environments.map(({ id }) => ({ id, shell: connections[id]?.shell })),
  );
  const badgeCount = environments.reduce((count, { id }) => {
    const connection = connections[id];
    const { count: needsAction, threadIds } = getNeedsActionBadge(
      connection?.shell,
      liveThreadKeys,
    );
    const unread = connection?.notifications;
    return count + needsAction + (unread ? countAdditionalUnread(unread, threadIds) : 0);
  }, 0);

  return (
    <NativeTabs tintColor={colors.accent} minimizeBehavior="onScrollDown">
      <NativeTabs.Trigger name="(inbox)">
        <NativeTabs.Trigger.Icon sf={{ default: "tray", selected: "tray.fill" }} md="inbox" />
        <NativeTabs.Trigger.Label>Inbox</NativeTabs.Trigger.Label>
        <NativeTabs.Trigger.Badge hidden={badgeCount === 0}>
          {badgeCount > 99 ? "99+" : String(badgeCount)}
        </NativeTabs.Trigger.Badge>
      </NativeTabs.Trigger>
      <NativeTabs.Trigger name="workspaces">
        <NativeTabs.Trigger.Icon
          sf={{ default: "desktopcomputer", selected: "desktopcomputer" }}
          md="computer"
        />
        <NativeTabs.Trigger.Label>Machines</NativeTabs.Trigger.Label>
      </NativeTabs.Trigger>
      <NativeTabs.Trigger name="settings">
        <NativeTabs.Trigger.Icon
          sf={{ default: "gearshape", selected: "gearshape.fill" }}
          md="settings"
        />
        <NativeTabs.Trigger.Label>Settings</NativeTabs.Trigger.Label>
      </NativeTabs.Trigger>
    </NativeTabs>
  );
}
