/**
 * Tauri child-webview host counterpart to `HostedBrowserWebview`.
 *
 * Renders the fixed slot/device-toolbar container in the main webview and keeps a native
 * Tauri child `WKWebView` synchronized with the slot's on-screen bounds and visibility,
 * hiding the native view whenever the tab is inactive, covered by an app overlay, or
 * undergoing a pointer resize drag.
 */
import type {
  DesktopPreviewColorScheme,
  PreviewViewportSetting,
  ScopedThreadRef,
} from "@t3tools/contracts";
import { useShallow } from "zustand/react/shallow";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import {
  primeTauriPreviewTabInit,
  setTauriPreviewBounds,
  setTauriPreviewVisible,
  type TauriPreviewBounds,
} from "~/bridge/tauriPreviewBridge";
import { previewBridge } from "~/components/preview/previewBridge";
import {
  preventThumbButtonFocus,
  takeThumbButtonNavigation,
} from "~/components/preview/thumbButtons";
import { usePreviewBridge } from "~/components/preview/usePreviewBridge";
import { useClientSettingsHydrated } from "~/hooks/useSettings";
import { useViewportSize } from "~/hooks/useViewportSize";
import { observeResize } from "~/lib/observeResize";
import { cn } from "~/lib/utils";
import { useThreadPreviewState } from "~/previewStateStore";

import { resolveBrowserSurfacePanelRect, useBrowserSurfaceStore } from "./browserSurfaceStore";
import {
  browserViewportSettingKey,
  resolveBrowserViewportLayout,
  resolveFittedBrowserViewport,
  resolveHiddenBrowserViewportSize,
} from "./browserViewportLayout";
import { BrowserDeviceToolbar } from "./BrowserDeviceToolbar";
import { BrowserViewportResizeHandles } from "./BrowserViewportResizeHandles";
import { acquireDesktopTab, type AcquiredDesktopTab, withDesktopTab } from "./desktopTabLifetime";
import { resolveHostedBrowserWebviewWrapperStyle } from "./hostedBrowserWebviewStyle";
import { usePreviewOverlayOccluded, type RectLike } from "./tauriOverlayOcclusion";
import { computeNativePreviewBounds, tauriPreviewBoundsEqual } from "./tauriPreviewBounds";
import { useBrowserLayoutZoomFactor } from "./useBrowserLayoutZoomFactor";
import { useBrowserViewportResize } from "./useBrowserViewportResize";

function readWindowZoomFactor(): number {
  const factor = window.desktopBridge?.getWindowZoomFactor?.();
  return typeof factor === "number" && Number.isFinite(factor) && factor > 0 ? factor : 1;
}

function isPanelResizeHandleTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  return target.closest('[role="separator"], [data-slot="sidebar-rail"]') !== null;
}

