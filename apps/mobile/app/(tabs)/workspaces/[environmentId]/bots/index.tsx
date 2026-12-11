import { Stack, useLocalSearchParams } from "expo-router";

import {
  AutomationGroup,
  AutomationNotice,
  AutomationScroll,
  AutomationText,
  useAutomationClock,
} from "../../../../../src/automationView.tsx";
import { BotListNotice, BotStatus, useMachineBots } from "../../../../../src/botView.tsx";
import { BrowserRow } from "../../../../../src/browserRows.tsx";

export default function BotsScreen() {
  const { environmentId } = useLocalSearchParams<{ environmentId: string }>();
  return <MachineBots key={environmentId} environmentId={environmentId} />;
}

function MachineBots({ environmentId }: { readonly environmentId: string }) {
  const nowMs = useAutomationClock();
  const { machine, status, snapshot, summaries, loading, failed, refreshing, refreshBots } =
    useMachineBots(environmentId);

  return (
    <AutomationScroll refreshing={refreshing} onRefresh={() => void refreshBots()}>
      <Stack.Screen options={{ title: "Bots" }} />
      <AutomationGroup title={machine?.label ?? "Bots"} machine={machine ? { status } : undefined}>
        {failed && (
          <AutomationNotice message="Could not load all bot information. Pull to retry." error />
        )}
        {snapshot?.bots.map((bot) => (
          <BrowserRow
            key={bot.id}
            grouped
            title={bot.name}
            icon="cpu"
            href={{
              pathname: "/workspaces/[environmentId]/bots/[botId]",
              params: { environmentId, botId: bot.id },
            }}
          >
            {bot.purpose.length > 0 && <AutomationText>{bot.purpose}</AutomationText>}
            <BotStatus bot={bot} summary={summaries.get(bot.id)} nowMs={nowMs} />
          </BrowserRow>
        ))}
        {!snapshot?.bots.length && !failed && (
          <BotListNotice loading={loading} paired={!!machine} loaded={!!snapshot} />
        )}
      </AutomationGroup>
    </AutomationScroll>
  );
}
