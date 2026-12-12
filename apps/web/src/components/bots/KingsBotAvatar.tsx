import type { BotAvatar } from "@kingscode/protocol";
import type { Rive, ViewModelInstance } from "@rive-app/webgl2";
import { useEffect, useRef, useState } from "react";

import poster from "../../assets/kingscode-bot.webp";
import { useKingsBotEvents } from "./kingsBotEvents";
import { bindKingsBotInputs, requestKingsBotGesture } from "./kingsBotInputs";
import { BOT_SHAPES, BOT_FINISHES } from "./kingsBotSettings";
import type { BotAvatarReaction, BotMood } from "./botAvatar.logic";
import { type KingsBotActivity, kingsBotGesture, kingsBotPose } from "./kingsBot.logic";

// React Compiler cannot lower a dynamic import inside the component.
const loadKingsBotRuntime = () => import("./kingsBotRuntime");

// Keep large grids from exhausting the webview's WebGL contexts. Visible avatars
// beyond this budget retain the animated fallback until a canvas becomes free.
const visible = new Set<(active: boolean) => void>();
function allocateCanvases() {
  let index = 0;
  for (const activate of visible) activate(index++ < 8);
}

/** Only the avatar picker exposes controls for the local preview instance. */
export interface KingsBotPreview {
  readonly onModel: (model: ViewModelInstance | null) => void;
  readonly fetchActive: boolean;
}

interface Props {
  readonly botId: string | undefined;
  readonly avatar: BotAvatar;
  readonly preview: KingsBotPreview | undefined;
  readonly gentle: boolean;
  readonly dock: boolean;
  readonly mood: BotMood;
  readonly reaction: BotAvatarReaction;
  readonly activity: KingsBotActivity | undefined;
  readonly welcome: boolean;
  readonly interactive: boolean;
  readonly animate: boolean;
}

