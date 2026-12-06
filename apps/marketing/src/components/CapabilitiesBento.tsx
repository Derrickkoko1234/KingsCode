"use client";

/**
 * Interactive live product scenes with rich Framer Motion micro-interactions:
 * streaming approval test runner, staggered worktree diff switcher, animated
 * owner-only MCP secret vault, usage-limit auto-resume simulator, and live
 * local-port browser preview switcher.
 */

import { AnimatePresence, motion } from "framer-motion";
import {
  Check,
  CheckCircle2,
  Clock,
  GitBranch,
  GitPullRequest,
  Globe,
  KeyRound,
  Lock,
  Play,
  RotateCcw,
  ShieldAlert,
  Terminal,
  Wrench,
} from "lucide-react";
import { useState } from "react";
import { EASE_SHARP, Reveal, SectionHeader } from "./MotionPrimitives";
import { StageBackdrop } from "./StageBackdrop";

type ApprovalDecision = "pending" | "approved" | "always" | "declined";
type RuntimeMode = "Supervised" | "Auto-accept edits" | "Full access";

interface WorktreeScene {
  readonly id: string;
  readonly repo: string;
  readonly monogram: string;
  readonly branch: string;
  readonly path: string;
  readonly agent: string;
  readonly diffStat: { readonly add: number; readonly del: number };
  readonly prTitle: string;
  readonly file: string;
  readonly diffLines: readonly { readonly kind: "ctx" | "del" | "add"; readonly text: string }[];
}

const WORKTREE_SCENES: readonly WorktreeScene[] = [
  {
    id: "worktree-lock",
    repo: "kingscode",
    monogram: "KE",
    branch: "fix/worktree-lock",
    path: "~/.kingscode/worktrees/kc-84f2",
    agent: "Opus 4.6 High",
    diffStat: { add: 17, del: 4 },
    prTitle: "PR #142 · Idempotent worktree lock teardown",
    file: "crates/git/src/worktree.rs",
    diffLines: [
      { kind: "ctx", text: "pub fn release_worktree_lock(root: &Path) -> Result<(), GitError> {" },
      {
        kind: "del",
        text: "  if fs::metadata(&lock_path).is_ok() { fs::remove_file(&lock_path)?; }",
      },
      { kind: "add", text: "  match fs::remove_file(&lock_path) {" },
      { kind: "add", text: "    Ok(()) => Ok(())," },
      { kind: "add", text: "    Err(e) if e.kind() == ErrorKind::NotFound => Ok(())," },
      { kind: "add", text: "    Err(e) => Err(GitError::LockRelease(e))," },
      { kind: "add", text: "  }" },
    ],
  },
  {
    id: "live-preview",
    repo: "kingscode",
    monogram: "KE",
    branch: "feat/live-preview",
    path: "~/.kingscode/worktrees/kc-31a9",
    agent: "Antigravity · agy",
    diffStat: { add: 84, del: 12 },
    prTitle: "PR #145 · Auto-discover local dev server ports",
    file: "crates/pty/src/ports.rs",
    diffLines: [
      { kind: "ctx", text: "pub fn detect_listening_port(line: &str) -> Option<u16> {" },
      { kind: "del", text: "  parse_hardcoded_vite_port(line)" },
      { kind: "add", text: "  extract_loopback_urls(line)" },
      { kind: "add", text: "    .into_iter()" },
      { kind: "add", text: "    .find_map(|url| url.port_or_known_default())" },
      { kind: "ctx", text: "}" },
    ],
  },
  {
    id: "stripe-webhooks",
    repo: "api-gateway",
    monogram: "AG",
    branch: "feat/stripe-webhooks",
    path: "~/.kingscode/worktrees/api-9c04",
    agent: "Codex · high",
    diffStat: { add: 63, del: 9 },
    prTitle: "PR #88 · Verify Stripe webhook HMAC signatures",
    file: "src/webhooks/stripe.ts",
    diffLines: [
      { kind: "ctx", text: "export function verifyStripePayload(raw: Buffer, sig: string) {" },
      { kind: "del", text: "  return JSON.parse(raw.toString('utf8'));" },
      {
        kind: "add",
        text: "  const secret = readOwnerSecretFile(process.env.STRIPE_SECRET_FILE);",
      },
      { kind: "add", text: "  return stripe.webhooks.constructEvent(raw, sig, secret);" },
      { kind: "ctx", text: "}" },
    ],
  },
];

