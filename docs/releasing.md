# Releasing KingsCode

KingsCode ships two tracks from the single `main` branch:

| Track  | Version        | GitHub release         | Who gets it                                      |
| ------ | -------------- | ---------------------- | ------------------------------------------------ |
| Stable | `X.Y.Z`        | marked **Latest**      | everyone on the Stable update track (default)    |
| Beta   | `X.Y.Z-beta.N` | marked **Pre-release** | people who chose Beta in Settings → Update track |

Every build is made by GitHub Actions (`.github/workflows/release.yml`) for macOS Apple Silicon,
macOS Intel, Windows x64 and Linux x64. Nothing is built on a developer machine.

## Cutting a release

1. Make sure CI is green on `main`.
2. Optionally commit `release-notes/<version>.md` with the highlights (see below).
3. GitHub → **Actions** → **Release** → **Run workflow** on `main`:
   - **channel** `beta` for a prerelease, `stable` for a release.
   - **version**: leave empty in the normal flow. Fill in `X.Y.Z` only to start a new version
     (for example `0.2.0` to begin the 0.2.0 betas).
4. The workflow then:
   1. works out the version and tag from the existing tags (`scripts/release/lib.mjs`):
      - beta: continues the current beta series (`0.2.0-beta.3` → `0.2.0-beta.4`), or starts the
        next patch after the latest stable;
      - stable: promotes the version of the newest beta (`0.2.0-beta.4` → `0.2.0`);
   2. writes the release notes (`scripts/release/notes.mjs`) and creates a **draft** release;
   3. builds all four platforms in parallel and uploads their installers to the draft;
   4. once every build succeeded: uploads `SHA256SUMS.txt` and the update feed `latest.json`,
      publishes the release (which creates the tag), and updates the Beta update feed.

   If any platform fails, nothing is published; fix the problem and run the workflow again (the
   leftover draft is replaced).

A typical cycle: ship a few betas (`0.2.0-beta.1`, `-beta.2`, …), then run the workflow with
`stable` to publish `0.2.0`. The next beta becomes `0.2.1-beta.1` (or pass `0.3.0` to start a
minor).

## Release assets

| File                                        | Platform                      |
| ------------------------------------------- | ----------------------------- |
| `KingsCode-<version>-macos-arm64.dmg`       | macOS, Apple Silicon          |
| `KingsCode-<version>-macos-x64.dmg`         | macOS, Intel                  |
| `KingsCode-<version>-windows-x64-setup.exe` | Windows x64 (NSIS installer)  |
| `KingsCode-<version>-linux-x64.AppImage`    | Linux x64 (portable)          |
| `KingsCode-<version>-linux-x64.deb`         | Debian / Ubuntu               |
| `KingsCode-<version>-linux-x64.rpm`         | Fedora / RHEL / openSUSE      |
| `SHA256SUMS.txt`                            | checksums of all of the above |

The `*.app.tar.gz`, `*.sig` and `latest.json` files are for the in-app updater.

## Release notes

`scripts/release/notes.mjs` writes notes in this shape:

- a headline: `v0.2.0 · 42 changes from 3 contributors`;
- up to seven crisp, single-line highlights, taken from `release-notes/<version>.md` when it exists
  (its `- ` bullet lines; write it before running the workflow, e.g. by asking Claude in a local
  session to draft it from the commits). Otherwise DeepSeek writes them when the `DEEPSEEK_API_KEY`
  secret is set, else the newest commit subjects are used, so a release never waits on it;
- a `Plus N more changes.` line when the release contains additional commits beyond the highlights;
- a collapsible **Full changelog** containing GitHub's flat `What's Changed` list (falling back to
  commits in the tag range when changes were pushed directly to `main`) and the compare link.
  GitHub renders the contributor avatar strip natively at the bottom.

The highlights alone are also what the app shows in its update popover. You can edit the notes on
the release page after publishing.

## Update feeds

See [`desktop-updates.md`](desktop-updates.md#feeds). In short: Stable reads
`releases/latest/download/latest.json`; Beta reads `releases/download/beta/latest.json`, a rolling
`beta` release that every beta (and any newer stable) overwrites. Don't delete the `beta` release.

## Secrets

Set these under GitHub → Settings → Secrets and variables → Actions. All are optional: without
them releases still build, with the gaps noted.

| Secret                                                                                                                     | Without it                                                                                                                    |
| -------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| `TAURI_UPDATER_PUBKEY`, `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`                                  | no in-app updates: Check for Updates and Update track are hidden                                                              |
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | macOS builds are ad-hoc signed and not notarized: users must right-click → Open (or clear the quarantine flag) the first time |
| `DEEPSEEK_API_KEY`                                                                                                         | highlights are the newest commit subjects                                                                                     |

Generate the updater key pair once with
`pnpm --dir apps/desktop exec tauri signer generate -w ~/.tauri/kingscode.key` and keep the private
key safe: losing it means existing installs can no longer verify updates.

Windows builds are not code-signed, so SmartScreen shows "More info → Run anyway" until the app
builds reputation or a signing certificate is added.
