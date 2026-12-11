import { HStack, Spacer, Text, VStack } from "@expo/ui/swift-ui";
import {
  containerBackground,
  font,
  foregroundStyle,
  frame,
  lineLimit,
  widgetURL,
} from "@expo/ui/swift-ui/modifiers";
import { createWidget } from "expo-widgets";
import { PlatformColor } from "react-native";
import type { AgentsWidgetSnapshot } from "../widgetSnapshots.ts";

export default createWidget<AgentsWidgetSnapshot>(
  "Agents",
  ({ running, needsAction, titles }: AgentsWidgetSnapshot) => {
    "widget";
    return (
      <VStack
        alignment="leading"
        spacing={4}
        modifiers={[
          frame({ maxWidth: Infinity, maxHeight: Infinity, alignment: "topLeading" }),
          containerBackground(PlatformColor("systemBackground"), "widget"),
          widgetURL("kingscode:///"),
        ]}
      >
        <Text modifiers={[font({ size: 14, weight: "semibold" })]}>Agents</Text>
        <HStack spacing={6}>
          <VStack alignment="leading" spacing={0}>
            <Text modifiers={[font({ size: 21, weight: "bold" })]}>{String(running)}</Text>
            <Text modifiers={[font({ size: 10 })]}>Running</Text>
          </VStack>
          <Spacer minLength={0} />
          <VStack alignment="leading" spacing={0}>
            <Text modifiers={[font({ size: 21, weight: "bold" })]}>{String(needsAction)}</Text>
            <Text modifiers={[font({ size: 10 })]}>Needs action</Text>
          </VStack>
        </HStack>
        {titles.map((title, index) => (
          <Text
            key={index}
            modifiers={[
              font({ size: 11 }),
              lineLimit(1),
              foregroundStyle(PlatformColor("secondaryLabel")),
            ]}
          >
            {title}
          </Text>
        ))}
      </VStack>
    );
  },
  { running: 0, needsAction: 0, titles: [] },
);
