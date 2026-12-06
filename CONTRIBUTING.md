# Contributing to KingsCode

Thanks for helping out. By contributing you agree your work is released under the [MIT License](./LICENSE). Please follow the [Code of Conduct](./CODE_OF_CONDUCT.md). For security problems, see [SECURITY.md](./SECURITY.md) instead of opening an issue.

## Prerequisites

- [Rust](https://rustup.rs) stable (edition 2024, Rust 1.85+)
- [Node.js](https://nodejs.org) 22
- pnpm, via Corepack: run `corepack enable`; the version is pinned by the `packageManager` field in `package.json`
- Platform dependencies for Tauri v2:
  - **macOS:** Xcode Command Line Tools (macOS 13.3+ to run)
  - **Linux (Debian/Ubuntu):** `sudo apt install build-essential curl wget file patchelf libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev libwebkit2gtk-4.1-dev`
  - **Windows:** Microsoft C++ Build Tools and WebView2 (preinstalled on Windows 11)
- Optional: an agent CLI such as Claude Code, Codex, Antigravity or OpenCode on your `PATH` (see the [README](./README.md#requirements)) to try the app end to end

## Getting started

```sh
git clone https://github.com/Derrickkoko1234/KingsCode.git
cd KingsCode
pnpm install
pnpm tauri:dev
```

`pnpm dev:web` runs only the web UI dev server.

## Checks

Run these before opening a PR; CI runs the same things.

| Command                                                        | What it does                                                                                                                                                   |
| -------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `pnpm check`                                                   | Protocol drift check, web build, Clippy (`-D warnings`), Rust tests                                                                                            |
| `pnpm --filter @kingscode/web exec vp test run --project unit` | Web unit tests                                                                                                                                                 |
| `pnpm test:e2e`                                                | Playwright Chromium smoke test against `kingscode-daemon-test` + `fake-acp-agent` (first run: `pnpm --filter @kingscode/web exec playwright install chromium`) |

If you change types in `crates/protocol`, run `pnpm protocol:generate` and commit the regenerated TypeScript.

## Repository layout

```
apps/desktop/   Tauri v2 shell (window, menus, daemon bootstrap)
apps/web/       React UI + KingsCode adapter in src/client
crates/         Rust daemon and libraries: daemon, agents, core (SQLite, event bus),
                git, pty, env, protocol (wire types), usage, test-fixtures
packages/       TypeScript workspace packages
docs/           Design notes
```

## Rust rules

Clippy denies `unwrap_used`, `expect_used`, `question_mark_used` and `indexing_slicing` (see `Cargo.toml` and `clippy.toml`). In practice:

- No `.unwrap()`, `.expect()`, or variants such as `unwrap_or`, `unwrap_or_else`, `unwrap_or_default`, `unwrap_err`, `expect_err` (`clippy.toml` disallows them). This applies to tests too.
- No `?` operator. Handle every `Option` and `Result` explicitly with `match` or `if let`, and return or log the error deliberately.
- No direct indexing or slicing that can panic; use `.get(..)`.

## Branches and releases

There is a single `main` branch. Branch from `main`, and open all PRs against `main`. Stable and Beta releases are both cut from `main` by the Release workflow; see [docs/releasing.md](./docs/releasing.md).

## Commits and pull requests

PR titles (and commits) follow [Conventional Commits](https://www.conventionalcommits.org): `feat:`, `fix:`, `perf:`, `docs:`, `refactor:`, `chore:`, optionally scoped, e.g. `fix(daemon): reconnect after sleep`. Release notes are generated from these titles and from PR labels, so keep the title accurate and user-readable.

Keep PRs focused, add or update tests for behavior changes, and include screenshots for UI changes. For large changes, open an issue first to discuss the approach.

## AI code review

Two AI reviewers, both free for open-source projects, comment on pull requests. Their comments are suggestions: a maintainer still reviews and merges.

- **[CodeRabbit](https://coderabbit.ai)** posts a summary and inline comments. Its settings, including the files it skips and the repo rules it checks, are in [`.coderabbit.yaml`](./.coderabbit.yaml). Comment `@coderabbitai review` to ask for a review again, or `@coderabbitai help` for its other commands.
- **[Diffray](https://diffray.ai)** posts a second, independent review.

Reply to a bot comment to discuss it, and resolve the thread once it is addressed or deliberately declined.
