"use client";

/**
 * Full-bleed living alpine-dusk hero with masked word-by-word display reveal,
 * multi-layer parallax ridges, sheen-swept primary pill CTA, and the floating
 * real KingsCode desktop application window.
 */

import { motion, useMotionValue, useSpring } from "framer-motion";
import { ArrowDownToLine, ArrowUpRight, Check, Copy, Terminal } from "lucide-react";
import { useEffect, useState, type PointerEvent as ReactPointerEvent } from "react";
import { AGENT_PROVIDERS, GITHUB_REPO_URL } from "@/lib/kingscode-data";
import { HeroWorkspaceDemo } from "./HeroWorkspaceDemo";
import { EASE_SHARP, GitHubMark, MaskedWords } from "./MotionPrimitives";
import { useReleases } from "./ReleaseProvider";
import { StarsBadge } from "./StarsProvider";
import { StageBackdrop } from "./StageBackdrop";

function getOsDownloadLabel(): string {
  if (typeof navigator === "undefined") {
    return "Download for macOS";
  }
  const ua = navigator.userAgent.toLowerCase();
  if (ua.includes("win")) {
    return "Download for Windows";
  }
  if (ua.includes("linux")) {
    return "Download for Linux";
  }
  return "Download for macOS";
}

const CLONE_CMD = "git clone https://github.com/Derrickkoko1234/KingsCode.git";

