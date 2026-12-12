import { HStack, Image, Spacer, Text, VStack } from "@expo/ui/swift-ui";
import { font, lineLimit, monospacedDigit, padding } from "@expo/ui/swift-ui/modifiers";
import { createLiveActivity } from "expo-widgets";
import type { AgentRunProps } from "../agentRunStatus.ts";

export default createLiveActivity("AgentRun", ({ status, startedAt }: AgentRunProps) => {
  "widget";
  const label = {
    running: "Running",
    needs_action: "Needs action",
    completed: "Completed",
    failed: "Failed",
  }[status];
  const timer = status === "running" && (
    <Text date={new Date(startedAt * 1_000)} dateStyle="timer" modifiers={[monospacedDigit()]} />
  );
  const icon = status === "needs_action" ? "exclamationmark.circle" : "bolt.fill";
  return {
    banner: (
      <HStack spacing={12} modifiers={[padding({ all: 16 })]}>
        <Image systemName={icon} />
        <VStack alignment="leading" spacing={3}>
          <Text modifiers={[font({ textStyle: "caption" })]}>KingsCode</Text>
          <Text modifiers={[font({ textStyle: "headline" })]}>{label}</Text>
        </VStack>
        <Spacer minLength={0} />
        {timer}
      </HStack>
    ),
    compactLeading: <Image systemName={icon} />,
    compactTrailing: timer || (
      <Text modifiers={[font({ textStyle: "caption2" }), lineLimit(1)]}>{label}</Text>
    ),
    minimal: <Image systemName={icon} />,
    expandedLeading: <Text>KingsCode</Text>,
    expandedTrailing: timer,
    expandedBottom: <Text>{label}</Text>,
  };
});
