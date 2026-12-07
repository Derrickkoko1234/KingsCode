import { isTauriRuntime } from "./bridge/tauriNative";

/**
 * What KingsCode can back today. The UI's screens also cover features and hosted services the
 * KingsCode daemon lacks. Each `false` hides that feature's entry points
 * (navigation, settings, menus, shortcuts, routes); set it to `true` once the daemon supports it.
 * docs/feature-restoration.md tracks what each flag hides and what it needs to come back.
 */
export const KINGSCODE_SUPPORTS: Readonly<
  Record<
    | "git"
    | "worktrees"
    | "pullRequests"
    | "pullRequestCheckout"
    | "sourceControlClone"
    | "remoteAccess"
    | "cloudRelay"
    | "guestLinks"
    | "peerLinks"
    | "sshEnvironments"
    | "mobileApp"
    | "workflows"
    | "scheduledTasks"
    | "usage"
    | "usageLimitExtras"
    | "usageLimitRecovery"
    | "preview"
    | "previewElementPicker"
    | "devices"
    | "welcomeSetup"
    | "githubStarPrompt"
    | "voice"
    | "snapShots"
    | "promptSuggestions"
    | "textGeneration"
    | "textGenerationOptions"
    | "customTextGenerators"
    | "responseStreaming"
    | "advancedDiagnostics"
    | "acpRegistry"
    | "managedChatGpt"
    | "skills"
    | "nativeAgentExtras"
    | "subagents"
    | "agentSecretRequests"
    | "settleActions"
    | "projectIcons"
    | "projectRepositories"
    | "projectGrouping"
    | "branchNaming"
    | "worktreeSubmodules"
    | "worktreeCleanup"
    | "backgroundActivity"
    | "autoSettleInactiveThreads"
    | "sideChats"
    | "bots"
    | "htmlPreviewWidth",
    boolean
  >
