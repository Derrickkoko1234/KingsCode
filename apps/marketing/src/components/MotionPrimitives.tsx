"use client";

/**
 * High-craft Framer Motion choreography primitives: masked display word reveals,
 * spring viewport entrances, staggered groups, and editorial section headers.
 */

import { animate, motion, useInView, useReducedMotion } from "framer-motion";
import { useEffect, useRef, useState, type ReactNode } from "react";

export const EASE_SHARP = [0.22, 1, 0.36, 1] as const;

interface RevealProps {
  readonly children: ReactNode;
  readonly className?: string;
  readonly delay?: number;
  readonly yOffset?: number;
}

/** Smooth GPU-only viewport entrance (no CSS filter blur to prevent scroll flicker). */
export function Reveal({ children, className, delay = 0, yOffset = 18 }: RevealProps) {
  return (
    <motion.div
      initial={{ opacity: 0, y: yOffset }}
      whileInView={{ opacity: 1, y: 0 }}
      viewport={{ once: true, amount: 0.12 }}
      transition={{ duration: 0.52, delay, ease: EASE_SHARP }}
      className={className}
    >
      {children}
    </motion.div>
  );
}

/**
 * Word-by-word masked baseline slide reveal. Plays on mount by default, or when
 * scrolled into view with `inView`. Words from `highlightFrom` onward receive
 * `highlightClassName` (e.g. a gradient sheen).
 */
export function MaskedWords({
  text,
  className = "",
  delayStart = 0.08,
  inView = false,
  highlightFrom,
  highlightClassName = "",
}: {
  readonly text: string;
  readonly className?: string;
  readonly delayStart?: number;
  readonly inView?: boolean;
  readonly highlightFrom?: number;
  readonly highlightClassName?: string;
}) {
  const words = text.split(" ");
  // Trigger lives on the (unclipped) parent: each word starts translated out of
  // its overflow-hidden mask, so an observer on the word itself would never fire.
  const trigger = inView
    ? { whileInView: "visible", viewport: { once: true, amount: 0.5 } }
    : { animate: "visible" };
  return (
    <motion.span initial="hidden" {...trigger} className={className}>
      {words.map((word, index) => {
        const highlighted = highlightFrom !== undefined && index >= highlightFrom;
        return (
          <span
            key={`${word}-${index}`}
            className="inline-block overflow-hidden pb-[0.16em] align-bottom -mb-[0.16em]"
          >
            <motion.span
              variants={{
                hidden: { y: "105%", opacity: 0 },
                visible: { y: "0%", opacity: 1 },
              }}
              transition={{
                duration: 0.7,
                delay: delayStart + index * 0.045,
                ease: EASE_SHARP,
              }}
              className={`inline-block ${highlighted ? highlightClassName : ""}`}
            >
              {word}
            </motion.span>
            {index < words.length - 1 ? "\u00A0" : ""}
          </span>
        );
      })}
    </motion.span>
  );
}

