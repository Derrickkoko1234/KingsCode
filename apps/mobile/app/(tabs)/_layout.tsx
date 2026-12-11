import { NativeTabs } from "expo-router/unstable-native-tabs";

import { useBrowserColors } from "../../src/browserRows.tsx";
import { collectLiveThreadKeys, countNeedsActionThreads } from "../../src/inbox.ts";
import { useMobileEnvironments } from "../../src/mobileEnvironments.tsx";

/** The system tab bar (UITabBarController on iOS, so it renders in Liquid Glass). */
export default function TabLayout() {
  const { environments, connections } = useMobileEnvironments();
  const colors = useBrowserColors();
  const liveThreadKeys = collectLiveThreadKeys(
    environments.map(({ id }) => ({ id, shell: connections[id]?.shell })),
  );
  const needsActionCount = environments.reduce(
    (count, { id }) => count + countNeedsActionThreads(connections[id]?.shell, liveThreadKeys),
    0,
  );

  return (
    <NativeTabs tintColor={colors.accent} minimizeBehavior="onScrollDown">
      <NativeTabs.Trigger name="(inbox)">
        <NativeTabs.Trigger.Icon sf={{ default: "tray", selected: "tray.fill" }} md="inbox" />
        <NativeTabs.Trigger.Label>Inbox</NativeTabs.Trigger.Label>
        <NativeTabs.Trigger.Badge hidden={needsActionCount === 0}>
          {String(needsActionCount)}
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
