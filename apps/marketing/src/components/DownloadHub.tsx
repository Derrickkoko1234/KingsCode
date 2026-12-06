"use client";

/**
 * OS-aware Download & Quick-Start hub with Beta/Stable release track toggle,
 * platform installer details, and copyable setup & Gatekeeper commands.
 */

import { AnimatePresence, motion } from "framer-motion";
import { ArrowDownToLine, ArrowUpRight, Check, Copy, ShieldAlert, Terminal } from "lucide-react";
import { useEffect, useState } from "react";
import {
  GITHUB_REPO_URL,
  PLATFORM_DOWNLOADS,
  RELEASES_ALL_URL,
  RELEASES_LATEST_URL,
  type PlatformId,
} from "@/lib/kingscode-data";
import { EASE_SHARP, Reveal, SectionHeader } from "./MotionPrimitives";
import { useReleases } from "./ReleaseProvider";

type ReleaseTrack = "beta" | "stable";

function detectClientPlatform(): PlatformId {
  if (typeof navigator === "undefined") {
    return "macos-arm64";
  }
  const ua = navigator.userAgent.toLowerCase();
  if (ua.includes("win")) {
    return "windows-x64";
  }
  if (ua.includes("linux")) {
    return "linux-x64";
  }
  return "macos-arm64";
}

