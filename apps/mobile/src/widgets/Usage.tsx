import { HStack, ProgressView, Spacer, Text, VStack } from "@expo/ui/swift-ui";
import {
  containerBackground,
  font,
  foregroundStyle,
  frame,
  lineLimit,
  progressViewStyle,
  tint,
} from "@expo/ui/swift-ui/modifiers";
import { createWidget, type WidgetEnvironment } from "expo-widgets";
import { PlatformColor } from "react-native";
import type { UsageWidgetSnapshot } from "../widgetSnapshots.ts";

export default createWidget<UsageWidgetSnapshot>(
  "Usage",
  ({ limits }: UsageWidgetSnapshot, { widgetFamily }: WidgetEnvironment) => {
    "widget";
    const medium = widgetFamily === "systemMedium";
    const columns =
      medium && limits.length > 3 ? [limits.slice(0, 3), limits.slice(3)] : [limits.slice(0, 3)];
    return (
      <VStack
        alignment="leading"
        spacing={5}
        modifiers={[
          frame({ maxWidth: Infinity, maxHeight: Infinity, alignment: "topLeading" }),
          containerBackground(PlatformColor("systemBackground"), "widget"),
        ]}
      >
        <Text modifiers={[font({ size: 14, weight: "semibold" })]}>Usage</Text>
        {limits.length === 0 ? (
          <Text modifiers={[font({ size: 11 }), foregroundStyle(PlatformColor("secondaryLabel"))]}>
            No provider limits yet
          </Text>
        ) : (
          <HStack alignment="top" spacing={12}>
            {columns.map((column, index) => (
              <VStack
                key={index}
                alignment="leading"
                spacing={5}
                modifiers={[frame({ maxWidth: Infinity })]}
              >
                {column.map(({ driver, provider, window, remaining }) => (
                  <VStack key={driver} alignment="leading" spacing={1}>
                    <HStack spacing={3}>
                      <Text modifiers={[font({ size: 11 }), lineLimit(1)]}>
                        {medium && columns.length === 1 ? `${provider} · ${window}` : provider}
                      </Text>
                      <Spacer minLength={0} />
                      <Text
                        modifiers={[font({ size: 10 }), lineLimit(1)]}
                      >{`${remaining}% left`}</Text>
                    </HStack>
                    <ProgressView
                      value={1 - remaining / 100}
                      modifiers={[
                        progressViewStyle("linear"),
                        tint(PlatformColor(remaining === 0 ? "systemOrange" : "systemBlue")),
                      ]}
                    />
                  </VStack>
                ))}
              </VStack>
            ))}
          </HStack>
        )}
      </VStack>
    );
  },
  { limits: [] },
);
