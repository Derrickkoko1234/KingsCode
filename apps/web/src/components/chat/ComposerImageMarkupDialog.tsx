import { useGT } from "gt-react";
import { ArrowUpRightIcon, PencilIcon, SquareIcon, Trash2Icon, Undo2Icon } from "lucide-react";
import {
  type PointerEvent as ReactPointerEvent,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";

import type { ComposerImageAttachment } from "../../composerDraftStore";
import { cn } from "~/lib/utils";
import { Button } from "../ui/button";
import { Dialog, DialogDescription, DialogPopup, DialogTitle } from "../ui/dialog";
import { composerFloatingLayerProps } from "./composerEventScope";
import {
  clearShapes,
  DEFAULT_MARKUP_STROKE_WIDTH,
  hasMarkupShapeContent,
  MARKUP_STROKE_COLORS,
  MARKUP_STROKE_WIDTHS,
  MAX_MARKUP_EXPORT_EDGE,
  type MarkupPoint,
  type MarkupShape,
  type MarkupTool,
  normalizeMarkupPoint,
  pushShape,
  renderMarkupShapes,
  undoShape,
} from "./composerImageMarkup.logic";

interface LoadedMarkupImage {
  readonly element: HTMLImageElement;
  readonly width: number;
  readonly height: number;
}

interface CanvasDisplaySize {
  readonly width: number;
  readonly height: number;
}

function pointFromPointer(
  event: { readonly clientX: number; readonly clientY: number },
  canvas: HTMLCanvasElement,
): MarkupPoint {
  const bounds = canvas.getBoundingClientRect();
  if (bounds.width <= 0 || bounds.height <= 0) return { x: 0, y: 0 };
  return normalizeMarkupPoint({
    x: (event.clientX - bounds.left) / bounds.width,
    y: (event.clientY - bounds.top) / bounds.height,
  });
}

function extendMarkupShape(shape: MarkupShape, point: MarkupPoint): MarkupShape {
  if (shape.type !== "freehand") {
    return { ...shape, end: point };
  }
  const previous = shape.points.at(-1);
  if (previous && Math.hypot(point.x - previous.x, point.y - previous.y) < 0.0005) {
    return shape;
  }
  return { ...shape, points: [...shape.points, point] };
}

function annotatedPngName(originalName: string): string {
  const name = originalName.trim() || "image";
  const extensionIndex = name.lastIndexOf(".");
  const basename = extensionIndex > 0 ? name.slice(0, extensionIndex) : name;
  return `${basename || "image"}.png`;
}

/** Lightweight pointer-driven markup editor for one composer image attachment. */
/**
 * The image with its markup drawn on, as a PNG capped at `MAX_MARKUP_EXPORT_EDGE`, or `null` when
 * the canvas cannot draw or encode it.
 */
async function exportMarkedUpImage(
  loadedImage: LoadedMarkupImage,
  shapes: Parameters<typeof renderMarkupShapes>[3],
  originalName: string,
): Promise<File | null> {
  const scale = Math.min(
    1,
    MAX_MARKUP_EXPORT_EDGE / Math.max(loadedImage.width, loadedImage.height),
  );
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(loadedImage.width * scale));
  canvas.height = Math.max(1, Math.round(loadedImage.height * scale));
  const context = canvas.getContext("2d");
  if (!context) return null;
  context.imageSmoothingEnabled = true;
  context.imageSmoothingQuality = "high";
  context.drawImage(loadedImage.element, 0, 0, canvas.width, canvas.height);
  renderMarkupShapes(context, canvas.width, canvas.height, shapes);
  const blob = await new Promise<Blob | null>((resolve) => {
    canvas.toBlob(resolve, "image/png");
  });
  if (!blob) return null;
  return new File([blob], annotatedPngName(originalName), {
    type: "image/png",
    lastModified: Date.now(),
  });
}

