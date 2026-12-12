import type { Bot } from "@kingscode/protocol";
import { Stack, useLocalSearchParams } from "expo-router";
import { useCallback, useState } from "react";
import { FlatList, RefreshControl, StyleSheet, View } from "react-native";

import { KingsBotAvatar } from "../../../../../src/KingsBotAvatar.tsx";
import {
  AutomationGroup,
  AutomationNotice,
  AutomationText,
  useAutomationClock,
} from "../../../../../src/automationView.tsx";
import { BotListNotice, BotStatus, useMachineBots } from "../../../../../src/botView.tsx";
import { BrowserRow, browserStyles, useBrowserColors } from "../../../../../src/browserRows.tsx";

const visibility = { itemVisiblePercentThreshold: 1 };

export default function BotsScreen() {
  const { environmentId } = useLocalSearchParams<{ environmentId: string }>();
  return <MachineBots key={environmentId} environmentId={environmentId} />;
}

function MachineBots({ environmentId }: { readonly environmentId: string }) {
  const nowMs = useAutomationClock();
  const colors = useBrowserColors();
  const { machine, status, snapshot, summaries, loading, failed, refreshing, refreshBots } =
    useMachineBots(environmentId);
  // Allocate live Rive views by visibility, so even a bot far down the list can animate.
  const [visibleIds, setVisibleIds] = useState<ReadonlySet<string>>(new Set());
  const updateVisible = useCallback(
    ({ viewableItems }: { viewableItems: readonly { item: Bot }[] }) => {
      setVisibleIds(new Set(viewableItems.map(({ item }) => item.id)));
    },
    [],
  );

  return (
    <>
      <Stack.Screen options={{ title: "Bots" }} />
      <FlatList
        contentInsetAdjustmentBehavior="automatic"
        style={browserStyles.screen}
        contentContainerStyle={browserStyles.content}
        refreshControl={
          <RefreshControl
            refreshing={refreshing}
            onRefresh={() => void refreshBots()}
            tintColor={colors.muted}
          />
        }
        data={snapshot?.bots}
        keyExtractor={(bot) => bot.id}
        viewabilityConfig={visibility}
        onViewableItemsChanged={updateVisible}
        ListHeaderComponent={
          <AutomationGroup
            title={machine?.label ?? "Bots"}
            machine={machine ? { status } : undefined}
          >
            {failed && (
              <AutomationNotice
                message="Could not load all bot information. Pull to retry."
                error
              />
            )}
            {!snapshot?.bots.length && !failed && (
              <BotListNotice loading={loading} paired={!!machine} loaded={!!snapshot} />
            )}
          </AutomationGroup>
        }
        renderItem={({ item: bot, index }) => (
          <View
            style={[
              styles.row,
              index === 0 && styles.first,
              index + 1 === snapshot?.bots.length && styles.last,
            ]}
          >
            <BrowserRow
              grouped
              title={bot.name}
              leading={
                <KingsBotAvatar
                  bot={bot}
                  summary={summaries.get(bot.id)}
                  nowMs={nowMs}
                  size={54}
                  animate={visibleIds.has(bot.id)}
                />
              }
              href={{
                pathname: "/workspaces/[environmentId]/bots/[botId]",
                params: { environmentId, botId: bot.id },
              }}
            >
              {bot.purpose.length > 0 && <AutomationText>{bot.purpose}</AutomationText>}
              <BotStatus bot={bot} summary={summaries.get(bot.id)} nowMs={nowMs} />
            </BrowserRow>
          </View>
        )}
      />
    </>
  );
}

const styles = StyleSheet.create({
  row: { overflow: "hidden", borderCurve: "continuous", marginBottom: StyleSheet.hairlineWidth },
  first: { borderTopLeftRadius: 18, borderTopRightRadius: 18 },
  last: { borderBottomLeftRadius: 18, borderBottomRightRadius: 18 },
});
