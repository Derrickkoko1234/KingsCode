"use client";

/**
 * Floating real 2x Retina KingsCode desktop application window set directly
 * over the alpine-dusk hero canvas, featuring 3D scroll-linked perspective
 * settling, spring-animated view tabs, and interactive UI callout pins.
 */

import { AnimatePresence, motion } from "framer-motion";
import {
  ArrowLeftRight,
  CheckCircle2,
  GitPullRequest,
  Info,
  Moon,
  ShieldCheck,
  Sun,
  Terminal,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { EASE_SHARP } from "./MotionPrimitives";

type ShowcaseViewId = "workspace-dark" | "approval-dark" | "terminal-dark" | "workspace-light";

interface ShowcaseView {
  readonly id: ShowcaseViewId;
  readonly label: string;
  readonly src: string;
  readonly alt: string;
  readonly caption: string;
  readonly isLight: boolean;
}

const SHOWCASE_VIEWS: readonly ShowcaseView[] = [
  {
    id: "workspace-dark",
    label: "Workspace & Diff",
    src: "/screenshots/workspace-dark.png",
    alt: "Real KingsCode desktop app in dark mode showing multi-project sidebar, Claude Opus thread, and expanded Rust diff panel",
    caption: "Multi-project sidebar, live tool timeline, and expanded Rust diff panel.",
    isLight: false,
  },
  {
    id: "approval-dark",
    label: "Tool Approvals",
    src: "/screenshots/approval-dark.png",
    alt: "Real KingsCode desktop app showing a live supervised command approval card with raw command JSON and project rule pattern",
    caption: "Inspect exact command payloads with Decline, Approve, and persistent rule patterns.",
    isLight: false,
  },
  {
    id: "terminal-dark",
    label: "Embedded PTY",
    src: "/screenshots/terminal-dark.png",
    alt: "Real KingsCode desktop app showing the embedded binary WebSocket PTY terminal drawer open beneath the composer",
    caption: "OS-thread portable-pty terminal drawer over binary WebSocket frames.",
    isLight: false,
  },
  {
    id: "workspace-light",
    label: "Light Theme",
    src: "/screenshots/workspace-light.png",
    alt: "Real KingsCode desktop app in native light mode with crisp zinc surfaces and syntax-highlighted diff",
    caption: "Native light & dark palettes with VS Code / Open VSX theme import.",
    isLight: true,
  },
];

interface HotspotPin {
  readonly id: string;
  readonly title: string;
  readonly detail: string;
  readonly left: string;
  readonly top: string;
  readonly cardAlign: "left" | "center" | "right";
}

const WORKSPACE_HOTSPOTS: readonly HotspotPin[] = [
  {
    id: "sidebar",
    title: "Parallel Worktree Threads",
    detail: "Each thread runs in its own locked Git worktree stored locally in SQLite.",
    left: "12%",
    top: "30%",
    cardAlign: "left",
  },
  {
    id: "composer",
    title: "Native Model & Effort Picker",
    detail: "Reads live models, effort tiers, and slash commands directly from your local CLI.",
    left: "48%",
    top: "91%",
    cardAlign: "center",
  },
  {
    id: "diff",
    title: "Live Syntax-Highlighted Diffs",
    detail: "Debounced Rust workspace watchers stream changes straight into the diff pane.",
    left: "77%",
    top: "44%",
    cardAlign: "right",
  },
];

const VIEW_ICONS = {
  "workspace-dark": Moon,
  "approval-dark": ShieldCheck,
  "terminal-dark": Terminal,
  "workspace-light": Sun,
} as const;

const ACTIVITY_EVENTS = [
  {
    id: "approval",
    Icon: ShieldCheck,
    tint: "text-amber-300 bg-amber-400/15",
    title: "Approval requested",
    detail: "cargo test -p kingscode-git",
  },
  {
    id: "tests",
    Icon: CheckCircle2,
    tint: "text-emerald-300 bg-emerald-400/15",
    title: "18 tests passed",
    detail: "crates/git · worktree_lock",
  },
  {
    id: "pr",
    Icon: GitPullRequest,
    tint: "text-violet-300 bg-violet-400/15",
    title: "PR #142 opened",
    detail: "gh checks passing",
  },
  {
    id: "handoff",
    Icon: ArrowLeftRight,
    tint: "text-sky-300 bg-sky-400/15",
    title: "Handoff → Codex",
    detail: "Thread context carried over",
  },
] as const;

const RUNNING_AGENTS = [
  { name: "Claude Code", color: "#E89B6C", branch: "fix/worktree-lock", progress: 0.82 },
  { name: "Codex", color: "#60D394", branch: "feat/stripe-webhooks", progress: 0.54 },
  { name: "Antigravity", color: "#7C8CFF", branch: "feat/live-preview", progress: 0.31 },
] as const;

/** Cycling glass notification that floats over the window's left edge. */
function LiveActivityToast() {
  const [index, setIndex] = useState(0);

  useEffect(() => {
    const timer = window.setInterval(() => {
      setIndex((current) => (current + 1) % ACTIVITY_EVENTS.length);
    }, 3200);
    return () => window.clearInterval(timer);
  }, []);

  const event = ACTIVITY_EVENTS[index];

  return (
    <motion.div
      initial={{ opacity: 0, x: -24, scale: 0.94 }}
      animate={{ opacity: 1, x: 0, scale: 1 }}
      transition={{ duration: 0.7, delay: 1.25, ease: EASE_SHARP }}
      className="pointer-events-none absolute top-[17%] -left-10 z-30 hidden xl:block"
    >
      <div className="animate-float w-[252px] rounded-2xl border border-white/14 bg-[#12141a]/95 p-3 shadow-[0_24px_60px_-18px_rgba(0,0,0,0.7)]">
        <div className="mb-2 flex items-center justify-between font-mono text-[10px] text-neutral-500">
          <span className="inline-flex items-center gap-1.5">
            <span className="relative flex h-1.5 w-1.5">
              <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-emerald-400 opacity-60" />
              <span className="relative inline-flex h-1.5 w-1.5 rounded-full bg-emerald-400" />
            </span>
            LIVE ACTIVITY
          </span>
          <span>now</span>
        </div>
        <div className="relative h-[42px] overflow-hidden">
          <AnimatePresence mode="popLayout" initial={false}>
            <motion.div
              key={event.id}
              initial={{ y: 26, opacity: 0 }}
              animate={{ y: 0, opacity: 1 }}
              exit={{ y: -26, opacity: 0 }}
              transition={{ duration: 0.45, ease: EASE_SHARP }}
              className="absolute inset-0 flex items-center gap-2.5"
            >
              <span
                className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-xl ${event.tint}`}
              >
                <event.Icon className="h-4 w-4" />
              </span>
              <span className="min-w-0">
                <span className="block text-[13px] font-semibold text-white">{event.title}</span>
                <span className="block truncate font-mono text-[10.5px] text-neutral-400">
                  {event.detail}
                </span>
              </span>
            </motion.div>
          </AnimatePresence>
        </div>
      </div>
    </motion.div>
  );
}

/** Parallel agents card that floats over the window's right edge. */
function ParallelAgentsToast() {
  return (
    <motion.div
      initial={{ opacity: 0, x: 24, scale: 0.94 }}
      animate={{ opacity: 1, x: 0, scale: 1 }}
      transition={{ duration: 0.7, delay: 1.45, ease: EASE_SHARP }}
      className="pointer-events-none absolute -right-10 bottom-[14%] z-30 hidden xl:block"
    >
      <div className="animate-float-slow w-[264px] rounded-2xl border border-white/14 bg-[#12141a]/95 p-3.5 shadow-[0_24px_60px_-18px_rgba(0,0,0,0.7)] [animation-delay:-3s]">
        <div className="flex items-center justify-between">
          <span className="text-[13px] font-semibold text-white">3 agents in parallel</span>
          <span className="flex -space-x-1.5">
            {RUNNING_AGENTS.map((agent) => (
              <span
                key={agent.name}
                className="h-4 w-4 rounded-full ring-2 ring-[#12141a]"
                style={{ backgroundColor: agent.color }}
              />
            ))}
          </span>
        </div>
        <div className="mt-3 space-y-2.5">
          {RUNNING_AGENTS.map((agent, index) => (
            <div key={agent.name}>
              <div className="flex items-center justify-between font-mono text-[10px]">
                <span className="text-neutral-300">{agent.branch}</span>
                <span className="text-neutral-500">{agent.name}</span>
              </div>
              <div className="mt-1 h-1 overflow-hidden rounded-full bg-white/[0.08]">
                <motion.div
                  initial={{ scaleX: 0 }}
                  animate={{ scaleX: [0, agent.progress, agent.progress, 0] }}
                  transition={{
                    duration: 7,
                    times: [0, 0.45, 0.9, 1],
                    delay: 1.6 + index * 0.35,
                    repeat: Infinity,
                    ease: "easeInOut",
                  }}
                  className="h-full origin-left rounded-full"
                  style={{ backgroundColor: agent.color }}
                />
              </div>
            </div>
          ))}
        </div>
      </div>
    </motion.div>
  );
}

export function HeroWorkspaceDemo() {
  const stageRef = useRef<HTMLDivElement>(null);
  const [activeId, setActiveId] = useState<ShowcaseViewId>("workspace-dark");
  const [activeHotspot, setActiveHotspot] = useState<string | null>(null);
  const [showPins, setShowPins] = useState(true);

  const activeView = SHOWCASE_VIEWS.find((view) => view.id === activeId) ?? SHOWCASE_VIEWS[0];

  function handleViewChange(id: ShowcaseViewId) {
    setActiveId(id);
    setActiveHotspot(null);
  }

  return (
    <div
      id="interface"
      ref={stageRef}
      className="mx-auto mt-12 max-w-[1140px] scroll-mt-24 sm:mt-14"
    >
      {/* Frosted View Switcher directly on the hero canvas */}
      <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
        <div
          role="tablist"
          aria-label="KingsCode real desktop views"
          className="inline-flex flex-wrap items-center gap-1 rounded-full border border-white/24 bg-black/32 p-1 shadow-[0_8px_24px_-8px_rgba(0,0,0,0.35)]"
        >
          {SHOWCASE_VIEWS.map((view) => {
            const isSelected = view.id === activeView.id;
            const Icon = VIEW_ICONS[view.id];
            return (
              <button
                key={view.id}
                type="button"
                role="tab"
                aria-selected={isSelected}
                onClick={() => handleViewChange(view.id)}
                className={`relative inline-flex items-center gap-1.5 rounded-full px-3.5 py-1.5 text-xs font-medium transition-colors ${
                  isSelected ? "text-[#141413]" : "text-white/85 hover:text-white"
                }`}
              >
                {isSelected && (
                  <motion.span
                    layoutId="hero-stage-pill"
                    transition={{ type: "spring", stiffness: 420, damping: 32 }}
                    className="absolute inset-0 rounded-full bg-white shadow-sm"
                  />
                )}
                <Icon className="relative z-10 h-3.5 w-3.5" />
                <span className="relative z-10">{view.label}</span>
              </button>
            );
          })}
        </div>

        {activeId === "workspace-dark" && (
          <motion.button
            whileHover={{ scale: 1.03 }}
            whileTap={{ scale: 0.96 }}
            type="button"
            onClick={() => {
              setShowPins((prev) => !prev);
              setActiveHotspot(null);
            }}
            className="hidden items-center gap-1.5 rounded-full border border-white/24 bg-black/30 px-3.5 py-1.5 text-[11px] font-medium text-white/90 transition-colors hover:bg-black/48 sm:inline-flex"
          >
            <Info className="h-3.5 w-3.5" />
            <span>{showPins ? "Hide callouts" : "Inspect UI"}</span>
          </motion.button>
        )}
      </div>

      {/* Floating Real KingsCode macOS Desktop Window */}
      <div className="relative">
        <LiveActivityToast />
        <ParallelAgentsToast />
        <div
          className={`relative overflow-hidden rounded-[14px] transition-colors duration-300 sm:rounded-[16px] ${
            activeView.isLight
              ? "macos-window-elevation-light bg-[#FAFAFA]"
              : "macos-window-elevation bg-black"
          }`}
        >
          {/* Top specular glass glint across the macOS titlebar */}
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-x-0 top-0 z-20 h-px bg-gradient-to-r from-transparent via-white/40 to-transparent"
          />

          <div
            className={`flex h-9 items-center justify-between border-b px-4 transition-colors duration-300 ${
              activeView.isLight
                ? "border-black/[0.08] bg-[#F4F4F5] text-neutral-500"
                : "border-white/[0.08] bg-[#0B0B0D] text-neutral-400"
            }`}
          >
            <div className="flex items-center gap-2" aria-hidden="true">
              <span className="h-2.5 w-2.5 rounded-full bg-[#FF5F57]" />
              <span className="h-2.5 w-2.5 rounded-full bg-[#FEBC2E]" />
              <span className="h-2.5 w-2.5 rounded-full bg-[#28C840]" />
            </div>
            <span className="font-mono text-[11px] tracking-tight">
              KingsCode — kingscode / fix/worktree-lock
            </span>
            <div className="w-12" aria-hidden="true" />
          </div>

          <div className="relative aspect-[1440/900] w-full overflow-hidden bg-black">
            <AnimatePresence mode="wait">
              <motion.img
                key={activeView.id}
                src={activeView.src}
                alt={activeView.alt}
                initial={{ opacity: 0.35, scale: 1.008 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0.35, scale: 0.996 }}
                transition={{ duration: 0.26, ease: EASE_SHARP }}
                className="h-full w-full object-cover object-top"
                draggable={false}
              />
            </AnimatePresence>

            {activeId === "workspace-dark" && showPins && (
              <div className="pointer-events-none absolute inset-0 hidden md:block">
                {WORKSPACE_HOTSPOTS.map((pin) => {
                  const isOpen = activeHotspot === pin.id;
                  const alignClass =
                    pin.cardAlign === "left"
                      ? "left-0"
                      : pin.cardAlign === "right"
                        ? "right-0"
                        : "left-1/2 -translate-x-1/2";
                  const verticalClass = pin.id === "composer" ? "bottom-9" : "top-9";

                  return (
                    <div
                      key={pin.id}
                      style={{ left: pin.left, top: pin.top }}
                      className="pointer-events-auto absolute -translate-x-1/2 -translate-y-1/2"
                    >
                      <motion.button
                        whileHover={{ scale: 1.18 }}
                        whileTap={{ scale: 0.92 }}
                        type="button"
                        onClick={() => setActiveHotspot(isOpen ? null : pin.id)}
                        onMouseEnter={() => setActiveHotspot(pin.id)}
                        onMouseLeave={() => setActiveHotspot(null)}
                        aria-label={pin.title}
                        className="group relative flex h-7 w-7 items-center justify-center rounded-full border border-white/50 bg-black/78 text-white shadow-lg"
                      >
                        <span className="absolute inset-0 animate-ping rounded-full bg-white/35 [animation-duration:2.4s]" />
                        <span className="relative h-2 w-2 rounded-full bg-white" />
                      </motion.button>

                      <AnimatePresence>
                        {isOpen && (
                          <motion.div
                            initial={{ opacity: 0, y: 8, scale: 0.94 }}
                            animate={{ opacity: 1, y: 0, scale: 1 }}
                            exit={{ opacity: 0, y: 4, scale: 0.95 }}
                            transition={{ type: "spring", stiffness: 420, damping: 28 }}
                            className={`absolute z-30 w-64 rounded-2xl border border-white/18 bg-[#111318]/94 p-3.5 text-left shadow-2xl ${alignClass} ${verticalClass}`}
                          >
                            <div className="text-xs font-semibold text-white">{pin.title}</div>
                            <p className="mt-1 text-[11px] leading-relaxed text-neutral-300">
                              {pin.detail}
                            </p>
                          </motion.div>
                        )}
                      </AnimatePresence>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      </div>

      <div className="mt-4 flex flex-wrap items-center justify-between gap-2 px-1 text-xs text-white/75">
        <AnimatePresence mode="wait">
          <motion.p
            key={activeView.id}
            initial={{ opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -4 }}
            transition={{ duration: 0.2 }}
          >
            {activeView.caption}
          </motion.p>
        </AnimatePresence>
        <span className="font-mono text-[11px] text-white/55">
          Real KingsCode desktop capture · Tauri v2
        </span>
      </div>
    </div>
  );
}