> = {
  /** Git status, diffs, branch switching, and git actions. */
  git: true,
  /** Worktree threads, worktree settings, and the storage cleanup that removes them. */
  worktrees: true,
  /**
   * Pull requests and issues through the GitHub CLI (`gh`), for GitHub projects. Other hosts and
   * issue trackers such as Linear stay unavailable, as do pull request review guides.
   */
  pullRequests: true,
  /**
   * Checking out a pull request into a thread (the branch picker's "Checkout PR" and its dialog),
   * backed by `git.resolve_pull_request` and `git.prepare_pull_request_thread`. Independent of
   * `pullRequests`, which still hides the pull request pages, panels and linking.
   */
  pullRequestCheckout: true,
  /**
   * Cloning a repository as a new project (Git URL and GitHub sources in "Add project"), backed by
   * `git.clone` and `git.lookup_repository`. Independent of `pullRequests`.
   */
  sourceControlClone: true,
  /** Serverless remote control: Settings → Environments & Sharing & access, Authorized clients, pairing links/codes, multi-machine sidebar, and `/pair`. */
  remoteAccess: true,
  /** Clerk sign-in, KingsCode/T3 Connect managed relay, relay client install, device approval, and MCP-over-Connect apps. */
  cloudRelay: false,
  /** Guest share links for watching a thread live in a browser. */
  guestLinks: false,
  /** Peer-to-peer linked environments (`LinkedEnvironmentsSettings`, linked-thread routes; Phase 6). */
  peerLinks: false,
  /** SSH-tunneled environments in Add Environment and SSH password prompts (Phase 4). */
  get sshEnvironments() {
    if (!isTauriRuntime()) return false;
    const platform = window.desktopBridge?.getClientPlatform();
    return platform === "darwin" || platform === "linux";
  },
  /** Mobile app / App Store / Google Play promos. */
  mobileApp: false,
  workflows: true,
  scheduledTasks: true,
  /** The usage page, provider usage limits, and usage limits in thread details. */
  usage: true,
  /** Usage limit hubs (CLIProxy/HTTP sources) in Settings → Providers, and usage reset credits. */
  usageLimitExtras: false,
  /**
   * Snoozing or resuming a thread when its usage limit resets: the recovery banner's actions and
   * the Settings → General "Usage limits" rows. The daemon records the limit and its reset time
   * and resumes the thread (`crates/daemon/src/usage_limit_resume.rs`).
   */
  usageLimitRecovery: true,
  /** The in-app browser preview and local dev-server discovery. */
  preview: true,
  /** In-app preview element picker ("Annotate preview") backed by Tauri child webviews. */
  previewElementPicker: true,
  /** Simulator and emulator devices, `/settings/devices`, and Simlock hosts. */
  devices: false,
  /** KingsCode first-run onboarding (welcome, agent install/sign-in, open project folder). */
  welcomeSetup: true,
  /** Asks people who use KingsCode regularly to star its GitHub repository. */
  githubStarPrompt: false,
  /** Voice transcription and Voice settings. */
  voice: false,
  /** Electron-only SnapShots capture settings. */
  snapShots: false,
  /** Labs "Suggest next prompt", backed by `thread.suggest_prompt`. */
  promptSuggestions: true,
  /** Text generation model picker, automatic thread titles, and thread title instructions. */
  textGeneration: true,
  /** Effort/traits for the text generation model; the daemon's one-shot generation takes only agent + model. */
  textGenerationOptions: true,
  /** Custom OpenAI/Anthropic text generator endpoints in Settings → Providers (needs `server.listTextGeneratorModels`). */
  customTextGenerators: false,
  /** Turn vs paragraph response streaming mode (not implemented in daemon). */
  responseStreaming: false,
  /** T3 Server trace diagnostics, host resource telemetry, and OTLP export; EnvironmentHealthPanel remains visible. */
  advancedDiagnostics: false,
  /** ACP Registry search, manual registry entries, and the registry "ACP source" in Add provider (the daemon only runs local ACP commands). */
  acpRegistry: true,
  /** "Continue with ChatGPT" managed Codex sign-in in Add provider (needs managed setup RPCs and `providerInstanceMutation`). */
  managedChatGpt: true,
  /** Composer `$` and `/skill:` skills and "Skills in slash menu", from `agent.list_skills` (SKILL.md folders). */
  skills: true,
  /** MCP sign-in and app frames, and feedback and link request cards (the daemon emits nothing for them and rejects their commands). */
  nativeAgentExtras: false,
  /** Subagent lineage, Antigravity "Subagent work" inspector, and stopping delegated subagents. */
  subagents: true,
  /** The secret request card, from the daemon's `request_secret` agent tool (`secrets.answerRequest`). */
  agentSecretRequests: true,
  /** Project actions that run or stop when a thread settles (nothing in the client or daemon runs them). */
  settleActions: true,
  /** The project icon row and automatic project favicons in Settings → Projects. */
  projectIcons: true,
  /** The Repositories section in Settings → Projects (tracked folders and scanned checkouts). */
  projectRepositories: true,
  /** Sidebar project grouping in Settings → General. */
  projectGrouping: true,
  /** Branch naming mode, prefix and instructions in Settings → Worktrees (the daemon names branches itself). */
  branchNaming: true,
  /** Worktree submodule handling in Settings → Worktrees (the daemon never initializes submodules). */
  worktreeSubmodules: true,
  /** Worktree cleanup rules, storage cleanup and artifact retention in Settings → Maintenance and Worktrees. */
  worktreeCleanup: true,
  /** Keep awake, continue threads after restarts, background activity intervals and policies in Maintenance, plus the provider health interval. */
  backgroundActivity: true,
  /** Settling sidebar threads after a number of idle days (the adapter's hourly sweep sends `auto_settle`). */
  autoSettleInactiveThreads: true,
  /** Opening subagents and side chats in the side panel or main view (the daemon has no side chats). */
  sideChats: true,
  /** Bots: named helpers with their own chats, memory and notifications, plus the notifications inbox. */
  bots: true,
  /** HTML preview width in Settings → Appearance, backed by the `html_render` MCP tool. */
  htmlPreviewWidth: true,
};

/**
 * Built-in provider drivers the daemon can run (`DRIVER_ACP_AGENTS` in kingsCodeAdapter.ts); Add
 * provider offers no other, since saving one fails.
 */
export const KINGSCODE_SUPPORTED_PROVIDER_DRIVERS: ReadonlySet<string> = new Set([
  "claudeAgent",
  "codex",
  "opencode",
  "antigravity",
  // ACP entrypoints from the ACP registry (`cursor-agent acp`, `grok agent stdio`, `kiro-cli acp`,
  // `muse acp` with MUSE_EXPERIMENTAL_ACP, `pi-acp`) and the fx driver (`fx acp`).
  "cursor",
  "grok",
  "kiro",
  "muse",
  "pi",
  "fx",
  // SubQ's API, called by the daemon itself (no CLI).
  "subq",
]);

/**
 * Provider settings fields (`<driver>.<field>`) that only a Node app server applies. The KingsCode
 * daemon launches agents itself and has no equivalent, so the settings form leaves them out
 * rather than offer a value that would change nothing.
 */
export const KINGSCODE_UNSUPPORTED_PROVIDER_SETTINGS: ReadonlySet<string> = new Set([
  // Separate auth.json per account on a shared CODEX_HOME.
  "codex.shadowHomePath",
  // KingsCode runs `opencode acp`, not an OpenCode server.
  "opencode.serverUrl",
  "opencode.serverPassword",
]);