export function TauriBrowserWebview(props: {
  readonly threadRef: ScopedThreadRef;
  readonly tabId: string;
  readonly runtimeTabId: string;
  readonly initialUrl: string | null;
  readonly viewport: PreviewViewportSetting;
  readonly pictureInPicture: boolean;
  readonly profileId: string | undefined;
  readonly zoomFactor: number;
  readonly serverDriven?: boolean;
  readonly serverRendering?: {
    readonly colorScheme: DesktopPreviewColorScheme;
    readonly zoomFactor: number;
  };
}) {
  const {
    threadRef,
    tabId,
    runtimeTabId,
    initialUrl,
    viewport,
    zoomFactor,
    profileId,
    serverDriven = false,
    serverRendering,
  } = props;

  const clientSettingsHydrated = useClientSettingsHydrated();
  const tabLeaseRef = useRef<AcquiredDesktopTab | null>(null);
  const wrapperRef = useRef<HTMLDivElement | null>(null);
  const slotRef = useRef<HTMLDivElement | null>(null);
  const [slotElement, setSlotElement] = useState<HTMLDivElement | null>(null);
  const [aspectRatioLocked, setAspectRatioLocked] = useState(false);
  const [documentHidden, setDocumentHidden] = useState(
    () => typeof document !== "undefined" && document.hidden,
  );
  const [panelResizeDragging, setPanelResizeDragging] = useState(false);
  const [measuredRects, setMeasuredRects] = useState<{
    readonly cssRect: RectLike | null;
    readonly nativeBounds: TauriPreviewBounds | null;
  }>({ cssRect: null, nativeBounds: null });

  const lastSentBoundsRef = useRef<TauriPreviewBounds | null>(null);
  const lastSentVisibleRef = useRef<boolean | null>(null);
  const initialUrlRef = useRef(initialUrl);
  const initialProfileIdRef = useRef(profileId);
  const measuredBoundsRef = useRef<TauriPreviewBounds | null>(null);

  const presentation = useBrowserSurfaceStore(
    useShallow((state) => {
      const current = state.byTabId[runtimeTabId];
      return {
        content: current?.content ?? null,
        cornerRadius: current?.cornerRadius ?? 0,
        fitSourceContent: current?.fitSourceContent ?? false,
        fittedSourceContent: current?.fittedSourceContent ?? null,
        rect: resolveBrowserSurfacePanelRect(state.byTabId, runtimeTabId),
        visible: current?.visible ?? false,
        zIndex: current?.zIndex ?? 30,
      };
    }),
  );

  const threadPreviewState = useThreadPreviewState(threadRef);
  const desktopOverlay = threadPreviewState.desktopByTabId[tabId] ?? null;
  const currentNavStatus = desktopOverlay?.navStatus ?? { _tag: "Idle" as const };

  usePreviewBridge({ threadRef, tabId, runtimeTabId, serverDriven });

  const setSlotNode = useCallback((node: HTMLDivElement | null) => {
    slotRef.current = node;
    setSlotElement(node);
  }, []);

  const active = presentation.visible && presentation.rect !== null;
  const lastRect = presentation.rect;
  const layoutZoomFactor = useBrowserLayoutZoomFactor(zoomFactor);
  const viewportWidth = viewport._tag === "fill" ? null : viewport.width;
  const viewportHeight = viewport._tag === "fill" ? null : viewport.height;
  const viewportAspectRatio =
    viewportWidth === null || viewportHeight === null ? null : viewportWidth / viewportHeight;
  const lockedAspectRatio =
    aspectRatioLocked && viewportAspectRatio !== null ? viewportAspectRatio : null;
  const handleAspectRatioChange = (aspectRatio: number | null) => {
    setAspectRatioLocked(aspectRatio !== null);
  };
  const windowSize = useViewportSize();
  const { width: hiddenWidth, height: hiddenHeight } = resolveHiddenBrowserViewportSize({
    setting: viewport,
    zoomFactor: layoutZoomFactor,
    content: presentation.content,
    lastRect,
    windowSize,
  });
  const containerSize =
    active && lastRect ? lastRect : { width: hiddenWidth, height: hiddenHeight };
  const deviceToolbarVisible = active && viewport._tag !== "fill" && !presentation.fitSourceContent;
  const {
    activeDrag,
    commitViewportChange,
    effectiveViewport,
    handleResizeKeyDown,
    handleResizePointerDown,
    layout: viewportLayout,
  } = useBrowserViewportResize({
    target: { threadRef, tabId, runtimeTabId },
    viewport,
    zoomFactor: layoutZoomFactor,
    containerSize,
    deviceToolbarVisible,
    aspectRatio: lockedAspectRatio,
  });
  const fittedSourceViewport =
    presentation.fitSourceContent && lastRect
      ? resolveFittedBrowserViewport(viewport, presentation.fittedSourceContent, layoutZoomFactor)
      : null;
  const layout =
    fittedSourceViewport && lastRect
      ? resolveBrowserViewportLayout(lastRect, fittedSourceViewport, layoutZoomFactor)
      : viewportLayout;

  // Measure the exact visible screen rect of the preview slot clipped by its wrapper and viewport.
  const measureSlot = useCallback(() => {
    const slot = slotRef.current;
    const wrapper = wrapperRef.current;
    if (!active || !slot) {
      measuredBoundsRef.current = null;
      setMeasuredRects((previous) =>
        previous.nativeBounds === null && previous.cssRect === null
          ? previous
          : { cssRect: null, nativeBounds: null },
      );
      return;
    }
    const rawSlot = slot.getBoundingClientRect();
    const cssRect: RectLike = {
      x: rawSlot.left,
      y: rawSlot.top,
      width: rawSlot.width,
      height: rawSlot.height,
    };
    const rawClip = wrapper?.getBoundingClientRect() ?? null;
    const clipRect: RectLike | null = rawClip
      ? {
          x: rawClip.left,
          y: rawClip.top,
          width: rawClip.width,
          height: rawClip.height,
        }
      : null;
    const nativeBounds = computeNativePreviewBounds(
      cssRect,
      clipRect,
      { width: window.innerWidth, height: window.innerHeight },
      readWindowZoomFactor(),
    );
    measuredBoundsRef.current = nativeBounds;
    setMeasuredRects((previous) => {
      const sameCss =
        previous.cssRect !== null &&
        Math.round(previous.cssRect.x) === Math.round(cssRect.x) &&
        Math.round(previous.cssRect.y) === Math.round(cssRect.y) &&
        Math.round(previous.cssRect.width) === Math.round(cssRect.width) &&
        Math.round(previous.cssRect.height) === Math.round(cssRect.height);
      if (sameCss && tauriPreviewBoundsEqual(previous.nativeBounds, nativeBounds)) {
        return previous;
      }
      return { cssRect, nativeBounds };
    });
  }, [active]);

  // Latch the initial URL and profile only until the native tab lease starts. Declared before the
  // lease effect so it runs first in the same commit.
  useEffect(() => {
    if (tabLeaseRef.current !== null) return;
    initialUrlRef.current = initialUrl;
    initialProfileIdRef.current = profileId;
  }, [initialUrl, profileId]);

  // Create and release the native Tauri child webview on tab lifetime.
  useEffect(() => {
    if (!clientSettingsHydrated) return;
    lastSentBoundsRef.current = null;
    lastSentVisibleRef.current = null;
    primeTauriPreviewTabInit(runtimeTabId, {
      url: initialUrlRef.current,
      ...(initialProfileIdRef.current !== undefined
        ? { profileId: initialProfileIdRef.current }
        : {}),
      bounds: measuredBoundsRef.current,
      visible: false,
    });
    const lease = acquireDesktopTab(
      runtimeTabId,
      serverDriven ? { threadId: threadRef.threadId, tabId } : undefined,
    );
    tabLeaseRef.current = lease;
    return () => {
      if (tabLeaseRef.current === lease) tabLeaseRef.current = null;
      lastSentBoundsRef.current = null;
      lastSentVisibleRef.current = false;
      withDesktopTab(runtimeTabId, () => setTauriPreviewVisible(runtimeTabId, false));
      lease.release();
    };
  }, [clientSettingsHydrated, runtimeTabId, serverDriven, tabId, threadRef.threadId]);

  const serverColorScheme = serverRendering?.colorScheme;
  const serverZoomFactor = serverRendering?.zoomFactor;
  useEffect(() => {
    const bridge = window.desktopBridge?.preview;
    if (!bridge || serverColorScheme === undefined) return;
    withDesktopTab(runtimeTabId, () => bridge.setColorScheme(runtimeTabId, serverColorScheme));
  }, [runtimeTabId, serverColorScheme]);
  useEffect(() => {
    const bridge = window.desktopBridge?.preview;
    if (!bridge || serverZoomFactor === undefined) return;
    withDesktopTab(runtimeTabId, () => bridge.setZoomFactor(runtimeTabId, serverZoomFactor));
  }, [runtimeTabId, serverZoomFactor]);

  // Keep document visibility and panel-divider resize drags tracked so native views never steal drag events.
  useEffect(() => {
    const onVisibilityChange = () => setDocumentHidden(document.hidden);
    const onPointerDown = (event: PointerEvent) => {
      if (isPanelResizeHandleTarget(event.target)) {
        setPanelResizeDragging(true);
      }
    };
    const endDrag = () => setPanelResizeDragging(false);

    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("pointerup", endDrag, true);
    window.addEventListener("pointercancel", endDrag, true);
    window.addEventListener("blur", endDrag);
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("pointerup", endDrag, true);
      window.removeEventListener("pointercancel", endDrag, true);
      window.removeEventListener("blur", endDrag);
    };
  }, []);

  // Re-measure whenever layout, presentation rect, scroll, resize, DPR, or CSS transitions change.
  useLayoutEffect(() => {
    measureSlot();
  }, [
    active,
    lastRect?.x,
    lastRect?.y,
    lastRect?.width,
    lastRect?.height,
    layout.viewportX,
    layout.viewportY,
    layout.viewportWidth,
    layout.viewportHeight,
    measureSlot,
  ]);

  useEffect(() => {
    if (!active) return;
    const observed: Element[] = [];
    if (slotRef.current) observed.push(slotRef.current);
    if (wrapperRef.current) observed.push(wrapperRef.current);
    observed.push(
      ...document.querySelectorAll('[data-preview-panel-mode="inline"], [data-slot="sidebar-gap"]'),
    );
    const stopResize = observed.length > 0 ? observeResize(observed, measureSlot) : () => {};

    // Sync continuously during CSS transitions (e.g. sidebar collapse or inline sheet slide).
    let transitionFramesRemaining = 0;
    let transitionRafId: number | null = null;
    const pumpTransitionSync = () => {
      measureSlot();
      transitionFramesRemaining -= 1;
      if (transitionFramesRemaining > 0) {
        transitionRafId = window.requestAnimationFrame(pumpTransitionSync);
      } else {
        transitionRafId = null;
      }
    };
    const startTransitionSync = () => {
      transitionFramesRemaining = 24;
      if (transitionRafId === null) {
        transitionRafId = window.requestAnimationFrame(pumpTransitionSync);
      }
    };

    window.addEventListener("resize", measureSlot);
    window.addEventListener("scroll", measureSlot, true);
    document.addEventListener("transitionrun", startTransitionSync, true);
    document.addEventListener("transitionend", measureSlot, true);
    window.visualViewport?.addEventListener("resize", measureSlot);
    window.visualViewport?.addEventListener("scroll", measureSlot);

    // Re-measure if display scale factor changes (moving window between Retina and external monitor).
    let dprQuery: MediaQueryList | null = null;
    const bindDprListener = () => {
      dprQuery?.removeEventListener("change", onDprChange);
      dprQuery = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      dprQuery.addEventListener("change", onDprChange);
    };
    const onDprChange = () => {
      measureSlot();
      bindDprListener();
    };
    bindDprListener();

    return () => {
      stopResize();
      window.removeEventListener("resize", measureSlot);
      window.removeEventListener("scroll", measureSlot, true);
      document.removeEventListener("transitionrun", startTransitionSync, true);
      document.removeEventListener("transitionend", measureSlot, true);
      window.visualViewport?.removeEventListener("resize", measureSlot);
      window.visualViewport?.removeEventListener("scroll", measureSlot);
      dprQuery?.removeEventListener("change", onDprChange);
      if (transitionRafId !== null) window.cancelAnimationFrame(transitionRafId);
    };
  }, [active, measureSlot]);

  const syncContentPresentation = () => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return;
    useBrowserSurfaceStore.getState().presentContent(runtimeTabId, {
      x: layout.viewportX,
      y: layout.viewportY,
      width: layout.viewportWidth,
      height: layout.viewportHeight,
      scale: layout.viewportScale,
      scrollLeft: wrapper.scrollLeft,
      scrollTop: wrapper.scrollTop,
    });
    measureSlot();
  };

  useEffect(() => {
    const frameId = window.requestAnimationFrame(syncContentPresentation);
    return () => window.cancelAnimationFrame(frameId);
  }, [
    layout.viewportHeight,
    layout.viewportScale,
    layout.viewportWidth,
    layout.viewportX,
    layout.viewportY,
    runtimeTabId,
  ]);

  useEffect(() => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return;
    wrapper.scrollTo({ left: 0, top: 0 });
  }, [runtimeTabId, viewport._tag, viewportHeight, viewportWidth]);

  const occluded = usePreviewOverlayOccluded(
    measuredRects.cssRect,
    active && !documentHidden,
    slotElement,
  );

  const shouldShowNative =
    clientSettingsHydrated &&
    active &&
    !documentHidden &&
    !occluded &&
    activeDrag === null &&
    !panelResizeDragging &&
    measuredRects.nativeBounds !== null;

  // Push bounds and visibility changes to the native Tauri child webview (deduped).
  useEffect(() => {
    if (!clientSettingsHydrated) return;
    const nextBounds = measuredRects.nativeBounds;
    if (nextBounds !== null && !tauriPreviewBoundsEqual(lastSentBoundsRef.current, nextBounds)) {
      lastSentBoundsRef.current = nextBounds;
      withDesktopTab(runtimeTabId, () => setTauriPreviewBounds(runtimeTabId, nextBounds));
    }
    if (lastSentVisibleRef.current !== shouldShowNative) {
      lastSentVisibleRef.current = shouldShowNative;
      withDesktopTab(runtimeTabId, () => setTauriPreviewVisible(runtimeTabId, shouldShowNative));
    }
  }, [clientSettingsHydrated, measuredRects.nativeBounds, runtimeTabId, shouldShowNative]);

  if (!clientSettingsHydrated) return null;

  const navigateThumb = (direction: "back" | "forward") => {
    if (direction === "back") void previewBridge?.goBack(runtimeTabId);
    else void previewBridge?.goForward(runtimeTabId);
  };

  const wrapperStyle = resolveHostedBrowserWebviewWrapperStyle({
    active,
    renderingActive: active,
    keepPaintableWhenInactive: false,
    cornerRadius: presentation.cornerRadius,
    zIndex: presentation.zIndex,
    rect: lastRect,
    hiddenSize: { width: hiddenWidth, height: hiddenHeight },
  });

  const placeholderLabel =
    currentNavStatus._tag !== "Idle"
      ? currentNavStatus.title || currentNavStatus.url
      : (initialUrl ?? "");

  return (
    <div
      ref={wrapperRef}
      className="fixed overflow-hidden bg-muted/35"
      style={{ ...wrapperStyle, overscrollBehavior: "contain" }}
      onScroll={syncContentPresentation}
      onMouseDown={preventThumbButtonFocus}
      onMouseUp={(event) => takeThumbButtonNavigation(event, navigateThumb)}
      data-preview-rendering={active ? "active" : "suspended"}
      data-preview-viewport={runtimeTabId}
      data-tauri-preview-host="true"
    >
      <div className="relative" style={{ width: layout.canvasWidth, height: layout.canvasHeight }}>
        {deviceToolbarVisible && effectiveViewport._tag !== "fill" ? (
          <BrowserDeviceToolbar
            setting={effectiveViewport}
            width={Math.max(1, Math.round(active && lastRect ? lastRect.width : hiddenWidth))}
            aspectRatio={lockedAspectRatio}
            onAspectRatioChange={handleAspectRatioChange}
            onChange={commitViewportChange}
          />
        ) : null}
        <div
          ref={setSlotNode}
          data-preview-tab={runtimeTabId}
          data-preview-server-tab={tabId}
          data-preview-viewport-mode={effectiveViewport._tag}
          data-preview-viewport-key={browserViewportSettingKey(effectiveViewport)}
          data-preview-native-visible={shouldShowNative ? "true" : "false"}
          aria-hidden={active ? undefined : true}
          className={cn(
            "absolute flex items-center justify-center overflow-hidden bg-background/95",
            active && !layout.fillsPanel && "ring-1 ring-border/70 shadow-sm",
          )}
          style={{
            left: layout.viewportX,
            top: layout.viewportY,
            width: layout.viewportWidth,
            height: layout.viewportHeight,
          }}
        >
          {active && !shouldShowNative && placeholderLabel ? (
            <div className="pointer-events-none max-w-xs truncate rounded-md border border-border/60 bg-muted/40 px-3 py-1.5 text-xs text-muted-foreground">
              {placeholderLabel}
            </div>
          ) : null}
        </div>
        {active && effectiveViewport._tag !== "fill" && !fittedSourceViewport ? (
          <>
            <BrowserViewportResizeHandles
              layout={layout}
              activeDirection={activeDrag?.direction ?? null}
              onPointerDown={handleResizePointerDown}
              onKeyDown={handleResizeKeyDown}
            />
            {activeDrag ? (
              <div
                className="pointer-events-none absolute z-40 -translate-x-1/2 rounded-md border border-border/80 bg-background/95 px-2 py-1 text-2xs font-medium tabular-nums text-foreground shadow-md backdrop-blur-sm"
                style={{
                  left: layout.viewportX + layout.viewportWidth / 2,
                  top: layout.viewportY + 10,
                }}
                aria-hidden="true"
              >
                {activeDrag.width} × {activeDrag.height}
              </div>
            ) : null}
          </>
        ) : null}
      </div>
    </div>
  );
}
