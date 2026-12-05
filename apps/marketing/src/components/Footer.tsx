"use client";

/**
 * Editorial closing CTA framed over KingsCode's atmospheric backdrop, paired with
 * MIT licensing details and project links.
 */

import { motion, useScroll, useTransform } from "framer-motion";
import { useRef } from "react";
import { ArrowDownToLine, ArrowUpRight } from "lucide-react";
import {
  ACP_SPEC_URL,
  GITHUB_REPO_URL,
  RELEASES_ALL_URL,
} from "@/lib/kingscode-data";
import { GitHubMark, MaskedWords, Reveal } from "./MotionPrimitives";
import { KingsCodeCrown } from "./KingsCodeMark";
import { useReleases } from "./ReleaseProvider";
import { StarsBadge } from "./StarsProvider";
import { StageBackdrop } from "./StageBackdrop";

export function Footer() {
  const { latest } = useReleases();
  const wordmarkRef = useRef<HTMLDivElement>(null);
  const { scrollYProgress } = useScroll({
    target: wordmarkRef,
    offset: ["start end", "end end"],
  });
  const wordmarkY = useTransform(scrollYProgress, [0, 1], ["45%", "0%"]);
  const wordmarkOpacity = useTransform(scrollYProgress, [0, 0.7], [0, 1]);

  return (
    <footer className="pt-8 pb-6">
      <div className="mx-auto max-w-[1220px] px-4 sm:px-6">
        {/* Atmospheric Closing CTA Card */}
        <Reveal>
          <div className="relative overflow-hidden rounded-[28px] px-6 py-16 text-center text-white sm:rounded-[34px] sm:px-12 sm:py-20">
            <StageBackdrop variant="alpine-dusk" heroScrim />
            <div className="relative z-10 mx-auto flex max-w-2xl flex-col items-center">
              <div className="animate-float relative flex h-20 w-20 items-center justify-center">
                <span
                  aria-hidden="true"
                  className="animate-spin-slow absolute inset-0 rounded-[26px] opacity-80"
                  style={{
                    background:
                      "conic-gradient(from 0deg, transparent 0deg, rgba(255,226,196,0.85) 70deg, transparent 140deg, rgba(160,180,255,0.85) 250deg, transparent 320deg)",
                    WebkitMask:
                      "radial-gradient(closest-side, transparent calc(100% - 2px), #000 calc(100% - 1px))",
                    mask: "radial-gradient(closest-side, transparent calc(100% - 2px), #000 calc(100% - 1px))",
                  }}
                />
                <motion.img
                  src="/kingscode-icon.png"
                  alt="KingsCode"
                  whileHover={{ scale: 1.08, rotate: -3 }}
                  transition={{ type: "spring", stiffness: 360, damping: 20 }}
                  className="relative h-14 w-14 rounded-2xl shadow-2xl ring-1 ring-white/25"
                />
              </div>
              <h2 className="mt-5 text-balance text-3xl font-semibold tracking-[-0.04em] text-white sm:text-[50px] sm:leading-[1.05]">
                <MaskedWords
                  text="Your CLIs. Your subscriptions. Your machine."
                  inView
                  highlightFrom={4}
                  highlightClassName="text-sheen"
                />
              </h2>
              <p className="mt-4 max-w-xl text-base leading-relaxed text-white/84">
                Free, MIT-licensed, and 100% local-first. Built with a fast Rust daemon and native
                Tauri v2 desktop shell.
              </p>
              <div className="mt-8 flex flex-wrap items-center justify-center gap-3">
                <motion.a
                  href="#download"
                  whileHover={{ y: -2 }}
                  whileTap={{ scale: 0.97 }}
                  transition={{ type: "spring", stiffness: 420, damping: 24 }}
                  className="btn-sheen inline-flex h-12 items-center gap-2 rounded-full bg-white px-6 text-sm font-semibold text-[#141413] shadow-xl transition-colors hover:bg-neutral-50"
                >
                  <ArrowDownToLine className="h-4 w-4" />
                  <span>Download v{latest.version}</span>
                </motion.a>
                <motion.a
                  href={GITHUB_REPO_URL}
                  target="_blank"
                  rel="noopener noreferrer"
                  whileHover={{ y: -2 }}
                  whileTap={{ scale: 0.97 }}
                  transition={{ type: "spring", stiffness: 420, damping: 24 }}
                  className="inline-flex h-12 items-center gap-2 rounded-full border border-white/25 bg-black/35 px-5 text-sm font-medium text-white transition-colors hover:bg-black/50"
                >
                  <GitHubMark className="h-4 w-4" />
                  <span>Star on GitHub</span>
                  <StarsBadge className="text-white/85" starClassName="text-[#ffd6b3]" />
                </motion.a>
              </div>
            </div>
          </div>
        </Reveal>

        {/* Bottom Metadata & Attribution */}
        <div className="mt-12 flex flex-col justify-between gap-8 border-t border-[var(--border)] pt-10 md:flex-row md:items-start">
          <div className="max-w-lg space-y-2.5">
            <div className="flex items-center gap-2">
              <KingsCodeCrown tone="brand" aria-hidden="true" className="h-4 w-auto" />
              <span className="text-sm font-semibold text-[var(--text-primary)]">KingsCode</span>
              <span className="font-mono text-[11px] text-[var(--text-muted)]">
                MIT License · Early Alpha
              </span>
            </div>
            <p className="text-xs leading-relaxed text-[var(--text-muted)]">
              Free and open source under the MIT License. Built with a Rust daemon and a native
              Tauri v2 shell.
            </p>
          </div>

          <div className="flex flex-wrap gap-x-6 gap-y-2.5 text-xs font-medium text-[var(--text-secondary)]">
            {[
              { label: "GitHub", href: GITHUB_REPO_URL },
              { label: "Releases", href: RELEASES_ALL_URL },
              { label: "Contributing", href: `${GITHUB_REPO_URL}/blob/main/CONTRIBUTING.md` },
              { label: "Security", href: `${GITHUB_REPO_URL}/blob/main/SECURITY.md` },
              { label: "ACP Spec", href: ACP_SPEC_URL },
            ].map((item) => (
              <a
                key={item.label}
                href={item.href}
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1 transition-colors hover:text-[var(--text-primary)]"
              >
                <span>{item.label}</span>
                <ArrowUpRight className="h-3 w-3 opacity-60" />
              </a>
            ))}
          </div>
        </div>

        {/* Giant outlined wordmark rising into view */}
        <div ref={wordmarkRef} aria-hidden="true" className="mt-14 overflow-hidden select-none">
          <motion.div
            style={{ y: wordmarkY, opacity: wordmarkOpacity }}
            className="wordmark-outline text-center text-[17vw] leading-[0.8] font-semibold tracking-[-0.065em] xl:text-[212px]"
          >
            KingsCode
          </motion.div>
        </div>
      </div>
    </footer>
  );
}