export function ComposerImageMarkupDialog({
  image,
  onSave,
  onClose,
}: {
  readonly image: ComposerImageAttachment;
  readonly onSave: (file: File, previewUrl: string) => boolean | Promise<boolean>;
  readonly onClose: () => void;
}) {
  const gt = useGT();
  const [tool, setTool] = useState<MarkupTool>("rect");
  const [color, setColor] = useState<string>(MARKUP_STROKE_COLORS[0]);
  const [strokeWidth, setStrokeWidth] = useState<number>(DEFAULT_MARKUP_STROKE_WIDTH);
  const [shapes, setShapes] = useState<ReadonlyArray<MarkupShape>>(clearShapes);
  const [draftShape, setDraftShape] = useState<MarkupShape | null>(null);
  const [loadedImage, setLoadedImage] = useState<LoadedMarkupImage | null>(null);
  const [canvasSize, setCanvasSize] = useState<CanvasDisplaySize | null>(null);
  const [isSaving, setIsSaving] = useState(false);
  const [error, setError] = useState<"load" | "apply" | null>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const surfaceRef = useRef<HTMLDivElement>(null);
  const activePointerIdRef = useRef<number | null>(null);
  const activeShapeRef = useRef<MarkupShape | null>(null);

  useEffect(() => {
    let disposed = false;
    const objectUrl = URL.createObjectURL(image.file);
    const element = new Image();
    element.onload = () => {
      if (disposed) return;
      if (element.naturalWidth <= 0 || element.naturalHeight <= 0) {
        setError("load");
        return;
      }
      setLoadedImage({
        element,
        width: element.naturalWidth,
        height: element.naturalHeight,
      });
    };
    element.onerror = () => {
      if (!disposed) setError("load");
    };
    element.src = objectUrl;
    return () => {
      disposed = true;
      URL.revokeObjectURL(objectUrl);
    };
  }, [image.file]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- fits the canvas to the available dialog space while preserving the image aspect ratio
  useLayoutEffect(() => {
    const surface = surfaceRef.current;
    if (!surface || !loadedImage) return;
    const resize = () => {
      const bounds = surface.getBoundingClientRect();
      if (bounds.width <= 0 || bounds.height <= 0) return;
      const scale = Math.min(bounds.width / loadedImage.width, bounds.height / loadedImage.height);
      setCanvasSize({
        width: Math.max(1, Math.floor(loadedImage.width * scale)),
        height: Math.max(1, Math.floor(loadedImage.height * scale)),
      });
    };
    const observer = new ResizeObserver(resize);
    observer.observe(surface);
    resize();
    return () => observer.disconnect();
  }, [loadedImage]);

  useLayoutEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !loadedImage || !canvasSize) return;
    const pixelRatio = Math.min(window.devicePixelRatio || 1, 2);
    const pixelWidth = Math.max(1, Math.round(canvasSize.width * pixelRatio));
    const pixelHeight = Math.max(1, Math.round(canvasSize.height * pixelRatio));
    if (canvas.width !== pixelWidth) canvas.width = pixelWidth;
    if (canvas.height !== pixelHeight) canvas.height = pixelHeight;
    const context = canvas.getContext("2d");
    if (!context) return;
    context.clearRect(0, 0, canvas.width, canvas.height);
    context.imageSmoothingEnabled = true;
    context.imageSmoothingQuality = "high";
    context.drawImage(loadedImage.element, 0, 0, canvas.width, canvas.height);
    renderMarkupShapes(
      context,
      canvas.width,
      canvas.height,
      draftShape ? [...shapes, draftShape] : shapes,
    );
  }, [canvasSize, draftShape, loadedImage, shapes]);

  const startPointer = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (isSaving || event.button !== 0 || activePointerIdRef.current !== null) return;
    event.preventDefault();
    const point = pointFromPointer(event, event.currentTarget);
    const style = { color, strokeWidth };
    const shape: MarkupShape =
      tool === "freehand"
        ? { ...style, type: "freehand", points: [point] }
        : { ...style, type: tool, start: point, end: point };
    activePointerIdRef.current = event.pointerId;
    activeShapeRef.current = shape;
    event.currentTarget.setPointerCapture(event.pointerId);
    setDraftShape(shape);
  };

  const movePointer = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (activePointerIdRef.current !== event.pointerId || !activeShapeRef.current) return;
    event.preventDefault();
    const coalesced = event.nativeEvent.getCoalescedEvents?.() ?? [];
    const pointerEvents = coalesced.length > 0 ? coalesced : [event.nativeEvent];
    let nextShape = activeShapeRef.current;
    for (const pointerEvent of pointerEvents) {
      nextShape = extendMarkupShape(nextShape, pointFromPointer(pointerEvent, event.currentTarget));
    }
    activeShapeRef.current = nextShape;
    setDraftShape(nextShape);
  };

  const finishPointer = (event: ReactPointerEvent<HTMLCanvasElement>, commit: boolean) => {
    if (activePointerIdRef.current !== event.pointerId) return;
    const activeShape = activeShapeRef.current;
    const nextShape = activeShape
      ? extendMarkupShape(activeShape, pointFromPointer(event, event.currentTarget))
      : null;
    activePointerIdRef.current = null;
    activeShapeRef.current = null;
    setDraftShape(null);
    if (commit && nextShape && hasMarkupShapeContent(nextShape)) {
      setShapes((current) => pushShape(current, nextShape));
    }
  };

  const applyMarkup = async () => {
    if (!loadedImage || shapes.length === 0 || draftShape !== null || isSaving) return;
    setIsSaving(true);
    setError(null);
    const file = await exportMarkedUpImage(loadedImage, shapes, image.name).catch(() => null);
    if (!file) {
      setIsSaving(false);
      setError("apply");
      return;
    }
    const previewUrl = URL.createObjectURL(file);
    const accepted = await Promise.resolve()
      .then(() => onSave(file, previewUrl))
      .catch(() => false);
    if (!accepted) {
      URL.revokeObjectURL(previewUrl);
      setIsSaving(false);
      setError("apply");
      return;
    }
    onClose();
  };

  const tools = [
    { tool: "rect", label: gt("Rectangle"), Icon: SquareIcon },
    { tool: "arrow", label: gt("Arrow"), Icon: ArrowUpRightIcon },
    { tool: "freehand", label: gt("Freehand"), Icon: PencilIcon },
  ] as const;
  const colorLabels: Record<string, string> = {
    "#ef4444": gt("Red"),
    "#f59e0b": gt("Amber"),
    "#3b82f6": gt("Blue"),
    "#22c55e": gt("Green"),
    "#ffffff": gt("White"),
  };
  const strokeLabels = [gt("Thin stroke"), gt("Medium stroke"), gt("Thick stroke")];

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !isSaving) onClose();
      }}
    >
      <DialogPopup
        {...composerFloatingLayerProps}
        className="flex h-[min(85dvh,54rem)] w-[calc(100vw-2rem)] max-w-4xl flex-col overflow-hidden p-0"
        showCloseButton={false}
      >
        <DialogTitle className="border-b px-4 py-3 text-base">
          {gt("Annotate {name}", { name: image.name })}
        </DialogTitle>
        <DialogDescription className="sr-only">
          {gt("Draw rectangles, arrows, or freehand strokes on this image.")}
        </DialogDescription>

        <div className="flex flex-wrap items-center gap-2 border-b px-3 py-2">
          <div className="flex items-center gap-1" role="group" aria-label={gt("Markup tool")}>
            {tools.map(({ tool: toolName, label, Icon }) => (
              <Button
                key={toolName}
                variant={tool === toolName ? "secondary" : "ghost"}
                size="compact"
                aria-label={label}
                aria-pressed={tool === toolName}
                disabled={isSaving}
                onClick={() => setTool(toolName)}
              >
                <Icon />
                <span className="hidden sm:inline">{label}</span>
              </Button>
            ))}
          </div>

          <span className="mx-1 h-5 w-px bg-border" aria-hidden="true" />

          <div className="flex items-center gap-1" role="group" aria-label={gt("Stroke color")}>
            {MARKUP_STROKE_COLORS.map((strokeColor) => (
              <button
                key={strokeColor}
                type="button"
                className={cn(
                  "size-6 cursor-pointer rounded-full border border-black/15 outline-none transition-shadow hover:scale-110 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background disabled:pointer-events-none disabled:opacity-64",
                  color === strokeColor && "ring-2 ring-ring ring-offset-2 ring-offset-background",
                  strokeColor === "#ffffff" && "border-border",
                )}
                style={{ backgroundColor: strokeColor }}
                aria-label={colorLabels[strokeColor]}
                aria-pressed={color === strokeColor}
                disabled={isSaving}
                onClick={() => setColor(strokeColor)}
              />
            ))}
          </div>

          <span className="mx-1 h-5 w-px bg-border" aria-hidden="true" />

          <div className="flex items-center gap-1" role="group" aria-label={gt("Stroke width")}>
            {MARKUP_STROKE_WIDTHS.map((width, index) => (
              <Button
                key={width}
                variant={strokeWidth === width ? "secondary" : "ghost"}
                size="icon-sm"
                aria-label={strokeLabels[index]}
                aria-pressed={strokeWidth === width}
                disabled={isSaving}
                onClick={() => setStrokeWidth(width)}
              >
                <span
                  className="block w-4 rounded-full bg-current"
                  style={{ height: `${Math.max(1, width * 400)}px` }}
                  aria-hidden="true"
                />
              </Button>
            ))}
          </div>

          <span className="mx-1 hidden h-5 w-px bg-border sm:block" aria-hidden="true" />

          <Button
            variant="ghost"
            size="compact"
            aria-label={gt("Undo")}
            disabled={isSaving || shapes.length === 0}
            onClick={() => setShapes(undoShape)}
          >
            <Undo2Icon />
            <span className="hidden md:inline">{gt("Undo")}</span>
          </Button>
          <Button
            variant="ghost"
            size="compact"
            aria-label={gt("Clear")}
            disabled={isSaving || shapes.length === 0}
            onClick={() => setShapes(clearShapes())}
          >
            <Trash2Icon />
            <span className="hidden md:inline">{gt("Clear")}</span>
          </Button>
        </div>

        <div className="min-h-0 flex-1 bg-muted/40 p-3">
          <div
            ref={surfaceRef}
            className="flex size-full items-center justify-center overflow-hidden"
          >
            {loadedImage && canvasSize ? (
              <canvas
                ref={canvasRef}
                className="block max-h-full max-w-full cursor-crosshair touch-none select-none rounded-sm bg-background shadow-sm"
                style={{ width: canvasSize.width, height: canvasSize.height }}
                aria-label={gt("Markup canvas for {name}", { name: image.name })}
                onPointerDown={startPointer}
                onPointerMove={movePointer}
                onPointerUp={(event) => finishPointer(event, true)}
                onPointerCancel={(event) => finishPointer(event, false)}
                onLostPointerCapture={(event) => finishPointer(event, false)}
              >
                {gt("Draw rectangles, arrows, or freehand strokes on this image.")}
              </canvas>
            ) : (
              <p
                className="text-secondary-label text-sm"
                role={error === "load" ? "alert" : undefined}
              >
                {error === "load"
                  ? gt("This image could not be loaded for annotation.")
                  : gt("Loading image…")}
              </p>
            )}
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 border-t bg-muted/30 px-4 py-3">
          <p className="text-destructive text-sm" role={error === "apply" ? "alert" : undefined}>
            {error === "apply" ? gt("Could not apply markup. Try again.") : null}
          </p>
          <div className="ms-auto flex items-center gap-2">
            <Button variant="outline" disabled={isSaving} onClick={onClose}>
              {gt("Cancel")}
            </Button>
            <Button
              data-slot="dialog-action"
              disabled={!loadedImage || shapes.length === 0 || draftShape !== null || isSaving}
              onClick={() => void applyMarkup()}
            >
              {isSaving ? gt("Applying…") : gt("Apply markup")}
            </Button>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}
