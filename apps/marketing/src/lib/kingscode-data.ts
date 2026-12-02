/**
 * Authoritative product metadata, supported local agents, Rust crate topology,
 * and release artifacts for the KingsCode marketing site.
 */

export const GITHUB_REPO_URL = "https://github.com/Derrickkoko1234/KingsCode";
export const RELEASES_LATEST_URL = `${GITHUB_REPO_URL}/releases/latest`;
export const RELEASES_ALL_URL = `${GITHUB_REPO_URL}/releases`;
export const ACP_SPEC_URL = "https://agentclientprotocol.com";

export const LATEST_BETA_VERSION = "0.1.0-beta.2";

export interface AgentProviderSpec {
  readonly id: string;
  readonly name: string;
  readonly transport: string;
  readonly command: string;
  readonly modelExample: string;
  readonly accent: string;
  readonly badgeBg: string;
  readonly installSnippet: string;
  readonly summary: string;
  readonly handoffNote: string;
}

export const AGENT_PROVIDERS: readonly AgentProviderSpec[] = [
  {
    id: "claude",
    name: "Claude Code",
    transport: "Native stream-json",
    command: "claude",
    modelExample: "claude-opus-4-6 · effort: high",
    accent: "#E89B6C",
    badgeBg: "rgba(232, 155, 108, 0.12)",
    installSnippet: "npm install -g @anthropic-ai/claude-code && claude login",
    summary:
      "Runs directly over Claude CLI's stream-json protocol with zero adapter layer, full subagent cards, and native effort controls.",
    handoffNote:
      "Audited crates/git/src/worktree.rs, pinned the lock race, and generated a minimal patch with 4 regression tests.",
  },
  {
    id: "codex",
    name: "Codex",
    transport: "ACP via codex-acp",
    command: "codex-acp",
    modelExample: "gpt-5.3-codex · reasoning: high",
    accent: "#60D394",
    badgeBg: "rgba(96, 211, 148, 0.12)",
    installSnippet: "npm install -g @openai/codex @agentclientprotocol/codex-acp",
    summary:
      "Drives your local Codex subscription over ACP with real model discovery, slash commands, and inline tool verification.",
    handoffNote:
      "Picked up the worktree cleanly, ran cargo clippy --workspace -D warnings, and drafted PR #142 with check summary.",
  },
  {
    id: "antigravity",
    name: "Antigravity",
    transport: "ACP via agy acp",
    command: "agy acp",
    modelExample: "gemini-4-neon · mode: build",
    accent: "#7C8CFF",
    badgeBg: "rgba(124, 140, 255, 0.14)",
    installSnippet: "agy auth login && agy acp --version",
    summary:
      "Connects directly to the Antigravity CLI over ACP with live tool streaming, browser screenshots, and usage tracking.",
    handoffNote:
      "Verified UI changes inside the auto-discovered Tauri child webview at localhost:5173 and attached an inline capture.",
  },
  {
    id: "opencode",
    name: "OpenCode",
    transport: "ACP via opencode acp",
    command: "opencode acp",
    modelExample: "opencode/default · local provider",
    accent: "#38BDF8",
    badgeBg: "rgba(56, 189, 248, 0.12)",
    installSnippet: "curl -fsSL https://opencode.ai/install | bash",
    summary:
      "Brings your OpenCode setup and multi-provider models into KingsCode's unified approval timeline and SQLite thread store.",
    handoffNote:
      "Continued the same thread context with zero copy-paste, inspecting diffs and running scoped unit tests in the PTY.",
  },
  {
    id: "custom-acp",
    name: "Any Local ACP",
    transport: "Custom ACP Command",
    command: "my-agent --acp",
    modelExample: "custom-binary · stdio JSON-RPC",
    accent: "#C084FC",
    badgeBg: "rgba(192, 132, 252, 0.12)",
    installSnippet: "Settings -> Providers -> Add custom ACP command",
    summary:
      "Point KingsCode at any Agent Client Protocol binary on your machine. Models, modes, and slash commands populate automatically.",
    handoffNote:
      "Streams structured tool calls, image outputs, and MCP requests through the exact same local Rust daemon.",
  },
];

export interface CrateSpec {
  readonly id: string;
  readonly path: string;
  readonly title: string;
  readonly role: string;
  readonly metrics: readonly string[];
  readonly detail: string;
}

