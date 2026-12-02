"use client";

/**
 * Multi-agent BYOS (Bring Your Own Subscriptions) section featuring an
 * animated ACP / native protocol signal bridge and live mid-thread handoff card.
 */

import { AnimatePresence, motion } from "framer-motion";
import { ArrowRight, Check, Copy, GitFork, Terminal } from "lucide-react";
import { useState } from "react";
import { ACP_SPEC_URL, AGENT_PROVIDERS } from "@/lib/kingscode-data";
import { EASE_SHARP, Reveal, SectionHeader } from "./MotionPrimitives";

export function AgentHandoffSection() {
  const [selectedId, setSelectedId] = useState<string>(AGENT_PROVIDERS[0].id);
  const [handoffCount, setHandoffCount] = useState(0);
  const [copiedId, setCopiedId] = useState<string | null>(null);

  const selectedAgent =
    AGENT_PROVIDERS.find((provider) => provider.id === selectedId) ?? AGENT_PROVIDERS[0];

  function handleSelect(id: string) {
    if (id !== selectedId) {
      setSelectedId(id);
      setHandoffCount((count) => count + 1);
    }
  }

  async function handleCopy(id: string, text: string) {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedId(id);
      setTimeout(() => setCopiedId((prev) => (prev === id ? null : prev)), 1600);
    } catch {
      // Ignore clipboard failures.
    }
  }

  return (
    <section id="agents" className="scroll-mt-20 py-20 sm:py-28">
      <div className="mx-auto max-w-[1220px] px-4 sm:px-6">
        <Reveal>
          <SectionHeader
            eyebrow="Bring Your Own Agents"
            title="Switch agents mid-thread without losing context."
            description="KingsCode proxies zero tokens and adds zero markup. It drives Claude Code natively over stream-json and connects to Codex, Antigravity, OpenCode, or any custom CLI through the Agent Client Protocol."
          />
        </Reveal>

        <Reveal delay={0.06} className="mt-12">
          <div className="editorial-card overflow-hidden rounded-[26px] p-5 sm:p-8">
            {/* Rounded Pill Provider Bar */}
            <div className="flex flex-wrap items-center justify-between gap-4 border-b border-[var(--border)] pb-6">
              <div
                role="tablist"
                aria-label="Supported local coding agents"
                className="inline-flex flex-wrap items-center gap-1 rounded-full border border-[var(--border)] bg-[var(--surface-subtle)] p-1"
              >
                {AGENT_PROVIDERS.map((provider) => {
                  const isActive = provider.id === selectedAgent.id;
                  return (
                    <button
                      key={provider.id}
                      type="button"
                      role="tab"
                      aria-selected={isActive}
                      onClick={() => handleSelect(provider.id)}
                      className={`relative inline-flex items-center gap-2 rounded-full px-3.5 py-1.5 text-xs font-medium transition-colors sm:text-[13px] ${
                        isActive
                          ? "text-[var(--text-primary)]"
                          : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      {isActive && (
                        <motion.span
                          layoutId="agent-editorial-pill"
                          transition={{ type: "spring", stiffness: 400, damping: 32 }}
                          className="absolute inset-0 rounded-full bg-[var(--surface)] shadow-sm ring-1 ring-[var(--border)]"
                        />
                      )}
                      <span
                        className="relative z-10 h-2 w-2 rounded-full"
                        style={{ backgroundColor: provider.accent }}
                      />
                      <span className="relative z-10">{provider.name}</span>
                    </button>
                  );
                })}
              </div>

              <motion.div
                key={handoffCount}
                initial={{ scale: 0.94 }}
                animate={{ scale: 1 }}
                transition={{ type: "spring", stiffness: 420, damping: 24 }}
                className="inline-flex items-center gap-1.5 rounded-full bg-[var(--surface-subtle)] px-3.5 py-1 font-mono text-[11px] text-[var(--text-secondary)]"
              >
                <GitFork className="h-3.5 w-3.5 text-[var(--accent)]" />
                <span>
                  {handoffCount === 0
                    ? "Click another agent to test handoff"
                    : `Carried context · ${handoffCount} handoff${handoffCount > 1 ? "s" : ""}`}
                </span>
              </motion.div>
            </div>

            <AnimatePresence mode="wait">
              <motion.div
                key={selectedAgent.id}
                initial={{ opacity: 0, y: 10 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -10 }}
                transition={{ duration: 0.25, ease: EASE_SHARP }}
                className="mt-7 grid gap-7 lg:grid-cols-[1.05fr_0.95fr]"
              >
                {/* Left Details + Copyable CLI Snippet */}
                <div className="flex flex-col justify-between space-y-6">
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="rounded-full border border-[var(--border)] bg-[var(--surface-subtle)] px-2.5 py-0.5 font-mono text-[11px] text-[var(--text-primary)]">
                        {selectedAgent.transport}
                      </span>
                      <a
                        href={ACP_SPEC_URL}
                        target="_blank"
                        rel="noopener noreferrer"
                        className="font-mono text-[11px] text-[var(--text-muted)] underline decoration-[var(--border-strong)] underline-offset-4 hover:text-[var(--text-primary)]"
                      >
                        agentclientprotocol.com
                      </a>
                    </div>
                    <h3 className="mt-4 text-2xl font-semibold tracking-[-0.025em] text-[var(--text-primary)]">
                      {selectedAgent.name}
                    </h3>
                    <p className="mt-2.5 text-[15px] leading-relaxed text-[var(--text-secondary)]">
                      {selectedAgent.summary}
                    </p>
                  </div>

                  {/* Crisp Dark CLI Terminal Card */}
                  <div className="rounded-2xl bg-[#0D0D10] p-4 text-white">
                    <div className="flex items-center justify-between font-mono text-[11px] text-neutral-400">
                      <span className="flex items-center gap-1.5">
                        <Terminal className="h-3.5 w-3.5 text-neutral-500" />
                        Local CLI on your PATH
                      </span>
                      <button
                        type="button"
                        onClick={() =>
                          handleCopy(selectedAgent.id, selectedAgent.installSnippet)
                        }
                        className="inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-neutral-300 transition-colors hover:bg-white/10 hover:text-white"
                      >
                        {copiedId === selectedAgent.id ? (
                          <>
                            <Check className="h-3 w-3 text-emerald-400" />
                            <span className="text-emerald-400">Copied</span>
                          </>
                        ) : (
                          <>
                            <Copy className="h-3 w-3" />
                            <span>Copy</span>
                          </>
                        )}
                      </button>
                    </div>
                    <div className="mt-2.5 overflow-x-auto font-mono text-xs text-neutral-100">
                      $ {selectedAgent.installSnippet}
                    </div>
                    <div className="mt-2 font-mono text-[11px] text-neutral-500">
                      Live model &amp; effort options: {selectedAgent.modelExample}
                    </div>
                  </div>
                </div>

                {/* Right Animated Protocol Bridge & Thread Handoff Preview */}
                <div className="flex flex-col justify-between rounded-2xl bg-[#0D0D10] p-5 text-white">
                  <div>
                    <div className="flex items-center justify-between border-b border-white/[0.08] pb-3 font-mono text-[11px]">
                      <span className="text-neutral-400">kingscode / fix/worktree-lock</span>
                      <span className="flex items-center gap-1.5 text-emerald-400">
                        <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" />
                        SQLite synced
                      </span>
                    </div>

                    {/* Live Animated Protocol Signal Bridge */}
                    <div className="mt-4 flex items-center gap-2.5 rounded-xl border border-white/[0.08] bg-white/[0.03] px-3 py-2.5 font-mono text-[11px]">
                      <span className="shrink-0 rounded-md bg-white/[0.08] px-2 py-0.5 text-neutral-200">
                        Worktree
                      </span>
                      <div className="relative h-[2px] flex-1 overflow-hidden rounded-full bg-white/10">
                        <span
                          className="animate-beam-travel absolute inset-y-0 left-0 w-1/2 rounded-full"
                          style={{
                            background: `linear-gradient(90deg, transparent, ${selectedAgent.accent}, transparent)`,
                          }}
                        />
                      </div>
                      <span className="inline-flex shrink-0 items-center gap-1.5 rounded-md bg-white/[0.08] px-2 py-0.5 text-white">
                        <span
                          className="h-1.5 w-1.5 rounded-full"
                          style={{ backgroundColor: selectedAgent.accent }}
                        />
                        {selectedAgent.name}
                      </span>
                    </div>

                    <div className="mt-4 font-mono text-[11px] text-neutral-400">
                      {selectedAgent.modelExample}
                    </div>

                    <p className="mt-2 rounded-xl border border-white/[0.08] bg-white/[0.04] p-4 text-[13px] leading-relaxed text-neutral-200">
                      “{selectedAgent.handoffNote}”
                    </p>
                  </div>

                  <div className="mt-5 flex items-center justify-between border-t border-white/[0.08] pt-3.5 font-mono text-[11px] text-neutral-400">
                    <span>Ask anything. @ files, $ skills, / commands</span>
                    <span className="inline-flex items-center gap-1 text-white">
                      Handoff ready <ArrowRight className="h-3 w-3" />
                    </span>
                  </div>
                </div>
              </motion.div>
            </AnimatePresence>
          </div>
        </Reveal>
      </div>
    </section>
  );
}