export function DownloadHub() {
  const releases = useReleases();
  const [platformId, setPlatformId] = useState<PlatformId>("macos-arm64");
  const [track, setTrack] = useState<ReleaseTrack>(() =>
    releases.stable && releases.latest.version === releases.stable.version ? "stable" : "beta",
  );
  const [copiedCommand, setCopiedCommand] = useState(false);

  useEffect(() => {
    setPlatformId(detectClientPlatform());
  }, []);

  const activePlatform =
    PLATFORM_DOWNLOADS.find((platform) => platform.id === platformId) ?? PLATFORM_DOWNLOADS[0];

  const activeRelease = track === "beta" ? (releases.beta ?? releases.latest) : releases.stable;
  const versionTag = activeRelease?.version ?? "latest";
  const resolvedArtifact = activePlatform.filenameTemplate.replace("{version}", versionTag);
  const directAssetHref = activeRelease?.assets[resolvedArtifact];
  const downloadHref =
    activePlatform.id === "source"
      ? GITHUB_REPO_URL
      : (directAssetHref ?? activeRelease?.htmlUrl ?? RELEASES_LATEST_URL);
  const checksumsHref =
    activeRelease?.assets["SHA256SUMS.txt"] ?? activeRelease?.htmlUrl ?? RELEASES_ALL_URL;

  async function handleCopyCommand(command: string) {
    try {
      await navigator.clipboard.writeText(command);
      setCopiedCommand(true);
      setTimeout(() => setCopiedCommand(false), 1600);
    } catch {
      // Ignore clipboard failures.
    }
  }

  return (
    <section id="download" className="scroll-mt-20 py-20 sm:py-28">
      <div className="mx-auto max-w-[1220px] px-4 sm:px-6">
        <Reveal className="flex flex-col justify-between gap-6 md:flex-row md:items-end">
          <SectionHeader
            eyebrow="Download KingsCode"
            title="Native builds for macOS, Windows, and Linux."
            description="Grab prebuilt installers with SHA256SUMS.txt from GitHub Releases or build from source. Switch tracks anytime in Settings → Update track."
          />

          {/* Track Pill Switch */}
          <div className="inline-flex self-start rounded-full border border-[var(--border)] bg-[var(--surface-subtle)] p-1 md:self-auto">
            {(
              [
                { id: "beta", label: releases.beta ? `Beta (${releases.beta.version})` : "Beta" },
                {
                  id: "stable",
                  label: releases.stable ? `Stable (${releases.stable.version})` : "Stable",
                },
              ] as const
            ).map((item) => {
              const isSelected = track === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => setTrack(item.id)}
                  className={`relative rounded-full px-3.5 py-1.5 text-xs font-medium transition-colors ${
                    isSelected
                      ? "text-[var(--text-primary)]"
                      : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  {isSelected && (
                    <motion.span
                      layoutId="download-track-pill"
                      transition={{ type: "spring", stiffness: 400, damping: 32 }}
                      className="absolute inset-0 rounded-full bg-[var(--surface)] shadow-sm ring-1 ring-[var(--border)]"
                    />
                  )}
                  <span className="relative z-10">{item.label}</span>
                </button>
              );
            })}
          </div>
        </Reveal>

        <Reveal delay={0.08} className="mt-10">
          <div className="editorial-card overflow-hidden rounded-[24px] p-5 sm:p-8">
            {/* Platform Selector Pills */}
            <div className="flex flex-wrap gap-1.5 border-b border-[var(--border)] pb-6">
              {PLATFORM_DOWNLOADS.map((platform) => {
                const isActive = platform.id === activePlatform.id;
                return (
                  <button
                    key={platform.id}
                    type="button"
                    onClick={() => setPlatformId(platform.id)}
                    className={`relative rounded-full px-4 py-1.5 text-xs font-medium transition-colors sm:text-[13px] ${
                      isActive
                        ? "text-[var(--cta-fg)]"
                        : "bg-[var(--surface-subtle)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                    }`}
                  >
                    {isActive && (
                      <motion.span
                        layoutId="download-os-pill"
                        transition={{ type: "spring", stiffness: 400, damping: 32 }}
                        className="absolute inset-0 rounded-full bg-[var(--cta-bg)]"
                      />
                    )}
                    <span className="relative z-10">{platform.shortLabel}</span>
                  </button>
                );
              })}
            </div>

            <AnimatePresence mode="wait">
              <motion.div
                key={`${activePlatform.id}-${track}`}
                initial={{ opacity: 0, y: 8 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -8 }}
                transition={{ duration: 0.22, ease: EASE_SHARP }}
                className="mt-7 grid gap-7 lg:grid-cols-[1.15fr_0.85fr]"
              >
                {/* Installer Info */}
                <div className="space-y-6">
                  <div>
                    <div className="font-mono text-xs text-[var(--text-muted)]">
                      {activePlatform.requirement}
                    </div>
                    <h3 className="mt-1 text-2xl font-semibold tracking-[-0.025em] text-[var(--text-primary)]">
                      {activePlatform.label}
                    </h3>
                    <div className="mt-3 inline-flex max-w-full items-center gap-2 rounded-xl border border-[var(--border)] bg-[var(--surface-subtle)] px-3.5 py-2 font-mono text-xs text-[var(--text-primary)]">
                      <Terminal className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                      <span className="truncate">{resolvedArtifact}</span>
                    </div>
                    {activePlatform.extraFormats && (
                      <p className="mt-2 text-xs text-[var(--text-muted)]">
                        {activePlatform.extraFormats}
                      </p>
                    )}
                  </div>

                  <div className="flex flex-wrap items-center gap-3">
                    <motion.a
                      href={downloadHref}
                      target="_blank"
                      rel="noopener noreferrer"
                      whileHover={{ y: -2 }}
                      whileTap={{ scale: 0.97 }}
                      transition={{ type: "spring", stiffness: 420, damping: 24 }}
                      className="btn-sheen inline-flex h-11 items-center gap-2 rounded-full bg-[var(--cta-bg)] px-6 text-sm font-medium text-[var(--cta-fg)] shadow-[0_10px_24px_-10px_rgba(0,0,0,0.35)] transition-colors hover:bg-[var(--cta-hover)]"
                    >
                      <ArrowDownToLine className="h-4 w-4" />
                      <span>
                        {activePlatform.id === "source"
                          ? "Open GitHub Repository"
                          : directAssetHref && activeRelease
                            ? `Download v${activeRelease.version}`
                            : "Download from GitHub Releases"}
                      </span>
                    </motion.a>
                    <motion.a
                      href={checksumsHref}
                      target="_blank"
                      rel="noopener noreferrer"
                      whileHover={{ y: -2 }}
                      whileTap={{ scale: 0.97 }}
                      transition={{ type: "spring", stiffness: 420, damping: 24 }}
                      className="inline-flex h-11 items-center gap-1.5 rounded-full border border-[var(--border-strong)] px-4 text-sm font-medium text-[var(--text-primary)] transition-colors hover:bg-[var(--surface-subtle)]"
                    >
                      <span>SHA256SUMS.txt</span>
                      <ArrowUpRight className="h-3.5 w-3.5 opacity-60" />
                    </motion.a>
                  </div>

                  {/* Unsigned build / CLI tip */}
                  <div className="rounded-2xl bg-[#0D0D10] p-4 text-white">
                    <div className="flex items-center justify-between gap-2">
                      <span className="flex items-center gap-1.5 text-xs font-medium text-amber-300">
                        <ShieldAlert className="h-3.5 w-3.5" />
                        {activePlatform.postInstallTitle}
                      </span>
                      {activePlatform.postInstallCommand && (
                        <button
                          type="button"
                          onClick={() => handleCopyCommand(activePlatform.postInstallCommand ?? "")}
                          className="inline-flex items-center gap-1 rounded-md px-2 py-0.5 font-mono text-[11px] text-neutral-300 transition-colors hover:bg-white/10 hover:text-white"
                        >
                          {copiedCommand ? (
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
                      )}
                    </div>
                    {activePlatform.postInstallCommand && (
                      <div className="mt-2.5 overflow-x-auto font-mono text-xs text-neutral-100">
                        $ {activePlatform.postInstallCommand}
                      </div>
                    )}
                    <p className="mt-2 text-xs leading-relaxed text-neutral-400">
                      {activePlatform.postInstallNote}
                    </p>
                  </div>
                </div>

                {/* First-Run Setup Card */}
                <div className="flex flex-col justify-between rounded-2xl border border-[var(--border)] bg-[var(--surface-subtle)]/70 p-6">
                  <div>
                    <div className="font-mono text-[11px] font-medium text-[var(--accent)] uppercase">
                      First 60 Seconds
                    </div>
                    <h4 className="mt-1.5 text-base font-semibold text-[var(--text-primary)]">
                      No account needed. Just your local CLIs.
                    </h4>
                    <ol className="mt-4 space-y-4 text-xs leading-relaxed text-[var(--text-secondary)]">
                      <li className="flex gap-3">
                        <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-[var(--surface)] font-mono text-[10px] font-semibold text-[var(--text-primary)] ring-1 ring-[var(--border)]">
                          1
                        </span>
                        <span>
                          Install at least one agent on your{" "}
                          <code className="font-mono text-[var(--text-primary)]">PATH</code> (Claude
                          Code,{" "}
                          <code className="font-mono text-[var(--text-primary)]">codex-acp</code>,{" "}
                          <code className="font-mono text-[var(--text-primary)]">agy</code>, or{" "}
                          <code className="font-mono text-[var(--text-primary)]">opencode</code>).
                        </span>
                      </li>
                      <li className="flex gap-3">
                        <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-[var(--surface)] font-mono text-[10px] font-semibold text-[var(--text-primary)] ring-1 ring-[var(--border)]">
                          2
                        </span>
                        <span>
                          Open any repository from the sidebar and check{" "}
                          <strong className="text-[var(--text-primary)]">
                            Settings → Providers
                          </strong>{" "}
                          to verify or sign in inside the app.
                        </span>
                      </li>
                      <li className="flex gap-3">
                        <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-[var(--surface)] font-mono text-[10px] font-semibold text-[var(--text-primary)] ring-1 ring-[var(--border)]">
                          3
                        </span>
                        <span>
                          Launch parallel worktree threads, inspect diffs and previews, and ship
                          GitHub PRs from one fast native desktop app.
                        </span>
                      </li>
                    </ol>
                  </div>

                  <div className="mt-5 border-t border-[var(--border)] pt-4 font-mono text-[11px] text-[var(--text-muted)]">
                    Automatic update checks · switch Beta/Stable anytime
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
