"use client";

/**
 * Infinite marquee of supported agents and the native stack, followed by a
 * count-up stats band. Both animate transforms/text only (no filters).
 */

import { motion } from "framer-motion";
import { AGENT_PROVIDERS } from "@/lib/kingscode-data";
import { CountUp, EASE_SHARP } from "./MotionPrimitives";

const STACK_ITEMS = [
  { name: "Rust 2024", color: "#DEA584" },
  { name: "Tauri v2", color: "#FFC131" },
  { name: "SQLite", color: "#4FA3D9" },
  { name: "portable-pty", color: "#A3A3A3" },
  { name: "GitHub CLI", color: "#C9D1D9" },
  { name: "Agent Client Protocol", color: "#B07CFF" },
] as const;

const MARQUEE_ITEMS = [
  ...AGENT_PROVIDERS.map((agent) => ({ name: agent.name, color: agent.accent })),
  ...STACK_ITEMS,
];

const STATS = [
  {
    value: 5,
    suffix: "",
    label: "Agent runtimes",
    detail: "Claude Code, Codex, Antigravity, OpenCode & any ACP",
  },
  {
    value: 0,
    suffix: "",
    label: "Tokens proxied",
    detail: "Your own CLIs and subscriptions. Zero markup.",
  },
  {
    value: 512,
    suffix: " KiB",
    label: "PTY scrollback",
    detail: "Per embedded terminal, on OS threads",
  },
  {
    value: 100,
    suffix: "%",
    label: "Local-first",
    detail: "Threads live in SQLite on your machine",
  },
] as const;

function MarqueeRow() {
  return (
    <div className="flex shrink-0 items-center gap-3 pr-3">
      {MARQUEE_ITEMS.map((item) => (
        <span
          key={item.name}
          className="inline-flex items-center gap-2 rounded-full border border-[var(--border)] bg-[var(--surface)] px-4 py-2 text-sm font-medium whitespace-nowrap text-[var(--text-secondary)] shadow-[0_1px_2px_rgba(0,0,0,0.03)]"
        >
          <span className="h-2 w-2 rounded-full" style={{ backgroundColor: item.color }} />
          {item.name}
        </span>
      ))}
    </div>
  );
}

export function ProofStrip() {
  return (
    <section aria-label="Supported agents and stack" className="pt-14 pb-4 sm:pt-20">
      <div className="mx-auto max-w-[1220px] px-4 sm:px-6">
        <motion.p
          initial={{ opacity: 0, y: 8 }}
          whileInView={{ opacity: 1, y: 0 }}
          viewport={{ once: true, amount: 0.8 }}
          transition={{ duration: 0.5, ease: EASE_SHARP }}
          className="text-center font-mono text-[11px] tracking-[0.12em] text-[var(--text-muted)] uppercase"
        >
          Bring the agents you already pay for
        </motion.p>
      </div>

      <div className="marquee-mask mt-6 overflow-hidden">
        <div className="animate-marquee flex w-max will-change-transform">
          <MarqueeRow />
          <MarqueeRow />
        </div>
      </div>

      <div className="mx-auto mt-14 max-w-[1220px] px-4 sm:px-6">
        <div className="grid grid-cols-2 gap-px overflow-hidden rounded-[22px] border border-[var(--border)] bg-[var(--border)] lg:grid-cols-4 [&>*]:bg-[var(--page-bg)]">
          {STATS.map((stat, index) => (
            <div key={stat.label} className="spotlight p-5 sm:p-7">
              <motion.div
                initial={{ opacity: 0, y: 14 }}
                whileInView={{ opacity: 1, y: 0 }}
                viewport={{ once: true, amount: 0.6 }}
                transition={{ duration: 0.55, delay: index * 0.07, ease: EASE_SHARP }}
              >
                <div className="flex items-baseline text-[38px] font-semibold tracking-[-0.045em] text-[var(--text-primary)] tabular-nums sm:text-[52px]">
                  <CountUp to={stat.value} />
                  <span className="text-[0.55em] tracking-[-0.03em] text-[var(--text-secondary)]">
                    {stat.suffix}
                  </span>
                </div>
                <div className="mt-1 text-sm font-semibold text-[var(--text-primary)]">
                  {stat.label}
                </div>
                <p className="mt-1 text-xs leading-relaxed text-[var(--text-muted)]">
                  {stat.detail}
                </p>
              </motion.div>
            </div>
          ))}
        </div>
      </div>
    </section>
  );
}