export const ARCHITECTURE_CRATES: readonly CrateSpec[] = [
  {
    id: "desktop",
    path: "apps/desktop",
    title: "Tauri v2 Shell",
    role: "Native windowing, menus, child webviews & daemon bootstrap",
    metrics: ["Zero Electron RAM", "Native child webviews", "Auto-update feeds"],
    detail:
      "Boots the local Rust daemon with per-session auth tokens, hosts native per-thread browser preview webviews with isolated IPC, and ships compact native installers.",
  },
  {
    id: "daemon",
    path: "crates/daemon",
    title: "Local Daemon",
    role: "WebSocket/HTTP RPC server & binary PTY framing",
    metrics: ["Token-authenticated", "Binary WS frames", "Built-in MCP server"],
    detail:
      "Binds locally on 127.0.0.1 with zero cloud proxy. Streams live events, replays reconnect state, and exposes the KingsCode MCP server to every active agent session.",
  },
  {
    id: "agents",
    path: "crates/agents",
    title: "ACP & Native Runtime",
    role: "Agent sessions, login probing & model discovery",
    metrics: ["Claude stream-json", "ACP JSON-RPC", "Auto usage-limit resume"],
    detail:
      "Probes your login-shell PATH, reads live model/effort/mode options from each CLI, handles mid-thread agent handoffs, and persists scheduled resumes across restarts.",
  },
  {
    id: "core",
    path: "crates/core",
    title: "SQLite & Blob Store",
    role: "Local thread persistence, atomic blobs & event bus",
    metrics: [">64 KiB blob spilling", "Crash reconciliation", "Inline media store"],
    detail:
      "Stores every project, thread, checkpoint, and inline tool screenshot locally in SQLite with atomic >64 KiB payload spilling so huge diffs never stall the UI.",
  },
  {
    id: "git",
    path: "crates/git",
    title: "Hardened Git Engine",
    role: "Managed worktrees, confined FS & debounced watchers",
    metrics: ["~/.kingscode/worktrees", ".git edit guard", "gh PR & Issue flows"],
    detail:
      "Creates locked parallel worktrees per thread, enforces confined workspace reads/edits, watches live diffs without thrashing CPU, and integrates full GitHub PR review.",
  },
  {
    id: "pty",
    path: "crates/pty",
    title: "OS-Thread PTY",
    role: "Portable-PTY sessions with flow control & teardown",
    metrics: ["512 KiB scrollback", "Credit flow control", "Clean PGID teardown"],
    detail:
      "Runs real login-shell terminals on dedicated OS threads with binary WebSocket credit flow control, scrollback replay on reconnect, and local dev-server port discovery.",
  },
];

export type PlatformId = "macos-arm64" | "macos-x64" | "windows-x64" | "linux-x64" | "source";

export interface PlatformDownloadSpec {
  readonly id: PlatformId;
  readonly label: string;
  readonly shortLabel: string;
  readonly requirement: string;
  readonly filenameTemplate: string;
  readonly extraFormats?: string;
  readonly postInstallTitle: string;
  readonly postInstallCommand?: string;
  readonly postInstallNote: string;
}

export const PLATFORM_DOWNLOADS: readonly PlatformDownloadSpec[] = [
  {
    id: "macos-arm64",
    label: "macOS (Apple Silicon)",
    shortLabel: "macOS arm64",
    requirement: "macOS 13.3+ · M1 / M2 / M3 / M4",
    filenameTemplate: "KingsCode-{version}-macos-arm64.dmg",
    postInstallTitle: "Unsigned alpha build (Gatekeeper)",
    postInstallCommand: "xattr -dr com.apple.quarantine /Applications/KingsCode.app",
    postInstallNote:
      "Right-click KingsCode.app and choose Open on first launch, or clear the quarantine attribute with the command above.",
  },
  {
    id: "macos-x64",
    label: "macOS (Intel)",
    shortLabel: "macOS x64",
    requirement: "macOS 13.3+ · Intel x86_64",
    filenameTemplate: "KingsCode-{version}-macos-x64.dmg",
    postInstallTitle: "Unsigned alpha build (Gatekeeper)",
    postInstallCommand: "xattr -dr com.apple.quarantine /Applications/KingsCode.app",
    postInstallNote:
      "Right-click KingsCode.app and choose Open on first launch, or clear the quarantine attribute above.",
  },
  {
    id: "windows-x64",
    label: "Windows (x64)",
    shortLabel: "Windows x64",
    requirement: "Windows 10 / 11 · x86_64",
    filenameTemplate: "KingsCode-{version}-windows-x64-setup.exe",
    postInstallTitle: "Unsigned alpha build (SmartScreen)",
    postInstallNote:
      "If Windows SmartScreen warns on first launch, click More info and then choose Run anyway. Verify hashes against SHA256SUMS.txt.",
  },
  {
    id: "linux-x64",
    label: "Linux (x64)",
    shortLabel: "Linux x64",
    requirement: "Ubuntu / Fedora / Arch · AppImage, .deb, .rpm",
    filenameTemplate: "KingsCode-{version}-linux-x64.AppImage",
    extraFormats: "Also available as .deb and .rpm on GitHub Releases",
    postInstallTitle: "Make AppImage executable",
    postInstallCommand: "chmod +x KingsCode-*.AppImage && ./KingsCode-*.AppImage",
    postInstallNote:
      "Every release ships SHA256SUMS.txt so you can verify the AppImage, .deb, or .rpm archive before launching.",
  },
  {
    id: "source",
    label: "Build from Source",
    shortLabel: "From Source",
    requirement: "Rust 1.85+ (Edition 2024) · Node 22+ · pnpm 12",
    filenameTemplate: "git clone https://github.com/Derrickkoko1234/KingsCode.git",
    postInstallTitle: "Clone and launch with Tauri dev",
    postInstallCommand:
      "git clone https://github.com/Derrickkoko1234/KingsCode.git && cd KingsCode && pnpm install && pnpm tauri:dev",
    postInstallNote:
      "Run pnpm tauri:build to produce a local release bundle, or pnpm check to run Clippy, Rust tests, and protocol drift checks.",
  },
];
