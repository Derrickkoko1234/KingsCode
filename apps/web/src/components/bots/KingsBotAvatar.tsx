import type { Rive, ViewModelInstance } from "@rive-app/webgl2";
import { useEffect, useRef, useState } from "react";

import poster from "../../assets/kingscode-bot.png";
import type { BotAvatarReaction, BotMood } from "./botAvatar.logic";
import { type KingsBotActivity, kingsBotGesture, kingsBotPose } from "./kingsBot.logic";

// Keep large grids from exhausting the webview's WebGL contexts. Visible avatars
// beyond this budget retain the animated fallback until a canvas becomes free.
const visible = new Set<(active: boolean) => void>();
function allocateCanvases() {
  let index = 0;
  for (const activate of visible) activate(index++ < 8);
}

interface Props {
  readonly mood: BotMood;
  readonly reaction: BotAvatarReaction;
  readonly activity: KingsBotActivity | undefined;
  readonly welcome: boolean;
  readonly interactive: boolean;
  readonly animate: boolean;
}

export function KingsBotAvatar(props: Props) {
  const host = useRef<HTMLSpanElement>(null);
  const [active, setActive] = useState(false);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const element = host.current;
    if (!element || !props.animate || failed) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (entry?.isIntersecting) visible.add(setActive);
      else {
        visible.delete(setActive);
        setActive(false);
      }
      allocateCanvases();
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      visible.delete(setActive);
      allocateCanvases();
    };
  }, [props.animate, failed]);

  return (
    <span
      ref={host}
      className="relative block size-full has-[canvas[data-ready=true]]:[&>img]:hidden"
    >
      <img
        src={poster}
        alt=""
        draggable={false}
        className="bot-avatar-stage bot-avatar-breathe size-full object-contain"
      />
      {props.animate && active && !failed && <LiveKingsBot {...props} onFail={setFailed} />}
    </span>
  );
}

function LiveKingsBot({
  mood,
  reaction,
  activity,
  welcome,
  interactive,
  onFail,
}: Props & {
  readonly onFail: (failed: boolean) => void;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [model, setModel] = useState<ViewModelInstance | null>(null);
  const previous = useRef<BotMood | null>(null);

  useEffect(() => {
    const element = canvas.current;
    if (!element) return;
    let disposed = false;
    let player: Rive | undefined;
    const fail = () => {
      if (!disposed) onFail(true);
    };
    const visibility = () => {
      if (document.hidden) player?.stopRendering();
      else player?.startRendering();
    };
    element.addEventListener("webglcontextlost", fail);
    document.addEventListener("visibilitychange", visibility);
    const deadline = window.setTimeout(fail, 15_000);

    async function start(target: HTMLCanvasElement) {
      const { loadKingsBot } = await import("./kingsBotRuntime");
      const { Rive, buffer } = await loadKingsBot();
      if (disposed) return;
      const pixels = Math.min(384, Math.max(96, Math.ceil(target.clientWidth * devicePixelRatio)));
      target.width = target.height = pixels;
      player = new Rive({
        canvas: target,
        buffer,
        artboard: "AB_KingsBot_Master",
        stateMachine: "SM_KingsBot",
        enableGPUCanvas: true,
        useReplayWorker: false,
        autoBind: true,
        autoplay: true,
        enableRiveAssetCDN: false,
        shouldDisableGamepad: true,
        shouldDisableRiveListeners: true,
        onLoadError: fail,
        onLoad() {
          if (disposed) return;
          const vm = player?.viewModelInstance;
          const ready = vm?.boolean("runtimeReady");
          if (!vm || !ready) return fail();
          const bind = () => {
            if (disposed || !ready.value) return;
            window.clearTimeout(deadline);
            setModel(vm);
          };
          ready.on(bind);
          bind();
          if (document.hidden) player?.stopRendering();
        },
      });
    }
    void start(element).catch(fail);
    return () => {
      disposed = true;
      window.clearTimeout(deadline);
      document.removeEventListener("visibilitychange", visibility);
      element.removeEventListener("webglcontextlost", fail);
      player?.cleanup();
    };
  }, [onFail]);

  useEffect(() => {
    if (!model) return;
    const pose = kingsBotPose(mood, reaction, activity);
    model.enum("activity")!.value = pose.activity;
    model.enum("expressionOverride")!.value = pose.expression;
    const gesture = kingsBotGesture(previous.current, mood, welcome);
    previous.current = mood;
    if (gesture && !activity) {
      model.enum("gesture")!.value = gesture;
      model.number("requestId")!.value += 1;
      model.trigger("gestureRequest")!.trigger();
    }
  }, [model, mood, reaction, activity, welcome]);

  return (
    <canvas
      ref={canvas}
      data-ready={model !== null}
      className="absolute inset-0 size-full"
      onPointerMove={
        interactive && model
          ? (event) => {
              const box = event.currentTarget.getBoundingClientRect();
              model.number("pointerX")!.value = (2 * (event.clientX - box.left)) / box.width - 1;
              model.number("pointerY")!.value = (2 * (event.clientY - box.top)) / box.height - 1;
              model.boolean("pointerInside")!.value = true;
            }
          : undefined
      }
      onPointerDown={
        interactive && model
          ? () => {
              model.boolean("pressed")!.value = true;
            }
          : undefined
      }
      onPointerUp={
        interactive && model
          ? () => {
              model.boolean("pressed")!.value = false;
            }
          : undefined
      }
      onPointerLeave={
        interactive && model
          ? () => {
              model.boolean("pointerInside")!.value = false;
              model.boolean("pressed")!.value = false;
            }
          : undefined
      }
    />
  );
}
