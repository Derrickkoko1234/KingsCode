// The bundled poster keeps the bot visible on older builds, while loading and with reduced motion.
import {
  activeBotRun,
  botMood,
  EMPTY_BOT_SUMMARY,
  type BotSummary,
} from "@kingscode/client/botStatus";
import type { Bot } from "@kingscode/protocol";
import { useIsFocused } from "expo-router";
import { useEffect, useState } from "react";
import { AccessibilityInfo, AppState, Image, TurboModuleRegistry, View } from "react-native";

function loadAnimation() {
  if (!TurboModuleRegistry.get("NitroModules")) return null;
  try {
    return (require("./LiveKingsBot.tsx") as typeof import("./LiveKingsBot.tsx")).LiveKingsBot;
  } catch {
    return null;
  }
}

const Animation = loadAnimation();

/** Renders a bot's current mood without intercepting taps on the surrounding button. */
export function KingsBotAvatar({
  bot,
  summary = EMPTY_BOT_SUMMARY,
  nowMs,
  size,
  animate = true,
}: {
  readonly bot: Bot;
  readonly summary?: BotSummary | undefined;
  readonly nowMs: number;
  readonly size: number;
  readonly animate?: boolean;
}) {
  const focused = useIsFocused();
  const [active, setActive] = useState(AppState.currentState === "active");
  const [reduced, setReduced] = useState(true);
  useEffect(() => {
    if (!Animation || !animate || !focused) return;
    let disposed = false;
    setActive(AppState.currentState === "active");
    const app = AppState.addEventListener("change", (state) => setActive(state === "active"));
    const motion = AccessibilityInfo.addEventListener("reduceMotionChanged", setReduced);
    void AccessibilityInfo.isReduceMotionEnabled().then(
      (value) => {
        if (!disposed) setReduced(value);
      },
      () => {},
    );
    return () => {
      disposed = true;
      app.remove();
      motion.remove();
    };
  }, [focused, animate]);
  const poster = (
    <Image
      source={require("../assets/kingscode-bot.png")}
      style={{ width: size, height: size }}
      resizeMode="contain"
    />
  );
  return (
    <View
      pointerEvents="none"
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={{ width: size, height: size }}
    >
      {Animation && focused && animate && active && !reduced ? (
        <Animation
          mood={botMood(bot, summary, nowMs)}
          queued={activeBotRun(summary)?.status === "queued"}
          poster={poster}
        />
      ) : (
        poster
      )}
    </View>
  );
}