/** Reserve a live canvas only while visible. The fallback matches the saved appearance. */
export function KingsBotAvatar(props: Props) {
  const column = Math.max(0, BOT_SHAPES.indexOf(props.avatar.botShape ?? BOT_SHAPES[0]));
  const row = Math.max(0, BOT_FINISHES.indexOf(props.avatar.finish ?? BOT_FINISHES[0]));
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
      className="relative block size-full has-[canvas[data-ready=true]]:[&>span]:hidden"
    >
      <span className="bot-avatar-stage bot-avatar-breathe block size-full overflow-hidden">
        <img
          src={poster}
          alt=""
          draggable={false}
          className="size-[500%] max-w-none"
          style={{ transform: `translate(${-20 * column}%, ${-20 * row}%)` }}
        />
      </span>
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
  botId,
  avatar,
  preview,
  gentle,
  dock,
  onFail,
}: Props & {
  readonly onFail: (failed: boolean) => void;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [model, setModel] = useState<ViewModelInstance | null>(null);
  const live = useKingsBotEvents(botId);
  const phase =
    activity === "Offline" ||
    mood === "paused" ||
    mood === "waking" ||
    (live?.activity === "Idle" && (activity || mood === "needs-you"))
      ? undefined
      : live;
  const cues = useRef(new Set<string>());
  const task = phase?.cueId.split(":")[0];
  const previous = useRef<BotMood | null>(null);

  useEffect(() => {
    const element = canvas.current;
    if (!element) return;
    let disposed = false;
    let frame = 0;
    let readyModel: ViewModelInstance | undefined;
    const sample = document.createElement("canvas");
    sample.width = sample.height = 16;
    const context = sample.getContext("2d", { willReadFrequently: true });
    // Some graphics backends report ready while displaying a transparent stage.
    function verifyPixels() {
      if (disposed || document.hidden || !element || !readyModel || !context) return;
      context.drawImage(element, 0, 0, 16, 16);
      const pixels = context.getImageData(0, 0, 16, 16).data;
      if (pixels.some((value, index) => index % 4 !== 3 && value > 32)) {
        window.clearTimeout(deadline);
        confirmed = true;
        setModel(readyModel);
        readyModel = undefined;
      } else {
        frame = requestAnimationFrame(verifyPixels);
      }
    }
    let player: Rive | undefined;
    const fail = () => {
      if (!disposed) onFail(true);
    };
    const visibility = () => {
      const visible = player?.viewModelInstance?.boolean("visible");
      if (visible) visible.value = !document.hidden;
      if (document.hidden) {
        player?.stopRendering();
        cancelAnimationFrame(frame);
        window.clearTimeout(deadline);
      } else {
        player?.startRendering();
        if (!confirmed) {
          deadline = window.setTimeout(fail, 15_000);
          frame = requestAnimationFrame(verifyPixels);
        }
      }
    };
    element.addEventListener("webglcontextlost", fail);
    document.addEventListener("visibilitychange", visibility);
    let confirmed = false;
    let deadline = document.hidden ? undefined : window.setTimeout(fail, 15_000);
    const resize = () => {
      const pixels = Math.min(384, Math.max(96, Math.ceil(element.clientWidth * devicePixelRatio)));
      if (element.width === pixels && element.height === pixels) return;
      element.width = element.height = pixels;
      player?.resizeToCanvas();
    };
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    window.addEventListener("resize", resize);

    async function start(target: HTMLCanvasElement) {
      const { loadKingsBot } = await loadKingsBotRuntime();
      const { Rive, buffer } = await loadKingsBot();
      if (disposed) return;
      resize();
      player = new Rive({
        canvas: target,
        buffer,
        artboard: "AB_KingsBot_Master",
        stateMachine: "SM_KingsBot",
        enableGPUCanvas: true,
        useReplayWorker: false,
        autoBind: true,
        autoplay: true,
        enableSettling: false,
        enableRiveAssetCDN: false,
        shouldDisableGamepad: true,
        shouldDisableRiveListeners: true,
        onLoadError: fail,
        onLoad() {
          if (disposed) return;
          const vm = player?.viewModelInstance;
          const ready = vm?.boolean("runtimeReady");
          if (!vm || !ready) return fail();
          if (player) player.volume = 0;
          vm.boolean("active")!.value = true;
          vm.boolean("visible")!.value = !document.hidden;
          const bind = () => {
            if (disposed || !ready.value || confirmed || readyModel) return;
            readyModel = vm;
            frame = requestAnimationFrame(verifyPixels);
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
      cancelAnimationFrame(frame);
      observer.disconnect();
      window.removeEventListener("resize", resize);
      window.clearTimeout(deadline);
      document.removeEventListener("visibilitychange", visibility);
      element.removeEventListener("webglcontextlost", fail);
      player?.cleanup();
    };
  }, [onFail]);

  const onModel = preview?.onModel;
  useEffect(() => {
    if (!model) return;
    onModel?.(model);
    return () => onModel?.(null);
  }, [model, onModel]);

  useEffect(() => {
    if (interactive && model && canvas.current) return bindKingsBotInputs(canvas.current, model);
  }, [interactive, model]);

  useEffect(() => {
    if (!model) return;
    model.enum("botShape")!.value = avatar.botShape ?? BOT_SHAPES[0];
    model.enum("finish")!.value = avatar.finish ?? BOT_FINISHES[0];
    model.boolean("gentleMotion")!.value = gentle;
    model.boolean("fetchActive")!.value = preview?.fetchActive ?? false;
    model.number("dockEdge")!.value = dock ? -1 : 0;
  }, [model, avatar.botShape, avatar.finish, gentle, preview?.fetchActive, dock]);

  useEffect(() => {
    if (!model) return;
    model.number("contextUsage")!.value = phase?.contextUsage ?? 0;
  }, [model, phase?.contextUsage]);

  useEffect(() => {
    if (!model) return;
    const rate = model.number("tokenRate")!;
    // A burst is a live signal only while text is arriving. Silence lets Rive detect stalls.
    rate.value = phase?.streamLength ? 1 : 0;
    if (!rate.value) return;
    const timer = window.setTimeout(() => {
      rate.value = 0;
    }, 300);
    return () => window.clearTimeout(timer);
  }, [model, phase?.streamLength, phase?.messageId]);

  useEffect(() => {
    cues.current.clear();
  }, [task]);

  useEffect(() => {
    if (!model) return;
    const pose = kingsBotPose(mood, reaction, activity);
    model.enum("activity")!.value = phase?.activity ?? pose.activity;
    model.enum("expressionOverride")!.value = phase
      ? (phase.expression ?? "Auto")
      : pose.expression;
    const gesture = phase
      ? phase.gesture
      : activity
        ? null
        : kingsBotGesture(previous.current, mood, welcome);
    previous.current = mood;
    if (gesture && (!phase || !cues.current.has(phase.cueId))) {
      requestKingsBotGesture(model, gesture);
      if (phase) cues.current.add(phase.cueId);
    }
  }, [
    model,
    mood,
    reaction,
    activity,
    welcome,
    phase?.activity,
    phase?.expression,
    phase?.gesture,
    phase?.cueId,
  ]);

  return (
    <canvas
      ref={canvas}
      data-ready={model !== null}
      className="absolute inset-0 size-full opacity-0 data-[ready=true]:opacity-100"
    />
  );
}