export function HeroSection() {
  const { latest } = useReleases();
  const [downloadLabel, setDownloadLabel] = useState("Download for macOS");
  const [copied, setCopied] = useState(false);

  // Cursor-following light: GPU transform only, spring-smoothed.
  const lightX = useMotionValue(-9999);
  const lightY = useMotionValue(-9999);
  const smoothX = useSpring(lightX, { stiffness: 120, damping: 22, mass: 0.6 });
  const smoothY = useSpring(lightY, { stiffness: 120, damping: 22, mass: 0.6 });
  const [lightVisible, setLightVisible] = useState(false);

  function handlePointerMove(event: ReactPointerEvent<HTMLElement>) {
    if (event.pointerType !== "mouse") return;
    const rect = event.currentTarget.getBoundingClientRect();
    lightX.set(event.clientX - rect.left - 360);
    lightY.set(event.clientY - rect.top - 360);
    if (!lightVisible) setLightVisible(true);
  }

  useEffect(() => {
    setDownloadLabel(getOsDownloadLabel());
  }, []);

  async function handleCopy() {
    try {
      await navigator.clipboard.writeText(CLONE_CMD);
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    } catch {
      // Ignore clipboard failures.
    }
  }

  return (
    <section
      onPointerMove={handlePointerMove}
      onPointerLeave={() => setLightVisible(false)}
      className="relative pt-28 pb-16 text-white sm:pt-36 sm:pb-24"
    >
      {/* Only the background is clipped to the rounded bottom edge. Keeping the
          animated hero content outside the rounded overflow clip avoids a
          per-frame rounded-corner mask over every composited child (flicker). */}
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 overflow-hidden rounded-b-[28px] sm:rounded-b-[44px]"
      >
        <StageBackdrop variant="alpine-dusk" heroScrim stars />

        <motion.div
          aria-hidden="true"
          style={{ x: smoothX, y: smoothY }}
          animate={{ opacity: lightVisible ? 1 : 0 }}
          transition={{ opacity: { duration: 0.5 } }}
          className="pointer-events-none absolute top-0 left-0 z-[1] h-[720px] w-[720px] rounded-full"
        >
          <div
            className="h-full w-full rounded-full"
            style={{
              background:
                "radial-gradient(closest-side, rgba(255, 244, 228, 0.16), rgba(190, 205, 255, 0.07) 55%, transparent 100%)",
            }}
          />
        </motion.div>
      </div>

      <div className="relative z-10 mx-auto max-w-[1220px] px-4 sm:px-6">
        <div className="mx-auto max-w-3xl text-center">
          {/* Frosted Glass Announcement Pill */}
          <motion.a
            href="#download"
            initial={{ opacity: 0, y: 10, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            whileHover={{ y: -1 }}
            transition={{ duration: 0.45, ease: EASE_SHARP }}
            className="group inline-flex items-center gap-2.5 rounded-full border border-white/25 bg-black/26 px-3.5 py-1.5 text-xs font-medium text-white/90 transition-colors hover:border-white/35 hover:bg-black/38"
          >
            <span className="relative flex h-2 w-2">
              <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-white opacity-60 [animation-duration:2.6s]" />
              <span className="relative inline-flex h-2 w-2 rounded-full bg-white" />
            </span>
            <span>
              v{latest.version}
              <span className="hidden sm:inline"> · Rust Daemon + Tauri v2</span>
            </span>
            <span className="h-3 w-px bg-white/25" />
            <span className="inline-flex items-center gap-0.5 text-white">
              Early Alpha
              <ArrowUpRight className="h-3 w-3 transition-transform group-hover:translate-x-0.5 group-hover:-translate-y-0.5" />
            </span>
          </motion.a>

          {/* Word-by-Word Masked Editorial Headline */}
          <h1 className="mt-7 text-balance text-[42px] font-semibold leading-[1.03] tracking-[-0.045em] text-white sm:text-[64px] lg:text-[78px]">
            <MaskedWords
              text="A fast, native home for all your coding agents."
              delayStart={0.08}
              highlightFrom={7}
              highlightClassName="text-sheen"
            />
          </h1>

          {/* Crisp Subheadline */}
          <motion.p
            initial={{ opacity: 0, y: 12 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.55, delay: 0.34, ease: EASE_SHARP }}
            className="mx-auto mt-6 max-w-2xl text-pretty text-base leading-[1.65] text-white/86 sm:text-[18px]"
          >
            Run Claude Code, Codex, Antigravity, OpenCode, and any local ACP binary side-by-side in
            isolated Git worktrees — with live diffs, tool approvals, embedded terminals, and native
            browser previews.
          </motion.p>

          {/* Tactile Spring CTAs */}
          <motion.div
            initial={{ opacity: 0, y: 14 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.6, delay: 0.42, ease: EASE_SHARP }}
            className="mt-9 flex flex-wrap items-center justify-center gap-3"
          >
            <motion.a
              href="#download"
              whileHover={{ y: -2 }}
              whileTap={{ scale: 0.97 }}
              transition={{ type: "spring", stiffness: 420, damping: 24 }}
              className="btn-sheen inline-flex h-12 items-center gap-2 rounded-full bg-white px-6 text-sm font-semibold text-[#141413] shadow-[0_16px_38px_-10px_rgba(0,0,0,0.48)] transition-colors hover:bg-neutral-50"
            >
              <ArrowDownToLine className="h-4 w-4" />
              <span>{downloadLabel}</span>
            </motion.a>

            <motion.a
              href={GITHUB_REPO_URL}
              target="_blank"
              rel="noopener noreferrer"
              whileHover={{ y: -2 }}
              whileTap={{ scale: 0.97 }}
              transition={{ type: "spring", stiffness: 420, damping: 24 }}
              className="inline-flex h-12 items-center gap-2 rounded-full border border-white/25 bg-black/32 px-5 text-sm font-medium text-white transition-colors hover:border-white/40 hover:bg-black/48"
            >
              <GitHubMark className="h-4 w-4" />
              <span>View Source</span>
              <StarsBadge className="text-white/85" starClassName="text-[#ffd6b3]" />
            </motion.a>

            <motion.button
              type="button"
              onClick={handleCopy}
              whileHover={{ y: -2 }}
              whileTap={{ scale: 0.97 }}
              transition={{ type: "spring", stiffness: 420, damping: 24 }}
              className="hidden h-12 items-center gap-2 rounded-full border border-white/22 bg-black/24 px-4 font-mono text-xs text-white/88 transition-colors hover:border-white/38 hover:bg-black/40 hover:text-white md:inline-flex"
            >
              <Terminal className="h-3.5 w-3.5 text-white/70" />
              <span>git clone …/KingsCode.git</span>
              <span className="inline-flex h-4 w-4 items-center justify-center">
                {copied ? (
                  <Check className="h-3.5 w-3.5 text-emerald-300" />
                ) : (
                  <Copy className="h-3.5 w-3.5 text-white/70" />
                )}
              </span>
            </motion.button>
          </motion.div>

          {/* Staggered Frosted Supported Agents Strip */}
          <div className="mt-8 flex flex-wrap items-center justify-center gap-2">
            {AGENT_PROVIDERS.map((agent, index) => (
              <motion.a
                key={agent.id}
                href="#agents"
                initial={{ opacity: 0, y: 8 }}
                animate={{ opacity: 1, y: 0 }}
                whileHover={{ y: -2, scale: 1.03 }}
                transition={{
                  duration: 0.45,
                  delay: 0.48 + index * 0.05,
                  ease: EASE_SHARP,
                }}
                className="inline-flex items-center gap-1.5 rounded-full border border-white/20 bg-black/22 px-3 py-1 text-xs font-medium text-white/88 transition-colors hover:border-white/35 hover:bg-black/38 hover:text-white"
              >
                <span
                  className="h-1.5 w-1.5 rounded-full"
                  style={{ backgroundColor: agent.accent }}
                />
                <span>{agent.name}</span>
              </motion.a>
            ))}
          </div>
        </div>

        {/* Floating Real KingsCode Desktop App Window */}
        <motion.div
          initial={{ opacity: 0, y: 32, scale: 0.97 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          transition={{ duration: 0.85, delay: 0.42, ease: EASE_SHARP }}
        >
          <HeroWorkspaceDemo />
        </motion.div>
      </div>
    </section>
  );
}
