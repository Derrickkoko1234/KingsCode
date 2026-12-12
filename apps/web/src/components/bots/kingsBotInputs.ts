/** Stage input only. File validation, attachments and permission actions belong to the host. */
import type { ViewModelInstance } from "@rive-app/webgl2";

function clamp(value: number) {
  return Math.max(-1, Math.min(1, value));
}

/** Forward the contained square's coordinates, including presses without a preceding move. */
export function bindKingsBotInputs(canvas: HTMLCanvasElement, model: ViewModelInstance) {
  const listeners = new AbortController();
  const options = { signal: listeners.signal };
  let scrollTimer: number | undefined;
  function move(event: PointerEvent) {
    const box = canvas.getBoundingClientRect();
    const radius = Math.min(box.width, box.height) / 2;
    if (!radius) return;
    model.number("pointerX")!.value = clamp((event.clientX - box.left - box.width / 2) / radius);
    model.number("pointerY")!.value = clamp((event.clientY - box.top - box.height / 2) / radius);
    model.boolean("pointerInside")!.value = true;
  }
  function clearDrag() {
    model.boolean("dragHover")!.value = false;
  }
  function clear() {
    window.clearTimeout(scrollTimer);
    model.boolean("pressed")!.value = false;
    model.boolean("pointerInside")!.value = false;
    model.number("pointerX")!.value = 0;
    model.number("pointerY")!.value = 0;
    model.number("scrollVelocity")!.value = 0;
    clearDrag();
  }
  canvas.addEventListener("pointerenter", move, options);
  canvas.addEventListener("pointermove", move, options);
  canvas.addEventListener(
    "pointerdown",
    (event) => {
      move(event);
      model.boolean("pressed")!.value = true;
    },
    options,
  );
  canvas.addEventListener(
    "pointerup",
    (event) => {
      move(event);
      model.boolean("pressed")!.value = false;
    },
    options,
  );
  canvas.addEventListener("pointerleave", clear, options);
  canvas.addEventListener("pointercancel", clear, options);
  window.addEventListener("blur", clear, options);
  document.addEventListener("visibilitychange", clear, options);
  function drag(event: DragEvent) {
    model.boolean("dragHover")!.value = event.dataTransfer?.types.includes("Files") ?? false;
  }
  canvas.addEventListener("dragenter", drag, options);
  canvas.addEventListener("dragover", drag, options);
  canvas.addEventListener("dragleave", clearDrag, options);
  window.addEventListener("drop", clearDrag, { ...options, capture: true });
  window.addEventListener("dragend", clearDrag, options);
  canvas.addEventListener(
    "wheel",
    (event) => {
      model.number("scrollVelocity")!.value = clamp(event.deltaY / 100);
      window.clearTimeout(scrollTimer);
      scrollTimer = window.setTimeout(() => {
        model.number("scrollVelocity")!.value = 0;
      }, 120);
    },
    { ...options, passive: true },
  );
  return () => {
    listeners.abort();
    window.clearTimeout(scrollTimer);
  };
}

/** Direct requests stay below the ID range Rive reserves for its own queue. */
export function requestKingsBotGesture(model: ViewModelInstance, gesture: string) {
  const input = model.enum("gesture");
  if (!input?.values.includes(gesture) || gesture === "None") return;
  const id = model.number("requestId")!;
  if (id.value >= 15_999_999) return;
  input.value = gesture;
  id.value += 1;
  model.trigger("gestureRequest")!.trigger();
}
