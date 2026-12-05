# Desktop shell: updates, notifications, drag and clipboard

How the Tauri desktop shell (`apps/desktop/src-tauri`) implements the pieces that need native
code, what each platform supports, and what you have to supply or click-test by hand.

## Update tracks (About → Update track, Check for Updates)

The desktop app has two tracks, **Stable** (`stable`) and **Beta** (`beta`).

- The saved track is stored in `<app config dir>/update-channel.json`
  (`~/Library/Application Support/com.kingscode.app/update-channel.json` on macOS):
  `{ "channel": "stable" | "beta", "minimumVersion": "x.y.z" | null }`. With no saved file (or an
  unreadable one), a build follows its own track: a beta build reads the Beta feed.
- In the desktop app, switching tracks in Settings saves the track and checks its feed. It needs
  no npm lookup, so it works whether or not any release has been published on that track yet.
- The app checks the saved track's feed by itself 20 seconds after launch and every 4 hours, so a
  new release shows as "Update available". These checks never install anything, and a failed one
  only logs; it never shows an error. A check while a download is in progress or waiting for
  restart is skipped.
- A track whose feed holds no release yet (for example Stable before its first release) reports
  "No Stable release has been published yet" on a manual check.
- `setUpdateChannel(channel, minimumVersion?)` calls the `set_desktop_update_channel` command. It
  persists the track, drops any pending update from the old feed, and — when `minimumVersion` is
  given (a guarded track switch that reinstalls) — immediately re-checks the new track's feed so
  the settings dialog can offer the matching build.
- Check / download / install always read the **saved track's** feed. A build on the other track
  accepts a release at least as new as `minimumVersion` even if it sorts lower than the running
  version (tracks version independently); otherwise only a strictly newer release is offered.
  A build already on the selected track never downgrades.
- A beta build is recognised by its version: `X.Y.Z-beta.N` (for example `0.2.0-beta.3`).
  Anything else is Stable.
- The **Update track** row appears in Tauri only when the updater is configured
  (`plugins.updater.pubkey` is set), the same condition that enables Check for Updates.

### Feeds

Both feeds are published automatically by `.github/workflows/release.yml` (see
[`docs/releasing.md`](releasing.md)):

| Track  | Feed URL                                                                                   | Baked in via                       |
| ------ | ------------------------------------------------------------------------------------------ | ---------------------------------- |
| Stable | `https://github.com/Derrickkoko1234/KingsCode/releases/latest/download/latest.json`        | `KINGSCODE_UPDATE_ENDPOINT_STABLE` |
| Beta   | `https://github.com/Derrickkoko1234/KingsCode/releases/download/beta/latest.json`          | `KINGSCODE_UPDATE_ENDPOINT_BETA`   |

GitHub's `/releases/latest` skips prereleases, so the Stable URL always serves the newest stable
release. The Beta feed is a rolling `beta` release whose only asset is `latest.json`; every beta
release overwrites it, and so does a stable release that is newer than the current beta (so Beta
users get stable releases too).

The update files themselves download from a CDN, not GitHub: the release workflow copies every
release's assets to the Cloudflare R2 bucket `kingscode-updates`, served at
`https://updates.kingscode.dev/releases/<tag>/`, and the download URLs inside `latest.json` point
there. This needs the `R2_ACCOUNT_ID`, `R2_ACCESS_KEY_ID` and `R2_SECRET_ACCESS_KEY` secrets (an R2
API token with Object Read & Write on that bucket); without them the URLs fall back to GitHub.
Copies of the feeds are also kept at `https://updates.kingscode.dev/{stable,beta}/latest.json`.

Resolution order for each track's feed, first one set wins: the run-time environment variable,
the same variable at build time (`option_env!`), then — Stable only — `plugins.updater.endpoints`
in `tauri.conf.json`. A track with no feed does not silently read the other one: Check for Updates
reports "No update feed is configured for the … track" naming the variable to set. Endpoints must
be `https` in release builds (a Tauri requirement).

### What you must provide

The code ships no keys. Without them the updater stays disabled (`status: "disabled"`), the Update
track row is hidden, and release builds are still produced, just without in-app updates.

1. **Signing key pair** (once): `pnpm --dir apps/desktop exec tauri signer generate -w ~/.tauri/kingscode.key`.
   Keep the private key secret; the public key is what the app trusts.
