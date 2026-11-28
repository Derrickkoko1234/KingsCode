/**
 * Explicit JS scroll-pinning hook for WKWebView, which lacks CSS `overflow-anchor`.
 */
import { type DependencyList, type RefObject, useEffect, useRef } from "react";

const DEFAULT_BOTTOM_THRESHOLD_PX = 32;

/**
 * Keeps `containerRef` pinned to its bottom while content streams in, pausing
 * automatically if the user scrolls up past `thresholdPx` and resuming when
 * the user returns near the bottom.
 */
export function useStickToBottom(
  containerRef: RefObject<HTMLElement | null>,
  deps: DependencyList,
  thresholdPx: number = DEFAULT_BOTTOM_THRESHOLD_PX,
): void {
  const isPinnedRef = useRef(true);

  useEffect(() => {
    const element = containerRef.current;
    if (!element) {
      return;
    }

    const handleScroll = () => {
      const distanceFromBottom =
        element.scrollHeight - element.clientHeight - element.scrollTop;
      isPinnedRef.current = distanceFromBottom <= thresholdPx;
    };

    element.addEventListener("scroll", handleScroll, { passive: true });
    return () => {
      element.removeEventListener("scroll", handleScroll);
    };
  }, [containerRef, thresholdPx]);

  useEffect(() => {
    const element = containerRef.current;
    if (!element || !isPinnedRef.current) {
      return;
    }
    element.scrollTop = element.scrollHeight - element.clientHeight;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
}
