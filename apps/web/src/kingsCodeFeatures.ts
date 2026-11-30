/**
 * What KingsCode can back today. The UI is forked from T3 Code, whose screens also cover features
 * and hosted services the KingsCode daemon lacks. Each `false` hides that feature's entry points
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
    | "workflows"
    | "scheduledTasks"
    | "usage"
    | "usageLimitExtras"
    | "preview"
    | "welcomeSetup"
    | "t3Services"
    | "voice"
    | "snapShots"
    | "promptSuggestions"
    | "textGeneration"
    | "customTextGenerators"
    | "responseStreaming"
    | "advancedDiagnostics",
    boolean
  >
> = {
  /** Git status, diffs, branch switching, and git actions. */
  git: true,
  /** Worktree threads, worktree settings, and the storage cleanup that removes them. */
  worktrees: true,
  /** Pull requests, issues and their trackers, and source control hosts (publish, clone). */
  pullRequests: false,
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
  /** KingsCode Connect, pairing, the mobile app, other machines, guest links, and outside MCP apps. */
  remoteAccess: false,
  workflows: false,
  scheduledTasks: false,
  /** The usage page, provider usage limits, and usage limits in thread details. */
  usage: true,
  /** Usage limit hubs in Settings → Providers, and resuming or snoozing threads when limits reset. */
  usageLimitExtras: false,
  /** The in-app browser preview and simulator or emulator devices. */
  preview: false,
  /** KingsCode first-run onboarding (welcome, agent install/sign-in, open project folder). */
  welcomeSetup: true,
  /** Prompts for T3 Code's own repository and GitHub app. */
  t3Services: false,
  /** Voice transcription and Voice settings. */
  voice: false,
  /** Electron-only SnapShots capture settings. */
  snapShots: false,
  /** Labs "Suggest next prompt". */
  promptSuggestions: false,
  /** Text generation model picker, automatic thread titles, and thread title instructions. */
  textGeneration: true,
  /** Custom OpenAI/Anthropic text generator endpoints in Settings → Providers (needs `server.listTextGeneratorModels`). */
  customTextGenerators: false,
  /** Turn vs paragraph response streaming mode (not implemented in daemon). */
  responseStreaming: false,
  /** T3 Server trace diagnostics, host resource telemetry, and OTLP export; EnvironmentHealthPanel remains visible. */
  advancedDiagnostics: false,
};

/**
 * Provider settings fields (`<driver>.<field>`) that only T3 Code's server applies. The KingsCode
 * daemon launches agents itself and has no equivalent, so the settings form leaves them out
 * rather than offer a value that would change nothing.
 */
export const KINGSCODE_UNSUPPORTED_PROVIDER_SETTINGS: ReadonlySet<string> = new Set([
  // Separate auth.json per account on a shared CODEX_HOME.
  "codex.shadowHomePath",
  // T3 Code's own compaction scheduling.
  "claudeAgent.autoCompactWindow",
  "claudeAgent.idleCompaction",
  // KingsCode runs `opencode acp`, not an OpenCode server.
  "opencode.serverUrl",
  "opencode.serverPassword",
]);
