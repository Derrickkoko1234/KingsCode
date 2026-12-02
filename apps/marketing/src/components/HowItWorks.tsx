"use client";

/**
 * "Prompt → pull request" storytelling timeline: sticky editorial heading on the
 * left, steps on the right with a scroll-linked progress rail (scaleY only).
 */

import { motion, useScroll, useSpring } from "framer-motion";
import { Eye, FolderGit2, GitPullRequest, ShieldCheck, Sparkles } from "lucide-react";
import { useRef } from "react";
import { EASE_SHARP, SectionHeader } from "./MotionPrimitives";

const STEPS = [
  {
    Icon: Sparkles,
    title: "Open a repo, pick an agent",
    detail:
      "Claude Code, Codex, Antigravity, OpenCode, or any ACP binary on your PATH. Models, effort tiers, and slash commands are read live from your local CLI.",
    chip: "new thread · claude-opus-4-6",
  },
  {
    Icon: FolderGit2,
    title: "Work lands in a locked worktree",
    detail:
      "Every thread gets its own isolated Git worktree, so parallel agents never stash over or collide with each other — or with you.",
    chip: "~/.kingscode/worktrees/kc-84f2",
  },
  {
    Icon: ShieldCheck,
    title: "Approve what actually matters",
    detail:
      "Choose Supervised, Auto-accept edits, or Full access per thread. Save command-prefix rules once and stop re-approving the same test run.",
    chip: "execute: cargo test -p kingscode-git",
  },
  {
    Icon: Eye,
    title: "Review diffs and live previews",
    detail:
      "Syntax-highlighted diffs stream in from Rust file watchers, and local dev servers open in native child webviews beside the thread.",
    chip: "http://127.0.0.1:5173",
  },
  {
    Icon: GitPullRequest,
    title: "Ship the pull request",
    detail:
      "Commit, push, and open a PR through the GitHub CLI without leaving the thread. Checks stream back in as they finish.",
    chip: "gh pr create · checks passing",
  },
] as const;

export function HowItWorks() {
  const railRef = useRef<HTMLOListElement>(null);
  const { scrollYProgress } = useScroll({
    target: railRef,
    offset: ["start 70%", "end 55%"],
  });
  const railScale = useSpring(scrollYProgress, { stiffness: 140, damping: 30, restDelta: 0.001 });

  return (
    <section id="how-it-works" className="scroll-mt-20 py-20 sm:py-28">
      <div className="mx-auto grid max-w-[1220px] gap-12 px-4 sm:px-6 lg:grid-cols-[0.9fr_1.1fr] lg:gap-20">
        <div className="lg:sticky lg:top-32 lg:self-start">
          <SectionHeader
            eyebrow="How it works"
            title="From prompt to pull request, without the chaos."
            description="KingsCode wraps the agents you already use in the guardrails a real codebase needs: isolation, approvals, review, and a clean path to merge."
          />
        </div>

        <ol ref={railRef} className="relative">
          {/* Rail track + scroll-linked fill */}
          <div
            aria-hidden="true"
            className="absolute top-2 bottom-2 left-[19px] w-px bg-[var(--border-strong)]"
          />
          <motion.div
            aria-hidden="true"
            style={{ scaleY: railScale }}
            className="absolute top-2 bottom-2 left-[19px] w-px origin-top bg-gradient-to-b from-[var(--accent)] via-[#b07cff] to-[#e89b6c] will-change-transform"
          />

          {STEPS.map((step, index) => (
            <motion.li
              key={step.title}
              initial={{ opacity: 0.3, x: 12 }}
              whileInView={{ opacity: 1, x: 0 }}
              viewport={{ once: true, amount: 0.9, margin: "0px 0px -18% 0px" }}
              transition={{ duration: 0.55, ease: EASE_SHARP }}
              className="relative pb-12 pl-16 last:pb-0"
            >
              <span className="absolute top-0 left-0 flex h-10 w-10 items-center justify-center rounded-full border border-[var(--border-strong)] bg-[var(--surface)] text-[var(--accent)] shadow-[0_0_0_6px_var(--page-bg)]">
                <step.Icon className="h-4 w-4" />
              </span>
              <div className="font-mono text-[11px] text-[var(--text-muted)]">
                {String(index + 1).padStart(2, "0")}
              </div>
              <h3 className="mt-1 text-xl font-semibold tracking-[-0.025em] text-[var(--text-primary)] sm:text-2xl">
                {step.title}
              </h3>
              <p className="mt-2 max-w-lg text-[15px] leading-relaxed text-[var(--text-secondary)]">
                {step.detail}
              </p>
              <span className="mt-3.5 inline-flex max-w-full items-center truncate rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2.5 py-1 font-mono text-[11px] text-[var(--text-secondary)]">
                {step.chip}
              </span>
            </motion.li>
          ))}
        </ol>
      </div>
    </section>
  );
}