const TEST_STREAM_LINES = [
  "running 4 tests",
  "test worktree::tests::release_lock_idempotent ... ok",
  "test worktree::tests::concurrent_cleanup_safe ... ok",
  "test worktree::tests::missing_lock_is_noop ... ok",
  "test result: ok. 4 passed; 0 failed; finished in 0.14s",
] as const;

const PREVIEW_PORTS = [
  { id: "vite", url: "http://127.0.0.1:5173", label: "Vite HMR", latency: "11ms" },
  { id: "next", url: "http://127.0.0.1:3000", label: "Next.js", latency: "19ms" },
] as const;

export function CapabilitiesBento() {
  const [approval, setApproval] = useState<ApprovalDecision>("pending");
  const [runtimeMode, setRuntimeMode] = useState<RuntimeMode>("Supervised");
  const [worktreeId, setWorktreeId] = useState<string>(WORKTREE_SCENES[0].id);
  const [secretSealed, setSecretSealed] = useState(false);
  const [limitResumed, setLimitResumed] = useState(false);
  const [activePortId, setActivePortId] = useState<"vite" | "next">("vite");

  const activeWorktree =
    WORKTREE_SCENES.find((item) => item.id === worktreeId) ?? WORKTREE_SCENES[0];
  const activePort = PREVIEW_PORTS.find((port) => port.id === activePortId) ?? PREVIEW_PORTS[0];

  return (
    <section id="workflows" className="scroll-mt-20 py-20 sm:py-28">
      <div className="mx-auto max-w-[1220px] px-4 sm:px-6">
        <Reveal>
          <SectionHeader
            eyebrow="Interactive Workflows"
            title="Built for parallel agents you can actually trust."
            description="Try the exact workflows KingsCode runs locally — live tool approvals, isolated Git worktrees, owner-only MCP secret cards, and automatic resume after usage limits."
          />
        </Reveal>

        {/* SCENE 1: Faithful Interactive KingsCode Approval Playground */}
        <Reveal delay={0.06} className="mt-14">
          <div className="grid items-center gap-8 lg:grid-cols-[0.86fr_1.14fr]">
            <div className="space-y-5">
              <div className="inline-flex items-center gap-2 rounded-full border border-[var(--border)] bg-[var(--surface)] px-3 py-1 font-mono text-[11px] text-[var(--text-secondary)]">
                <ShieldAlert className="h-3.5 w-3.5 text-amber-500" />
                <span>Guardrails &amp; Runtime Modes</span>
              </div>
              <h3 className="text-2xl font-semibold tracking-[-0.03em] text-[var(--text-primary)] sm:text-3xl">
                Inspect every tool call before it touches your repo.
              </h3>
              <p className="text-[15px] leading-relaxed text-[var(--text-secondary)]">
                Set per-thread autonomy between{" "}
                <strong className="text-[var(--text-primary)]">Full access</strong>,{" "}
                <strong className="text-[var(--text-primary)]">Auto-accept edits</strong>, and{" "}
                <strong className="text-[var(--text-primary)]">Supervised</strong>. Approve once,
                save persistent command-prefix rules, and keep edits inside{" "}
                <code className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-mono text-xs text-[var(--text-primary)]">
                  .git
                </code>{" "}
                always gated.
              </p>

              {/* Runtime Mode Switcher */}
              <div className="space-y-2.5 pt-1">
                <div className="inline-flex flex-wrap gap-1 rounded-full border border-[var(--border)] bg-[var(--surface-subtle)] p-1">
                  {(["Supervised", "Auto-accept edits", "Full access"] as const).map((mode) => {
                    const isSelected = runtimeMode === mode;
                    return (
                      <button
                        key={mode}
                        type="button"
                        onClick={() => setRuntimeMode(mode)}
                        className={`relative rounded-full px-3 py-1 text-xs font-medium transition-colors ${
                          isSelected
                            ? "text-[var(--text-primary)]"
                            : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        {isSelected && (
                          <motion.span
                            layoutId="live-runtime-pill"
                            transition={{ type: "spring", stiffness: 400, damping: 32 }}
                            className="absolute inset-0 rounded-full bg-[var(--surface)] shadow-sm ring-1 ring-[var(--border)]"
                          />
                        )}
                        <span className="relative z-10">{mode}</span>
                      </button>
                    );
                  })}
                </div>
                <AnimatePresence mode="wait">
                  <motion.p
                    key={runtimeMode}
                    initial={{ opacity: 0, y: 4 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={{ opacity: 0, y: -4 }}
                    transition={{ duration: 0.18 }}
                    className="font-mono text-[11px] text-[var(--text-muted)]"
                  >
                    {runtimeMode === "Supervised"
                      ? "Prompts on every edit and command · .git always locked"
                      : runtimeMode === "Auto-accept edits"
                        ? "Auto-applies file edits · prompts on shell commands · .git locked"
                        : "Runs edits and commands autonomously · .git still asks"}
                  </motion.p>
                </AnimatePresence>
              </div>
            </div>

            {/* Studio-framed Interactive KingsCode Approval Card */}
            <div className="relative overflow-hidden rounded-[26px] p-4 sm:p-7">
              <StageBackdrop variant="mineral-warm" />

              <motion.div
                layout
                transition={{ duration: 0.3, ease: EASE_SHARP }}
                className="macos-window-elevation relative z-10 overflow-hidden rounded-2xl bg-black text-[#F5F5F5]"
              >
                {/* Faithful KingsCode top thread strip */}
                <div className="flex items-center justify-between border-b border-white/[0.08] px-4 py-3 text-xs">
                  <div className="flex items-center gap-2">
                    <span className="rounded bg-amber-500/20 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-amber-300">
                      KE
                    </span>
                    <span className="font-medium text-neutral-300">kingscode</span>
                    <span className="text-neutral-600">/</span>
                    <span className="truncate text-white">Fix worktree lock teardown race</span>
                  </div>
                  <motion.span
                    key={approval}
                    initial={{ scale: 0.85, opacity: 0 }}
                    animate={{ scale: 1, opacity: 1 }}
                    transition={{ type: "spring", stiffness: 450, damping: 24 }}
                    className={`rounded-full px-2.5 py-0.5 font-mono text-[10px] font-medium ${
                      approval === "pending"
                        ? "bg-amber-500/15 text-amber-300"
                        : approval === "declined"
                          ? "bg-rose-500/15 text-rose-300"
                          : "bg-emerald-500/15 text-emerald-300"
                    }`}
                  >
                    {approval === "pending"
                      ? "Approval"
                      : approval === "declined"
                        ? "Declined"
                        : "Passed"}
                  </motion.span>
                </div>

                {/* Real-styled KingsCode Approval Body */}
                <div className="space-y-4 p-5">
                  <div className="flex items-center gap-2 text-xs text-neutral-400">
                    <Wrench className="h-3.5 w-3.5 text-neutral-500" />
                    <span className="font-medium text-neutral-200">
                      Run cargo test -p kingscode-git -- worktree_lock
                    </span>
                  </div>

                  <div className="rounded-xl border border-white/[0.09] bg-[#0A0A0B] p-3.5 font-mono text-xs">
                    <div className="text-[11px] text-neutral-500">Raw input</div>
                    <pre className="mt-1.5 overflow-x-auto text-[11px] leading-relaxed text-neutral-200">
                      {`{\n  "command": "cargo test -p kingscode-git -- worktree_lock"\n}`}
                    </pre>
                  </div>

                  <div className="space-y-1 font-mono text-[11px]">
                    <div className="text-neutral-400">
                      Project rule pattern:{" "}
                      <span className="text-neutral-200">
                        execute: cargo test -p kingscode-git -- worktree_lock
                      </span>
                    </div>
                    <div className="text-[10px] text-neutral-500">
                      (command prefix — allows extra arguments)
                    </div>
                  </div>

                  {/* Interactive Decision Controls */}
                  <div className="flex flex-wrap items-center justify-between gap-3 border-t border-white/[0.08] pt-3.5">
                    {approval === "pending" ? (
                      <>
                        <span className="flex items-center gap-2 text-xs text-amber-300">
                          <span className="relative flex h-2 w-2">
                            <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-amber-400 opacity-75" />
                            <span className="relative inline-flex h-2 w-2 rounded-full bg-amber-400" />
                          </span>
                          Waiting for approval — try clicking an action
                        </span>
                        <div className="flex items-center gap-2">
                          <motion.button
                            whileTap={{ scale: 0.94 }}
                            type="button"
                            onClick={() => setApproval("declined")}
                            className="rounded-lg border border-white/12 px-3 py-1.5 text-xs font-medium text-neutral-300 transition-colors hover:border-rose-400/40 hover:text-rose-300"
                          >
                            Decline
                          </motion.button>
                          <motion.button
                            whileTap={{ scale: 0.94 }}
                            type="button"
                            onClick={() => setApproval("always")}
                            className="rounded-lg border border-white/15 bg-white/[0.06] px-3 py-1.5 text-xs font-medium text-white transition-colors hover:bg-white/[0.12]"
                          >
                            Always allow
                          </motion.button>
                          <motion.button
                            whileHover={{ scale: 1.03 }}
                            whileTap={{ scale: 0.94 }}
                            type="button"
                            onClick={() => setApproval("approved")}
                            className="rounded-lg bg-white px-3.5 py-1.5 text-xs font-semibold text-black transition-colors hover:bg-neutral-200"
                          >
                            Approve
                          </motion.button>
                        </div>
                      </>
                    ) : (
                      <div className="flex w-full items-center justify-between gap-2">
                        <span className="flex items-center gap-1.5 text-xs text-neutral-200">
                          <CheckCircle2
                            className={`h-4 w-4 ${
                              approval === "declined" ? "text-rose-400" : "text-emerald-400"
                            }`}
                          />
                          {approval === "declined"
                            ? "Command blocked — agent awaiting guidance."
                            : approval === "always"
                              ? "Rule saved to project & executed."
                              : "Executed cleanly."}
                        </span>
                        <button
                          type="button"
                          onClick={() => setApproval("pending")}
                          className="inline-flex items-center gap-1 rounded-md border border-white/12 px-2.5 py-1 text-[11px] text-neutral-300 hover:text-white"
                        >
                          <RotateCcw className="h-3 w-3" />
                          Reset
                        </button>
                      </div>
                    )}
                  </div>

                  {/* Staggered Streaming Test Output */}
                  <AnimatePresence>
                    {(approval === "approved" || approval === "always") && (
                      <motion.div
                        initial={{ opacity: 0, height: 0 }}
                        animate={{ opacity: 1, height: "auto" }}
                        exit={{ opacity: 0, height: 0 }}
                        transition={{ duration: 0.3, ease: EASE_SHARP }}
                        className="overflow-hidden"
                      >
                        <div className="rounded-xl border border-emerald-500/25 bg-emerald-500/[0.06] p-3.5 font-mono text-[11px] leading-relaxed text-emerald-300">
                          <motion.div
                            initial={{ scaleX: 0 }}
                            animate={{ scaleX: 1 }}
                            transition={{ duration: 0.65, ease: EASE_SHARP }}
                            className="mb-2.5 h-[2px] origin-left rounded-full bg-emerald-400/60"
                          />
                          {TEST_STREAM_LINES.map((line, i) => (
                            <motion.div
                              key={line}
                              initial={{ opacity: 0, x: -6 }}
                              animate={{ opacity: 1, x: 0 }}
                              transition={{
                                duration: 0.24,
                                delay: i * 0.08,
                                ease: EASE_SHARP,
                              }}
                              className={
                                i === TEST_STREAM_LINES.length - 1 ? "mt-1 text-white" : ""
                              }
                            >
                              {line}
                            </motion.div>
                          ))}
                        </div>
                      </motion.div>
                    )}
                  </AnimatePresence>
                </div>
              </motion.div>
            </div>
          </div>
        </Reveal>

        {/* SCENE 2: Parallel Worktrees & Full GitHub PR Switcher */}
        <Reveal delay={0.08} className="mt-12">
          <div className="relative overflow-hidden rounded-[26px] p-4 sm:p-8">
            <StageBackdrop variant="slate-mist" />

            <div className="relative z-10 grid items-center gap-6 lg:grid-cols-[0.82fr_1.18fr]">
              {/* Left Worktree Selector List */}
              <div className="space-y-4">
                <div className="rounded-2xl border border-white/15 bg-[#0D0F14]/92 p-5 text-white shadow-2xl">
                  <div className="flex items-center justify-between text-xs text-neutral-400">
                    <span className="flex items-center gap-1.5 font-medium text-white">
                      <GitBranch className="h-3.5 w-3.5 text-[#7C8CFF]" />
                      Locked Git Worktrees
                    </span>
                    <span className="font-mono text-[10px]">~/.kingscode/worktrees</span>
                  </div>
                  <p className="mt-2 text-xs leading-relaxed text-neutral-400">
                    Every thread gets an isolated worktree and live diff watcher — switch between
                    branches without stashing or colliding.
                  </p>

                  <div className="mt-4 space-y-1.5">
                    {WORKTREE_SCENES.map((wt) => {
                      const isSelected = wt.id === activeWorktree.id;
                      return (
                        <button
                          key={wt.id}
                          type="button"
                          onClick={() => setWorktreeId(wt.id)}
                          className={`relative flex w-full items-center justify-between rounded-xl px-3 py-2.5 text-left transition-colors ${
                            isSelected
                              ? "text-white"
                              : "text-neutral-400 hover:bg-white/[0.05] hover:text-neutral-200"
                          }`}
                        >
                          {isSelected && (
                            <motion.span
                              layoutId="worktree-selected-bg"
                              transition={{ type: "spring", stiffness: 400, damping: 32 }}
                              className="absolute inset-0 rounded-xl bg-white/12 ring-1 ring-white/22"
                            />
                          )}
                          <div className="relative z-10 min-w-0">
                            <div className="flex items-center gap-2 font-mono text-xs font-medium">
                              <span className="truncate">{wt.branch}</span>
                            </div>
                            <div className="mt-0.5 font-mono text-[10px] text-neutral-500">
                              {wt.repo} · {wt.agent}
                            </div>
                          </div>
                          <div className="relative z-10 shrink-0 font-mono text-[11px]">
                            <span className="text-emerald-400">+{wt.diffStat.add}</span>{" "}
                            <span className="text-rose-400">-{wt.diffStat.del}</span>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>
              </div>

              {/* Right Live Diff & GitHub PR Window with Staggered Diff Lines */}
              <div className="macos-window-elevation overflow-hidden rounded-2xl bg-black text-white">
                <div className="flex flex-wrap items-center justify-between gap-2 border-b border-white/[0.08] bg-[#0B0B0D] px-4 py-3 font-mono text-[11px]">
                  <span className="flex items-center gap-2 text-neutral-200">
                    <GitPullRequest className="h-3.5 w-3.5 text-emerald-400" />
                    <span>{activeWorktree.prTitle}</span>
                  </span>
                  <span className="inline-flex items-center gap-1.5 rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-[10px] text-emerald-300">
                    <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" />
                    gh checks passing
                  </span>
                </div>

                <AnimatePresence mode="wait">
                  <motion.div
                    key={activeWorktree.id}
                    initial={{ opacity: 0 }}
                    animate={{ opacity: 1 }}
                    exit={{ opacity: 0 }}
                    transition={{ duration: 0.18 }}
                    className="p-4 sm:p-5"
                  >
                    <div className="flex items-center justify-between border-b border-white/[0.07] pb-2.5 font-mono text-xs">
                      <span className="text-neutral-200">{activeWorktree.file}</span>
                      <span className="text-[11px] text-neutral-500">{activeWorktree.path}</span>
                    </div>
                    <div className="mt-3 overflow-x-auto font-mono text-[11.5px] leading-6">
                      {activeWorktree.diffLines.map((line, idx) => (
                        <motion.div
                          key={`${activeWorktree.id}-${idx}`}
                          initial={{ opacity: 0, x: -8 }}
                          animate={{ opacity: 1, x: 0 }}
                          transition={{
                            duration: 0.24,
                            delay: idx * 0.035,
                            ease: EASE_SHARP,
                          }}
                          className={`rounded px-2.5 ${
                            line.kind === "add"
                              ? "bg-emerald-500/12 text-emerald-300"
                              : line.kind === "del"
                                ? "bg-rose-500/12 text-rose-300"
                                : "text-neutral-400"
                          }`}
                        >
                          <span className="mr-3 inline-block w-2 select-none opacity-60">
                            {line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}
                          </span>
                          {line.text}
                        </motion.div>
                      ))}
                    </div>
                  </motion.div>
                </AnimatePresence>
              </div>
            </div>
          </div>
        </Reveal>

        {/* SCENE 3: Interactive Trio — Private MCP Secrets, Auto-Resume, & Live Port Browser Preview */}
        <div className="mt-8 grid gap-5 lg:grid-cols-3">
          {/* Card 3A: Interactive Private Secret Card */}
          <Reveal delay={0.04}>
            <motion.div
              whileHover={{ y: -4 }}
              transition={{ type: "spring", stiffness: 360, damping: 28 }}
              className="editorial-card flex h-full flex-col justify-between rounded-[22px] p-6"
            >
              <div>
                <div className="inline-flex h-10 w-10 items-center justify-center rounded-xl bg-[var(--surface-subtle)] text-[var(--text-primary)]">
                  <KeyRound className="h-4 w-4" />
                </div>
                <h3 className="mt-4 text-lg font-semibold tracking-[-0.02em] text-[var(--text-primary)]">
                  Private MCP Secret Cards
                </h3>
                <p className="mt-2 text-sm leading-relaxed text-[var(--text-secondary)]">
                  Agents call KingsCode&apos;s built-in MCP server to ask for secrets in a private
                  card saved to an owner-only <code className="font-mono text-xs">0600</code> file —
                  never into chat history.
                </p>
              </div>

              <div className="mt-5 rounded-xl bg-[#0D0D10] p-4 text-white">
                <div className="flex items-center justify-between font-mono text-[11px]">
                  <span className="text-neutral-300">STRIPE_WEBHOOK_SECRET</span>
                  <span className="text-neutral-500">chmod 0600</span>
                </div>
                <div className="mt-2 rounded-lg bg-white/[0.04] px-2.5 py-1.5 font-mono text-[11px] text-neutral-400">
                  {secretSealed ? "••••••••••••••••••••••••" : "whsec_live_9f8a••••••3c1e"}
                </div>
                <div className="mt-3">
                  <AnimatePresence mode="wait">
                    {!secretSealed ? (
                      <motion.button
                        key="seal-btn"
                        initial={{ opacity: 0, y: 4 }}
                        animate={{ opacity: 1, y: 0 }}
                        exit={{ opacity: 0, y: -4 }}
                        whileTap={{ scale: 0.96 }}
                        type="button"
                        onClick={() => setSecretSealed(true)}
                        className="inline-flex w-full items-center justify-center gap-1.5 rounded-lg bg-white py-2 text-xs font-semibold text-black transition-colors hover:bg-neutral-200"
                      >
                        <Lock className="h-3.5 w-3.5" />
                        Save to owner-only file
                      </motion.button>
                    ) : (
                      <motion.div
                        key="sealed-badge"
                        initial={{ opacity: 0, scale: 0.94 }}
                        animate={{ opacity: 1, scale: 1 }}
                        exit={{ opacity: 0, scale: 0.94 }}
                        transition={{ type: "spring", stiffness: 420, damping: 26 }}
                        className="flex w-full items-center justify-between rounded-lg border border-emerald-500/35 bg-emerald-500/14 px-3 py-2 text-xs text-emerald-300"
                      >
                        <span className="flex items-center gap-1.5">
                          <Check className="h-3.5 w-3.5" />
                          Sealed · zero log leak
                        </span>
                        <button
                          type="button"
                          onClick={() => setSecretSealed(false)}
                          className="text-[11px] text-neutral-300 hover:text-white"
                        >
                          Reset
                        </button>
                      </motion.div>
                    )}
                  </AnimatePresence>
                </div>
              </div>
            </motion.div>
          </Reveal>

          {/* Card 3B: Interactive Usage-Limit Auto-Resume */}
          <Reveal delay={0.08}>
            <motion.div
              whileHover={{ y: -4 }}
              transition={{ type: "spring", stiffness: 360, damping: 28 }}
              className="editorial-card flex h-full flex-col justify-between rounded-[22px] p-6"
            >
              <div>
                <div className="inline-flex h-10 w-10 items-center justify-center rounded-xl bg-[var(--surface-subtle)] text-[var(--text-primary)]">
                  <Clock className="h-4 w-4" />
                </div>
                <h3 className="mt-4 text-lg font-semibold tracking-[-0.02em] text-[var(--text-primary)]">
                  Auto-Resume After Limits
                </h3>
                <p className="mt-2 text-sm leading-relaxed text-[var(--text-secondary)]">
                  Hit a provider usage limit? KingsCode shows the reset time, snoozes the thread,
                  and resumes automatically when the window resets — even across restarts.
                </p>
              </div>

              <div className="mt-5 rounded-xl bg-[#0D0D10] p-4 text-white">
                <div className="flex items-center justify-between font-mono text-[11px]">
                  <span className="text-neutral-300">feat/auth-refactor</span>
                  <span className="flex items-center gap-1.5">
                    <span
                      className={`h-1.5 w-1.5 rounded-full ${
                        limitResumed ? "animate-pulse bg-emerald-400" : "bg-amber-400"
                      }`}
                    />
                    <span className={limitResumed ? "text-emerald-400" : "text-amber-300"}>
                      {limitResumed ? "Resumed · running" : "Limited · 14:20"}
                    </span>
                  </span>
                </div>
                <div className="mt-3 h-1.5 w-full overflow-hidden rounded-full bg-white/10">
                  <motion.div
                    animate={{ width: limitResumed ? "100%" : "68%" }}
                    transition={{ type: "spring", stiffness: 180, damping: 24 }}
                    className={`h-full rounded-full ${
                      limitResumed ? "bg-emerald-400" : "bg-amber-400"
                    }`}
                  />
                </div>
                <motion.button
                  whileTap={{ scale: 0.96 }}
                  type="button"
                  onClick={() => setLimitResumed((prev) => !prev)}
                  className="mt-3.5 inline-flex w-full items-center justify-center gap-1.5 rounded-lg border border-white/15 bg-white/[0.07] py-2 text-xs font-medium text-white transition-colors hover:bg-white/[0.14]"
                >
                  <Play className="h-3 w-3" />
                  {limitResumed ? "Reset limit demo" : "Simulate 14:20 reset"}
                </motion.button>
              </div>
            </motion.div>
          </Reveal>

          {/* Card 3C: Interactive Local Port Browser Preview & PTY Drawer */}
          <Reveal delay={0.12}>
            <motion.div
              whileHover={{ y: -4 }}
              transition={{ type: "spring", stiffness: 360, damping: 28 }}
              className="editorial-card flex h-full flex-col justify-between rounded-[22px] p-6"
            >
              <div>
                <div className="flex items-center gap-2">
                  <span className="inline-flex h-10 w-10 items-center justify-center rounded-xl bg-[var(--surface-subtle)] text-[var(--text-primary)]">
                    <Globe className="h-4 w-4" />
                  </span>
                  <span className="inline-flex h-10 w-10 items-center justify-center rounded-xl bg-[var(--surface-subtle)] text-[var(--text-primary)]">
                    <Terminal className="h-4 w-4" />
                  </span>
                </div>
                <h3 className="mt-4 text-lg font-semibold tracking-[-0.02em] text-[var(--text-primary)]">
                  Native Previews &amp; PTY Drawer
                </h3>
                <p className="mt-2 text-sm leading-relaxed text-[var(--text-secondary)]">
                  Auto-discovers local dev servers started by terminals or agents inside isolated
                  Tauri child webviews — complete with DevTools, zoom, and inline screenshots.
                </p>
              </div>

              <div className="mt-5 rounded-xl bg-[#0D0D10] p-4 text-white">
                {/* Interactive Port Toggle */}
                <div className="flex items-center gap-1 rounded-lg bg-white/[0.06] p-0.5 font-mono text-[10px]">
                  {PREVIEW_PORTS.map((port) => {
                    const isSelected = port.id === activePort.id;
                    return (
                      <button
                        key={port.id}
                        type="button"
                        onClick={() => setActivePortId(port.id)}
                        className={`relative flex-1 rounded-md py-1 transition-colors ${
                          isSelected ? "text-black" : "text-neutral-400 hover:text-white"
                        }`}
                      >
                        {isSelected && (
                          <motion.span
                            layoutId="preview-port-pill"
                            transition={{ type: "spring", stiffness: 420, damping: 32 }}
                            className="absolute inset-0 rounded-md bg-white"
                          />
                        )}
                        <span className="relative z-10 font-semibold">{port.label}</span>
                      </button>
                    );
                  })}
                </div>

                <AnimatePresence mode="wait">
                  <motion.div
                    key={activePort.id}
                    initial={{ opacity: 0, y: 4 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={{ opacity: 0, y: -4 }}
                    transition={{ duration: 0.18 }}
                    className="mt-3 font-mono text-[11px]"
                  >
                    <div className="flex items-center justify-between border-b border-white/[0.08] pb-2">
                      <span className="flex items-center gap-1.5 text-emerald-400">
                        <span className="relative flex h-2 w-2">
                          <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-emerald-400 opacity-65" />
                          <span className="relative inline-flex h-2 w-2 rounded-full bg-emerald-400" />
                        </span>
                        {activePort.url}
                      </span>
                      <span className="text-[10px] text-neutral-400">{activePort.latency}</span>
                    </div>
                    <div className="mt-2 flex items-center justify-between text-[10px] text-neutral-400">
                      <span>512 KiB PTY scrollback</span>
                      <span>Child Webview</span>
                    </div>
                  </motion.div>
                </AnimatePresence>
              </div>
            </motion.div>
          </Reveal>
        </div>
      </div>
    </section>
  );
}
