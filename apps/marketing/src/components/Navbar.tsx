"use client";

/**
 * Floating fixed navigation with live scroll-spy active pill tracking,
 * transparent alpine-dusk hero mode, smooth frosted light/dark scrolled state,
 * and animated theme switcher.
 */

import { AnimatePresence, motion, useMotionValueEvent, useScroll } from "framer-motion";
import { ArrowDownToLine, Menu, Moon, Sun, X } from "lucide-react";
import { useState } from "react";
import { GITHUB_REPO_URL } from "@/lib/kingscode-data";
import { EASE_SHARP, GitHubMark } from "./MotionPrimitives";
import { KingsCodeCrown } from "./KingsCodeMark";
import { useReleases } from "./ReleaseProvider";
import { StarsBadge } from "./StarsProvider";
import { useSiteTheme } from "./ThemeProvider";

const NAV_LINKS = [
  { id: "interface", label: "Workspace", href: "#interface" },
  { id: "workflows", label: "Workflows", href: "#workflows" },
  { id: "agents", label: "Agents", href: "#agents" },
  { id: "architecture", label: "Architecture", href: "#architecture" },
  { id: "download", label: "Download", href: "#download" },
] as const;

export function Navbar() {
  const { theme, toggleTheme } = useSiteTheme();
  const { latest } = useReleases();
  const { scrollY } = useScroll();
  const [scrolled, setScrolled] = useState(false);
  const [activeSection, setActiveSection] = useState<string>("interface");
  const [mobileOpen, setMobileOpen] = useState(false);

  // Scroll-spy: the active section is the last one whose top has crossed 40% of
  // the viewport. Position-based (not IntersectionObserver ratios), so tall
  // sections still register.
  useMotionValueEvent(scrollY, "change", (latest) => {
    const next = latest > 40;
    setScrolled((prev) => (prev === next ? prev : next));

    const probe = window.innerHeight * 0.4;
    let current: string = NAV_LINKS[0].id;
    for (const link of NAV_LINKS) {
      const el = document.getElementById(link.id);
      if (el && el.getBoundingClientRect().top <= probe) {
        current = link.id;
      }
    }
    const atBottom = window.innerHeight + latest >= document.documentElement.scrollHeight - 4;
    if (atBottom) current = NAV_LINKS[NAV_LINKS.length - 1].id;
    setActiveSection((prev) => (prev === current ? prev : current));
  });

  return (
    <header className="fixed inset-x-0 top-0 z-50 px-4 pt-3.5 sm:px-6">
      <motion.nav
        initial={{ y: -14, opacity: 0 }}
        animate={{ y: 0, opacity: 1 }}
        transition={{ duration: 0.5, ease: EASE_SHARP }}
        aria-label="Primary navigation"
        className={`mx-auto grid max-w-[1220px] grid-cols-[1fr_auto] items-center gap-4 rounded-full px-3 py-2 transition-[background-color,border-color,box-shadow] duration-300 lg:grid-cols-[1fr_auto_1fr] ${
          scrolled
            ? "border border-[var(--border)] bg-[var(--surface)]/95 shadow-[0_14px_38px_-18px_rgba(0,0,0,0.28)]"
            : "border border-transparent bg-transparent"
        }`}
      >
        {/* Left Brand */}
        <a
          href="#"
          className="group flex items-center gap-2.5 justify-self-start pl-1 focus:outline-none"
        >
          <KingsCodeCrown
            tone="brand"
            aria-hidden="true"
            className="h-6 w-auto transition-transform duration-300 group-hover:scale-105 group-hover:rotate-[-2deg]"
          />
          <span
            className={`text-[15px] font-semibold tracking-[-0.025em] transition-colors ${
              scrolled ? "text-[var(--text-primary)]" : "text-white"
            }`}
          >
            KingsCode
          </span>
          <span
            className={`hidden rounded-full border px-2 py-0.5 font-mono text-[10px] transition-colors sm:inline-block ${
              scrolled
                ? "border-[var(--border)] bg-[var(--surface-subtle)] text-[var(--text-secondary)]"
                : "border-white/20 bg-black/20 text-white/85"
            }`}
          >
            v{latest.version}
          </span>
        </a>

        {/* Centered Frosted Pill Links with live Scroll-Spy slider */}
        <div
          className={`hidden items-center gap-0.5 rounded-full p-1 transition-all lg:flex ${
            scrolled
              ? ""
              : "border border-white/22 bg-black/24 shadow-[0_4px_20px_-6px_rgba(0,0,0,0.25)]"
          }`}
        >
          {NAV_LINKS.map((link) => {
            const isActive = activeSection === link.id;
            return (
              <a
                key={link.href}
                href={link.href}
                onClick={() => setActiveSection(link.id)}
                className={`relative rounded-full px-3.5 py-1.5 text-[13px] font-medium transition-colors ${
                  scrolled
                    ? isActive
                      ? "text-[var(--text-primary)]"
                      : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                    : isActive
                      ? "text-white"
                      : "text-white/75 hover:text-white"
                }`}
              >
                {isActive && (
                  <motion.span
                    layoutId="nav-scrollspy-pill"
                    transition={{ type: "spring", stiffness: 380, damping: 32 }}
                    className={`absolute inset-0 rounded-full ${
                      scrolled
                        ? "bg-[var(--surface-subtle)] ring-1 ring-[var(--border)]"
                        : "bg-white/18 ring-1 ring-white/25"
                    }`}
                  />
                )}
                <span className="relative z-10">{link.label}</span>
              </a>
            );
          })}
        </div>

        {/* Right Actions */}
        <div className="flex items-center gap-2 justify-self-end">
          <motion.button
            whileTap={{ scale: 0.92 }}
            type="button"
            onClick={toggleTheme}
            aria-label={theme === "light" ? "Switch to dark mode" : "Switch to light mode"}
            className={`inline-flex h-8 w-8 items-center justify-center rounded-full border transition-colors ${
              scrolled
                ? "border-[var(--border)] bg-[var(--surface)]/80 text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                : "border-white/22 bg-black/22 text-white/90 hover:bg-black/38 hover:text-white"
            }`}
          >
            <AnimatePresence mode="wait" initial={false}>
              {theme === "light" ? (
                <motion.span
                  key="moon"
                  initial={{ rotate: -45, opacity: 0, scale: 0.7 }}
                  animate={{ rotate: 0, opacity: 1, scale: 1 }}
                  exit={{ rotate: 45, opacity: 0, scale: 0.7 }}
                  transition={{ duration: 0.18 }}
                >
                  <Moon className="h-3.5 w-3.5" />
                </motion.span>
              ) : (
                <motion.span
                  key="sun"
                  initial={{ rotate: 45, opacity: 0, scale: 0.7 }}
                  animate={{ rotate: 0, opacity: 1, scale: 1 }}
                  exit={{ rotate: -45, opacity: 0, scale: 0.7 }}
                  transition={{ duration: 0.18 }}
                >
                  <Sun className="h-3.5 w-3.5" />
                </motion.span>
              )}
            </AnimatePresence>
          </motion.button>

          <a
            href={GITHUB_REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
            className={`hidden h-8 items-center gap-1.5 rounded-full border px-3 text-[13px] font-medium transition-colors sm:inline-flex ${
              scrolled
                ? "border-[var(--border)] bg-[var(--surface)]/80 text-[var(--text-primary)] hover:border-[var(--border-strong)] hover:bg-[var(--surface-subtle)]"
                : "border-white/22 bg-black/22 text-white hover:bg-black/38"
            }`}
          >
            <GitHubMark className="h-3.5 w-3.5" />
            <span>GitHub</span>
            <StarsBadge
              className={scrolled ? "text-[var(--text-secondary)]" : "text-white/85"}
              starClassName={scrolled ? "text-[#e89b6c]" : "text-[#ffd6b3]"}
            />
          </a>

          <a
            href="#download"
            className={`btn-sheen hidden h-8 items-center gap-1.5 rounded-full px-3.5 text-[13px] font-medium transition-all active:scale-[0.97] sm:inline-flex ${
              scrolled
                ? "bg-[var(--cta-bg)] text-[var(--cta-fg)] hover:bg-[var(--cta-hover)]"
                : "bg-white text-[#141413] shadow-sm hover:bg-neutral-100"
            }`}
          >
            <ArrowDownToLine className="h-3.5 w-3.5" />
            <span>Download</span>
          </a>

          <button
            type="button"
            onClick={() => setMobileOpen((open) => !open)}
            aria-expanded={mobileOpen}
            aria-label="Toggle navigation"
            className={`inline-flex h-8 w-8 items-center justify-center rounded-full border lg:hidden ${
              scrolled
                ? "border-[var(--border)] bg-[var(--surface)] text-[var(--text-primary)]"
                : "border-white/25 bg-black/25 text-white"
            }`}
          >
            {mobileOpen ? <X className="h-4 w-4" /> : <Menu className="h-4 w-4" />}
          </button>
        </div>
      </motion.nav>

      <AnimatePresence>
        {mobileOpen && (
          <motion.div
            initial={{ opacity: 0, y: -8, scale: 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: -8, scale: 0.98 }}
            transition={{ duration: 0.2, ease: EASE_SHARP }}
            className="mx-auto mt-2 max-w-[1220px] rounded-2xl border border-[var(--border)] bg-[var(--surface)] p-3 shadow-xl lg:hidden"
          >
            <div className="flex flex-col gap-0.5">
              {NAV_LINKS.map((link) => (
                <a
                  key={link.href}
                  href={link.href}
                  onClick={() => setMobileOpen(false)}
                  className="rounded-xl px-3.5 py-2.5 text-sm font-medium text-[var(--text-secondary)] hover:bg-[var(--surface-subtle)] hover:text-[var(--text-primary)]"
                >
                  {link.label}
                </a>
              ))}
            </div>
            <div className="mt-2.5 grid grid-cols-2 gap-2 border-t border-[var(--border)] pt-2.5">
              <a
                href={GITHUB_REPO_URL}
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center justify-center gap-1.5 rounded-full border border-[var(--border)] py-2 text-xs font-medium text-[var(--text-primary)]"
              >
                <GitHubMark className="h-3.5 w-3.5" />
                <span>GitHub</span>
                <StarsBadge
                  className="text-[var(--text-secondary)]"
                  starClassName="text-[#e89b6c]"
                />
              </a>
              <a
                href="#download"
                onClick={() => setMobileOpen(false)}
                className="inline-flex items-center justify-center gap-1.5 rounded-full bg-[var(--cta-bg)] py-2 text-xs font-medium text-[var(--cta-fg)]"
              >
                <ArrowDownToLine className="h-3.5 w-3.5" />
                <span>Download</span>
              </a>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </header>
  );
}