2. **GitHub Actions secrets**: `TAURI_UPDATER_PUBKEY` (the public key),
   `TAURI_SIGNING_PRIVATE_KEY` (the private key file's contents) and
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. The release workflow writes the public key and the Stable
   feed into the build config and signs the updater artifacts.

## Notification click-to-open

`tauri-plugin-notification` cannot report clicks on desktop, so on **macOS** thread notifications
go through `UNUserNotificationCenter` (`objc2-user-notifications`):

- Web: the `window.Notification` adapter in `installTauriDesktopBridge.ts` calls
  `show_thread_notification { title, body, threadId, environmentId?, tag? }`. When it answers
  `false` (see below) the adapter shows the plugin notification instead.
- Rust (`notifications.rs`): posts the request with `userInfo` carrying the thread/environment/tag,
  registers a `UNUserNotificationCenterDelegate`. On click the delegate unminimizes/shows/focuses
  the main window and emits `kingscode://notification-clicked`.
- Web again: the event is delivered as a real `click` event on the live `Notification` stand-in
  (found by tag), which `ThreadNotificationCoordinator` already handles (close, focus, navigate).
  A click whose stand-in is gone navigates by hash to `#/<environmentId>/<threadId>` when the
  notification carried an environment id.
- `ThreadNotificationCoordinator` only passes a hashed `tag` (no `data`), so today the live-instance
  path is what runs. Passing `data: { environmentId, threadId: thread.id }` in its
  `new Notification(...)` call would also enable the direct-navigation fallback (e.g. after a page
  reload); that file is outside this change.
- The native path needs a **bundled `.app`** (`NSBundle.mainBundle.bundleIdentifier`); under
  `cargo run` / `tauri dev` the command answers `false` and the plugin is used, so clicks do
  nothing there. It also answers `false` if the user denied notification permission.
- **Windows / Linux:** the plugin is used and clicks are **not reported** (platform limitation of
  the plugin); clicking a banner only activates the app.
- Not handled: a click on a notification delivered while the app was *not running* (cold launch):
  there is no live stand-in and the coordinator does not pass thread data (see above).

## Native file drag-out (`startFileDrag`)

macOS only (`native_io.rs`): `start_file_drag` builds an `NSDraggingItem` per file URL and calls
`beginDraggingSessionWithItems:event:source:` on the window's content view, using the current left
mouse event (or a synthesised left-drag event at the cursor if AppKit holds none, since the command
arrives after the original mouse event). The bridge exposes `startFileDrag` on macOS only; on
Windows/Linux it is removed so the UI keeps its normal HTML5 drag.

## Paste as Plain Text

The macOS Edit menu item emits `paste-as-text`; `desktopPasteAsText.ts` arms the composer and calls
`bridge.pasteAsText()`. The bridge reads the clipboard's text (`read_clipboard_text`, NSPasteboard
string on macOS; `navigator.clipboard.readText` elsewhere or on failure), then dispatches a
synthetic `paste` `ClipboardEvent` whose `DataTransfer` carries only `text/plain` at the focused
element. If no handler calls `preventDefault`, it falls back to
`document.execCommand("insertText")`.

## Dropped-file paths on Windows and Linux (partial)

macOS works: `get_drag_pasteboard_paths` reads the drag `NSPasteboard` between drag-enter and drop,
and `getPathForFile` matches dropped `File`s to those paths by name.

Windows and Linux are **not solved**, for a reason that is in Tauri/wry itself:

- Absolute paths of dropped files only come from Tauri's native drag-drop handler
  (`DragDropEvent`, enabled by default).
- On Windows that handler **replaces WebView2's own drop target** ("this will disable the HTML
  Drag and Drop APIs like `draggable="true"`", wry docs), and on Linux (WebKitGTK) Tauri's handler
  always consumes the drop. Window events are only emitted when the handler is enabled, and it
  cannot be toggled at run time.
- KingsCode needs HTML5 drag and drop (composer mentions, theme drops, sidebar folder drops), so
  the handler stays disabled (`.disable_drag_drop_handler()`), and off macOS `getPathForFile`
  returns the bare file name.

Ways forward (each needs a Windows / Linux machine to build and test, which this change could not
do): on Windows, a WebView2 `WebMessageReceived` hook through `with_webview` +
`chrome.webview.postMessageWithAdditionalObjects(…, files)` exposes `CoreWebView2File.Path`; on
Linux, connect a non-consuming `drag-data-received` handler on the `webkit2gtk::WebView` through
`with_webview` and read `text/uri-list`. Either would feed `createDroppedPathMatcher`
(`apps/web/src/bridge/tauriNative.ts`) the same way the macOS pasteboard does.

## Manual click-test checklist (packaged app)

Build a bundle (`pnpm tauri:build`) and run the `.app`; none of these can be exercised from
`cargo run` or the unit tests.

1. **Notifications**: set Settings → Notifications to "Notifications only", start a thread, switch
   to another app, let it finish. Grant the macOS permission prompt. Click the notification: the
   window comes forward (also from minimized) and opens that thread. Also confirm it is removed
   from Notification Center when the window gains focus.
2. **File drag-out**: drag a file row (e.g. from the files/attachments list) onto Finder / Desktop /
   Mail. The file should be copied with its icon as the drag image.
3. **Paste as Plain Text**: copy rich text, focus the composer, Edit → Paste as Plain Text
   (Cmd+Alt+Shift+V): plain text lands in the composer.
4. **Update track**: with the keys and feeds above in place, About → Update track → switch to
   Beta, confirm the track survives a restart (`update-channel.json`), and that Check for
   Updates reads the beta feed.