/** Editorial section heading: pulsing eyebrow, word-by-word title reveal on scroll. */
export function SectionHeader({
  eyebrow,
  title,
  description,
  align = "left",
  className = "",
}: {
  readonly eyebrow: string;
  readonly title: string;
  readonly description?: string;
  readonly align?: "left" | "center";
  readonly className?: string;
}) {
  const isCentered = align === "center";
  return (
    <div className={`${isCentered ? "mx-auto text-center" : ""} max-w-2xl ${className}`}>
      <motion.div
        initial={{ opacity: 0, x: isCentered ? 0 : -8 }}
        whileInView={{ opacity: 1, x: 0 }}
        viewport={{ once: true, amount: 0.8 }}
        transition={{ duration: 0.5, ease: EASE_SHARP }}
        className={`inline-flex items-center gap-2 rounded-full border border-[var(--border)] bg-[var(--surface)]/70 px-3 py-1 font-mono text-[11px] font-medium tracking-[0.09em] text-[var(--accent)] uppercase ${
          isCentered ? "justify-center" : ""
        }`}
      >
        <span className="relative flex h-1.5 w-1.5">
          <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-[var(--accent)] opacity-45 [animation-duration:2.8s]" />
          <span className="relative inline-flex h-1.5 w-1.5 rounded-full bg-[var(--accent)]" />
        </span>
        <span>{eyebrow}</span>
      </motion.div>
      <h2 className="mt-4 text-balance text-3xl font-semibold tracking-[-0.038em] text-[var(--text-primary)] sm:text-[48px] sm:leading-[1.05]">
        <MaskedWords text={title} inView delayStart={0.05} />
      </h2>
      {description && (
        <motion.p
          initial={{ opacity: 0, y: 10 }}
          whileInView={{ opacity: 1, y: 0 }}
          viewport={{ once: true, amount: 0.6 }}
          transition={{ duration: 0.6, delay: 0.25, ease: EASE_SHARP }}
          className="mt-4 text-pretty text-base leading-[1.65] text-[var(--text-secondary)] sm:text-[17px]"
        >
          {description}
        </motion.p>
      )}
    </div>
  );
}

/** Animated number that counts up once when scrolled into view. */
export function CountUp({
  to,
  duration = 1.6,
  decimals = 0,
  className,
}: {
  readonly to: number;
  readonly duration?: number;
  readonly decimals?: number;
  readonly className?: string;
}) {
  const ref = useRef<HTMLSpanElement>(null);
  const isInView = useInView(ref, { once: true, amount: 0.8 });
  const reduceMotion = useReducedMotion();
  const [value, setValue] = useState(0);

  useEffect(() => {
    if (!isInView) return;
    if (reduceMotion) {
      setValue(to);
      return;
    }
    const controls = animate(0, to, {
      duration,
      ease: EASE_SHARP,
      onUpdate: (latest) => setValue(latest),
    });
    return () => controls.stop();
  }, [isInView, reduceMotion, to, duration]);

  return (
    <span ref={ref} className={className}>
      {value.toFixed(decimals)}
    </span>
  );
}

/**
 * Writes pointer coordinates into --mx / --my on whichever `.editorial-card` or
 * `.spotlight` element is under the cursor (one delegated listener for the page).
 */
export function SpotlightTracker() {
  useEffect(() => {
    let frame = 0;
    let lastEvent: PointerEvent | null = null;
    let activeCard: HTMLElement | null = null;

    function setActive(card: HTMLElement | null) {
      if (card === activeCard) return;
      activeCard?.classList.remove("spot-on");
      card?.classList.add("spot-on");
      activeCard = card;
    }

    function flush() {
      frame = 0;
      const event = lastEvent;
      if (!event || !(event.target instanceof Element)) return;
      const card = event.target.closest<HTMLElement>(".editorial-card, .spotlight");
      setActive(card);
      if (!card) return;
      const rect = card.getBoundingClientRect();
      card.style.setProperty("--mx", `${event.clientX - rect.left}px`);
      card.style.setProperty("--my", `${event.clientY - rect.top}px`);
    }

    function onPointerMove(event: PointerEvent) {
      lastEvent = event;
      if (frame === 0) frame = requestAnimationFrame(flush);
    }

    // Cards sliding under a stationary cursor must not light up mid-scroll.
    function onScroll() {
      setActive(null);
    }

    document.addEventListener("pointermove", onPointerMove, { passive: true });
    window.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      document.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("scroll", onScroll);
      if (frame !== 0) cancelAnimationFrame(frame);
    };
  }, []);

  return null;
}

/** GitHub invertocat vector mark. */
export function GitHubMark({ className = "h-4 w-4" }: { readonly className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      xmlns="http://www.w3.org/2000/svg"
      className={className}
      aria-hidden="true"
    >
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0112 6.844c.85.004 1.705.115 2.504.337 1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.019 10.019 0 0022 12.017C22 6.484 17.522 2 12 2z"
      />
    </svg>
  );
}
