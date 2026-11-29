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
  /** The T3 Code first-run page, which also sets up cloud access and the phone app. */
  welcomeSetup: false,
  /** Prompts for T3 Code's own repository and GitHub app. */
  t3Services: false,
  /** Voice transcription and Voice settings. */
  voice: false,
  /** Electron-only SnapShots capture settings. */
  snapShots: false,
  /** Labs "Suggest next prompt". */
  promptSuggestions: false,
  /** Custom text generation models and thread-title generators. */
  textGeneration: false,
  /** T3 Server trace diagnostics, host resource telemetry, and OTLP export; EnvironmentHealthPanel remains visible. */
  advancedDiagnostics: false,
};
