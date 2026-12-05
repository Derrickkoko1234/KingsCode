"use client";

/**
 * Interactive Rust + Tauri v2 architecture explorer featuring a live animated
 * daemon data-flow strip, tactile pillar cards, and crate detail inspector.
 */

import { AnimatePresence, motion } from "framer-motion";
import { Box, Cpu, Database, FolderGit2, Layers, Terminal, Zap } from "lucide-react";
import { useState } from "react";
import { ARCHITECTURE_CRATES } from "@/lib/kingscode-data";
import { EASE_SHARP, Reveal, SectionHeader } from "./MotionPrimitives";

const CRATE_ICONS = {
  desktop: Layers,
  daemon: Zap,
  agents: Cpu,
  core: Database,
  git: FolderGit2,
  pty: Terminal,
} as const;

const SYSTEM_PILLARS = [
  { label: "Daemon", value: "Rust 2024", detail: "Zero unwrap(), expect(), or ? via Clippy" },
  { label: "Shell", value: "Tauri v2", detail: "Native OS webviews, zero Electron bloat" },
  { label: "Storage", value: "Local SQLite", detail: "Atomic >64 KiB blob spilling & replay" },
  { label: "License", value: "MIT", detail: "Open source — inspect, fork, or build locally" },
] as const;

export function ArchitectureSection() {
  const [selectedId, setSelectedId] = useState<string>(ARCHITECTURE_CRATES[0].id);

  const activeCrate =
    ARCHITECTURE_CRATES.find((crate) => crate.id === selectedId) ?? ARCHITECTURE_CRATES[0];

  return (
    <section id="architecture" className="scroll-mt-20 py-20 sm:py-28">
      <div className="mx-auto max-w-[1220px] px-4 sm:px-6">
        <Reveal>
          <SectionHeader
            eyebrow="Rust + Tauri v2"
            title="Built for native speed. Zero Electron."
            description="KingsCode pairs a hardened multi-crate Rust daemon with a lightweight Tauri v2 shell. Cold starts stay instant, terminals run on OS threads, and protocol types are drift-checked in CI."
          />
        </Reveal>

        {/* Four Editorial Stat Cards with Tactile Hover Lift */}
        <div className="mt-12 grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
          {SYSTEM_PILLARS.map((pillar, index) => (
            <Reveal key={pillar.label} delay={index * 0.05}>
              <motion.div
                whileHover={{ y: -4 }}
                transition={{ type: "spring", stiffness: 360, damping: 28 }}
                className="editorial-card h-full rounded-2xl p-5"
              >
                <div className="font-mono text-[11px] text-[var(--text-muted)] uppercase">
                  {pillar.label}
                </div>
                <div className="mt-2 text-2xl font-semibold tracking-[-0.03em] text-[var(--text-primary)]">
                  {pillar.value}
                </div>
                <p className="mt-1.5 text-xs leading-relaxed text-[var(--text-secondary)]">
                  {pillar.detail}
                </p>
              </motion.div>
            </Reveal>
          ))}
        </div>

        {/* Live Animated Daemon Data-Flow Strip */}
        <Reveal delay={0.08} className="mt-6">
          <div className="editorial-card flex flex-wrap items-center justify-between gap-3 rounded-2xl px-5 py-3.5 font-mono text-xs">
            <div className="flex items-center gap-2 text-[var(--text-primary)]">
              <Layers className="h-3.5 w-3.5 text-[var(--accent)]" />
              <span>Tauri v2 UI</span>
            </div>
            <div className="relative hidden h-[2px] flex-1 overflow-hidden rounded-full bg-[var(--border-strong)] sm:block">
              <span
                className="animate-beam-travel absolute inset-y-0 left-0 w-1/3 rounded-full"
                style={{
                  background: "linear-gradient(90deg, transparent, var(--accent), transparent)",
                }}
              />
            </div>
            <div className="flex items-center gap-2 rounded-full border border-[var(--border)] bg-[var(--surface-subtle)] px-3 py-1 text-[var(--text-primary)]">
              <Zap className="h-3.5 w-3.5 text-[var(--accent)]" />
              <span>127.0.0.1 Daemon (WS + Binary PTY)</span>
            </div>
            <div className="relative hidden h-[2px] flex-1 overflow-hidden rounded-full bg-[var(--border-strong)] sm:block">
              <span
                className="animate-beam-travel absolute inset-y-0 left-0 w-1/3 rounded-full [animation-delay:0.8s]"
                style={{
                  background: "linear-gradient(90deg, transparent, var(--accent), transparent)",
                }}
              />
            </div>
            <AnimatePresence mode="wait">
              <motion.div
                key={activeCrate.id}
                initial={{ opacity: 0, y: 4 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -4 }}
                transition={{ duration: 0.18 }}
                className="flex items-center gap-1.5 text-[var(--accent)]"
              >
                <span className="h-1.5 w-1.5 rounded-full bg-[var(--accent)]" />
                <span>{activeCrate.path}</span>
              </motion.div>
            </AnimatePresence>
          </div>
        </Reveal>

        {/* Interactive Crate Map + Dark Code Inspector */}
        <Reveal delay={0.12} className="mt-5">
          <div className="grid gap-5 lg:grid-cols-[1.12fr_0.88fr]">
            <div className="grid gap-3 sm:grid-cols-2">
              {ARCHITECTURE_CRATES.map((crate) => {
                const isSelected = crate.id === activeCrate.id;
                const Icon = CRATE_ICONS[crate.id as keyof typeof CRATE_ICONS] ?? Box;

                return (
                  <motion.button
                    key={crate.id}
                    type="button"
                    whileHover={{ y: -2 }}
                    whileTap={{ scale: 0.99 }}
                    transition={{ type: "spring", stiffness: 400, damping: 28 }}
                    onClick={() => setSelectedId(crate.id)}
                    className={`group relative flex flex-col justify-between rounded-2xl border p-5 text-left transition-colors duration-200 ${
                      isSelected
                        ? "border-[var(--accent)] bg-[var(--surface)] shadow-[0_14px_34px_-16px_rgba(2,54,216,0.25)]"
                        : "border-[var(--border)] bg-[var(--surface)]/80 hover:border-[var(--border-strong)] hover:bg-[var(--surface)]"
                    }`}
                  >
                    <div>
                      <div className="flex items-center justify-between">
                        <span className="font-mono text-[11px] font-medium text-[var(--accent)]">
                          {crate.path}
                        </span>
                        <Icon
                          className={`h-4 w-4 transition-colors ${
                            isSelected
                              ? "text-[var(--accent)]"
                              : "text-[var(--text-muted)] group-hover:text-[var(--text-primary)]"
                          }`}
                        />
                      </div>
                      <div className="mt-2.5 text-base font-semibold tracking-[-0.015em] text-[var(--text-primary)]">
                        {crate.title}
                      </div>
                      <p className="mt-1 text-xs leading-relaxed text-[var(--text-secondary)]">
                        {crate.role}
                      </p>
                    </div>
                    <div className="mt-3.5 font-mono text-[10px] text-[var(--text-muted)]">
                      {crate.metrics[0]}
                    </div>
                  </motion.button>
                );
              })}
            </div>

            {/* Right Dark Crate Inspector Panel */}
            <div className="flex flex-col justify-between rounded-[24px] bg-[#0D0D10] p-6 text-white shadow-xl sm:p-7">
              <div>
                <div className="flex items-center justify-between border-b border-white/[0.08] pb-4 font-mono text-[11px]">
                  <span className="text-neutral-400">Crate Inspector</span>
                  <span className="rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-[10px] text-emerald-300">
                    clippy -D warnings
                  </span>
                </div>

                <AnimatePresence mode="wait">
                  <motion.div
                    key={activeCrate.id}
                    initial={{ opacity: 0, y: 10 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={{ opacity: 0, y: -10 }}
                    transition={{ duration: 0.24, ease: EASE_SHARP }}
                    className="mt-5"
                  >
                    <div className="font-mono text-xs text-[#7C8CFF]">{activeCrate.path}</div>
                    <h3 className="mt-1.5 text-2xl font-semibold tracking-[-0.025em] text-white">
                      {activeCrate.title}
                    </h3>
                    <p className="mt-3 text-sm leading-relaxed text-neutral-300">
                      {activeCrate.detail}
                    </p>

                    <div className="mt-5 flex flex-wrap gap-2">
                      {activeCrate.metrics.map((metric, idx) => (
                        <motion.span
                          key={metric}
                          initial={{ opacity: 0, scale: 0.92 }}
                          animate={{ opacity: 1, scale: 1 }}
                          transition={{ delay: idx * 0.05, duration: 0.2 }}
                          className="rounded-full border border-white/12 bg-white/[0.06] px-3 py-1 font-mono text-[11px] text-neutral-200"
                        >
                          {metric}
                        </motion.span>
                      ))}
                    </div>
                  </motion.div>
                </AnimatePresence>
              </div>

              <div className="mt-6 rounded-xl border border-white/[0.08] bg-white/[0.04] p-4 font-mono text-[11px]">
                <div className="flex items-center justify-between text-neutral-200">
                  <span>crates/protocol → packages/protocol</span>
                  <span className="text-[#7C8CFF]">ts_drift checked</span>
                </div>
                <p className="mt-1 text-[10px] leading-relaxed text-neutral-400">
                  TypeScript wire bindings are exported straight from Rust and verified in CI via{" "}
                  <code className="text-neutral-200">pnpm protocol:check</code>.
                </p>
              </div>
            </div>
          </div>
        </Reveal>
      </div>
    </section>
  );
}
