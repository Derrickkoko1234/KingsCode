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
    | "preview"
    | "welcomeSetup"
    | "t3Services",
    boolean
  >
> = {
  /** Git status, diffs, branch switching, and git actions. */
  git: false,
  /** Worktree threads, worktree settings, and the storage cleanup that removes them. */
  worktrees: false,
  /** Pull requests, issues and their trackers, and source control hosts (publish, clone). */
  pullRequests: false,
  /** KingsCode Connect, pairing, the mobile app, other machines, guest links, and outside MCP apps. */
  remoteAccess: false,
  workflows: false,
  scheduledTasks: false,
  /** The usage page, usage limits, and usage providers. */
  usage: false,
  /** The in-app browser preview and simulator or emulator devices. */
  preview: false,
  /** The T3 Code first-run page, which also sets up cloud access and the phone app. */
  welcomeSetup: false,
  /** Prompts for T3 Code's own repository and GitHub app. */
  t3Services: false,
};
