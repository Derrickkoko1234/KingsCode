// Only loaded in native builds with the Rive and Nitro modules installed.
import { kingsBotActivity, kingsBotGesture, kingsBotPoses } from "@kingscode/client/kingsBot";
import type { BotMood } from "@kingscode/client/botStatus";
import {
  Fit,
  RiveRuntime,
  RiveView,
  useRiveBoolean,
  useRiveEnum,
  useRiveFile,
  useRiveNumber,
  useRiveTrigger,
  useViewModelInstance,
} from "@rive-app/react-native";
import { useEffect, useRef, useState, type ReactElement } from "react";
import { StyleSheet } from "react-native";

const artboardName = "AB_KingsBot_Master";

// KingsBot draws its 3D character on GPU Canvas. The native worker locks this
// setting when the first file loads. Without it runtimeReady never fires.
if (!RiveRuntime.isGPUCanvasEnabled()) RiveRuntime.setGPUCanvasEnabled(true);

/** Binds each visible avatar to its own state machine and waits for the artboard's ready signal. */
export function LiveKingsBot({
  mood,
  queued,
  poster,
}: {
  mood: BotMood;
  queued: boolean;
  poster: ReactElement;
}) {
  const { riveFile } = useRiveFile(require("../assets/kingscode-bot.riv"));
  const { instance } = useViewModelInstance(riveFile, { async: true, artboardName });
  const { value: ready } = useRiveBoolean("runtimeReady", instance);
  const { setValue: setActivity } = useRiveEnum("activity", instance);
  const { setValue: setExpression } = useRiveEnum("expressionOverride", instance);
  const { setValue: setGesture } = useRiveEnum("gesture", instance);
  const { setValue: setRequest } = useRiveNumber("requestId", instance);
  const { trigger } = useRiveTrigger("gestureRequest", instance);
  const previous = useRef<{ mood: BotMood; queued: boolean } | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (!ready || failed || (previous.current?.mood === mood && previous.current.queued === queued))
      return;
    // SM_KingsBot continuously advances the selected activity. A gesture is a
    // one-shot overlay, so replaying it on a timer would interrupt that loop.
    setActivity(kingsBotActivity(mood, queued));
    setExpression(kingsBotPoses[mood][1]);
    const gesture = kingsBotGesture(previous.current?.mood ?? null, mood, true);
    previous.current = { mood, queued };
    if (gesture) {
      setGesture(gesture);
      setRequest((value) => (value ?? 0) + 1);
      trigger();
    }
  }, [failed, ready, mood, queued, setActivity, setExpression, setGesture, setRequest, trigger]);

  if (failed || !riveFile || !instance) return poster;
  return (
    <>
      <RiveView
        file={riveFile}
        dataBind={instance}
        artboardName={artboardName}
        stateMachineName="SM_KingsBot"
        fit={Fit.Contain}
        autoPlay
        frameRate={30}
        onError={() => setFailed(true)}
        style={[StyleSheet.absoluteFill, !ready && { opacity: 0 }]}
      />
      {!ready && poster}
    </>
  );
}
